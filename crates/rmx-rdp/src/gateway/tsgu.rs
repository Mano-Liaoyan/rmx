//! The packets of [MS-TSGU] over HTTP: the handshake that opens a channel to the server, then
//! the data it carries. All are little-endian, after an 8-byte header of kind and total length.
//!
//! [MS-TSGU]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-tsgu/

use crate::RdpError;

pub(super) const HANDSHAKE_REQUEST: u16 = 0x01;
pub(super) const HANDSHAKE_RESPONSE: u16 = 0x02;
pub(super) const TUNNEL_CREATE: u16 = 0x04;
pub(super) const TUNNEL_RESPONSE: u16 = 0x05;
pub(super) const TUNNEL_AUTH: u16 = 0x06;
pub(super) const TUNNEL_AUTH_RESPONSE: u16 = 0x07;
pub(super) const CHANNEL_CREATE: u16 = 0x08;
pub(super) const CHANNEL_RESPONSE: u16 = 0x09;
pub(super) const DATA: u16 = 0x0A;
pub(super) const SERVICE_MESSAGE: u16 = 0x0B;
pub(super) const REAUTH_MESSAGE: u16 = 0x0C;
pub(super) const KEEPALIVE: u16 = 0x0D;
pub(super) const CLOSE_CHANNEL: u16 = 0x10;
pub(super) const CLOSE_CHANNEL_RESPONSE: u16 = 0x11;

const HEADER: usize = 8;

/// The most data one packet carries, as its length is 16 bits.
pub(super) const MAX_DATA: usize = u16::MAX as usize;

/// The longest packet taken: a data packet's most, with room for a server certificate in a
/// tunnel response.
const MAX_PACKET: usize = 1 << 20;

/// The capabilities offered when creating the tunnel: consent and service messages, which are
/// logged. Reauthentication is not offered, as it would need a second connection to answer.
const CAPABILITIES: u32 = 0x4 | 0x8;

/// The channel's protocol: RDP.
const PROTOCOL_RDP: u16 = 3;

fn header(kind: u16, body: usize, out: &mut Vec<u8>) {
    let total = u32::try_from(HEADER + body).expect("packets are built small");
    out.reserve(HEADER + body);
    out.extend(kind.to_le_bytes());
    out.extend([0, 0]);
    out.extend(total.to_le_bytes());
}

/// A string as the gateway takes one: its UTF-16 byte length with the terminating NUL, then
/// those bytes.
fn put_string(text: &str, out: &mut Vec<u8>) {
    let units = text.encode_utf16().count() + 1;
    out.extend(u16::try_from(units * 2).unwrap_or(u16::MAX).to_le_bytes());
    for unit in text.encode_utf16().chain([0]) {
        out.extend(unit.to_le_bytes());
    }
}

fn string_size(text: &str) -> usize {
    2 + 2 * (text.encode_utf16().count() + 1)
}

/// HTTP_HANDSHAKE_REQUEST_PACKET: version 1.0, with no extended authentication.
pub(super) fn handshake_request(out: &mut Vec<u8>) {
    header(HANDSHAKE_REQUEST, 6, out);
    out.extend([1, 0, 0, 0, 0, 0]);
}

/// HTTP_TUNNEL_PACKET, with no optional fields.
pub(super) fn tunnel_create(out: &mut Vec<u8>) {
    header(TUNNEL_CREATE, 8, out);
    out.extend(CAPABILITIES.to_le_bytes());
    out.extend([0; 4]);
}

/// HTTP_TUNNEL_AUTH_PACKET, naming this client.
pub(super) fn tunnel_auth(client_name: &str, out: &mut Vec<u8>) {
    header(TUNNEL_AUTH, 2 + string_size(client_name), out);
    out.extend([0, 0]);
    put_string(client_name, out);
}

/// HTTP_CHANNEL_PACKET, for RDP to `server`'s `port`.
pub(super) fn channel_create(server: &str, port: u16, out: &mut Vec<u8>) {
    header(CHANNEL_CREATE, 6 + string_size(server), out);
    out.extend([1, 0]);
    out.extend(port.to_le_bytes());
    out.extend(PROTOCOL_RDP.to_le_bytes());
    put_string(server, out);
}

/// HTTP_DATA_PACKET, with at most [`MAX_DATA`] bytes.
pub(super) fn data(bytes: &[u8], out: &mut Vec<u8>) {
    let length = u16::try_from(bytes.len()).expect("at most MAX_DATA bytes a packet");
    header(DATA, 2 + bytes.len(), out);
    out.extend(length.to_le_bytes());
    out.extend_from_slice(bytes);
}

/// HTTP_KEEPALIVE_PACKET.
pub(super) fn keepalive(out: &mut Vec<u8>) {
    header(KEEPALIVE, 0, out);
}

/// HTTP_CLOSE_PACKET, as the answer to the gateway closing the channel.
pub(super) fn close_response(out: &mut Vec<u8>) {
    header(CLOSE_CHANNEL_RESPONSE, 4, out);
    out.extend([0; 4]);
}

