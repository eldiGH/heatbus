//! The admin page's HTTP, sans-I/O (§4.9; a proposal, 16.12.2026): the
//! head of a request, the redirect from plain HTTP to HTTPS, and the
//! headers every response carries. What the page answers is
//! [`crate::admin`]'s.
//!
//! The root serves the admin page over HTTPS only; plain HTTP on port 80
//! only redirects there ([`redirect`]). The page must work behind a reverse
//! proxy and inside Home Assistant's frame (owner, 16.12.2026), so nothing
//! here names the board's own address or scheme beyond the redirect, which
//! takes the host the client asked for, and the origins that may frame the
//! page are a setting ([`crate::network::Network::frame_ancestors`]).
//!
//! The platform reads a request's head into a buffer until [`end_of_head`]
//! finds its end, parses it with [`Head::parse`], and writes the response
//! itself, the [`Security`] headers among its own.

use core::fmt::{self, Display, Formatter, Write};

/// Where a request's head ends, the blank line included: its length in
/// `bytes`, or `None` while it has not ended.
pub fn end_of_head(bytes: &[u8]) -> Option<usize> {
    bytes.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// A request's head: the parts the admin page uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head<'a> {
    /// The method, as sent (`GET`).
    pub method: &'a str,
    /// The request target, as sent (`/zones?x=1`).
    pub target: &'a str,
    /// The `Host` header's value, as sent, if there is one.
    pub host: Option<&'a str>,
    /// The connection ends with this request's response: the client asked
    /// for that (`Connection: close`), or speaks HTTP/1.0.
    pub close: bool,
    /// The `Origin` header's value, if there is one.
    pub origin: Option<&'a str>,
    /// The first host of `X-Forwarded-Host`, if there is one: the host a
    /// reverse proxy was asked for, where it passes on another.
    pub forwarded_host: Option<&'a str>,
    /// The `Cookie` header's value, if there is one.
    pub cookie: Option<&'a str>,
    /// The body's bytes (`Content-Length`); 0 where none is given.
    pub content_length: usize,
    /// The client asks to turn the connection into a WebSocket (`Upgrade:
    /// websocket`, `Connection: Upgrade`).
    pub websocket: bool,
    /// `Sec-WebSocket-Key`, if there is one.
    pub websocket_key: Option<&'a str>,
    /// `Sec-WebSocket-Version`, if there is one.
    pub websocket_version: Option<&'a str>,
}

impl<'a> Head<'a> {
    /// Parse `bytes`, a request's head up to its blank line; `None` for
    /// one that is not HTTP/1, and for one whose body's length cannot be
    /// told: a `Transfer-Encoding`, or a `Content-Length` that is no
    /// number or comes twice, which a proxy and the root could read
    /// differently.
    pub fn parse(bytes: &'a [u8]) -> Option<Head<'a>> {
        let head = core::str::from_utf8(bytes).ok()?;
        let mut lines = head.split("\r\n");
        let mut request = lines.next()?.split(' ');
        let (method, target, version) = (request.next()?, request.next()?, request.next()?);
        if request.next().is_some() || !version.starts_with("HTTP/1.") || method.is_empty() || target.is_empty() {
            return None;
        }
        let mut head = Head {
            method,
            target,
            host: None,
            close: version == "HTTP/1.0",
            origin: None,
            forwarded_host: None,
            cookie: None,
            content_length: 0,
            websocket: false,
            websocket_key: None,
            websocket_version: None,
        };
        let (mut length, mut upgrade, mut connection_upgrade) = (None, false, false);
        for (name, value) in lines.take_while(|l| !l.is_empty()).filter_map(|line| line.split_once(':')) {
            let value = value.trim_matches([' ', '\t']);
            let first = |field: &mut Option<&'a str>| *field = field.or(Some(value));
            let is = |n: &str| name.eq_ignore_ascii_case(n);
            if is("host") {
                first(&mut head.host);
            } else if is("connection") {
                let mut options = value.split(',').map(str::trim);
                head.close |= options.clone().any(|o| o.eq_ignore_ascii_case("close"));
                connection_upgrade |= options.any(|o| o.eq_ignore_ascii_case("upgrade"));
            } else if is("origin") {
                first(&mut head.origin);
            } else if is("x-forwarded-host") {
                head.forwarded_host = head.forwarded_host.or_else(|| value.split(',').next().map(str::trim));
            } else if is("cookie") {
                first(&mut head.cookie);
            } else if is("content-length") {
                let n = value.bytes().all(|b| b.is_ascii_digit()).then(|| value.parse().ok()).flatten()?;
                length.replace(n).is_none().then_some(())?;
            } else if is("transfer-encoding") {
                return None;
            } else if is("upgrade") {
                upgrade |= value.split(',').any(|p| p.trim().eq_ignore_ascii_case("websocket"));
            } else if is("sec-websocket-key") {
                first(&mut head.websocket_key);
            } else if is("sec-websocket-version") {
                first(&mut head.websocket_version);
            }
        }
        head.content_length = length.unwrap_or(0);
        head.websocket = upgrade && connection_upgrade;
        Some(head)
    }
}

/// Where a plain HTTP request is sent: the same host and target over
/// HTTPS, on HTTPS's port. The host is the request's where it is a name or
/// an address and nothing else, its port dropped; else `fallback`, the
/// board's own address. A target that is not a path becomes `/`.
pub fn redirect<'a>(head: &Head<'a>, fallback: &'a str) -> Redirect<'a> {
    let host = head.host.map(without_port).filter(|h| valid_host(h)).unwrap_or(fallback);
    let target = if valid_target(head.target) { head.target } else { "/" };
    Redirect { host, target }
}

/// A redirect's location ([`redirect`]), written with `Display`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Redirect<'a> {
    host: &'a str,
    target: &'a str,
}

