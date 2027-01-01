//! All AppKit, TIS and gesture state is serialized on the main run loop.
//! The tap only filters edges and queues semantic signals; I/O runs after it returns.
use crate::{
    feedback::{Cue, Feedback},
    logging::Log,
    menu,
    platform::{self, Filter, Inputs, Observer, Permissions, Sender, System, Tap, Timer},
    setup,
};
use objc2::{MainThreadOnly, define_class, msg_send, rc::Retained, runtime::ProtocolObject, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSButton, NSMenuItem,
    NSWorkspace, NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
    NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidWakeNotification,
    NSWorkspaceSessionDidBecomeActiveNotification, NSWorkspaceSessionDidResignActiveNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    MainThreadMarker, NSBundle, NSNotification, NSObject, NSObjectProtocol, NSURL,
};
use std::{
    cell::RefCell,
    fs::{self, File},
    io,
    path::PathBuf,
    time::{Instant, SystemTime},
};
use tingkey::{
    config::{self, Backend, Config},
    hotkey::{HoldGuard, Hotkey, Matcher, Signal, modifier_flags},
    state_machine::{Machine, Phase},
};
use tracing::{debug, info, warn};

pub struct Paths {
    pub home: PathBuf,
    pub config: PathBuf,
    log: PathBuf,
    bundle: PathBuf,
    completed: PathBuf,
    permission_visits: PathBuf,
}
impl Paths {
    pub fn new(home: PathBuf) -> Self {
        Self {
            config: home.join("Library/Application Support/TingKey/config.toml"),
            log: home.join("Library/Logs/TingKey/TingKey.log"),
            bundle: NSBundle::mainBundle().bundlePath().to_string().into(),
            completed: home.join("Library/Application Support/TingKey/setup-v1.done"),
            permission_visits: home
                .join("Library/Application Support/TingKey/setup-permissions.pending"),
            home,
        }
    }
    fn stamp(&self) -> Option<(SystemTime, u64)> {
        let meta = fs::metadata(&self.config).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }
}

struct App {
    mtm: MainThreadMarker,
    paths: Paths,
    log: Option<Log>,
    cfg: Config,
    stamp: Option<(SystemTime, u64)>,
    config_error: bool,
    valid: bool,
    login_error: Option<String>,
    credential_error: Option<&'static str>,
    escape_down: bool,
    available: bool,
    access: Permissions,
    paused: bool,
    sleeping: bool,
    dialog: bool,
    smoke: bool,
    start: Instant,
    check_at: u64,
    tap: Option<Tap>,
    disabled: bool,
    trigger: Hotkey,
    matcher: Matcher,
    hold: HoldGuard,
    pending: Vec<(Signal, u64)>,
    machine: Machine,
    system: System,
    source_dirty: bool,
    _observer: Observer,
    menu: Option<menu::Menu>,
    guide: Option<setup::Guide>,
    visits: setup::Visits,
    feedback: Feedback,
    frontmost: bool,
    timer: Timer,
}

thread_local! { static STATE: RefCell<Option<App>> = const { RefCell::new(None) }; }

// AppKit may synchronously deliver a notification inside another callback.
// Never keep a RefCell borrow across a modal AppKit call.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    STATE.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

