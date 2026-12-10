//! `fnmatch.fnmatchcase` and `re.match(fnmatch.translate(pattern), name)` of Python 3.13.
//!
//! Python turns a pattern into a regular expression whose `*` parts are atomic groups that take
//! the first place where the next fixed part fits (`(?>.*?fixed)`). Each fixed part has a fixed
//! length, so the first place is always a place that works if any does: that is plain glob
//! matching, which this does directly. `*` and `?` match any character, `/` and a line end too.

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Star,
    Any,
    Never,
    Lit(char),
    Class {
        negated: bool,
        items: Vec<(char, char)>,
    },
}

/// A compiled pattern.
#[derive(Clone, Debug)]
pub struct Glob(Vec<Token>);

impl Glob {
    /// `fnmatch._translate`.
    pub fn new(pattern: &str) -> Self {
        let pat: Vec<char> = pattern.chars().collect();
        let n = pat.len();
        let mut out: Vec<Token> = Vec::new();
        let mut i = 0;
        while i < n {
            let c = pat[i];
            i += 1;
            match c {
                '*' => {
                    if out.last() != Some(&Token::Star) {
                        out.push(Token::Star);
                    }
                }
                '?' => out.push(Token::Any),
                '[' => {
                    let mut j = i;
                    if j < n && pat[j] == '!' {
                        j += 1;
                    }
                    if j < n && pat[j] == ']' {
                        j += 1;
                    }
                    while j < n && pat[j] != ']' {
                        j += 1;
                    }
                    if j >= n {
                        out.push(Token::Lit('['));
                        continue;
                    }
                    out.push(class(&pat, i, j));
                    i = j + 1;
                }
                c => out.push(Token::Lit(c)),
            }
        }
        Glob(out)
    }

    /// Whether the whole of `name` matches.
    pub fn matches(&self, name: &str) -> bool {
        let text: Vec<char> = name.chars().collect();
        let toks = &self.0;
        // Classic glob matching with one point to go back to for the last `*`.
        let (mut t, mut s) = (0usize, 0usize);
        let mut star: Option<(usize, usize)> = None;
        while s < text.len() {
            if t < toks.len() && toks[t] != Token::Star && one(&toks[t], text[s]) {
                t += 1;
                s += 1;
            } else if t < toks.len() && toks[t] == Token::Star {
                star = Some((t, s));
                t += 1;
            } else if let Some((st, ss)) = star {
                t = st + 1;
                s = ss + 1;
                star = Some((st, ss + 1));
            } else {
                return false;
            }
        }
        while t < toks.len() && toks[t] == Token::Star {
            t += 1;
        }
        t == toks.len()
    }
}

fn one(tok: &Token, c: char) -> bool {
    match tok {
        Token::Any => true,
        Token::Never | Token::Star => false,
        Token::Lit(l) => *l == c,
        Token::Class { negated, items } => {
            items.iter().any(|&(lo, hi)| lo <= c && c <= hi) != *negated
        }
    }
}

/// The class `pat[start..j]` (between `[` and `]`), as `fnmatch._translate` builds it: the chunks
/// around each `-` that makes a range, with the empty ranges taken out. In the class that Python
/// then writes, each character of a chunk is literal, and the last character of a chunk and the
/// first of the next one make a range.
fn class(pat: &[char], start: usize, j: usize) -> Token {
    let stuff = &pat[start..j];
    let mut chunks: Vec<Vec<char>> = Vec::new();
    if !stuff.contains(&'-') {
        chunks.push(stuff.to_vec());
    } else {
        let mut i = start;
        let mut k = if pat[i] == '!' { i + 2 } else { i + 1 };
        while let Some(found) = (k..j).find(|&x| pat[x] == '-') {
            chunks.push(pat[i..found].to_vec());
            i = found + 1;
            k = found + 3;
        }
        let chunk = &pat[i.min(j)..j];
        if !chunk.is_empty() {
            chunks.push(chunk.to_vec());
        } else if let Some(last) = chunks.last_mut() {
            last.push('-');
        }
        // Remove empty ranges.
        for k in (1..chunks.len()).rev() {
            if chunks[k - 1].last() > chunks[k].first() {
                let mut merged: Vec<char> = chunks[k - 1][..chunks[k - 1].len() - 1].to_vec();
                merged.extend_from_slice(&chunks[k][1..]);
                chunks[k - 1] = merged;
                chunks.remove(k);
            }
        }
    }
    let flat: Vec<char> = chunks.iter().flatten().copied().collect();
    if flat.is_empty() {
        return Token::Never;
    }
    if flat == ['!'] {
        return Token::Any;
    }
    let negated = flat[0] == '!';
    let mut items: Vec<(char, char)> = Vec::new();
    let mut open: Option<char> = None;
    for (index, chunk) in chunks.iter().enumerate() {
        let last_chunk = index + 1 == chunks.len();
        for (pos, &c) in chunk.iter().enumerate() {
            if index == 0 && pos == 0 && negated {
                continue;
            }
            if let Some(lo) = open.take() {
                items.push((lo, c)); // the first character of a chunk ends the range before it
            } else if pos + 1 == chunk.len() && !last_chunk {
                open = Some(c); // the last character of a chunk opens a range
            } else {
                items.push((c, c));
            }
        }
    }
    Token::Class { negated, items }
}

/// `fnmatch.fnmatchcase(name, pattern)`.
pub fn fnmatchcase(name: &str, pattern: &str) -> bool {
    Glob::new(pattern).matches(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_matches_as_fnmatch_does() {
        assert!(fnmatchcase("a/b.env", "*.env"));
        assert!(fnmatchcase(".env", "*"));
        assert!(fnmatchcase("x", "?"));
        assert!(!fnmatchcase("xy", "?"));
        assert!(fnmatchcase("b", "[a-c]"));
        assert!(!fnmatchcase("d", "[a-c]"));
        assert!(fnmatchcase("d", "[!a-c]"));
        assert!(fnmatchcase("]", "[]]"));
        assert!(fnmatchcase("[", "["));
        assert!(fnmatchcase("-", "[a-]"));
        assert!(!fnmatchcase("b", "[c-a]"));
        assert!(fnmatchcase("[!", "[!"));
        assert!(fnmatchcase("b", "[a--b]") && !fnmatchcase("a", "[a--b]"));
        assert!(fnmatchcase("-", "[a-b-c]") && fnmatchcase("c", "[a-b-c]"));
        assert!(fnmatchcase("z", "[!c-a]") && !fnmatchcase("z", "[c-a]"));
        assert!(fnmatchcase("abXcd", "*ab*cd"));
        assert!(fnmatchcase("a\nb", "a*b"));
        assert!(fnmatchcase("\\", "[\\]"));
        assert!(fnmatchcase("..", ".*"));
    }
}
