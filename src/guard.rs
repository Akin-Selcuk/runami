//! Keeps the client features (starting mpv, contacting devices) to the PC runami runs on.
//!
//! The server listens on every interface and has no login, so these routes check three
//! things: the connection comes from this machine, the page was opened under a loopback
//! name (which stops DNS rebinding), and no other website sent the request (CSRF).

use std::net::{IpAddr, SocketAddr};

use axum::{
    extract::{ConnectInfo, Request},
    http::{header, HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{Html, IntoResponse, Response},
};
use tracing::warn;

use crate::{api, pages};

/// True for a host name that can only mean this machine, with or without a port.
fn is_loopback_host(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((name, port)) if port.is_empty() || port.starts_with(':') => name,
            _ => return false,
        },
        None => host.split_once(':').map_or(host, |(name, _port)| name),
    };
    name.eq_ignore_ascii_case("localhost")
        || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// The value of a header that may appear at most once. `Err` when it can't be trusted.
fn single_header(
    headers: &HeaderMap,
    name: impl header::AsHeaderName,
) -> Result<Option<&str>, ()> {
    let mut values = headers.get_all(name).iter();
    match (values.next(), values.next()) {
        (None, _) => Ok(None),
        (Some(value), None) => value.to_str().map(Some).map_err(|_| ()),
        _ => Err(()),
    }
}

/// Whether the web UI was opened on this PC, as opposed to another device on the network.
pub fn is_this_pc(client: SocketAddr, headers: &HeaderMap) -> bool {
    // A reverse proxy on this machine connects from loopback on behalf of others.
    let proxied = headers.contains_key("x-forwarded-for") || headers.contains_key("forwarded");
    let host = single_header(headers, header::HOST);
    client.ip().to_canonical().is_loopback()
        && !proxied
        && matches!(host, Ok(Some(host)) if is_loopback_host(host))
}

/// Whether a request may use the client features.
fn is_allowed(client: SocketAddr, headers: &HeaderMap) -> bool {
    if !is_this_pc(client, headers) {
        return false;
    }

    let same_origin = match single_header(headers, header::ORIGIN) {
        Ok(None) => true,
        Ok(Some(origin)) => matches!(
            (origin.strip_prefix("http://"), single_header(headers, header::HOST)),
            (Some(origin), Ok(Some(host))) if origin.eq_ignore_ascii_case(host)
        ),
        Err(()) => false,
    };
    // "none" means the user typed the address or opened a bookmark.
    let same_site = matches!(
        single_header(headers, "sec-fetch-site"),
        Ok(None | Some("same-origin" | "none"))
    );
    same_origin && same_site
}

pub async fn this_pc_only(
    ConnectInfo(client): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    if is_allowed(client, request.headers()) {
        return next.run(request).await;
    }

    warn!("Rejected {} {} from {}", request.method(), request.uri().path(), client.ip());
    let text = "This only works in a browser on the PC that runs Runami, opened through localhost.";
    if request.method() == Method::GET {
        let page = pages::message("Not available here", text, "/", "Back to Library");
        (StatusCode::FORBIDDEN, Html(page)).into_response()
    } else {
        api::error(StatusCode::FORBIDDEN, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: &str = "127.0.0.1:50000";

    fn allowed(client: &str, headers: &[(&'static str, &str)]) -> bool {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.append(*name, value.parse().unwrap());
        }
        is_allowed(client.parse().unwrap(), &map)
    }

    #[test]
    fn only_loopback_clients_are_allowed() {
        let host = [("host", "localhost:8080")];
        assert!(allowed(LOCAL, &host));
        assert!(allowed("[::1]:50000", &host));
        assert!(allowed("[::ffff:127.0.0.1]:50000", &host));
        assert!(!allowed("192.168.1.20:50000", &host));
        assert!(!allowed(LOCAL, &[host[0], ("x-forwarded-for", "192.168.1.20")]));
    }

    #[test]
    fn host_must_be_a_loopback_name() {
        for host in ["localhost", "LOCALHOST:8080", "127.0.0.1:8080", "[::1]:8080"] {
            assert!(allowed(LOCAL, &[("host", host)]), "{host}");
        }
        for host in [
            "192.168.1.7:8080",
            "evil.example",
            "localhost.evil.example:8080",
            "127.0.0.1.evil.example",
            "[::1].evil.example",
            "0.0.0.0:8080",
            "",
        ] {
            assert!(!allowed(LOCAL, &[("host", host)]), "{host}");
        }
        assert!(!allowed(LOCAL, &[]));
        assert!(!allowed(LOCAL, &[("host", "localhost"), ("host", "evil.example")]));
    }

    #[test]
    fn other_origins_are_rejected() {
        let host = ("host", "localhost:8080");
        assert!(allowed(LOCAL, &[host, ("origin", "http://localhost:8080")]));
        for origin in [
            "null",
            "http://evil.example",
            "http://localhost:3000",
            "http://127.0.0.1:8080",
            "https://localhost:8080",
        ] {
            assert!(!allowed(LOCAL, &[host, ("origin", origin)]), "{origin}");
        }

        for (site, expected) in [
            ("same-origin", true),
            ("none", true),
            ("same-site", false),
            ("cross-site", false),
        ] {
            assert_eq!(allowed(LOCAL, &[host, ("sec-fetch-site", site)]), expected, "{site}");
        }
    }
}
