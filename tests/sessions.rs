use std::cell::RefCell;
use tingkey::{
    config::{Backend, Config},
    hotkey::Signal::{self, *},
    state_machine::{
        Bridge, Machine,
        Phase::{self, *},
    },
    voice::*,
};

#[derive(Default)]
struct Fake {
    id: RefCell<String>,
    selected: RefCell<Vec<String>>,
    held: bool,
    edges: Vec<bool>,
    missing: bool,
    reject: bool,
    unavailable: bool,
    delayed_restore: bool,
    retained: bool,
    audio: Vec<&'static str>,
}
impl Bridge for Fake {
    fn record(&mut self, _: &Config) -> Result<(), &'static str> {
        if self.unavailable {
            return Err("mic unavailable");
        }
        self.audio.push("start");
        Ok(())
    }
    fn end_recording(&mut self) {
        self.audio.push("stop");
    }
    fn cancel_recording(&mut self) {
        self.audio.push("cancel");
    }
    fn abandon_recording(&mut self) -> bool {
        self.audio.push("abandon");
        self.retained
    }
    fn current(&self) -> Option<String> {
        Some(self.id.borrow().clone())
    }
    fn target(&self, _: &str, _: &str) -> Result<Target, &'static str> {
        if self.missing {
            return Err("missing");
        }
        Ok(Target {
            id: "voice".into(),
            version: Some("1.0.1".into()),
        })
    }
    fn select(&self, id: &str) -> bool {
        self.selected.borrow_mut().push(id.into());
        if id == "orig" && !self.delayed_restore && !self.reject {
            self.id.replace(id.into());
        }
        !self.reject
    }
    fn press(&mut self) -> bool {
        if self.unavailable {
            return false;
        }
        assert!(!self.held);
        self.edges.push(true);
        self.held = true;
        true
    }
    fn release(&mut self) {
        if self.held {
            self.edges.push(false);
            self.held = false;
        }
    }
}
struct Rig {
    m: Machine,
    io: Fake,
    c: Config,
    t: u64,
}
impl Rig {
    fn new() -> Self {
        let io = Fake {
            id: RefCell::new("orig".into()),
            ..Fake::default()
        };
        Self {
            m: Machine::default(),
            io,
            c: Config {
                backend: Backend::Ime,
                ..Config::default()
            },
            t: 0,
        }
    }
    fn send(&mut self, s: Signal) {
        self.m.handle(s, self.t, &self.c, &mut self.io);
    }
    fn advance(&mut self, ms: u64) {
        self.t += ms;
        self.m.tick(self.t, &self.c, &mut self.io);
    }
    fn change(&mut self, id: &str) {
        self.io.id.replace(id.into());
        self.m.source_changed(self.t, &self.c, &mut self.io);
    }
    fn phase(&self, p: Phase) {
        assert_eq!(self.m.phase(), p);
    }
    fn selections(&self, expected: &[&str]) {
        assert_eq!(self.io.selected.borrow().as_slice(), expected);
    }
    fn hold(&mut self) {
        self.send(Press);
        self.advance(self.c.hold_threshold_ms);
    }
    fn speaking(&mut self) {
        self.hold();
        self.change("voice");
        self.advance(self.c.settle_ms);
        self.phase(Speaking);
    }
    fn tap(&mut self) {
        self.send(Press);
        self.advance(30);
        self.send(Release);
    }
}

