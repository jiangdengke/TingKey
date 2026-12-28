//! Non-activating status capsule. Only fixed UI labels and four aggregate
//! levels reach this view. It never handles keys, PCM or recognition results.
mod motion;

use crate::{
    brand::{COLORS, color},
    platform::Timer,
};
use motion::{DOT, Mark, Motion};
use objc2::{MainThreadOnly, rc::Retained};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSBackingStoreType,
    NSBox, NSBoxType, NSColor, NSFloatingWindowLevel, NSFont, NSImage, NSImageScaling, NSImageView,
    NSPanel, NSScreen, NSTextField, NSTitlePosition, NSView, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior as Behavior, NSWindowStyleMask as Style, NSWorkspace,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSPoint, NSRect, NSSize, NSString, ns_string};
use tingkey::config::Output;

const HEIGHT: f64 = 50.;
const CANVAS: f64 = 480.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    Starting,
    Recording {
        live: bool,
        delayed: bool,
        latched: bool,
        output: Output,
    },
    Processing,
    ReleaseKeys,
    Done(Output),
    Error(&'static str),
}

impl Cue {
    fn content(self) -> (Mark, &'static str, &'static str) {
        match self {
            Self::Starting => (Mark::Busy, "准备麦克风", ""),
            Self::Recording {
                live,
                delayed,
                latched,
                output,
            } => {
                let title = if latched {
                    "免按录音中，再按结束"
                } else {
                    "录音中"
                };
                let badge = match output {
                    Output::Copy => "仅复制",
                    Output::Paste => "结束后粘贴",
                    Output::Unicode if delayed => "等待输入框",
                    Output::Unicode if live => "实时输入",
                    Output::Unicode if latched => "结束后输入",
                    Output::Unicode => "松手后输入",
                };
                (Mark::Listening, title, badge)
            }
            Self::Processing => (Mark::Busy, "正在识别", ""),
            Self::ReleaseKeys => (Mark::Still, "请松开修饰键", ""),
            Self::Done(Output::Copy) => (Mark::Success, "已复制", ""),
            Self::Done(_) => (Mark::Success, "已完成", ""),
            Self::Error(reason) => (Mark::Warning, reason, ""),
        }
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn pill(parent: &NSView, height: f64, fill: &NSColor) -> Retained<NSBox> {
    let view = NSBox::initWithFrame(NSBox::alloc(parent.mtm()), rect(0., 0., height, height));
    view.setBoxType(NSBoxType::Custom);
    view.setTitlePosition(NSTitlePosition::NoTitle);
    view.setContentViewMargins(NSSize::new(0., 0.));
    view.setBorderWidth(0.);
    view.setCornerRadius(height / 2.);
    view.setFillColor(fill);
    parent.addSubview(&view);
    view
}

fn label(parent: &NSView, size: f64) -> Retained<NSTextField> {
    let view = NSTextField::labelWithString(ns_string!(""), parent.mtm());
    view.setFont(Some(&NSFont::systemFontOfSize_weight(size, 0.23)));
    parent.addSubview(&view);
    view
}

pub struct Feedback {
    panel: Retained<NSPanel>,
    background: Retained<NSBox>,
    bars: [Retained<NSBox>; 4],
    icon: Retained<NSImageView>,
    text: Retained<NSTextField>,
    badge: Retained<NSBox>,
    detail: Retained<NSTextField>,
    cue: Option<Cue>,
    mark: Mark,
    expires: Option<u64>,
    motion: Motion,
    reduced: bool,
    timer: Timer,
}

impl Feedback {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let bounds = rect(0., 0., CANVAS, HEIGHT + 12.);
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            bounds,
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
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        panel.setHasShadow(true);
        // Keep the window still. Only its contents move when the title changes.
        let canvas = NSView::initWithFrame(NSView::alloc(mtm), bounds);
        panel.setContentView(Some(&canvas));
        let background = pill(&canvas, HEIGHT, &NSColor::textBackgroundColor());
        background.setBorderColor(&NSColor::separatorColor());
        background.setBorderWidth(0.5);
        let bars = COLORS.map(|rgb| pill(&canvas, DOT, &color(rgb)));
        let icon = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(0., 0., 22., 22.));
        icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        canvas.addSubview(&icon);
        let text = label(&canvas, 14.);
        let badge = pill(&canvas, 26., &NSColor::clearColor());
        let detail = label(&canvas, 12.);
        Self {
            panel,
            background,
            bars,
            icon,
            text,
            badge,
            detail,
            cue: None,
            mark: Mark::Still,
            expires: None,
            motion: Motion::default(),
            reduced: false,
            timer: Timer::default(),
        }
    }

