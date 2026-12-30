//! PostgreSQL through libpq, its own client library, with the names of the `postgres` crates.
//! Each connection has one thread that owns the `PGconn`; callers queue their queries to it.

pub mod blocking;
mod client;
pub mod config;
mod connection;
pub mod error;
mod ffi;
pub mod types;

pub use client::{Client, IsolationLevel};
pub use client::{GenericClient, Queries, Transaction, TransactionBuilder};
pub use config::{Config, Host, SslMode, connect, encrypts, forget_environment, load};
pub use connection::Connection;
pub use error::{DbError, Error, SqlState};
pub use types::Row;