/// Packets received, read whole whatever the bytes came in.
#[derive(Default)]
pub(super) struct Inbox {
    held: Vec<u8>,
    start: usize,
    /// The length of the packet last handed out, consumed on the next call.
    taken: usize,
}

impl Inbox {
    /// Where bytes received go, at the end.
    pub(super) fn bytes(&mut self) -> &mut Vec<u8> {
        self.consume();
        if self.start == self.held.len() {
            self.held.clear();
            self.start = 0;
        } else if self.start > self.held.len() / 2 {
            self.held.drain(..self.start);
            self.start = 0;
        }
        &mut self.held
    }

    fn consume(&mut self) {
        self.start += std::mem::take(&mut self.taken);
    }

    /// The next whole packet held, as its kind and body.
    pub(super) fn next(&mut self) -> Result<Option<(u16, &[u8])>, RdpError> {
        self.consume();
        let held = &self.held[self.start..];
        let Some(head) = held.get(..HEADER) else { return Ok(None) };
        let kind = u16::from_le_bytes([head[0], head[1]]);
        let length = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        let length = usize::try_from(length).unwrap_or(usize::MAX);
        if !(HEADER..=MAX_PACKET).contains(&length) {
            return Err(broken(&format!("a packet {length} bytes long")));
        }
        let Some(packet) = held.get(..length) else { return Ok(None) };
        self.taken = length;
        Ok(Some((kind, &packet[HEADER..])))
    }
}

