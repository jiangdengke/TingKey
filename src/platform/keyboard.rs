use super::{
    cf::{CFRunLoopGetMain, NIL, Owned, Ref, kCFRunLoopCommonModes},
    permissions::Permissions,
};
use tingkey::hotkey::{Hotkey, modifier_flags, resolve_modifier_flags};

const SESSION: u32 = 1;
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
    fn CGEventSourceCreate(state: i32) -> Ref;
    fn CGEventSourceSetLocalEventsSuppressionInterval(source: Ref, seconds: f64);
    fn CGEventCreateKeyboardEvent(source: Ref, code: u16, down: bool) -> Ref;
    fn CGEventSetIntegerValueField(event: Ref, field: u32, value: i64);
    fn CGEventSetFlags(event: Ref, flags: u64);
    fn CGEventSetType(event: Ref, kind: u32);
    #[cfg(test)]
    fn CGEventGetType(event: Ref) -> u32;
    fn CGEventSetTimestamp(event: Ref, ns: u64);
    fn CGEventPost(tap: u32, event: Ref);
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFMachPortCreateRunLoopSource(allocator: Ref, port: Ref, order: isize) -> Ref;
    fn CFRunLoopAddSource(runloop: Ref, source: Ref, mode: Ref);
    fn CFRunLoopRemoveSource(runloop: Ref, source: Ref, mode: Ref);
    fn CFMachPortInvalidate(port: Ref);
}

pub fn physical(code: u16) -> bool {
    unsafe { CGEventSourceKeyState(1, code) }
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
        let flags = resolve_modifier_flags(CGEventGetFlags(event), physical);
        let down = match kind {
            KEY_DOWN => true,
            KEY_UP => false,
            FLAGS_CHANGED => {
                let mask = modifier_flags(code);
                if mask == 0 {
                    return event;
                }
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

#[cfg(test)]
mod tests {
    use super::*;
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
