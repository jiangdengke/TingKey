use crate::{
    hotkey::Hotkey,
    voice::{Activation, Strategy},
};
use serde::Deserialize;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    str::FromStr,
};
use toml_edit::{DocumentMut, Value};
use tracing::level_filters::LevelFilter;

pub const DEFAULT_TOML: &str = include_str!("../config.example.toml");

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Asr,
    Ime,
    Wetype,
}
impl Backend {
    /// Direct backends record audio themselves and network the result.
    pub fn direct(self) -> bool {
        matches!(self, Backend::Asr | Backend::Wetype)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Output {
    Unicode,
    Paste,
    Copy,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub backend: Backend,
    pub resource_id: String,
    pub output: Output,
    pub live_input: bool,
    pub final_only_apps: Vec<String>,
    pub hotwords: Vec<String>,
    pub stop_delay_ms: u64,
    pub trigger_hotkey: String,
    pub voice_hotkey: String,
    pub hold_threshold_ms: u64,
    pub double_click_ms: u64,
    pub hands_free: bool,
    pub launch_at_login: bool,
    pub log_level: String,
    pub activation: Activation,
    pub voice_strategy: Strategy,
    pub input_source_id: String,
    pub switch_timeout_ms: u64,
    pub settle_ms: u64,
    pub restore_delay_ms: u64,
    pub tap_ms: u64,
    pub warmup_gap_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            backend: Backend::Asr,
            resource_id: "volc.seedasr.sauc.duration".into(),
            output: Output::Unicode,
            live_input: true,
            final_only_apps: vec!["com.nousresearch.hermes".into()],
            hotwords: Vec::new(),
            stop_delay_ms: 180,
            trigger_hotkey: "RightCommand".into(),
            voice_hotkey: "LeftOption".into(),
            hold_threshold_ms: 260,
            double_click_ms: 320,
            hands_free: true,
            launch_at_login: false,
            log_level: "info".into(),
            activation: Activation::Switch,
            voice_strategy: Strategy::Auto,
            input_source_id: String::new(),
            switch_timeout_ms: 2000,
            settle_ms: 350,
            restore_delay_ms: 1000,
            tap_ms: 120,
            warmup_gap_ms: 220,
        }
    }
}

impl Config {
    /// Decide before the first partial. Replaying a whole sentence after an
    /// unacknowledged write could duplicate text the editor already accepted.
    pub fn live_input_for(&self, bundle_id: Option<&str>) -> bool {
        self.backend.direct()
            && self.output == Output::Unicode
            && self.live_input
            && !bundle_id.is_some_and(|id| {
                self.final_only_apps
                    .iter()
                    .any(|app| app.eq_ignore_ascii_case(id))
            })
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let cfg: Self =
            toml::from_str(text).map_err(|e| format!("TOML 配置错误：{}", e.message()))?;
        cfg.bindings()?;
        if cfg.final_only_apps.iter().any(|app| {
            app.is_empty()
                || !app
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        }) {
            return Err("final_only_apps 需要填写应用的完整 Bundle ID".into());
        }
        if cfg.backend == Backend::Asr
            && (cfg.resource_id.is_empty()
                || cfg.resource_id.len() > 128
                || !cfg
                    .resource_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
        {
            return Err("请填写有效的火山引擎资源 ID".into());
        }
        if cfg.hotwords.len() > 100
            || cfg
                .hotwords
                .iter()
                .any(|w| w.trim().is_empty() || w.len() > 128)
        {
            return Err("最多支持 100 个非空热词，每个不超过 128 字节".into());
        }
        if !matches!(LevelFilter::from_str(&cfg.log_level),Ok(l) if l!=LevelFilter::OFF) {
            return Err("log_level 应为 error、warn、info、debug 或 trace".into());
        }
        for (key, val, min, max) in [
            ("stop_delay_ms", cfg.stop_delay_ms, 0, 2000),
            ("hold_threshold_ms", cfg.hold_threshold_ms, 80, 3000),
            ("double_click_ms", cfg.double_click_ms, 100, 1500),
            ("switch_timeout_ms", cfg.switch_timeout_ms, 100, 10000),
            ("settle_ms", cfg.settle_ms, 0, 3000),
            ("restore_delay_ms", cfg.restore_delay_ms, 0, 15000),
            ("tap_ms", cfg.tap_ms, 20, 500),
            ("warmup_gap_ms", cfg.warmup_gap_ms, 10, 2000),
        ] {
            if !(min..=max).contains(&val) {
                return Err(format!("{key} 应在 {min}–{max} 毫秒之间"));
            }
        }
        Ok(cfg)
    }

    pub fn bindings(&self) -> Result<(Hotkey, Hotkey), String> {
        let trigger: Hotkey = self.trigger_hotkey.parse()?;
        let voice: Hotkey = self.voice_hotkey.parse()?;
        if self.backend == Backend::Ime && trigger.overlaps(&voice) {
            return Err("触发键与语音键不能共用物理按键".into());
        }
        Ok((trigger, voice))
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        Self::parse(&fs::read_to_string(path).map_err(|e| e.to_string())?)
    }
}

pub fn ensure_file(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    match OpenOptions::new().create_new(true).write(true).open(path) {
        Ok(mut file) => file.write_all(DEFAULT_TOML.as_bytes()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

/// Validate before replacing the file. Preserve hand-edited spacing and comments.
pub fn update(path: &Path, changes: &[(&str, Value)]) -> Result<Config, String> {
    update_with(path, changes, || Ok(()))
}

/// A failing Keychain write must leave the previous backend and resource intact.
pub fn update_with(
    path: &Path,
    changes: &[(&str, Value)],
    before_commit: impl FnOnce() -> Result<(), String>,
) -> Result<Config, String> {
    let old = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut doc = old
        .parse::<DocumentMut>()
        .map_err(|_| "请先修复 TOML 配置错误")?;
    for (key, value) in changes {
        let mut v = value.clone();
        if let Some(old) = doc.get(key).and_then(|v| v.as_value()) {
            *v.decor_mut() = old.decor().clone();
        }
        doc[key] = toml_edit::Item::Value(v);
    }
    let text = doc.to_string();
    let config = Config::parse(&text)?;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    let result = file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())
        .and_then(|_| before_commit())
        .and_then(|_| fs::rename(&tmp, path).map_err(|e| e.to_string()));
    if let Err(e) = result {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    Ok(config)
}
