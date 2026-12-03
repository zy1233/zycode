//! Splits Gemini's `<thought>…</thought>` text out of OpenAI-compatible `delta.content`
//! (`pi_agent_core/adapters/openai_reasoning.py`, `ThoughtTagSplitter`).
//!
//! Google's OpenAI-compatible endpoint streams thoughts inside `delta.content` with a leading
//! `<thought>` tag (and `extra_content.google.thought: true` on thought chunks), often with
//! `</thought>` and the first answer token in one chunk. At most 16 leading whitespace
//! characters wait for a `<thought>` that may follow.

const OPEN: &str = "<thought>";
const CLOSE: &str = "</thought>";
const MAX_LEADING_WS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Init,
    InThought,
    AfterThought,
    Plain,
}

#[derive(Debug)]
pub struct ThoughtTagSplitter {
    parse_tags: bool,
    state: State,
    buf: String,
    saw_google_thought: bool,
    has_open_tag: bool,
}

/// Length of the longest non-empty prefix of `tag` at the end of `text`.
fn partial_tag_suffix_len(text: &str, tag: &str) -> usize {
    let max = text.len().min(tag.len() - 1);
    (1..=max)
        .rev()
        .find(|&n| text.ends_with(&tag[..n]))
        .unwrap_or(0)
}

impl ThoughtTagSplitter {
    pub fn new(parse_tags: bool) -> Self {
        Self {
            parse_tags,
            state: State::Init,
            buf: String::new(),
            saw_google_thought: false,
            has_open_tag: false,
        }
    }

    /// One text delta in; `(thinking, text)` out.
    pub fn feed(&mut self, text: &str, is_google_thought: bool) -> (String, String) {
        if matches!(self.state, State::Plain | State::AfterThought) {
            if !is_google_thought {
                return (String::new(), text.to_string());
            }
            self.state = State::Init;
            self.buf.clear();
            self.saw_google_thought = true;
            self.has_open_tag = false;
        }
        if self.state != State::Init {
            return self.consume_in_thought(text, is_google_thought);
        }
        if is_google_thought {
            self.saw_google_thought = true;
        }
        if text.is_empty() {
            return (String::new(), String::new());
        }
        if !self.parse_tags && !self.saw_google_thought {
            self.state = State::Plain;
            return (String::new(), text.to_string());
        }
        let buf = std::mem::take(&mut self.buf) + text;
        let stripped = buf.trim_start_matches([' ', '\t', '\r', '\n']);
        let ws_len = buf.chars().count() - stripped.chars().count();
        if stripped.is_empty() {
            if ws_len <= MAX_LEADING_WS {
                self.buf = buf;
                return (String::new(), String::new());
            }
            if !self.saw_google_thought {
                return (String::new(), buf);
            }
        } else if let Some(rest) = stripped.strip_prefix(OPEN) {
            let rest = rest.to_string();
            self.state = State::InThought;
            self.has_open_tag = true;
            return self.consume_in_thought(&rest, is_google_thought);
        } else if OPEN.starts_with(stripped) {
            self.buf = buf;
            return (String::new(), String::new());
        }
        if self.saw_google_thought {
            self.state = State::InThought;
            self.has_open_tag = false;
            return self.consume_in_thought(&buf, is_google_thought);
        }
        self.state = State::Plain;
        (String::new(), buf)
    }

    fn consume_in_thought(&mut self, text: &str, is_google_thought: bool) -> (String, String) {
        if !self.has_open_tag {
            if is_google_thought {
                return (text.to_string(), String::new());
            }
            self.state = State::AfterThought;
            return (String::new(), text.to_string());
        }
        let buf = std::mem::take(&mut self.buf) + text;
        if let Some(end) = buf.find(CLOSE) {
            self.state = State::AfterThought;
            self.has_open_tag = false;
            return (buf[..end].to_string(), buf[end + CLOSE.len()..].to_string());
        }
        let keep = partial_tag_suffix_len(&buf, CLOSE);
        if keep > 0 {
            let cut = buf.len() - keep;
            self.buf = buf[cut..].to_string();
            return (buf[..cut].to_string(), String::new());
        }
        (buf, String::new())
    }

    /// What waits in the buffer, at the end of the stream or before tool calls.
    pub fn flush(&mut self) -> (String, String) {
        if self.buf.is_empty() {
            return (String::new(), String::new());
        }
        let leftover = std::mem::take(&mut self.buf);
        if self.state == State::InThought || (self.state == State::Init && self.saw_google_thought)
        {
            return (leftover, String::new());
        }
        self.state = State::Plain;
        (String::new(), leftover)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(chunks: &[&str]) -> (String, String) {
        let mut s = ThoughtTagSplitter::new(true);
        let (mut t, mut x) = (String::new(), String::new());
        for c in chunks {
            let (a, b) = s.feed(c, false);
            t += &a;
            x += &b;
        }
        let (a, b) = s.flush();
        (t + &a, x + &b)
    }

    #[test]
    fn splits_tags_across_chunks() {
        assert_eq!(
            run(&["  <thou", "ght>plan", " it</tho", "ught>Answer", " here"]),
            ("plan it".into(), "Answer here".into())
        );
        assert_eq!(run(&["plain text"]), ("".into(), "plain text".into()));
        assert_eq!(run(&["<", "b>bold"]), ("".into(), "<b>bold".into()));
    }

    #[test]
    fn google_thought_flag_without_tags() {
        let mut s = ThoughtTagSplitter::new(false);
        assert_eq!(s.feed("thinking", true), ("thinking".into(), "".into()));
        assert_eq!(s.feed("answer", false), ("".into(), "answer".into()));
    }
}
