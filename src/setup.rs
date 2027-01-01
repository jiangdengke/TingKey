//! The setup assistant stays open while macOS switches to System Settings.
//! It displays preflight results. Authorization starts only on an explicit click.
mod authorization;
use crate::{
    menu,
    platform::{Permission, Permissions, audio::Access},
};
use authorization::Stage;
pub use authorization::Visits;
use objc2::{MainThreadOnly, rc::Retained, runtime::AnyObject, sel};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBitmapImageFileType, NSBox, NSBoxType, NSButton, NSColor,
    NSFont, NSImage, NSImageScaling, NSImageView, NSProgressIndicator, NSTextField,
    NSTitlePosition, NSView, NSWindow, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{
    MainThreadMarker, NSDictionary, NSPoint, NSRect, NSSize, NSString, ns_string,
};
use std::path::Path;
use tingkey::config::{Backend, Config, Output};

pub const MIC: isize = 21;
pub const AX: isize = 22;
pub const LISTEN: isize = 23;
pub const CHECK: isize = 24;
pub const DONE: isize = 25;
pub const HELP: isize = 26;
pub const REVEAL: isize = 27;
pub const RESTART: isize = 28;
pub const LOCATE: isize = 29;
pub const DOCS: &str = "https://docs.volcengine.com/docs/doubao-voice/large-model-streaming-automatic-speech-recognition-api-1?lang=zh";

pub fn permission(tag: isize) -> Option<Permission> {
    match tag {
        MIC => Some(Permission::Microphone),
        AX => Some(Permission::Accessibility),
        LISTEN => Some(Permission::Listen),
        _ => None,
    }
}

pub fn in_applications(bundle: &Path, home: &Path) -> bool {
    bundle.starts_with("/Applications") || bundle.starts_with(home.join("Applications"))
}

pub fn on_installer(bundle: &Path) -> bool {
    (bundle.starts_with("/Volumes")
        && bundle
            .parent()
            .is_some_and(|root| root.join(".tingkey-installer").is_file()))
        || bundle
            .components()
            .any(|c| c.as_os_str() == "AppTranslocation")
}

pub struct State<'a> {
    pub config: &'a Config,
    pub access: Permissions,
    pub available: bool,
    pub config_error: bool,
    pub credential_error: Option<&'static str>,
    pub tap_live: bool,
    pub paused: bool,
    pub installed: bool,
    pub visits: Visits,
}

