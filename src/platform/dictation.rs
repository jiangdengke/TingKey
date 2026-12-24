//! One isolated worker per recording. The main thread owns the only delivery
//! channel, so cancelling permanently disconnects late responses from that job.
use super::{
    Permissions, audio,
    cf::{CFEqual, NIL, Owned, Ref},
    keyboard,
};
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString, NSWorkspace};
use objc2_foundation::{NSString, ns_string};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Duration,
};
use tingkey::{
    asr::{self, Keys},
    config::{Config, Output},
};
use tokio::sync::oneshot;

type Outcome = Result<String, &'static str>;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> Ref;
    fn AXUIElementSetMessagingTimeout(element: Ref, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(element: Ref, key: Ref, value: *mut Ref) -> i32;
}
// Retain just an opaque element identity. Never request AXValue, selection,
// text ranges, window titles or the contents of the editor.
fn focused_element(pid: i32) -> Option<Owned> {
    unsafe {
        let app = Owned::take(AXUIElementCreateApplication(pid))?;
        if AXUIElementSetMessagingTimeout(app.raw(), 0.05) != 0 {
            return None;
        }
        let attr = ns_string!("AXFocusedUIElement") as *const NSString as Ref;
        let mut result = NIL;
        if AXUIElementCopyAttributeValue(app.raw(), attr, &mut result) != 0 {
            return None;
        }
        Owned::take(result)
    }
}
fn foreground() -> Option<i32> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|a| a.processIdentifier())
        .filter(|pid| *pid > 0)
}
fn secure() -> bool {
    unsafe { IsSecureEventInputEnabled() != 0 }
}

pub struct Job {
    pid: i32,
    focus: Option<Owned>,
    pending: Option<String>,
    output: Output,
    ready: Arc<AtomicBool>,
    stop: Option<oneshot::Sender<()>>,
    cancel: Option<oneshot::Sender<()>>,
    results: Receiver<Outcome>,
}

impl Job {
    pub fn begin(cfg: &Config, keys: Keys) -> Result<Self, &'static str> {
        if audio::access() != audio::Access::Allowed {
            return Err("请先授权麦克风");
        }
        if secure() {
            return Err("安全输入已开启");
        }
        let pid = foreground().ok_or("请先聚焦输入框")?;
        let focus = focused_element(pid);
        let (send, results) = mpsc::sync_channel(1);
        let (stop, stop_rx) = oneshot::channel();
        let (cancel, cancel_rx) = oneshot::channel();
        let ready = Arc::new(AtomicBool::new(false));
        let started = ready.clone();
        let resource = cfg.resource_id.clone();
        let words = cfg.hotwords.clone();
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
                                answer = run(keys, resource, words, started, stop_rx) => answer,
                            }
                        })
                    });
                if send.send(result).is_ok() {
                    dispatch2::DispatchQueue::main().exec_async(crate::app::recording_changed);
                }
            })
            .map_err(|_| "无法创建识别线程")?;
        Ok(Self {
            pid,
            focus,
            pending: None,
            output: cfg.output,
            ready,
            stop: Some(stop),
            cancel: Some(cancel),
            results,
        })
    }

    pub fn started(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }
    pub fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
    }
    pub fn waiting_for_release(&self) -> bool {
        self.pending.is_some()
    }
    pub fn poll(&mut self, finished: bool) -> Option<Result<(), &'static str>> {
        if self.pending.is_none() {
            match self.results.try_recv() {
                Ok(Ok(text)) if finished => self.pending = Some(text),
                Ok(Ok(_)) => return Some(Err("录音提前结束，已取消输出")),
                Ok(Err(e)) => return Some(Err(e)),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => return Some(Err("识别线程已退出")),
            }
        }
        // The second press that ends hands-free mode may still be down.
        if self.output != Output::Copy && keyboard::modifiers_down() {
            return None;
        }
        Some(self.deliver(self.pending.as_deref()?))
    }
    fn deliver(&self, text: &str) -> Result<(), &'static str> {
        if !Permissions::check().ready_for(true) {
            return Err("系统权限已变化");
        }
        if self.focus.as_ref().is_some_and(|original| {
            focused_element(self.pid)
                .is_none_or(|current| unsafe { CFEqual(original.raw(), current.raw()) == 0 })
        }) {
            return Err("输入框已切换，已取消输出");
        }
        if secure() || foreground() != Some(self.pid) {
            return Err("输入焦点已切换，已取消输出");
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
    keys: Keys,
    resource: String,
    words: Vec<String>,
    ready: Arc<AtomicBool>,
    mut stop: oneshot::Receiver<()>,
) -> Outcome {
    let (tx, rx) = tokio::sync::mpsc::channel(512);
    if stop.try_recv().is_ok() {
        return Err("录音过短");
    }
    let mut recorder = Some(audio::Recorder::start(tx)?);
    ready.store(true, Ordering::Release);
    dispatch2::DispatchQueue::main().exec_async(crate::app::recording_changed);
    let request = asr::transcribe(&keys, &resource, &words, rx);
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
            result = &mut request => return result.map_err(asr::Failure::message),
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
