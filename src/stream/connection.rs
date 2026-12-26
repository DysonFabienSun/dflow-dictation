use crate::{codex, config::ProxySettings, locale::Locale};
use reqwest::Url;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};
use std::{
    io::{self, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::{Arc, LazyLock, mpsc},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Error, HandshakeError, WebSocket,
    client::IntoClientRequest,
    http::header::{HeaderValue, ORIGIN, SEC_WEBSOCKET_PROTOCOL, USER_AGENT},
    stream::MaybeTlsStream,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
static TLS: LazyLock<Arc<ClientConfig>> = LazyLock::new(|| {
    Arc::new(
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("default TLS versions")
            .with_root_certificates(RootCertStore::from_iter(
                webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
            ))
            .with_no_client_auth(),
    )
});

#[derive(Debug)]
pub(super) enum ConnectError {
    Http(u16),
    Network(&'static str),
}

impl ConnectError {
    pub(super) fn message(&self, proxy: &ProxySettings, locale: Locale) -> String {
        match self {
            Self::Http(status) => codex::http_error(*status, locale),
            Self::Network(_) => codex::connection_error(proxy.enabled, locale).into(),
        }
    }
}

/// Describes a socket error for the log without quoting any of its contents.
pub(super) fn cause(error: &Error) -> &'static str {
    match error {
        Error::Io(error) => io_cause(error),
        Error::ConnectionClosed | Error::AlreadyClosed => "connection closed",
        Error::Tls(_) => "TLS error",
        Error::Protocol(tungstenite::error::ProtocolError::ResetWithoutClosingHandshake) => {
            "connection reset"
        }
        Error::Protocol(_) => "protocol error",
        _ => "WebSocket error",
    }
}

fn io_cause(error: &io::Error) -> &'static str {
    use io::ErrorKind::*;
    match error.kind() {
        TimedOut | WouldBlock => "timed out",
        ConnectionRefused => "connection refused",
        ConnectionReset | ConnectionAborted | BrokenPipe => "connection reset",
        UnexpectedEof => "connection closed early",
        HostUnreachable | NetworkUnreachable | NetworkDown => "network unreachable",
        InvalidData => "unexpected proxy or TLS response",
        _ => "network error",
    }
}

pub(super) type Socket = WebSocket<MaybeTlsStream<Tunnel>>;

pub(super) fn connect(
    endpoint: &str,
    proxy: &ProxySettings,
    token: &str,
) -> Result<Socket, ConnectError> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let invalid = || ConnectError::Network("invalid request");
    let url = Url::parse(endpoint).map_err(|_| invalid())?;
    let host = url.host_str().ok_or_else(invalid)?;
    let port = url.port_or_known_default().ok_or_else(invalid)?;
    let mut request = endpoint.into_client_request().map_err(|_| invalid())?;
    let mut protocols = HeaderValue::from_str(&format!("chatgpt-dictation, openai-bearer.{token}"))
        .map_err(|_| invalid())?;
    protocols.set_sensitive(true);
    request
        .headers_mut()
        .insert(SEC_WEBSOCKET_PROTOCOL, protocols);
    request
        .headers_mut()
        .insert(ORIGIN, HeaderValue::from_static("https://chatgpt.com"));
    request.headers_mut().insert(
        USER_AGENT,
        HeaderValue::from_static(concat!("DFlow/", env!("CARGO_PKG_VERSION"))),
    );
    let tunnel = tunnel(proxy, host, port, deadline)
        .map_err(|error| ConnectError::Network(io_cause(&error)))?;
    let (mut socket, _) = tungstenite::client_tls_with_config(
        request,
        tunnel,
        None,
        Some(tungstenite::Connector::Rustls(TLS.clone())),
    )
    .map_err(|error| match error {
        HandshakeError::Failure(Error::Http(response)) => {
            ConnectError::Http(response.status().as_u16())
        }
        HandshakeError::Failure(error) => ConnectError::Network(cause(&error)),
        HandshakeError::Interrupted(_) => ConnectError::Network("handshake interrupted"),
    })?;
    let tunnel = match socket.get_mut() {
        MaybeTlsStream::Plain(tunnel) => tunnel,
        MaybeTlsStream::Rustls(tls) => &mut tls.sock,
        _ => return Err(invalid()),
    };
    tunnel.tcp().deadline = None;
    Ok(socket)
}

pub(super) enum Tunnel {
    Plain(TimedTcp),
    Tls(Box<StreamOwned<ClientConnection, TimedTcp>>),
}

impl Tunnel {
    fn tcp(&mut self) -> &mut TimedTcp {
        match self {
            Self::Plain(tcp) => tcp,
            Self::Tls(tls) => &mut tls.sock,
        }
    }
}

impl Read for Tunnel {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(tcp) => tcp.read(buffer),
            Self::Tls(tls) => tls.read(buffer),
        }
    }
}