impl App {
    fn new(mtm: MainThreadMarker, paths: Paths, log: Option<Log>, smoke: bool) -> Self {
        let stamp = paths.stamp();
        let parsed = if smoke {
            Ok(Config::default())
        } else {
            Config::read(&paths.config)
        };
        let valid = parsed.is_ok();
        let cfg = parsed.unwrap_or_default();
        let (trigger, voice) = cfg.bindings().expect("validated bindings");
        let inputs = Inputs::new(mtm, paths.home.clone());
        let system = System {
            keys: None,
            job: None,
            inputs,
            voice,
            sender: Sender::default(),
        };
        let visits = if !smoke && setup::in_applications(&paths.bundle, &paths.home) {
            setup::Visits::load(&paths.permission_visits)
        } else {
            setup::Visits::default()
        };
        Self {
            mtm,
            paths,
            log,
            cfg,
            stamp,
            valid,
            config_error: !valid,
            login_error: None,
            credential_error: None,
            escape_down: false,
            available: false,
            access: Permissions::check(),
            paused: false,
            sleeping: false,
            dialog: false,
            smoke,
            start: Instant::now(),
            check_at: 0,
            tap: None,
            disabled: false,
            trigger,
            matcher: Matcher::default(),
            hold: HoldGuard::default(),
            pending: Vec::new(),
            machine: Machine::default(),
            system,
            source_dirty: false,
            _observer: Observer::new(mtm),
            menu: None,
            guide: None,
            visits,
            feedback: Feedback::new(mtm),
            frontmost: false,
            timer: Timer::default(),
        }
    }
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn interrupt(&mut self) {
        self.pending.clear();
        self.matcher = Matcher::default();
        self.hold.reset();
        self.machine.interrupt(&mut self.system);
        self.feedback.clear();
    }
    fn close_tap(&mut self) {
        self.interrupt();
        self.escape_down = false;
        self.tap = None;
    }
    fn detect(&mut self) {
        self.available = match self.cfg.backend {
            Backend::Asr => self.system.keys.is_some(),
            Backend::Wetype => true,
            Backend::Ime => self
                .system
                .inputs
                .target("", &self.cfg.input_source_id)
                .is_ok(),
        };
    }
    fn refresh(&mut self) {
        self.access = Permissions::check();
        self.update_visits(|visits, access| visits.clear_granted(access));
        if self.disabled || self.tap.as_ref().is_some_and(|t| !t.live()) {
            self.close_tap();
            self.disabled = false;
            warn!("rebuilding disabled event tap");
        }
        let wanted = self.valid
            && !self.smoke
            && !self.paused
            && !self.sleeping
            && !self.dialog
            && self.access.ready_for(self.cfg.backend.direct())
            && self.available;
        if !wanted && self.tap.is_some() {
            self.close_tap();
        }
        if wanted && self.tap.is_none() {
            self.tap = Tap::install();
            if self.tap.is_some() {
                info!("event tap installed");
            } else {
                warn!("event tap unavailable");
            }
        }
    }
    fn preferences(&mut self) {
        self.credential_error = None;
        self.system.keys = None;
        if let Some(log) = &self.log {
            log.level(&self.cfg.log_level);
        }
        if !self.smoke && self.valid {
            if self.cfg.backend == Backend::Asr {
                match platform::credentials::load() {
                    Ok(keys) => self.system.keys = keys,
                    Err(e) => self.credential_error = Some(e),
                }
            }
            self.login_error = platform::login(self.cfg.launch_at_login).err();
            if self.login_error.is_some() {
                warn!("login item needs attention");
            }
        }
        self.detect();
        self.refresh();
    }
    fn reload(&mut self) -> Result<(), String> {
        self.stamp = self.paths.stamp();
        let cfg = match Config::read(&self.paths.config) {
            Ok(cfg) => cfg,
            Err(e) => {
                self.config_error = true;
                warn!("invalid config, retaining previous settings");
                return Err(e);
            }
        };
        let (trigger, voice) = cfg.bindings()?;
        self.interrupt();
        self.trigger = trigger;
        self.system.voice = voice;
        self.cfg = cfg;
        self.config_error = false;
        self.valid = true;
        self.machine.error = None;
        self.preferences();
        info!("configuration applied");
        Ok(())
    }

