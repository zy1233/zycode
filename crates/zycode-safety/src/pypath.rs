//! The `os.path` functions of Python 3.13 that the rules use, for both flavors: `posixpath`
//! (Linux, macOS) and `ntpath` (Windows). The rules take the flavor of the host
//! ([`Flavor::host`]); a test can take either on any host.

use crate::pyuni::lower;

/// Which `os.path` the rules follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    /// `posixpath`.
    Posix,
    /// `ntpath`.
    Nt,
}

impl Flavor {
    /// The flavor of this host, as `os.path` is in Python.
    pub fn host() -> Self {
        if cfg!(windows) {
            Flavor::Nt
        } else {
            Flavor::Posix
        }
    }

    /// `os.sep`.
    pub fn sep(self) -> char {
        match self {
            Flavor::Posix => '/',
            Flavor::Nt => '\\',
        }
    }

    fn is_sep(self, c: char) -> bool {
        match self {
            Flavor::Posix => c == '/',
            Flavor::Nt => c == '\\' || c == '/',
        }
    }

    /// `os.path.normcase`.
    pub fn normcase(self, path: &str) -> String {
        match self {
            Flavor::Posix => path.to_string(),
            Flavor::Nt => lower(&path.replace('/', "\\")),
        }
    }

    /// `os.path.isabs`.
    pub fn isabs(self, path: &str) -> bool {
        match self {
            Flavor::Posix => path.starts_with('/'),
            Flavor::Nt => {
                let head: String = path.chars().take(3).collect::<String>().replace('/', "\\");
                let after_first: String = head.chars().skip(1).collect();
                after_first.starts_with(":\\") || head.starts_with("\\\\")
            }
        }
    }

    /// `ntpath.splitroot`: drive, root and the rest. POSIX has no drive.
    pub fn splitroot(self, path: &str) -> (String, String, String) {
        match self {
            Flavor::Posix => {
                // `posixpath.splitroot`: two slashes stay two; with one or three or more, the
                // root is one and the rest keeps the others.
                if !path.starts_with('/') {
                    (String::new(), String::new(), path.to_string())
                } else if !path[1..].starts_with('/') || path[2..].starts_with('/') {
                    (String::new(), "/".into(), path[1..].to_string())
                } else {
                    (String::new(), "//".into(), path[2..].to_string())
                }
            }
            Flavor::Nt => nt_splitroot(path),
        }
    }

    /// `os.path.join`.
    pub fn join<S: AsRef<str>>(self, first: &str, rest: &[S]) -> String {
        match self {
            Flavor::Posix => {
                let mut path = first.to_string();
                for part in rest {
                    let part = part.as_ref();
                    if part.starts_with('/') {
                        path = part.to_string();
                    } else if path.is_empty() || path.ends_with('/') {
                        path.push_str(part);
                    } else {
                        path.push('/');
                        path.push_str(part);
                    }
                }
                path
            }
            Flavor::Nt => nt_join(first, rest),
        }
    }

    /// `os.path.join(a, b)`.
    pub fn join2(self, first: &str, second: &str) -> String {
        self.join(first, &[second])
    }

    /// `os.path.split`.
    pub fn split(self, path: &str) -> (String, String) {
        match self {
            Flavor::Posix => {
                let at = path.rfind('/').map_or(0, |i| i + 1);
                let (head, tail) = path.split_at(at);
                let head = if !head.is_empty() && head.chars().any(|c| c != '/') {
                    head.trim_end_matches('/')
                } else {
                    head
                };
                (head.to_string(), tail.to_string())
            }
            Flavor::Nt => {
                let (drive, root, rest) = nt_splitroot(path);
                let at = rest
                    .char_indices()
                    .rev()
                    .find(|&(_, c)| c == '\\' || c == '/')
                    .map_or(0, |(i, c)| i + c.len_utf8());
                let (head, tail) = rest.split_at(at);
                let head = head.trim_end_matches(['\\', '/']);
                (format!("{drive}{root}{head}"), tail.to_string())
            }
        }
    }

    /// `os.path.dirname`.
    pub fn dirname(self, path: &str) -> String {
        self.split(path).0
    }

    /// `os.path.normpath`.
    pub fn normpath(self, path: &str) -> String {
        match self {
            Flavor::Posix => {
                if path.is_empty() {
                    return ".".into();
                }
                let initial = if path.starts_with("//") && !path.starts_with("///") {
                    2
                } else if path.starts_with('/') {
                    1
                } else {
                    0
                };
                let mut comps: Vec<&str> = Vec::new();
                for comp in path.split('/') {
                    if comp.is_empty() || comp == "." {
                        continue;
                    }
                    if comp != ".."
                        || (initial == 0 && comps.is_empty())
                        || comps.last() == Some(&"..")
                    {
                        comps.push(comp);
                    } else if !comps.is_empty() {
                        comps.pop();
                    }
                }
                let out = format!("{}{}", "/".repeat(initial), comps.join("/"));
                if out.is_empty() { ".".into() } else { out }
            }
            Flavor::Nt => {
                // As `_path_normpath` of Windows: every `/` becomes `\` first.
                let path = path.replace('/', "\\");
                let (drive, root, rest) = nt_splitroot(&path);
                let prefix = format!("{drive}{root}");
                let mut comps: Vec<&str> = Vec::new();
                for comp in rest.split('\\') {
                    if comp.is_empty() || comp == "." {
                        continue;
                    }
                    if comp == ".." {
                        if comps.last().is_some_and(|last| *last != "..") {
                            comps.pop();
                            continue;
                        }
                        if comps.is_empty() && !root.is_empty() {
                            continue;
                        }
                    }
                    comps.push(comp);
                }
                if prefix.is_empty() && comps.is_empty() {
                    return ".".into();
                }
                format!("{prefix}{}", comps.join("\\"))
            }
        }
    }

