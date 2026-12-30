//! HTTP/1.1, as far as our own servers and callers need it.
mod address;
mod blocking;
mod client;
mod dial;
mod message;
mod proxy;
mod server;
pub mod websocket;

pub use address::{Address, form_decode, form_encode, percent_decode};
pub use blocking::{Blocking, BlockingResponse, Reply};
pub use client::{
    Client, Config, Error, Request as ClientRequest, Response as ClientResponse, Stream,
};
pub use message::{
    Answer, Bad, Decoder, Framing, Head, Headers, MAX_HEAD, answer_head, request_head,
    response_head,
};
pub use server::{
    BodyError, Handled, Limits, Place, Places, Request, Response, address_bucket, serve,
    serve_limited,
};
