//! The types our queries pass and read, in PostgreSQL's binary form.
use crate::{
    Error,
    error::{DbError, Kind, SqlState},
    ffi::{self, Libpq, PGresult},
};
use std::{error::Error as StdError, sync::Arc};

type Failed = Box<dyn StdError + Sync + Send>;

/// A column's or parameter's PostgreSQL type, by its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Type(u32);

impl Type {
    pub const BOOL: Type = Type(16);
    pub const BYTEA: Type = Type(17);
    pub const NAME: Type = Type(19);
    pub const INT8: Type = Type(20);
    pub const INT4: Type = Type(23);
    pub const TEXT: Type = Type(25);
    pub const FLOAT8: Type = Type(701);
    pub const UNKNOWN: Type = Type(705);
    pub const INT4_ARRAY: Type = Type(1007);
    pub const TEXT_ARRAY: Type = Type(1009);
    pub const VARCHAR_ARRAY: Type = Type(1015);
    pub const BPCHAR: Type = Type(1042);
    pub const VARCHAR: Type = Type(1043);
}

/// One parameter on its way to the server.
pub struct Param {
    pub(crate) oid: u32,
    pub(crate) value: Option<Vec<u8>>,
}

fn param(oid: Type, value: Vec<u8>) -> Param {
    Param {
        oid: oid.0,
        value: Some(value),
    }
}

pub trait ToSql {
    /// The type the server is told, for a null as well.
    fn oid() -> Type
    where
        Self: Sized;
    fn to_sql(&self) -> Param;
}

impl<T: ToSql> ToSql for &T {
    fn oid() -> Type {
        T::oid()
    }
    fn to_sql(&self) -> Param {
        (**self).to_sql()
    }
}

impl<T: ToSql> ToSql for Option<T> {
    fn oid() -> Type {
        T::oid()
    }
    fn to_sql(&self) -> Param {
        match self {
            Some(value) => value.to_sql(),
            None => Param {
                oid: T::oid().0,
                value: None,
            },
        }
    }
}

macro_rules! to_sql {
    ($rust:ty, $oid:ident, |$value:ident| $bytes:expr) => {
        impl ToSql for $rust {
            fn oid() -> Type {
                Type::$oid
            }
            fn to_sql(&self) -> Param {
                let $value = self;
                param(Type::$oid, $bytes)
            }
        }
    };
}

fn array<'a>(items: impl ExactSizeIterator<Item = &'a str>) -> Vec<u8> {
    let count = items.len() as i32;
    let mut out = Vec::new();
    // One dimension, no nulls, of text, counted from 1; an empty array has no dimension.
    for number in [i32::from(count > 0), 0, Type::TEXT.0 as i32] {
        out.extend(number.to_be_bytes());
    }
    if count > 0 {
        out.extend(count.to_be_bytes());
        out.extend(1_i32.to_be_bytes());
    }
    for item in items {
        out.extend((item.len() as i32).to_be_bytes());
        out.extend(item.as_bytes());
    }
    out
}

to_sql!(bool, BOOL, |v| vec![u8::from(*v)]);
to_sql!(i32, INT4, |v| v.to_be_bytes().to_vec());
to_sql!(i64, INT8, |v| v.to_be_bytes().to_vec());
to_sql!(f64, FLOAT8, |v| v.to_be_bytes().to_vec());
to_sql!(&str, TEXT, |v| v.as_bytes().to_vec());
to_sql!(String, TEXT, |v| v.as_bytes().to_vec());
to_sql!(&[u8], BYTEA, |v| v.to_vec());
to_sql!(Vec<u8>, BYTEA, |v| v.clone());
to_sql!(&[String], TEXT_ARRAY, |v| array(
    v.iter().map(String::as_str)
));
to_sql!(Vec<String>, TEXT_ARRAY, |v| array(
    v.iter().map(String::as_str)
));
to_sql!(&[&str], TEXT_ARRAY, |v| array(v.iter().copied()));
to_sql!(Vec<&str>, TEXT_ARRAY, |v| array(v.iter().copied()));

pub trait FromSql<'a>: Sized {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, Failed>;
    fn from_sql_null(_: &Type) -> Result<Self, Failed> {
        Err("a column was null".into())
    }
    fn accepts(ty: &Type) -> bool;
}

impl<'a, T: FromSql<'a>> FromSql<'a> for Option<T> {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, Failed> {
        T::from_sql(ty, raw).map(Some)
    }
    fn from_sql_null(_: &Type) -> Result<Self, Failed> {
        Ok(None)
    }
    fn accepts(ty: &Type) -> bool {
        T::accepts(ty)
    }
}

macro_rules! from_sql {
    ($rust:ty, $($oid:ident)|+, |$raw:ident| $value:expr) => {
        impl<'a> FromSql<'a> for $rust {
            fn from_sql(_: &Type, $raw: &'a [u8]) -> Result<Self, Failed> {
                Ok($value)
            }
            fn accepts(ty: &Type) -> bool {
                matches!(*ty, $(Type::$oid)|+)
            }
        }
    };
}

