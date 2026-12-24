//! Remember which settings the user visited, never the system's grants.
//! macOS can relaunch the app directly from System Settings.
use crate::platform::{Permission, Permissions};
use std::{fs, io, path::Path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Initial,
    Visited,
    Reopened,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Visits {
    pub(super) accessibility: Stage,
    pub(super) listen: Stage,
}

impl Visits {
    pub fn visit(&mut self, permission: Permission) {
        let stage = match permission {
            Permission::Microphone => return,
            Permission::Accessibility => &mut self.accessibility,
            Permission::Listen => &mut self.listen,
        };
        if *stage == Stage::Initial {
            *stage = Stage::Visited;
        }
    }

    pub fn clear_granted(&mut self, access: Permissions) {
        if access.allows(Permission::Accessibility) {
            self.accessibility = Stage::Initial;
        }
        if access.allows(Permission::Listen) {
            self.listen = Stage::Initial;
        }
    }

    pub fn pending(self) -> bool {
        self != Self::default()
    }

    pub fn stage(self, permission: Permission) -> Stage {
        match permission {
            Permission::Accessibility => self.accessibility,
            Permission::Listen => self.listen,
            Permission::Microphone => Stage::Initial,
        }
    }

    pub fn load(path: &Path) -> Self {
        let Ok(data) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut lines = data.lines();
        if lines.next() != Some(env!("CARGO_PKG_VERSION")) {
            return Self::default();
        }
        let mut visits = Self::default();
        for line in lines {
            match line {
                "accessibility" => visits.accessibility = Stage::Reopened,
                "listen" => visits.listen = Stage::Reopened,
                _ => return Self::default(),
            }
        }
        visits
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        if !self.pending() {
            return match fs::remove_file(path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            };
        }
        let mut data = String::from(concat!(env!("CARGO_PKG_VERSION"), "\n"));
        if self.accessibility != Stage::Initial {
            data.push_str("accessibility\n");
        }
        if self.listen != Stage::Initial {
            data.push_str("listen\n");
        }
        fs::write(path, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::audio::Access;

    #[test]
    fn separate_permission_visits_survive_restart_and_clear_on_actual_grants() {
        let path = std::env::temp_dir().join(format!("tingkey-{}", uuid::Uuid::new_v4()));
        let mut visits = Visits::load(&path);
        visits.visit(Permission::Microphone);
        assert!(!visits.pending());
        visits.visit(Permission::Accessibility);
        visits.save(&path).unwrap();
        let mut visits = Visits::load(&path);
        assert_eq!(visits.stage(Permission::Listen), Stage::Initial);
        visits.visit(Permission::Accessibility);
        visits.visit(Permission::Listen);
        let mut access = Permissions {
            microphone: Access::Allowed,
            accessibility: true,
            post: false,
            listen: true,
        };
        visits.clear_granted(access);
        assert_eq!(visits.stage(Permission::Listen), Stage::Initial);
        assert_eq!(visits.stage(Permission::Accessibility), Stage::Reopened);
        access.post = true;
        visits.clear_granted(access);
        visits.save(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn different_build_or_invalid_reminder_does_not_suggest_removal() {
        let path = std::env::temp_dir().join(format!("tingkey-{}", uuid::Uuid::new_v4()));
        for contents in [
            "old\nlisten\n",
            concat!(env!("CARGO_PKG_VERSION"), "\ninvalid\n"),
        ] {
            fs::write(&path, contents).unwrap();
            assert!(!Visits::load(&path).pending());
        }
        fs::remove_file(path).unwrap();
    }
}