    fn status(&self) -> (&'static str, menu::Icon) {
        use menu::Icon::{Brand, Symbol};
        const WARN: menu::Icon = Symbol("exclamationmark.triangle");
        if self.paused {
            return ("已暂停", Symbol("pause.circle"));
        }
        if self.config_error {
            return ("配置错误，请检查文件", WARN);
        }
        if !self.available {
            if self.cfg.backend == Backend::Asr {
                return (
                    self.credential_error
                        .unwrap_or("请打开语音识别设置，填写密钥"),
                    WARN,
                );
            }
            return ("未找到可用的豆包输入法", WARN);
        }
        if !self.access.ready_for(self.cfg.backend.direct()) {
            return ("需要系统权限", Symbol("lock"));
        }
        if self.tap.is_none() {
            return ("监听未就绪", WARN);
        }
        match self.machine.phase() {
            Phase::Idle => {
                if let Some(error) = self.machine.error {
                    return (error, WARN);
                }
                if self.login_error.is_some() {
                    return ("请检查登录项", WARN);
                }
                ("就绪", Brand)
            }
            Phase::Armed => ("等待长按", Brand),
            Phase::Recording if self.system.job.as_ref().is_some_and(|j| !j.started()) => {
                ("准备麦克风", Symbol("ellipsis"))
            }
            Phase::Recording if self.system.job.as_ref().is_some_and(|j| j.editor_delayed()) => {
                if self.machine.latched() {
                    (
                        "免按录音中 · 等待输入框，再按结束",
                        Symbol("mic.circle.fill"),
                    )
                } else {
                    ("录音中 · 等待输入框", Symbol("mic.fill"))
                }
            }
            Phase::Recording if self.system.job.as_ref().is_some_and(|job| job.live()) => {
                if self.machine.latched() {
                    ("免按录音中 · 实时输入，再按结束", Symbol("mic.circle.fill"))
                } else {
                    ("录音中 · 实时输入", Symbol("mic.fill"))
                }
            }
            Phase::Recording if self.machine.latched() => {
                ("免按录音中，再按一次结束", Symbol("mic.circle.fill"))
            }
            Phase::Recording if self.cfg.output == tingkey::config::Output::Unicode => {
                ("录音中 · 松手后输入", Symbol("mic.fill"))
            }
            Phase::Recording => ("录音中", Symbol("mic.fill")),
            Phase::Tail => ("正在收尾", Symbol("mic.fill")),
            Phase::Transcribing
                if self
                    .system
                    .job
                    .as_ref()
                    .is_some_and(|j| j.waiting_for_release()) =>
            {
                ("请松开修饰键", Symbol("keyboard"))
            }
            Phase::Transcribing => ("正在识别", Symbol("ellipsis")),
            Phase::Switching | Phase::Settling => ("正在切换输入法", Symbol("ellipsis")),
            Phase::Gap | Phase::Warmup | Phase::StartingTap => ("准备语音输入", Symbol("ellipsis")),
            Phase::Speaking if self.machine.latched() => {
                ("免按中，再按一次结束", Symbol("mic.circle.fill"))
            }
            Phase::Speaking => ("语音键已触发", Symbol("mic.fill")),
            Phase::StoppingTap | Phase::Committing => ("等待文字提交", Symbol("ellipsis")),
            Phase::CancellingSwitch => ("取消中", Symbol("ellipsis")),
            Phase::Restoring => ("正在恢复输入法", Symbol("ellipsis")),
        }
    }
    fn render(&mut self) {
        let (state, icon) = self.status();
        if let Some(menu) = &self.menu {
            menu.update(state, icon, self.paused, self.cfg.launch_at_login);
        }
        let now = self.now();
        if self.sleeping || self.paused || self.dialog || self.smoke {
            self.feedback.clear();
        } else if self.machine.streaming()
            && let Some(job) = &self.system.job
        {
            let cue = match self.machine.phase() {
                Phase::Recording if !job.started() => Cue::Starting,
                Phase::Recording => Cue::Recording {
                    live: job.live(),
                    delayed: job.editor_delayed(),
                    latched: self.machine.latched(),
                    output: self.cfg.output,
                },
                Phase::Transcribing if job.waiting_for_release() => Cue::ReleaseKeys,
                _ => Cue::Processing,
            };
            self.feedback.show(cue, now);
        } else if let Some(error) = self.machine.error {
            self.feedback.show(Cue::Error(error), now);
        } else {
            self.feedback.dismiss(now);
        }
        if let Some(guide) = self.guide.as_ref().filter(|g| g.visible()) {
            guide.update(&self.setup_state());
        }
    }
    fn setup_state(&self) -> setup::State<'_> {
        setup::State {
            config: &self.cfg,
            access: self.access,
            available: self.available,
            config_error: self.config_error,
            credential_error: self.credential_error,
            tap_live: self.tap.is_some(),
            paused: self.paused,
            installed: setup::in_applications(&self.paths.bundle, &self.paths.home),
            visits: self.visits,
        }
    }
    fn update_visits(&mut self, change: impl FnOnce(&mut setup::Visits, Permissions)) {
        let previous = self.visits;
        change(&mut self.visits, self.access);
        if previous != self.visits && self.visits.save(&self.paths.permission_visits).is_err() {
            warn!("unable to save setup permission reminder");
        }
    }
    fn show_guide(&mut self) {
        if self.smoke || self.dialog {
            return;
        }
        self.interrupt();
        self.detect();
        self.refresh();
        if let Some(guide) = &self.guide {
            guide.update(&self.setup_state());
            guide.show();
            self.frontmost = guide.focused();
        }
        self.render();
        self.schedule();
    }
    fn dismiss_guide(&self) {
        if self.setup_state().ready() && fs::write(&self.paths.completed, b"1\n").is_err() {
            warn!("unable to save setup completion");
        }
        if let Some(guide) = &self.guide {
            guide.hide();
        }
    }
    fn check_guide(&mut self) {
        if !self.smoke && !self.dialog && self.guide.as_ref().is_some_and(|g| g.visible()) {
            self.detect();
            self.refresh();
            self.render();
            self.schedule();
        }
    }
    fn schedule(&mut self) {
        if self.sleeping {
            return;
        }
        let now = self.now();
        let mut at = self.check_at;
        if let Some(due) = self.feedback.deadline() {
            at = at.min(due);
        }
        if let Some(due) = self.machine.deadline() {
            at = at.min(due);
        }
        if self.machine.needs_hold() {
            at = at.min(now + 500);
        }
        if let Some(job) = self.system.job.as_ref().filter(|j| j.confirming()) {
            // Back off once the fast acknowledgement window has elapsed.
            at = at.min(now + if job.editor_delayed() { 200 } else { 24 });
        }
        if self
            .system
            .job
            .as_ref()
            .is_some_and(|j| j.waiting_for_release())
        {
            at = at.min(now + 100);
        }
        self.timer.arm(at.saturating_sub(now));
    }
    fn drive(&mut self) {
        let now = self.now();
        self.feedback.expire(now);
        let before = self.status();
        let access_before = self.access;
        if now >= self.check_at || self.disabled {
            // Stat only; editor save-by-rename is supported. Defer application
            // during an active session so key-up always uses the original chord.
            if self.machine.can_start()
                && self.pending.is_empty()
                && !self.dialog
                && self.paths.stamp() != self.stamp
            {
                let _ = self.reload();
                self.render();
            }
            self.refresh();
            self.check_at = now + 2500;
        }
        if self.source_dirty {
            self.source_dirty = false;
            self.machine
                .source_changed(now, &self.cfg, &mut self.system);
        }
        for (signal, when) in self.pending.drain(..) {
            if signal == Signal::Press {
                self.hold.reset();
            }
            self.machine
                .handle(signal, when, &self.cfg, &mut self.system);
        }
        if self.machine.needs_hold() {
            let evidence = platform::hold_evidence(&self.trigger);
            let armed = self.machine.phase() == Phase::Armed;
            let due = self.machine.deadline().is_some_and(|t| now >= t);
            let held = self.hold.still_held(self.matcher.active(), evidence);
            if armed && due {
                debug!(?evidence, held, "checking trigger hold");
            }
            if (!armed || due) && !held {
                // A lost key-up must neither start a voice nor count as a tap.
                let signal = if self.machine.phase() == Phase::Armed {
                    Signal::Other
                } else {
                    Signal::Release
                };
                self.matcher.reset();
                self.machine
                    .handle(signal, now, &self.cfg, &mut self.system);
            }
        }
        self.machine.tick(now, &self.cfg, &mut self.system);
        if let Some(result) = self
            .system
            .job
            .as_mut()
            .and_then(|job| job.poll(self.machine.phase() == Phase::Transcribing))
        {
            self.system.job = None;
            // A cancelled job can finish clearing its draft asynchronously.
            // Only a successful final delivery warrants a completion mark.
            if result.is_ok() && self.machine.phase() == Phase::Transcribing {
                self.feedback.show(Cue::Done(self.cfg.output), self.now());
            }
            self.machine.asr_done(result);
        }
        if self.status() != before || self.access != access_before {
            self.render();
        }
        self.schedule();
    }
}

