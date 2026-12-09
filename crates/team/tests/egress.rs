//! Browser egress: the frame codec and the mux state machine (src/egress.rs), two muxes wired back to back.
use codebot_team::egress::*;

fn control(text: &str) -> Frame {
    Frame::Control(text.to_string())
}

#[test]
fn control_frames_encode_like_json_stringify() {
    let cases = [
        (
            Control::Open { stream_id: 1, host: "example.com".into(), port: 443 },
            r#"{"type":"open","streamId":1,"host":"example.com","port":443}"#,
        ),
        (Control::Opened { stream_id: 7 }, r#"{"type":"opened","streamId":7}"#),
        (
            Control::Refused { stream_id: 7, reason: Refusal::Connect },
            r#"{"type":"refused","streamId":7,"reason":"connect"}"#,
        ),
        (
            Control::Credit { stream_id: 4_294_967_295, bytes: 262_144 },
            r#"{"type":"credit","streamId":4294967295,"bytes":262144}"#,
        ),
        (Control::Close { stream_id: 2 }, r#"{"type":"close","streamId":2}"#),
    ];
    for (message, text) in cases {
        assert_eq!(encode_control(&message), text);
        assert_eq!(decode_control(text), Ok(message));
    }
}

#[test]
fn control_frames_are_checked_like_the_typescript_decoder() {
    let valid = [
        r#"{"type":"open","streamId":1.0,"host":"a.b-c.d_e.","port":65535}"#,
        r#"{"type":"open","streamId":1,"host":"::1","port":1}"#,
        r#"{"type":"open","streamId":1,"host":"a..b","port":1}"#, // all hex digits and dots: the address branch
        r#"{"type":"open","streamId":1,"host":"192.168.0.1","port":80,"extra":true}"#,
        r#"{"type":"credit","streamId":3,"bytes":1}"#,
        r#"{"type":"refused","streamId":3,"reason":"streams"}"#,
        r#"{"streamId":1,"type":"close","type":"opened"}"#, // the last key wins
    ];
    for text in valid {
        assert!(decode_control(text).is_ok(), "{text}");
    }
    let invalid = [
        "",
        "null",
        "[]",
        "7",
        r#"{"type":"close"}"#,
        r#"{"type":"close","streamId":0}"#,
        r#"{"type":"close","streamId":4294967296}"#,
        r#"{"type":"close","streamId":1.5}"#,
        r#"{"type":"close","streamId":"1"}"#,
        r#"{"type":"close","streamId":-1}"#,
        r#"{"type":"nope","streamId":1}"#,
        r#"{"type":"open","streamId":1,"host":"example.com","port":0}"#,
        r#"{"type":"open","streamId":1,"host":"example.com","port":65536}"#,
        r#"{"type":"open","streamId":1,"host":"example.com","port":80.5}"#,
        r#"{"type":"open","streamId":1,"host":"example.com"}"#,
        r#"{"type":"open","streamId":1,"host":"","port":80}"#,
        r#"{"type":"open","streamId":1,"host":"exa mple.com","port":80}"#,
        r#"{"type":"open","streamId":1,"host":"-a.com","port":80}"#,
        r#"{"type":"open","streamId":1,"host":".com","port":80}"#,
        r#"{"type":"open","streamId":1,"host":"a..zz","port":80}"#,
        r#"{"type":"open","streamId":1,"host":"é.com","port":80}"#,
        r#"{"type":"open","streamId":1,"host":7,"port":80}"#,
        r#"{"type":"refused","streamId":1,"reason":"other"}"#,
        r#"{"type":"refused","streamId":1}"#,
        r#"{"type":"credit","streamId":1,"bytes":0}"#,
        r#"{"type":"credit","streamId":1,"bytes":262145}"#,
        r#"{"type":"credit","streamId":1,"bytes":1.5}"#,
        r#"{"type":"credit","streamId":1,"bytes":1e400}"#,
    ];
    for text in invalid {
        assert_eq!(decode_control(text), Err(CodecError("Invalid browser egress frame.")), "{text}");
    }
}

#[test]
fn target_hosts_follow_the_regular_expression() {
    // Letters outside a to f, or the address branch (hex digits and dots) would accept any length up to 253.
    let label63 = "g".repeat(63);
    let label64 = "g".repeat(64);
    assert!(is_target_host(&label63));
    assert!(!is_target_host(&label64));
    assert!(is_target_host(&"a".repeat(64)), "all hex digits: the address branch has no label limit");
    assert!(!is_target_host(&"a".repeat(254)));
    assert!(is_target_host(&format!("{label63}.{label63}.{label63}.{}", "g".repeat(61)))); // 253
    assert!(!is_target_host(&format!("{label63}.{label63}.{label63}.{}", "g".repeat(62)))); // 254
    // "." and ".." match the address branch of the regular expression (hex digits, `:` and `.`).
    for host in [
        "localhost",
        "a",
        "_dmarc.example.com",
        "example.com.",
        "xn--bcher-kva.example",
        "fe80::1",
        "A.B",
        "0a",
        "1.2.3.4",
        "a-",
        "a_-.b-",
        ".",
        "..",
    ] {
        assert!(is_target_host(host), "{host}");
    }
    for host in ["", "a b", "a/b", "-", "a.-b", "example.com\n", "host:80", "ünï.com", "[::1]", "a@b", ".com", "a..zz"]
    {
        assert!(!is_target_host(host), "{host:?}");
    }
}

#[test]
fn data_frames_carry_a_big_endian_stream_id() {
    assert_eq!(encode_data(1, b"hi").unwrap(), vec![0, 0, 0, 1, b'h', b'i']);
    assert_eq!(encode_data(0x0102_0304, b"x").unwrap(), vec![1, 2, 3, 4, b'x']);
    assert_eq!(decode_data(&[0, 0, 1, 0, 9, 9]).unwrap(), (256, &[9u8, 9][..]));
    assert!(encode_data(0, b"x").is_err());
    assert!(encode_data(1, b"").is_err());
    assert!(encode_data(1, &vec![0; MAX_DATA_BYTES + 1]).is_err());
    assert!(encode_data(1, &vec![0; MAX_DATA_BYTES]).is_ok());
    assert!(decode_data(&[0, 0, 0, 1]).is_err(), "no payload");
    assert!(decode_data(&[0, 0, 0, 0, 1]).is_err(), "stream 0");
    assert!(decode_data(&vec![1; 4 + MAX_DATA_BYTES + 1]).is_err());
    assert_eq!(decode_data(&[]).unwrap_err().to_string(), "Invalid browser egress data.");
}

/// Two muxes joined by two queues; the helper moves frames until both are quiet and gathers the events per side.
struct Pair {
    client: Mux,
    host: Mux,
    client_events: Vec<Event>,
    host_events: Vec<Event>,
    /// Every frame, in the order sent: (from client?, frame).
    wire: Vec<(bool, Frame)>,
}

impl Pair {
    fn new() -> Self {
        Self {
            client: Mux::new(Role::Client),
            host: Mux::new(Role::Host),
            client_events: Vec::new(),
            host_events: Vec::new(),
            wire: Vec::new(),
        }
    }

    /// `outputs` came from the client (`from_client`) or the host; deliver the frames and keep going.
    fn pump(&mut self, from_client: bool, outputs: Vec<Output>) {
        let mut queue = vec![(from_client, outputs)];
        while let Some((from_client, outputs)) = queue.pop() {
            for output in outputs {
                match output {
                    Output::Event(event) => {
                        if from_client {
                            self.client_events.push(event)
                        } else {
                            self.host_events.push(event)
                        }
                    }
                    Output::Send(frame) => {
                        self.wire.push((from_client, frame.clone()));
                        let replies = if from_client { self.host.receive(&frame) } else { self.client.receive(&frame) };
                        queue.insert(0, (!from_client, replies));
                    }
                }
            }
        }
    }

    fn client_do(&mut self, outputs: Vec<Output>) {
        self.pump(true, outputs);
    }

    fn host_do(&mut self, outputs: Vec<Output>) {
        self.pump(false, outputs);
    }
}

fn data_of(events: &[Event], id: u32) -> Vec<u8> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Data { stream_id, bytes } if *stream_id == id => Some(bytes.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn open_one(pair: &mut Pair) -> u32 {
    let (id, outputs) = pair.client.open("example.com", 443).unwrap();
    pair.client_do(outputs);
    assert!(pair.host_events.contains(&Event::Request { stream_id: id, host: "example.com".into(), port: 443 }));
    let accepted = pair.host.accept(id);
    pair.host_do(accepted);
    assert!(pair.client_events.contains(&Event::Opened { stream_id: id }));
    id
}

#[test]
fn a_stream_opens_and_moves_bytes_both_ways() {
    let mut pair = Pair::new();
    let id = open_one(&mut pair);
    assert_eq!(id, 1);
    let sent = pair.client.write(id, b"GET / HTTP/1.1\r\n\r\n");
    assert_eq!(sent.taken, 18);
    pair.client_do(sent.outputs);
    assert_eq!(data_of(&pair.host_events, id), b"GET / HTTP/1.1\r\n\r\n");
    let sent = pair.host.write(id, b"HTTP/1.1 200 OK\r\n\r\n");
    pair.host_do(sent.outputs);
    assert_eq!(data_of(&pair.client_events, id), b"HTTP/1.1 200 OK\r\n\r\n");
    // The reader takes the bytes: credit goes back.
    let credit = pair.host.consumed(id);
    assert_eq!(credit, vec![Output::Send(control(r#"{"type":"credit","streamId":1,"bytes":18}"#))]);
    pair.host_do(credit);
    assert!(pair.host.consumed(id).is_empty(), "nothing left to acknowledge");
    // Close from the client: the host sees the end of input and sends nothing back.
    let finish = pair.client.finish(id);
    pair.client_do(finish);
    assert!(pair.host_events.contains(&Event::EndOfInput { stream_id: id }));
    let before = pair.wire.len();
    let destroyed = pair.host.destroy(id);
    assert!(
        destroyed.iter().all(|output| matches!(output, Output::Event(_))),
        "the peer already closed: no `close` frame"
    );
    pair.host_do(destroyed);
    assert_eq!(pair.wire.len(), before);
    assert!(!pair.host.has_stream(id));
    let destroyed = pair.client.destroy(id);
    pair.client_do(destroyed);
    assert_eq!(pair.client.stream_count(), 0);
    assert!(pair.client.destroy(id).is_empty(), "destroy twice is a no-op");
}

#[test]
fn writes_are_cut_at_64_kib_and_wait_for_credit() {
    let mut pair = Pair::new();
    let id = open_one(&mut pair);
    let data: Vec<u8> = (0..300_000u32).map(|n| (n % 251) as u8).collect();
    let written = pair.client.write(id, &data);
    assert_eq!(written.taken, WINDOW_BYTES, "the credit is 256 KiB");
    let sizes: Vec<usize> = written
        .outputs
        .iter()
        .map(|output| match output {
            Output::Send(Frame::Data(frame)) => frame.len() - 4,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(sizes, vec![65_536, 65_536, 65_536, 65_536]);
    pair.client_do(written.outputs);
    assert_eq!(data_of(&pair.host_events, id), data[..WINDOW_BYTES]);
    assert_eq!(pair.client.write(id, &data[WINDOW_BYTES..]).taken, 0, "no credit left");
    // The host reader consumes: credit comes back and the writer goes on.
    let credit = pair.host.consumed(id);
    pair.host_do(credit);
    assert!(pair.client_events.contains(&Event::CreditAvailable { stream_id: id }));
    let rest = pair.client.write(id, &data[WINDOW_BYTES..]);
    assert_eq!(rest.taken, data.len() - WINDOW_BYTES);
    pair.client_do(rest.outputs);
    assert_eq!(data_of(&pair.host_events, id), data);
}

#[test]
fn data_over_the_window_is_a_violation() {
    let mut pair = Pair::new();
    let id = open_one(&mut pair);
    // The host never returns credit, so a peer that ignores the window overruns it.
    let mut failed = Vec::new();
    for _ in 0..5 {
        let frame = Frame::Data(encode_data(id, &vec![1; MAX_DATA_BYTES]).unwrap());
        failed = pair.host.receive(&frame);
    }
    assert!(failed.contains(&Output::Event(Event::Failed)));
    assert!(failed.contains(&Output::Event(Event::StreamClosed { stream_id: id })));
    assert!(pair.host.closed());
    assert!(pair.host.receive(&control(r#"{"type":"close","streamId":1}"#)).is_empty(), "a closed mux ignores frames");
}

#[test]
fn credit_over_the_window_is_a_violation() {
    let mut pair = Pair::new();
    let id = open_one(&mut pair);
    let out = pair.client.receive(&control(&format!(r#"{{"type":"credit","streamId":{id},"bytes":1}}"#)));
    assert!(out.contains(&Output::Event(Event::Failed)), "the credit was already full");
    // Credit for a stream that is gone is ignored.
    let mut fresh = Mux::new(Role::Client);
    assert!(fresh.receive(&control(r#"{"type":"credit","streamId":9,"bytes":5}"#)).is_empty());
}

#[test]
fn wrong_direction_and_bad_frames_fail_the_mux() {
    for (role, text) in [
        (Role::Client, r#"{"type":"open","streamId":1,"host":"a.com","port":80}"#),
        (Role::Host, r#"{"type":"opened","streamId":1}"#),
        (Role::Host, r#"{"type":"refused","streamId":1,"reason":"connect"}"#),
        (Role::Host, "not json"),
        (Role::Client, r#"{"type":"close"}"#),
    ] {
        let mut mux = Mux::new(role);
        assert_eq!(mux.receive(&control(text)), vec![Output::Event(Event::Failed)], "{role:?} {text}");
    }
    let mut host = Mux::new(Role::Host);
    assert_eq!(host.receive(&Frame::Data(vec![0, 0, 0, 0, 1])), vec![Output::Event(Event::Failed)]);
    let mut host = Mux::new(Role::Host);
    assert!(host.receive(&control(r#"{"type":"open","streamId":1,"host":"a.com","port":80}"#)).len() == 1);
    assert_eq!(
        host.receive(&control(r#"{"type":"open","streamId":1,"host":"a.com","port":80}"#)).last(),
        Some(&Output::Event(Event::Failed)),
        "stream id reused"
    );
    // Data and close for a stream that does not exist are ignored.
    let mut host = Mux::new(Role::Host);
    assert!(host.receive(&Frame::Data(encode_data(5, b"x").unwrap())).is_empty());
    assert!(host.receive(&control(r#"{"type":"close","streamId":5}"#)).is_empty());
    assert!(!host.closed());
}

#[test]
fn a_peer_can_refuse_an_open() {
    let mut pair = Pair::new();
    let (id, outputs) = pair.client.open("blocked.test", 80).unwrap();
    pair.client_do(outputs);
    let refused = pair.host.refuse(id, Refusal::Address);
    assert!(
        refused.iter().all(|o| !matches!(o, Output::Send(Frame::Control(t)) if t.contains("close"))),
        "no `close` after a refusal"
    );
    pair.host_do(refused);
    assert!(
        pair.client_events
            .contains(&Event::OpenFailed { stream_id: id, failure: OpenFailure::Refused(Refusal::Address) })
    );
    assert!(pair.client_events.contains(&Event::StreamClosed { stream_id: id }));
    assert_eq!(pair.client.stream_count(), 0);
    assert_eq!(pair.host.stream_count(), 0);
}

#[test]
fn an_aborted_open_sends_close() {
    let mut pair = Pair::new();
    let (id, outputs) = pair.client.open("slow.test", 80).unwrap();
    pair.client_do(outputs);
    let aborted = pair.client.cancel_open(id);
    assert!(aborted.contains(&Output::Event(Event::OpenFailed { stream_id: id, failure: OpenFailure::Closed })));
    assert!(aborted.contains(&Output::Send(control(r#"{"type":"close","streamId":1}"#))));
    assert!(pair.client.cancel_open(id).is_empty());
    pair.client_do(aborted);
    // The host still holds the request: the close ends its input.
    assert!(pair.host_events.contains(&Event::EndOfInput { stream_id: id }));
    // An `opened` that arrives after the abort is ignored.
    assert!(pair.client.receive(&control(r#"{"type":"opened","streamId":1}"#)).is_empty());
}

#[test]
fn a_close_before_opened_fails_the_open() {
    let mut pair = Pair::new();
    let (id, outputs) = pair.client.open("a.test", 1).unwrap();
    pair.client_do(outputs);
    let out = pair.client.receive(&control(&format!(r#"{{"type":"close","streamId":{id}}}"#)));
    assert!(out.contains(&Output::Event(Event::OpenFailed { stream_id: id, failure: OpenFailure::Closed })));
    assert!(out.contains(&Output::Event(Event::EndOfInput { stream_id: id })));
}

#[test]
fn the_stream_limit_holds_on_both_sides() {
    let mut pair = Pair::new();
    for _ in 0..MAX_STREAMS {
        let (_, outputs) = pair.client.open("a.test", 1).unwrap();
        pair.client_do(outputs);
    }
    assert_eq!(pair.client.open("a.test", 1).unwrap_err(), OpenFailure::Refused(Refusal::Streams));
    assert_eq!(pair.host.stream_count(), MAX_STREAMS);
    // A host that is full answers a new open with `refused streams` and no `close`.
    let out = pair
        .host
        .receive(&control(&format!(r#"{{"type":"open","streamId":{},"host":"a.test","port":1}}"#, MAX_STREAMS + 1)));
    assert_eq!(
        out,
        vec![Output::Send(control(&format!(
            r#"{{"type":"refused","streamId":{},"reason":"streams"}}"#,
            MAX_STREAMS + 1
        )))]
    );
    assert_eq!(pair.host.stream_count(), MAX_STREAMS);
}

#[test]
fn close_ends_pending_opens_and_every_stream() {
    let mut pair = Pair::new();
    let first = open_one(&mut pair);
    let (second, outputs) = pair.client.open("b.test", 2).unwrap();
    pair.client_do(outputs);
    let out = pair.client.close();
    assert_eq!(out[0], Output::Event(Event::OpenFailed { stream_id: second, failure: OpenFailure::Closed }));
    assert!(out.contains(&Output::Event(Event::StreamClosed { stream_id: first })));
    assert!(out.contains(&Output::Event(Event::StreamClosed { stream_id: second })));
    assert!(!out.contains(&Output::Event(Event::Failed)), "close is not a failure");
    assert!(pair.client.close().is_empty());
    assert_eq!(pair.client.open("c.test", 3).unwrap_err(), OpenFailure::Closed);
    assert!(pair.client.write(first, b"x").outputs.is_empty());
}

#[test]
fn a_failed_send_fails_the_mux_once() {
    let mut mux = Mux::new(Role::Client);
    let (_, _) = mux.open("a.test", 1).unwrap();
    let out = mux.send_failed();
    assert_eq!(out.iter().filter(|o| **o == Output::Event(Event::Failed)).count(), 1);
    assert!(mux.send_failed().is_empty());
}
