use super::{
    cf::{CFRunLoopGetMain, NIL, Owned, Ref, kCFRunLoopCommonModes},
    permissions::Permissions,
};
use tingkey::hotkey::{
    HoldEvidence, Hotkey, changed_modifier_flags, modifier_flags, resolve_modifier_flags,
};

const SESSION: u32 = 1;
const HID_STATE: i32 = 1;
const COMBINED_STATE: i32 = 0;
const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const FLAGS_CHANGED: u32 = 12;
const REPEAT: u32 = 8;
const KEY_CODE: u32 = 9;
const USER_DATA: u32 = 42;
const TAG: i64 = 0x5449_4e47_4b45_5901;
const DISABLED_TIMEOUT: u32 = 0xffff_fffe;
const DISABLED_USER: u32 = 0xffff_ffff;
type Callback = extern "C" fn(Ref, u32, Ref, Ref) -> Ref;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        mask: u64,
        callback: Callback,
        info: Ref,
    ) -> Ref;
    fn CGEventTapEnable(tap: Ref, enable: bool);
    fn CGEventTapIsEnabled(tap: Ref) -> bool;
    fn CGEventGetIntegerValueField(event: Ref, field: u32) -> i64;
    fn CGEventGetFlags(event: Ref) -> u64;
    fn CGEventSourceKeyState(state: i32, code: u16) -> bool;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventSourceCreate(state: i32) -> Ref;
    fn CGEventSourceSetLocalEventsSuppressionInterval(source: Ref, seconds: f64);
    fn CGEventCreateKeyboardEvent(source: Ref, code: u16, down: bool) -> Ref;
    fn CGEventKeyboardSetUnicodeString(event: Ref, length: usize, text: *const u16);
    fn CGEventSetIntegerValueField(event: Ref, field: u32, value: i64);
    fn CGEventSetFlags(event: Ref, flags: u64);
    fn CGEventSetType(event: Ref, kind: u32);
    #[cfg(test)]
    fn CGEventGetType(event: Ref) -> u32;
    fn CGEventSetTimestamp(event: Ref, ns: u64);
    fn CGEventPost(tap: u32, event: Ref);
    fn CGEventPostToPid(pid: i32, event: Ref);
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFMachPortCreateRunLoopSource(allocator: Ref, port: Ref, order: isize) -> Ref;
    fn CFRunLoopAddSource(runloop: Ref, source: Ref, mode: Ref);
    fn CFRunLoopRemoveSource(runloop: Ref, source: Ref, mode: Ref);
    fn CFMachPortInvalidate(port: Ref);
}

pub fn physical(code: u16) -> bool {
    unsafe { CGEventSourceKeyState(HID_STATE, code) }
}

pub fn hold_evidence(binding: &Hotkey) -> HoldEvidence {
    unsafe {
        let hid = CGEventSourceFlagsState(HID_STATE);
        let session = CGEventSourceFlagsState(COMBINED_STATE);
        binding.hold_evidence(hid, session, |code| {
            physical(code) || CGEventSourceKeyState(COMBINED_STATE, code)
        })
    }
}

pub(super) fn modifiers_down() -> bool {
    const MODIFIER_FAMILIES: u64 = 0x001e_0000;
    unsafe {
        (CGEventSourceFlagsState(HID_STATE) | CGEventSourceFlagsState(COMBINED_STATE))
            & MODIFIER_FAMILIES
            != 0
    }
}

pub enum Filter {
    Pass,
    Swallow,
    PlainEscape,
}
extern "C" fn receive(_: Ref, kind: u32, event: Ref, _: Ref) -> Ref {
    if matches!(kind, DISABLED_TIMEOUT | DISABLED_USER) {
        crate::app::tap_disabled();
        return event;
    }
    if event.is_null() {
        return event;
    }
    // The event is borrowed for the duration of this callback. Never retain it.
    unsafe {
        if CGEventGetIntegerValueField(event, USER_DATA) == TAG {
            return event;
        }
        let code = CGEventGetIntegerValueField(event, KEY_CODE) as u16;
        let mut flags = resolve_modifier_flags(CGEventGetFlags(event), physical);
        let down = match kind {
            KEY_DOWN => true,
            KEY_UP => false,
            FLAGS_CHANGED => {
                let mask = modifier_flags(code);
                if mask == 0 {
                    return event;
                }
                flags = changed_modifier_flags(code, flags);
                // Test the device bit even when the other side remains down.
                flags & mask == mask
            }
            _ => return event,
        };
        let repeat = kind == KEY_DOWN && CGEventGetIntegerValueField(event, REPEAT) != 0;
        match crate::app::key(code, down, flags, repeat) {
            Filter::Swallow => NIL,
            Filter::PlainEscape => {
                CGEventSetFlags(event, 0);
                event
            }
            Filter::Pass => event,
        }
    }
}

