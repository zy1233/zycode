//! The small `bash` reader of the rules: the comment test, the lexer and the parser
//! (`may_hold_comment`, `_lex`, `_lex_redirect` and `_parse` of `pi-python`).
//!
//! It is not a shell: where the shell and this reader could read a command in two ways, the
//! reader refuses (a floor ASK). Indexes count characters, as Python's do.

use crate::pyuni;
use crate::reasons::Reason;
use crate::rules::{Env, R, floor};

/// One word of a command after quotes and the known expansions.
#[derive(Clone, Debug, Default)]
pub(crate) struct Word {
    pub(crate) text: String,
    pub(crate) quoted: bool,
    pub(crate) glob: bool,
    /// Holds the start folder in place of `$PWD`, which a later `cd` changes.
    pub(crate) pwd: bool,
}

impl Word {
    pub(crate) fn plain(text: &str) -> Self {
        Word {
            text: text.to_string(),
            ..Word::default()
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Tok {
    Word(Word),
    Op(String),
    Redir(String),
}

const COMMENT_BREAKS: &str = ";&|()<>";
const SPECIAL_PARAMS: &str = "?$!@*#-0123456789";

fn find(c: &[char], ch: char, from: usize) -> Option<usize> {
    (from..c.len()).find(|&i| c[i] == ch)
}

fn starts_at(c: &[char], i: usize, text: &str) -> bool {
    (i..).zip(text.chars()).all(|(k, t)| c.get(k) == Some(&t))
}

/// `\$\{(?!#?[A-Za-z_][A-Za-z0-9_]*\})` at `i`: a `${` with more than a name in it.
fn brace_with_more_than_a_name(c: &[char], i: usize) -> bool {
    if !starts_at(c, i, "${") {
        return false;
    }
    let mut k = i + 2;
    if c.get(k) == Some(&'#') {
        k += 1;
    }
    if !c
        .get(k)
        .is_some_and(|&ch| ch.is_ascii_alphabetic() || ch == '_')
    {
        return true;
    }
    k += 1;
    while c
        .get(k)
        .is_some_and(|&ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        k += 1;
    }
    c.get(k) != Some(&'}')
}

/// `_NESTED_TEXT` at `i`: the start of a text that the shell reads by rules of its own.
fn nested_text(c: &[char], i: usize) -> bool {
    (c[i] == '$' && c.get(i + 1).is_some_and(|ch| "([\'\"".contains(*ch)))
        || c[i] == '`'
        || starts_at(c, i, "<<")
        || starts_at(c, i, "<(")
        || starts_at(c, i, ">(")
        || brace_with_more_than_a_name(c, i)
}

/// `_NESTED_TEXT_IN_QUOTES` at `i`.
fn nested_text_in_quotes(c: &[char], i: usize) -> bool {
    (c[i] == '$' && c.get(i + 1).is_some_and(|ch| "([".contains(*ch)))
        || c[i] == '`'
        || brace_with_more_than_a_name(c, i)
}

/// Whether `command` may hold a shell comment (a `#` that starts a word outside quotes). It may
/// say yes too often; it must never say no where the shell or the lexer sees a comment.
pub fn may_hold_comment(command: &str) -> bool {
    let c: Vec<char> = command.chars().collect();
    let n = c.len();
    let mut i = 0;
    let mut word_start = true;
    while i < n {
        let ch = c[i];
        if ch == '\\' {
            if i + 1 >= n || c[i + 1] == '\n' {
                return true;
            }
            i += 2;
            word_start = false;
        } else if ch == '\'' {
            match find(&c, '\'', i + 1) {
                None => return true,
                Some(end) => i = end + 1,
            }
            word_start = false;
        } else if ch == '"' {
            i += 1;
            while i < n && c[i] != '"' {
                if c[i] == '\\' {
                    i += 2;
                } else if nested_text_in_quotes(&c, i) {
                    return true;
                } else {
                    i += 1;
                }
            }
            if i >= n {
                return true;
            }
            i += 1;
            word_start = false;
        } else if ch == '#' {
            if word_start {
                return true;
            }
            i += 1;
        } else {
            if "$`<>".contains(ch) && nested_text(&c, i) {
                return true;
            }
            word_start = pyuni::is_space(ch) || COMMENT_BREAKS.contains(ch);
            i += 1;
        }
    }
    false
}

struct Lexer<'e, 'a> {
    env: &'e Env<'a>,
    c: Vec<char>,
    toks: Vec<Tok>,
    buf: String,
    in_word: bool,
    quoted: bool,
    glob: bool,
    pwd: bool,
    /// One entry per open unquoted `{` of the word: has a `,` or `..` in it.
    braces: Vec<bool>,
}

impl Lexer<'_, '_> {
    fn flush(&mut self) {
        if self.in_word {
            let word = Word {
                text: std::mem::take(&mut self.buf),
                quoted: self.quoted,
                glob: self.glob,
                pwd: self.pwd,
            };
            self.toks.push(Tok::Word(word));
        }
        self.buf.clear();
        self.in_word = false;
        self.quoted = false;
        self.glob = false;
        self.pwd = false;
        self.braces.clear();
    }

    /// Outside quotes the shell splits the value at spaces and expands a glob in it.
    fn known(&self, value: &str, end: usize, in_dq: bool) -> R<(String, usize)> {
        if !in_dq
            && value
                .chars()
                .any(|ch| pyuni::is_space(ch) || "*?[".contains(ch))
        {
            return floor(Reason::Unclear, "bash.unclear.expansion_split");
        }
        Ok((value.to_string(), end))
    }

    /// The expansion at `c[index] == '$'`. Only `$HOME` and `$PWD` are known.
    fn dollar(&mut self, index: usize, in_dq: bool) -> R<(String, usize)> {
        let c = &self.c;
        let nxt = c.get(index + 1).copied();
        match nxt {
            Some('(') => return floor(Reason::HiddenCommand, "bash.hidden.subst"),
            Some('[') => return floor(Reason::Unclear, "bash.unclear.expansion"),
            Some('\'') if !in_dq => return floor(Reason::HiddenCommand, "bash.hidden.ansi_c"),
            Some('"') if !in_dq => return floor(Reason::HiddenCommand, "bash.hidden.locale_quote"),
            _ => {}
        }
        if nxt == Some('{') {
            let close = find(c, '}', index + 2);
            let name: String =
                close.map_or(String::new(), |end| c[index + 2..end].iter().collect());
            let end = close.map_or(0, |end| end + 1);
            if name == "HOME" {
                return self.known(&self.env.home.clone(), end, in_dq);
            }
            if name == "PWD" {
                self.pwd = true;
                return self.known(&self.env.cwd.clone(), end, in_dq);
            }
            return floor(Reason::Unclear, "bash.unclear.expansion");
        }
        if let Some(first) = nxt
            && (first.is_ascii_alphabetic() || first == '_')
        {
            let mut end = index + 2;
            while c
                .get(end)
                .is_some_and(|&ch| ch.is_ascii_alphanumeric() || ch == '_')
            {
                end += 1;
            }
            let name: String = c[index + 1..end].iter().collect();
            if name == "HOME" {
                return self.known(&self.env.home.clone(), end, in_dq);
            }
            if name == "PWD" {
                self.pwd = true;
                return self.known(&self.env.cwd.clone(), end, in_dq);
            }
            return floor(Reason::Unclear, "bash.unclear.variable");
        }
        if nxt.is_some_and(|ch| SPECIAL_PARAMS.contains(ch)) {
            return floor(Reason::Unclear, "bash.unclear.special_param");
        }
        Ok(("$".to_string(), index + 1))
    }

    fn run(&mut self) -> R<()> {
        let n = self.c.len();
        let mut i = 0;
        while i < n {
            let ch = self.c[i];
            if ch == ' ' || ch == '\t' {
                self.flush();
                i += 1;
            } else if ch == '\n' {
                self.flush();
                self.toks.push(Tok::Op(";".into()));
                i += 1;
            } else if ch == '#' && !self.in_word {
                while i < n && self.c[i] != '\n' {
                    i += 1;
                }
            } else if ch == '\\' {
                if i + 1 >= n || self.c[i + 1] == '\n' {
                    return floor(Reason::Unclear, "bash.unclear.continuation");
                }
                self.buf.push(self.c[i + 1]);
                self.in_word = true;
                self.quoted = true;
                i += 2;
            } else if ch == '\'' {
                let Some(close) = find(&self.c, '\'', i + 1) else {
                    return floor(Reason::Unclear, "bash.unclear.quote");
                };
                let text: String = self.c[i + 1..close].iter().collect();
                self.buf.push_str(&text);
                self.in_word = true;
                self.quoted = true;
                i = close + 1;
            } else if ch == '"' {
                i += 1;
                self.in_word = true;
                self.quoted = true;
                loop {
                    if i >= n {
                        return floor(Reason::Unclear, "bash.unclear.quote");
                    }
                    let c = self.c[i];
                    if c == '"' {
                        i += 1;
                        break;
                    }
                    if c == '\\' {
                        let nxt = self.c.get(i + 1).copied();
                        let Some(nxt) = nxt.filter(|&x| x != '\n') else {
                            return floor(Reason::Unclear, "bash.unclear.continuation");
                        };
                        if "$`\"\\".contains(nxt) {
                            self.buf.push(nxt);
                        } else {
                            self.buf.push(c);
                            self.buf.push(nxt);
                        }
                        i += 2;
                    } else if c == '`' {
                        return floor(Reason::HiddenCommand, "bash.hidden.backtick");
                    } else if c == '$' {
                        let (text, next) = self.dollar(i, true)?;
                        self.buf.push_str(&text);
                        i = next;
                    } else {
                        self.buf.push(c);
                        i += 1;
                    }
                }
            } else if ch == '`' {
                return floor(Reason::HiddenCommand, "bash.hidden.backtick");
            } else if ch == '$' {
                let (text, next) = self.dollar(i, false)?;
                self.buf.push_str(&text);
                self.in_word = true;
                i = next;
            } else if ch == '~' && !self.in_word {
                let nxt = self.c.get(i + 1).copied();
                if nxt.is_none_or(|x| " \t\n/\\;&|<>".contains(x)) {
                    let home = self.env.home.clone();
                    self.buf.push_str(&home);
                    self.in_word = true;
                    self.quoted = true; // a path now, never an option or a glob
                    i += 1;
                } else {
                    return floor(Reason::Unclear, "bash.unclear.tilde");
                }
            } else if ch == '<' || ch == '>' {
                let fd_prefix = self.in_word && !self.quoted && pyuni::is_digit_str(&self.buf);
                if fd_prefix {
                    self.buf.clear();
                    self.in_word = false;
                } else {
                    self.flush();
                }
                i = lex_redirect(&self.c, i, &mut self.toks)?;
            } else if ch == '&' && starts_at(&self.c, i, "&>") {
                self.flush();
                let op = if starts_at(&self.c, i, "&>>") {
                    "&>>"
                } else {
                    "&>"
                };
                self.toks.push(Tok::Redir(op.into()));
                i += op.len();
            } else if ch == '|' || ch == '&' || ch == ';' {
                self.flush();
                if ch == ';' && starts_at(&self.c, i, ";;") {
                    return floor(Reason::Unclear, "bash.unclear.case");
                }
                let op = ["&&", "||", "|&"]
                    .into_iter()
                    .find(|two| starts_at(&self.c, i, two))
                    .map_or_else(|| ch.to_string(), str::to_string);
                i += op.chars().count();
                self.toks.push(Tok::Op(op));
            } else if ch == '(' || ch == ')' {
                return floor(Reason::Unclear, "bash.unclear.group");
            } else if ch == '{' {
                self.braces.push(false);
                self.buf.push(ch);
                self.in_word = true;
                i += 1;
            } else if ch == '}' {
                // A closed group with an unquoted `,` or `..` in it is a brace expansion.
                if self.braces.pop() == Some(true) {
                    return floor(Reason::Unclear, "bash.unclear.brace");
                }
                self.buf.push(ch);
                self.in_word = true;
                i += 1;
            } else if !self.braces.is_empty() && (ch == ',' || starts_at(&self.c, i, "..")) {
                if let Some(last) = self.braces.last_mut() {
                    *last = true;
                }
                let step = if ch == ',' { 1 } else { 2 };
                let text: String = self.c[i..i + step].iter().collect();
                self.buf.push_str(&text);
                self.in_word = true;
                i += step;
            } else {
                if "*?[".contains(ch) {
                    self.glob = true;
                }
                self.buf.push(ch);
                self.in_word = true;
                i += 1;
            }
        }
        self.flush();
        Ok(())
    }
}

/// `_FD_DUP` at `j`: `(\d+|-)(?=[\s;&|)<>]|$)`; the end of the match.
fn fd_dup(c: &[char], j: usize) -> Option<usize> {
    let end = if c.get(j).is_some_and(|&ch| pyuni::is_decimal(ch)) {
        let mut k = j;
        while c.get(k).is_some_and(|&ch| pyuni::is_decimal(ch)) {
            k += 1;
        }
        k
    } else if c.get(j) == Some(&'-') {
        j + 1
    } else {
        return None;
    };
    let ends = match c.get(end) {
        None => true,
        Some(&ch) => pyuni::is_space(ch) || ";&|)<>".contains(ch),
    };
    ends.then_some(end)
}

fn lex_redirect(c: &[char], i: usize, toks: &mut Vec<Tok>) -> R<usize> {
    if starts_at(c, i, "<<") || starts_at(c, i, "<(") || starts_at(c, i, ">(") {
        return floor(Reason::HiddenCommand, "bash.hidden.heredoc_or_procsub");
    }
    let Some(mut op) = [">>", ">|", ">&", "<&", "<>", ">", "<"]
        .into_iter()
        .find(|op| starts_at(c, i, op))
    else {
        return floor(Reason::Unclear, "bash.unclear.redirect");
    };
    let after = i + op.len();
    if op == ">&" || op == "<&" {
        if let Some(end) = fd_dup(c, after) {
            toks.push(Tok::Redir("dup".into()));
            return Ok(end);
        }
        op = if op == ">&" { ">" } else { "<" };
    }
    let op = if op == ">|" || op == "<>" { ">" } else { op };
    toks.push(Tok::Redir(op.into()));
    Ok(after)
}

/// The tokens of `command`.
pub(crate) fn lex(command: &str, env: &Env) -> R<Vec<Tok>> {
    let mut lexer = Lexer {
        env,
        c: command.chars().collect(),
        toks: Vec::new(),
        buf: String::new(),
        in_word: false,
        quoted: false,
        glob: false,
        pwd: false,
        braces: Vec::new(),
    };
    lexer.run()?;
    Ok(lexer.toks)
}

#[derive(Clone, Debug)]
pub(crate) struct Redirect {
    pub(crate) op: String,
    pub(crate) target: Option<Word>,
}

/// One simple command: assignments, words and redirects.
#[derive(Clone, Debug, Default)]
pub(crate) struct Simple {
    pub(crate) assigns: Vec<String>,
    pub(crate) words: Vec<Word>,
    pub(crate) redirects: Vec<Redirect>,
    pub(crate) op_after: String,
    /// A `&>` target was read: dash reads what follows as a command.
    both_target: bool,
}

impl Simple {
    fn is_empty(&self) -> bool {
        self.words.is_empty() && self.assigns.is_empty() && self.redirects.is_empty()
    }
}

/// `^[A-Za-z_][A-Za-z0-9_]*\+?=`.
pub(crate) fn is_assign(text: &str) -> bool {
    let mut chars = text.chars().peekable();
    if !chars
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
    {
        return false;
    }
    while chars
        .peek()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
    {
        chars.next();
    }
    if chars.peek() == Some(&'+') {
        chars.next();
    }
    chars.next() == Some('=')
}

/// The simple commands of the tokens.
pub(crate) fn parse(toks: Vec<Tok>) -> R<Vec<Simple>> {
    let mut simples = Vec::new();
    let mut cur = Simple::default();
    let mut pending: Option<String> = None;
    let mut pipe_next = false;
    for tok in toks {
        match tok {
            Tok::Redir(op) => {
                if pending.is_some() {
                    return floor(Reason::Unclear, "bash.unclear.redirect");
                }
                if op == "dup" {
                    cur.redirects.push(Redirect { op, target: None });
                } else {
                    pending = Some(op);
                }
            }
            Tok::Word(word) => {
                if let Some(op) = pending.take() {
                    cur.both_target = cur.both_target || op == "&>" || op == "&>>";
                    cur.redirects.push(Redirect {
                        op,
                        target: Some(word),
                    });
                } else if cur.both_target {
                    // bash: `ls &>f rm x` is `ls rm x` with output to f. dash runs `ls` in the
                    // background and then `rm x`.
                    return floor(Reason::Unclear, "bash.unclear.redirect_both");
                } else if cur.words.is_empty() && !word.quoted && is_assign(&word.text) {
                    cur.assigns.push(word.text);
                } else {
                    cur.words.push(word);
                }
            }
            Tok::Op(op) => {
                if pending.is_some() {
                    return floor(Reason::Unclear, "bash.unclear.redirect");
                }
                if cur.is_empty() {
                    if op != ";" || pipe_next {
                        return floor(Reason::Unclear, "bash.unclear.empty_command");
                    }
                } else {
                    cur.op_after = op.clone();
                    simples.push(std::mem::take(&mut cur));
                }
                pipe_next = op == "|" || op == "|&";
                cur = Simple::default();
            }
        }
    }
    if pending.is_some() {
        return floor(Reason::Unclear, "bash.unclear.redirect");
    }
    if !cur.is_empty() {
        simples.push(cur);
    } else if pipe_next {
        return floor(Reason::Unclear, "bash.unclear.empty_command");
    }
    Ok(simples)
}