pub fn animate() {
    with(|a| {
        let levels = a.system.job.as_ref().map_or([0; 4], |job| job.levels());
        a.feedback.animate(a.now(), levels);
    });
}

pub fn recording_changed() {
    with(|a| {
        if !a.sleeping && a.system.job.is_some() {
            a.render();
            a.timer.arm(0);
        }
    });
}

pub fn result_ready() {
    // Already on the main queue. Drive the current session immediately,
    // processing queued cancellations first. No need to redraw the menu and
    // panel before each revision or wait for an additional timer callback.
    with(|a| {
        if !a.sleeping && a.system.job.is_some() {
            a.drive();
        }
    });
}

pub fn key(code: u16, down: bool, mut flags: u64, repeat: bool) -> Filter {
    with(|a| {
        if a.tap.is_none() || a.disabled || a.frontmost {
            return Filter::Pass;
        }
        if code == 53 && a.escape_down {
            a.escape_down = down;
            if !down || repeat {
                return Filter::Swallow;
            }
            a.escape_down = false;
        }
        // While latched, the synthetic Option flag can accompany the real
        // trigger. Remove only the synthetic side, leaving the other side intact.
        if a.system.sender.held() && a.trigger.keys().contains(&code) {
            for &k in a.system.voice.keys() {
                let bits = modifier_flags(k);
                if bits != 0 && !platform::physical(k) {
                    flags &= !bits;
                    let other = match k {
                        54 => 55,
                        55 => 54,
                        56 => 60,
                        60 => 56,
                        58 => 61,
                        61 => 58,
                        59 => 62,
                        62 => 59,
                        _ => continue,
                    };
                    if flags & modifier_flags(other) & 0xffff != 0 {
                        flags |= modifier_flags(other);
                    }
                }
            }
        }
        let decision = a.matcher.process(&a.trigger, code, down, flags, repeat);
        if let Some(signal) = decision.signal
            && (signal == Signal::Press || a.machine.interested() || !a.pending.is_empty())
        {
            if signal != Signal::Other || a.pending.last().is_none_or(|e| e.0 != signal) {
                a.pending.push((signal, a.now()));
                if a.pending.len() == 1 {
                    a.timer.arm(0);
                }
            }
            if signal == Signal::Escape && a.machine.streaming() {
                a.escape_down = true;
                return Filter::Swallow;
            }
            if signal == Signal::Escape
                && matches!(
                    a.machine.phase(),
                    Phase::Speaking | Phase::StartingTap | Phase::Warmup
                )
            {
                return Filter::PlainEscape;
            }
        }
        if decision.swallow {
            Filter::Swallow
        } else {
            Filter::Pass
        }
    })
    .unwrap_or(Filter::Pass)
}
pub fn tap_disabled() {
    with(|a| {
        a.disabled = true;
        a.timer.arm(0);
    });
}
pub fn source_changed(enabled: bool) {
    with(|a| {
        if a.cfg.backend.direct() {
            return;
        }
        if enabled {
            a.detect();
            a.refresh();
            a.render();
        }
        if a.machine.interested() {
            a.source_dirty = true;
            a.timer.arm(0);
        }
    });
}
pub fn wake() {
    let quit = with(|a| {
        if platform::exiting() {
            return Some(a.mtm);
        }
        if a.smoke {
            let verified = a.menu.as_ref().is_some_and(menu::Menu::smoke)
                && menu::check_form(a.mtm, &a.cfg)
                && a.guide.as_ref().is_some_and(|g| g.smoke(&a.cfg))
                && a.feedback.smoke();
            if !verified {
                eprintln!("AppKit 菜单或使用引导验证失败");
                std::process::exit(1);
            }
            println!(
                "AppKit menu and run loop OK · setup assistant OK · feedback OK · no microphone or network used"
            );
            return Some(a.mtm);
        }
        a.drive();
        None
    })
    .flatten();
    if let Some(mtm) = quit {
        NSApplication::sharedApplication(mtm).terminate(None);
    }
}