pub struct Tap {
    port: Owned,
    source: Owned,
}
impl Tap {
    pub fn install() -> Option<Self> {
        let mask = (1 << KEY_DOWN) | (1 << KEY_UP) | (1 << FLAGS_CHANGED);
        // Active session tap, head insertion, only three event types.
        unsafe {
            let port = Owned::take(CGEventTapCreate(SESSION, 0, 0, mask, receive, NIL))?;
            let source = Owned::take(CFMachPortCreateRunLoopSource(NIL, port.raw(), 0))?;
            CFRunLoopAddSource(CFRunLoopGetMain(), source.raw(), kCFRunLoopCommonModes);
            CGEventTapEnable(port.raw(), true);
            Some(Self { port, source })
        }
    }
    pub fn live(&self) -> bool {
        unsafe { CGEventTapIsEnabled(self.port.raw()) }
    }
}
impl Drop for Tap {
    fn drop(&mut self) {
        unsafe {
            CGEventTapEnable(self.port.raw(), false);
            CFRunLoopRemoveSource(CFRunLoopGetMain(), self.source.raw(), kCFRunLoopCommonModes);
            CFMachPortInvalidate(self.port.raw());
        }
    }
}

#[derive(Default)]
pub struct Sender {
    releases: Vec<Owned>,
}
impl Sender {
    pub fn held(&self) -> bool {
        !self.releases.is_empty()
    }
    pub fn press(&mut self, voice: &Hotkey) -> bool {
        if self.held()
            || !Permissions::check().ready()
            || voice.keys().iter().copied().any(physical)
        {
            return false;
        }
        let Some((presses, releases)) = events(voice) else {
            return false;
        };
        // Allocate the entire chord before posting its first edge.
        self.releases = releases;
        post(&presses);
        true
    }
    pub fn release(&mut self) {
        post(&self.releases);
        self.releases.clear();
    }
}
impl Drop for Sender {
    fn drop(&mut self) {
        self.release();
    }
}

fn events(binding: &Hotkey) -> Option<(Vec<Owned>, Vec<Owned>)> {
    // A private state table keeps synthetic edges out of physical key-state checks.
    unsafe {
        let source = Owned::take(CGEventSourceCreate(-1))?;
        CGEventSourceSetLocalEventsSuppressionInterval(source.raw(), 0.);
        let build = |down| {
            binding
                .steps(down)
                .into_iter()
                .map(|(code, flags)| {
                    let e = Owned::take(CGEventCreateKeyboardEvent(source.raw(), code, down))?;
                    if modifier_flags(code) != 0 {
                        CGEventSetType(e.raw(), FLAGS_CHANGED);
                    }
                    CGEventSetFlags(e.raw(), flags);
                    CGEventSetIntegerValueField(e.raw(), USER_DATA, TAG);
                    Some(e)
                })
                .collect::<Option<Vec<_>>>()
        };
        Some((build(true)?, build(false)?))
    }
}
unsafe extern "C" {
    fn clock_gettime_nsec_np(clock_id: u32) -> u64;
}

fn post(events: &[Owned]) {
    for e in events {
        unsafe {
            // Up events may have been allocated seconds earlier.
            CGEventSetTimestamp(e.raw(), clock_gettime_nsec_np(libc::CLOCK_UPTIME_RAW));
            CGEventPost(0, e.raw());
        }
    }
}

pub(super) fn paste(
    validate: impl FnOnce() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let chord: Hotkey = "LeftCommand+V".parse().map_err(|_| "粘贴键配置错误")?;
    let (down, up) = events(&chord).ok_or("无法构造粘贴事件")?;
    validate()?;
    post(&down);
    post(&up);
    Ok(())
}

