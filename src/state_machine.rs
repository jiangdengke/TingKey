//! All time values are monotonic milliseconds. Exactly one phase owns a deadline.
//! A stale timer always consults the current deadline before doing any work.
use crate::{
    config::Config,
    hotkey::Signal,
    voice::{Activation, Strategy, Target},
};
use tracing::{debug, warn};

pub fn timeout_message(retained: bool) -> &'static str {
    if retained {
        "识别超时，已保留当前文字"
    } else {
        "识别超时，请检查网络后重试"
    }
}

pub trait Bridge {
    fn record(&mut self, cfg: &Config) -> Result<(), &'static str>;
    fn end_recording(&mut self);
    /// Only explicit Escape may undo text in another application.
    fn cancel_recording(&mut self);
    /// Disconnect the worker. Return true only for verified, retained text.
    fn abandon_recording(&mut self) -> bool;
    fn current(&self) -> Option<String>;
    fn target(&self, current: &str, requested: &str) -> Result<Target, &'static str>;
    fn select(&self, id: &str) -> bool;
    fn press(&mut self) -> bool;
    /// Idempotent, also releases a partially constructed chord.
    fn release(&mut self);
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Armed,
    Recording,
    Tail,
    Transcribing,
    Switching,
    CancellingSwitch,
    Settling,
    Warmup,
    Gap,
    StartingTap,
    Speaking,
    StoppingTap,
    Committing,
    Restoring,
}

struct Session {
    previous: String,
    target: String,
    strategy: Strategy,
    latched: bool,
    global: bool,
    saw_target: bool,
}

#[derive(Default)]
pub struct Machine {
    hands_free: bool,
    phase: Phase,
    due: Option<u64>,
    first_up: Option<u64>,
    session: Option<Session>,
    pub error: Option<&'static str>,
}

impl Machine {
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn deadline(&self) -> Option<u64> {
        self.due
    }
    pub fn latched(&self) -> bool {
        self.hands_free || self.session.as_ref().is_some_and(|s| s.latched)
    }
    pub fn streaming(&self) -> bool {
        matches!(
            self.phase,
            Phase::Recording | Phase::Tail | Phase::Transcribing
        )
    }
    pub fn asr_done(&mut self, result: Result<(), &'static str>) {
        if self.streaming() {
            match result {
                Ok(()) => self.clear(),
                Err(message) => self.fail(message),
            }
        }
    }
    pub fn needs_hold(&self) -> bool {
        !self.latched()
            && matches!(
                self.phase,
                Phase::Armed
                    | Phase::Recording
                    | Phase::Switching
                    | Phase::Settling
                    | Phase::Warmup
                    | Phase::Gap
                    | Phase::StartingTap
                    | Phase::Speaking
            )
    }
    pub fn can_start(&self) -> bool {
        self.phase == Phase::Idle
    }
    pub fn interested(&self) -> bool {
        self.phase != Phase::Idle || self.first_up.is_some()
    }

    fn enter(&mut self, phase: Phase, due: Option<u64>) {
        debug!(?phase, "session phase");
        self.phase = phase;
        self.due = due;
    }
    fn clear(&mut self) {
        self.hands_free = false;
        self.session = None;
        self.first_up = None;
        self.enter(Phase::Idle, None);
    }
    fn fail(&mut self, message: &'static str) {
        warn!(message);
        self.error = Some(message);
        self.clear();
    }

