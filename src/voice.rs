//! Compatibility policy. The engine itself only needs a strategy and a target ID.
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Activation {
    Switch,
    Global,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
    Auto,
    Hold,
    Toggle,
    Tap,
    WarmupHold,
}

impl Strategy {
    pub fn resolve(self, version: Option<&str>, path: Activation) -> Self {
        if self != Self::Auto {
            return self;
        }
        if path == Activation::Global {
            return Self::Hold;
        }
        let parts = version.and_then(|v| {
            v.trim()
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()
        });
        match parts.as_deref() {
            Some(v) if v >= &[1, 0, 1] => Self::Hold,
            Some(v) if v >= &[0, 9, 2] => Self::Tap,
            Some(_) => Self::WarmupHold,
            // Unknown builds: avoid an extra tap, which could enable a latch.
            None => Self::Hold,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Target {
    pub id: String,
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub bundle: String,
}
impl Source {
    pub fn doubao(&self) -> bool {
        [self.id.as_str(), &self.name, &self.bundle]
            .iter()
            .any(|s| {
                let s = s.to_ascii_lowercase();
                s.contains("doubao") || s.contains("豆包")
            })
    }
}

pub fn choose<'a>(sources: &'a [Source], id: &str, current: &str) -> Option<&'a Source> {
    let mut matches = sources.iter().filter(|s| s.doubao());
    if !id.is_empty() {
        return matches.find(|s| s.id == id);
    }
    matches.min_by_key(|s| {
        let name = format!("{} {}", s.id, s.name).to_ascii_lowercase();
        if s.id == current {
            0
        } else if name.contains("拼音") || name.contains("pinyin") {
            1
        } else {
            2
        }
    })
}
