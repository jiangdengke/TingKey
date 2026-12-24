//! Accessibility adapter for an editable control. No AXValue attribute,
//! surrounding text or selected user text is fetched. All ranges use UTF-16.
use super::cf::{CFEqual, NIL, Owned, Ref};
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_foundation::{NSString, ns_string};
use std::{cell::OnceCell, ops::Range, path::Path};
use tingkey::inline::{Draft, Editor, Position};

#[repr(C)]
#[derive(Default)]
struct CFRange {
    location: isize,
    length: isize,
}
const RANGE: u32 = 4; // kAXValueTypeCFRange
const INDEX: i32 = 14; // kCFNumberCFIndexType
const UNSUPPORTED: i32 = -25205;
const NO_VALUE: i32 = -25212;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> Ref;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementSetMessagingTimeout(element: Ref, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(element: Ref, key: Ref, value: *mut Ref) -> i32;
    fn AXUIElementIsAttributeSettable(element: Ref, key: Ref, settable: *mut u8) -> i32;
    fn AXUIElementSetAttributeValue(element: Ref, key: Ref, value: Ref) -> i32;
    fn AXUIElementCopyParameterizedAttributeNames(element: Ref, names: *mut Ref) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: Ref,
        key: Ref,
        parameter: Ref,
        value: *mut Ref,
    ) -> i32;
    fn AXValueCreate(kind: u32, value: *const CFRange) -> Ref;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(value: Ref, kind: u32, out: *mut CFRange) -> bool;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFGetTypeID(obj: Ref) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: Ref, kind: i32, out: *mut isize) -> u8;
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayContainsValue(array: Ref, range: CFRange, item: Ref) -> u8;
}

fn string(s: &NSString) -> Ref {
    s as *const NSString as Ref
}
fn attr(element: &Owned, key: &NSString) -> Result<Owned, i32> {
    let mut value = NIL;
    // AX Copy calls transfer a +1 on success. Borrow the attribute name
    // only for the duration of the call.
    unsafe {
        let err = AXUIElementCopyAttributeValue(element.raw(), string(key), &mut value);
        if err != 0 {
            return Err(err);
        }
        Owned::take(value).ok_or(NO_VALUE)
    }
}
fn equals(value: &Owned, s: &NSString) -> bool {
    unsafe { CFEqual(value.raw(), string(s)) != 0 }
}
fn ax_range(range: Range<usize>) -> Option<Owned> {
    let cf = CFRange {
        location: range.start.try_into().ok()?,
        length: range.end.checked_sub(range.start)?.try_into().ok()?,
    };
    unsafe { Owned::take(AXValueCreate(RANGE, &cf)) }
}
pub(super) fn foreground() -> Option<i32> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|a| a.processIdentifier())
        .filter(|pid| *pid > 0)
}
pub(super) fn secure() -> bool {
    unsafe { IsSecureEventInputEnabled() != 0 }
}

pub(super) struct Focus {
    pid: i32,
    element: Owned,
    deferred: OnceCell<bool>,
}
impl Focus {
    pub fn current(pid: i32) -> Option<Self> {
        unsafe {
            let app = Owned::take(AXUIElementCreateApplication(pid))?;
            if AXUIElementSetMessagingTimeout(app.raw(), 0.05) != 0 {
                return None;
            }
            let element = attr(&app, ns_string!("AXFocusedUIElement")).ok()?;
            if CFGetTypeID(element.raw()) != AXUIElementGetTypeID() {
                return None;
            }
            Some(Self {
                pid,
                element,
                deferred: OnceCell::new(),
            })
        }
    }
    pub fn current_and_safe(&self) -> bool {
        if secure() || foreground() != Some(self.pid) {
            return false;
        }
        Self::current(self.pid)
            .is_some_and(|other| unsafe { CFEqual(self.element.raw(), other.element.raw()) != 0 })
    }
    pub fn password(&self) -> bool {
        attr(&self.element, ns_string!("AXSubrole"))
            .is_ok_and(|s| equals(&s, ns_string!("AXSecureTextField")))
    }
    pub fn draft(&self) -> Option<Draft> {
        let role = attr(&self.element, ns_string!("AXRole")).ok()?;
        if ![
            ns_string!("AXTextArea"),
            ns_string!("AXTextField"),
            ns_string!("AXComboBox"),
        ]
        .iter()
        .any(|name| equals(&role, name))
        {
            return None;
        }
        let e = self.element.raw();
        unsafe {
            if AXUIElementSetMessagingTimeout(e, 0.05) != 0 {
                return None;
            }
            for name in [
                ns_string!("AXSelectedTextRange"),
                ns_string!("AXSelectedText"),
            ] {
                if name == ns_string!("AXSelectedText") && self.asynchronous() {
                    continue;
                }
                let mut writable = 0;
                if AXUIElementIsAttributeSettable(e, string(name), &mut writable) != 0
                    || writable == 0
                {
                    return None;
                }
            }
            let mut names = NIL;
            if AXUIElementCopyParameterizedAttributeNames(e, &mut names) != 0 {
                return None;
            }
            let names = Owned::take(names)?;
            let all = CFRange {
                location: 0,
                length: CFArrayGetCount(names.raw()),
            };
            if CFArrayContainsValue(names.raw(), all, string(ns_string!("AXStringForRange"))) == 0 {
                return None;
            }
        }
        Draft::begin(self)
    }
    fn set(&self, name: &NSString, value: Ref) -> bool {
        self.current_and_safe()
            && !self.password()
            && unsafe { AXUIElementSetAttributeValue(self.element.raw(), string(name), value) == 0 }
    }
}