/// A body read as its fields come.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], RdpError> {
        if self.0.len() < length {
            return Err(broken("a packet shorter than its fields"));
        }
        let (taken, rest) = self.0.split_at(length);
        self.0 = rest;
        Ok(taken)
    }

    fn u16(&mut self) -> Result<u16, RdpError> {
        self.take(2).map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Result<u32, RdpError> {
        self.take(4).map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
}

/// Checks the packet is the kind expected at this step of the handshake.
pub(super) fn expect(kind: u16, expected: u16, step: &str) -> Result<(), RdpError> {
    if kind == expected {
        Ok(())
    } else {
        Err(broken(&format!("packet kind {kind:#x} where the answer to {step} belongs")))
    }
}

/// HTTP_HANDSHAKE_RESPONSE_PACKET: the gateway takes version 1.0.
pub(super) fn handshake_response(body: &[u8]) -> Result<(), RdpError> {
    let mut fields = Fields(body);
    refused("the handshake", fields.u32()?)?;
    let version = fields.take(2)?;
    if version != [1, 0] {
        return Err(RdpError::Gateway(format!(
            "it speaks version {}.{} of the protocol, not 1.0",
            version[0], version[1]
        )));
    }
    Ok(())
}

/// HTTP_TUNNEL_RESPONSE: the tunnel is made, with the consent message the gateway shows, if
/// any.
pub(super) fn tunnel_response(body: &[u8]) -> Result<Option<String>, RdpError> {
    let mut fields = Fields(body);
    let _server_version = fields.u16()?;
    refused("making the tunnel", fields.u32()?)?;
    let present = fields.u16()?;
    let _reserved = fields.u16()?;
    if present & 0x1 != 0 {
        let _tunnel_id = fields.u32()?;
    }
    if present & 0x2 != 0 {
        let _capabilities = fields.u32()?;
    }
    if present & 0x4 != 0 {
        let _nonce = fields.u16()?;
        let length = usize::from(fields.u16()?);
        let _certificate = fields.take(length)?;
    }
    if present & 0x10 == 0 {
        return Ok(None);
    }
    let length = usize::from(fields.u16()?);
    Ok(Some(text(fields.take(length)?)))
}

/// HTTP_TUNNEL_AUTH_RESPONSE: the gateway lets this client use the tunnel.
pub(super) fn tunnel_auth_response(body: &[u8]) -> Result<(), RdpError> {
    refused("authorizing the tunnel", Fields(body).u32()?)
}

/// HTTP_CHANNEL_RESPONSE: the gateway reached the server.
pub(super) fn channel_response(body: &[u8]) -> Result<(), RdpError> {
    refused("opening the channel to the computer", Fields(body).u32()?)
}

/// The bytes an HTTP_DATA_PACKET carries.
pub(super) fn data_of(body: &[u8]) -> Result<&[u8], RdpError> {
    let mut fields = Fields(body);
    let length = usize::from(fields.u16()?);
    fields.take(length)
}

/// The text of an HTTP_SERVICE_MESSAGE.
pub(super) fn service_message(body: &[u8]) -> String {
    text(body.get(2..).unwrap_or_default())
}

/// UTF-16 up to its NUL, as the gateway's messages come.
fn text(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&unit| u16::from_le_bytes(unit))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// An error for a gateway's nonzero status `code` at `step`, saying what the common ones mean.
fn refused(step: &str, code: u32) -> Result<(), RdpError> {
    if code == 0 {
        return Ok(());
    }
    let reason = match code & 0xFFFF {
        0x59DA => "its resource policy does not let this user reach that computer",
        0x59DB | 0x59ED => "its health policy turned this client down",
        0x59DD => "it could not reach the computer",
        0x59E6 => "it has as many connections as it takes",
        0x59F6 => "the session took too long",
        0x59F8 | 0x030C => "it did not accept the login",
        0x59F9 => "it wants another way of logging in",
        _ if code == 0x0000_0005 => "access is denied",
        _ => "",
    };
    let reason = if reason.is_empty() { String::new() } else { format!(": {reason}") };
    Err(RdpError::Gateway(format!("{step} was refused with code {code:#010X}{reason}")))
}

fn broken(what: &str) -> RdpError {
    RdpError::Gateway(format!("it sent {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn the_handshake_asks_for_version_one_and_no_extended_authentication() {
        let mut out = Vec::new();
        handshake_request(&mut out);
        assert_eq!(out, [1, 0, 0, 0, 14, 0, 0, 0, 1, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn the_tunnel_offers_consent_and_service_messages() {
        let mut out = Vec::new();
        tunnel_create(&mut out);
        assert_eq!(out, [4, 0, 0, 0, 16, 0, 0, 0, 0x0C, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn the_client_and_the_computer_are_named_in_utf16_with_their_nul() {
        let mut out = Vec::new();
        tunnel_auth("rmx", &mut out);
        let mut expected = vec![6, 0, 0, 0, 20, 0, 0, 0, 0, 0, 8, 0];
        expected.extend(utf16("rmx"));
        assert_eq!(out, expected);

        out.clear();
        channel_create("desktop.corp", 3390, &mut out);
        let mut expected = vec![8, 0, 0, 0, 42, 0, 0, 0, 1, 0, 0x3E, 0x0D, 3, 0, 26, 0];
        expected.extend(utf16("desktop.corp"));
        assert_eq!(out, expected);
    }

    #[test]
    fn data_goes_in_a_packet_with_its_length() {
        let mut out = Vec::new();
        data(b"abc", &mut out);
        assert_eq!(out, [0x0A, 0, 0, 0, 13, 0, 0, 0, 3, 0, b'a', b'b', b'c']);
        assert_eq!(data_of(&out[8..]).unwrap(), b"abc");

        out.clear();
        data(&vec![7; MAX_DATA], &mut out);
        assert_eq!(out.len(), 8 + 2 + MAX_DATA, "a whole 16-bit length of data fits");
    }

    #[test]
    fn packets_read_whole_however_their_bytes_come() {
        let mut bytes = Vec::new();
        data(b"first", &mut bytes);
        keepalive(&mut bytes);
        data(b"second", &mut bytes);
        let mut inbox = Inbox::default();
        let mut read = Vec::new();
        for chunk in bytes.chunks(3) {
            inbox.bytes().extend_from_slice(chunk);
            while let Some((kind, body)) = inbox.next().unwrap() {
                read.push((kind, body.to_vec()));
            }
        }
        assert_eq!(read.len(), 3);
        assert_eq!((read[0].0, data_of(&read[0].1).unwrap()), (DATA, &b"first"[..]));
        assert_eq!(read[1], (KEEPALIVE, Vec::new()));
        assert_eq!((read[2].0, data_of(&read[2].1).unwrap()), (DATA, &b"second"[..]));
    }

    #[test]
    fn a_packet_shorter_than_its_header_or_overlong_is_refused() {
        for length in [7u32, 2 << 20] {
            let mut inbox = Inbox::default();
            inbox.bytes().extend([0x0A, 0, 0, 0]);
            inbox.bytes().extend(length.to_le_bytes());
            assert!(inbox.next().is_err(), "{length}");
        }
        assert!(data_of(&[5, 0, b'a']).is_err(), "less data than said");
    }

    #[test]
    fn the_answers_tell_a_refusal_and_why() {
        assert!(handshake_response(&[0, 0, 0, 0, 1, 0, 0, 0, 0, 0]).is_ok());
        assert!(handshake_response(&[0, 0, 0, 0, 2, 0, 0, 0, 0, 0]).is_err(), "version 2.0");
        let error = channel_response(&[0xDA, 0x59, 0x07, 0x80, 0, 0, 0, 0]).unwrap_err();
        let error = error.to_string();
        assert!(error.contains("0x800759DA") && error.contains("resource policy"), "{error}");
        assert!(tunnel_auth_response(&[5, 0, 0, 0, 0, 0, 0, 0]).is_err());
        assert!(tunnel_auth_response(&[0, 0, 0, 0, 0, 0, 0, 0]).is_ok());
    }

    #[test]
    fn a_tunnel_response_brings_its_consent_message_past_the_other_fields() {
        let mut body = vec![0, 0, 0, 0, 0, 0, 0x17, 0, 0, 0];
        body.extend(9u32.to_le_bytes());
        body.extend(1u32.to_le_bytes());
        body.extend([0, 0, 3, 0, 1, 2, 3]);
        let message = utf16("Be good");
        body.extend(u16::try_from(message.len()).unwrap().to_le_bytes());
        body.extend(message);
        assert_eq!(tunnel_response(&body).unwrap().as_deref(), Some("Be good"));
        assert_eq!(tunnel_response(&[0; 10]).unwrap(), None);
    }
}
