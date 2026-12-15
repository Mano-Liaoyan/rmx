//! WebSocket framing ([RFC 6455] section 5), just what the gateway's channel needs of a client.
//!
//! Frames sent are masked, as a client's must be. Frames received may split a message into
//! fragments, with control frames between them: the data of binary frames and their
//! continuations is one byte stream, as the gateway's packets inside carry their own lengths.
//!
//! [RFC 6455]: https://www.rfc-editor.org/rfc/rfc6455#section-5

use ring::rand::{SecureRandom as _, SystemRandom};

use crate::RdpError;

const CONTINUATION: u8 = 0x0;
const TEXT: u8 = 0x1;
pub(super) const BINARY: u8 = 0x2;
pub(super) const CLOSE: u8 = 0x8;
pub(super) const PING: u8 = 0x9;
pub(super) const PONG: u8 = 0xA;

/// The largest frame taken, far more than a gateway packet's data, which is under 64 KiB.
const MAX_FRAME: u64 = 1 << 20;

/// Append a whole frame of `payload` to `out`, masked with a fresh key.
pub(super) fn frame(opcode: u8, payload: &[u8], out: &mut Vec<u8>) -> Result<(), RdpError> {
    let mut mask = [0; 4];
    SystemRandom::new()
        .fill(&mut mask)
        .map_err(|_| RdpError::Gateway("no random numbers to mask a frame with".to_owned()))?;
    out.reserve(14 + payload.len());
    out.push(0x80 | opcode);
    match u8::try_from(payload.len()) {
        Ok(len) if len < 126 => out.push(0x80 | len),
        _ => match u16::try_from(payload.len()) {
            Ok(len) => {
                out.push(0x80 | 126);
                out.extend(len.to_be_bytes());
            },
            Err(_) => {
                out.push(0x80 | 127);
                out.extend((payload.len() as u64).to_be_bytes());
            },
        },
    }
    out.extend(mask);
    out.extend(payload.iter().zip(mask.iter().cycle()).map(|(byte, key)| byte ^ key));
    Ok(())
}

/// What decoding stopped at.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Event {
    /// Everything held is decoded: more bytes are needed.
    More,
    /// A ping, to answer with a pong of the same payload.
    Ping(Vec<u8>),
    /// The gateway closed the WebSocket.
    Close,
}

/// Frames received, decoded as their bytes come in.
#[derive(Default)]
pub(super) struct Decoder {
    held: Vec<u8>,
    /// Where the bytes not yet decoded start in `held`.
    start: usize,
    /// Whether a message has begun whose last fragment has not come.
    fragmented: bool,
}

impl Decoder {
    /// Take bytes received.
    pub(super) fn extend(&mut self, bytes: &[u8]) {
        if self.start == self.held.len() {
            self.held.clear();
            self.start = 0;
        } else if self.start > self.held.len() / 2 {
            self.held.drain(..self.start);
            self.start = 0;
        }
        self.held.extend_from_slice(bytes);
    }