fn action(tag: isize, mtm: MainThreadMarker) {
    if matches!(tag, menu::GUIDE | menu::PERMISSIONS) {
        with(App::show_guide);
        return;
    }
    if tag == menu::QUIT {
        NSApplication::sharedApplication(mtm).terminate(None);
        return;
    }
    if tag == menu::PAUSE {
        with(|a| {
            a.paused = !a.paused;
            a.refresh();
            a.render();
            a.schedule();
        });
        return;
    }
    let Some((cfg, path, log)) = with(|a| {
        a.dialog = true;
        a.close_tap();
        (a.cfg.clone(), a.paths.config.clone(), a.paths.log.clone())
    }) else {
        return;
    };
    let result = match tag {
        menu::ASR => menu::recognition(mtm, &cfg, &path),
        menu::SHORTCUTS => {
            menu::shortcuts(mtm, &cfg).map(|values| config::update(&path, &values).map(|_| ()))
        }
        menu::LOGIN => Some(
            config::update(&path, &[("launch_at_login", (!cfg.launch_at_login).into())])
                .map(|_| ()),
        ),
        menu::RELOAD => Some(Ok(())),
        menu::DETECT => {
            if let Some(report) = with(|a| {
                a.detect();
                a.system.inputs.diagnosis(&cfg)
            }) {
                menu::message(mtm, "豆包输入法", &report);
            }
            None
        }
        menu::CONFIG => {
            menu::open(mtm, &path);
            None
        }
        menu::LOG => {
            menu::open(mtm, &log);
            None
        }
        menu::ABOUT => {
            menu::message(
                mtm,
                concat!("TingKey · 听键  ", env!("CARGO_PKG_VERSION")),
                "按住说话，松手成字。\n\n直连模式会将麦克风音频与热词发送给火山引擎识别；微信输入法直连会把音频发送给微信输入法识别服务。听键不保存录音或识别历史。兼容模式由已安装的豆包输入法识别。",
            );
            None
        }
        _ => None,
    };
    if let Some(result) = result {
        let outcome =
            result.and_then(|_| with(App::reload).unwrap_or_else(|| Err("应用正在退出".into())));
        if let Err(e) = outcome {
            menu::message(mtm, "无法应用配置", &e);
        } else if let Some(e) = with(|a| a.login_error.clone()).flatten() {
            menu::message(mtm, "登录项需要处理", &e);
        } else if tag == menu::RELOAD {
            menu::message(mtm, "已重新加载配置", "新的快捷键与时间设置已生效。");
        }
    }
    with(|a| {
        a.dialog = false;
        a.refresh();
        a.render();
        a.schedule();
    });
}

