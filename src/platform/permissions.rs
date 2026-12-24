use super::audio::{self, Access};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Permission {
    Microphone,
    Accessibility,
    Listen,
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightListenEventAccess() -> bool;
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Permissions {
    pub microphone: Access,
    pub accessibility: bool,
    pub listen: bool,
    pub post: bool,
}
impl Permissions {
    pub fn check() -> Self {
        unsafe {
            Self {
                microphone: audio::access(),
                accessibility: AXIsProcessTrusted() != 0,
                listen: CGPreflightListenEventAccess(),
                post: CGPreflightPostEventAccess(),
            }
        }
    }
    pub fn allows(self, permission: Permission) -> bool {
        match permission {
            Permission::Microphone => self.microphone == Access::Allowed,
            Permission::Accessibility => self.accessibility && self.post,
            Permission::Listen => self.listen,
        }
    }
    pub fn ready(self) -> bool {
        self.allows(Permission::Accessibility) && self.allows(Permission::Listen)
    }
    pub fn ready_for(self, asr: bool) -> bool {
        self.ready() && (!asr || self.microphone == Access::Allowed)
    }
    pub fn report(self, asr: bool) -> String {
        let mark = |ok| if ok { "已允许" } else { "未允许" };
        let hint = if self.ready_for(asr) {
            "所需权限已就绪。"
        } else {
            "请在“隐私与安全性”中允许 TingKey 使用缺少的权限。更改后可退出并重新打开应用。"
        };
        format!(
            "辅助功能　{}\n发送按键　{}\n输入监控　{}\n麦克风　　{}\n\n{hint}",
            mark(self.accessibility),
            mark(self.post),
            mark(self.listen),
            if asr {
                mark(self.microphone == Access::Allowed)
            } else {
                "由豆包输入法申请"
            }
        )
    }
    // Only invoked from a user click on the matching row. Preflight and
    // foreground refresh never show a TCC prompt.
    pub fn request(self, permission: Permission, asr: bool) -> Option<&'static str> {
        match permission {
            Permission::Microphone if !asr || self.microphone == Access::Allowed => None,
            Permission::Microphone if self.microphone == Access::Unrequested => {
                audio::request();
                None
            }
            Permission::Microphone => {
                Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
            }
            Permission::Accessibility if !self.allows(permission) => {
                unsafe {
                    CGRequestPostEventAccess();
                }
                Some(
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
                )
            }
            Permission::Listen if !self.allows(permission) => {
                unsafe {
                    CGRequestListenEventAccess();
                }
                Some("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
            }
            _ => None,
        }
    }
}
