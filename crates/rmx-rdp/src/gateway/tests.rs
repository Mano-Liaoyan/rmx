//! A gateway on a local port that speaks just enough MS-TSGU over a WebSocket to open a channel,
//! then hands back what it is sent: the server's side of [MS-TSGU] 3.3, without the RDP server.
//!
//! [MS-TSGU]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-tsgu/

use std::convert::Infallible;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use http_body_util::Empty;
use hyper::body::Bytes;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sspi::{
    AuthIdentity, AuthIdentityBuffers, BufferType, CredentialUse, DataRepresentation, Ntlm,
    SecurityBuffer, SecurityStatus, ServerRequestFlags, Sspi as _, SspiImpl, Username,
};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use tokio_tungstenite::tungstenite::protocol::Role;

use super::*;
use crate::CertificatePrompt;

/// A self-signed certificate for `localhost` and its PKCS #8 key, made once per test run.
static IDENTITY: LazyLock<(Vec<u8>, Vec<u8>)> = LazyLock::new(|| {
    let key = rcgen::KeyPair::generate().unwrap();
    let params = rcgen::CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    let cert = params.self_signed(&key).unwrap();
    (cert.der().to_vec(), key.serialize_der())
});

const WAIT: Duration = Duration::from_secs(10);

/// `CORP\alice:secret`, as HTTP Basic sends it.
const BASIC_LOGIN: &str = "Basic Q09SUFxhbGljZTpzZWNyZXQ=";

fn pin() -> [u8; 32] {
    crate::tls::fingerprint(&IDENTITY.0)
}

fn acceptor() -> TlsAcceptor {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(IDENTITY.1.clone()));
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(IDENTITY.0.clone())], key)
        .unwrap();
    TlsAcceptor::from(Arc::new(config))
}

/// What the fake gateway was asked.
#[derive(Default)]
struct Seen {
    /// HTTP requests, which only come once TLS is up.
    requests: usize,
    /// The TCP connections they came on.
    connections: usize,
    /// The resource and port a channel was asked for.
    channel: Option<(String, u16)>,
}

/// How the fake gateway takes the login.
#[derive(Clone, Copy)]
enum Scheme {
    Basic,
    /// Basic, closing the connection after each refusal.
    BasicClosing,
    /// NTLM, offered with Negotiate before it as Windows' gateway offers them.
    Ntlm,
}

/// One connection's NTLM, between its legs.
type NtlmLeg = Option<(Box<Ntlm>, Option<AuthIdentityBuffers>)>;

struct FakeGateway {
    port: u16,
    seen: Arc<Mutex<Seen>>,
}

impl FakeGateway {
    /// A gateway that takes `CORP\alice` with `secret` over HTTP Basic, as some do.
    async fn start() -> Self {
        Self::taking(Scheme::Basic).await
    }

    async fn taking(scheme: Scheme) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let acceptor = acceptor();
        let shared = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else { return };
                let (acceptor, seen) = (acceptor.clone(), shared.clone());
                tokio::spawn(async move {
                    // A client that turns the certificate down ends here.
                    let Ok(tls) = acceptor.accept(tcp).await else { return };
                    seen.lock().unwrap().connections += 1;
                    let ntlm: Arc<Mutex<NtlmLeg>> = Arc::default();
                    let service = service_fn(move |request| {
                        answer(request, scheme, ntlm.clone(), seen.clone())
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(tls), service)
                        .with_upgrades()
                        .await;
                });
            }
        });
        Self { port, seen }
    }

    fn config(&self, password: &str, certificate: CertificatePolicy) -> GatewayConfig {
        GatewayConfig {
            host: "localhost".to_owned(),
            port: self.port,
            username: "alice".to_owned(),
            password: password.to_owned(),
            domain: Some("CORP".to_owned()),
            certificate,
            client_name: "rmx".to_owned(),
            connect_timeout: WAIT,
        }
    }

    fn requests(&self) -> usize {
        self.seen.lock().unwrap().requests
    }

    fn connections(&self) -> usize {
        self.seen.lock().unwrap().connections
    }

    fn channel(&self) -> Option<(String, u16)> {
        self.seen.lock().unwrap().channel.clone()
    }
}