struct Advice {
    stage: Stage,
    title: &'static str,
    first: &'static str,
    second: &'static str,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Action(&'static str),
    Granted,
    Managed,
    Configured,
}
#[derive(Clone, Copy, Debug)]
struct Step {
    title: &'static str,
    detail: &'static str,
    status: Status,
    tag: isize,
}
impl State<'_> {
    fn asr(&self) -> bool {
        self.config.backend.direct()
    }
    fn steps(&self) -> [Step; 4] {
        use Status::*;
        let direct = self.asr();
        let mic = self.access.microphone;
        let service = if self.config_error {
            Step {
                title: "配置文件有误",
                detail: "修复配置并保存后，听键会自动重新检查。",
                status: Action("打开配置"),
                tag: menu::CONFIG,
            }
        } else {
            let (title, detail) = match self.config.backend {
                Backend::Asr => (
                    "直连豆包语音",
                    match self.available {
                        false => self
                            .credential_error
                            .unwrap_or("填写火山引擎密钥，无需安装豆包输入法。"),
                        true => "密钥已配置，首次录音时由火山引擎验证。",
                    },
                ),
                Backend::Wetype => (
                    "微信输入法 · 协议直连",
                    "无需登录或安装输入法，首次录音时连接微信输入法识别服务。",
                ),
                Backend::Ime => (
                    "豆包输入法 · 兼容模式",
                    if self.available {
                        "已找到可用输入法，请确认语音键与豆包一致。"
                    } else {
                        "请安装并启用豆包输入法，或切换到直连模式。"
                    },
                ),
            };
            Step {
                title,
                detail,
                status: if self.available {
                    Configured
                } else {
                    Action("设置识别…")
                },
                tag: menu::ASR,
            }
        };
        let microphone = Step {
            title: "麦克风",
            detail: if direct {
                match self.config.backend {
                    Backend::Wetype => "触发后录音，音频会发送给微信输入法识别服务。",
                    _ => "触发后录音，音频会发送给火山引擎识别。",
                }
            } else {
                "由豆包输入法负责录音，听键无需此权限。"
            },
            status: match (direct, mic) {
                (false, _) => Managed,
                (_, Access::Allowed) => Granted,
                (_, Access::Unrequested) => Action("允许访问…"),
                (_, Access::Denied) => Action("打开设置"),
            },
            tag: MIC,
        };
        let accessibility = Step {
            title: "辅助功能",
            detail: if !direct {
                "向豆包输入法发送语音快捷键。"
            } else if self.config.output == Output::Copy {
                "检查焦点并处理自定义组合键。"
            } else if self.config.output == Output::Unicode && self.config.live_input {
                "检查光标并核对、更新本次实时输入的文字。"
            } else {
                "检查输入焦点，把识别结果输入光标所在位置。"
            },
            status: if self.access.allows(Permission::Accessibility) {
                Granted
            } else {
                Action("打开设置")
            },
            tag: AX,
        };
        let listen = Step {
            title: "输入监控",
            detail: "在其他应用里识别快捷键，不记录你的输入内容。",
            status: if self.access.allows(Permission::Listen) {
                Granted
            } else {
                Action("打开设置")
            },
            tag: LISTEN,
        };
        [service, microphone, accessibility, listen]
    }
    fn progress(&self) -> (usize, usize) {
        let mut done = 0;
        let mut total = 0;
        for step in self.steps() {
            if step.status == Status::Managed {
                continue;
            }
            total += 1;
            if matches!(step.status, Status::Granted | Status::Configured) {
                done += 1;
            }
        }
        (done, total)
    }
    pub fn ready(&self) -> bool {
        !self.config_error
            && self.available
            && self.access.ready_for(self.asr())
            && (self.tap_live || self.paused)
    }
    pub fn should_open(&self, completed: bool) -> bool {
        !completed || !self.ready()
    }
    pub fn can_restart(&self) -> bool {
        [Permission::Accessibility, Permission::Listen]
            .into_iter()
            .any(|p| self.stage(p) != Stage::Initial)
    }

    // Preflight describes the current process. It cannot tell whether
    // the user actually turned on a switch in System Settings.
    fn stage(&self, permission: Permission) -> Stage {
        if self.installed && !self.access.allows(permission) {
            self.visits.stage(permission)
        } else {
            Stage::Initial
        }
    }

    fn advice(&self) -> Option<Advice> {
        if !self.installed || self.access.ready() {
            return None;
        }
        let ax = self.stage(Permission::Accessibility);
        let listen = self.stage(Permission::Listen);
        if [ax, listen].contains(&Stage::Reopened) {
            return Some(Advice {
                stage: Stage::Reopened,
                title: match (ax, listen) {
                    (Stage::Reopened, Stage::Reopened) => "重启后，辅助功能和输入监控仍未生效",
                    (Stage::Reopened, _) => "重启后，辅助功能仍未生效",
                    _ => "重启后，输入监控仍未生效",
                },
                first: "先打开开关。若已开却没打勾，选中该列表中的 TingKey，点「−」移除。",
                second: "点「+」添加「应用程序」里的 TingKey.app，打开开关，再重启听键。",
            });
        }
        if [ax, listen].contains(&Stage::Visited) {
            return Some(Advice {
                stage: Stage::Visited,
                title: "开关已打开，仍然没打勾？",
                first: "先点「重新检查」。若辅助功能或输入监控仍未生效，点「重启听键」。",
                second: "只会重启听键，无需重启 Mac。重新打开后会自动检查权限。",
            });
        }
        Some(Advice {
            stage: Stage::Initial,
            title: "在「系统设置 → 隐私与安全性」中允许 TingKey",
            first: "点上方「打开设置」，打开对应开关。返回时会自动检查权限。",
            second: "若开关已开却没打勾，先点「重新检查」，仍未生效再重启听键。",
        })
    }
    fn tip(&self) -> (&'static str, &'static str) {
        if !self.installed {
            return (
                "建议先把 TingKey.app 拖到「应用程序」，从那里打开再授权。",
                "点「显示并退出」可在访达中找到当前副本。移动后可能需要重新授权。",
            );
        }
        if self.ready() {
            if self.paused {
                return ("听键已暂停。", "请在菜单栏点击「启用语音输入」后再试。");
            }
            return (
                "准备就绪，打开任意编辑器试一试。",
                if self.config.hands_free {
                    "双击触发键可免按说话，再按一次结束。按 Esc 取消。"
                } else {
                    "等菜单栏出现麦克风图标后说话，按 Esc 可取消。"
                },
            );
        }
        if self.asr() && !self.access.allows(Permission::Microphone) {
            return (
                "请允许听键使用麦克风。",
                "在「隐私与安全性 → 麦克风」中打开 TingKey，返回后会自动检查。",
            );
        }
        if self.config_error || !self.available {
            return (
                "权限已就绪，请完成语音识别设置。",
                "关闭窗口后，仍可通过菜单栏的「使用引导」继续设置。",
            );
        }
        ("快捷键监听尚未就绪。", "请重新检查权限或退出后再打开听键。")
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}
fn label(parent: &NSView, frame: NSRect, size: f64, strong: bool) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(ns_string!(""), parent.mtm());
    field.setFrame(frame);
    let font = if strong {
        NSFont::boldSystemFontOfSize(size)
    } else {
        NSFont::systemFontOfSize(size)
    };
    field.setFont(Some(&font));
    if !strong {
        field.setTextColor(Some(&NSColor::secondaryLabelColor()));
    }
    parent.addSubview(&field);
    field
}
fn button(
    parent: &NSView,
    delegate: &AnyObject,
    tag: isize,
    title: &str,
    frame: NSRect,
) -> Retained<NSButton> {
    // The application delegate, retained by app::run, implements setupAction:.
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(
            &ns(title),
            Some(delegate),
            Some(sel!(setupAction:)),
            parent.mtm(),
        )
    };
    b.setFrame(frame);
    b.setTag(tag);
    parent.addSubview(&b);
    b
}
fn picture(parent: &NSView, frame: NSRect) -> Retained<NSImageView> {
    let icon = NSImageView::initWithFrame(NSImageView::alloc(parent.mtm()), frame);
    icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    parent.addSubview(&icon);
    icon
}

