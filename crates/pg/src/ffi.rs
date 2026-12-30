//! The functions of libpq we call, looked up when first needed, so that no build needs its
//! headers or files. Signatures and values: libpq-fe.h and postgres_ext.h of PostgreSQL.
use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_void},
    sync::OnceLock,
};

pub enum PGconn {}
pub enum PGresult {}
type NoticeReceiver = extern "C" fn(*mut c_void, *const PGresult);

#[repr(C)]
pub struct Notify {
    relname: *const c_char,
    be_pid: c_int,
    pub extra: *const c_char,
    next: *const Notify,
}

#[repr(C)]
pub struct ConninfoOption {
    pub keyword: *const c_char,
    envvar: *const c_char,
    compiled: *const c_char,
    pub val: *const c_char,
    label: *const c_char,
    dispchar: *const c_char,
    dispsize: c_int,
}

pub const CONNECTION_BAD: c_int = 1;
pub const POLLING_FAILED: c_int = 0;
pub const POLLING_READING: c_int = 1;
pub const POLLING_OK: c_int = 3;
pub const EMPTY_QUERY: c_int = 0;
pub const COMMAND_OK: c_int = 1;
pub const TUPLES_OK: c_int = 2;
pub const COPY_OUT: c_int = 3;
pub const COPY_IN: c_int = 4;
pub const COPY_BOTH: c_int = 8;
pub const PIPELINE_SYNC: c_int = 10;
pub const ERRORS_VERBOSE: c_int = 2;

macro_rules! libpq {
    ($($name:ident($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        #[allow(non_snake_case)]
        pub struct Libpq {
            $(pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        fn load(library: *mut c_void) -> Result<Libpq, String> {
            Ok(Libpq {
                $($name: {
                    let name = concat!(stringify!($name), "\0");
                    let found = unsafe { libc::dlsym(library, name.as_ptr().cast()) };
                    if found.is_null() {
                        return Err(format!("libpq has no {}", stringify!($name)));
                    }
                    unsafe {
                        std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(found)
                    }
                },)*
            })
        }
    };
}

libpq! {
    PQconnectStart(*const c_char) -> *mut PGconn;
    PQconnectPoll(*mut PGconn) -> c_int;
    PQfinish(*mut PGconn);
    PQstatus(*const PGconn) -> c_int;
    PQerrorMessage(*const PGconn) -> *const c_char;
    PQsetErrorVerbosity(*mut PGconn, c_int) -> c_int;
    PQsetNoticeReceiver(*mut PGconn, NoticeReceiver, *mut c_void) -> Option<NoticeReceiver>;
    PQsocket(*const PGconn) -> c_int;
    PQsetnonblocking(*mut PGconn, c_int) -> c_int;
    PQenterPipelineMode(*mut PGconn) -> c_int;
    PQexitPipelineMode(*mut PGconn) -> c_int;
    PQpipelineSync(*mut PGconn) -> c_int;
    PQsendQuery(*mut PGconn, *const c_char) -> c_int;
    PQsendQueryParams(*mut PGconn, *const c_char, c_int, *const c_uint, *const *const c_char, *const c_int, *const c_int, c_int) -> c_int;
    PQflush(*mut PGconn) -> c_int;
    PQconsumeInput(*mut PGconn) -> c_int;
    PQisBusy(*mut PGconn) -> c_int;
    PQnotifies(*mut PGconn) -> *mut Notify;
    PQgetResult(*mut PGconn) -> *mut PGresult;
    PQresultStatus(*const PGresult) -> c_int;
    PQresultErrorField(*const PGresult, c_int) -> *const c_char;
    PQresultErrorMessage(*const PGresult) -> *const c_char;
    PQntuples(*const PGresult) -> c_int;
    PQnfields(*const PGresult) -> c_int;
    PQfname(*const PGresult, c_int) -> *const c_char;
    PQftype(*const PGresult, c_int) -> c_uint;
    PQgetvalue(*const PGresult, c_int, c_int) -> *const c_char;
    PQgetlength(*const PGresult, c_int, c_int) -> c_int;
    PQgetisnull(*const PGresult, c_int, c_int) -> c_int;
    PQcmdStatus(*mut PGresult) -> *const c_char;
    PQcmdTuples(*mut PGresult) -> *const c_char;
    PQclear(*mut PGresult);
    PQconninfoParse(*const c_char, *mut *mut c_char) -> *mut ConninfoOption;
    PQsslAttribute(*mut PGconn, *const c_char) -> *const c_char;
    PQconninfoFree(*mut ConninfoOption);
    PQfreemem(*mut c_void);
}

/// Inside a Mac `.app` bundle, its own library — resolving symlinks so a link to the binary
/// cannot fall back to `HYPERIDLE_PG_BIN`.
fn bundled_path(program: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    let real = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    let contents = real.parent()?.parent()?;
    contents
        .ends_with("Contents")
        .then(|| contents.join("Resources/postgres/lib").join(name))
}

/// The library of the PostgreSQL we run: on the Mac the app's own, which no variable replaces,
/// else the one beside `HYPERIDLE_PG_BIN`; on Linux the system's.
fn open() -> Result<Libpq, String> {
    let name = if cfg!(target_os = "macos") {
        "libpq.5.dylib"
    } else {
        "libpq.so.5"
    };
    let mut places = Vec::new();
    if cfg!(target_os = "macos") {
        let bundled = std::env::current_exe()
            .ok()
            .and_then(|program| bundled_path(&program, name));
        match bundled {
            Some(bundled) => places.push(bundled),
            None => places.extend(
                std::env::var_os("HYPERIDLE_PG_BIN")
                    .map(|bin| std::path::Path::new(&bin).join("../lib").join(name)),
            ),
        }
    } else {
        places.push(name.into());
    }
    for place in places {
        let Ok(path) = CString::new(place.into_os_string().into_encoded_bytes()) else {
            continue;
        };
        let library = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW) };
        if !library.is_null() {
            return load(library);
        }
    }
    Err(format!("cannot load {name}"))
}

pub fn libpq() -> Result<&'static Libpq, String> {
    static LIBPQ: OnceLock<Result<Libpq, String>> = OnceLock::new();
    LIBPQ.get_or_init(open).as_ref().map_err(Clone::clone)
}

/// A C string from libpq; null is empty.
pub unsafe fn text(pointer: *const c_char) -> String {
    if pointer.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::bundled_path;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn symlink_to_bundled_binary_still_uses_bundled_library() {
        let root = std::env::temp_dir().join(format!("hi-pg-ffi-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let macos = root.join("Test.app/Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        let binary = macos.join("hyperidle-server");
        fs::write(&binary, b"").unwrap();
        let link = root.join("link-server");
        symlink(&binary, &link).unwrap();

        let found = bundled_path(&link, "libpq.5.dylib");
        let expected = fs::canonicalize(&macos)
            .unwrap()
            .parent()
            .unwrap()
            .join("Resources/postgres/lib/libpq.5.dylib");
        let _ = fs::remove_dir_all(&root);
        assert_eq!(found, Some(expected));
    }
}
