//! Path resolution, glob translation and image sniffing (`coding_tools/path_utils.py`).

use std::path::{Component, Path, PathBuf};

use regex::Regex;

/// Directories that `find` and `grep` never enter.
pub const DEFAULT_IGNORE_DIRS: [&str; 11] = [
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "__pycache__",
    ".venv",
    "venv",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".tox",
];

/// Lexical normalization, as `os.path.normpath` does it (no file system access).
pub fn normpath(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

fn expand_user(path: &str) -> PathBuf {
    if (path == "~" || path.starts_with("~/") || path.starts_with("~\\"))
        && let Some(home) = dirs::home_dir()
    {
        let rest = path[1..].trim_start_matches(['/', '\\']);
        return if rest.is_empty() {
            home
        } else {
            home.join(rest)
        };
    }
    PathBuf::from(path)
}

/// Resolve `path` against the tool's working folder.
///
/// Absolute paths pass through, `~` is the user's home, relative paths join onto `cwd`.
/// `/app` and `/data` are mapped into `cwd` when `cwd` is not under them (the container
/// convention of the benchmark harness), as in `pi-python`.
pub fn resolve_to_cwd(path: &str, cwd: &Path) -> PathBuf {
    let slashed = path.replace('\\', "/");
    let cwd_slashed = cwd.to_string_lossy().replace('\\', "/");
    let virt_app = !Path::new("/app").is_dir() || !cwd_slashed.starts_with("/app");
    let virt_data = !Path::new("/data").is_dir() || !cwd_slashed.starts_with("/data");
    if (slashed == "/app" || slashed.starts_with("/app/")) && virt_app {
        let tail = slashed.strip_prefix("/app/").unwrap_or("");
        return normpath(&cwd.join(tail));
    }
    if (slashed == "/data" || slashed.starts_with("/data/")) && virt_data {
        let tail = slashed.strip_prefix("/data/").unwrap_or("");
        return normpath(&cwd.join("data").join(tail));
    }
    let expanded = expand_user(path);
    if expanded.is_absolute() {
        normpath(&expanded)
    } else {
        normpath(&cwd.join(expanded))
    }
}

/// Translate a glob into a regex over `/`-separated paths (fd's subset): `**/` is any number
/// of leading folders, `**` anything, `*` anything inside one segment, `?` one character.
pub fn glob_to_regex(pattern: &str) -> Regex {
    let mut out = String::from("^(?:");
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let rest: String = chars[i..].iter().take(3).collect();
        if rest.starts_with("**/") {
            out.push_str("(?:.*/)?");
            i += 3;
        } else if rest.starts_with("**") {
            out.push_str(".*");
            i += 2;
        } else if chars[i] == '*' {
            out.push_str("[^/]*");
            i += 1;
        } else if chars[i] == '?' {
            out.push_str("[^/]");
            i += 1;
        } else {
            out.push_str(&regex::escape(&chars[i].to_string()));
            i += 1;
        }
    }
    out.push_str(")$");
    Regex::new(&out).expect("an escaped glob is a valid regex")
}

/// A glob for `find` and `grep`: without `/` it matches the base name; with `/` it matches
/// the relative path at any depth unless it is anchored (`/x`, `**/x`, or `**`).
pub fn compile_glob(pattern: &str) -> (Regex, bool) {
    if !pattern.contains('/') {
        return (glob_to_regex(pattern), false);
    }
    let effective = if let Some(rest) = pattern.strip_prefix('/') {
        rest.to_string()
    } else if !pattern.starts_with("**/") && pattern != "**" {
        format!("**/{pattern}")
    } else {
        pattern.to_string()
    };
    (glob_to_regex(&effective), true)
}

/// png, jpeg, gif, webp, bmp by their magic numbers.
pub fn detect_image_mime(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp")
    } else if data.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        None
    }
}

/// A path relative to `base`, with `/` separators.
pub fn relative_slash(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_follow_fd() {
        let (re, by_path) = compile_glob("*.rs");
        assert!(!by_path);
        assert!(re.is_match("main.rs") && !re.is_match("a/main.rs"));
        let (re, by_path) = compile_glob("src/*.rs");
        assert!(by_path);
        assert!(re.is_match("src/a.rs") && re.is_match("x/src/a.rs") && !re.is_match("src/a/b.rs"));
        let (re, _) = compile_glob("**/*.json");
        assert!(re.is_match("a.json") && re.is_match("a/b/c.json"));
        let (re, _) = compile_glob("/top/*.md");
        assert!(re.is_match("top/a.md") && !re.is_match("x/top/a.md"));
    }

    #[test]
    fn resolves_relative_and_absolute() {
        let cwd = Path::new("/work/proj");
        assert_eq!(
            resolve_to_cwd("a/../b.txt", cwd),
            PathBuf::from("/work/proj/b.txt")
        );
        assert_eq!(
            resolve_to_cwd("/etc/hosts", cwd),
            PathBuf::from("/etc/hosts")
        );
    }
}
