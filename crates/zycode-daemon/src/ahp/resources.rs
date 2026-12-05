//! Read-only resource commands for VS Code's remote folder picker: `resourceResolve` and
//! `resourceList` (design section 5, decision D6).
//!
//! - Metadata and directory entries only: no file contents, no write, copy, delete or watch.
//! - Boundary: the user's home directory, or `AhpConfig::browse_root`. Symlinks are followed
//!   before the check, so a link inside the boundary that points outside it is refused.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use zycode_ahp::{file_uri, working_directory_from_uri};

use super::{RpcFailure, RpcResult, codes, str_param};

/// `resourceResolve { uri, followSymlinks? }`: the type and size of one entry, with its
/// canonical URI when symlinks are followed (the default).
pub(super) fn resolve(params: &Value, root: Option<&Path>) -> RpcResult {
    let uri = str_param(params, "uri")?;
    let path = local_path(uri)?;
    let follow = params
        .get("followSymlinks")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let (canonical, meta) = if follow {
        let canonical = within_root(&path, root)?;
        let meta = std::fs::metadata(&canonical).map_err(|e| io_failure(&path, &e))?;
        (Some(canonical), meta)
    } else {
        // lstat: the entry itself. Its parent must be inside the boundary, and the entry
        // must be a name in it (not `..`).
        if path.file_name().is_none() {
            return Err(RpcFailure::new(
                codes::INVALID_PARAMS,
                "uri must name an entry",
            ));
        }
        let parent = path.parent().unwrap_or(&path);
        within_root(parent, root)?;
        let meta = std::fs::symlink_metadata(&path).map_err(|e| io_failure(&path, &e))?;
        (None, meta)
    };
    let uri = match canonical {
        Some(p) => file_uri(&p.to_string_lossy()),
        None => uri.to_owned(),
    };
    let mut out = json!({ "uri": uri, "type": kind(meta.file_type()) });
    if !meta.is_dir() {
        out["size"] = json!(meta.len());
    }
    Ok(out)
}

/// `resourceList { uri }`: the names and types of a directory's entries.
pub(super) fn list(params: &Value, root: Option<&Path>) -> RpcResult {
    let path = local_path(str_param(params, "uri")?)?;
    let dir = within_root(&path, root)?;
    if !dir.is_dir() {
        return Err(RpcFailure::new(
            codes::NOT_FOUND,
            format!("Not a directory: {}", path.display()),
        ));
    }
    let read = std::fs::read_dir(&dir).map_err(|e| io_failure(&path, &e))?;
    let mut entries: Vec<(String, &'static str)> = read
        .flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            Some((e.file_name().to_string_lossy().into_owned(), kind(ft)))
        })
        .collect();
    entries.sort();
    let entries: Vec<Value> = entries
        .into_iter()
        .map(|(name, ty)| json!({ "name": name, "type": ty }))
        .collect();
    Ok(json!({ "entries": entries }))
}

fn local_path(uri: &str) -> Result<PathBuf, RpcFailure> {
    working_directory_from_uri(uri)
        .map(PathBuf::from)
        .ok_or_else(|| RpcFailure::new(codes::INVALID_PARAMS, "uri must be a local file: URI"))
}

/// The canonical form of `path` if it is inside `root` (default: the user's home directory).
fn within_root(path: &Path, root: Option<&Path>) -> Result<PathBuf, RpcFailure> {
    let home = root
        .map(Path::to_path_buf)
        .or_else(home_dir)
        .and_then(|h| dunce::canonicalize(h).ok())
        .ok_or_else(|| RpcFailure::new(codes::PERMISSION_DENIED, "No home directory"))?;
    let canonical = match dunce::canonicalize(path) {
        Ok(c) => c,
        // Say "not found" only inside the boundary: outside it, the answer must not tell
        // whether a path exists.
        Err(e) if lexically_inside(path, &home) => return Err(io_failure(path, &e)),
        Err(_) => return Err(outside_root()),
    };
    if canonical.starts_with(&home) {
        Ok(canonical)
    } else {
        Err(outside_root())
    }
}

fn outside_root() -> RpcFailure {
    RpcFailure::new(
        codes::PERMISSION_DENIED,
        "Only folders inside the home directory can be browsed",
    )
}

/// `path` with `.` and `..` removed (no file system access) starts with `root`.
fn lexically_inside(path: &Path, root: &Path) -> bool {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out.starts_with(root)
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

fn kind(ft: std::fs::FileType) -> &'static str {
    if ft.is_symlink() {
        "symlink"
    } else if ft.is_dir() {
        "directory"
    } else {
        "file"
    }
}

fn io_failure(path: &Path, err: &io::Error) -> RpcFailure {
    let code = match err.kind() {
        io::ErrorKind::PermissionDenied => codes::PERMISSION_DENIED,
        _ => codes::NOT_FOUND,
    };
    RpcFailure::new(code, format!("{}: {err}", path.display()))
}
