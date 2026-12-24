//! CoreFoundation objects returned by Create/Copy carry exactly one +1.
//! All wrappers stay on the main thread. Get results are borrowed, never wrapped.
use std::{
    ffi::c_void,
    ptr::{self, NonNull},
};

pub(super) type Ref = *mut c_void;
pub(super) const NIL: Ref = ptr::null_mut();
pub(super) struct Owned(NonNull<c_void>);
impl Owned {
    /// Caller transfers a +1 CF reference, or null on failure.
    pub(super) unsafe fn take(p: Ref) -> Option<Self> {
        NonNull::new(p).map(Self)
    }
    pub(super) fn raw(&self) -> Ref {
        self.0.as_ptr()
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.raw()) }
    }
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: Ref);
    pub(super) fn CFEqual(a: Ref, b: Ref) -> u8;
    pub(super) fn CFRunLoopGetMain() -> Ref;
    pub(super) static kCFRunLoopCommonModes: Ref;
    fn CFAbsoluteTimeGetCurrent() -> f64;
    fn CFRunLoopTimerCreate(
        allocator: Ref,
        fire: f64,
        interval: f64,
        flags: usize,
        order: isize,
        callback: extern "C" fn(Ref, Ref),
        context: Ref,
    ) -> Ref;
    fn CFRunLoopTimerInvalidate(timer: Ref);
    fn CFRunLoopAddTimer(runloop: Ref, timer: Ref, mode: Ref);
}

/// Single pending one-shot timer. Replacing it invalidates any earlier deadline.
#[derive(Default)]
pub struct Timer(Option<Owned>);
impl Timer {
    pub fn arm(&mut self, delay_ms: u64) {
        self.cancel();
        extern "C" fn fire(_: Ref, _: Ref) {
            crate::app::wake();
        }
        // No callback context outlives its owner. The run loop retains the timer.
        unsafe {
            let date = CFAbsoluteTimeGetCurrent() + delay_ms as f64 / 1000.;
            let timer = Owned::take(CFRunLoopTimerCreate(NIL, date, 0., 0, 0, fire, NIL))
                .expect("CF timer");
            CFRunLoopAddTimer(CFRunLoopGetMain(), timer.raw(), kCFRunLoopCommonModes);
            self.0 = Some(timer);
        }
    }
    pub fn cancel(&mut self) {
        if let Some(timer) = self.0.take() {
            unsafe { CFRunLoopTimerInvalidate(timer.raw()) }
        }
    }
}
impl Drop for Timer {
    fn drop(&mut self) {
        self.cancel()
    }
}
