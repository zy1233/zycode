//! The file system as the rules see it on a real disk, and the path step of the `write` and
//! `edit` tools (`resolve_to_cwd` of `pi_agent_core.coding_tools.path_utils`).

use std::path::Path;

use crate::pypath::Flavor;
use crate::pyuni;
use crate::rules::FsProbe;

/// The real disk.
#[derive(Clone, Copy, Debug, Default)]
pub struct RealFs;

impl FsProbe for RealFs {
    fn realpath(&self, path: &str) -> String {
        // Python raises ValueError here ("embedded null byte"); the rules then ask
        // (`pipeline.internal_error`). `decide` turns this panic into the same ASK.
        assert!(!path.contains('\0'), "embedded null byte");
        realpath(path)
    }

    fn lexists(&self, path: &str) -> bool {
        !path.contains('\0') && std::fs::symlink_metadata(path).is_ok()
    }

    fn in_git_worktree(&self, path: &str) -> bool {
        let f = Flavor::host();
        let mut current = if Path::new(path).is_dir() {
            path.to_string()
        } else {
            f.dirname(path)
        };
        loop {
            if self.lexists(&f.join2(&current, ".git")) {
                return true;
            }
            let parent = f.dirname(&current);
            if parent == current {
                return false;
            }
            current = parent;
        }
    }
}

fn getcwd() -> String {
    std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `posixpath.realpath(path, strict=False)` of Python 3.13.
#[cfg(not(windows))]
fn realpath(filename: &str) -> String {
    use std::collections::HashMap;

    let mut rest: Vec<Option<String>> = filename
        .split('/')
        .rev()
        .map(|part| Some(part.to_string()))
        .collect();
    let mut part_count = rest.len();
    let mut path = if filename.starts_with('/') {
        "/".to_string()
    } else {
        getcwd()
    };
    let mut seen: HashMap<String, Option<String>> = HashMap::new();
    while part_count > 0 {
        let Some(name) = rest.pop().expect("a part is left") else {
            // A `None` marks a link whose target is now resolved: the link is under it.
            if let Some(Some(link)) = rest.pop() {
                seen.insert(link, Some(path.clone()));
            }
            continue;
        };
        part_count -= 1;
        if name.is_empty() || name == "." {
            continue;
        }
        if name == ".." {
            path = match path.rfind('/') {
                Some(0) | None => "/".to_string(),
                Some(at) => path[..at].to_string(),
            };
            continue;
        }
        let newpath = if path == "/" {
            format!("/{name}")
        } else {
            format!("{path}/{name}")
        };
        let Ok(meta) = std::fs::symlink_metadata(&newpath) else {
            path = newpath;
            continue;
        };
        if !meta.file_type().is_symlink() {
            path = newpath;
            continue;
        }
        if let Some(known) = seen.get(&newpath) {
            // A resolved link has its target; an unresolved one is a loop.
            path = known.clone().unwrap_or(newpath);
            continue;
        }
        let Ok(target) = std::fs::read_link(&newpath) else {
            path = newpath;
            continue;
        };
        let target = target.to_string_lossy().into_owned();
        if target.starts_with('/') {
            path = "/".to_string();
        }
        seen.insert(newpath.clone(), None);
        rest.push(Some(newpath));
        rest.push(None);
        let parts: Vec<Option<String>> = target
            .split('/')
            .rev()
            .map(|part| Some(part.to_string()))
            .collect();
        part_count += parts.len();
        rest.extend(parts);
    }
    path
}

/// `ntpath.realpath` in short: the final path of the longest part that exists, and the rest
/// as it is. Not checked against Python on Windows.
#[cfg(windows)]
fn realpath(filename: &str) -> String {
    let f = Flavor::Nt;
    let absolute = f.abspath(filename, &getcwd());
    let mut head = absolute.clone();
    let mut tail: Vec<String> = Vec::new();
    loop {
        if let Ok(real) = std::fs::canonicalize(&head) {
            let real = dunce::simplified(&real).to_string_lossy().into_owned();
            return tail
                .iter()
                .rev()
                .fold(real, |acc, name| f.join2(&acc, name));
        }
        let (parent, name) = f.split(&head);
        if parent == head || name.is_empty() {
            return absolute;
        }
        tail.push(name);
        head = parent;
    }
}

/// The home folder that the password database gives for `name` (or for this user).
#[cfg(unix)]
fn passwd_home(name: Option<&str>) -> Option<String> {
    use std::ffi::{CStr, CString};

    let mut buf = vec![0 as libc::c_char; 1 << 16];
    // SAFETY: a zeroed `passwd` is a valid value to pass for the call to fill.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let rc = match name {
        Some(name) => {
            let name = CString::new(name).ok()?;
            // SAFETY: every pointer is valid for the call, and `buf.len()` is its size.
            unsafe {
                libc::getpwnam_r(
                    name.as_ptr(),
                    &mut entry,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut result,
                )
            }
        }
        // SAFETY: as above.
        None => unsafe {
            libc::getpwuid_r(
                libc::getuid(),
                &mut entry,
                buf.as_mut_ptr(),
                buf.len(),
                &mut result,
            )
        },
    };
    if rc != 0 || result.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    // SAFETY: `pw_dir` points into `buf`, a C string that the call wrote.
    Some(
        unsafe { CStr::from_ptr(entry.pw_dir) }
            .to_string_lossy()
            .into_owned(),
    )
}

