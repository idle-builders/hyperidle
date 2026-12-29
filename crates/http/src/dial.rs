//! A TCP connection to a host's name or address.
use crate::client::Error;
use std::{
    io,
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use tokio::net::TcpStream;

/// How long the first address family has to itself (RFC 8305).
const HEAD_START: Duration = Duration::from_millis(300);

async fn first(addresses: &[SocketAddr]) -> io::Result<TcpStream> {
    let mut last = io::Error::other("the name has no address");
    for address in addresses {
        match TcpStream::connect(address).await {
            Ok(stream) => return Ok(stream),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Tries a name's addresses in the order the system gives them. When they are of both
/// families and the first does not answer, the other is tried beside it: a network with a dead
/// IPv6 route would otherwise take the whole time limit.
async fn either(addresses: Vec<SocketAddr>) -> io::Result<TcpStream> {
    let v6 = addresses.first().is_some_and(SocketAddr::is_ipv6);
    let (ours, others): (Vec<_>, Vec<_>) = addresses.into_iter().partition(|a| a.is_ipv6() == v6);
    if others.is_empty() {
        return first(&ours).await;
    }
    let ahead = first(&ours);
    tokio::pin!(ahead);
    tokio::select! {
        result = &mut ahead => return match result {
            Ok(stream) => Ok(stream),
            Err(_) => first(&others).await,
        },
        () = tokio::time::sleep(HEAD_START) => {}
    }
    let behind = first(&others);
    tokio::pin!(behind);
    tokio::select! {
        result = &mut ahead => match result {
            Ok(stream) => Ok(stream),
            Err(_) => behind.await,
        },
        result = &mut behind => match result {
            Ok(stream) => Ok(stream),
            Err(_) => ahead.await,
        },
    }
}

pub(crate) async fn dial(host: &str, port: u16) -> Result<TcpStream, Error> {
    let stream = match host.parse::<IpAddr>() {
        Ok(ip) => first(&[SocketAddr::new(ip, port)]).await,
        Err(_) => match tokio::net::lookup_host((host, port)).await {
            Ok(addresses) => either(addresses.collect()).await,
            Err(e) => Err(e),
        },
    }
    .map_err(Error::Connect)?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}
