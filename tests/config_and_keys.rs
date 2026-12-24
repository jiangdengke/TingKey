use tingkey::{
    config::{self, Config},
    hotkey::*,
    voice::*,
};

#[test]
fn template_and_partial_config() {
    assert_eq!(
        Config::parse(config::DEFAULT_TOML).unwrap(),
        Config::default()
    );
    assert_eq!(Config::parse("settle_ms = 0").unwrap().settle_ms, 0);
    for bad in [
        "hold_threshold_ms=0",
        "voice_hotkey='RightCommand'",
        "trigger_hotkey='Q'",
        "trigger_hotkey='Command'",
        "launch_at_logon=true",
        "voice_hotkey='LeftOption+X+Y'",
        "voice_hotkey='LeftOption+LeftOption'",
        "log_level='loud'",
    ] {
        assert!(Config::parse(bad).is_err(), "{bad}");
    }
}
#[test]
fn menu_edit_preserves_comments_and_prevents_invalid_write() {
    let dir = std::env::temp_dir().join(format!("tingkey-config-test-{}", std::process::id()));
    let path = dir.join("config.toml");
    config::ensure_file(&path).unwrap();
    config::update(&path, &[("voice_hotkey", "RightOption".into())]).unwrap();
    config::ensure_file(&path).unwrap();
    assert!(config::update(&path, &[("voice_hotkey", "RightCommand".into())]).is_err());
    assert_eq!(Config::read(&path).unwrap().voice_hotkey, "RightOption");
    assert!(std::fs::read_to_string(&path).unwrap().contains("须与豆包"));
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn side_bits_and_exact_modifiers() {
    for (family, left, right) in [
        ("Command", 55, 54),
        ("Option", 58, 61),
        ("Control", 59, 62),
        ("Shift", 56, 60),
    ] {
        let binding: Hotkey = format!("Right{family}").parse().unwrap();
        let mut m = Matcher::default();
        assert_ne!(
            m.process(&binding, left, true, modifier_flags(left), false)
                .signal,
            Some(Signal::Press)
        );
        assert_ne!(
            m.process(
                &binding,
                right,
                true,
                modifier_flags(left) | modifier_flags(right),
                false
            )
            .signal,
            Some(Signal::Press)
        );
        let d = m.process(&binding, right, true, modifier_flags(right), false);
        assert_eq!(d.signal, Some(Signal::Press));
        assert!(!d.swallow);
        assert_eq!(
            m.process(&binding, right, false, 0, false).signal,
            Some(Signal::Release)
        );
    }
}
#[test]
fn combo_does_not_swallow_unrelated_keys_or_repeat_trigger() {
    let binding: Hotkey = "RightCommand+Space".parse().unwrap();
    let mut m = Matcher::default();
    let flags = modifier_flags(54);
    for k in [49, 8, 9] {
        assert!(!m.process(&binding, k, true, 0, false).swallow);
    }
    assert!(!m.process(&binding, 54, true, flags, false).swallow);
    for k in [8, 9] {
        assert!(!m.process(&binding, k, true, flags, false).swallow);
    }
    let d = m.process(&binding, 49, true, flags, false);
    assert!(d.swallow);
    assert_eq!(d.signal, Some(Signal::Press));
    let d = m.process(&binding, 49, true, flags, true);
    assert!(d.swallow);
    assert!(d.signal.is_none());
    let d = m.process(&binding, 54, false, 0, false);
    assert!(!d.swallow);
    assert_eq!(d.signal, Some(Signal::Release));
    assert!(m.process(&binding, 49, false, 0, false).swallow);
}
#[test]
fn ordered_flags_and_ansi() {
    let k: Hotkey = "V + leftcontrol + RightShift".parse().unwrap();
    assert_eq!(k.steps(true), [(59, 0x40001), (60, 0x60005), (9, 0x60005)]);
    assert_eq!(k.steps(false), [(9, 0x60005), (60, 0x40001), (59, 0)]);
    for (name, code) in [
        ("T", 17),
        ("B", 11),
        ("J", 38),
        ("M", 46),
        (".", 47),
        ("`", 50),
        ("F12", 111),
    ] {
        assert_eq!(
            format!("RightOption+{name}")
                .parse::<Hotkey>()
                .unwrap()
                .keys()[1],
            code
        );
    }
}
#[test]
fn version_boundaries_and_manual_override() {
    use Strategy::*;
    for (v, strategy) in [
        ("0.9.1.9", WarmupHold),
        ("0.9.2", Tap),
        ("1.0.0.2", Tap),
        ("1.0.1", Hold),
        ("1.0.10.3", Hold),
        ("unknown", Hold),
    ] {
        assert_eq!(Auto.resolve(Some(v), Activation::Switch), strategy);
        assert_eq!(Toggle.resolve(Some(v), Activation::Global), Toggle);
    }
}
#[test]
fn choose_exact_mode() {
    let sources = ["other", "doubao.en", "doubao.pinyin"].map(|s| Source {
        id: s.into(),
        name: String::new(),
        bundle: String::new(),
    });
    assert_eq!(choose(&sources, "", "other"), Some(&sources[2]));
    assert_eq!(choose(&sources, "doubao.en", "other"), Some(&sources[1]));
    assert!(choose(&sources, "other", "other").is_none());
}

#[test]
fn a_missed_combo_up_cannot_swallow_the_next_normal_key() {
    let key: Hotkey = "RightCommand+Space".parse().unwrap();
    let mut matcher = Matcher::default();
    assert!(
        matcher
            .process(&key, 49, true, modifier_flags(54), false)
            .swallow
    );
    matcher.reset();
    assert!(!matcher.process(&key, 49, true, 0, false).swallow);
    assert!(!matcher.process(&key, 49, false, 0, false).swallow);
}

#[test]
fn missing_side_bits_use_only_held_keys_in_the_ambiguous_family() {
    for (family, left, right) in [
        (1 << 20, 55, 54),
        (1 << 19, 58, 61),
        (1 << 18, 59, 62),
        (1 << 17, 56, 60),
    ] {
        let flags = resolve_modifier_flags(family, |key| {
            assert!(key == left || key == right);
            key == right
        });
        assert_eq!(flags, modifier_flags(right));
        assert_eq!(
            resolve_modifier_flags(family, |_| true),
            modifier_flags(left) | modifier_flags(right)
        );
        // No physical evidence: never guess a side.
        assert_eq!(resolve_modifier_flags(family, |_| false), family);
    }
}

#[test]
fn stale_side_bits_do_not_block_a_real_chord_or_fake_a_press() {
    let binding: Hotkey = "RightCommand+Space".parse().unwrap();
    let stale_left_option = 0x20;
    let other_flag = 1 << 16; // Caps Lock
    let clean = resolve_modifier_flags(modifier_flags(54) | stale_left_option | other_flag, |_| {
        panic!("unambiguous flags should not query key state")
    });
    assert_eq!(clean, modifier_flags(54) | other_flag);
    let mut matcher = Matcher::default();
    assert_eq!(
        matcher.process(&binding, 49, true, clean, false).signal,
        Some(Signal::Press)
    );
    assert_eq!(resolve_modifier_flags(0x10, |_| true), 0);
}
