//! Reaching the server through a Remote Desktop Gateway: [MS-TSGU] over a WebSocket in HTTPS.
//!
//! The gateway is dialled straight, never through an SSH tunnel. Its certificate is judged by
//! [`CertificatePolicy`] as an RDP server's is, whether or not the system trusts it, before any
//! request, so before any login, is sent. The login is NTLM or Basic, as [`auth`] says.
//!
//! Once the gateway opens the channel, a task carries bytes between it and the
//! [`GatewayStream`], which reads and writes as a socket to the server would, so the RDP
//! handshake, with its own TLS and certificate check, runs over it unchanged.
//!
//! [MS-TSGU]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-tsgu/

use std::fmt;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use ring::rand::{SecureRandom as _, SystemRandom};
use tokio::io::{
    AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, DuplexStream, ReadBuf, ReadHalf,
    WriteHalf,
};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;

use crate::{CertificatePolicy, RdpError, tls};

mod auth;
mod http;
mod tsgu;
mod websocket;

use websocket::Event;

/// The most of the session's bytes put in one data packet, well under what one can carry.
const CHUNK: usize = 16 * 1024;
const _: () = assert!(CHUNK <= tsgu::MAX_DATA);

/// How much the stream holds each way before the side writing waits.
const BUFFERED: usize = 64 * 1024;

/// How often the channel is kept alive while idle, as Windows' client does.
const KEEPALIVE: Duration = Duration::from_secs(15 * 60);

/// The most requests one login takes: NTLM's three, and one more for a connection to redial.
const MAX_REQUESTS: usize = 5;

type Tls = TlsStream<TcpStream>;

/// A gateway to reach the server through, and how to log in to it.
///
/// The `Debug` output never includes the password.
pub struct GatewayConfig {
    pub host: String,
    pub port: u16,
    /// As `user`, `DOMAIN\user` or `user@domain`.
    pub username: String,
    pub password: String,
    /// The domain of a `username` that names none.
    pub domain: Option<String>,
    /// How to decide whether the gateway's certificate is acceptable.
    pub certificate: CertificatePolicy,
    /// The name this client gives the gateway.
    pub client_name: String,
    /// How long reaching it may take, not counting a certificate prompt's wait.
    pub connect_timeout: Duration,
}

impl fmt::Debug for GatewayConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GatewayConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("domain", &self.domain)
            .field("certificate", &self.certificate)
            .field("client_name", &self.client_name)
            .field("connect_timeout", &self.connect_timeout)
            .finish()
    }
}

impl GatewayConfig {
    /// The user name as the gateway is to see it, with the domain if it has none of its own.
    fn login_name(&self) -> String {
        let user = self.username.trim();
        match self.domain.as_deref().map(str::trim) {
            Some(domain) if !domain.is_empty() && !user.contains(['\\', '@']) => {
                format!("{domain}\\{user}")
            },
            _ => user.to_owned(),
        }
    }

    /// The host to dial and name in TLS, without the brackets an IPv6 address may be given in.
    fn bare_host(&self) -> &str {
        let host = self.host.trim();
        host.strip_prefix('[').and_then(|host| host.strip_suffix(']')).unwrap_or(host)
    }

    /// The host as HTTP's `Host` header has it.
    fn host_header(&self) -> String {
        let host = self.bare_host();
        let host = if host.contains(':') { format!("[{host}]") } else { host.to_owned() };
        if self.port == 443 { host } else { format!("{host}:{}", self.port) }
    }
}

/// A byte stream to the server, carried by the gateway.
pub struct GatewayStream {
    stream: DuplexStream,
    carrier: JoinHandle<()>,
    certificate: [u8; 32],
}

impl GatewayStream {
    /// The SHA-256 of the gateway's certificate, as accepted: pinning it judges the next
    /// connection to the gateway the same way.
    pub fn certificate(&self) -> [u8; 32] {
        self.certificate
    }
}

impl Drop for GatewayStream {
    fn drop(&mut self) {
        self.carrier.abort();
    }
}

/// Open a channel through the gateway `config` names to `server`'s `port`.
pub async fn connect_gateway(
    config: &GatewayConfig,
    server: &str,
    port: u16,
) -> Result<GatewayStream, RdpError> {
    let (tls, der) = within(config, dial(config)).await?;
    let certificate = tls::fingerprint(&der);
    if !tls::accepts(&config.certificate, config.bare_host(), der).await {
        return Err(RdpError::CertificateRejected);
    }
    let channel = within(config, open(config, tls, certificate, server, port)).await?;
    Ok(channel.carry(certificate))
}