/// Ask for the login, then take the WebSocket the right one asks for.
async fn answer(
    mut request: Request<hyper::body::Incoming>,
    scheme: Scheme,
    ntlm: Arc<Mutex<NtlmLeg>>,
    seen: Arc<Mutex<Seen>>,
) -> Result<Response<Empty<Bytes>>, Infallible> {
    seen.lock().unwrap().requests += 1;
    assert_eq!(request.method(), "RDG_OUT_DATA");
    assert_eq!(request.uri(), "/remoteDesktopGateway/");
    let login = request
        .headers()
        .get(hyper::header::AUTHORIZATION)
        .map(|value| value.to_str().unwrap().to_owned());
    let mut response = Response::new(Empty::new());
    let refusal = match scheme {
        Scheme::Basic | Scheme::BasicClosing if login.as_deref() == Some(BASIC_LOGIN) => None,
        Scheme::Basic | Scheme::BasicClosing => Some(vec!["Basic realm=\"gateway\"".to_owned()]),
        Scheme::Ntlm => match login.as_deref().and_then(|login| login.strip_prefix("NTLM ")) {
            None => Some(vec!["Negotiate".to_owned(), "NTLM".to_owned()]),
            Some(message) => {
                use base64::Engine as _;
                let message = base64::engine::general_purpose::STANDARD.decode(message).unwrap();
                match ntlm_leg(&mut ntlm.lock().unwrap(), message) {
                    Ok(None) => None,
                    Ok(Some(challenge)) => {
                        let challenge = base64::engine::general_purpose::STANDARD.encode(challenge);
                        Some(vec![format!("NTLM {challenge}")])
                    },
                    Err(()) => Some(vec!["Negotiate".to_owned(), "NTLM".to_owned()]),
                }
            },
        },
    };
    if let Some(challenges) = refusal {
        *response.status_mut() = StatusCode::UNAUTHORIZED;
        for challenge in challenges {
            let challenge = challenge.parse().unwrap();
            response.headers_mut().append(hyper::header::WWW_AUTHENTICATE, challenge);
        }
        if matches!(scheme, Scheme::BasicClosing) {
            response.headers_mut().insert(hyper::header::CONNECTION, "close".parse().unwrap());
        }
        return Ok(response);
    }
    let key = request.headers().get(hyper::header::SEC_WEBSOCKET_KEY).unwrap();
    let accept = super::http::accept_key(key.to_str().unwrap()).parse().unwrap();
    response.headers_mut().insert(hyper::header::SEC_WEBSOCKET_ACCEPT, accept);
    let upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        let upgraded = upgrade.await.unwrap();
        let socket =
            WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, None).await;
        tunnel(socket, seen).await;
    });
    *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    response.headers_mut().insert(hyper::header::CONNECTION, "Upgrade".parse().unwrap());
    response.headers_mut().insert(hyper::header::UPGRADE, "websocket".parse().unwrap());
    Ok(response)
}

/// The gateway's side of a leg of NTLM: its challenge to the client's negotiate message, or
/// `None` once the client's authenticate message proves the login.
fn ntlm_leg(leg: &mut NtlmLeg, message: Vec<u8>) -> Result<Option<Vec<u8>>, ()> {
    let (ntlm, credentials) = leg.get_or_insert_with(|| {
        let mut ntlm = Box::new(Ntlm::new());
        let identity = AuthIdentity {
            username: Username::parse("CORP\\alice").unwrap(),
            password: "secret".to_owned().into(),
        };
        let credentials = ntlm
            .acquire_credentials_handle()
            .with_credential_use(CredentialUse::Inbound)
            .with_auth_data(&identity)
            .execute(&mut *ntlm)
            .unwrap()
            .credentials_handle;
        (ntlm, credentials)
    });
    let mut input = [SecurityBuffer::new(message, BufferType::Token)];
    let mut output = [SecurityBuffer::new(Vec::new(), BufferType::Token)];
    let builder = ntlm
        .accept_security_context()
        .with_credentials_handle(credentials)
        .with_context_requirements(ServerRequestFlags::empty())
        .with_target_data_representation(DataRepresentation::Native)
        .with_input(&mut input)
        .with_output(&mut output);
    let result = SspiImpl::accept_security_context_impl(&mut **ntlm, builder)
        .and_then(|mut generator| generator.resolve_to_result())
        .map_err(|_| ())?;
    match result.status {
        SecurityStatus::ContinueNeeded => Ok(Some(std::mem::take(&mut output[0].buffer))),
        SecurityStatus::CompleteNeeded => {
            ntlm.complete_auth_token(&mut []).map(|_| None).map_err(|_| ())
        },
        _ => Err(()),
    }
}

