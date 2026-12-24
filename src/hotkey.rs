//! Physical macOS key positions. No layout translation or typed text is needed.
use std::str::FromStr;

// Each adjacent pair is one family, left then right.
// name, virtual key code, per-device flag (IOLLEvent.h), family flag
const MODS: &[(&str, u16, u64, u64)] = &[
    ("LeftCommand", 55, 8, 1 << 20),
    ("RightCommand", 54, 16, 1 << 20),
    ("LeftOption", 58, 32, 1 << 19),
    ("RightOption", 61, 64, 1 << 19),
    ("LeftControl", 59, 1, 1 << 18),
    ("RightControl", 62, 8192, 1 << 18),
    ("LeftShift", 56, 2, 1 << 17),
    ("RightShift", 60, 4, 1 << 17),
];
const MOD_MASK: u64 = 0x1e_207f;
const ANSI: &[u8] = b"ASDFHGZXCV BQWERYT123465=97-80]OU[IP LJ'K;\\,/NM.  `";
const F_KEYS: [u16; 20] = [
    122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
];

fn character(s: &str) -> Option<u16> {
    match s {
        "SPACE" => Some(49),
        "TAB" => Some(48),
        _ if s.len() == 1 => ANSI
            .iter()
            .position(|&c| c == s.as_bytes()[0])
            .map(|i| i as u16),
        _ => F_KEYS
            .get(s.strip_prefix('F')?.parse::<usize>().ok()?.checked_sub(1)?)
            .copied(),
    }
}

pub fn modifier_flags(code: u16) -> u64 {
    MODS.iter().find(|m| m.1 == code).map_or(0, |m| m.2 | m.3)
}

/// Some events carry a stale side bit after key-up, or only the family
/// bit. Query physical modifiers only in the latter case, never ordinary keys.
pub fn resolve_modifier_flags(mut flags: u64, mut held: impl FnMut(u16) -> bool) -> u64 {
    for pair in MODS.as_chunks::<2>().0 {
        let family = pair[0].3;
        let sides = pair[0].2 | pair[1].2;
        if flags & family == 0 {
            flags &= !sides;
        } else if flags & sides == 0 {
            for &(_, code, side, _) in pair {
                if held(code) {
                    flags |= side;
                }
            }
        }
    }
    flags
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hotkey {
    keys: Vec<u16>,
    flags: u64,
    primary: Option<u16>,
}

impl FromStr for Hotkey {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let mut keys = Vec::new();
        let mut flags = 0;
        let mut primary = None;
        for part in s.split('+').map(str::trim) {
            if let Some(&(_, code, side, family)) =
                MODS.iter().find(|m| m.0.eq_ignore_ascii_case(part))
            {
                if keys.contains(&code) {
                    return Err("同一个修饰键不能重复".into());
                }
                keys.push(code);
                flags |= side | family;
            } else if let Some(code) = character(&part.to_ascii_uppercase()) {
                if primary.replace(code).is_some() {
                    return Err("最多允许一个普通键".into());
                }
            } else {
                return Err("无法识别的按键，请使用 Left/Right 前缀及标准键名".into());
            }
        }
        if let Some(p) = primary {
            if keys.is_empty() && !F_KEYS.contains(&p) {
                return Err("普通键需搭配修饰键使用".into());
            }
            keys.push(p);
        }
        Ok(Self {
            keys,
            flags,
            primary,
        })
    }
}

impl Hotkey {
    pub fn keys(&self) -> &[u16] {
        &self.keys
    }
    pub fn overlaps(&self, other: &Self) -> bool {
        self.keys.iter().any(|k| other.keys.contains(k))
    }
    /// Each event gets its own flags, including both family and side bits.
    pub fn steps(&self, down: bool) -> Vec<(u16, u64)> {
        let mut mods = 0;
        let mut steps = Vec::new();
        for &key in &self.keys {
            if down {
                mods |= modifier_flags(key);
            }
            steps.push((key, mods));
            mods |= modifier_flags(key);
        }
        if !down {
            steps.reverse();
        }
        steps
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Press,
    Release,
    Other,
    Escape,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Decision {
    pub signal: Option<Signal>,
    pub swallow: bool,
}

#[derive(Debug, Default)]
pub struct Matcher {
    active: bool,
    captured: Option<u16>,
}
impl Matcher {
    pub fn reset(&mut self) {
        self.active = false;
    }
    /// Pass modifier edges through unchanged. Only own a primary key's repeat/up
    /// if its matching down was intercepted. Never store unrelated key codes.
    pub fn process(
        &mut self,
        binding: &Hotkey,
        code: u16,
        down: bool,
        flags: u64,
        repeat: bool,
    ) -> Decision {
        if self.captured == Some(code) && down && !repeat {
            // A new physical down implies a lost up. Re-evaluate the chord:
            // a stale Space binding must not eat the user's next ordinary space.
            self.captured = None;
            self.active = false;
        }
        if self.captured == Some(code) {
            if !down {
                self.captured = None;
            }
            let signal = (!down && std::mem::take(&mut self.active)).then_some(Signal::Release);
            return Decision {
                signal,
                swallow: true,
            };
        }
        if repeat {
            return Decision::default();
        }
        let member = binding.keys.contains(&code);
        if !down {
            let signal = (member && std::mem::take(&mut self.active)).then_some(Signal::Release);
            return Decision {
                signal,
                swallow: false,
            };
        }
        if code == 53 {
            self.active = false;
            return Decision {
                signal: Some(Signal::Escape),
                swallow: false,
            };
        }
        let exact = flags & MOD_MASK == binding.flags;
        let completes = member && binding.primary.is_none_or(|p| p == code);
        if !self.active && self.captured.is_none() && exact && completes {
            self.active = true;
            self.captured = binding.primary;
            return Decision {
                signal: Some(Signal::Press),
                swallow: self.captured.is_some(),
            };
        }
        // Partial modifier chord is allowed between the two taps.
        let partial = member && modifier_flags(code) != 0 && flags & MOD_MASK & !binding.flags == 0;
        Decision {
            signal: (!partial).then_some(Signal::Other),
            swallow: false,
        }
    }
}
