pub mod audio;
mod cf;
pub mod credentials;
mod dictation;
mod editor;
mod input_source;
mod keyboard;
mod permissions;
pub mod relaunch;
pub use cf::Timer;
pub use editor::probe_editor;
pub use input_source::{Inputs, Observer};
pub use keyboard::{Filter, Sender, Tap, hold_evidence, physical};
pub use permissions::{Permission, Permissions};

use objc2_service_management::{SMAppService, SMAppServiceStatus as Status};
use std::sync::atomic::{AtomicBool, Ordering};
use tingkey::{
    asr::Keys,
    config::{Backend, Config},
    hotkey::Hotkey,
    state_machine::Bridge,
    voice::Target,
};

static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);

pub fn watch_exit() {
    // Signal handlers never call AppKit, TIS, allocators or the logger.
    extern "C" fn mark_exit(_: libc::c_int) {
        EXIT_REQUESTED.store(true, Ordering::Relaxed);
    }
    unsafe {
        for signal in [libc::SIGINT, libc::SIGTERM] {
            libc::signal(signal, mark_exit as *const () as libc::sighandler_t);
        }
    }
}

pub fn exiting() -> bool {
    EXIT_REQUESTED.load(Ordering::Relaxed)
}

pub struct System {
    pub keys: Option<Keys>,
    pub job: Option<dictation::Job>,
    pub inputs: Inputs,
    pub sender: Sender,
    pub voice: Hotkey,
}
impl Bridge for System {
    fn record(&mut self, cfg: &Config) -> Result<(), &'static str> {
        let keys = if cfg.backend == Backend::Asr {
            Some(self.keys.clone().ok_or("请先设置语音识别密钥")?)
        } else {
            None
        };
        self.job = Some(dictation::Job::begin(cfg, keys)?);
        Ok(())
    }
    fn end_recording(&mut self) {
        if let Some(job) = &mut self.job {
            job.stop();
        }
    }
    fn cancel_recording(&mut self) {
        if let Some(mut job) = self.job.take() {
            job.cancel();
            // A deferred selection must be observed before clearing it. The
            // recorder is already stopped and no ASR result can reach it.
            if job.confirming() {
                self.job = Some(job);
            }
        }
    }
    fn abandon_recording(&mut self) -> bool {
        self.job.take().is_some_and(dictation::Job::abandon)
    }
    fn current(&self) -> Option<String> {
        self.inputs.current()
    }
    fn target(&self, current: &str, requested: &str) -> Result<Target, &'static str> {
        self.inputs.target(current, requested)
    }
    fn select(&self, id: &str) -> bool {
        self.inputs.select(id)
    }
    fn press(&mut self) -> bool {
        self.sender.press(&self.voice)
    }
    fn release(&mut self) {
        self.sender.release();
    }
}

pub fn login(enabled: bool) -> Result<(), String> {
    // mainAppService represents this signed bundle only. Never create a daemon.
    unsafe {
        let service = SMAppService::mainAppService();
        let state = service.status();
        let registered = matches!(state, Status::Enabled | Status::RequiresApproval);
        if enabled != registered {
            let result = if enabled {
                service.registerAndReturnError()
            } else {
                service.unregisterAndReturnError()
            };
            result.map_err(|e| e.localizedDescription().to_string())?;
        }
        if enabled && service.status() != Status::Enabled {
            return Err("请在系统设置 → 通用 → 登录项中允许 TingKey".into());
        }
        Ok(())
    }
}