#[test]
fn confirmation_settle_commit_and_reentry() {
    let mut r = Rig::new();
    r.hold();
    r.phase(Switching);
    r.selections(&["voice"]);
    r.advance(180);
    assert!(r.io.edges.is_empty());
    r.change("voice");
    r.advance(r.c.settle_ms - 1);
    assert!(r.io.edges.is_empty());
    r.advance(1);
    assert!(r.io.held);
    r.send(Release);
    r.phase(Committing);
    assert!(!r.io.held);
    r.tap();
    r.advance(r.c.restore_delay_ms - 31);
    r.selections(&["voice"]);
    r.advance(1);
    r.phase(Idle);
    r.selections(&["voice", "orig"]);
    assert_eq!(r.io.edges, [true, false]);
}
#[test]
fn timeout_does_not_type() {
    let mut r = Rig::new();
    r.hold();
    r.advance(r.c.switch_timeout_ms);
    r.phase(Idle);
    assert!(r.m.error.is_some());
    r.change("voice");
    assert!(r.io.edges.is_empty());
}
#[test]
fn lost_notification_is_rechecked_at_timeout() {
    let mut r = Rig::new();
    r.hold();
    r.io.id.replace("voice".into());
    r.advance(r.c.switch_timeout_ms);
    r.phase(Settling);
    r.advance(r.c.settle_ms);
    assert!(r.io.held);
}
#[test]
fn early_release_restores_a_late_switch_without_typing() {
    let mut r = Rig::new();
    r.hold();
    r.send(Release);
    r.phase(CancellingSwitch);
    r.change("voice");
    r.advance(3000);
    assert!(r.io.edges.is_empty());
    r.selections(&["voice", "orig"]);
}
#[test]
fn early_release_during_settling_invalidates_old_timer() {
    let mut r = Rig::new();
    r.hold();
    r.change("voice");
    r.send(Release);
    r.advance(700);
    r.selections(&["voice", "orig"]);
    assert!(r.io.edges.is_empty());
}
#[test]
fn copy_short_tap_and_intervening_key_do_not_latch() {
    let mut r = Rig::new();
    r.tap();
    r.send(Press);
    r.send(Other);
    r.send(Release);
    r.advance(500);
    r.tap();
    r.send(Other);
    r.tap();
    r.advance(500);
    r.phase(Idle);
    r.selections(&[]);
}
#[test]
fn double_tap_latches_and_press_stops() {
    let mut r = Rig::new();
    r.tap();
    r.tap();
    assert!(r.m.latched());
    r.change("voice");
    r.advance(r.c.settle_ms);
    r.advance(10000);
    assert!(r.io.held);
    r.send(Press);
    r.send(Release);
    r.advance(r.c.restore_delay_ms);
    r.phase(Idle);
    r.selections(&["voice", "orig"]);
    assert_eq!(r.io.edges, [true, false]);
}
#[test]
fn disabled_or_late_double_tap_is_ignored() {
    let mut r = Rig::new();
    r.tap();
    r.advance(r.c.double_click_ms + 1);
    r.tap();
    r.phase(Idle);
    r.c.hands_free = false;
    r.tap();
    r.tap();
    r.phase(Idle);
    r.selections(&[]);
}
#[test]
fn manual_switch_wins_even_if_notification_lost() {
    for notify in [true, false] {
        let mut r = Rig::new();
        r.speaking();
        if notify {
            r.change("other");
            assert!(!r.io.held);
        } else {
            r.io.id.replace("other".into());
        }
        r.send(Release);
        r.advance(2000);
        r.phase(Idle);
        r.selections(&["voice"]);
    }
}
#[test]
fn recheck_before_sending() {
    let mut r = Rig::new();
    r.hold();
    r.change("voice");
    r.io.id.replace("other".into());
    r.advance(r.c.settle_ms);
    r.phase(Idle);
    assert!(r.io.edges.is_empty());
    r.selections(&["voice"]);
}
#[test]
fn global_handles_native_restore_remaining_target_and_no_change() {
    for end in ["orig", "voice", "unchanged"] {
        let mut r = Rig::new();
        r.c.activation = Activation::Global;
        r.hold();
        r.phase(Speaking);
        r.selections(&[]);
        if end != "unchanged" {
            r.change("voice");
        }
        r.send(Release);
        if end == "orig" {
            r.change(end);
        }
        r.advance(2000);
        r.phase(Idle);
        if end == "voice" {
            r.selections(&["orig"]);
        } else {
            r.selections(&[]);
        }
    }
}
#[test]
fn already_doubao_never_switches() {
    let mut r = Rig::new();
    r.change("voice");
    r.hold();
    r.phase(Speaking);
    r.send(Escape);
    r.advance(2000);
    r.phase(Idle);
    r.selections(&[]);
    assert!(!r.io.held);
}
#[test]
fn interruption_releases_and_restores_once() {
    let mut r = Rig::new();
    r.speaking();
    for _ in 0..2 {
        r.m.interrupt(&mut r.io);
    }
    r.selections(&["voice", "orig"]);
    assert_eq!(r.io.edges, [true, false]);
    r.phase(Idle);
}
#[test]
fn warmup_hold_and_cancel() {
    for abort in [true, false] {
        let mut r = Rig::new();
        r.c.voice_strategy = Strategy::WarmupHold;
        r.hold();
        r.change("voice");
        r.advance(r.c.settle_ms);
        r.phase(Warmup);
        if abort {
            r.send(Escape);
        } else {
            r.advance(r.c.tap_ms);
            r.phase(Gap);
            r.advance(r.c.warmup_gap_ms);
            r.phase(Speaking);
            r.send(Release);
        }
        r.advance(2000);
        r.phase(Idle);
        assert_eq!(r.io.edges.len(), if abort { 2 } else { 4 });
        assert!(!r.io.held);
    }
}
#[test]
fn tap_toggle_and_escape_pair_all_edges() {
    for strategy in [Strategy::Toggle, Strategy::Tap] {
        for stop in [Release, Escape] {
            let mut r = Rig::new();
            r.c.voice_strategy = strategy;
            r.hold();
            r.change("voice");
            r.advance(r.c.settle_ms);
            r.advance(r.c.tap_ms);
            r.phase(Speaking);
            assert!(!r.io.held);
            r.send(stop);
            r.advance(r.c.tap_ms);
            r.advance(2000);
            r.phase(Idle);
            assert_eq!(
                r.io.edges.len(),
                if strategy == Strategy::Toggle && stop == Release {
                    4
                } else {
                    2
                }
            );
            assert!(!r.io.held);
        }
    }
}
#[test]
fn missing_rejected_and_post_failure_are_safe() {
    for fail in 0..3 {
        let mut r = Rig::new();
        r.io.missing = fail == 0;
        r.io.reject = fail == 1;
        r.io.unavailable = fail == 2;
        r.hold();
        if fail == 2 {
            r.change("voice");
            r.advance(500);
            r.selections(&["voice", "orig"]);
        }
        assert!(r.m.error.is_some());
        r.phase(Idle);
        assert!(r.io.edges.is_empty());
    }
}

