//! All AppKit, TIS and gesture state is serialized on the main run loop.
//! The tap only filters edges and queues semantic signals; I/O runs after it returns.
use crate::{
    logging::Log,
    menu,
    platform::{self, Filter, Inputs, Observer, Permissions, Sender, System, Tap, Timer},
};
use objc2::{MainThreadOnly, define_class, msg_send, rc::Retained, runtime::ProtocolObject, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSMenuItem, NSWorkspace,
    NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidWakeNotification,
    NSWorkspaceSessionDidBecomeActiveNotification, NSWorkspaceSessionDidResignActiveNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{MainThreadMarker, NSNotification, NSObject, NSObjectProtocol};
use std::{
    cell::RefCell,
    fs::{self, File},
    io,
    path::PathBuf,
    time::{Instant, SystemTime},
};
use tingkey::{
    config::{self, Config},
    hotkey::{Hotkey, Matcher, Signal, modifier_flags},
    state_machine::{Machine, Phase},
};
use tracing::{info, warn};

pub struct Paths {
    pub home: PathBuf,
    pub config: PathBuf,
    log: PathBuf,
}
impl Paths {
    pub fn new(home: PathBuf) -> Self {
        Self {
            config: home.join("Library/Application Support/TingKey/config.toml"),
            log: home.join("Library/Logs/TingKey/TingKey.log"),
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
    pending: Vec<(Signal, u64)>,
    machine: Machine,
    system: System,
    source_dirty: bool,
    _observer: Observer,
    menu: Option<menu::Menu>,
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
            inputs,
            voice,
            sender: Sender::default(),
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
            pending: Vec::new(),
            machine: Machine::default(),
            system,
            source_dirty: false,
            _observer: Observer::new(mtm),
            menu: None,
            timer: Timer::default(),
        }
    }
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn interrupt(&mut self) {
        self.pending.clear();
        self.matcher = Matcher::default();
        self.machine.interrupt(&mut self.system);
    }
    fn close_tap(&mut self) {
        self.interrupt();
        self.tap = None;
    }
    fn detect(&mut self) {
        self.available = self
            .system
            .inputs
            .target("", &self.cfg.input_source_id)
            .is_ok();
    }
    fn refresh(&mut self) {
        self.access = Permissions::check();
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
            && self.access.ready()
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
        if let Some(log) = &self.log {
            log.level(&self.cfg.log_level);
        }
        if !self.smoke && self.valid {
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

    fn status(&self) -> (&'static str, &'static str) {
        const WARN: &str = "exclamationmark.triangle";
        if self.paused {
            return ("已暂停", "pause.circle");
        }
        if self.config_error {
            return ("配置错误，请检查文件", WARN);
        }
        if !self.available {
            return ("未找到可用的豆包输入法", WARN);
        }
        if !self.access.ready() {
            return ("需要系统权限", "lock");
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
                ("就绪", "waveform")
            }
            Phase::Armed => ("等待长按", "waveform"),
            Phase::Switching | Phase::Settling => ("正在切换输入法", "ellipsis"),
            Phase::Gap | Phase::Warmup | Phase::StartingTap => ("准备语音输入", "ellipsis"),
            Phase::Speaking if self.machine.latched() => {
                ("免按中，再按一次结束", "mic.circle.fill")
            }
            Phase::Speaking => ("语音键已触发", "mic.fill"),
            Phase::StoppingTap | Phase::Committing => ("等待文字提交", "ellipsis"),
            Phase::CancellingSwitch => ("取消中", "ellipsis"),
            Phase::Restoring => ("正在恢复输入法", "ellipsis"),
        }
    }
    fn render(&self) {
        if let Some(menu) = &self.menu {
            let (state, icon) = self.status();
            menu.update(state, icon, self.paused, self.cfg.launch_at_login);
        }
    }
    fn schedule(&mut self) {
        if self.sleeping {
            return;
        }
        let now = self.now();
        let mut at = self.check_at;
        if let Some(due) = self.machine.deadline() {
            at = at.min(due);
        }
        if self.machine.needs_hold() {
            at = at.min(now + 500);
        }
        self.timer.arm(at.saturating_sub(now));
    }
    fn drive(&mut self) {
        let now = self.now();
        let before = self.status();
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
            self.machine
                .handle(signal, when, &self.cfg, &mut self.system);
        }
        let checking_hold = self.machine.phase() != Phase::Armed
            || self.machine.deadline().is_some_and(|t| now >= t);
        if checking_hold
            && self.machine.needs_hold()
            && !self.trigger.keys().iter().copied().all(platform::physical)
        {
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
        self.machine.tick(now, &self.cfg, &mut self.system);
        if self.status() != before {
            self.render();
        }
        self.schedule();
    }
}

pub fn key(code: u16, down: bool, mut flags: u64, repeat: bool) -> Filter {
    with(|a| {
        if a.tap.is_none() || a.disabled {
            return Filter::Pass;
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
            let verified = a.menu.as_ref().is_some_and(menu::Menu::ready);
            if !verified {
                eprintln!("AppKit 菜单安装失败");
                std::process::exit(1);
            }
            println!(
                "AppKit menu and run loop OK · {}",
                a.system.inputs.diagnosis(&a.cfg)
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
        menu::SHORTCUTS => {
            menu::shortcuts(mtm, &cfg).map(|values| config::update(&path, &values).map(|_| ()))
        }
        menu::LOGIN => Some(
            config::update(&path, &[("launch_at_login", (!cfg.launch_at_login).into())])
                .map(|_| ()),
        ),
        menu::RELOAD => Some(Ok(())),
        menu::PERMISSIONS => {
            menu::permissions(mtm, Permissions::check());
            None
        }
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
                "按住说话，松手成字。\n\nTingKey 使用已安装的豆包输入法，不采集声音、不保存输入内容。识别由豆包完成。",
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
                a.preferences();
                a.render();
                a.check_at = a.now() + 2500;
                if a.smoke {
                    a.timer.arm(250);
                } else {
                    a.schedule();
                }
                info!(available = a.available, ready = a.access.ready(), "TingKey started");
            });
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
        platform::watch_exit();
        config::ensure_file(&paths.config)?;
        let file = File::create(paths.config.with_extension("lock"))?;
        match file.try_lock() {
            Ok(()) => lock = Some(file),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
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