    pub fn handle(&mut self, signal: Signal, now: u64, cfg: &Config, io: &mut impl Bridge) {
        use Signal::*;
        match (self.phase, signal) {
            (Phase::Idle, Press) => {
                self.error = None;
                if self
                    .first_up
                    .is_some_and(|t| now.saturating_sub(t) > cfg.double_click_ms)
                {
                    self.first_up = None;
                }
                self.enter(Phase::Armed, Some(now + cfg.hold_threshold_ms));
            }
            (Phase::Armed, Release) => {
                // The second press must also be short. Pressing Command+C after a
                // tap must not transiently start a hands-free session.
                if !cfg.hands_free || self.due.is_some_and(|d| now >= d) {
                    self.clear();
                } else if self.first_up.take().is_some() {
                    self.start(true, now, cfg, io);
                } else {
                    self.first_up = Some(now);
                    self.enter(Phase::Idle, Some(now + cfg.double_click_ms));
                }
            }
            (Phase::Idle | Phase::Armed, Escape | Other) => self.clear(),
            (Phase::Recording | Phase::Tail | Phase::Transcribing, Escape) => {
                io.cancel_recording();
                self.clear();
            }
            (Phase::Tail | Phase::Transcribing, _) => {}
            (
                Phase::Committing | Phase::CancellingSwitch | Phase::StoppingTap | Phase::Restoring,
                _,
            ) => {}
            (_, Release) if self.latched() => {}
            (_, Press) if !self.latched() => {}
            (_, Other) if self.latched() => {}
            (Phase::Recording, Other) => {
                io.abandon_recording();
                self.clear();
            }
            (Phase::Recording, _) => {
                // A late release cannot extend the five-minute capture limit.
                let tail = now + cfg.stop_delay_ms;
                self.enter(Phase::Tail, Some(self.due.unwrap_or(tail).min(tail)));
            }
            (_, signal) => self.stop(signal == Escape, now, cfg, io),
        }
    }

    fn start(&mut self, latched: bool, now: u64, cfg: &Config, io: &mut impl Bridge) {
        self.first_up = None;
        if cfg.backend.direct() {
            return match io.record(cfg) {
                Ok(()) => {
                    self.hands_free = latched;
                    self.enter(Phase::Recording, Some(now + 300_000));
                }
                Err(error) => self.fail(error),
            };
        }
        let Some(previous) = io.current() else {
            return self.fail("无法读取当前输入法");
        };
        let target = match io.target(&previous, &cfg.input_source_id) {
            Ok(t) => t,
            Err(e) => return self.fail(e),
        };
        let strategy = cfg
            .voice_strategy
            .resolve(target.version.as_deref(), cfg.activation);
        let global = cfg.activation == Activation::Global;
        let at_target = previous == target.id;
        self.session = Some(Session {
            previous,
            target: target.id,
            strategy,
            latched,
            global,
            saw_target: at_target,
        });
        debug!(?strategy, global, latched, "starting session");
        if global || at_target {
            self.begin_voice(now, cfg, io);
            return;
        }
        self.enter(Phase::Switching, Some(now + cfg.switch_timeout_ms));
        if !io.select(&self.session.as_ref().unwrap().target) {
            self.fail("系统拒绝切换输入法");
            return;
        }
        self.source_changed(now, cfg, io);
    }

