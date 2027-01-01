//! One isolated worker per recording. The main thread owns the only delivery
//! channel, so cancelling permanently disconnects late responses from that job.
use super::{
    Permissions, audio,
    editor::{Focus, bundle_id, foreground, secure},
    keyboard,
};
use futures_util::future::Either;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::NSString;
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};
use tingkey::{
    asr::{self, Keys},
    config::{Backend, Config, Output},
    inline::Draft,
    wetype,
};
use tokio::sync::oneshot;

type Outcome = Result<String, &'static str>;

// Keep only the latest complete hypothesis. The UI owns the slot for this
// recording; a late notification never carries text into another session.
#[derive(Clone, Default)]
struct Partial(Arc<Mutex<Option<String>>>);

impl Partial {
    fn publish(&self, text: &str) {
        let notify = self
            .0
            .lock()
            .is_ok_and(|mut slot| slot.replace(text.to_owned()).is_none());
        if notify {
            dispatch2::DispatchQueue::main().exec_async(crate::app::result_ready);
        }
    }
    fn take(&self) -> Option<String> {
        self.0.lock().ok()?.take()
    }
}

pub struct Job {
    pid: i32,
    focus: Option<Focus>,
    draft: Option<Draft>,
    cancelling: bool,
    partial: Option<Partial>,
    pending: Option<String>,
    output: Output,
    progress: Arc<audio::Progress>,
    confirmed_first_text: bool,
    stop: Option<oneshot::Sender<()>>,
    cancel: Option<oneshot::Sender<()>>,
    results: Receiver<Outcome>,
}

impl Job {
    pub fn begin(cfg: &Config, keys: Option<Keys>) -> Result<Self, &'static str> {
        if audio::access() != audio::Access::Allowed {
            return Err("请先授权麦克风");
        }
        if secure() {
            return Err("安全输入已开启");
        }
        let pid = foreground().ok_or("请先聚焦输入框")?;
        let focus = Focus::current(pid);
        if focus.as_ref().is_some_and(Focus::password) {
            return Err("请勿在密码框中使用语音输入");
        }
        // The frontmost process owns this session. A final-only application
        // must never subscribe to, or write, an intermediate result.
        let bundle = bundle_id(pid);
        let draft = if cfg.live_input_for(bundle.as_deref()) {
            focus
                .as_ref()
                .ok_or("无法获取焦点控件")
                .and_then(|focus| focus.draft(bundle.as_deref()))
                .inspect_err(|reason| tracing::debug!(reason, "实时输入不可用，松手后输入"))
                .ok()
        } else {
            None
        };
        let partial = draft.as_ref().map(|_| Partial::default());
        let updates = partial.clone();
        let (send, results) = mpsc::sync_channel(1);
        let (stop, stop_rx) = oneshot::channel();
        let (cancel, cancel_rx) = oneshot::channel();
        let progress = Arc::new(audio::Progress::default());
        let worker_progress = progress.clone();
        let resource = cfg.resource_id.clone();
        let words = cfg.hotwords.clone();
        let backend = cfg.backend;
        std::thread::Builder::new()
            .name("TingKey ASR".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| "无法启动识别线程")
                    .and_then(|rt| {
                        rt.block_on(async move {
                            tokio::select! {
                                biased;
                                _ = cancel_rx => Err("已取消"),
                                answer = run(backend, keys, resource, words, worker_progress, stop_rx, updates) => answer,
                            }
                        })
                    });
                if send.send(result).is_ok() {
                    dispatch2::DispatchQueue::main().exec_async(crate::app::result_ready);
                }
            })
            .map_err(|_| "无法创建识别线程")?;
        Ok(Self {
            pid,
            focus,
            draft,
            cancelling: false,
            partial,
            pending: None,
            output: cfg.output,
            progress,
            confirmed_first_text: false,
            stop: Some(stop),
            cancel: Some(cancel),
            results,
        })
    }

    pub fn started(&self) -> bool {
        self.progress.started.get().is_some()
    }
    pub fn levels(&self) -> [u8; 4] {
        self.progress.levels()
    }
    pub fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
    }
    pub fn live(&self) -> bool {
        self.draft.is_some()
    }
    pub fn cancel(&mut self) {
        if let Some(tx) = self.cancel.take() {
            let _ = tx.send(());
        }
        self.cancelling = true;
        self.partial = None;
        self.pending = None;
        if self.draft.is_some()
            && self.validate().is_ok()
            && let (Some(draft), Some(focus)) = (&mut self.draft, &self.focus)
            && draft.cancel(focus).is_ok()
        {
            return;
        }
        self.draft = None;
    }
    pub fn confirming(&self) -> bool {
        self.draft.as_ref().is_some_and(Draft::waiting)
    }
    pub fn editor_delayed(&self) -> bool {
        self.draft.as_ref().is_some_and(Draft::delayed)
    }
    fn poll_draft(&mut self) -> Result<(), &'static str> {
        self.validate()?;
        if let (Some(draft), Some(focus)) = (&mut self.draft, &self.focus) {
            if self.pending.is_none() && !self.cancelling {
                draft.poll_streaming(focus)?;
            } else {
                draft.poll(focus)?;
            }
        }
        Ok(())
    }
    fn revise(&mut self, text: &str) -> Result<(), &'static str> {
        let (Some(draft), Some(focus)) = (&mut self.draft, &self.focus) else {
            return Err("实时输入不可用");
        };
        draft.update(focus, text)
    }
    pub fn waiting_for_release(&self) -> bool {
        self.pending.is_some() && !self.confirming()
    }
    pub fn poll(&mut self, finished: bool) -> Option<Result<(), &'static str>> {
        let result = self.poll_result(finished);
        if !self.confirmed_first_text
            && !self.cancelling
            && !matches!(result, Some(Err(_)))
            && self
                .draft
                .as_ref()
                .is_some_and(|d| d.has_text() && !d.waiting())
            && let Some(start) = self.progress.started.get()
        {
            self.confirmed_first_text = true;
            tracing::debug!(
                first_confirmed_ms = start.elapsed().as_millis() as u64,
                after_stop = self.stop.is_none(),
                "ASR first editor confirmation"
            );
        }
        result
    }
    fn poll_result(&mut self, finished: bool) -> Option<Result<(), &'static str>> {
        // Observe recorder errors and the final result even if the editor is
        // still catching up. An outstanding edit must not mask worker exit.
        if !self.cancelling && self.pending.is_none() {
            match self.results.try_recv() {
                Ok(Ok(text)) if finished => self.pending = Some(text),
                Ok(Ok(_)) => return Some(Err("录音提前结束，已取消输出")),
                Ok(Err(e)) => return Some(Err(e)),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return Some(Err("识别线程已退出")),
            }
        }
        if self.confirming() {
            if let Err(err) = self.poll_draft() {
                return Some(Err(err));
            }
            if self.confirming() {
                return None;
            }
        }
        if self.cancelling {
            return Some(Ok(()));
        }
        if self.pending.is_none() {
            if let Some(text) = self.partial.as_ref().and_then(Partial::take)
                && let Err(err) = self.validate().and_then(|_| self.revise(&text))
            {
                return Some(Err(err));
            }
            return None;
        }
        // The second press that ends hands-free mode may still be down.
        if self.output != Output::Copy && keyboard::modifiers_down() {
            return None;
        }
        let text = self.pending.take()?;
        let result = self.deliver(&text);
        if result.is_ok() && self.confirming() {
            self.pending = Some(text);
            return None;
        }
        Some(result)
    }
    fn validate(&self) -> Result<(), &'static str> {
        if !Permissions::check().ready_for(true) {
            return Err("系统权限已变化");
        }
        if self
            .focus
            .as_ref()
            .is_some_and(|original| !original.current_and_safe() || original.password())
        {
            return Err("输入框已切换，已取消输出");
        }
        if secure() || foreground() != Some(self.pid) {
            return Err("输入焦点已切换，已取消输出");
        }
        Ok(())
    }
    fn deliver(&mut self, text: &str) -> Result<(), &'static str> {
        self.validate()?;
        if self.draft.is_some() {
            return self.revise(text);
        }
        match self.output {
            Output::Unicode => keyboard::type_text(text),
            Output::Copy | Output::Paste => {
                let board = NSPasteboard::generalPasteboard();
                board.clearContents();
                if !board
                    .setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
                {
                    return Err("剪贴板写入失败");
                }
                if self.output == Output::Paste {
                    keyboard::paste()?;
                }
                Ok(())
            }
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        if let Some(tx) = self.cancel.take() {
            let _ = tx.send(());
        }
    }
}

