//! The client for code that waits: the same one, run on the calling thread. No thread of its
//! own; only looking up a name uses one of Tokio's.
use crate::client::{Client, Config, Error, Request};
use std::{io, sync::Arc};
use tokio::runtime::Runtime;

#[derive(Clone)]
pub struct Blocking(Arc<Inner>);

struct Inner {
    /// Kept connections belong to it.
    runtime: Option<Runtime>,
    client: Client,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // Also where waiting is not allowed, and without waiting for a name being looked up.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub reason: String,
    pub body: Vec<u8>,
}

impl Blocking {
    pub fn new(config: Config) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .ok();
        Self(Arc::new(Inner {
            runtime,
            client: Client::new(config),
        }))
    }

    /// Sends and reads the whole answer, if its body is at most `limit` bytes. Not for a thread
    /// that is running a Tokio task.
    pub fn send(&self, request: &Request, limit: usize) -> Result<Reply, Error> {
        let Some(runtime) = &self.0.runtime else {
            return Err(Error::Connect(io::Error::other("no runtime")));
        };
        runtime.block_on(async {
            let response = self.0.client.send(request).await?;
            let status = response.status();
            let reason = response.reason().to_owned();
            let body = response.bytes(limit).await?;
            Ok(Reply {
                status,
                reason,
                body,
            })
        })
    }
}
