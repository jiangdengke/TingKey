//! Shared colors for the menu bar and the recording indicator.
use objc2::{rc::Retained, runtime::Bool};
use objc2_app_kit::{NSBezierPath, NSColor, NSImage};
use objc2_foundation::{NSPoint, NSRect, NSSize};

pub const COLORS: [u32; 4] = [0x4285F4, 0xEA4335, 0xFBBC04, 0x34A853];

pub fn color(rgb: u32) -> Retained<NSColor> {
    let channel = |shift: u32| f64::from((rgb >> shift) & 255) / 255.;
    NSColor::colorWithSRGBRed_green_blue_alpha(channel(16), channel(8), channel(0), 1.)
}

pub fn menu_image() -> Retained<NSImage> {
    // Keep the four strokes on whole points at both 1x and 2x. AppKit
    // rasterizes the same image again if the display scale changes.
    let draw = block2::RcBlock::new(|rect: NSRect| {
        for (i, (rgb, height)) in COLORS.into_iter().zip([10., 16., 12., 8.]).enumerate() {
            let bar = NSRect::new(
                NSPoint::new(
                    rect.origin.x + 5. * i as f64,
                    rect.origin.y + (rect.size.height - height) / 2.,
                ),
                NSSize::new(3., height),
            );
            color(rgb).setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bar, 1.5, 1.5).fill();
        }
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(18., 18.), false, &draw);
    image.setTemplate(false);
    image
}