#[test]
fn delayed_restore_owns_the_session_until_acknowledged() {
    for end in ["orig", "other", "timeout"] {
        let mut r = Rig::new();
        r.io.delayed_restore = true;
        r.speaking();
        r.send(Release);
        r.advance(r.c.restore_delay_ms);
        r.phase(Restoring);
        r.hold();
        r.send(Release);
        r.phase(Restoring);
        if end == "timeout" {
            r.advance(r.c.switch_timeout_ms);
            assert!(r.m.error.is_some());
        } else {
            r.change(end);
            assert!(r.m.error.is_none());
        }
        r.phase(Idle);
        r.selections(&["voice", "orig"]);
        assert_eq!(r.io.edges, [true, false]);
    }
}

#[test]
fn quitting_during_restore_does_not_reselect() {
    let mut r = Rig::new();
    r.io.delayed_restore = true;
    r.speaking();
    r.send(Release);
    r.advance(r.c.restore_delay_ms);
    r.m.interrupt(&mut r.io);
    r.phase(Idle);
    r.selections(&["voice", "orig"]);
}

#[test]
fn changing_source_while_switching_aborts_before_voice() {
    let mut r = Rig::new();
    r.hold();
    r.change("other");
    r.advance(5000);
    r.phase(Idle);
    r.selections(&["voice"]);
    assert!(r.io.edges.is_empty());
}

impl Rig {
    fn direct() -> Self {
        let mut r = Self::new();
        r.c = Config::default();
        r.io.missing = true;
        r
    }
}

#[test]
fn direct_does_not_require_input_method_or_synthetic_key() {
    let mut r = Rig::direct();
    assert_eq!(r.c.backend, Backend::Asr);
    r.hold();
    r.phase(Recording);
    assert!(r.m.needs_hold());
    r.change("user-choice");
    r.send(Release);
    r.phase(Tail);
    r.advance(r.c.stop_delay_ms - 1);
    assert_eq!(r.io.audio, ["start"]);
    r.advance(1);
    r.phase(Transcribing);
    r.tap();
    r.phase(Transcribing);
    r.m.asr_done(Ok(()));
    r.phase(Idle);
    assert_eq!(r.io.audio, ["start", "stop"]);
    r.selections(&[]);
    assert!(r.io.edges.is_empty());
    assert_eq!(r.io.id.borrow().as_str(), "user-choice");
}

#[test]
fn wetype_records_directly_without_input_method_or_synthetic_key() {
    let mut r = Rig::direct();
    r.c.backend = Backend::Wetype;
    r.hold();
    r.phase(Recording);
    r.change("user-choice");
    r.send(Release);
    r.advance(r.c.stop_delay_ms);
    r.phase(Transcribing);
    r.m.asr_done(Ok(()));
    r.phase(Idle);
    assert_eq!(r.io.audio, ["start", "stop"]);
    r.selections(&[]);
    assert!(r.io.edges.is_empty());
}