impl Editor for Focus {
    fn asynchronous(&self) -> bool {
        *self.deferred.get_or_init(|| {
            NSRunningApplication::runningApplicationWithProcessIdentifier(self.pid)
                .and_then(|app| app.bundleURL())
                .and_then(|url| url.path())
                .is_some_and(|path| {
                    let frameworks = Path::new(&path.to_string()).join("Contents/Frameworks");
                    frameworks.join("Electron Framework.framework").is_dir()
                        || frameworks
                            .join("Google Chrome Framework.framework")
                            .is_dir()
                        || frameworks.join("Chromium Framework.framework").is_dir()
                })
        })
    }
    fn position(&self) -> Option<Position> {
        let e = &self.element;
        let value = attr(e, ns_string!("AXSelectedTextRange")).ok()?;
        let total = attr(e, ns_string!("AXNumberOfCharacters")).ok()?;
        let mut range = CFRange::default();
        let mut count = 0;
        unsafe {
            // AX values are supplied by another app. Validate their types and
            // reject multiple insertion points before doing any arithmetic.
            match attr(e, ns_string!("AXSelectedTextRanges")) {
                Ok(list)
                    if CFGetTypeID(list.raw()) == CFArrayGetTypeID()
                        && CFArrayGetCount(list.raw()) == 1 => {}
                Err(UNSUPPORTED | NO_VALUE) => {}
                _ => return None,
            }
            if CFGetTypeID(value.raw()) != AXValueGetTypeID()
                || !AXValueGetValue(value.raw(), RANGE, &mut range)
                || CFGetTypeID(total.raw()) != CFNumberGetTypeID()
                || CFNumberGetValue(total.raw(), INDEX, &mut count) == 0
            {
                return None;
            }
        }
        let start = usize::try_from(range.location).ok()?;
        let end = start.checked_add(range.length.try_into().ok()?)?;
        let characters = count.try_into().ok()?;
        (end <= characters).then_some(Position {
            selection: start..end,
            characters,
        })
    }
    fn matches(&self, range: Range<usize>, expected: &str) -> bool {
        let Some(parameter) = ax_range(range) else {
            return false;
        };
        let mut text = NIL;
        unsafe {
            if AXUIElementCopyParameterizedAttributeValue(
                self.element.raw(),
                string(ns_string!("AXStringForRange")),
                parameter.raw(),
                &mut text,
            ) != 0
            {
                return false;
            }
            Owned::take(text).is_some_and(|value| equals(&value, &NSString::from_str(expected)))
        }
    }
    fn select(&self, range: Range<usize>) -> bool {
        ax_range(range)
            .is_some_and(|value| self.set(ns_string!("AXSelectedTextRange"), value.raw()))
    }
    fn replace_selection(&self, expected: Range<usize>, text: &str) -> bool {
        if (text.is_empty() && expected.is_empty())
            || !self.current_and_safe()
            || self.password()
            || self.position().is_none_or(|p| p.selection != expected)
        {
            return false;
        }
        if self.asynchronous() {
            return super::keyboard::replace_in_process(self.pid, text);
        }
        let value = NSString::from_str(text);
        self.set(ns_string!("AXSelectedText"), string(&value))
    }
}
