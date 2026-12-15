//! The HTTP/1.1 the gateway's WebSocket starts with: a request at a time, the head of each
//! response read by hand, and the body of a refusal read past so the connection can be asked
//! again.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncRead, AsyncReadExt as _};

use crate::RdpError;

/// The longest response head taken.
const MAX_HEAD: usize = 64 * 1024;

/// The longest refusal's body read past.
const MAX_BODY: usize = 1024 * 1024;

/// The GUID that turns a WebSocket key into its accept value, from RFC 6455 section 1.3.
const WEBSOCKET_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// The request that opens the gateway's WebSocket, as in [MS-TSGU] 3.3.5.1.
///
/// [MS-TSGU]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-tsgu/
pub(super) fn upgrade_request(
    host: &str,
    connection_id: &str,
    key: &str,
    authorization: Option<&str>,
    cookies: &Cookies,
) -> String {
    let mut request = format!(
        "RDG_OUT_DATA /remoteDesktopGateway/ HTTP/1.1\r\n\
         Host: {host}\r\n\
         Rdg-Connection-Id: {connection_id}\r\n\
         Accept: */*\r\n\
         Cache-Control: no-cache\r\n\
         Pragma: no-cache\r\n\
         Connection: Upgrade\r\n\
         Upgrade: websocket\r\n\
         Sec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: {key}\r\n"
    );
    if let Some(cookie) = cookies.header() {
        request.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    if let Some(authorization) = authorization {
        request.push_str(&format!("Authorization: {authorization}\r\n"));
    }
    request.push_str("\r\n");
    request
}

/// What the server answers the key with when it takes the WebSocket.
pub(super) fn accept_key(key: &str) -> String {
    let digest = ring::digest::digest(
        &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
        format!("{key}{WEBSOCKET_GUID}").as_bytes(),
    );
    STANDARD.encode(digest)
}

/// A response's status line and headers.
#[derive(Debug)]
pub(super) struct Response {
    pub status: u16,
    pub reason: String,
    headers: Vec<(String, String)>,
}

impl Response {
    /// Every value of the header `name`, in order.
    pub(super) fn headers<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.headers
            .iter()
            .filter(move |(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn header<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        self.headers(name).next()
    }

    /// Whether `name` lists `token`, as `Connection: keep-alive, Upgrade` does.
    pub(super) fn lists(&self, name: &str, token: &str) -> bool {
        self.headers(name)
            .flat_map(|value| value.split(','))
            .any(|item| item.trim().eq_ignore_ascii_case(token))
    }
}

/// Reads a response's head, keeping in `held` whatever bytes come after it. `None` if the
/// server closed the connection before answering at all.
pub(super) async fn read_head<S>(
    stream: &mut S,
    held: &mut Vec<u8>,
) -> Result<Option<Response>, RdpError>
where
    S: AsyncRead + Unpin,
{
    loop {
        if let Some(end) = held.windows(4).position(|window| window == b"\r\n\r\n") {
            let response = parse_head(&held[..end]);
            held.drain(..end + 4);
            return response.map(Some);
        }
        if held.len() > MAX_HEAD {
            return Err(broken("a response head over 64 KiB"));
        }
        if fill(stream, held).await? == 0 {
            return if held.is_empty() {
                Ok(None)
            } else {
                Err(broken("half a response, then closed the connection"))
            };
        }
    }
}

async fn fill<S: AsyncRead + Unpin>(stream: &mut S, held: &mut Vec<u8>) -> Result<usize, RdpError> {
    let mut buffer = [0; 4096];
    let read = stream.read(&mut buffer).await?;
    held.extend_from_slice(&buffer[..read]);
    Ok(read)
}

pub(super) fn parse_head(head: &[u8]) -> Result<Response, RdpError> {
    let head = std::str::from_utf8(head).map_err(|_| broken("a response head not in text"))?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    let (version, status) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    if !version.starts_with("HTTP/1.") {
        return Err(broken("something other than HTTP/1.1"));
    }
    let status = status.parse().map_err(|_| broken("a response with no status"))?;
    let reason = parts.next().unwrap_or_default().to_owned();
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect();
    Ok(Response { status, reason, headers })
}

/// Reads past the body of `response`, which `held` has the start of. Whether the connection
/// takes another request after it.
pub(super) async fn skip_body<S>(
    stream: &mut S,
    held: &mut Vec<u8>,
    response: &Response,
) -> Result<bool, RdpError>
where
    S: AsyncRead + Unpin,
{
    let reusable = !response.lists("connection", "close");
    if response.lists("transfer-encoding", "chunked") {
        loop {
            let line = read_line(stream, held).await?;
            let size = line.split(';').next().unwrap_or_default().trim();
            let size = usize::from_str_radix(size, 16).map_err(|_| broken("a bad chunk"))?;
            if size == 0 {
                // Trailers, up to an empty line.
                while !read_line(stream, held).await?.is_empty() {}
                return Ok(reusable);
            }
            skip(stream, held, size.saturating_add(2)).await?;
        }
    }
    match response.header("content-length") {
        Some(length) => {
            let length = length.parse().map_err(|_| broken("a bad Content-Length"))?;
            skip(stream, held, length).await?;
            Ok(reusable)
        },
        // A body that runs to the end of the connection, which then takes no more.
        None if !matches!(response.status, 100..200 | 204 | 304) => Ok(false),
        None => Ok(reusable),
    }
}

async fn read_line<S: AsyncRead + Unpin>(
    stream: &mut S,
    held: &mut Vec<u8>,
) -> Result<String, RdpError> {
    loop {
        if let Some(end) = held.windows(2).position(|window| window == b"\r\n") {
            let line = String::from_utf8_lossy(&held[..end]).into_owned();
            held.drain(..end + 2);
            return Ok(line);
        }
        if held.len() > MAX_HEAD {
            return Err(broken("a line over 64 KiB"));
        }
        if fill(stream, held).await? == 0 {
            return Err(broken("half a body, then closed the connection"));
        }
    }
}

async fn skip<S: AsyncRead + Unpin>(
    stream: &mut S,
    held: &mut Vec<u8>,
    length: usize,
) -> Result<(), RdpError> {
    if length > MAX_BODY {
        return Err(broken("a refusal with a body over 1 MiB"));
    }
    while held.len() < length {
        if fill(stream, held).await? == 0 {
            return Err(broken("half a body, then closed the connection"));
        }
    }
    held.drain(..length);
    Ok(())
}

/// The cookies the gateway set, sent back with each request after: a gateway behind a load
/// balancer can need them to keep a login on one server.
#[derive(Default)]
pub(super) struct Cookies(Vec<(String, String)>);

impl Cookies {
    pub(super) fn take(&mut self, response: &Response) {
        for cookie in response.headers("set-cookie") {
            let pair = cookie.split(';').next().unwrap_or_default();
            let Some((name, value)) = pair.split_once('=') else { continue };
            let (name, value) = (name.trim(), value.trim());
            match self.0.iter_mut().find(|(held, _)| held == name) {
                Some(held) => held.1 = value.to_owned(),
                None => self.0.push((name.to_owned(), value.to_owned())),
            }
        }
    }

    fn header(&self) -> Option<String> {
        let pairs: Vec<String> =
            self.0.iter().map(|(name, value)| format!("{name}={value}")).collect();
        (!pairs.is_empty()).then(|| pairs.join("; "))
    }
}

fn broken(what: &str) -> RdpError {
    RdpError::Gateway(format!("it sent {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(text: &str) -> Response {
        parse_head(text.as_bytes()).unwrap()
    }

    #[tokio::test]
    async fn a_head_is_read_up_to_its_end_and_what_follows_kept() {
        let mut stream =
            &b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n\x82\x00"[..];
        let mut held = Vec::new();
        let response = read_head(&mut stream, &mut held).await.unwrap().unwrap();
        assert_eq!((response.status, response.reason.as_str()), (101, "Switching Protocols"));
        assert!(response.lists("upgrade", "WebSocket"));
        assert_eq!(held, [0x82, 0x00], "the WebSocket's first bytes");
        assert!(read_head(&mut &b""[..], &mut Vec::new()).await.unwrap().is_none());
    }

    #[test]
    fn every_challenge_header_is_kept() {
        let response = head(
            "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Negotiate\r\nwww-authenticate: NTLM\r\n\
             Connection: keep-alive",
        );
        assert_eq!(response.headers("WWW-Authenticate").collect::<Vec<_>>(), ["Negotiate", "NTLM"]);
        assert!(!response.lists("connection", "close"));
        assert!(parse_head(b"SSH-2.0-OpenSSH").is_err());
    }

    #[tokio::test]
    async fn a_refusals_body_is_read_past_by_its_length_or_chunks() {
        let lengthy = head("HTTP/1.1 401 Unauthorized\r\nContent-Length: 5");
        let mut held = b"hello\x82".to_vec();
        assert!(skip_body(&mut &b""[..], &mut held, &lengthy).await.unwrap());
        assert_eq!(held, [0x82]);

        let chunked = head("HTTP/1.1 401 Unauthorized\r\nTransfer-Encoding: chunked");
        let mut held = Vec::new();
        let mut stream = &b"5;x=y\r\nhello\r\n3\r\nabc\r\n0\r\nTrailer: t\r\n\r\nnext"[..];
        assert!(skip_body(&mut stream, &mut held, &chunked).await.unwrap());
        assert_eq!(held, b"next");

        let closing = head("HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close");
        assert!(!skip_body(&mut &b""[..], &mut Vec::new(), &closing).await.unwrap());
        let unbounded = head("HTTP/1.1 401 Unauthorized");
        assert!(!skip_body(&mut &b""[..], &mut Vec::new(), &unbounded).await.unwrap());
    }

    #[test]
    fn the_accept_key_is_the_one_rfc_6455_works_out() {
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn cookies_set_are_sent_back_the_last_value_of_each() {
        let mut cookies = Cookies::default();
        cookies.take(&head("HTTP/1.1 401 x\r\nSet-Cookie: a=1; Path=/\r\nSet-Cookie: b=2"));
        cookies.take(&head("HTTP/1.1 401 x\r\nSet-Cookie: a=3; HttpOnly"));
        let request = upgrade_request("gw", "{id}", "key", Some("Basic x"), &cookies);
        assert!(request.contains("\r\nCookie: a=3; b=2\r\n"), "{request}");
        assert!(
            request.starts_with("RDG_OUT_DATA /remoteDesktopGateway/ HTTP/1.1\r\nHost: gw\r\n")
        );
        assert!(request.ends_with("Authorization: Basic x\r\n\r\n"));
    }
}
