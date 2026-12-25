//! Asks macOS not to idle-sleep. The screen may still turn off, and closing the lid still sleeps.
use std::ffi::{CStr, c_char, c_void};

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        text: *const c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFRelease(value: *const c_void);
}
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        kind: *const c_void,
        level: u32,
        name: *const c_void,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

/// macOS also releases this when the process ends, so a crash cannot keep the Mac awake.
pub struct Awake(u32);

impl Awake {
    pub fn hold() -> Option<Self> {
        const UTF8: u32 = 0x0800_0100;
        const LEVEL_ON: u32 = 255;
        let string =
            |s: &CStr| unsafe { CFStringCreateWithCString(std::ptr::null(), s.as_ptr(), UTF8) };
        let kind = string(c"PreventUserIdleSystemSleep");
        let name = string(c"HyperIdle agent working");
        let mut id = 0;
        let held = !kind.is_null()
            && !name.is_null()
            && unsafe { IOPMAssertionCreateWithName(kind, LEVEL_ON, name, &mut id) } == 0;
        for s in [kind, name] {
            if !s.is_null() {
                unsafe { CFRelease(s) };
            }
        }
        held.then_some(Self(id))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        unsafe { IOPMAssertionRelease(self.0) };
    }
}