    /// Decode the frames held, appending the data they carry to `data`, up to a control frame
    /// that needs an answer or the end of what is held.
    pub(super) fn decode(&mut self, data: &mut Vec<u8>) -> Result<Event, RdpError> {
        loop {
            let held = &mut self.held[self.start..];
            let [first, second, ..] = *held else { return Ok(Event::More) };
            if first & 0x70 != 0 {
                return Err(broken("a frame with reserved bits set"));
            }
            let (fin, opcode) = (first & 0x80 != 0, first & 0x0F);
            let (length, mut at) = match second & 0x7F {
                126 => match held.get(2..4) {
                    Some(bytes) => (u64::from(u16::from_be_bytes([bytes[0], bytes[1]])), 4),
                    None => return Ok(Event::More),
                },
                127 => match held.get(2..10) {
                    Some(bytes) => (u64::from_be_bytes(bytes.try_into().expect("8 bytes")), 10),
                    None => return Ok(Event::More),
                },
                length => (u64::from(length), 2),
            };
            if length > MAX_FRAME {
                return Err(broken("a frame over 1 MiB"));
            }
            let length = usize::try_from(length).expect("under 1 MiB");
            // A gateway has no need to mask what it sends, but one that does is understood.
            let mask = if second & 0x80 != 0 {
                let Some(bytes) = held.get(at..at + 4) else { return Ok(Event::More) };
                at += 4;
                Some([bytes[0], bytes[1], bytes[2], bytes[3]])
            } else {
                None
            };
            let Some(payload) = held.get_mut(at..at + length) else { return Ok(Event::More) };
            if let Some(mask) = mask {
                payload.iter_mut().zip(mask.iter().cycle()).for_each(|(byte, key)| *byte ^= key);
            }
            self.start += at + length;
            match opcode {
                BINARY | CONTINUATION => {
                    if (opcode == BINARY) == self.fragmented {
                        return Err(broken(if self.fragmented {
                            "a new message before the last one's end"
                        } else {
                            "a continuation of no message"
                        }));
                    }
                    data.extend_from_slice(payload);
                    self.fragmented = !fin;
                },
                PING | PONG | CLOSE if !fin || length > 125 => {
                    return Err(broken("a control frame in fragments"));
                },
                PING => return Ok(Event::Ping(payload.to_vec())),
                PONG => {},
                CLOSE => return Ok(Event::Close),
                TEXT => return Err(broken("text, where the gateway sends binary")),
                _ => return Err(broken("a frame of an unknown kind")),
            }
        }
    }
}

