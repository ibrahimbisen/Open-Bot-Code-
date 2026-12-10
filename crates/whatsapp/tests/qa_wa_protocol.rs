//! QA-MSG: properties of the WhatsApp wire layers that the recorded fixtures do not reach: frames cut at every
//! possible place by the websocket, many frames in one websocket message, and the edge routing header.
//! (A frame of 16 MiB or more wraps its 3-byte length in Rust exactly as in Baileys' `encodeFrame`, which masks
//! with `& 0xff`; nodes that large are never sent, so that is not tested here.)
use codebot_whatsapp::noise::{FrameDecoder, FrameEncoder, NOISE_WA_HEADER};

/// A small seeded generator (xorshift), so a failure is reproducible.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn frames(rng: &mut Rng) -> Vec<Vec<u8>> {
    (0..1 + rng.below(12))
        .map(|_| {
            let len = match rng.below(5) {
                0 => 0,
                1 => 1 + rng.below(3),
                2 => 255 + rng.below(3),
                3 => 65_535 + rng.below(3),
                _ => rng.below(5_000),
            };
            (0..len).map(|_| rng.next() as u8).collect()
        })
        .collect()
}

#[test]
fn frames_survive_any_cut_of_the_byte_stream() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for round in 0..300 {
        let sent = frames(&mut rng);
        let mut encoder = FrameEncoder::new(None);
        let mut stream = Vec::new();
        for (i, frame) in sent.iter().enumerate() {
            let mut bytes = encoder.encode(frame);
            if i == 0 {
                assert_eq!(&bytes[..4], &NOISE_WA_HEADER, "the intro comes once, before the first frame");
                bytes.drain(..4);
            }
            stream.extend_from_slice(&bytes);
        }
        // cut the stream into random websocket messages, some empty, some one byte
        let mut decoder = FrameDecoder::default();
        let mut got = Vec::new();
        let mut at = 0;
        while at < stream.len() {
            let take = match rng.below(4) {
                0 => 0,
                1 => 1,
                2 => rng.below(8),
                _ => rng.below(20_000),
            }
            .min(stream.len() - at);
            decoder.push(&stream[at..at + take]);
            at += take;
            while let Some(frame) = decoder.next_frame() {
                got.push(frame);
            }
        }
        assert_eq!(got.len(), sent.len(), "round {round}: frame count");
        assert!(got == sent, "round {round}: frames differ");
        assert!(decoder.next_frame().is_none());
    }
}

#[test]
fn a_frame_with_routing_info_starts_with_the_edge_header() {
    let mut encoder = FrameEncoder::new(Some(&[1, 2, 3]));
    let bytes = encoder.encode(b"hello");
    assert_eq!(&bytes[..4], b"ED\x00\x01");
    assert_eq!(&bytes[4..7], &[0, 0, 3]);
    assert_eq!(&bytes[7..10], &[1, 2, 3]);
    assert_eq!(&bytes[10..14], &NOISE_WA_HEADER);
    assert_eq!(&bytes[14..17], &[0, 0, 5]);
    assert_eq!(&bytes[17..], b"hello");
    // only the first frame has the intro
    assert_eq!(encoder.encode(b"x"), vec![0, 0, 1, b'x']);
}
