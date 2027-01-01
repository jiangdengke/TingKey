//! Accessibility adapter for an editable control. No AXValue attribute,
//! surrounding text or selected user text is fetched. All ranges use UTF-16.
use super::cf::{CFEqual, NIL, Owned, Ref};
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_foundation::{NSString, ns_string};
use std::{cell::Cell, ops::Range, path::Path};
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
    fn AXUIElementCopyAttributeValues(
        element: Ref,
        key: Ref,
        index: isize,
        max: isize,
        values: *mut Ref,
    ) -> i32;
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
    fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
    fn CFRetain(value: Ref) -> Ref;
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

// Inspect only the first child's role and geometry. In particular, do not
// request the placeholder string, selected text or the editor's AXValue.
fn first_child(element: &Owned) -> Option<Owned> {
    let mut list = NIL;
    unsafe {
        if AXUIElementCopyAttributeValues(
            element.raw(),
            string(ns_string!("AXChildren")),
            0,
            1,
            &mut list,
        ) != 0
        {
            return None;
        }
        let list = Owned::take(list)?;
        if CFGetTypeID(list.raw()) != CFArrayGetTypeID() || CFArrayGetCount(list.raw()) != 1 {
            return None;
        }
        let child = CFArrayGetValueAtIndex(list.raw(), 0);
        if child.is_null() || CFGetTypeID(child) != AXUIElementGetTypeID() {
            return None;
        }
        // The Get result is borrowed from the array.
        Owned::take(CFRetain(child))
    }
}