#[cfg(not(unix))]
fn passwd_home(_name: Option<&str>) -> Option<String> {
    None
}

/// `os.path.expanduser` (`~` and `~user`).
pub(crate) fn expanduser(f: Flavor, path: &str) -> String {
    if !path.starts_with('~') {
        return path.to_string();
    }
    match f {
        Flavor::Posix => {
            let at = path[1..].find('/').map_or(path.len(), |i| i + 1);
            let home = if at == 1 {
                match std::env::var("HOME") {
                    Ok(home) => Some(home),
                    Err(_) => passwd_home(None),
                }
            } else {
                passwd_home(Some(&path[1..at]))
            };
            let Some(home) = home else {
                return path.to_string();
            };
            let joined = format!("{}{}", home.trim_end_matches('/'), &path[at..]);
            if joined.is_empty() {
                "/".to_string()
            } else {
                joined
            }
        }
        Flavor::Nt => {
            let at = path.find(['\\', '/']).unwrap_or(path.len());
            let home = match std::env::var("USERPROFILE") {
                Ok(home) => home,
                Err(_) => match std::env::var("HOMEPATH") {
                    Ok(homepath) => {
                        f.join2(&std::env::var("HOMEDRIVE").unwrap_or_default(), &homepath)
                    }
                    Err(_) => return path.to_string(),
                },
            };
            let mut home = home;
            if at != 1 {
                let target = &path[1..at];
                let current = std::env::var("USERNAME").ok();
                if current.as_deref() != Some(target) {
                    let (dir, base) = f.split(&home);
                    if current.as_deref() != Some(base.as_str()) {
                        return path.to_string();
                    }
                    home = f.join2(&dir, target);
                }
            }
            format!("{home}{}", &path[at..])
        }
    }
}

/// `wsl_mnt_path_to_windows`: `/mnt/<drive>/rest` is `<drive>:/rest`.
fn wsl_mnt_path_to_windows(path: &str) -> Option<String> {
    let normalized: Vec<char> = path.replace('\\', "/").chars().collect();
    let prefix: Vec<char> = "/mnt/".chars().collect();
    if !normalized.starts_with(&prefix) || normalized.len() <= prefix.len() + 2 {
        return None;
    }
    let body = &normalized[prefix.len()..];
    if body[1] != '/' {
        return None;
    }
    let drive: String = body[0].to_uppercase().collect();
    let tail: String = body[2..].iter().collect();
    Some(if tail.is_empty() {
        format!("{drive}:/")
    } else {
        format!("{drive}:/{tail}")
    })
}

fn normalize_host_path(f: Flavor, path: &str) -> String {
    match wsl_mnt_path_to_windows(path) {
        Some(converted) if f == Flavor::Nt => f.normpath(&converted),
        _ => path.to_string(),
    }
}

fn is_abs_host_path(f: Flavor, path: &str) -> bool {
    if f.isabs(path) {
        return true;
    }
    let chars: Vec<char> = path.chars().take(3).collect();
    chars.len() >= 3 && pyuni::is_alpha(chars[0]) && chars[1] == ':' && "/\\".contains(chars[2])
}

/// Resolve `path` against the tool's working folder, as the `write` and `edit` tools do.
pub(crate) fn resolve_to_cwd(f: Flavor, path: &str, cwd: &str) -> String {
    let cwd = normalize_host_path(f, cwd);
    let norm_slash = path.replace('\\', "/");
    let cwd_slash = cwd.replace('\\', "/");
    let virt_app = !Path::new("/app").is_dir() || !cwd_slash.starts_with("/app");
    let virt_data = !Path::new("/data").is_dir() || !cwd_slash.starts_with("/data");
    if (norm_slash == "/app" || norm_slash.starts_with("/app/")) && virt_app {
        let tail = norm_slash.strip_prefix("/app/").unwrap_or("");
        return f.normpath(&f.join2(&cwd, tail));
    }
    if (norm_slash == "/data" || norm_slash.starts_with("/data/")) && virt_data {
        let tail = norm_slash.strip_prefix("/data/").unwrap_or("");
        return f.normpath(&f.join(&cwd, &["data", tail]));
    }
    let expanded = normalize_host_path(f, &expanduser(f, path));
    if is_abs_host_path(f, &expanded) {
        f.normpath(&expanded)
    } else {
        f.normpath(&f.join2(&cwd, &expanded))
    }
}