impl Display for Redirect<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "https://{}{}", self.host, self.target)
    }
}

/// `host` without its port: `[::1]:80` is `[::1]`, `heatbus:80` `heatbus`.
fn without_port(host: &str) -> &str {
    match host.rfind(':') {
        Some(i) if !host[i..].contains(']') && host[i + 1..].bytes().all(|b| b.is_ascii_digit()) => &host[..i],
        _ => host,
    }
}

/// Whether `host` is a name, an IPv4 address, or a bracketed IPv6 one:
/// nothing that could end the `Location` header or add to it.
fn valid_host(host: &str) -> bool {
    let name = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(v6) => !v6.is_empty() && v6.bytes().all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.'),
        None => name(host),
    }
}

/// Whether `target` is a path, with its query: `/` first, then visible
/// ASCII only.
fn valid_target(target: &str) -> bool {
    target.starts_with('/') && !target.starts_with("//") && target.bytes().all(|b| (0x21..=0x7E).contains(&b))
}

/// The headers every response of the admin page carries, each line ended
/// by CRLF, written with `Display`:
/// - `Content-Security-Policy`: everything from the page's own origin (its
///   inline styles too), framed only by `frame_ancestors`;
/// - `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`;
/// - `Cache-Control` as [`Security::cache`] says: `no-store` for
///   everything but the page's named assets, since what the page shows is
///   the house's state.
///
/// No `Strict-Transport-Security`: under a self-signed certificate a
/// browser would then refuse the page for good instead of asking; a proxy
/// with a public certificate may add it. No `X-Frame-Options`: it cannot
/// name an origin, which the frame's setting does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Security<'a> {
    /// CSP's `frame-ancestors`, valid as the setting is checked.
    pub frame_ancestors: &'a str,
    /// How long a browser may keep the response.
    pub cache: Cache,
}

/// How long a browser may keep a response: its `Cache-Control`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Cache {
    /// `no-store`: what the root answers, and the page's own entry.
    NoStore,
    /// A year, never asked again: a file whose name holds a hash of its
    /// bytes, so that other bytes come under another name
    /// (`crate::admin::page`).
    Immutable,
}

impl Cache {
    /// Its `Cache-Control` value.
    pub const fn value(self) -> &'static str {
        match self {
            Cache::NoStore => "no-store",
            Cache::Immutable => "public, max-age=31536000, immutable",
        }
    }
}

impl Display for Security<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Content-Security-Policy: default-src 'self'; style-src 'self' 'unsafe-inline'; base-uri 'none'; \
             form-action 'self'; frame-ancestors {}\r\n\
             X-Content-Type-Options: nosniff\r\n\
             Referrer-Policy: no-referrer\r\n\
             Cache-Control: {}\r\n",
            self.frame_ancestors,
            self.cache.value()
        )
    }
}