fn broken(what: &str) -> RdpError {
    RdpError::Gateway(format!("the WebSocket from the gateway sent {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame as a server sends it, unmasked unless given a mask.
    fn server_frame(fin: bool, opcode: u8, payload: &[u8], mask: Option<[u8; 4]>) -> Vec<u8> {
        let mut frame = vec![if fin { 0x80 } else { 0 } | opcode];
        let masked = if mask.is_some() { 0x80 } else { 0 };
        match payload.len() {
            length @ 0..126 => frame.push(masked | length as u8),
            length @ 126..=0xFFFF => {
                frame.push(masked | 126);
                frame.extend((length as u16).to_be_bytes());
            },
            length => {
                frame.push(masked | 127);
                frame.extend((length as u64).to_be_bytes());
            },
        }
        match mask {
            Some(mask) => {
                frame.extend(mask);
                frame.extend(payload.iter().zip(mask.iter().cycle()).map(|(byte, key)| byte ^ key));
            },
            None => frame.extend(payload),
        }
        frame
    }

    /// Everything `bytes` decode to, up to the first event other than [`Event::More`].
    fn decode(bytes: &[u8]) -> (Result<Event, RdpError>, Vec<u8>) {
        let mut decoder = Decoder::default();
        decoder.extend(bytes);
        let mut data = Vec::new();
        let event = decoder.decode(&mut data);
        (event, data)
    }

    fn bytes(length: usize) -> Vec<u8> {
        (0..length).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn a_frame_sent_is_masked_and_unmasks_to_its_payload() {
        for length in [0, 1, 125, 126, 0xFFFF, 0x1_0000] {
            let payload = bytes(length);
            let mut out = Vec::new();
            frame(BINARY, &payload, &mut out).unwrap();
            assert_eq!(out[0], 0x82, "one whole binary frame");
            assert_eq!(out[1] & 0x80, 0x80, "masked, as a client's frames must be");
            let (length_field, at) = match out[1] & 0x7F {
                126 => (u64::from(u16::from_be_bytes([out[2], out[3]])), 4),
                127 => (u64::from_be_bytes(out[2..10].try_into().unwrap()), 10),
                short => (u64::from(short), 2),
            };
            assert_eq!(length_field, length as u64, "the shortest length field: {at}");
            let mask = &out[at..at + 4];
            let unmasked: Vec<u8> = out[at + 4..]
                .iter()
                .zip(mask.iter().cycle())
                .map(|(byte, key)| byte ^ key)
                .collect();
            assert!(unmasked == payload, "{length} bytes unmask to what was sent");
        }
    }

    #[test]
    fn each_frame_sent_has_a_mask_of_its_own() {
        let masks: Vec<Vec<u8>> = (0..4)
            .map(|_| {
                let mut out = Vec::new();
                frame(BINARY, b"same", &mut out).unwrap();
                out[2..6].to_vec()
            })
            .collect();
        assert!(masks.windows(2).any(|pair| pair[0] != pair[1]));
    }

    #[test]
    fn a_message_in_fragments_reads_as_one_stream() {
        let mut bytes = server_frame(false, BINARY, b"ab", None);
        bytes.extend(server_frame(false, CONTINUATION, b"cd", None));
        bytes.extend(server_frame(true, CONTINUATION, b"ef", None));
        bytes.extend(server_frame(true, BINARY, b"gh", None));
        let (event, data) = decode(&bytes);
        assert_eq!(event.unwrap(), Event::More);
        assert_eq!(data, b"abcdefgh");
    }

    #[test]
    fn a_ping_between_fragments_is_answered_and_the_data_kept() {
        let mut decoder = Decoder::default();
        decoder.extend(&server_frame(false, BINARY, b"ab", None));
        decoder.extend(&server_frame(true, PING, b"hi", None));
        decoder.extend(&server_frame(true, PONG, b"", None));
        decoder.extend(&server_frame(true, CONTINUATION, b"cd", None));
        let mut data = Vec::new();
        assert_eq!(decoder.decode(&mut data).unwrap(), Event::Ping(b"hi".to_vec()));
        assert_eq!(data, b"ab");
        assert_eq!(decoder.decode(&mut data).unwrap(), Event::More, "a pong needs nothing");
        assert_eq!(data, b"abcd");
    }

    #[test]
    fn a_frame_coming_a_byte_at_a_time_waits_for_the_rest() {
        let payload = bytes(300);
        let bytes = server_frame(true, BINARY, &payload, None);
        let mut decoder = Decoder::default();
        let mut data = Vec::new();
        for byte in &bytes {
            assert!(data.is_empty(), "no data before the whole frame");
            decoder.extend(&[*byte]);
            assert_eq!(decoder.decode(&mut data).unwrap(), Event::More);
        }
        assert!(data == payload);
    }

    #[test]
    fn long_frames_read_whole() {
        let payload = bytes(70_000);
        let (event, data) = decode(&server_frame(true, BINARY, &payload, None));
        assert_eq!(event.unwrap(), Event::More);
        assert!(data == payload);
    }

    #[test]
    fn a_masked_frame_from_the_gateway_reads_unmasked() {
        let payload = bytes(200);
        let (event, data) = decode(&server_frame(true, BINARY, &payload, Some([1, 2, 3, 4])));
        assert_eq!(event.unwrap(), Event::More);
        assert!(data == payload);
    }

    #[test]
    fn a_close_ends_it_after_the_data_before() {
        let mut bytes = server_frame(true, BINARY, b"last", None);
        bytes.extend(server_frame(true, CLOSE, &1000u16.to_be_bytes(), None));
        let (event, data) = decode(&bytes);
        assert_eq!(event.unwrap(), Event::Close);
        assert_eq!(data, b"last");
    }

    #[test]
    fn what_breaks_the_framing_is_refused() {
        let interleaved =
            [server_frame(false, BINARY, b"ab", None), server_frame(true, BINARY, b"cd", None)]
                .concat();
        let mut over = vec![0x82, 127];
        over.extend((MAX_FRAME + 1).to_be_bytes());
        for (what, bytes) in [
            ("a continuation of nothing", server_frame(true, CONTINUATION, b"ab", None)),
            ("a message inside another", interleaved),
            ("text", server_frame(true, TEXT, b"ab", None)),
            ("a ping in fragments", server_frame(false, PING, b"ab", None)),
            ("a long ping", server_frame(true, PING, &bytes(126), None)),
            ("an extension's bits", vec![0xC2, 0]),
            ("an unknown kind", server_frame(true, 0x3, b"", None)),
            ("a frame too long", over),
        ] {
            let (event, _) = decode(&bytes);
            assert!(matches!(event, Err(RdpError::Gateway(_))), "{what}: {event:?}");
        }
    }
}