struct Row {
    icon: Retained<NSImageView>,
    symbol: &'static str,
    title: Retained<NSTextField>,
    detail: Retained<NSTextField>,
    action: Retained<NSButton>,
    status: Retained<NSTextField>,
}
impl Row {
    fn new(parent: &NSView, delegate: &AnyObject, y: f64, symbol: &'static str) -> Self {
        if y > 0. {
            let sep = NSBox::initWithFrame(NSBox::alloc(parent.mtm()), rect(54., y - 1., 460., 2.));
            sep.setBoxType(NSBoxType::Separator);
            parent.addSubview(&sep);
        }
        Self {
            symbol,
            icon: picture(parent, rect(17., y + 22., 23., 23.)),
            title: label(parent, rect(53., y + 34., 342., 21.), 14., true),
            detail: label(parent, rect(53., y + 12., 345., 19.), 12., false),
            action: button(parent, delegate, 0, "", rect(402., y + 18., 106., 30.)),
            status: label(parent, rect(432., y + 22., 78., 20.), 13., true),
        }
    }
    fn apply(&self, step: Step, stage: Stage) {
        use Status::*;
        let ok = matches!(step.status, Granted | Configured);
        let color = if ok {
            NSColor::systemGreenColor()
        } else if stage != Stage::Initial {
            NSColor::systemOrangeColor()
        } else if step.status == Managed {
            NSColor::secondaryLabelColor()
        } else {
            NSColor::controlAccentColor()
        };
        let name = if ok {
            "checkmark.circle.fill"
        } else if stage == Stage::Reopened {
            "exclamationmark.circle.fill"
        } else {
            self.symbol
        };
        let icon = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(name), None);
        self.icon.setImage(icon.as_deref());
        self.icon.setContentTintColor(Some(&color));
        let title = match stage {
            Stage::Initial => ns(step.title),
            Stage::Visited => ns(&format!("{}  ·  待确认", step.title)),
            Stage::Reopened => ns(&format!("{}  ·  未生效", step.title)),
        };
        self.title.setStringValue(&title);
        self.detail.setStringValue(&ns(step.detail));
        let show_button = matches!(step.status, Action(_) | Configured);
        self.action.setHidden(!show_button);
        self.status.setHidden(show_button);
        self.action.setTag(step.tag);
        let text = match step.status {
            Action(s) => s,
            Configured => "更改设置…",
            Managed => "无需授权",
            Granted => "已允许",
        };
        if show_button {
            self.action.setTitle(&ns(text));
        } else {
            self.status.setStringValue(&ns(text));
            self.status.setTextColor(Some(&color));
        }
    }
}