/// An HTTP_PACKET_HEADER and its body.
fn packet(kind: u16, body: &[u8]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(8 + body.len());
    packet.extend(kind.to_le_bytes());
    packet.extend([0, 0]);
    packet.extend(u32::try_from(8 + body.len()).unwrap().to_le_bytes());
    packet.extend(body);
    packet
}

/// The gateway's side of the handshake, then data packets sent back as they come.
async fn tunnel<S>(mut socket: WebSocketStream<S>, seen: Arc<Mutex<Seen>>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    while let Some(Ok(message)) = socket.next().await {
        let Message::Binary(bytes) = message else { continue };
        let body = &bytes[8..];
        let reply = match u16::from_le_bytes([bytes[0], bytes[1]]) {
            // Handshake: no error, version 1.0, no extended authentication.
            0x01 => packet(0x02, &[0, 0, 0, 0, 1, 0, 0, 0, 0, 0]),
            // Tunnel: created, with no optional fields.
            0x04 => packet(0x05, &[0; 10]),
            // Tunnel authorization, then the channel: granted.
            0x06 => packet(0x07, &[0; 8]),
            0x08 => {
                let port = u16::from_le_bytes([body[2], body[3]]);
                let length = usize::from(u16::from_le_bytes([body[6], body[7]]));
                let name: Vec<u16> = body[8..8 + length]
                    .chunks(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .take_while(|&unit| unit != 0)
                    .collect();
                seen.lock().unwrap().channel = Some((String::from_utf16(&name).unwrap(), port));
                packet(0x09, &[0; 8])
            },
            0x0A => packet(0x0A, body),
            _ => continue,
        };
        if socket.send(Message::Binary(reply.into())).await.is_err() {
            return;
        }
    }
}

/// Answer every certificate prompt with `trust`, sending on what was asked.
fn judge(trust: bool) -> (CertificatePolicy, mpsc::UnboundedReceiver<([u8; 32], String)>) {
    let (prompts_tx, mut prompts) = mpsc::channel::<CertificatePrompt>(1);
    let (asked_tx, asked) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(prompt) = prompts.recv().await {
            let _ = asked_tx.send((prompt.sha256, prompt.server_name));
            let _ = prompt.answer.send(trust);
        }
    });
    (CertificatePolicy::Ask(prompts_tx), asked)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_stream_reaches_the_server_the_gateway_was_asked_for() {
    let gateway = FakeGateway::start().await;
    let config = gateway.config("secret", CertificatePolicy::Pinned(pin()));
    let mut stream =
        timeout(WAIT, connect_gateway(&config, "desktop.corp", 3390)).await.unwrap().unwrap();
    assert_eq!(gateway.channel(), Some(("desktop.corp".to_owned(), 3390)));

    // More than one gateway data packet holds, as a large PDU can be.
    let sent: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
    stream.write_all(&sent).await.unwrap();
    stream.flush().await.unwrap();
    let mut back = vec![0; sent.len()];
    timeout(WAIT, stream.read_exact(&mut back)).await.unwrap().unwrap();
    assert!(back == sent, "the bytes came back changed");
    assert_eq!(stream.certificate(), pin());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writes_past_what_a_data_packet_holds_go_in_several_both_ways_at_once() {
    let gateway = FakeGateway::start().await;
    let config = gateway.config("secret", CertificatePolicy::Pinned(pin()));
    let stream =
        timeout(WAIT, connect_gateway(&config, "desktop.corp", 3389)).await.unwrap().unwrap();
    let (mut reads, mut writes) = tokio::io::split(stream);

    // More than both a 16-bit packet length and the stream's buffers, written while it comes
    // back, as a socket would take it.
    let sent: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let writing = {
        let sent = sent.clone();
        tokio::spawn(async move {
            writes.write_all(&sent).await.unwrap();
            writes.flush().await.unwrap();
            writes
        })
    };
    let mut back = vec![0; sent.len()];
    timeout(WAIT, reads.read_exact(&mut back)).await.unwrap().unwrap();
    assert!(back == sent, "the bytes came back changed");
    drop(writing.await.unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gateway_that_hangs_up_after_asking_for_the_login_is_dialled_again_unasked() {
    let gateway = FakeGateway::taking(Scheme::BasicClosing).await;
    let (policy, mut asked) = judge(true);
    let config = gateway.config("secret", policy);
    timeout(WAIT, connect_gateway(&config, "desktop.corp", 3389)).await.unwrap().unwrap();
    assert_eq!(gateway.channel(), Some(("desktop.corp".to_owned(), 3389)));
    assert_eq!((gateway.requests(), gateway.connections()), (2, 2));
    assert_eq!(asked.recv().await.map(|(sha256, _)| sha256), Some(pin()));
    assert!(asked.try_recv().is_err(), "the certificate accepted is not asked about again");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gateway_offering_ntlm_is_logged_in_to_with_it_on_one_connection() {
    let gateway = FakeGateway::taking(Scheme::Ntlm).await;
    let config = gateway.config("secret", CertificatePolicy::Pinned(pin()));
    let mut stream =
        timeout(WAIT, connect_gateway(&config, "desktop.corp", 3389)).await.unwrap().unwrap();
    assert_eq!(gateway.channel(), Some(("desktop.corp".to_owned(), 3389)));
    assert_eq!((gateway.requests(), gateway.connections()), (3, 1), "NTLM's three legs");
    stream.write_all(b"ping").await.unwrap();
    let mut back = [0; 4];
    timeout(WAIT, stream.read_exact(&mut back)).await.unwrap().unwrap();
    assert_eq!(&back, b"ping");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_password_over_ntlm_says_so() {
    let gateway = FakeGateway::taking(Scheme::Ntlm).await;
    let config = gateway.config("wrong", CertificatePolicy::Pinned(pin()));
    let result = timeout(WAIT, connect_gateway(&config, "desktop.corp", 3389)).await.unwrap();
    assert!(matches!(result, Err(RdpError::GatewayLogin)), "{:?}", result.err());
    assert_eq!(gateway.channel(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_certificate_is_asked_about_before_the_login_is_sent() {
    let gateway = FakeGateway::start().await;
    let (policy, mut asked) = judge(true);
    let config = gateway.config("secret", policy);
    let stream =
        timeout(WAIT, connect_gateway(&config, "desktop.corp", 3389)).await.unwrap().unwrap();
    assert_eq!(asked.recv().await, Some((pin(), "localhost".to_owned())));
    assert!(asked.try_recv().is_err(), "asked once");
    assert_eq!(stream.certificate(), pin());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_certificate_turned_down_ends_it_with_nothing_sent() {
    let gateway = FakeGateway::start().await;
    let (policy, mut asked) = judge(false);
    let config = gateway.config("secret", policy);
    let result = timeout(WAIT, connect_gateway(&config, "desktop.corp", 3389)).await.unwrap();
    assert!(matches!(result, Err(RdpError::CertificateRejected)), "{:?}", result.err());
    assert_eq!(asked.recv().await.map(|(sha256, _)| sha256), Some(pin()));
    assert_eq!(gateway.requests(), 0, "no request, so no login, went out");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_certificate_than_the_pinned_one_is_refused_unasked() {
    let gateway = FakeGateway::start().await;
    let config = gateway.config("secret", CertificatePolicy::Pinned([7; 32]));
    let result = timeout(WAIT, connect_gateway(&config, "desktop.corp", 3389)).await.unwrap();
    assert!(matches!(result, Err(RdpError::CertificateRejected)), "{:?}", result.err());
    assert_eq!(gateway.requests(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_login_the_gateway_turns_down_says_so() {
    let gateway = FakeGateway::start().await;
    let config = gateway.config("wrong", CertificatePolicy::Pinned(pin()));
    let result = timeout(WAIT, connect_gateway(&config, "desktop.corp", 3389)).await.unwrap();
    assert!(matches!(result, Err(RdpError::GatewayLogin)), "{:?}", result.err());
    assert_eq!(gateway.channel(), None);
}