async fn within<T>(
    config: &GatewayConfig,
    step: impl Future<Output = Result<T, RdpError>>,
) -> Result<T, RdpError> {
    timeout(config.connect_timeout, step).await.map_err(|_| RdpError::Timeout)?
}

/// TCP and TLS to the gateway, with the certificate it proved, as DER.
async fn dial(config: &GatewayConfig) -> Result<(Tls, Vec<u8>), RdpError> {
    let tcp = TcpStream::connect((config.bare_host(), config.port)).await?;
    // Input events are small writes, each to go at once.
    tcp.set_nodelay(true)?;
    let (tls, der, _) = tls::handshake(tcp, config.bare_host()).await?;
    Ok((tls, der))
}

/// Log in, open the WebSocket and ask the gateway for the channel.
async fn open(
    config: &GatewayConfig,
    mut tls: Tls,
    certificate: [u8; 32],
    server: &str,
    port: u16,
) -> Result<Channel, RdpError> {
    let user = config.login_name();
    let mut login = auth::Login::new(&user, &config.password, config.bare_host());
    let connection_id = format!("{{{}}}", guid()?);
    let host = config.host_header();
    let mut cookies = http::Cookies::default();
    let mut authorization = None;
    let mut held = Vec::new();
    let mut fresh = true;
    for _ in 0..MAX_REQUESTS {
        let key = websocket_key()?;
        let request =
            http::upgrade_request(&host, &connection_id, &key, authorization.as_deref(), &cookies);
        tls.write_all(request.as_bytes()).await?;
        tls.flush().await?;
        let Some(response) = http::read_head(&mut tls, &mut held).await? else {
            // A connection kept from before may have been closed since.
            if fresh || login.needs_the_same_connection() {
                return Err(RdpError::Gateway("it closed the connection unanswered".to_owned()));
            }
            tls = redial(config, certificate).await?;
            (held, fresh) = (Vec::new(), true);
            continue;
        };
        cookies.take(&response);
        match response.status {
            101 => {
                if !response.lists("upgrade", "websocket") {
                    return Err(RdpError::Gateway("it switched to something else".to_owned()));
                }
                let accept = response.headers("sec-websocket-accept").next();
                if accept.is_some_and(|accept| accept != http::accept_key(&key)) {
                    return Err(RdpError::Gateway("it took the WebSocket wrongly".to_owned()));
                }
                return Channel::open(tls, &held, config, server, port).await;
            },
            401 => {
                let challenges: Vec<&str> = response.headers("www-authenticate").collect();
                authorization = Some(login.answer(&challenges)?);
                fresh = false;
                if !http::skip_body(&mut tls, &mut held, &response).await? {
                    if login.needs_the_same_connection() {
                        return Err(RdpError::Gateway(
                            "it closed the connection in the middle of NTLM".to_owned(),
                        ));
                    }
                    tls = redial(config, certificate).await?;
                    (held, fresh) = (Vec::new(), true);
                }
            },
            403 => return Err(RdpError::GatewayLogin),
            status => {
                return Err(RdpError::Gateway(format!("it answered {status} {}", response.reason)));
            },
        }
    }
    Err(RdpError::Gateway("it kept asking for the login".to_owned()))
}

/// The gateway again, to the certificate already accepted.
async fn redial(config: &GatewayConfig, certificate: [u8; 32]) -> Result<Tls, RdpError> {
    let (tls, der) = dial(config).await?;
    if tls::fingerprint(&der) != certificate {
        return Err(RdpError::CertificateRejected);
    }
    Ok(tls)
}

fn random<const N: usize>() -> Result<[u8; N], RdpError> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| RdpError::Gateway("no random numbers to be had".to_owned()))?;
    Ok(bytes)
}

/// A random GUID, as the gateway tells connections apart by.
fn guid() -> Result<String, RdpError> {
    let mut bytes = random::<16>()?;
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]))
}

fn websocket_key() -> Result<String, RdpError> {
    use base64::Engine as _;
    Ok(base64::engine::general_purpose::STANDARD.encode(random::<16>()?))
}