from_sql!(bool, BOOL, |raw| match raw {
    [0] => false,
    [1] => true,
    _ => return Err("invalid bool".into()),
});
from_sql!(i32, INT4, |raw| i32::from_be_bytes(raw.try_into()?));
from_sql!(i64, INT8, |raw| i64::from_be_bytes(raw.try_into()?));
from_sql!(f64, FLOAT8, |raw| f64::from_be_bytes(raw.try_into()?));
from_sql!(&'a str, TEXT | VARCHAR | BPCHAR | NAME | UNKNOWN, |raw| {
    std::str::from_utf8(raw)?
});
from_sql!(String, TEXT | VARCHAR | BPCHAR | NAME | UNKNOWN, |raw| {
    std::str::from_utf8(raw)?.to_owned()
});
from_sql!(&'a [u8], BYTEA, |raw| raw);
from_sql!(Vec<u8>, BYTEA, |raw| raw.to_vec());
from_sql!(Vec<String>, TEXT_ARRAY | VARCHAR_ARRAY, |raw| elements(
    raw,
    String::accepts
)?
.into_iter()
.map(|item| Ok(std::str::from_utf8(item)?.to_owned()))
.collect::<Result<_, Failed>>()?);
from_sql!(Vec<i32>, INT4_ARRAY, |raw| elements(raw, i32::accepts)?
    .into_iter()
    .map(|item| Ok(i32::from_be_bytes(item.try_into()?)))
    .collect::<Result<_, Failed>>()?);

/// The elements of a one-dimensional array without nulls.
fn elements<'a>(mut raw: &'a [u8], accept: fn(&Type) -> bool) -> Result<Vec<&'a [u8]>, Failed> {
    fn number(raw: &mut &[u8]) -> Result<i32, Failed> {
        let (first, rest) = raw.split_first_chunk::<4>().ok_or("short array")?;
        *raw = rest;
        Ok(i32::from_be_bytes(*first))
    }
    let dimensions = number(&mut raw)?;
    let flags = number(&mut raw)?;
    let element = Type(number(&mut raw)? as u32);
    if !(0..=1).contains(&dimensions) {
        return Err("invalid array dimensions".into());
    }
    if flags != 0 && flags != 1 {
        return Err("invalid array flags".into());
    }
    if !accept(&element) {
        return Err("unexpected array element type".into());
    }
    let count = if dimensions == 1 {
        let count = usize::try_from(number(&mut raw)?).map_err(|_| "invalid array length")?;
        number(&mut raw)?;
        count
    } else {
        0
    };
    let mut items = Vec::with_capacity(count.min(raw.len() / 4));
    for _ in 0..count {
        let len = number(&mut raw)?;
        let length = if len == -1 {
            return Err("a column was null".into());
        } else {
            usize::try_from(len).map_err(|_| "invalid array element length")?
        };
        let (item, rest) = raw.split_at_checked(length).ok_or("short array")?;
        raw = rest;
        items.push(item);
    }
    if !raw.is_empty() {
        return Err("trailing bytes in array".into());
    }
    Ok(items)
}

/// One `PGresult`.
pub(crate) struct Reply {
    libpq: &'static Libpq,
    raw: *mut PGresult,
}

// SAFETY: libpq does not change a result after it is returned, and any thread may read or free it.
unsafe impl Send for Reply {}
unsafe impl Sync for Reply {}

impl Drop for Reply {
    fn drop(&mut self) {
        unsafe { (self.libpq.PQclear)(self.raw) }
    }
}

impl Reply {
    pub fn new(libpq: &'static Libpq, raw: *mut PGresult) -> Self {
        Self { libpq, raw }
    }

    pub fn status(&self) -> i32 {
        unsafe { (self.libpq.PQresultStatus)(self.raw) }
    }

    pub fn committed(&self) -> Result<(), Error> {
        // COMMIT in an aborted transaction succeeds with a ROLLBACK command tag.
        let tag = unsafe { (self.libpq.PQcmdStatus)(self.raw) };
        if !tag.is_null() && unsafe { std::ffi::CStr::from_ptr(tag) } == c"COMMIT" {
            Ok(())
        } else {
            Err(Error::new(Kind::RolledBack, None))
        }
    }

    pub fn affected(&self) -> u64 {
        unsafe { ffi::text((self.libpq.PQcmdTuples)(self.raw)) }
            .parse()
            .unwrap_or(0)
    }

    pub fn rows(self) -> Vec<Row> {
        let count = unsafe { (self.libpq.PQntuples)(self.raw) };
        let reply = Arc::new(self);
        (0..count)
            .map(|row| Row {
                reply: reply.clone(),
                row,
            })
            .collect()
    }