/// Write a plain HTTP request's whole answer into `out`: a 301 to HTTPS
/// ([`redirect`]), closing the connection.
pub fn write_redirect(out: &mut impl Write, location: &Redirect<'_>) -> fmt::Result {
    write!(
        out,
        "HTTP/1.1 301 Moved Permanently\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\
         Cache-Control: no-store\r\n\r\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(text: &str) -> Head<'_> {
        Head::parse(text.as_bytes()).unwrap()
    }

    #[test]
    fn a_head_ends_at_its_blank_line() {
        assert_eq!(end_of_head(b"GET / HTTP/1.1\r\nHost: a\r\n"), None);
        assert_eq!(end_of_head(b"GET / HTTP/1.1\r\n\r\nbody"), Some(18));
    }

    #[test]
    fn a_head_gives_its_method_target_and_host() {
        let h = head("GET /zones?x=1 HTTP/1.1\r\nUser-Agent: t\r\nhOsT:  heatbus.local:80 \r\n\r\n");
        assert_eq!((h.method, h.target, h.host, h.close), ("GET", "/zones?x=1", Some("heatbus.local:80"), false));
        assert_eq!(head("GET / HTTP/1.0\r\n\r\n").host, None);
        assert_eq!(Head::parse(b"GET /\r\n\r\n"), None, "HTTP/0.9");
        assert_eq!(Head::parse(b"\x16\x03\x01\x00\xa5"), None, "a TLS hello on port 80");
        assert_eq!(Head::parse(b"GET / SPDY/3\r\n\r\n"), None);
    }

    #[test]
    fn a_head_gives_what_the_login_and_the_feed_need() {
        let h = head(
            "GET /feed HTTP/1.1\r\nHost: heatbus\r\nOrigin: https://heatbus\r\nX-Forwarded-Host: a.example, b\r\n\
             Cookie: x=1; __Host-heatbus=t\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\n\
             Sec-WebSocket-Key: k==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        );
        assert_eq!(h.origin, Some("https://heatbus"));
        assert_eq!(h.forwarded_host, Some("a.example"));
        assert_eq!(h.cookie, Some("x=1; __Host-heatbus=t"));
        assert!(h.websocket && !h.close);
        assert_eq!((h.websocket_key, h.websocket_version), (Some("k=="), Some("13")));
        assert!(!head("GET / HTTP/1.1\r\nUpgrade: websocket\r\n\r\n").websocket, "no Connection: Upgrade");
        assert_eq!(head("POST /login HTTP/1.1\r\nContent-Length: 17\r\n\r\n").content_length, 17);
        assert_eq!(head("POST /login HTTP/1.1\r\n\r\n").content_length, 0);
    }

    #[test]
    fn a_body_of_a_length_that_cannot_be_told_is_refused() {
        assert_eq!(Head::parse(b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n"), None);
        assert_eq!(Head::parse(b"POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n"), None);
        assert_eq!(Head::parse(b"POST / HTTP/1.1\r\nContent-Length: +1\r\n\r\n"), None);
        assert_eq!(Head::parse(b"POST / HTTP/1.1\r\nContent-Length: 99999999999999999999999\r\n\r\n"), None);
    }

    #[test]
    fn a_client_may_ask_for_the_connection_to_end_with_the_response() {
        assert!(!head("GET / HTTP/1.1\r\nHost: heatbus\r\n\r\n").close);
        assert!(!head("GET / HTTP/1.1\r\nConnection: keep-alive\r\n\r\n").close);
        assert!(head("GET / HTTP/1.1\r\nconnection: Close\r\nHost: heatbus\r\n\r\n").close);
        assert!(head("GET / HTTP/1.1\r\nConnection: TE, close\r\n\r\n").close);
        assert!(head("GET / HTTP/1.0\r\n\r\n").close, "HTTP/1.0 ends each");
    }

    #[test]
    fn plain_http_goes_to_the_same_host_and_path_over_https() {
        let to = |text: &'static str| redirect(&head(text), "10.0.0.7").to_string();
        assert_eq!(to("GET /zones?x=1 HTTP/1.1\r\nHost: heatbus.local:80\r\n\r\n"), "https://heatbus.local/zones?x=1");
        assert_eq!(to("GET / HTTP/1.1\r\nHost: 10.0.0.7\r\n\r\n"), "https://10.0.0.7/");
        assert_eq!(to("GET / HTTP/1.1\r\nHost: [fe80::1]:80\r\n\r\n"), "https://[fe80::1]/");
        assert_eq!(to("GET / HTTP/1.0\r\n\r\n"), "https://10.0.0.7/", "no host: the board's address");
    }

    #[test]
    fn a_redirect_cannot_be_turned_into_another_header_or_site() {
        let to = |text: &'static str| redirect(&head(text), "10.0.0.7").to_string();
        assert_eq!(to("GET / HTTP/1.1\r\nHost: evil.example/x\r\n\r\n"), "https://10.0.0.7/");
        assert_eq!(to("GET / HTTP/1.1\r\nHost: a@evil.example\r\n\r\n"), "https://10.0.0.7/");
        assert_eq!(to("GET //evil.example/ HTTP/1.1\r\nHost: heatbus\r\n\r\n"), "https://heatbus/");
        assert_eq!(to("GET http://evil.example/ HTTP/1.1\r\nHost: heatbus\r\n\r\n"), "https://heatbus/");
        assert_eq!(to("GET /a\u{7f}b HTTP/1.1\r\nHost: heatbus\r\n\r\n"), "https://heatbus/");
    }

    #[test]
    fn the_redirect_is_a_whole_response() {
        let mut out = String::new();
        write_redirect(&mut out, &redirect(&head("GET /x HTTP/1.1\r\nHost: heatbus\r\n\r\n"), "")).unwrap();
        assert!(out.starts_with("HTTP/1.1 301 Moved Permanently\r\nLocation: https://heatbus/x\r\n"), "{out}");
        assert!(out.ends_with("\r\n\r\n"));
    }

    #[test]
    fn every_response_says_who_may_frame_it_and_keeps_nothing() {
        let headers = Security { frame_ancestors: "'self' https://ha.example.com", cache: Cache::NoStore }.to_string();
        assert!(headers.contains("frame-ancestors 'self' https://ha.example.com\r\n"), "{headers}");
        assert!(headers.contains("Cache-Control: no-store\r\n"));
        assert!(!headers.contains("Strict-Transport-Security"), "a self-signed certificate must stay accepted");
        assert!(headers.lines().all(|l| l.contains(": ")), "{headers}");
    }
}