#[test]
fn direct_escape_kills_job_and_ignores_late_response() {
    for phase in [Recording, Tail, Transcribing] {
        let mut r = Rig::direct();
        r.hold();
        if phase != Recording {
            r.send(Release);
        }
        if phase == Transcribing {
            r.advance(r.c.stop_delay_ms);
        }
        r.phase(phase);
        r.send(Escape);
        r.phase(Idle);
        assert_eq!(r.io.audio.last(), Some(&"cancel"));
        r.m.asr_done(Err("late"));
        r.advance(500_000);
        r.phase(Idle);
        assert!(r.m.error.is_none());
        r.selections(&[]);
    }
}

#[test]
fn direct_double_tap_and_automatic_limits() {
    let mut r = Rig::direct();
    r.tap();
    r.tap();
    r.phase(Recording);
    assert!(r.m.latched());
    assert!(!r.m.needs_hold());
    r.send(Press);
    r.send(Release);
    r.advance(r.c.stop_delay_ms);
    r.phase(Transcribing);
    r.advance(45_000);
    assert!(r.m.error.is_some());
    r.phase(Idle);
    assert!(!r.m.latched());
    r.hold();
    assert!(r.m.error.is_none());
    r.advance(300_000);
    r.phase(Transcribing);
    r.m.asr_done(Ok(()));
    assert_eq!(r.io.audio, ["start", "stop", "abandon", "start", "stop"]);
}

#[test]
fn direct_shortcuts_early_releases_and_device_errors() {
    let mut r = Rig::direct();
    r.tap();
    r.advance(r.c.double_click_ms + 1);
    r.send(Press);
    r.send(Other);
    r.send(Release);
    r.advance(1000);
    assert!(r.io.audio.is_empty());
    r.io.unavailable = true;
    r.hold();
    r.phase(Idle);
    assert_eq!(r.m.error, Some("mic unavailable"));
    r.io.unavailable = false;
    r.hold();
    r.send(Other);
    r.phase(Idle);
    r.hold();
    r.m.interrupt(&mut r.io);
    r.phase(Idle);
    assert_eq!(r.io.audio, ["start", "abandon", "start", "abandon"]);
}

#[test]
fn right_command_flags_only_crosses_threshold_and_releases_once() {
    use tingkey::hotkey::{HoldGuard, Matcher, changed_modifier_flags, modifier_flags};
    for live_flags in [modifier_flags(54), 1 << 20, 0] {
        let mut r = Rig::direct();
        let (binding, _) = r.c.bindings().unwrap();
        let mut matcher = Matcher::default();
        let mut guard = HoldGuard::default();
        let flags = changed_modifier_flags(54, 1 << 20);
        let press = matcher.process(&binding, 54, true, flags, false);
        r.send(press.signal.unwrap());
        r.advance(259);
        r.phase(Armed);
        let evidence = binding.hold_evidence(live_flags, 0, |_| false);
        assert!(guard.still_held(matcher.active(), evidence));
        r.advance(1);
        r.phase(Recording);
        r.advance(1500);
        let release = matcher.process(&binding, 54, false, 0, false);
        assert!(!guard.still_held(matcher.active(), evidence));
        r.send(release.signal.unwrap());
        r.advance(r.c.stop_delay_ms);
        r.phase(Transcribing);
        assert_eq!(r.io.audio, ["start", "stop"]);
    }
}

#[test]
fn timeout_keeps_verified_text_and_rejects_late_delivery() {
    for backend in [Backend::Asr, Backend::Wetype] {
        for retained in [false, true] {
            let mut r = Rig::direct();
            r.c.backend = backend;
            r.io.retained = retained;
            r.hold();
            r.send(Release);
            r.advance(r.c.stop_delay_ms);
            r.advance(44_999);
            r.phase(Transcribing);
            r.advance(1);
            r.phase(Idle);
            r.m.asr_done(Ok(()));
            assert_eq!(r.io.audio, ["start", "stop", "abandon"]);
            assert_eq!(r.m.error.unwrap().contains("已保留"), retained);
        }
    }
}

#[test]
fn release_near_capture_limit_does_not_overrun_the_replay_buffer() {
    let mut r = Rig::direct();
    r.c.stop_delay_ms = 2_000;
    r.hold();
    r.advance(299_900);
    r.send(Release);
    r.phase(Tail);
    r.advance(100);
    r.phase(Transcribing);
    assert_eq!(r.io.audio, ["start", "stop"]);
}