    /// Re-read the source rather than trusting an ID in an asynchronous notification.
    pub fn source_changed(&mut self, now: u64, cfg: &Config, io: &mut impl Bridge) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let Some(id) = io.current() else { return };
        if self.phase == Phase::Restoring {
            // A third source here is also authoritative. Do not select again.
            if id != session.target {
                self.clear();
            }
            return;
        }
        if id == session.target {
            session.saw_target = true;
            match self.phase {
                Phase::Switching => self.enter(Phase::Settling, Some(now + cfg.settle_ms)),
                Phase::CancellingSwitch => self.finish(io, Some(now + cfg.switch_timeout_ms)),
                _ => {}
            }
        } else if id != session.previous || session.saw_target {
            // Someone else owns the source now. Never switch it back or send
            // a toggle into the newly focused input method.
            io.release();
            self.clear();
        }
    }

    fn still_ours(&self, io: &impl Bridge) -> bool {
        self.session.as_ref().is_some_and(|s| {
            io.current()
                .is_some_and(|id| id == s.target || (s.global && !s.saw_target && id == s.previous))
        })
    }

    fn begin_voice(&mut self, now: u64, cfg: &Config, io: &mut impl Bridge) {
        if !self.still_ours(io) {
            self.fail("输入法已变化，未发送语音键");
            return;
        }
        if !io.press() {
            self.error = Some("无法发送语音按键");
            self.finish(io, Some(now + cfg.switch_timeout_ms));
            return;
        }
        match self.session.as_ref().unwrap().strategy {
            Strategy::WarmupHold if self.phase != Phase::Gap => {
                self.enter(Phase::Warmup, Some(now + cfg.tap_ms))
            }
            Strategy::Tap | Strategy::Toggle => {
                self.enter(Phase::StartingTap, Some(now + cfg.tap_ms))
            }
            _ => self.enter(Phase::Speaking, None),
        }
    }

    fn stop(&mut self, escape: bool, now: u64, cfg: &Config, io: &mut impl Bridge) {
        match self.phase {
            Phase::Switching => {
                // Selection can finish *after* a very early key-up.
                self.enter(Phase::CancellingSwitch, self.due);
                self.source_changed(now, cfg, io);
            }
            Phase::Settling | Phase::Gap | Phase::Warmup => {
                self.finish(io, Some(now + cfg.switch_timeout_ms))
            }
            Phase::StartingTap | Phase::Speaking => {
                io.release();
                if !escape
                    && self
                        .session
                        .as_ref()
                        .is_some_and(|s| s.strategy == Strategy::Toggle)
                    && self.still_ours(io)
                    && io.press()
                {
                    self.enter(Phase::StoppingTap, Some(now + cfg.tap_ms));
                } else {
                    self.enter(Phase::Committing, Some(now + cfg.restore_delay_ms));
                }
            }
            _ => {}
        }
    }

    pub fn tick(&mut self, now: u64, cfg: &Config, io: &mut impl Bridge) {
        if self.due.is_none_or(|t| now < t) {
            return;
        }
        match self.phase {
            Phase::Idle => self.first_up = None,
            Phase::Armed => self.start(false, now, cfg, io),
            Phase::Recording | Phase::Tail => {
                io.end_recording();
                self.enter(Phase::Transcribing, Some(now + 45_000));
            }
            Phase::Transcribing => {
                self.fail(timeout_message(io.abandon_recording()));
            }
            Phase::Switching => {
                self.source_changed(now, cfg, io);
                if self.phase == Phase::Switching {
                    self.fail("切换超时，未发送语音键");
                }
            }
            Phase::CancellingSwitch | Phase::Committing => {
                self.finish(io, Some(now + cfg.switch_timeout_ms))
            }
            Phase::Restoring => {
                self.source_changed(now, cfg, io);
                if self.phase == Phase::Restoring {
                    self.fail("未能确认输入法已恢复");
                }
            }
            Phase::Settling | Phase::Gap => self.begin_voice(now, cfg, io),
            Phase::Warmup => {
                io.release();
                self.enter(Phase::Gap, Some(now + cfg.warmup_gap_ms));
            }
            Phase::StartingTap => {
                io.release();
                self.enter(Phase::Speaking, None);
            }
            Phase::StoppingTap => {
                io.release();
                self.enter(Phase::Committing, Some(now + cfg.restore_delay_ms));
            }
            Phase::Speaking => {}
        }
        if self.phase == Phase::Idle {
            self.due = None;
        }
    }

    fn finish(&mut self, io: &mut impl Bridge, wait_until: Option<u64>) {
        io.release();
        if self.phase != Phase::Restoring
            && let Some(s) = &self.session
            && s.target != s.previous
            && io.current().as_ref() == Some(&s.target)
        {
            if !io.select(&s.previous) {
                self.fail("系统拒绝恢复输入法");
                return;
            }
            // TISSelectInputSource returning noErr only acknowledges the request.
            // Block a new session from snapshotting the transient voice source.
            if wait_until.is_some() && io.current().is_none_or(|id| id == s.target) {
                self.enter(Phase::Restoring, wait_until);
                return;
            }
        }
        self.clear();
    }

    /// Pause, sleep, event-tap failure and termination do not leave held keys.
    pub fn interrupt(&mut self, io: &mut impl Bridge) {
        if self.streaming() {
            io.abandon_recording();
            self.clear();
            return;
        }
        self.finish(io, None);
    }
}
