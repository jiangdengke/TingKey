//! AppKit views and target/action wiring. Native controls inherit system appearance.
use crate::{brand, platform::credentials};
use objc2::{MainThreadOnly, rc::Retained, runtime::AnyObject, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSImage, NSMenu, NSMenuItem, NSPopUpButton,
    NSSecureTextField, NSStatusBar, NSStatusItem, NSTextField, NSView, NSWorkspace,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString, NSURL, ns_string};
use std::path::Path;
use tingkey::{
    asr::Keys,
    config::{self, Backend, Config, Output},
    voice::Activation,
};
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
pub const ASR: isize = 11;
pub const GUIDE: isize = 12;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Brand,
    Symbol(&'static str),
}

pub struct Menu {
    item: Retained<NSStatusItem>,
    logo: Retained<NSImage>,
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
        // LSUIElement has no storyboard. Route editing shortcuts in the modal
        // forms to the first responder, including paste in secure text fields.
        let main = NSMenu::new(mtm);
        let edit = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("编辑"));
        for (name, action, key) in [
            ("剪切", sel!(cut:), "x"),
            ("复制", sel!(copy:), "c"),
            ("粘贴", sel!(paste:), "v"),
            ("全选", sel!(selectAll:), "a"),
        ] {
            let row = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &ns(name),
                    Some(action),
                    &ns(key),
                )
            };
            edit.addItem(&row);
        }
        let entry = NSMenuItem::new(mtm);
        entry.setSubmenu(Some(&edit));
        main.addItem(&entry);
        NSApplication::sharedApplication(mtm).setMainMenu(Some(&main));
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
        add("使用引导…", GUIDE, "");
        line();
        let pause = add("暂停语音输入", PAUSE, "");
        add("语音识别设置…", ASR, "");
        add("快捷键设置…", SHORTCUTS, ",");
        let login = add("登录时自动启动", LOGIN, "");
        line();
        add("检查系统权限…", PERMISSIONS, "");
        add("检测豆包输入法（兼容模式）…", DETECT, "");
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
            logo: brand::menu_image(),
            status,
            pause,
            login,
            mtm,
        }
    }

    pub fn smoke(&self) -> bool {
        self.update("就绪", Icon::Brand, false, false);
        let Some(icon) = self.item.button(self.mtm).and_then(|button| button.image()) else {
            return false;
        };
        if icon.isTemplate() || icon.size() != NSSize::new(18., 18.) {
            return false;
        }
        let Some(data) = icon.TIFFRepresentation() else {
            return false;
        };
        if let Some(path) = std::env::var_os("TINGKEY_MENU_PREVIEW")
            && std::fs::write(path, data.to_vec()).is_err()
        {
            return false;
        }
        self.item
            .menu(self.mtm)
            .is_some_and(|m| m.numberOfItems() == 17 && m.itemWithTag(GUIDE).is_some())
    }

    pub fn update(&self, state: &str, icon: Icon, paused: bool, login: bool) {
        let title = ns(&format!("听键 · {state}"));
        self.status.setTitle(&title);
        self.login.setState(if login { 1 } else { 0 });
        self.pause.setTitle(&ns(if paused {
            "启用语音输入"
        } else {
            "暂停语音输入"
        }));
        if let Some(button) = self.item.button(self.mtm) {
            let image = match icon {
                Icon::Brand => {
                    self.logo.setAccessibilityDescription(Some(&title));
                    Some(self.logo.clone())
                }
                Icon::Symbol(name) => NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    &ns(name),
                    Some(&title),
                ),
            };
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
pub fn visit(mtm: MainThreadMarker, link: &str) {
    if !NSURL::URLWithString(&ns(link))
        .is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url))
    {
        message(
            mtm,
            "无法打开链接",
            "权限可在「系统设置 → 隐私与安全性」中手动开启。语音服务说明见 README。",
        );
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

struct RecognitionForm {
    view: Retained<NSView>,
    backend: Retained<NSPopUpButton>,
    output: Retained<NSPopUpButton>,
    resource: Retained<NSTextField>,
    app_id: Retained<NSTextField>,
    secret: Retained<NSSecureTextField>,
}
impl RecognitionForm {
    fn new(mtm: MainThreadMarker, cfg: &Config) -> Self {
        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0., 0., 386., 180.));
        let label = |title: &str, y: f64| {
            let f = NSTextField::labelWithString(&ns(title), mtm);
            f.setFrame(rect(0., y, 100., 22.));
            view.addSubview(&f);
        };
        let choice = |title: &str, options: &[&str], idx: isize, y: f64| {
            label(title, y);
            let field = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(mtm),
                rect(98., y, 286., 26.),
                false,
            );
            for option in options {
                field.addItemWithTitle(&ns(option));
            }
            field.selectItemAtIndex(idx);
            view.addSubview(&field);
            field
        };
        let backend = choice(
            "识别方式",
            &[
                "直连豆包语音（火山引擎）",
                "豆包输入法（兼容模式）",
                "微信输入法（协议直连）",
            ],
            match cfg.backend {
                Backend::Asr => 0,
                Backend::Ime => 1,
                Backend::Wetype => 2,
            },
            147.,
        );
        let output = choice(
            "直连输出",
            &[
                "实时输入（支持时边说边更新）",
                "松手后输入",
                "复制并粘贴",
                "仅复制",
            ],
            match cfg.output {
                Output::Unicode if cfg.live_input => 0,
                Output::Unicode => 1,
                Output::Paste => 2,
                Output::Copy => 3,
            },
            112.,
        );
        label("豆包资源 ID", 77.);
        let resource = NSTextField::textFieldWithString(&ns(&cfg.resource_id), mtm);
        resource.setFrame(rect(101., 77., 280., 24.));
        view.addSubview(&resource);
        label("豆包 App ID", 42.);
        let app_id = NSTextField::textFieldWithString(ns_string!(""), mtm);
        app_id.setFrame(rect(101., 42., 280., 24.));
        app_id.setPlaceholderString(Some(ns_string!("新版 API Key 请留空")));
        view.addSubview(&app_id);
        label("豆包密钥", 7.);
        let secret = NSSecureTextField::initWithFrame(
            NSSecureTextField::alloc(mtm),
            rect(101., 7., 280., 24.),
        );
        secret.setPlaceholderString(Some(ns_string!("API Key 或 Access Token")));
        view.addSubview(&secret);
        Self {
            view,
            backend,
            output,
            resource,
            app_id,
            secret,
        }
    }
    fn save(&self, path: &Path) -> Result<(), String> {
        let mode = self.backend.indexOfSelectedItem();
        let volcengine = mode == 0;
        let selected = self.output.indexOfSelectedItem();
        let output = match selected {
            2 => "paste",
            3 => "copy",
            _ => "unicode",
        };
        let backend = match mode {
            0 => "asr",
            1 => "ime",
            2 => "wetype",
            _ => return Err("请选择识别方式".into()),
        };
        let mut values = vec![("backend", Value::from(backend)), ("output", output.into())];
        if volcengine {
            values.push((
                "resource_id",
                self.resource.stringValue().to_string().trim().into(),
            ));
        }
        if selected == 0 || selected == 1 {
            values.push(("live_input", Value::from(selected == 0)));
        }
        let keys = Keys {
            app_id: self.app_id.stringValue().to_string().trim().to_owned(),
            secret: self.secret.stringValue().to_string().trim().to_owned(),
        };
        let replace = volcengine && (!keys.app_id.is_empty() || !keys.secret.is_empty());
        if replace && !keys.valid() {
            return Err(
                "请填写有效的密钥。使用旧版凭据时需同时填写 App ID 和 Access Token。".into(),
            );
        }
        config::update_with(path, &values, || {
            if replace {
                credentials::save(&keys)
            } else {
                Ok(())
            }
        })?;
        Ok(())
    }
}

