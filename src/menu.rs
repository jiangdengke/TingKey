//! AppKit views and target/action wiring. Native controls inherit system appearance.
use objc2::{MainThreadOnly, rc::Retained, runtime::AnyObject, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSImage, NSMenu, NSMenuItem, NSPopUpButton,
    NSStatusBar, NSStatusItem, NSTextField, NSView, NSWorkspace,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString, NSURL, ns_string};
use std::path::Path;
use tingkey::{config::Config, voice::Activation};
use toml_edit::Value;

pub const PAUSE: isize = 1;
pub const SHORTCUTS: isize = 2;
pub const LOGIN: isize = 3;
pub const PERMISSIONS: isize = 4;
pub const DETECT: isize = 5;
pub const CONFIG: isize = 6;
pub const RELOAD: isize = 7;
pub const LOG: isize = 8;
pub const ABOUT: isize = 9;
pub const QUIT: isize = 10;

pub struct Menu {
    item: Retained<NSStatusItem>,
    status: Retained<NSMenuItem>,
    pause: Retained<NSMenuItem>,
    login: Retained<NSMenuItem>,
    mtm: MainThreadMarker,
}
fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

impl Menu {
    pub fn install(mtm: MainThreadMarker, delegate: &AnyObject) -> Self {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(-1.);
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let add = |label: &str, tag: isize, key: &str| {
            // The delegate implements menuAction: and is retained through app.run().
            let row = unsafe {
                let action = (tag != 0).then_some(sel!(menuAction:));
                let row = NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &ns(label),
                    action,
                    &ns(key),
                );
                row.setTarget(Some(delegate));
                row
            };
            row.setTag(tag);
            row.setEnabled(tag != 0);
            menu.addItem(&row);
            row
        };
        let line = || menu.addItem(&NSMenuItem::separatorItem(mtm));
        let status = add("听键 · 正在启动", 0, "");
        line();
        let pause = add("暂停语音输入", PAUSE, "");
        add("快捷键设置…", SHORTCUTS, ",");
        let login = add("登录时自动启动", LOGIN, "");
        line();
        add("检查系统权限…", PERMISSIONS, "");
        add("检测豆包输入法…", DETECT, "");
        line();
        add("打开配置文件", CONFIG, "");
        add("重新加载配置", RELOAD, "r");
        add("查看日志", LOG, "");
        line();
        add("关于 TingKey", ABOUT, "");
        add("退出 TingKey", QUIT, "q");
        item.setMenu(Some(&menu));
        Self {
            item,
            status,
            pause,
            login,
            mtm,
        }
    }

    pub fn ready(&self) -> bool {
        self.item.button(self.mtm).is_some()
            && self
                .item
                .menu(self.mtm)
                .is_some_and(|m| m.numberOfItems() == 15)
    }

    pub fn update(&self, state: &str, icon: &str, paused: bool, login: bool) {
        let title = ns(&format!("听键 · {state}"));
        self.status.setTitle(&title);
        self.login.setState(if login { 1 } else { 0 });
        self.pause.setTitle(&ns(if paused {
            "启用语音输入"
        } else {
            "暂停语音输入"
        }));
        if let Some(button) = self.item.button(self.mtm) {
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &ns(icon),
                Some(&title),
            );
            button.setImage(image.as_deref());
            button.setTitle(&ns(if image.is_some() { "" } else { "听" }));
            button.setToolTip(Some(&title));
        }
    }
}

fn dialog(mtm: MainThreadMarker, title: &str, body: &str) -> Retained<NSAlert> {
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns(title));
    alert.setInformativeText(&ns(body));
    alert
}
pub fn message(mtm: MainThreadMarker, title: &str, body: &str) {
    let alert = dialog(mtm, title, body);
    alert.addButtonWithTitle(ns_string!("好"));
    alert.runModal();
}
pub fn permissions(mtm: MainThreadMarker, access: crate::platform::Permissions) {
    let alert = dialog(mtm, "系统权限", &access.report());
    if !access.ready() {
        alert.addButtonWithTitle(ns_string!("打开系统设置"));
    }
    alert.addButtonWithTitle(ns_string!("好"));
    if alert.runModal() == NSAlertFirstButtonReturn
        && !access.ready()
        && let Some(url) = NSURL::URLWithString(&ns(access.request_next()))
    {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}
pub fn open(mtm: MainThreadMarker, path: &Path) {
    let url = NSURL::fileURLWithPath(&ns(&path.to_string_lossy()));
    if !NSWorkspace::sharedWorkspace().openURL(&url) {
        NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(
            &objc2_foundation::NSArray::from_retained_slice(&[url]),
        );
        message(mtm, "无法打开文件", "请在访达中选择文本编辑器打开该文件。");
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
pub fn shortcuts(mtm: MainThreadMarker, cfg: &Config) -> Option<Vec<(&'static str, Value)>> {
    let alert = dialog(
        mtm,
        "快捷键设置",
        "用 + 连接按键，例如 RightCommand+Space。豆包语音键须和豆包设置一致。使用全局唤起前，请先在豆包开启该功能。",
    );
    let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0., 0., 326., 140.));
    let label = |title: &str, y| {
        let field = NSTextField::labelWithString(&ns(title), mtm);
        field.setFrame(rect(0., y, 94., 22.));
        view.addSubview(&field);
    };
    let edit = |title: &str, value: &str, y: f64| {
        label(title, y - 1.);
        let field = NSTextField::textFieldWithString(&ns(value), mtm);
        field.setFrame(rect(99., y, 224., 24.));
        view.addSubview(&field);
        field
    };
    let trigger = edit("触发键", &cfg.trigger_hotkey, 110.);
    let voice = edit("豆包语音键", &cfg.voice_hotkey, 75.);
    let choice = |title: &str, opts: [&str; 2], second: bool, y: f64| {
        label(title, y);
        let button = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(mtm),
            rect(96., y, 230., 26.),
            false,
        );
        for opt in opts {
            button.addItemWithTitle(&ns(opt));
        }
        button.selectItemAtIndex(isize::from(second));
        view.addSubview(&button);
        button
    };
    let mode = choice(
        "唤起方式",
        ["切换并确认输入法", "豆包全局唤起"],
        cfg.activation == Activation::Global,
        38.,
    );
    let hands = choice("双击免按", ["关闭", "开启"], cfg.hands_free, 3.);
    alert.setAccessoryView(Some(&view));
    alert.addButtonWithTitle(ns_string!("保存"));
    alert.addButtonWithTitle(ns_string!("取消"));
    if alert.runModal() != NSAlertFirstButtonReturn {
        return None;
    }
    Some(vec![
        (
            "trigger_hotkey",
            trigger.stringValue().to_string().trim().into(),
        ),
        (
            "voice_hotkey",
            voice.stringValue().to_string().trim().into(),
        ),
        (
            "activation",
            if mode.indexOfSelectedItem() == 1 {
                "global"
            } else {
                "switch"
            }
            .into(),
        ),
        ("hands_free", (hands.indexOfSelectedItem() == 1).into()),
    ])
}
