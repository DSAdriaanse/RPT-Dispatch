// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! One port for both: a browser that arrives over plain HTTP is sent to HTTPS.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::time::Duration;

use axum_server::accept::Accept;
use axum_server::tls_rustls::RustlsAcceptor;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The first byte of a TLS connection.
const HANDSHAKE: u8 = 0x16;
const PATIENCE: Duration = Duration::from_secs(10);
const LARGEST_REQUEST: usize = 8192;

/// A listener that serves TLS, and redirects plain HTTP to it.
#[derive(Clone)]
pub struct HttpsOnly(pub RustlsAcceptor);

impl<S: Send + 'static> Accept<TcpStream, S> for HttpsOnly
where
    RustlsAcceptor: Accept<TcpStream, S> + Clone + Send + 'static,
    <RustlsAcceptor as Accept<TcpStream, S>>::Future: Send,
{
    type Stream = <RustlsAcceptor as Accept<TcpStream, S>>::Stream;
    type Service = <RustlsAcceptor as Accept<TcpStream, S>>::Service;
    type Future = Pin<Box<dyn Future<Output = io::Result<(Self::Stream, Self::Service)>> + Send>>;

    fn accept(&self, mut stream: TcpStream, service: S) -> Self::Future {
        let tls = self.0.clone();
        Box::pin(async move {
            let mut first = [0u8; 1];
            tokio::time::timeout(PATIENCE, stream.peek(&mut first)).await??;
            if first[0] == HANDSHAKE {
                return tls.accept(stream, service).await;
            }
            tokio::time::timeout(PATIENCE, redirect(&mut stream)).await??;
            Err(io::Error::other("plain HTTP, redirected"))
        })
    }
}

/// Answer a plain HTTP request with where to go instead.
async fn redirect(stream: &mut TcpStream) -> io::Result<()> {
    let mut request = Vec::new();
    let mut part = [0u8; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < LARGEST_REQUEST {
        let n = stream.read(&mut part).await?;
        if n == 0 {
            break;
        }
        request.extend_from_slice(&part[..n]);
    }
    let answer = match location(&String::from_utf8_lossy(&request)) {
        Some(to) => format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: {to}\r\n"),
        None => "HTTP/1.1 400 Bad Request\r\n".to_string(),
    };
    stream.write_all(format!("{answer}Content-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await?;
    stream.shutdown().await
}

/// The same address over HTTPS, if the request names a sensible one.
fn location(request: &str) -> Option<String> {
    let mut lines = request.split("\r\n");
    let path = lines.next()?.split(' ').nth(1)?;
    let host = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("host"))
        .map(|(_, value)| value.trim())?;
    // Nothing that could end the header or point somewhere else.
    let sound_host = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:[]".contains(c));
    let sound_path = path.starts_with('/') && path.chars().all(|c| c.is_ascii_graphic());
    (sound_host && sound_path).then(|| format!("https://{host}{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_the_browser_to_https() {
        let request = "GET /a?b=1 HTTP/1.1\r\nhost: 127.0.0.1:8073\r\n\r\n";
        assert_eq!(location(request).as_deref(), Some("https://127.0.0.1:8073/a?b=1"));
        assert_eq!(location("GET / HTTP/1.1\r\nHost: evil/@x\r\n\r\n"), None);
        assert_eq!(location("GET / HTTP/1.1\r\n\r\n"), None);
    }
}