impl Write for Tunnel {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(tcp) => tcp.write(buffer),
            Self::Tls(tls) => tls.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(tcp) => tcp.flush(),
            Self::Tls(tls) => tls.flush(),
        }
    }
}

pub(super) struct TimedTcp {
    stream: TcpStream,
    deadline: Option<Instant>,
}

impl Read for TimedTcp {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let timeout = self
            .deadline
            .map_or(Ok(Duration::from_millis(25)), remaining)?;
        self.stream.set_read_timeout(Some(timeout))?;
        self.stream.read(buffer)
    }
}

impl Write for TimedTcp {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let timeout = self
            .deadline
            .map_or(Ok(Duration::from_secs(3)), remaining)?;
        self.stream.set_write_timeout(Some(timeout))?;
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|time| !time.is_zero())
        .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))
}

fn dial(host: &str, port: u16, deadline: Instant) -> io::Result<TimedTcp> {
    let host = host.trim_matches(['[', ']']).to_owned();
    let (send, result) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let addresses = (host.as_str(), port)
            .to_socket_addrs()
            .map(|list| list.collect::<Vec<_>>());
        let _ = send.send(addresses);
    });
    let addresses = result
        .recv_timeout(remaining(deadline)?)
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    let mut last = io::Error::from(io::ErrorKind::AddrNotAvailable);
    for address in addresses {
        match TcpStream::connect_timeout(&address, remaining(deadline)?) {
            Ok(stream) => {
                stream.set_nodelay(true)?;
                return Ok(TimedTcp {
                    stream,
                    deadline: Some(deadline),
                });
            }
            Err(error) => last = error,
        }
    }
    Err(last)
}

fn tunnel(proxy: &ProxySettings, host: &str, port: u16, deadline: Instant) -> io::Result<Tunnel> {
    if !proxy.enabled {
        return dial(host, port, deadline).map(Tunnel::Plain);
    }
    let proxy_host = proxy.url.host_str().ok_or_else(invalid_response)?;
    let proxy_port = proxy.url.port_or_known_default().unwrap_or(1080);
    let tcp = dial(proxy_host, proxy_port, deadline)?;
    match proxy.url.scheme() {
        "http" => {
            let mut stream = Tunnel::Plain(tcp);
            http_connect(&mut stream, host, port)?;
            Ok(stream)
        }
        "https" => {
            let server_name = ServerName::try_from(proxy_host.trim_matches(['[', ']']).to_owned())
                .map_err(|_| invalid_response())?;
            let connection =
                ClientConnection::new(TLS.clone(), server_name).map_err(io::Error::other)?;
            let mut stream = Tunnel::Tls(Box::new(StreamOwned::new(connection, tcp)));
            http_connect(&mut stream, host, port)?;
            Ok(stream)
        }
        "socks5" => {
            let mut stream = Tunnel::Plain(tcp);
            socks_connect(&mut stream, host, port)?;
            Ok(stream)
        }
        _ => Err(invalid_response()),
    }
}

fn invalid_response() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn http_connect(stream: &mut Tunnel, host: &str, port: u16) -> io::Result<()> {
    write!(
        stream,
        "CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n"
    )?;
    stream.flush()?;
    let mut header = Vec::new();
    for _ in 0..16_384 {
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            let mut fields = std::str::from_utf8(&header)
                .map_err(|_| invalid_response())?
                .lines()
                .next()
                .unwrap_or_default()
                .split_ascii_whitespace();
            if matches!(fields.next(), Some("HTTP/1.0" | "HTTP/1.1"))
                && fields
                    .next()
                    .and_then(|status| status.parse::<u16>().ok())
                    .is_some_and(|status| (200..300).contains(&status))
            {
                return Ok(());
            }
            break;
        }
    }
    Err(invalid_response())
}

