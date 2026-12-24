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
    pub accessibility: bool,
    pub listen: bool,
    pub post: bool,
}
impl Permissions {
    pub fn check() -> Self {
        unsafe {
            Self {
                accessibility: AXIsProcessTrusted() != 0,
                listen: CGPreflightListenEventAccess(),
                post: CGPreflightPostEventAccess(),
            }
        }
    }
    pub fn ready(self) -> bool {
        self.accessibility && self.post && self.listen
    }
    pub fn report(self) -> String {
        let mark = |ok| if ok { "已允许" } else { "未允许" };
        let hint = if self.ready() {
            "所需权限已就绪。"
        } else {
            "请在“隐私与安全性”中允许 TingKey 使用缺少的权限。更改后可退出并重新打开应用。"
        };
        format!(
            "辅助功能　{}\n发送按键　{}\n输入监控　{}\n\n{hint}麦克风权限仅由豆包申请。",
            mark(self.accessibility),
            mark(self.post),
            mark(self.listen)
        )
    }
    pub fn request_next(self) -> &'static str {
        unsafe {
            if !self.accessibility || !self.post {
                CGRequestPostEventAccess();
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            } else {
                CGRequestListenEventAccess();
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
            }
        }
    }
}