// Keep each Unicode event small without splitting a UTF-16 surrogate pair.
fn unicode_events(text: &str) -> Option<Vec<Owned>> {
    unsafe {
        let source = Owned::take(CGEventSourceCreate(-1))?;
        CGEventSourceSetLocalEventsSuppressionInterval(source.raw(), 0.);
        let mut events = Vec::new();
        let mut chars = text.chars().peekable();
        while chars.peek().is_some() {
            let mut buf = [0u16; 20];
            let mut n = 0;
            for ch in chars.by_ref().take(10) {
                n += ch.encode_utf16(&mut buf[n..]).len();
            }
            for down in [true, false] {
                let event = Owned::take(CGEventCreateKeyboardEvent(source.raw(), 0, down))?;
                CGEventSetFlags(event.raw(), 0);
                CGEventSetIntegerValueField(event.raw(), USER_DATA, TAG);
                CGEventKeyboardSetUnicodeString(event.raw(), n, buf.as_ptr());
                events.push(event);
            }
        }
        Some(events)
    }
}

pub(super) fn type_text(
    text: &str,
    validate: impl FnOnce() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let events = unicode_events(text).ok_or("无法构造文字输入事件")?;
    // A long transcript may take time to encode. Recheck before posting.
    validate()?;
    post(&events);
    Ok(())
}

/// Chromium can silently ignore AX writes. WeChat chat areas can expose
/// a writable range without a writable selected-text attribute.
/// Deliver only to the original process, with the physical Command flag cleared.
/// An empty replacement is allowed only with a verified, nonempty selection.
pub(super) fn replace_in_process(pid: i32, text: &str) -> bool {
    if pid <= 0 {
        return false;
    }
    let events = if text.is_empty() {
        selection_delete()
    } else {
        unicode_events(text)
    };
    let Some(events) = events else { return false };
    for event in events {
        unsafe { CGEventPostToPid(pid, event.raw()) }
    }
    true
}

fn selection_delete() -> Option<Vec<Owned>> {
    unsafe {
        let source = Owned::take(CGEventSourceCreate(-1))?;
        CGEventSourceSetLocalEventsSuppressionInterval(source.raw(), 0.);
        [true, false]
            .into_iter()
            .map(|down| {
                let event = Owned::take(CGEventCreateKeyboardEvent(source.raw(), 51, down))?;
                CGEventSetFlags(event.raw(), 0);
                CGEventSetIntegerValueField(event.raw(), USER_DATA, TAG);
                Some(event)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_events_round_trip_without_posting() {
        unsafe extern "C" {
            fn CGEventKeyboardGetUnicodeString(
                event: Ref,
                max: usize,
                length: *mut usize,
                chars: *mut u16,
            );
        }
        let text = "TingKey听键🎙测试𠮷🎛️✨";
        let events = unicode_events(text).unwrap();
        let mut recovered = String::new();
        let (pairs, remainder) = events.as_chunks::<2>();
        assert!(
            remainder.is_empty(),
            "each key down must have a matching key up"
        );
        for pair in pairs {
            unsafe {
                assert_eq!(CGEventGetType(pair[0].raw()), KEY_DOWN);
                assert_eq!(CGEventGetType(pair[1].raw()), KEY_UP);
                assert_eq!(CGEventGetIntegerValueField(pair[0].raw(), USER_DATA), TAG);
                let mut chars = [0u16; 20];
                let mut n = 0;
                CGEventKeyboardGetUnicodeString(
                    pair[0].raw(),
                    chars.len(),
                    &mut n,
                    chars.as_mut_ptr(),
                );
                recovered.push_str(&String::from_utf16(&chars[..n]).unwrap());
            }
        }
        assert_eq!(recovered, text);
        assert!("LeftCommand+V".parse::<Hotkey>().is_ok());
    }
    #[test]
    fn cg_events_have_marker_types_and_flags_without_posting() {
        let key: Hotkey = "RightControl+Space".parse().unwrap();
        let (presses, releases) = events(&key).unwrap();
        for (group, down) in [(&presses, true), (&releases, false)] {
            for (event, (code, flags)) in group.iter().zip(key.steps(down)) {
                unsafe {
                    let kind = if modifier_flags(code) != 0 {
                        FLAGS_CHANGED
                    } else if down {
                        KEY_DOWN
                    } else {
                        KEY_UP
                    };
                    assert_eq!(CGEventGetType(event.raw()), kind);
                    assert_eq!(CGEventGetIntegerValueField(event.raw(), USER_DATA), TAG);
                    assert_eq!(
                        CGEventGetIntegerValueField(event.raw(), KEY_CODE),
                        code as i64
                    );
                    assert_eq!(CGEventGetFlags(event.raw()), flags);
                }
            }
        }
    }
}