/// The WebSocket while the gateway's handshake runs on it.
struct Channel {
    tls: Tls,
    decoder: websocket::Decoder,
    inbox: tsgu::Inbox,
    packet: Vec<u8>,
    frame: Vec<u8>,
}

impl Channel {
    /// The gateway's handshake on the WebSocket, `held` its first bytes, up to a channel open
    /// to `server`'s `port`.
    async fn open(
        tls: Tls,
        held: &[u8],
        config: &GatewayConfig,
        server: &str,
        port: u16,
    ) -> Result<Self, RdpError> {
        let mut channel = Self {
            tls,
            decoder: websocket::Decoder::default(),
            inbox: tsgu::Inbox::default(),
            packet: Vec::new(),
            frame: Vec::new(),
        };
        channel.decoder.extend(held);

        tsgu::handshake_request(&mut channel.packet);
        let body = channel.exchange(tsgu::HANDSHAKE_RESPONSE, "the handshake").await?;
        tsgu::handshake_response(&body)?;

        tsgu::tunnel_create(&mut channel.packet);
        let body = channel.exchange(tsgu::TUNNEL_RESPONSE, "making the tunnel").await?;
        if let Some(consent) = tsgu::tunnel_response(&body)? {
            // Agreed to unasked, as there is nowhere to show it yet: the log keeps it.
            log::warn!("The RD Gateway {} asks consent to: {consent}", config.host);
        }

        tsgu::tunnel_auth(&config.client_name, &mut channel.packet);
        let body = channel.exchange(tsgu::TUNNEL_AUTH_RESPONSE, "authorizing the tunnel").await?;
        tsgu::tunnel_auth_response(&body)?;

        tsgu::channel_create(server, port, &mut channel.packet);
        let body = channel.exchange(tsgu::CHANNEL_RESPONSE, "opening the channel").await?;
        tsgu::channel_response(&body)?;
        Ok(channel)
    }

    /// Send the packet built and wait for the answer of kind `expected`, as its body.
    async fn exchange(&mut self, expected: u16, step: &str) -> Result<Vec<u8>, RdpError> {
        self.send(websocket::BINARY).await?;
        let mut buffer = vec![0; 4096];
        loop {
            match self.decoder.decode(self.inbox.bytes())? {
                Event::More => {},
                Event::Ping(payload) => {
                    self.packet = payload;
                    self.send(websocket::PONG).await?;
                    continue;
                },
                Event::Close => {
                    return Err(RdpError::Gateway(format!("it closed the WebSocket at {step}")));
                },
            }
            if let Some((kind, body)) = self.inbox.next()? {
                match kind {
                    tsgu::KEEPALIVE => {},
                    tsgu::SERVICE_MESSAGE => {
                        log::info!("The RD Gateway says: {}", tsgu::service_message(body));
                    },
                    kind => {
                        tsgu::expect(kind, expected, step)?;
                        return Ok(body.to_vec());
                    },
                }
                continue;
            }
            let read = self.tls.read(&mut buffer).await?;
            if read == 0 {
                return Err(RdpError::Gateway(format!("it closed the connection at {step}")));
            }
            self.decoder.extend(&buffer[..read]);
        }
    }

    /// Send what `packet` holds in one frame of `opcode`, emptying it.
    async fn send(&mut self, opcode: u8) -> Result<(), RdpError> {
        self.frame.clear();
        websocket::frame(opcode, &self.packet, &mut self.frame)?;
        self.packet.clear();
        self.tls.write_all(&self.frame).await?;
        self.tls.flush().await?;
        Ok(())
    }

    /// Carry the session's bytes over the channel from here on, in a task of their own.
    fn carry(self, certificate: [u8; 32]) -> GatewayStream {
        let Self { tls, decoder, inbox, .. } = self;
        let (stream, ours) = tokio::io::duplex(BUFFERED);
        let (session_reads, session_writes) = tokio::io::split(ours);
        let (gateway_reads, gateway_writes) = tokio::io::split(tls);
        let (answers_tx, answers) = mpsc::channel(4);
        let carrier = tokio::spawn(async move {
            let sending = send(session_reads, gateway_writes, answers);
            let receiving = receive(gateway_reads, decoder, inbox, session_writes, answers_tx);
            tokio::pin!(sending, receiving);
            let result = tokio::select! {
                result = &mut sending => result,
                // What the gateway's end calls for is sent before the connection goes.
                result = &mut receiving => result.and(sending.await),
            };
            if let Err(error) = result {
                log::warn!("The RD Gateway's channel failed: {error}");
            }
        });
        GatewayStream { stream, carrier, certificate }
    }
}

