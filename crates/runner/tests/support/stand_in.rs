//! A server that stands in for a workspace, on our own HTTP.
use hyperidle_http::{Handled, Headers, Request, Response};
use serde_json::Value;
use std::{future::Future, net::SocketAddr, sync::Arc};

/// One request, read whole.
#[allow(dead_code)] // Not every program that shares this reads all of it.
pub struct Asked {
    pub path: String,
    pub headers: Headers,
    pub body: Vec<u8>,
}

#[allow(dead_code)]
impl Asked {
    pub fn json(&self) -> Value {
        assert_eq!(self.header("content-type"), "application/json");
        serde_json::from_slice(&self.body).unwrap()
    }

    pub fn header(&self, name: &str) -> &str {
        std::str::from_utf8(self.headers.get(name).unwrap_or_default()).unwrap()
    }
}

pub fn reply(status: u16, value: &Value) -> Response {
    Response::new(status).body("application/json", value.to_string())
}

/// `hyperidle_http::serve` as a task, for a closure that answers for itself.
pub fn serve<H>(
    listener: tokio::net::TcpListener,
    stop: impl Future<Output = ()> + Send + 'static,
    handler: H,
) -> tokio::task::JoinHandle<()>
where
    H: for<'a> Fn(&'a mut Request) -> Handled<'a> + Send + Sync + 'static,
{
    tokio::spawn(hyperidle_http::serve(listener, stop, handler))
}

/// Answers every request on a port of its own until the task is aborted.
pub async fn stand_in<F, Fut>(answer: F) -> (SocketAddr, tokio::task::JoinHandle<()>)
where
    F: Fn(Asked) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Response> + Send + 'static,
{
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let answer = Arc::new(answer);
    let server = serve(listener, std::future::pending(), move |request| {
        let answer = answer.clone();
        Box::pin(async move {
            let path = request.head.path();
            let method = request.head.method.as_str();
            if !match path {
                "/api/health/auth" => method == "GET",
                "/redirect-target" => matches!(method, "POST" | "GET"),
                _ => method == "POST",
            } {
                return Response::new(405);
            }
            let asked = Asked {
                path: path.to_owned(),
                body: request.body(16 << 20).await.unwrap(),
                headers: std::mem::take(&mut request.head.headers),
            };
            answer(asked).await
        })
    });
    (addr, server)
}