    pub fn deadline(&self) -> Option<u64> {
        self.expires
    }

    pub fn expire(&mut self, now: u64) {
        if self.expires.is_some_and(|at| at <= now) {
            self.expires = None;
            // Keep the cue so an unrelated menu refresh cannot repeat an error.
            self.hide(now);
        }
    }

    pub fn clear(&mut self) {
        self.cue = None;
        self.expires = None;
        self.close();
    }

    fn close(&mut self) {
        self.timer.cancel();
        self.motion = Motion::default();
        if self.panel.isVisible() {
            self.panel.orderOut(None);
            self.panel.setAlphaValue(0.);
        }
    }

    pub fn dismiss(&mut self, now: u64) {
        if matches!(self.cue, Some(Cue::Done(_))) && self.expires.is_some() {
            return;
        }
        if self.cue.take().is_some() {
            self.expires = None;
            self.hide(now);
        }
    }

    fn hide(&mut self, now: u64) {
        if self.panel.isVisible() {
            self.motion.transition(now, 0.);
            self.animate(now, [0; 4]);
        }
    }

    pub fn refresh_motion(&mut self, now: u64) {
        self.reduced = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        if self.panel.isVisible() {
            self.animate(now, [0; 4]);
        }
    }

    pub fn show(&mut self, cue: Cue, now: u64) {
        if self.cue == Some(cue) {
            return;
        }
        let Some(screen) = NSScreen::mainScreen(self.panel.mtm()) else {
            return;
        };
        let (mark, title, badge) = cue.content();
        self.cue = Some(cue);
        self.mark = mark;
        self.expires = match cue {
            Cue::Done(_) => Some(now + 550),
            Cue::Error(_) => Some(now + 4000),
            _ => None,
        };
        let area = screen.visibleFrame();
        self.panel.setFrameOrigin(NSPoint::new(
            (area.origin.x + (area.size.width - CANVAS) / 2.).round(),
            area.origin.y + 44.,
        ));
        let symbol = match mark {
            Mark::Warning => Some(("exclamationmark.circle.fill", NSColor::systemOrangeColor())),
            Mark::Success => Some(("checkmark.circle.fill", NSColor::systemGreenColor())),
            _ => None,
        };
        self.icon.setHidden(symbol.is_none());
        for bar in &self.bars {
            bar.setHidden(symbol.is_some());
        }
        let mut width = if let Some((name, tint)) = symbol {
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(name),
                None,
            );
            self.icon.setImage(image.as_deref());
            self.icon.setContentTintColor(Some(&tint));
            16. + 22. + 9.
        } else {
            18. + 33. + 12.
        };
        self.text.setStringValue(&NSString::from_str(title));
        self.text.sizeToFit();
        width += self.text.frame().size.width.ceil();
        self.badge.setHidden(badge.is_empty());
        self.detail.setHidden(badge.is_empty());
        if badge.is_empty() {
            width += 20.;
        } else {
            if matches!(cue, Cue::Recording { live: true, .. }) {
                // AppKit's two built-in appearance names are process-lifetime constants.
                let (light, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
                let best = self
                    .panel
                    .effectiveAppearance()
                    .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[light, dark]));
                let (bg, ink) = if best.as_deref() == Some(dark) {
                    (0x1D406B, 0xD1E4FF)
                } else {
                    (0xE3EFFF, 0x124D99)
                };
                self.badge.setFillColor(&color(bg));
                self.detail.setTextColor(Some(&color(ink)));
            } else {
                self.badge
                    .setFillColor(&NSColor::systemGrayColor().colorWithAlphaComponent(0.12));
                self.detail.setTextColor(Some(&NSColor::labelColor()));
            }
            self.detail.setStringValue(&NSString::from_str(badge));
            self.detail.sizeToFit();
            width += 10. + self.detail.frame().size.width.ceil() + 20. + 12.;
        }
        self.motion.transition(now, width);
        self.reduced = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        self.animate(now, [0; 4]);
        if !self.panel.isVisible() {
            self.panel.orderFrontRegardless();
        }
    }

    pub fn animate(&mut self, now: u64, levels: [u8; 4]) {
        let (f, running) = self.motion.sample(now, self.mark, levels, self.reduced);
        if !running && f.opacity == 0. {
            self.close();
            return;
        }
        self.timer.animate(running);
        let x = ((CANVAS - f.width) / 2.).round();
        let y = (10. * f.opacity).round();
        let mid = y + HEIGHT / 2.;
        let bg = rect(x, y, CANVAS - 2. * x, HEIGHT);
        if self.panel.alphaValue() != f.opacity {
            self.panel.setAlphaValue(f.opacity);
        }
        if self.background.frame() != bg || self.text.alphaValue() != f.label {
            self.background.setFrame(bg);
            self.panel.invalidateShadow();
            let icon = !self.icon.isHidden();
            self.icon.setFrameOrigin(NSPoint::new(x + 16., mid - 11.));
            self.text.setFrameOrigin(NSPoint::new(
                x + if icon { 47. } else { 63. },
                (mid - self.text.frame().size.height / 2.).round(),
            ));
            self.text.setAlphaValue(f.label);
            self.icon.setAlphaValue(f.label);
            if !self.badge.isHidden() {
                let size = self.detail.frame().size;
                let left = (CANVAS - x - 12. - size.width.ceil() - 20.)
                    .max(x + 63. + self.text.frame().size.width.ceil() + 6.);
                self.badge
                    .setFrame(rect(left, mid - 13., size.width.ceil() + 20., 26.));
                self.detail
                    .setFrameOrigin(NSPoint::new(left + 10., (mid - size.height / 2.).round()));
                self.detail.setAlphaValue(f.label);
                self.badge.setAlphaValue(f.label);
            }
        }
        if self.icon.isHidden() {
            for (i, bar) in self.bars.iter().enumerate() {
                let h = (f.heights[i] * 2.).round() / 2.;
                let frame = rect(x + 18. + i as f64 * 9., mid + f.offsets[i] - h / 2., DOT, h);
                if bar.frame() != frame {
                    bar.setFrame(frame);
                }
            }
        }
    }

    pub fn smoke(&mut self) -> bool {
        let recording = Cue::Recording {
            live: true,
            delayed: false,
            latched: false,
            output: Output::Unicode,
        };
        self.show(Cue::Starting, 0);
        self.show(recording, 90);
        self.animate(320, [80, 234, 160, 76]);
        let shown = self.panel.isVisible()
            && !self.panel.isKeyWindow()
            && self.panel.ignoresMouseEvents()
            && self.bars[1].frame().size.height > DOT
            && self.badge.frame().size.width > 20.;
        self.show(
            Cue::Recording {
                live: true,
                delayed: true,
                latched: false,
                output: Output::Unicode,
            },
            340,
        );
        let waiting =
            self.mark == Mark::Listening && self.detail.stringValue().to_string() == "等待输入框";
        self.show(
            Cue::Recording {
                live: false,
                delayed: false,
                latched: false,
                output: Output::Unicode,
            },
            370,
        );
        let final_only =
            self.mark == Mark::Listening && self.detail.stringValue().to_string() == "松手后输入";
        self.show(Cue::Processing, 400);
        self.show(Cue::Done(Output::Unicode), 700);
        self.expire(1250);
        self.animate(1400, [0; 4]);
        let done = !self.panel.isVisible() && self.deadline().is_none();
        self.show(
            Cue::Recording {
                live: false,
                delayed: false,
                latched: true,
                output: Output::Unicode,
            },
            1450,
        );
        self.animate(1650, [0; 4]);
        let text = self.text.frame();
        let separated = text.origin.x + text.size.width < self.badge.frame().origin.x;
        self.dismiss(1700);
        self.animate(1860, [0; 4]);
        let cancelled = !self.panel.isVisible() && self.deadline().is_none();
        self.show(Cue::Error("识别连接中断，请检查网络"), 1900);
        self.animate(2200, [0; 4]);
        self.expire(5900);
        self.animate(6100, [0; 4]);
        let hidden = !self.panel.isVisible() && self.deadline().is_none();
        self.clear();
        shown && waiting && final_only && done && hidden && separated && cancelled
    }
}