/// A frame to send the gateway: its opcode and payload.
type Answer = (u8, Vec<u8>);

/// The session's bytes to the gateway in data packets, with the answers [`receive`] has and a
/// keepalive while idle. Ends with the session's writing, or once `answers` is closed.
async fn send(
    mut session: ReadHalf<DuplexStream>,
    mut gateway: WriteHalf<Tls>,
    mut answers: mpsc::Receiver<Answer>,
) -> Result<(), RdpError> {
    let mut buffer = vec![0; CHUNK];
    let mut packet = Vec::with_capacity(CHUNK + 16);
    let mut frame = Vec::with_capacity(CHUNK + 32);
    let start = tokio::time::Instant::now() + KEEPALIVE;
    let mut keepalive = tokio::time::interval_at(start, KEEPALIVE);
    loop {
        packet.clear();
        let opcode = tokio::select! {
            read = session.read(&mut buffer) => match read? {
                0 => {
                    frame.clear();
                    websocket::frame(websocket::CLOSE, &1000u16.to_be_bytes(), &mut frame)?;
                    gateway.write_all(&frame).await?;
                    gateway.flush().await?;
                    return Ok(());
                },
                read => {
                    tsgu::data(&buffer[..read], &mut packet);
                    websocket::BINARY
                },
            },
            answer = answers.recv() => match answer {
                Some((opcode, payload)) => {
                    packet = payload;
                    opcode
                },
                None => return Ok(()),
            },
            _ = keepalive.tick() => {
                tsgu::keepalive(&mut packet);
                websocket::BINARY
            },
        };
        frame.clear();
        websocket::frame(opcode, &packet, &mut frame)?;
        gateway.write_all(&frame).await?;
        gateway.flush().await?;
        keepalive.reset();
    }
}

/// The gateway's data packets to the session, handing [`send`] what is to be answered. Ends
/// when the gateway closes the channel or the connection.
async fn receive(
    mut gateway: ReadHalf<Tls>,
    mut decoder: websocket::Decoder,
    mut inbox: tsgu::Inbox,
    mut session: WriteHalf<DuplexStream>,
    answers: mpsc::Sender<Answer>,
) -> Result<(), RdpError> {
    let mut buffer = vec![0; BUFFERED];
    loop {
        loop {
            let event = decoder.decode(inbox.bytes())?;
            while let Some((kind, body)) = inbox.next()? {
                match kind {
                    tsgu::DATA => {
                        if session.write_all(tsgu::data_of(body)?).await.is_err() {
                            // The session is gone, and with it the need for the channel.
                            return Ok(());
                        }
                    },
                    tsgu::KEEPALIVE => {},
                    tsgu::SERVICE_MESSAGE => {
                        log::info!("The RD Gateway says: {}", tsgu::service_message(body));
                    },
                    tsgu::REAUTH_MESSAGE => {
                        log::warn!("The RD Gateway asks to log in again, which rmx does not do");
                    },
                    tsgu::CLOSE_CHANNEL => {
                        log::info!("The RD Gateway closed the channel");
                        let mut packet = Vec::new();
                        tsgu::close_response(&mut packet);
                        let _ = answers.send((websocket::BINARY, packet)).await;
                        return Ok(());
                    },
                    tsgu::CLOSE_CHANNEL_RESPONSE => return Ok(()),
                    kind => log::debug!("The RD Gateway sent packet kind {kind:#x}, passed over"),
                }
            }
            match event {
                Event::More => break,
                Event::Ping(payload) => {
                    let _ = answers.send((websocket::PONG, payload)).await;
                },
                Event::Close => {
                    let _ = answers.send((websocket::CLOSE, Vec::new())).await;
                    return Ok(());
                },
            }
        }
        let read = gateway.read(&mut buffer).await?;
        if read == 0 {
            return Ok(());
        }
        decoder.extend(&buffer[..read]);
    }
}

impl AsyncRead for GatewayStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for GatewayStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests;
