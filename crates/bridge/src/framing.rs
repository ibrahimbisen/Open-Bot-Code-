//! Newline-delimited frames with a size limit.
//!
//! A line longer than the limit is skipped to its newline and reported as `TooLong`,
//! so one bad frame does not end the connection and memory use stays bounded.
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

/// How many bytes of a line over the limit are kept (see [`Frame::TooLong`]).
pub const HEAD_BYTES: usize = 64;

#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    /// One line without the newline (and without a trailing `\r`).
    Line(Vec<u8>),
    /// A line over the limit. `skipped` is how many bytes were dropped; `head` keeps the first [`HEAD_BYTES`] of them,
    /// enough to read the request id that `JSON.stringify` writes first.
    TooLong { skipped: usize, head: Vec<u8> },
    Eof,
}

pub async fn read_frame<R: AsyncBufRead + Unpin>(reader: &mut R, max: usize) -> std::io::Result<Frame> {
    let mut line: Vec<u8> = Vec::new();
    let mut head: Vec<u8> = Vec::new();
    let mut total = 0usize;
    let mut overflow = false;
    loop {
        let (consumed, done) = {
            let available = reader.fill_buf().await?;
            if available.is_empty() {
                // End of input. Keep a final line that has no newline.
                return Ok(if overflow {
                    Frame::TooLong { skipped: total, head }
                } else if line.is_empty() {
                    Frame::Eof
                } else {
                    Frame::Line(strip_cr(line))
                });
            }
            let newline = available.iter().position(|b| *b == b'\n');
            let take = newline.unwrap_or(available.len());
            total += take;
            if overflow {
                let room = HEAD_BYTES.saturating_sub(head.len());
                head.extend_from_slice(&available[..take.min(room)]);
            } else if line.len() + take > max {
                overflow = true;
                head = line[..line.len().min(HEAD_BYTES)].to_vec();
                line = Vec::new();
                let room = HEAD_BYTES - head.len();
                head.extend_from_slice(&available[..take.min(room)]);
            } else {
                line.extend_from_slice(&available[..take]);
            }
            (newline.map_or(take, |n| n + 1), newline.is_some())
        };
        reader.consume(consumed);
        if done {
            return Ok(if overflow { Frame::TooLong { skipped: total, head } } else { Frame::Line(strip_cr(line)) });
        }
    }
}

fn strip_cr(mut line: Vec<u8>) -> Vec<u8> {
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    async fn frames(input: &[u8], max: usize, capacity: usize) -> Vec<Frame> {
        let mut reader = BufReader::with_capacity(capacity, input);
        let mut out = Vec::new();
        loop {
            let frame = read_frame(&mut reader, max).await.unwrap();
            let end = frame == Frame::Eof;
            out.push(frame);
            if end {
                return out;
            }
        }
    }

    #[tokio::test]
    async fn splits_lines() {
        let got = frames(b"{\"a\":1}\n{\"b\":2}\r\n\n", 100, 64).await;
        assert_eq!(got, vec![Frame::Line(b"{\"a\":1}".to_vec()), Frame::Line(b"{\"b\":2}".to_vec()), Frame::Line(vec![]), Frame::Eof]);
    }

    #[tokio::test]
    async fn joins_lines_split_across_reads() {
        let got = frames(b"abcdefghij\nklm\n", 100, 3).await;
        assert_eq!(got, vec![Frame::Line(b"abcdefghij".to_vec()), Frame::Line(b"klm".to_vec()), Frame::Eof]);
    }

    #[tokio::test]
    async fn skips_a_long_line_and_continues() {
        let got = frames(b"0123456789\nok\n", 4, 3).await;
        assert_eq!(got, vec![Frame::TooLong { skipped: 10, head: b"0123456789".to_vec() }, Frame::Line(b"ok".to_vec()), Frame::Eof]);
    }

    #[tokio::test]
    async fn keeps_a_last_line_without_newline() {
        let got = frames(b"a\nlast", 100, 64).await;
        assert_eq!(got, vec![Frame::Line(b"a".to_vec()), Frame::Line(b"last".to_vec()), Frame::Eof]);
    }

    #[tokio::test]
    async fn a_line_at_the_limit_is_accepted() {
        let got = frames(b"abcd\nabcde\n", 4, 64).await;
        assert_eq!(got, vec![Frame::Line(b"abcd".to_vec()), Frame::TooLong { skipped: 5, head: b"abcde".to_vec() }, Frame::Eof]);
    }

    #[tokio::test]
    async fn a_long_line_keeps_its_first_bytes() {
        let mut input = br#"{"id":42,"method":"echo","params":""#.to_vec();
        input.extend(std::iter::repeat_n(b'x', 1000));
        input.extend_from_slice(b"\"}\nnext\n");
        for capacity in [1, 7, 64, 4096] {
            let got = frames(&input, 100, capacity).await;
            let Frame::TooLong { skipped, head } = &got[0] else { panic!("{got:?}") };
            assert_eq!(*skipped, input.len() - 6, "capacity {capacity}");
            assert_eq!(head.as_slice(), &input[..HEAD_BYTES], "capacity {capacity}");
            assert_eq!(got[1], Frame::Line(b"next".to_vec()));
        }
        // A last line over the limit without a newline keeps its head too.
        let got = frames(b"0123456789", 4, 3).await;
        assert_eq!(got, vec![Frame::TooLong { skipped: 10, head: b"0123456789".to_vec() }, Frame::Eof]);
    }
}
