//! Non-activating status panel. It never receives focus or displays dictated text.
use objc2::{MainThreadOnly, rc::Retained};
use objc2_app_kit::{
    NSBackingStoreType, NSBox, NSBoxType, NSColor, NSFloatingWindowLevel, NSFont, NSImage,
    NSImageScaling, NSImageView, NSPanel, NSScreen, NSTextField, NSTitlePosition,
    NSWindowCollectionBehavior as Behavior, NSWindowStyleMask as Style,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString, ns_string};
use std::cell::Cell;

pub struct Feedback {
    panel: Retained<NSPanel>,
    icon: Retained<NSImageView>,
    text: Retained<NSTextField>,
    expires: Cell<Option<u64>>,
    last_error: Cell<Option<&'static str>>,
}

impl Feedback {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let rect = NSRect::new(NSPoint::new(0., 0.), NSSize::new(240., 44.));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            rect,
            Style::Borderless | Style::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // The panel is retained by this Rust value and only ordered in/out.
        unsafe {
            panel.setReleasedWhenClosed(false);
        }
        panel.setFloatingPanel(true);
        panel.setLevel(NSFloatingWindowLevel);
        panel.setHidesOnDeactivate(false);
        panel.setIgnoresMouseEvents(true);
        panel.setCollectionBehavior(
            Behavior::CanJoinAllSpaces
                | Behavior::FullScreenAuxiliary
                | Behavior::Transient
                | Behavior::IgnoresCycle,
        );
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        let capsule = NSBox::initWithFrame(NSBox::alloc(mtm), rect);
        capsule.setBoxType(NSBoxType::Custom);
        capsule.setTitlePosition(NSTitlePosition::NoTitle);
        capsule.setFillColor(&NSColor::windowBackgroundColor());
        capsule.setBorderWidth(1.);
        capsule.setBorderColor(&NSColor::separatorColor());
        capsule.setCornerRadius(22.);
        capsule.setContentViewMargins(NSSize::new(0., 0.));
        panel.setContentView(Some(&capsule));
        let content = capsule.contentView().expect("panel content");
        let icon = NSImageView::initWithFrame(
            NSImageView::alloc(mtm),
            NSRect::new(NSPoint::new(16., 11.), NSSize::new(20., 20.)),
        );
        icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        content.addSubview(&icon);
        let text = NSTextField::labelWithString(ns_string!(""), mtm);
        text.setFont(Some(&NSFont::boldSystemFontOfSize(14.)));
        content.addSubview(&text);
        Self {
            panel,
            icon,
            text,
            expires: Cell::new(None),
            last_error: Cell::new(None),
        }
    }
    pub fn deadline(&self) -> Option<u64> {
        self.expires.get()
    }
    pub fn expire(&self, now: u64) {
        if self.expires.get().is_some_and(|at| at <= now) {
            self.expires.set(None);
            self.panel.orderOut(None);
        }
    }
    pub fn clear(&self) {
        self.last_error.set(None);
        self.expires.set(None);
        if self.panel.isVisible() {
            self.panel.orderOut(None);
        }
    }
    pub fn error(&self, message: &'static str, now: u64) {
        if self.last_error.get() == Some(message) {
            return;
        }
        self.last_error.set(Some(message));
        self.expires.set(Some(now + 4000));
        self.present(
            message,
            "exclamationmark.triangle.fill",
            &NSColor::systemOrangeColor(),
        );
    }
    pub fn active(&self, message: &'static str, recording: bool) {
        self.last_error.set(None);
        self.expires.set(None);
        if recording {
            self.present(message, "mic.fill", &NSColor::systemRedColor());
        } else {
            self.present(message, "waveform", &NSColor::systemTealColor());
        }
    }
    fn present(&self, message: &'static str, symbol: &str, color: &NSColor) {
        let Some(screen) = NSScreen::mainScreen(self.panel.mtm()) else {
            return;
        };
        let area = screen.visibleFrame();
        let icon = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(symbol),
            None,
        );
        self.icon.setImage(icon.as_deref());
        self.icon.setContentTintColor(Some(color));
        self.text.setStringValue(&NSString::from_str(message));
        self.text.sizeToFit();
        let text_size = self.text.frame().size;
        let width = (text_size.width + 64.).ceil();
        self.panel.setFrame_display(
            NSRect::new(
                NSPoint::new(
                    (area.origin.x + (area.size.width - width) / 2.).round(),
                    area.origin.y + 54.,
                ),
                NSSize::new(width, 44.),
            ),
            true,
        );
        self.text
            .setFrameOrigin(NSPoint::new(44., ((42. - text_size.height) / 2.).round()));
        if !self.panel.isVisible() {
            self.panel.orderFrontRegardless();
        }
    }
    pub fn smoke(&self) -> bool {
        self.active("录音中，松开结束", true);
        let shown =
            self.panel.isVisible() && !self.panel.isKeyWindow() && self.panel.ignoresMouseEvents();
        self.active("正在识别", false);
        self.error("识别连接中断，请检查网络", 1);
        self.expire(4001);
        shown && !self.panel.isVisible() && self.deadline().is_none()
    }
}