    /// `os.path.abspath` with `cwd` as the folder of the process.
    pub fn abspath(self, path: &str, cwd: &str) -> String {
        if self.isabs(path) {
            self.normpath(path)
        } else {
            self.normpath(&self.join2(cwd, path))
        }
    }

    /// Whether `c` splits names in a path as the rules split them (`[\\/]`).
    pub fn splits_names(self, c: char) -> bool {
        let _ = self;
        c == '/' || c == '\\'
    }

    #[expect(
        dead_code,
        reason = "no caller yet; kept with `is_sep` as part of the `os.path` model"
    )]
    pub(crate) fn sep_char(self, c: char) -> bool {
        self.is_sep(c)
    }
}

fn nt_splitroot(p: &str) -> (String, String, String) {
    let normp = p.replace('/', "\\");
    let chars: Vec<char> = normp.chars().collect();
    let orig: Vec<char> = p.chars().collect();
    let s = |a: usize, b: usize| -> String {
        orig[a.min(orig.len())..b.min(orig.len())].iter().collect()
    };
    let n = orig.len();
    if chars.first() == Some(&'\\') {
        if chars.get(1) == Some(&'\\') {
            let head: String = chars.iter().take(8).collect();
            let start = if head.to_uppercase() == "\\\\?\\UNC\\" {
                8
            } else {
                2
            };
            let find = |from: usize| (from..chars.len()).find(|&i| chars[i] == '\\');
            let Some(index) = find(start) else {
                return (p.to_string(), String::new(), String::new());
            };
            let Some(index2) = find(index + 1) else {
                return (p.to_string(), String::new(), String::new());
            };
            return (s(0, index2), s(index2, index2 + 1), s(index2 + 1, n));
        }
        return (String::new(), s(0, 1), s(1, n));
    }
    if chars.get(1) == Some(&':') {
        if chars.get(2) == Some(&'\\') {
            return (s(0, 2), s(2, 3), s(3, n));
        }
        return (s(0, 2), String::new(), s(2, n));
    }
    (String::new(), String::new(), p.to_string())
}

fn nt_join<S: AsRef<str>>(first: &str, rest: &[S]) -> String {
    let (mut drive, mut root, mut path) = nt_splitroot(first);
    for part in rest {
        let (p_drive, p_root, p_path) = nt_splitroot(part.as_ref());
        if !p_root.is_empty() {
            if !p_drive.is_empty() || drive.is_empty() {
                drive = p_drive;
            }
            root = p_root;
            path = p_path;
            continue;
        } else if !p_drive.is_empty() && p_drive != drive {
            if lower(&p_drive) != lower(&drive) {
                drive = p_drive;
                root = p_root;
                path = p_path;
                continue;
            }
            drive = p_drive;
        }
        if path.chars().last().is_some_and(|c| c != '\\' && c != '/') {
            path.push('\\');
        }
        path.push_str(&p_path);
    }
    if !path.is_empty()
        && root.is_empty()
        && drive.chars().last().is_some_and(|c| !":\\/".contains(c))
    {
        return format!("{drive}\\{path}");
    }
    format!("{drive}{root}{path}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_is_posixpath() {
        let f = Flavor::Posix;
        assert_eq!(f.join("/a", &["b", "/c", "d"]), "/c/d");
        assert_eq!(f.join2("/a/", "b"), "/a/b");
        assert_eq!(f.normpath("//a/../b/./c/"), "//b/c");
        assert_eq!(f.normpath("///a"), "/a");
        assert_eq!(f.normpath("../a/.."), "..");
        assert_eq!(f.normpath(""), ".");
        assert_eq!(f.dirname("/a/b//"), "/a/b");
        assert_eq!(f.dirname("//"), "//");
        assert_eq!(f.dirname("a"), "");
        assert_eq!(f.dirname("/"), "/");
        assert!(f.isabs("/x") && !f.isabs("x"));
    }

    #[test]
    fn nt_is_ntpath() {
        let f = Flavor::Nt;
        assert!(f.isabs("C:\\x") && f.isabs("C:/x") && f.isabs("\\\\srv\\share"));
        assert!(!f.isabs("\\x") && !f.isabs("C:x") && f.isabs("é:\\x"));
        assert_eq!(f.join("C:\\a", &["b"]), "C:\\a\\b");
        assert_eq!(f.join("C:\\a", &["D:\\b"]), "D:\\b");
        assert_eq!(f.join("C:\\a", &["\\b"]), "C:\\b");
        assert_eq!(f.join("C:", &["b"]), "C:b");
        assert_eq!(f.join("\\\\srv\\share", &["b"]), "\\\\srv\\share\\b");
        assert_eq!(f.normpath("C:/a/../b/./c"), "C:\\b\\c");
        assert_eq!(f.normpath("\\..\\a"), "\\a");
        assert_eq!(f.dirname("C:\\a\\b"), "C:\\a");
        assert_eq!(f.dirname("C:\\"), "C:\\");
        assert_eq!(f.normcase("C:/A/B"), "c:\\a\\b");
    }
}
