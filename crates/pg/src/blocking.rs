//! The same, for callers without a runtime. It must not be used on a runtime's own threads.
use crate::Row;
pub use crate::{Error, IsolationLevel, error};
use crate::{
    client::{at_most_one, begin, one},
    connection::Answer,
    types::{Reply, ToSql},
};
use std::{
    ops::{Deref, DerefMut},
    str::FromStr,
};

#[derive(Clone, Default)]
pub struct Config(crate::Config);

impl Config {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn connect(&self) -> Result<Client, Error> {
        use std::sync::mpsc::{self, RecvTimeoutError};
        let (send, ready) = mpsc::channel();
        let (client, connection) = crate::connection::start(
            self.0.settings()?,
            move |result| {
                let _ = send.send(result);
            },
            None,
        )?;
        match self.0.connect_timeout {
            Some(limit) => ready.recv_timeout(limit).map_err(|err| match err {
                RecvTimeoutError::Timeout => Error::new(error::Kind::Timeout, None),
                RecvTimeoutError::Disconnected => Error::closed(),
            })?,
            None => ready.recv().map_err(|_| Error::closed())?,
        }?;
        connection.detach();
        Ok(Client(Queries(client)))
    }
}

/// The builder's steps again, so that a chain of them ends in this `connect`.
macro_rules! builder {
    ($($name:ident($type:ty))*) => {
        impl Config {
            $(pub fn $name(&mut self, value: $type) -> &mut Self {
                self.0.$name(value);
                self
            })*
        }
    };
}
builder!(dbname(&str) host_path(&std::path::Path) port(u16) user(&str) connect_timeout(std::time::Duration) options(&str));

impl From<crate::Config> for Config {
    fn from(config: crate::Config) -> Self {
        Self(config)
    }
}

impl FromStr for Config {
    type Err = Error;
    fn from_str(text: &str) -> Result<Self, Error> {
        text.parse().map(Self)
    }
}

impl Deref for Config {
    type Target = crate::Config;
    fn deref(&self) -> &crate::Config {
        &self.0
    }
}

fn wait(answered: Answer) -> Result<Reply, Error> {
    answered.blocking_recv().map_err(|_| Error::closed())?
}

pub struct Queries(crate::Client);

impl Queries {
    fn ask(&mut self, sql: &str, params: Option<&[&(dyn ToSql + Sync)]>) -> Result<Reply, Error> {
        wait(self.0.send(sql, params)?)
    }

    pub fn query(&mut self, sql: &str, params: &[&(dyn ToSql + Sync)]) -> Result<Vec<Row>, Error> {
        Ok(self.ask(sql, Some(params))?.rows())
    }

    pub fn query_one(&mut self, sql: &str, params: &[&(dyn ToSql + Sync)]) -> Result<Row, Error> {
        one(self.query(sql, params)?)
    }

    pub fn query_opt(
        &mut self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Row>, Error> {
        at_most_one(self.query(sql, params)?)
    }

    pub fn execute(&mut self, sql: &str, params: &[&(dyn ToSql + Sync)]) -> Result<u64, Error> {
        Ok(self.ask(sql, Some(params))?.affected())
    }

    pub fn batch_execute(&mut self, sql: &str) -> Result<(), Error> {
        self.ask(sql, None).map(drop)
    }

    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
}

pub struct Client(Queries);

impl Client {
    pub fn connect(text: &str) -> Result<Client, Error> {
        text.parse::<Config>()?.connect()
    }

    pub fn transaction(&mut self) -> Result<Transaction<'_>, Error> {
        self.build_transaction().start()
    }

    pub fn build_transaction(&mut self) -> TransactionBuilder<'_> {
        TransactionBuilder {
            client: self,
            isolation: None,
        }
    }
}

impl Deref for Client {
    type Target = Queries;
    fn deref(&self) -> &Queries {
        &self.0
    }
}

impl DerefMut for Client {
    fn deref_mut(&mut self) -> &mut Queries {
        &mut self.0
    }
}

pub struct TransactionBuilder<'a> {
    client: &'a mut Client,
    isolation: Option<IsolationLevel>,
}

impl<'a> TransactionBuilder<'a> {
    pub fn isolation_level(mut self, level: IsolationLevel) -> Self {
        self.isolation = Some(level);
        self
    }

    pub fn start(self) -> Result<Transaction<'a>, Error> {
        let mut transaction = Transaction {
            client: self.client,
            open: true,
        };
        transaction.execute(&begin(self.isolation, false), &[])?;
        Ok(transaction)
    }
}

/// Rolled back when dropped unfinished.
pub struct Transaction<'a> {
    client: &'a mut Client,
    open: bool,
}

impl Transaction<'_> {
    pub fn commit(mut self) -> Result<(), Error> {
        self.open = false;
        self.client.ask("COMMIT", Some(&[]))?.committed()
    }

    pub fn rollback(mut self) -> Result<(), Error> {
        self.open = false;
        self.execute("ROLLBACK", &[]).map(drop)
    }
}

impl Deref for Transaction<'_> {
    type Target = Queries;
    fn deref(&self) -> &Queries {
        self.client
    }
}

impl DerefMut for Transaction<'_> {
    fn deref_mut(&mut self) -> &mut Queries {
        self.client
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self.execute("ROLLBACK", &[]);
        }
    }
}

/// A client or a transaction.
pub trait GenericClient: DerefMut<Target = Queries> {}
impl GenericClient for Client {}
impl GenericClient for Transaction<'_> {}