fn reveal_bundle(path: &std::path::Path) {
    let url = NSURL::fileURLWithPath(&objc2_foundation::NSString::from_str(
        &path.to_string_lossy(),
    ));
    NSWorkspace::sharedWorkspace()
        .activateFileViewerSelectingURLs(&objc2_foundation::NSArray::from_retained_slice(&[url]));
}

fn restart_for_permissions(mtm: MainThreadMarker) {
    let should_restart = with(|a| {
        if a.smoke || a.dialog || !a.machine.can_start() || a.system.job.is_some() {
            return false;
        }
        // Permissions may have become effective since the last frame.
        a.check_guide();
        if !a.setup_state().can_restart() {
            return false;
        }
        a.dialog = true;
        a.close_tap();
        true
    });
    if should_restart == Some(true) {
        platform::relaunch::start(|launched| {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            if launched {
                NSApplication::sharedApplication(mtm).terminate(None);
            } else {
                menu::message(
                    mtm,
                    "听键未能自动重启",
                    "请在菜单栏退出听键，再从「应用程序」打开 TingKey。",
                );
                with(|a| {
                    a.dialog = false;
                    a.refresh();
                    a.render();
                    a.schedule();
                });
            }
        });
    } else if should_restart == Some(false) && with(|a| a.system.job.is_some()) == Some(true) {
        menu::message(mtm, "正在识别", "请等本次输入结束后再重启听键。");
    }
}

