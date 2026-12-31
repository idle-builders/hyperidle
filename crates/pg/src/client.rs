use crate::{
    Error,
    connection::{Answer, Handle, Request},
    error::Kind,
    types::{Reply, Row, ToSql},
};
use std::{ffi::CString, ops::Deref};
use tokio::sync::oneshot;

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
    pub(crate) fn send(
        &self,
        sql: &str,
        params: Option<&[&(dyn ToSql + Sync)]>,
    ) -> Result<Answer, Error> {
        // Bind counts are 16-bit. libpq uses signed int lengths for its output buffer.
        let encode = || -> Result<_, Error> {
            let too_large = || Error::new(Kind::TooLarge, None);
            let mut remaining = (i32::MAX as usize - 64)
                .checked_sub(sql.len())
                .ok_or_else(too_large)?;
            let sql = CString::new(sql).map_err(|_| Error::new(Kind::Config, None))?;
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
        let (sql, params) = encode()?;
        let (answer, answered) = oneshot::channel();
        self.0.send(Request {
            sql,
            params,
            answer,
        });
        Ok(answered)
    }

    async fn ask(&self, sql: &str, params: Option<&[&(dyn ToSql + Sync)]>) -> Result<Reply, Error> {
        let answered = self.send(sql, params)?;
        answered.await.map_err(|_| Error::closed())?
    }

    pub async fn query(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>, Error> {
        Ok(self.ask(sql, Some(params)).await?.rows())
    }

    pub async fn query_one(&self, sql: &str, params: &[&(dyn ToSql + Sync)]) -> Result<Row, Error> {
        one(self.query(sql, params).await?)
    }

    pub async fn query_opt(
        &self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Row>, Error> {
        at_most_one(self.query(sql, params).await?)
    }

    pub async fn execute(&self, sql: &str, params: &[&(dyn ToSql + Sync)]) -> Result<u64, Error> {
        Ok(self.ask(sql, Some(params)).await?.affected())
    }

    pub async fn batch_execute(&self, sql: &str) -> Result<(), Error> {
        self.ask(sql, None).await.map(drop)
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

impl Client {
    pub(crate) fn new(handle: Handle) -> Self {
        Self(Queries(handle))
    }

    pub async fn transaction(&mut self) -> Result<Transaction<'_>, Error> {
        self.start("START TRANSACTION").await
    }

    /// Read committed whatever the database's default is.
    pub async fn read_committed(&mut self) -> Result<Transaction<'_>, Error> {
        self.start("START TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .await
    }

    /// Reads that all see one moment, and writes nothing.
    pub async fn snapshot(&mut self) -> Result<Transaction<'_>, Error> {
        self.start("START TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .await
    }

    async fn start(&mut self, begin: &str) -> Result<Transaction<'_>, Error> {
        // Made first: a caller that gives up while BEGIN is under way still rolls it back.
        let transaction = Transaction {
            client: self,
            open: true,
        };
        transaction.batch(begin).await?;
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

    /// The last statement and the commit, sent together. A statement that fails aborts the
    /// transaction, so nothing is committed.
    pub async fn commit_after(
        self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<(), Error> {
        let last = self.client.send(sql, Some(params))?;
        let committed = self.commit().await;
        last.await.map_err(|_| Error::closed())??;
        committed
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
