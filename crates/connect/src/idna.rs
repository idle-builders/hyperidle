//! A host name that is not ASCII, in its `xn--` form, by the Mac's own ICU (UTS #46).
use std::ffi::c_void;

// From `unicode/uidna.h` of the Mac's SDK.
const CHECK_BIDI: u32 = 4;
const CHECK_CONTEXTJ: u32 = 8;
const NONTRANSITIONAL_TO_ASCII: u32 = 0x10;
/// Empty or long labels and names, and hyphens at the ends or in the third place: browsers
/// take all of these.
const ALLOWED: u32 = 0x3f;

#[repr(C)]
struct Info {
    size: i16,
    is_transitional_different: i8,
    reserved_b3: i8,
    errors: u32,
    reserved_i2: i32,
    reserved_i3: i32,
}

#[link(name = "icucore")]
unsafe extern "C" {
    fn uidna_openUTS46(options: u32, status: *mut i32) -> *mut c_void;
    fn uidna_close(idna: *mut c_void);
    fn uidna_nameToASCII_UTF8(
        idna: *const c_void,
        name: *const u8,
        length: i32,
        dest: *mut u8,
        capacity: i32,
        info: *mut Info,
        status: *mut i32,
    ) -> i32;
}

pub fn ascii(host: &str) -> Option<String> {
    let mut status = 0;
    // SAFETY: a status that starts as U_ZERO_ERROR.
    let idna = unsafe {
        uidna_openUTS46(
            CHECK_BIDI | CHECK_CONTEXTJ | NONTRANSITIONAL_TO_ASCII,
            &mut status,
        )
    };
    if status > 0 {
        return None;
    }
    let mut name = [0u8; 1024];
    let mut info = Info {
        size: size_of::<Info>() as i16,
        is_transitional_different: 0,
        reserved_b3: 0,
        errors: 0,
        reserved_i2: 0,
        reserved_i3: 0,
    };
    // SAFETY: the object just opened; the text is passed with its length, the buffer with its
    // size, and `info` says its own.
    let length = unsafe {
        let length = uidna_nameToASCII_UTF8(
            idna,
            host.as_ptr(),
            i32::try_from(host.len()).ok()?,
            name.as_mut_ptr(),
            name.len() as i32,
            &mut info,
            &mut status,
        );
        uidna_close(idna);
        length
    };
    if status > 0 || info.errors & !ALLOWED != 0 {
        return None;
    }
    String::from_utf8(name.get(..usize::try_from(length).ok()?)?.to_vec()).ok()
}