fn has_hint_overlay(element: &Owned) -> Option<bool> {
    let group = first_child(element)?;
    if !equals(
        &attr(&group, ns_string!("AXRole")).ok()?,
        ns_string!("AXGroup"),
    ) {
        return Some(false);
    }
    // Hermes positions ::before over the whole empty editor. An ordinary
    // text node, inline chip or line break does not have this structure.
    let frame = attr(element, ns_string!("AXFrame")).ok()?;
    let overlay = attr(&group, ns_string!("AXFrame")).ok()?;
    if unsafe { CFEqual(frame.raw(), overlay.raw()) } == 0 {
        return Some(false);
    }
    let label = first_child(&group)?;
    Some(equals(
        &attr(&label, ns_string!("AXRole")).ok()?,
        ns_string!("AXStaticText"),
    ))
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
pub(super) fn bundle_id(pid: i32) -> Option<String> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?
        .bundleIdentifier()
        .map(|id| id.to_string())
}
pub(super) fn secure() -> bool {
    unsafe { IsSecureEventInputEnabled() != 0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Insertion {
    Native,
    Chromium,
    WeChat,
}

fn insertion(
    bundle: Option<&str>,
    multiline: bool,
    chromium: bool,
    can_replace: impl FnOnce() -> Result<bool, &'static str>,
) -> Result<Insertion, &'static str> {
    // Chromium can advertise writable AXSelectedText but ignore the write.
    if chromium {
        return Ok(Insertion::Chromium);
    }
    if can_replace()? {
        return Ok(Insertion::Native);
    }
    // WeChat 4.2.1 chat areas expose a writable selection but explicitly
    // report read-only selected text. Never extend this to search fields
    // or other applications that happen to expose the same AX properties.
    if multiline && bundle == Some("com.tencent.xinWeChat") {
        return Ok(Insertion::WeChat);
    }
    Err("输入框不支持直接替换选中文字")
}

pub(super) struct Focus {
    pid: i32,
    element: Owned,
    insertion: Cell<Insertion>,
}
impl Focus {
    pub fn current(pid: i32) -> Option<Self> {
        unsafe {
            let app = Owned::take(AXUIElementCreateApplication(pid))?;
            if AXUIElementSetMessagingTimeout(app.raw(), 0.05) != 0 {
                return None;
            }
            let element = attr(&app, ns_string!("AXFocusedUIElement")).ok()?;
            // Final-only input queries this element too. Bound those calls
            // even when live draft creation is disabled for this app.
            if CFGetTypeID(element.raw()) != AXUIElementGetTypeID()
                || AXUIElementSetMessagingTimeout(element.raw(), 0.05) != 0
            {
                return None;
            }
            Some(Self {
                pid,
                element,
                insertion: Cell::new(Insertion::Native),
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
    fn writable(&self, name: &NSString) -> Result<bool, &'static str> {
        let mut value = 0;
        if unsafe { AXUIElementIsAttributeSettable(self.element.raw(), string(name), &mut value) }
            != 0
        {
            return Err("无法查询输入框的写入能力");
        }
        Ok(value != 0)
    }
    pub fn draft(&self, bundle: Option<&str>) -> Result<Draft, &'static str> {
        let e = self.element.raw();
        let role = attr(&self.element, ns_string!("AXRole")).map_err(|_| "无法识别控件类型")?;
        let multiline = equals(&role, ns_string!("AXTextArea"));
        if !multiline
            && !equals(&role, ns_string!("AXTextField"))
            && !equals(&role, ns_string!("AXComboBox"))
        {
            return Err("当前控件未提供支持的文本框类型");
        }
        if !self.writable(ns_string!("AXSelectedTextRange"))? {
            return Err("无法设置文字选区");
        }
        let app = NSRunningApplication::runningApplicationWithProcessIdentifier(self.pid);
        let chromium = app
            .as_ref()
            .and_then(|app| app.bundleURL())
            .and_then(|url| url.path())
            .is_some_and(|path| {
                let frameworks = Path::new(&path.to_string()).join("Contents/Frameworks");
                frameworks.join("Electron Framework.framework").is_dir()
                    || frameworks
                        .join("Google Chrome Framework.framework")
                        .is_dir()
                    || frameworks.join("Chromium Framework.framework").is_dir()
            });
        let method = insertion(bundle, multiline, chromium, || {
            self.writable(ns_string!("AXSelectedText"))
        })?;
        unsafe {
            let mut names = NIL;
            if AXUIElementCopyParameterizedAttributeNames(e, &mut names) != 0 {
                return Err("无法查询文字核对能力");
            }
            let names = Owned::take(names).ok_or("输入框没有提供文字核对能力")?;
            if CFGetTypeID(names.raw()) != CFArrayGetTypeID() {
                return Err("输入框返回的辅助功能信息无效");
            }
            let all = CFRange {
                location: 0,
                length: CFArrayGetCount(names.raw()),
            };
            if CFArrayContainsValue(names.raw(), all, string(ns_string!("AXStringForRange"))) == 0 {
                return Err("无法按范围核对本次写入的文字");
            }
        }
        self.insertion.set(method);
        Draft::begin(self).ok_or("已有选区或无法核对光标和字符数")
    }
    fn set(&self, name: &NSString, value: Ref) -> bool {
        self.current_and_safe()
            && !self.password()
            && unsafe { AXUIElementSetAttributeValue(self.element.raw(), string(name), value) == 0 }
    }
}

/// Read only control capabilities and selection geometry. This never calls
/// matches, select or replace_selection, and never asks for AXValue.
pub fn probe_editor(cfg: &tingkey::config::Config) -> Result<Option<&'static str>, &'static str> {
    if secure() {
        return Err("安全输入已开启");
    }
    let pid = foreground().ok_or("无法获取前台应用")?;
    let focus = Focus::current(pid).ok_or("无法获取焦点控件，请检查辅助功能权限和输入焦点")?;
    if focus.password() {
        return Err("密码框禁止语音输入");
    }
    let bundle = bundle_id(pid);
    if !cfg.live_input_for(bundle.as_deref()) {
        return Ok(None);
    }
    focus.draft(bundle.as_deref())?;
    if !focus.current_and_safe() {
        return Err("检查期间输入焦点已变化");
    }
    Ok(Some(match focus.insertion.get() {
        Insertion::Native => "原生文字替换",
        Insertion::Chromium => "Chromium 定向输入",
        Insertion::WeChat => "微信多行输入框定向输入",
    }))
}

impl Editor for Focus {
    fn asynchronous(&self) -> bool {
        self.insertion.get() != Insertion::Native
    }
    fn generated_hint(&self) -> Option<bool> {
        if self.insertion.get() == Insertion::Chromium {
            has_hint_overlay(&self.element)
        } else {
            Some(false)
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wechat_area_accepts_read_only_selected_text() {
        assert_eq!(
            insertion(Some("com.tencent.xinWeChat"), true, false, || Ok(false)),
            Ok(Insertion::WeChat)
        );
    }

    #[test]
    fn wechat_exception_is_not_used_for_search_or_other_apps() {
        for (id, multiline) in [
            (Some("com.tencent.xinWeChat"), false),
            (Some("com.tencent.xinWeChat.helper"), true),
            (Some("com.tencent.qq"), true),
            (None, true),
        ] {
            assert!(insertion(id, multiline, false, || Ok(false)).is_err());
        }
        assert!(
            insertion(Some("com.tencent.xinWeChat"), true, false, || Err(
                "timeout"
            ))
            .is_err()
        );
    }

    #[test]
    fn native_and_chromium_keep_their_existing_paths() {
        for id in [
            Some("com.apple.TextEdit"),
            Some("com.tencent.xinWeChat"),
            None,
        ] {
            assert_eq!(
                insertion(id, true, false, || Ok(true)),
                Ok(Insertion::Native)
            );
        }
        assert_eq!(
            insertion(Some("sh.kettu.app"), true, true, || panic!(
                "unexpected AX write probe"
            )),
            Ok(Insertion::Chromium)
        );
    }
}