pub fn recognition(mtm: MainThreadMarker, cfg: &Config, path: &Path) -> Option<Result<(), String>> {
    let alert = dialog(
        mtm,
        "语音识别设置",
        "豆包直连会把录音和热词发送到火山引擎，可能产生费用。请填写资源 ID 和 API Key，或旧版 App ID 与 Access Token。凭据保存在钥匙串，两项留空保留原值。\n\n微信直连会把录音发送到微信输入法识别服务，无需安装输入法或填写密钥。兼容模式由已安装并启用的豆包输入法录音。切换到这两种方式时，豆包直连设置保持不变。",
    );
    let form = RecognitionForm::new(mtm, cfg);
    alert.setAccessoryView(Some(&form.view));
    alert.addButtonWithTitle(ns_string!("保存"));
    alert.addButtonWithTitle(ns_string!("取消"));
    alert.addButtonWithTitle(ns_string!("移除豆包凭据…"));
    match alert.runModal() - NSAlertFirstButtonReturn {
        0 => Some(form.save(path)),
        2 => {
            let confirm = dialog(
                mtm,
                "移除豆包识别凭据？",
                "这会从本机钥匙串中删除听键保存的火山引擎凭据。下次使用豆包直连时需要重新填写密钥。微信输入法直连和兼容模式不受影响。",
            );
            confirm.addButtonWithTitle(ns_string!("取消"));
            confirm.addButtonWithTitle(ns_string!("移除"));
            (confirm.runModal() == NSAlertFirstButtonReturn + 1).then(credentials::clear)
        }
        _ => None,
    }
}

pub fn check_form(mtm: MainThreadMarker, cfg: &Config) -> bool {
    [Backend::Asr, Backend::Ime, Backend::Wetype]
        .into_iter()
        .enumerate()
        .all(|(index, backend)| {
            let form = RecognitionForm::new(
                mtm,
                &Config {
                    backend,
                    ..cfg.clone()
                },
            );
            form.backend.indexOfSelectedItem() == index as isize
                && form.output.indexOfSelectedItem() == 0
                && form.resource.stringValue().to_string() == cfg.resource_id
                && form.secret.stringValue().is_empty()
        })
}
pub fn shortcuts(mtm: MainThreadMarker, cfg: &Config) -> Option<Vec<(&'static str, Value)>> {
    let alert = dialog(
        mtm,
        "快捷键设置",
        "用 + 连接按键，例如 RightCommand+Space。豆包语音键和唤起方式只在输入法兼容模式生效。",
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
    voice.setEnabled(cfg.backend == Backend::Ime);
    mode.setEnabled(cfg.backend == Backend::Ime);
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
