//! The proxies the environment names, with curl's rules for who goes past them.
use crate::{Address, percent_decode};
use std::{env, net::IpAddr};

pub(crate) struct Proxy {
    pub(crate) address: Address,
    /// The `Proxy-Authorization` value.
    pub(crate) auth: Option<String>,
}

#[derive(Default)]
pub(crate) struct Proxies {
    http: Option<Proxy>,
    https: Option<Proxy>,
    /// `NO_PROXY`.
    past: String,
}

fn first(names: [&str; 2]) -> String {
    names
        .into_iter()
        .find_map(|name| env::var(name).ok())
        .unwrap_or_default()
}

/// `[http://][user[:password]@]host[:port]`. Another scheme, such as SOCKS, is no proxy.
fn proxy(value: &str) -> Option<Proxy> {
    let (scheme, rest) = value.split_once("://").unwrap_or(("http", value));
    let authority = rest.split('/').next().unwrap_or_default();
    let (user, host) = match authority.rsplit_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, authority),
    };
    let address = Address::parse(&format!("{scheme}://{host}"))?;
    let auth = user.map(|user| {
        let (name, password) = user.split_once(':').unwrap_or((user, ""));
        let mut pair = percent_decode(name);
        pair.push(b':');
        pair.extend(percent_decode(password));
        // The standard alphabet, padded.
        let mut pair = hyperidle_domain::base64::encode_url(pair)
            .replace('-', "+")
            .replace('_', "/");
        while !pair.len().is_multiple_of(4) {
            pair.push('=');
        }
        format!("Basic {pair}")
    });
    Some(Proxy { address, auth })
}

impl Proxies {
    pub(crate) fn from_env() -> Self {
        Self::of_values(
            // A CGI program's `HTTP_PROXY` is a request's header.
            if env::var_os("REQUEST_METHOD").is_some() {
                String::new()
            } else {
                first(["HTTP_PROXY", "http_proxy"])
            },
            first(["HTTPS_PROXY", "https_proxy"]),
            first(["ALL_PROXY", "all_proxy"]),
            first(["NO_PROXY", "no_proxy"]),
        )
    }

    pub(crate) fn of_values(http: String, https: String, all: String, past: String) -> Self {
        Self {
            http: proxy(&http).or_else(|| proxy(&all)),
            https: proxy(&https).or_else(|| proxy(&all)),
            past,
        }
    }

    pub(crate) fn of(&self, address: &Address) -> Option<&Proxy> {
        let proxy = if address.secure {
            self.https.as_ref()
        } else {
            self.http.as_ref()
        };
        proxy.filter(|_| !goes_past(&self.past, address.bare_host()))
    }
}

/// Whether `NO_PROXY`'s list names `host`: `*`, a domain with its subdomains, an address, or a
/// network as `10.0.0.0/8`.
fn goes_past(list: &str, host: &str) -> bool {
    let ip = host.parse::<IpAddr>().ok();
    let host = host.strip_suffix('.').unwrap_or(host);
    list.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .any(|entry| {
            if entry == "*" {
                return true;
            }
            let Some(ip) = ip else {
                let domain = entry.strip_suffix('.').unwrap_or(entry);
                let domain = domain.strip_prefix('.').unwrap_or(domain);
                return host.len().checked_sub(domain.len()).is_some_and(|at| {
                    host.as_bytes()[at..].eq_ignore_ascii_case(domain.as_bytes())
                        && (at == 0 || host.as_bytes()[at - 1] == b'.')
                });
            };
            let (net, bits) = match entry.split_once('/') {
                Some((net, bits)) => (net.parse::<IpAddr>(), bits.parse::<u32>().ok()),
                None => (entry.parse::<IpAddr>(), Some(128)),
            };
            match (ip, net, bits) {
                (IpAddr::V4(ip), Ok(IpAddr::V4(net)), Some(bits)) => {
                    let bits = if entry.contains('/') { bits } else { 32 };
                    let mask = u32::MAX.checked_shl(32 - bits.min(32)).unwrap_or(0);
                    bits <= 32 && u32::from(ip) & mask == u32::from(net) & mask
                }
                (IpAddr::V6(ip), Ok(IpAddr::V6(net)), Some(bits)) => {
                    let mask = u128::MAX.checked_shl(128 - bits.min(128)).unwrap_or(0);
                    bits <= 128 && u128::from(ip) & mask == u128::from(net) & mask
                }
                _ => false,
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_of_who_goes_past_the_proxy_is_read_as_curl_reads_it() {
        let list = " example.com, .dot.test ,10.0.0.0/8,192.168.1.1,fd00::/8";
        for (host, past) in [
            ("example.com", true),
            ("A.Example.COM.", true),
            ("notexample.com", false),
            ("dot.test", true),
            ("10.2.3.4", true),
            ("11.0.0.1", false),
            ("192.168.1.1", true),
            ("192.168.1.2", false),
            ("fd00::1", true),
            ("::1", false),
        ] {
            assert_eq!(goes_past(list, host), past, "{host}");
        }
        assert!(goes_past("*", "anything"));
        assert!(!goes_past("", "a"));
    }
}