fn setup_action(tag: isize, mtm: MainThreadMarker) {
    if let Some(permission) = setup::permission(tag) {
        let access = Permissions::check();
        let Some(asr) = with(|a| {
            if !a.smoke && a.setup_state().installed && !access.allows(permission) {
                // Save before the system prompt can quit and reopen us.
                a.update_visits(|visits, _| visits.visit(permission));
            }
            a.cfg.backend.direct()
        }) else {
            return;
        };
        // The OS can run a nested event loop while asking. Release STATE first.
        if let Some(link) = access.request(permission, asr) {
            menu::visit(mtm, link);
        }
        with(App::check_guide);
        return;
    }
    match tag {
        setup::DONE => {
            with(|a| a.dismiss_guide());
        }
        setup::CHECK => {
            let result = with(|a| {
                // A manual recheck also covers people who opened Settings
                // themselves. Automatic refresh never advances the advice.
                if !a.smoke && a.setup_state().installed && !a.visits.pending() {
                    let current = Permissions::check();
                    a.update_visits(|visits, _| {
                        for p in [
                            platform::Permission::Accessibility,
                            platform::Permission::Listen,
                        ] {
                            if !current.allows(p) {
                                visits.visit(p);
                            }
                        }
                    });
                }
                if a.config_error || !a.available || a.stamp != a.paths.stamp() {
                    a.reload()
                } else {
                    Ok(())
                }
            });
            if let Some(Err(e)) = result {
                menu::message(mtm, "无法重新加载配置", &e);
            }
            with(App::check_guide);
        }
        setup::RESTART => restart_for_permissions(mtm),
        setup::HELP => menu::visit(mtm, setup::DOCS),
        setup::REVEAL | setup::LOCATE => {
            if let Some(bundle) = with(|a| a.paths.bundle.clone()) {
                reveal_bundle(&bundle);
                if tag == setup::REVEAL {
                    NSApplication::sharedApplication(mtm).terminate(None);
                }
            }
        }
        menu::ASR | menu::SHORTCUTS | menu::CONFIG => action(tag, mtm),
        _ => {}
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements. All action and
    // notification selectors below are used on the main run loop.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _notification: &NSNotification) {
            self.subscribe();
            with(|a| {
                a.menu = Some(menu::Menu::install(self.mtm(), self));
                a.guide = Some(setup::Guide::new(self.mtm(),self));
                let returning = a.visits.pending() || platform::relaunch::requested();
                a.preferences();
                a.render();
                a.check_at = a.now() + 2500;
                if a.smoke {
                    a.timer.arm(250);
                } else {
                    if returning || a.setup_state().should_open(a.paths.completed.is_file()){
                        a.show_guide();
                    }
                    a.schedule();
                }
                info!(available = a.available, ready = a.access.ready_for(a.cfg.backend.direct()), "TingKey started");
            });
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self,_sender:&NSApplication,_visible:bool)->bool{
            with(App::show_guide);
            false
        }

        #[unsafe(method(applicationDidBecomeActive:))]
        fn activated(&self,_notification:&NSNotification){
            with(|a|{a.frontmost=true; a.check_guide();});
        }

        #[unsafe(method(applicationDidResignActive:))]
        fn deactivated(&self,_notification:&NSNotification){
            with(|a|a.frontmost=false);
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn terminating(&self, _notification: &NSNotification) {
            unsafe { NSWorkspace::sharedWorkspace().notificationCenter().removeObserver(self); }
            with(|a| {
                a.timer.cancel();
                a.close_tap();
                info!("TingKey stopped");
            });
        }
    }

    impl Delegate {
        #[unsafe(method(menuAction:))]
        fn menu_action(&self, sender: &NSMenuItem) {
            action(sender.tag(), self.mtm());
        }

        #[unsafe(method(setupAction:))]
        fn setup_action(&self, sender:&NSButton){
            setup_action(sender.tag(),self.mtm());
        }

        #[unsafe(method(willSleep:))]
        fn sleep(&self, _notification: &NSNotification) {
            with(|a| {
                a.sleeping = true;
                a.timer.cancel();
                a.close_tap();
            });
        }

        #[unsafe(method(didWake:))]
        fn resume(&self, _notification: &NSNotification) {
            with(|a| {
                a.sleeping = false;
                a.close_tap();
                a.detect();
                a.refresh();
                a.render();
                a.schedule();
            });
        }

        #[unsafe(method(displayOptionsChanged:))]
        fn display_options_changed(&self, _notification: &NSNotification) {
            with(|a| a.feedback.refresh_motion(a.now()));
        }

        #[unsafe(method(focusChanged:))]
        fn focus_changed(&self, _notification: &NSNotification) {
            with(|a| {
                if !a.machine.interested() && a.pending.is_empty() {
                    return;
                }
                a.pending.clear();
                a.matcher.reset();
                a.machine.handle(Signal::Escape, a.now(), &a.cfg, &mut a.system);
                a.render();
                a.schedule();
            });
        }
    }
);