async fn run(
    backend: Backend,
    keys: Option<Keys>,
    resource: String,
    words: Vec<String>,
    progress: Arc<audio::Progress>,
    mut stop: oneshot::Receiver<()>,
    partial: Option<Partial>,
) -> Outcome {
    let (tx, rx) = tokio::sync::mpsc::channel(512);
    if stop.try_recv().is_ok() {
        return Err("录音过短");
    }
    let mut recorder = Some(audio::Recorder::start(tx, progress.clone())?);
    let _ = progress.started.set(Instant::now());
    dispatch2::DispatchQueue::main().exec_async(crate::app::recording_changed);
    let publish = partial.map(|slot| move |text: &str| slot.publish(text));
    let request = match backend {
        Backend::Asr => {
            let keys = keys.ok_or("请先设置语音识别密钥")?;
            Either::Left(async move {
                asr::transcribe(&keys, &resource, &words, rx, publish)
                    .await
                    .map_err(asr::Failure::message)
            })
        }
        Backend::Wetype => Either::Right(async move {
            wetype::transcribe(rx, publish)
                .await
                .map_err(wetype::Failure::message)
        }),
        Backend::Ime => return Err("当前识别方式不使用直连"),
    };
    tokio::pin!(request);
    let mut health = tokio::time::interval(Duration::from_millis(250));
    let mut last_count = 0;
    let mut stalled = 0;
    loop {
        tokio::select! {
            biased;
            _ = &mut stop, if recorder.is_some() => {
                let active = recorder.take().expect("recording");
                if active.failed() { return Err("录音数据中断，请重新录音"); }
                // Disposing AudioQueue drops the final sender. The network
                // task drains all queued audio before its final packet.
                drop(active);
            }
            result = &mut request => return result,
            _ = health.tick(), if recorder.is_some() => {
                let active = recorder.as_ref().expect("recording");
                if active.failed() { return Err("录音缓冲区已满或设备异常"); }
                let count = active.count();
                if count == last_count { stalled += 1; } else { stalled = 0; }
                last_count = count;
                if stalled >= 20 { return Err("未收到声音数据，请检查麦克风"); }
            }
        }
    }
}