pub struct Guide {
    window: Retained<NSWindow>,
    headline: Retained<NSTextField>,
    subtitle: Retained<NSTextField>,
    progress: Retained<NSTextField>,
    bar: Retained<NSProgressIndicator>,
    rows: [Row; 4],
    notice: Retained<NSImageView>,
    tip: Retained<NSTextField>,
    hint: Retained<NSTextField>,
    extra: Retained<NSTextField>,
    restart: Retained<NSButton>,
    help: Retained<NSButton>,
    done: Retained<NSButton>,
}
impl Guide {
    pub fn new(mtm: MainThreadMarker, delegate: &AnyObject) -> Self {
        let bounds = rect(0., 0., 570., 548.);
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable;
        // Rust owns the window between presentations, including after red-close.
        let window = unsafe {
            let w = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                bounds,
                style,
                NSBackingStoreType::Buffered,
                false,
            );
            w.setReleasedWhenClosed(false);
            w
        };
        window.setTitle(ns_string!("听键 · 使用引导"));
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        window.setTitlebarAppearsTransparent(true);
        window.setMovableByWindowBackground(true);
        let background = NSBox::initWithFrame(NSBox::alloc(mtm), bounds);
        background.setBoxType(NSBoxType::Custom);
        background.setTitlePosition(NSTitlePosition::NoTitle);
        background.setBorderWidth(0.);
        background.setContentViewMargins(NSSize::new(0., 0.));
        background.setFillColor(&NSColor::windowBackgroundColor());
        window.setContentView(Some(&background));
        let view = background.contentView().expect("window contents");
        let icon = picture(&view, rect(21., 466., 70., 70.));
        let image = NSApplication::sharedApplication(mtm).applicationIconImage();
        icon.setImage(image.as_deref());
        let headline = label(&view, rect(102., 500., 290., 32.), 23., true);
        let subtitle = label(&view, rect(102., 472., 315., 23.), 13., false);
        let progress = label(&view, rect(437., 500., 110., 19.), 12., false);
        let bar = NSProgressIndicator::initWithFrame(
            NSProgressIndicator::alloc(mtm),
            rect(438., 481., 104., 12.),
        );
        bar.setIndeterminate(false);
        view.addSubview(&bar);
        let card = NSBox::initWithFrame(NSBox::alloc(mtm), rect(24., 185., 522., 266.));
        card.setTitlePosition(NSTitlePosition::NoTitle);
        card.setBoxType(NSBoxType::Custom);
        card.setBorderWidth(1.);
        card.setCornerRadius(13.);
        card.setBorderColor(&NSColor::separatorColor());
        card.setFillColor(&NSColor::controlBackgroundColor());
        card.setContentViewMargins(NSSize::new(0., 0.));
        view.addSubview(&card);
        let content = card.contentView().expect("box content");
        let rows = [
            Row::new(&content, delegate, 198., "waveform"),
            Row::new(&content, delegate, 132., "mic"),
            Row::new(&content, delegate, 66., "accessibility"),
            Row::new(&content, delegate, 0., "keyboard"),
        ];
        let notice = picture(&view, rect(28., 141., 20., 20.));
        let tip = label(&view, rect(55., 138., 490., 23.), 13., true);
        let hint = label(&view, rect(55., 114., 490., 21.), 12., false);
        let extra = label(&view, rect(55., 93., 490., 21.), 12., false);
        let separator = NSBox::initWithFrame(NSBox::alloc(mtm), rect(24., 71., 522., 2.));
        separator.setBoxType(NSBoxType::Separator);
        view.addSubview(&separator);
        let help = button(
            &view,
            delegate,
            HELP,
            "如何获取密钥？",
            rect(18., 20., 130., 32.),
        );
        let restart = button(
            &view,
            delegate,
            RESTART,
            "重启听键",
            rect(218., 20., 102., 32.),
        );
        button(
            &view,
            delegate,
            CHECK,
            "重新检查",
            rect(332., 20., 99., 32.),
        );
        let done = button(
            &view,
            delegate,
            DONE,
            "稍后设置",
            rect(435., 20., 117., 32.),
        );
        window.center();
        Self {
            window,
            headline,
            subtitle,
            progress,
            bar,
            rows,
            notice,
            tip,
            hint,
            extra,
            restart,
            help,
            done,
        }
    }
    pub fn visible(&self) -> bool {
        self.window.isVisible()
    }
    pub fn focused(&self) -> bool {
        self.window.isKeyWindow()
    }
    pub fn show(&self) {
        #[allow(deprecated)]
        NSApplication::sharedApplication(self.window.mtm()).activateIgnoringOtherApps(true);
        if self.window.isMiniaturized() {
            self.window.deminiaturize(None);
        }
        self.window.makeKeyAndOrderFront(None);
    }
    pub fn hide(&self) {
        self.window.orderOut(None);
    }
    pub fn update(&self, s: &State<'_>) {
        let ready = s.ready();
        let advice = s.advice();
        self.headline.setStringValue(&ns(if ready {
            "听键已就绪"
        } else if advice.as_ref().is_some_and(|a| a.stage != Stage::Initial) {
            "检查系统权限"
        } else {
            "欢迎使用听键"
        }));
        let hotkey = match s.config.trigger_hotkey.as_str() {
            "RightCommand" => "右 Command",
            other => other,
        };
        self.subtitle
            .setStringValue(&ns(&format!("按住 {hotkey} 说话，松手成字。")));
        let (n, total) = s.progress();
        self.progress
            .setStringValue(&ns(&format!("已完成  {n} / {total}")));
        self.bar.setMaxValue(total as f64);
        self.bar.setDoubleValue(n as f64);
        for (row, step) in self.rows.iter().zip(s.steps()) {
            let stage = permission(step.tag).map_or(Stage::Initial, |p| s.stage(p));
            row.apply(step, stage);
        }
        self.restart.setHidden(!s.can_restart());
        let (symbol, color) = if let Some(note) = &advice {
            self.tip.setStringValue(&ns(note.title));
            self.hint.setStringValue(&ns(note.first));
            self.extra.setStringValue(&ns(note.second));
            match note.stage {
                Stage::Initial => ("info.circle.fill", NSColor::controlAccentColor()),
                Stage::Visited => ("arrow.clockwise.circle.fill", NSColor::controlAccentColor()),
                Stage::Reopened => ("exclamationmark.circle.fill", NSColor::systemOrangeColor()),
            }
        } else {
            let (tip, hint) = s.tip();
            self.tip.setStringValue(&ns(tip));
            self.hint.setStringValue(&ns(hint));
            self.extra.setStringValue(ns_string!(""));
            if ready && !s.paused && s.installed {
                ("checkmark.circle.fill", NSColor::systemGreenColor())
            } else {
                ("info.circle.fill", NSColor::controlAccentColor())
            }
        };
        self.notice.setImage(
            NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(symbol), None)
                .as_deref(),
        );
        self.notice.setContentTintColor(Some(&color));
        let (tag, title) = if !s.installed {
            (REVEAL, "显示并退出")
        } else if advice.is_some_and(|a| a.stage == Stage::Reopened) {
            (LOCATE, "在访达中显示")
        } else if s.asr() && !s.available {
            (HELP, "如何获取密钥？")
        } else {
            (menu::SHORTCUTS, "快捷键设置…")
        };
        self.help.setTag(tag);
        self.help.setTitle(&ns(title));
        self.rows[0]
            .action
            .setKeyEquivalent(&ns(if !s.available && s.installed {
                "\r"
            } else {
                ""
            }));
        self.done.setTitle(&ns(if ready {
            "完成设置"
        } else {
            "稍后设置"
        }));
        self.done
            .setKeyEquivalent(&ns(if ready { "\r" } else { "" }));
    }
    // Render only this app's synthetic, empty setup view. No desktop capture.
    pub fn smoke(&self, cfg: &Config) -> bool {
        let missing = Permissions {
            microphone: Access::Unrequested,
            listen: false,
            accessibility: false,
            post: false,
        };
        let mut state = State {
            config: cfg,
            access: missing,
            available: false,
            config_error: false,
            credential_error: None,
            tap_live: false,
            paused: false,
            installed: true,
            visits: Visits::default(),
        };
        self.update(&state);
        if self.rows[1].action.tag() != MIC
            || self.bar.doubleValue() != 0.
            || self.done.title().to_string() != "稍后设置"
            || !self.restart.isHidden()
            || !self.preview("initial")
        {
            return false;
        }
        state.available = true;
        state.access.microphone = Access::Allowed;
        state.visits.visit(Permission::Accessibility);
        state.visits.visit(Permission::Listen);
        self.update(&state);
        if self.restart.isHidden()
            || self.restart.tag() != RESTART
            || self.bar.doubleValue() != 2.
            || !self.rows[1].action.isHidden()
            || !self.preview("restart")
        {
            return false;
        }
        state.access.accessibility = true;
        state.access.post = true;
        state.visits.clear_granted(state.access);
        state.visits.listen = Stage::Reopened;
        self.update(&state);
        if self.bar.doubleValue() != 3.
            || !self.rows[2].action.isHidden()
            || self.rows[3].action.tag() != LISTEN
            || self.help.tag() != LOCATE
            || !self.extra.stringValue().to_string().contains("TingKey.app")
            || !self.preview("repair")
        {
            return false;
        }
        state.access.listen = true;
        state.visits.clear_granted(state.access);
        state.tap_live = true;
        self.update(&state);
        self.rows[1].action.isHidden()
            && self.bar.doubleValue() == 4.
            && self.restart.isHidden()
            && self.done.title().to_string() == "完成设置"
            && self.preview("ready")
    }
    fn preview(&self, stage: &str) -> bool {
        if std::env::var("TINGKEY_SETUP_STAGE")
            .as_deref()
            .unwrap_or("initial")
            != stage
        {
            return true;
        }
        if let Some(path) = std::env::var_os("TINGKEY_SETUP_PREVIEW") {
            // Exercise the life cycle without taking keyboard focus from the
            // user's current app. The preview uses a fixed, empty configuration.
            self.window.orderBack(None);
            if !self.visible() {
                return false;
            }
            let view = self.window.contentView().expect("setup view");
            let bounds = view.bounds();
            let Some(rep) = view.bitmapImageRepForCachingDisplayInRect(bounds) else {
                return false;
            };
            view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
            let png = unsafe {
                rep.representationUsingType_properties(
                    NSBitmapImageFileType::PNG,
                    &NSDictionary::new(),
                )
            };
            if png.is_none_or(|data| std::fs::write(&path, data.to_vec()).is_err()) {
                return false;
            }
            self.window.close();
            if self.visible() {
                return false;
            }
            self.window.orderBack(None);
            if !self.visible() {
                return false;
            }
            self.hide();
            if self.visible() {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(config: &Config) -> State<'_> {
        State {
            config,
            access: Permissions {
                microphone: Access::Allowed,
                accessibility: true,
                post: true,
                listen: true,
            },
            available: true,
            config_error: false,
            credential_error: None,
            tap_live: true,
            paused: false,
            installed: true,
            visits: Visits::default(),
        }
    }

    #[test]
    fn first_launch_and_lost_permissions_show_guide() {
        let config = Config::default();
        let mut s = state(&config);
        assert!(s.should_open(false));
        assert!(!s.should_open(true));
        assert_eq!(s.progress(), (4, 4));
        s.access.listen = false;
        assert!(s.should_open(true));
        assert_eq!(s.progress(), (3, 4));
        assert_eq!(permission(s.steps()[3].tag), Some(Permission::Listen));
        s.access.post = false;
        assert_eq!(s.progress(), (2, 4));
        assert_eq!(
            permission(s.steps()[2].tag),
            Some(Permission::Accessibility)
        );
        s.access.accessibility = false;
        assert_eq!(s.progress(), (2, 4));
    }

    #[test]
    fn mic_request_is_explicit_and_denial_opens_settings() {
        let config = Config::default();
        let mut s = state(&config);
        s.access.microphone = Access::Unrequested;
        assert_eq!(s.steps()[1].status, Status::Action("允许访问…"));
        assert!(!s.ready());
        s.access.microphone = Access::Denied;
        assert_eq!(s.steps()[1].status, Status::Action("打开设置"));
        assert!(
            s.access
                .request(Permission::Microphone, true)
                .unwrap()
                .ends_with("Privacy_Microphone")
        );
    }

    #[test]
    fn ime_never_asks_for_microphone() {
        let config = Config {
            backend: Backend::Ime,
            ..Config::default()
        };
        let mut s = state(&config);
        s.access.microphone = Access::Unrequested;
        assert_eq!(s.access.request(Permission::Microphone, false), None);
        assert_eq!(s.steps()[1].status, Status::Managed);
        assert_eq!(s.progress(), (3, 3));
        assert!(s.ready());
        s.available = false;
        assert_eq!(s.progress(), (2, 3));
        assert!(s.should_open(true));
    }

    #[test]
    fn config_and_tap_problems_are_not_hidden_by_granted_permissions() {
        let config = Config::default();
        let mut s = state(&config);
        s.available = false;
        assert!(!s.ready());
        assert_eq!(s.steps()[0].tag, menu::ASR);
        s.config_error = true;
        assert_eq!(s.steps()[0].tag, menu::CONFIG);
        s.config_error = false;
        s.available = true;
        s.tap_live = false;
        assert!(!s.ready());
    }

    #[test]
    fn advise_restart_only_after_settings_and_repair_only_after_reopen() {
        let config = Config::default();
        let mut s = state(&config);
        s.access.listen = false;
        s.access.post = false;
        assert_eq!(s.advice().unwrap().stage, Stage::Initial);
        assert!(!s.can_restart());
        s.visits.visit(Permission::Accessibility);
        assert_eq!(s.advice().unwrap().stage, Stage::Visited);
        assert!(s.can_restart());
        assert_eq!(s.stage(Permission::Listen), Stage::Initial);
        s.visits.accessibility = Stage::Reopened;
        assert_eq!(s.advice().unwrap().title, "重启后，辅助功能仍未生效");
        s.visits.listen = Stage::Reopened;
        assert_eq!(
            s.advice().unwrap().title,
            "重启后，辅助功能和输入监控仍未生效"
        );
        s.access.post = true;
        assert_eq!(s.advice().unwrap().title, "重启后，输入监控仍未生效");
        s.access.listen = true;
        assert!(s.advice().is_none());
        assert!(!s.can_restart());
    }

    #[test]
    fn microphone_only_and_uninstalled_copies_never_suggest_readding() {
        let config = Config::default();
        let mut s = state(&config);
        s.access.microphone = Access::Denied;
        s.visits.listen = Stage::Reopened;
        assert!(!s.can_restart());
        assert!(s.advice().is_none());
        assert!(s.tip().0.contains("麦克风"));
        s.access.listen = false;
        s.installed = false;
        assert!(s.tip().0.contains("应用程序"));
        assert!(!s.can_restart());
        assert!(s.advice().is_none());
    }

    #[test]
    fn application_folder_detection_uses_path_components() {
        let home = Path::new("/Users/test");
        assert!(in_applications(
            Path::new("/Applications/TingKey.app"),
            home
        ));
        assert!(in_applications(
            Path::new("/Users/test/Applications/TingKey.app"),
            home
        ));
        assert!(!in_applications(
            Path::new("/Applications-old/TingKey.app"),
            home
        ));
        assert!(!on_installer(Path::new(
            "/Volumes/Work/Applications/TingKey.app"
        )));
        assert!(on_installer(Path::new(
            "/private/tmp/AppTranslocation/test/TingKey.app"
        )));
    }
}
