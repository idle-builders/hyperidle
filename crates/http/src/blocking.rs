//! The client for code that waits: the same one, run on the calling thread. No thread of its
//! own; only looking up a name uses one of Tokio's.
use crate::client::{Client, Config, Error, Request, Response};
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

    /// Waits only for the head. A refusal can settle the request even if the body never arrives.
    /// Call from a blocking thread, outside a Tokio task.
    pub fn open(&self, request: &Request) -> Result<BlockingResponse<'_>, Error> {
        let Some(runtime) = &self.0.runtime else {
            return Err(Error::Connect(io::Error::other("no runtime")));
        };
        let response = runtime.block_on(self.0.client.send(request))?;
        Ok(BlockingResponse { runtime, response })
    }

    pub fn send(&self, request: &Request, limit: usize) -> Result<Reply, Error> {
        let response = self.open(request)?;
        Ok(Reply {
            status: response.status(),
            reason: response.reason().to_owned(),
            body: response.read_to_end_limited(limit)?,
        })
    }
}

pub struct BlockingResponse<'a> {
    runtime: &'a Runtime,
    response: Response,
}

impl BlockingResponse<'_> {
    pub fn status(&self) -> u16 {
        self.response.status()
    }

    pub fn reason(&self) -> &str {
        self.response.reason()
    }

    pub fn read_to_end_limited(self, limit: usize) -> Result<Vec<u8>, Error> {
        self.runtime.block_on(self.response.bytes(limit))
    }
}
