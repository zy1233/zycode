//! A server-sent events decoder: bytes in, `data:` payloads out.

/// Collects bytes and yields the data of each complete event.
#[derive(Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
    data: Vec<String>,
}

impl SseDecoder {
    /// Feed bytes; returns the data of every event completed by them.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some(pos) = self.buffer.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line[..line.len() - 1]);
            let line = line.strip_suffix('\r').unwrap_or(&line);
            if line.is_empty() {
                if !self.data.is_empty() {
                    events.push(std::mem::take(&mut self.data).join("\n"));
                }
            } else if let Some(rest) = line.strip_prefix("data:") {
                self.data
                    .push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            }
            // `event:`, `id:`, `retry:` and comments are not used by the providers here.
        }
        events
    }

    /// The data of an event that the stream ended without a blank line after.
    pub fn finish(&mut self) -> Option<String> {
        if !self.buffer.is_empty() {
            let rest = std::mem::take(&mut self.buffer);
            let _ = self.feed(&rest);
            // With "\r" left, this line end makes the blank line, and `feed` gives the event.
            if let Some(event) = self.feed(b"\n").pop() {
                return Some(event);
            }
        }
        if self.data.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.data).join("\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_events_across_chunks() {
        let mut d = SseDecoder::default();
        assert!(d.feed(b"data: {\"a\"").is_empty());
        assert_eq!(
            d.feed(b":1}\r\n\r\ndata: [DONE]\n\n"),
            ["{\"a\":1}", "[DONE]"]
        );
        assert_eq!(d.feed(b": comment\n\ndata: x"), Vec::<String>::new());
        assert_eq!(d.finish().as_deref(), Some("x"));
    }

    /// The stream can end at each byte after the text of the `data:` line. The end inside the
    /// CR LF of the blank line is the one where the last line end completes the event.
    #[test]
    fn an_event_is_kept_wherever_the_stream_ends() {
        let whole = "data: x\r\n\r\n";
        for end in "data: x".len()..=whole.len() {
            let mut d = SseDecoder::default();
            let mut events = d.feed(&whole.as_bytes()[..end]);
            events.extend(d.finish());
            assert_eq!(events, ["x"], "the stream ended after {:?}", &whole[..end]);
            assert_eq!(d.finish(), None);
        }
    }
}
