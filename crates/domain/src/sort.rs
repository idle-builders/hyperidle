//! The order of names and titles: ICU's root order, as the system's own ICU gives it.
use std::{
    cmp::Ordering,
    ffi::{c_char, c_void},
    sync::LazyLock,
};

// From ICU's `unicode/ucol.h` and `unicode/utypes.h` (release 76); the Mac's SDK ships the symbols
// in `libicucore.tbd` without that first header.
const UCOL_NORMALIZATION_MODE: i32 = 4;
const UCOL_ON: i32 = 17;

#[cfg_attr(target_os = "macos", link(name = "icucore"))]
#[cfg_attr(target_os = "linux", link(name = "icui18n"))]
unsafe extern "C" {
    #[cfg_attr(target_os = "linux", link_name = concat!("ucol_open_", env!("ICU_MAJOR")))]
    fn ucol_open(locale: *const c_char, status: *mut i32) -> *mut c_void;
    #[cfg_attr(target_os = "linux", link_name = concat!("ucol_setAttribute_", env!("ICU_MAJOR")))]
    fn ucol_setAttribute(collator: *mut c_void, attribute: i32, value: i32, status: *mut i32);
    #[cfg_attr(target_os = "linux", link_name = concat!("ucol_strcollUTF8_", env!("ICU_MAJOR")))]
    fn ucol_strcollUTF8(
        collator: *const c_void,
        a: *const u8,
        a_length: i32,
        b: *const u8,
        b_length: i32,
        status: *mut i32,
    ) -> i32;
}

struct Collator(*mut c_void);
// SAFETY: after it is set up the collator is only read, and ICU lets threads share a service object
// while they use only its const functions (user guide, "Thread-safe const APIs").
unsafe impl Send for Collator {}
unsafe impl Sync for Collator {}

static ROOT: LazyLock<Collator> = LazyLock::new(|| {
    let mut status = 0;
    // SAFETY: a C string, and a status that starts as U_ZERO_ERROR.
    let collator = unsafe { ucol_open(c"root".as_ptr(), &mut status) };
    assert!(status <= 0, "ICU has no root collator: {status}");
    // Off by default: marks typed in another order would sort apart.
    // SAFETY: the collator just opened, not yet shared.
    unsafe { ucol_setAttribute(collator, UCOL_NORMALIZATION_MODE, UCOL_ON, &mut status) };
    assert!(status <= 0, "ICU cannot normalise: {status}");
    Collator(collator)
});

/// Compares two names, whatever language the computer is set to.
pub fn names(a: &str, b: &str) -> Ordering {
    let mut status = 0;
    // SAFETY: the collator stays open for the life of the program, and both texts are passed with
    // their lengths, so neither needs an ending zero byte.
    let order = unsafe {
        ucol_strcollUTF8(
            ROOT.0,
            a.as_ptr(),
            a.len().try_into().expect("name too long for ICU"),
            b.as_ptr(),
            b.len().try_into().expect("name too long for ICU"),
            &mut status,
        )
    };
    assert!(status <= 0, "ICU cannot compare names: {status}");
    order.cmp(&0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_in_icu_root_order_and_marks_in_any_order_are_the_same() {
        // Not byte order: small before capital, accents beside their letter, Han by radical.
        let sorted = ["", "_a", "a", "A", "ä", "b", "Z", "吉田", "𠮷田", "山田"];
        for pair in sorted.windows(2) {
            assert_eq!(names(pair[0], pair[1]), Ordering::Less, "{pair:?}");
        }
        assert_eq!(names("q\u{307}\u{323}", "q\u{323}\u{307}"), Ordering::Equal);
        assert_eq!(names("a\0b", "a\0c"), Ordering::Less);
    }
}
