//! The body of an answer: decoded as its `Content-Encoding` says (gzip, deflate), and read up
//! to a size only (`fetch_url.py` `_read_capped`; httpx's decoders).

use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use zycode_core::sync::LockExt as _;

use bytes::Bytes;
use flate2::write::{DeflateDecoder, GzDecoder, ZlibDecoder};
use futures::StreamExt;
use futures::stream::BoxStream;

use crate::net::NetError;

struct State {
    buf: Vec<u8>,
    cap: usize,
    /// More bytes came than the cap allows.
    full: bool,
}

/// Takes bytes up to the cap; the first byte past it is an error that stops the decoders.
#[derive(Clone)]
struct Capped(Arc<Mutex<State>>);

impl Write for Capped {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        let mut state = self.0.lock_ignore_poison();
        let room = state.cap - state.buf.len();
        if room == 0 {
            state.full = true;
            return Err(io::Error::other("the body is longer than the limit"));
        }
        let n = room.min(data.len());
        state.buf.extend_from_slice(&data[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// httpx's `DeflateDecoder`: zlib-wrapped data, or (when the first bytes are not a zlib
/// header) raw deflate.
enum Deflate<W: Write> {
    Undecided(Vec<u8>, Option<W>),
    Zlib(ZlibDecoder<W>),
    Raw(DeflateDecoder<W>),
}

impl<W: Write> Deflate<W> {
    fn decide(&mut self) -> io::Result<()> {
        if let Deflate::Undecided(head, inner) = self {
            let zlib = head.len() >= 2
                && head[0] & 0x0F == 8
                && head[0] >> 4 <= 7
                && (u16::from(head[0]) * 256 + u16::from(head[1])) % 31 == 0;
            let head = std::mem::take(head);
            let inner = inner.take().expect("decided once");
            *self = if zlib {
                Deflate::Zlib(ZlibDecoder::new(inner))
            } else {
                Deflate::Raw(DeflateDecoder::new(inner))
            };
            self.write_all(&head)?;
        }
        Ok(())
    }
}

impl<W: Write> Write for Deflate<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match self {
            Deflate::Undecided(head, _) => {
                head.extend_from_slice(data);
                if head.len() >= 2 {
                    self.decide()?;
                }
                Ok(data.len())
            }
            Deflate::Zlib(d) => d.write(data),
            Deflate::Raw(d) => d.write(data),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.decide()?;
        match self {
            Deflate::Undecided(..) => Ok(()),
            Deflate::Zlib(d) => d.flush(),
            Deflate::Raw(d) => d.flush(),
        }
    }
}

/// The decoders for a `Content-Encoding` value, the last one listed first. An encoding that is
/// not known is skipped, as httpx skips it.
fn decoders(content_encoding: Option<&str>, sink: Capped) -> Box<dyn Write + Send> {
    let mut writer: Box<dyn Write + Send> = Box::new(sink);
    for value in content_encoding.unwrap_or("").split(',') {
        writer = match value.trim().to_ascii_lowercase().as_str() {
            "gzip" => Box::new(GzDecoder::new(writer)),
            "deflate" => Box::new(Deflate::Undecided(Vec::new(), Some(writer))),
            _ => writer,
        };
    }
    writer
}

/// Read the body, decoded, stopping at `cap` bytes rather than reading it to the end. The
/// second value says whether there was more.
pub async fn read_capped(
    mut body: BoxStream<'static, Result<Bytes, NetError>>,
    content_encoding: Option<&str>,
    cap: usize,
) -> Result<(Vec<u8>, bool), NetError> {
    let state = Arc::new(Mutex::new(State {
        buf: Vec::new(),
        cap,
        full: false,
    }));
    let take = |state: &Arc<Mutex<State>>| {
        let mut state = state.lock_ignore_poison();
        (std::mem::take(&mut state.buf), state.full)
    };
    let mut writer = decoders(content_encoding, Capped(state.clone()));
    while let Some(chunk) = body.next().await {
        let chunk = chunk?;
        if let Err(error) = writer.write_all(&chunk) {
            let (buf, full) = take(&state);
            if full {
                return Ok((buf, true));
            }
            return Err(NetError::Failed(format!(
                "the body cannot be decoded: {error}"
            )));
        }
    }
    let flushed = writer.flush();
    drop(writer);
    let (buf, full) = take(&state);
    match flushed {
        Ok(()) => Ok((buf, full)),
        Err(_) if full => Ok((buf, true)),
        Err(error) => Err(NetError::Failed(format!(
            "the body cannot be decoded: {error}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};

    fn chunks(data: &[u8], size: usize) -> BoxStream<'static, Result<Bytes, NetError>> {
        let parts: Vec<Result<Bytes, NetError>> = data
            .chunks(size)
            .map(|c| Ok(Bytes::copy_from_slice(c)))
            .collect();
        futures::stream::iter(parts).boxed()
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut e = GzEncoder::new(Vec::new(), Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    #[tokio::test]
    async fn plain_bytes_are_cut_at_the_cap() {
        let (body, cut) = read_capped(chunks(&[b'x'; 2500], 100), None, 1000)
            .await
            .unwrap();
        assert_eq!(body.len(), 1000);
        assert!(cut);
        let (body, cut) = read_capped(chunks(&[b'y'; 1000], 100), None, 1000)
            .await
            .unwrap();
        assert_eq!(body.len(), 1000);
        assert!(!cut);
    }

    #[tokio::test]
    async fn gzip_and_both_kinds_of_deflate_are_decoded() {
        let text = "hello, world\n".repeat(1000);
        let (body, cut) = read_capped(chunks(&gzip(text.as_bytes()), 7), Some("GZIP"), 1 << 20)
            .await
            .unwrap();
        assert_eq!(body, text.as_bytes());
        assert!(!cut);

        let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
        z.write_all(text.as_bytes()).unwrap();
        let (body, _) = read_capped(chunks(&z.finish().unwrap(), 1), Some("deflate"), 1 << 20)
            .await
            .unwrap();
        assert_eq!(body, text.as_bytes());

        let mut d = DeflateEncoder::new(Vec::new(), Compression::default());
        d.write_all(text.as_bytes()).unwrap();
        let (body, _) = read_capped(chunks(&d.finish().unwrap(), 5), Some("deflate"), 1 << 20)
            .await
            .unwrap();
        assert_eq!(body, text.as_bytes());
    }

    #[tokio::test]
    async fn a_compressed_body_is_cut_after_decoding() {
        let data = vec![b'z'; 3 << 20];
        let (body, cut) = read_capped(chunks(&gzip(&data), 4096), Some("gzip"), 1 << 20)
            .await
            .unwrap();
        assert_eq!(body.len(), 1 << 20);
        assert!(cut);
    }

    #[tokio::test]
    async fn encodings_are_undone_last_first_and_unknown_ones_skipped() {
        let mut d = DeflateEncoder::new(Vec::new(), Compression::default());
        d.write_all(&gzip(b"two layers")).unwrap();
        let (body, _) = read_capped(
            chunks(&d.finish().unwrap(), 3),
            Some("gzip, br, deflate"),
            100,
        )
        .await
        .unwrap();
        assert_eq!(body, b"two layers");
    }

    #[tokio::test]
    async fn a_broken_body_is_a_failure() {
        let result = read_capped(chunks(b"not gzip at all", 4), Some("gzip"), 100).await;
        assert!(matches!(result, Err(NetError::Failed(m)) if m.contains("cannot be decoded")));
    }
}