impl Delegate {
    fn subscribe(&self) {
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // All selectors accept one NSNotification. The delegate stays retained
        // until termination, when the observer registrations are removed.
        unsafe {
            for (name, selector) in [
                (NSWorkspaceWillSleepNotification, sel!(willSleep:)),
                (
                    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
                    sel!(displayOptionsChanged:),
                ),
                (
                    NSWorkspaceSessionDidResignActiveNotification,
                    sel!(willSleep:),
                ),
                (NSWorkspaceDidWakeNotification, sel!(didWake:)),
                (
                    NSWorkspaceSessionDidBecomeActiveNotification,
                    sel!(didWake:),
                ),
                (
                    NSWorkspaceDidActivateApplicationNotification,
                    sel!(focusChanged:),
                ),
            ] {
                center.addObserver_selector_name_object(self, selector, Some(name), None);
            }
        }
    }
}

pub fn run(mtm: MainThreadMarker, paths: Paths, smoke: bool) -> io::Result<()> {
    let mut lock = None;
    let mut log = None;
    if !smoke {
        if setup::on_installer(&paths.bundle) {
            let app = NSApplication::sharedApplication(mtm);
            app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            menu::message(
                mtm,
                "先将听键拖到「应用程序」",
                "请在访达中把 TingKey.app 拖到「应用程序」文件夹，再从那里打开。首次启动会引导你设置语音识别和系统权限。",
            );
            if paths.bundle.starts_with("/Volumes") {
                reveal_bundle(&paths.bundle);
            }
            return Ok(());
        }
        platform::watch_exit();
        config::ensure_file(&paths.config)?;
        let file = File::create(paths.config.with_extension("lock"))?;
        match platform::relaunch::lock(mtm, &file) {
            Ok(()) => lock = Some(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                let app = NSApplication::sharedApplication(mtm);
                app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
                menu::message(
                    mtm,
                    "听键已在运行",
                    "请从屏幕顶部菜单栏的听键图标打开「使用引导」。如果正在切换版本，请先在菜单中退出旧版，再打开新安装的 TingKey。",
                );
                return Ok(());
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
        log = Some(Log::open(&paths.log)?);
    }
    objc2::rc::autoreleasepool(|_| {
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(mtm), init] };
        app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        STATE.with(|state| state.replace(Some(App::new(mtm, paths, log, smoke))));
        app.run();
        app.setDelegate(None);
        STATE.with(|state| state.replace(None));
    });
    drop(lock);
    Ok(())
}
