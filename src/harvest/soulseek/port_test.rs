//! On-demand TCP test. The service observes the request's source address.
use std::net::{IpAddr, UdpSocket};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortResult {
    Reachable,
    Closed,
    TimedOut,
    Unavailable,
}

/// Identify the local route without sending any datagrams.
pub fn local_route() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("1.1.1.1:443").ok()?;
    Some(socket.local_addr().ok()?.ip())
}

fn parse_response(port: u16, html: &str) -> PortResult {
    let tags = regex::Regex::new(r"<[^>]*>").unwrap();
    let plain = tags.replace_all(html, " ");
    let text = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let prefix = format!("Port: {port}/tcp ");
    let Some((_, result)) = text.split_once(&prefix) else {
        return PortResult::Unavailable;
    };
    match result
        .split_whitespace()
        .next()
        .map(|word| word.trim_end_matches('.'))
    {
        Some("OPEN") => PortResult::Reachable,
        Some("CLOSED") => PortResult::Closed,
        _ => PortResult::Unavailable,
    }
}

pub async fn check(port: u16) -> PortResult {
    let Ok(client) = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()
    else {
        return PortResult::Unavailable;
    };
    let url = format!("https://www.slsknet.org/porttest.php?port={port}");
    match client.get(url).send().await {
        Ok(response) if response.status().is_success() => match response.text().await {
            Ok(html) => parse_response(port, &html),
            Err(e) if e.is_timeout() => PortResult::TimedOut,
            Err(_) => PortResult::Unavailable,
        },
        Err(e) if e.is_timeout() => PortResult::TimedOut,
        _ => PortResult::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soulseek_port_test_requires_a_matching_port_and_explicit_result() {
        assert_eq!(
            parse_response(2234, "IP: 192.0.2.1 Port: 2234/tcp CLOSED. Check router."),
            PortResult::Closed
        );
        assert_eq!(
            parse_response(2234, "Port: 2234/tcp <b>OPEN</b>"),
            PortResult::Reachable
        );
        assert_eq!(
            parse_response(2234, "Port: 2235/tcp OPEN"),
            PortResult::Unavailable
        );
        assert_eq!(
            parse_response(2234, "Service unavailable"),
            PortResult::Unavailable
        );
    }
}
