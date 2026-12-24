use std::{
    fs::{self, OpenOptions},
    io,
    path::Path,
    sync::Mutex,
};
use tracing::level_filters::LevelFilter;
use tracing_subscriber::{Registry, prelude::*, reload};

pub struct Log(reload::Handle<LevelFilter, Registry>);
impl Log {
    pub fn open(path: &Path) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        if fs::metadata(path).is_ok_and(|m| m.len() >= 1024 * 1024) {
            fs::rename(path, path.with_extension("log.1"))?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let (filter, handle) = reload::Layer::new(LevelFilter::INFO);
        let output = tracing_subscriber::fmt::layer()
            .with_target(false)
            .with_ansi(false)
            .with_writer(Mutex::new(file));
        tracing_subscriber::registry()
            .with(filter)
            // Do not enable transport, WebSocket or system-library diagnostics,
            // even if the user selects trace for TingKey's own transitions.
            .with(tracing_subscriber::filter::filter_fn(|meta| {
                meta.target().split("::").next() == Some("tingkey")
            }))
            .with(output)
            .try_init()
            .map_err(io::Error::other)?;
        Ok(Self(handle))
    }
    pub fn level(&self, s: &str) {
        let _ = self
            .0
            .reload(s.parse::<LevelFilter>().unwrap_or(LevelFilter::INFO));
    }
}
