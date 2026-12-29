use crate::{
    Error,
    connection::{Answer, Handle, Request},
    error::Kind,
    types::{Reply, Row, ToSql},
};
use std::{ffi::CString, ops::Deref};
use tokio::sync::oneshot;

/// A statement to run again. The server is not asked to keep it.
pub struct Statement(String);

pub trait ToStatement {
    fn sql(&self) -> &str;
}
impl ToStatement for str {
    fn sql(&self) -> &str {
        self
    }
}
impl ToStatement for String {
    fn sql(&self) -> &str {
        self
    }
}
impl ToStatement for Statement {
    fn sql(&self) -> &str {
        &self.0
    }
}

pub(crate) fn one(rows: Vec<Row>) -> Result<Row, Error> {
    <[Row; 1]>::try_from(rows)
        .map(|[row]| row)
        .map_err(|_| Error::new(Kind::RowCount, None))
}

pub(crate) fn at_most_one(rows: Vec<Row>) -> Result<Option<Row>, Error> {
    if rows.len() > 1 {
        return Err(Error::new(Kind::RowCount, None));
    }
    Ok(rows.into_iter().next())
}

/// What a client and a transaction can both ask.
pub struct Queries(pub(crate) Handle);

impl Queries {
    pub(crate) fn send(&self, sql: &str, params: Option<&[&(dyn ToSql + Sync)]>) -> Answer {
        let (answer, answered) = oneshot::channel();
        // Bind counts are 16-bit. libpq uses signed int lengths for its output buffer.
        let encode = || -> Result<_, Error> {
            let too_large = || Error::new(Kind::TooLarge, None);
            let mut remaining = (i32::MAX as usize - 64)
                .checked_sub(sql.len())
                .ok_or_else(too_large)?;
            let sql = CString::new(sql).map_err(|e| Error::with(Kind::Config, e))?;
            let Some(params) = params else {
                return Ok((sql, None));
            };
            if params.len() > u16::MAX as usize {
                return Err(too_large());
            }
            let mut encoded = Vec::with_capacity(params.len());
            for param in params {
                let param = param.to_sql();
                // Type OID, format, length, then the bytes.
                remaining = remaining
                    .checked_sub(10 + param.value.as_ref().map_or(0, Vec::len))
                    .ok_or_else(too_large)?;
                encoded.push(param);
            }
            Ok((sql, Some(encoded)))
        };
        match encode() {
            Ok((sql, params)) => self.0.send(Request {
                sql,
                params,
                answer,
            }),
            Err(error) => {
                let _ = answer.send(Err(error));
            }
        }
        answered
    }

    async fn ask(&self, sql: &str, params: Option<&[&(dyn ToSql + Sync)]>) -> Result<Reply, Error> {
        let answered = self.send(sql, params);
        answered.await.map_err(|_| Error::closed())?
    }

    pub async fn query<T: ToStatement + ?Sized>(
        &self,
        statement: &T,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>, Error> {
        Ok(self.ask(statement.sql(), Some(params)).await?.rows())
    }

    pub async fn query_one<T: ToStatement + ?Sized>(
        &self,
        statement: &T,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Row, Error> {
        one(self.query(statement, params).await?)
    }

    pub async fn query_opt<T: ToStatement + ?Sized>(
        &self,
        statement: &T,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Row>, Error> {
        at_most_one(self.query(statement, params).await?)
    }

    pub async fn execute<T: ToStatement + ?Sized>(
        &self,
        statement: &T,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, Error> {
        Ok(self.ask(statement.sql(), Some(params)).await?.affected())
    }

    pub async fn batch_execute(&self, sql: &str) -> Result<(), Error> {
        self.ask(sql, None).await.map(drop)
    }

    pub async fn prepare(&self, sql: &str) -> Result<Statement, Error> {
        Ok(Statement(sql.into()))
    }

    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
}

pub struct Client(Queries);

impl Deref for Client {
    type Target = Queries;
    fn deref(&self) -> &Queries {
        &self.0
    }
}

#[derive(Debug, Clone, Copy)]
pub enum IsolationLevel {
    ReadCommitted,
    RepeatableRead,
}

pub(crate) fn begin(isolation: Option<IsolationLevel>, read_only: bool) -> String {
    let level = match isolation {
        None => "",
        Some(IsolationLevel::ReadCommitted) => " ISOLATION LEVEL READ COMMITTED",
        Some(IsolationLevel::RepeatableRead) => " ISOLATION LEVEL REPEATABLE READ",
    };
    let access = match (isolation, read_only) {
        (_, false) => "",
        (None, true) => " READ ONLY",
        (Some(_), true) => ", READ ONLY",
    };
    format!("START TRANSACTION{level}{access}")
}

impl Client {
    pub(crate) fn new(handle: Handle) -> Self {
        Self(Queries(handle))
    }

    pub async fn transaction(&mut self) -> Result<Transaction<'_>, Error> {
        self.build_transaction().start().await
    }

    pub fn build_transaction(&mut self) -> TransactionBuilder<'_> {
        TransactionBuilder {
            client: self,
            isolation: None,
            read_only: false,
        }
    }
}

pub struct TransactionBuilder<'a> {
    client: &'a mut Client,
    isolation: Option<IsolationLevel>,
    read_only: bool,
}

impl<'a> TransactionBuilder<'a> {
    pub fn isolation_level(mut self, level: IsolationLevel) -> Self {
        self.isolation = Some(level);
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    pub async fn start(self) -> Result<Transaction<'a>, Error> {
        // Made first: a caller that gives up while BEGIN is under way still rolls it back.
        let transaction = Transaction {
            client: self.client,
            open: true,
        };
        transaction
            .batch(&begin(self.isolation, self.read_only))
            .await?;
        Ok(transaction)
    }
}

/// Rolled back when dropped unfinished.
pub struct Transaction<'a> {
    client: &'a mut Client,
    open: bool,
}

impl Transaction<'_> {
    pub fn client(&self) -> &Client {
        self.client
    }

    /// One statement without parameters, pipelined like any other.
    async fn batch(&self, sql: &str) -> Result<(), Error> {
        self.client.execute(sql, &[]).await.map(drop)
    }

    pub async fn commit(mut self) -> Result<(), Error> {
        self.open = false;
        self.client.ask("COMMIT", Some(&[])).await?.committed()
    }

    pub async fn rollback(mut self) -> Result<(), Error> {
        self.open = false;
        self.batch("ROLLBACK").await
    }
}

impl Deref for Transaction<'_> {
    type Target = Queries;
    fn deref(&self) -> &Queries {
        self.client
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if self.open {
            // Queued ahead of anything the client is asked next.
            drop(self.client.send("ROLLBACK", Some(&[])));
        }
    }
}

/// A client or a transaction.
pub trait GenericClient: Deref<Target = Queries> + Sync {}
impl GenericClient for Client {}
impl GenericClient for Transaction<'_> {}
