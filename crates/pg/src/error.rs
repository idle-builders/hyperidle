use std::{error::Error as StdError, fmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqlState([u8; 5]);

impl SqlState {
    pub const INVALID_DATETIME_FORMAT: Self = Self(*b"22007");
    pub const DATETIME_FIELD_OVERFLOW: Self = Self(*b"22008");
    pub const READ_ONLY_SQL_TRANSACTION: Self = Self(*b"25006");
    pub const CANNOT_CONNECT_NOW: Self = Self(*b"57P03");

    pub(crate) fn new(code: &str) -> Self {
        let mut bytes = [b'0'; 5];
        for (to, from) in bytes.iter_mut().zip(code.bytes()) {
            *to = from;
        }
        Self(bytes)
    }

    pub fn code(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

/// What the server said.
#[derive(Debug)]
pub struct DbError {
    pub(crate) severity: String,
    pub(crate) code: SqlState,
    pub(crate) message: String,
    pub(crate) detail: Option<String>,
    pub(crate) hint: Option<String>,
    pub(crate) constraint: Option<String>,
}

impl DbError {
    pub fn code(&self) -> &SqlState {
        &self.code
    }
    pub fn message(&self) -> &str {
        &self.message
    }
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }
    pub fn constraint(&self) -> Option<&str> {
        self.constraint.as_deref()
    }
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.severity, self.message)?;
        if let Some(detail) = &self.detail {
            write!(f, "\nDETAIL: {detail}")?;
        }
        if let Some(hint) = &self.hint {
            write!(f, "\nHINT: {hint}")?;
        }
        Ok(())
    }
}

impl StdError for DbError {}

type Cause = Box<dyn StdError + Send + Sync>;

#[derive(Debug)]
pub(crate) enum Kind {
    Db,
    Closed,
    Connect,
    Config,
    Timeout,
    RolledBack,
    TooLarge,
    RowCount,
    FromSql(usize),
    Column(String),
}

#[derive(Debug)]
pub struct Error(Box<(Kind, Option<Cause>)>);

impl Error {
    pub(crate) fn new(kind: Kind, cause: Option<Cause>) -> Self {
        Self(Box::new((kind, cause)))
    }
    pub(crate) fn closed() -> Self {
        Self::new(Kind::Closed, None)
    }
    pub(crate) fn with(kind: Kind, cause: impl Into<Cause>) -> Self {
        Self::new(kind, Some(cause.into()))
    }
    pub(crate) fn db(error: DbError) -> Self {
        Self::with(Kind::Db, error)
    }

    pub fn as_db_error(&self) -> Option<&DbError> {
        self.0.1.as_deref()?.downcast_ref()
    }
    pub fn code(&self) -> Option<&SqlState> {
        self.as_db_error().map(DbError::code)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0.0 {
            Kind::Db => f.write_str("db error"),
            Kind::Closed => f.write_str("connection closed"),
            Kind::Connect => f.write_str("error connecting to server"),
            Kind::Config => f.write_str("invalid connection string"),
            Kind::Timeout => f.write_str("timeout waiting for server"),
            Kind::RolledBack => f.write_str("transaction rolled back instead of committing"),
            Kind::TooLarge => f.write_str("query or parameters exceed PostgreSQL limits"),
            Kind::RowCount => f.write_str("query returned an unexpected number of rows"),
            Kind::FromSql(column) => write!(f, "error deserializing column {column}"),
            Kind::Column(column) => write!(f, "invalid column `{column}`"),
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.0.1.as_deref().map(|cause| cause as _)
    }
}