fn socks_connect(stream: &mut Tunnel, host: &str, port: u16) -> io::Result<()> {
    stream.write_all(&[5, 1, 0])?;
    let mut method = [0; 2];
    stream.read_exact(&mut method)?;
    if method != [5, 0] {
        return Err(invalid_response());
    }
    let len = u8::try_from(host.len()).map_err(|_| invalid_response())?;
    let mut request = vec![5, 1, 0, 3, len];
    request.extend(host.as_bytes());
    request.extend(port.to_be_bytes());
    stream.write_all(&request)?;
    let mut reply = [0; 4];
    stream.read_exact(&mut reply)?;
    let address_len = match reply {
        [5, 0, 0, 1] => 4,
        [5, 0, 0, 4] => 16,
        [5, 0, 0, 3] => {
            let mut size = [0];
            stream.read_exact(&mut size)?;
            usize::from(size[0])
        }
        _ => return Err(invalid_response()),
    };
    stream.read_exact(&mut [0; 257][..address_len + 2])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Shutdown, TcpListener};
    use tungstenite::{
        Message, accept_hdr,
        handshake::server::{Request, Response},
    };

    const TOKEN: &str = "test-token-must-stay-private";

    #[test]
    fn both_proxies_relay_the_authenticated_handshake() {
        for scheme in ["http", "socks5"] {
            let service = TcpListener::bind("127.0.0.1:0").unwrap();
            let target = service.local_addr().unwrap();
            let server = thread::spawn(move || {
                let (tcp, _) = service.accept().unwrap();
                let mut socket = accept_hdr(tcp, |req: &Request, mut reply: Response| {
                    assert_eq!(req.uri().path_and_query().unwrap().as_str(), "/");
                    assert!(req.headers().get("chatgpt-account-id").is_none());
                    assert_eq!(req.headers()[ORIGIN], "https://chatgpt.com");
                    assert_eq!(
                        req.headers()[USER_AGENT],
                        concat!("DFlow/", env!("CARGO_PKG_VERSION"))
                    );
                    assert!(
                        req.headers()[SEC_WEBSOCKET_PROTOCOL].as_bytes()
                            == format!("chatgpt-dictation, openai-bearer.{TOKEN}").as_bytes()
                    );
                    reply.headers_mut().insert(
                        SEC_WEBSOCKET_PROTOCOL,
                        HeaderValue::from_static("chatgpt-dictation"),
                    );
                    Ok(reply)
                })
                .unwrap();
                assert_eq!(
                    socket.read().unwrap().into_text().unwrap(),
                    super::super::start("id", 1).to_string()
                );
                socket
                    .send(Message::Text(r#"{"type":"session.started"}"#.into()))
                    .unwrap();
            });
            let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
            let settings = ProxySettings {
                url: Url::parse(&format!("{scheme}://{}", proxy.local_addr().unwrap())).unwrap(),
                enabled: true,
            };
            let relay = thread::spawn(move || {
                let (mut client, _) = proxy.accept().unwrap();
                if scheme == "http" {
                    let mut header = Vec::new();
                    while !header.ends_with(b"\r\n\r\n") {
                        let mut byte = [0];
                        client.read_exact(&mut byte).unwrap();
                        header.push(byte[0]);
                    }
                    assert!(
                        header.starts_with(format!("CONNECT {target} HTTP/1.1\r\n").as_bytes())
                    );
                    client
                        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        .unwrap();
                } else {
                    let mut greeting = [0; 3];
                    client.read_exact(&mut greeting).unwrap();
                    assert_eq!(greeting, [5, 1, 0]);
                    client.write_all(&[5, 0]).unwrap();
                    let mut prefix = [0; 5];
                    client.read_exact(&mut prefix).unwrap();
                    assert_eq!(prefix, [5, 1, 0, 3, 9]);
                    let mut address = [0; 11];
                    client.read_exact(&mut address).unwrap();
                    assert_eq!(&address[..9], b"127.0.0.1");
                    assert_eq!(&address[9..], &target.port().to_be_bytes());
                    client.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).unwrap();
                }
                let mut upstream = TcpStream::connect(target).unwrap();
                let mut client_read = client.try_clone().unwrap();
                let mut upstream_write = upstream.try_clone().unwrap();
                let relay = thread::spawn(move || {
                    let _ = io::copy(&mut client_read, &mut upstream_write);
                    let _ = upstream_write.shutdown(Shutdown::Write);
                });
                let _ = io::copy(&mut upstream, &mut client);
                let _ = client.shutdown(Shutdown::Write);
                relay.join().unwrap();
            });
            let mut socket = connect(&format!("ws://{target}"), &settings, TOKEN).unwrap();
            socket
                .send(Message::Text(
                    super::super::start("id", 1).to_string().into(),
                ))
                .unwrap();
            let event = loop {
                match socket.read() {
                    Ok(message) => break message.into_text().unwrap(),
                    Err(Error::Io(error))
                        if error.kind() == io::ErrorKind::TimedOut
                            || error.kind() == io::ErrorKind::WouldBlock =>
                    {
                        continue;
                    }
                    Err(error) => panic!("fixture did not send session.started: {error}"),
                }
            };
            assert!(matches!(
                serde_json::from_str(&event).unwrap(),
                super::super::Event::Started
            ));
            drop(socket);
            server.join().unwrap();
            relay.join().unwrap();
        }
    }

    #[test]
    fn handshake_401_uses_a_static_message_and_discards_the_response_body() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("ws://{}", server.local_addr().unwrap());
        let fixture = thread::spawn(move || {
            let (tcp, _) = server.accept().unwrap();
            let _ = accept_hdr(tcp, |_: &Request, _: Response| {
                Err(tungstenite::http::Response::builder()
                    .status(401)
                    .body(Some(TOKEN.to_owned()))
                    .unwrap())
            });
        });
        let proxy = ProxySettings::default();
        let Err(error) = connect(&endpoint, &proxy, TOKEN) else {
            panic!("expected handshake rejection");
        };
        let message = error.message(&proxy, Locale::English);
        assert!(message.contains("Run codex login"));
        assert!(!message.contains(TOKEN));
        assert!(!format!("{error:?}").contains(TOKEN));
        fixture.join().unwrap();
    }
}