    pub fn error(&self) -> Error {
        // Field codes: postgres_ext.h.
        let field = |code: u8| {
            let value = unsafe { (self.libpq.PQresultErrorField)(self.raw, i32::from(code)) };
            (!value.is_null()).then(|| unsafe { ffi::text(value) })
        };
        match field(b'C') {
            Some(code) => Error::db(DbError {
                severity: field(b'S').unwrap_or_default(),
                code: SqlState::new(&code),
                message: field(b'M').unwrap_or_default(),
                detail: field(b'D'),
                hint: field(b'H'),
                constraint: field(b'n'),
            }),
            // libpq's own, such as a connection that ended.
            None => Error::with(Kind::Closed, unsafe {
                ffi::text((self.libpq.PQresultErrorMessage)(self.raw))
            }),
        }
    }
}

/// One row of a result, which the rows share.
pub struct Row {
    reply: Arc<Reply>,
    row: i32,
}

pub trait RowIndex: std::fmt::Display {
    fn column(&self, row: &Row) -> Option<usize>;
}

impl RowIndex for usize {
    fn column(&self, row: &Row) -> Option<usize> {
        (*self < row.len()).then_some(*self)
    }
}

impl RowIndex for &str {
    fn column(&self, row: &Row) -> Option<usize> {
        // By the exact name; `PQfnumber` would fold an unquoted one to lower case.
        let Reply { libpq, raw } = *row.reply;
        (0..row.len()).find(|&column| unsafe {
            let name = (libpq.PQfname)(raw, column as i32);
            !name.is_null() && std::ffi::CStr::from_ptr(name).to_bytes() == self.as_bytes()
        })
    }
}

impl Row {
    pub fn len(&self) -> usize {
        usize::try_from(unsafe { (self.reply.libpq.PQnfields)(self.reply.raw) }).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn try_get<'a, I: RowIndex, T: FromSql<'a>>(&'a self, index: I) -> Result<T, Error> {
        let column = index
            .column(self)
            .filter(|&column| column < self.len())
            .ok_or_else(|| Error::new(Kind::Column(index.to_string()), None))?;
        let Reply { libpq, raw } = *self.reply;
        let (row, at) = (self.row, column as i32);
        let failed = |e| Error::new(Kind::FromSql(column), Some(e));
        let ty = Type(unsafe { (libpq.PQftype)(raw, at) });
        if !T::accepts(&ty) {
            return Err(failed(
                format!(
                    "cannot convert PostgreSQL type {} to {}",
                    ty.0,
                    std::any::type_name::<T>()
                )
                .into(),
            ));
        }
        if unsafe { (libpq.PQgetisnull)(raw, row, at) } == 1 {
            return T::from_sql_null(&ty).map_err(failed);
        }
        let len = usize::try_from(unsafe { (libpq.PQgetlength)(raw, row, at) })
            .map_err(|_| failed("negative field length".into()))?;
        let ptr = unsafe { (libpq.PQgetvalue)(raw, row, at) };
        let value = if len == 0 {
            &[]
        } else if ptr.is_null() {
            return Err(failed("null field value".into()));
        } else {
            // SAFETY: non-null value of `len` bytes lives as long as the result, which this row holds.
            unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) }
        };
        T::from_sql(&ty, value).map_err(failed)
    }

    pub fn get<'a, I: RowIndex, T: FromSql<'a>>(&'a self, index: I) -> T {
        match self.try_get(index) {
            Ok(value) => value,
            Err(error) => panic!(
                "error retrieving column: {error}: {}",
                std::error::Error::source(&error)
                    .map(ToString::to_string)
                    .unwrap_or_default()
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(words: &[i32], tail: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for &w in words {
            out.extend(w.to_be_bytes());
        }
        out.extend(tail);
        out
    }

    #[test]
    fn rejects_malformed_binary_bool_and_arrays() {
        assert!(!bool::from_sql(&Type::BOOL, &[0]).unwrap());
        assert!(bool::from_sql(&Type::BOOL, &[1]).unwrap());
        for bad in [&[][..], &[0, 0], &[0, 1], &[2]] {
            assert!(bool::from_sql(&Type::BOOL, bad).is_err(), "{bad:?}");
        }
        // Valid empty and 1-element text arrays.
        assert_eq!(
            Vec::<String>::from_sql(&Type::TEXT_ARRAY, &pack(&[0, 0, 25], &[])).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            Vec::<String>::from_sql(&Type::TEXT_ARRAY, &pack(&[1, 0, 25, 1, 1, 2], b"hi")).unwrap(),
            vec!["hi"]
        );
        // Negative dimensions, negative count, wrong element OID, bad flags, huge count, trailing bytes.
        for bad in [
            pack(&[-1, 0, 25], &[]),
            pack(&[2, 0, 25, 1, 1, 1, 1], &[]),
            pack(&[1, 0, 25, -5, 1], &[]),
            pack(&[1, 0, 25, i32::MAX, 1], &[]),
            pack(&[1, 0, 23, 1, 1, 2], b"hi"),
            pack(&[0, 2, 25], &[]),
            pack(&[0, 0, 25], b"extra"),
            pack(&[1, 0, 25, 1, 1, 1], b"aextra"),
            pack(&[1, 0, 25, 1, 1, -2], &[]),
        ] {
            assert!(
                Vec::<String>::from_sql(&Type::TEXT_ARRAY, &bad).is_err(),
                "{bad:?}"
            );
        }
    }
}
