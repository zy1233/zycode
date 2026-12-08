//! Read-only resource commands (design section 5, decision D6 as changed on 2026-12-08).
//!
//! - `resourceResolve` and `resourceList` (VS Code's remote folder picker): metadata and
//!   directory entries inside the user's home directory (or `AhpConfig::browse_root`), a
//!   folder that the user trusted, the working directory of a daemon session, or the start
//!   folder that the VS Code extension recorded (`<home>/daemon/ahp-folder.json`).
//! - `resourceRead`: the contents of a file inside the working directory of a daemon
//!   session, or inside a folder that the user trusted (the daemon's trust store, with a
//!   fingerprint that still matches). VS Code reads a folder's `.mcp.json`,
//!   `.vscode/mcp.json` and agent settings files this way, also before a session exists.
//! - No write, copy, delete or watch. Symlinks are followed before each check, so a link
//!   inside a boundary that points outside it is refused.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use zycode_ahp::{file_uri, working_directory_from_uri};

use super::{RpcFailure, RpcResult, codes, str_param};

/// `resourceResolve { uri, followSymlinks? }`: the type and size of one entry, with its
/// canonical URI when symlinks are followed (the default). The boundary is `roots` (see
/// `AhpHub::browse_roots`) and the trusted folder that `trusted` gives for the path.
pub(super) fn resolve(
    params: &Value,
    roots: &[PathBuf],
    trusted: impl FnOnce(&Path) -> Option<PathBuf>,
) -> RpcResult {
    let uri = str_param(params, "uri")?;
    let path = local_path(uri)?;
    let follow = params
        .get("followSymlinks")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let (canonical, meta) = if follow {
        let canonical = within(&path, &with_trusted(&path, roots, trusted), outside_browse)?;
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
        within(
            parent,
            &with_trusted(parent, roots, trusted),
            outside_browse,
        )?;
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

/// `resourceList { uri }`: the names and types of a directory's entries, inside the same
/// boundary as [`resolve`].
pub(super) fn list(
    params: &Value,
    roots: &[PathBuf],
    trusted: impl FnOnce(&Path) -> Option<PathBuf>,
) -> RpcResult {
    let path = local_path(str_param(params, "uri")?)?;
    let dir = within(&path, &with_trusted(&path, roots, trusted), outside_browse)?;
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

/// Largest file `resourceRead` returns. The byte range of the request is not honoured, so
/// the whole file goes in one reply.
const MAX_READ_BYTES: u64 = 8 * 1024 * 1024;

/// `resourceRead { uri, encoding? }`: a file inside the working directory of a daemon
/// session (`roots`) or inside the trusted folder that `trusted` gives for the file's
/// canonical path, as UTF-8 text, or as base64 when it is not UTF-8 or the client asks.
pub(super) fn read(
    params: &Value,
    roots: &[PathBuf],
    trusted: impl FnOnce(&Path) -> Option<PathBuf>,
) -> RpcResult {
    let path = local_path(str_param(params, "uri")?)?;
    let file = within(&path, &with_trusted(&path, roots, trusted), || {
        RpcFailure::new(
            codes::PERMISSION_DENIED,
            "Only files inside a trusted folder or the working directory of a session can be read",
        )
    })?;
    let meta = std::fs::metadata(&file).map_err(|e| io_failure(&path, &e))?;
    if !meta.is_file() {
        return Err(RpcFailure::new(
            codes::NOT_FOUND,
            format!("Not a file: {}", path.display()),
        ));
    }
    if meta.len() > MAX_READ_BYTES {
        return Err(RpcFailure::new(
            codes::INVALID_PARAMS,
            format!("The file is larger than {MAX_READ_BYTES} bytes"),
        ));
    }
    let bytes = std::fs::read(&file).map_err(|e| io_failure(&path, &e))?;
    Ok(read_result(params, bytes))
}

/// A `resourceRead` result for `bytes`, in the encoding the client asked for.
pub(super) fn read_result(params: &Value, bytes: Vec<u8>) -> Value {
    let want_base64 = params.get("encoding").and_then(Value::as_str) == Some("base64");
    match (want_base64, String::from_utf8(bytes)) {
        (false, Ok(text)) => json!({ "data": text, "encoding": "utf-8" }),
        (_, Ok(text)) => json!({ "data": base64(text.as_bytes()), "encoding": "base64" }),
        (_, Err(e)) => json!({ "data": base64(e.as_bytes()), "encoding": "base64" }),
    }
}

/// `roots` in canonical form (a root that does not exist is dropped), and the trusted folder
/// that `trusted` gives for `path`. The trusted folder is looked up from the canonical path,
/// so a link inside a trusted folder that points out of it does not make its target
/// available.
fn with_trusted(
    path: &Path,
    roots: &[PathBuf],
    trusted: impl FnOnce(&Path) -> Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = roots
        .iter()
        .filter_map(|r| dunce::canonicalize(r).ok())
        .collect();
    let canonical = dunce::canonicalize(path).unwrap_or_else(|_| canonical_missing(path));
    if let Some(folder) = trusted(&canonical).and_then(|f| dunce::canonicalize(f).ok()) {
        roots.push(folder);
    }
    roots
}

/// The canonical form of `path` if it is inside one of `roots` (canonical paths).
fn within(
    path: &Path,
    roots: &[PathBuf],
    outside: fn() -> RpcFailure,
) -> Result<PathBuf, RpcFailure> {
    let canonical = match dunce::canonicalize(path) {
        Ok(c) => c,
        // Say "not found" only inside a boundary: outside it, the answer must not tell
        // whether a path exists. The roots are canonical, so the missing path is compared
        // through its nearest existing ancestor's canonical form (on macOS a temporary
        // folder under `/var` is `/private/var`).
        Err(e) if roots.iter().any(|r| canonical_missing(path).starts_with(r)) => {
            return Err(io_failure(path, &e));
        }
        Err(_) => return Err(outside()),
    };
    if roots.iter().any(|r| canonical.starts_with(r)) {
        Ok(canonical)
    } else {
        Err(outside())
    }
}

fn outside_browse() -> RpcFailure {
    RpcFailure::new(
        codes::PERMISSION_DENIED,
        "Only the home directory, trusted folders, the folders of sessions and the start folder can be browsed",
    )
}

/// Largest `ahp-folder.json` that is read; the file holds one path.
const MAX_FOLDER_RECORD_BYTES: u64 = 64 * 1024;

/// The start folder that the VS Code extension recorded in `<home>/daemon/ahp-folder.json`
/// (`{"folder": "<absolute path>"}`), in canonical form. `None` when the file is missing or
/// malformed, or the folder is not an absolute path of an existing directory.
pub(super) fn start_folder(home: &Path) -> Option<PathBuf> {
    let file = zycode_protocol::ahp_folder_path(home);
    if std::fs::metadata(&file).ok()?.len() > MAX_FOLDER_RECORD_BYTES {
        return None;
    }
    let value: Value = serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
    let folder = PathBuf::from(value.get("folder")?.as_str()?);
    if !folder.is_absolute() {
        return None;
    }
    let canonical = dunce::canonicalize(&folder).ok()?;
    canonical.is_dir().then_some(canonical)
}

/// Standard base64 with padding.
fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `path` with `.` and `..` removed (no file system access).
fn lexically_normal(path: &Path) -> PathBuf {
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
    out
}

/// A path that does not exist (or cannot be resolved), in canonical form: the canonical
/// form of its nearest existing ancestor, with the rest of the (lexically normal) path
/// joined on. An ancestor that is a link out of a root therefore stays outside it.
fn canonical_missing(path: &Path) -> PathBuf {
    let normal = lexically_normal(path);
    for ancestor in normal.ancestors().skip(1) {
        if let Ok(base) = dunce::canonicalize(ancestor) {
            let rest = normal.strip_prefix(ancestor).unwrap_or(&normal);
            return base.join(rest);
        }
    }
    normal
}

pub(super) fn home_dir() -> Option<PathBuf> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc_4648_vectors() {
        let cases = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ];
        for (input, expected) in cases {
            assert_eq!(base64(input.as_bytes()), expected);
        }
        assert_eq!(base64(&[0xff, 0xfe, 0x00]), "//4A");
    }

    #[cfg(unix)]
    fn code_of(r: RpcResult) -> i32 {
        r.unwrap_err().code
    }

    /// The root is reached through a link (as `/var` is `/private/var` on macOS): a
    /// missing file inside it is "not found", not "outside".
    #[cfg(unix)]
    #[test]
    fn a_missing_file_under_a_linked_root_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        std::fs::create_dir_all(real.join("sub")).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let roots = [link.clone()];
        for missing in [
            link.join("missing.txt"),
            link.join("sub/./../sub/missing.txt"),
        ] {
            let uri = zycode_ahp::file_uri(&missing.to_string_lossy());
            let r = read(&json!({ "uri": uri }), &roots, |_| None);
            assert_eq!(code_of(r), codes::NOT_FOUND, "{}", missing.display());
        }
    }

    /// The folder picker follows links before its check: a link in a root or a trusted folder
    /// that points out of them is refused, and the trusted folder is found from the link's
    /// target, not from the link.
    #[cfg(unix)]
    #[test]
    fn the_folder_picker_refuses_a_link_out_of_its_boundary() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let trusted = tmp.path().join("trusted");
        let elsewhere = tmp.path().join("elsewhere");
        for dir in [&root, &trusted, &elsewhere] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::os::unix::fs::symlink(&elsewhere, root.join("out")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, trusted.join("out")).unwrap();
        let canonical_trusted = dunce::canonicalize(&trusted).unwrap();
        let only_trusted = |p: &Path| p.starts_with(&canonical_trusted).then(|| trusted.clone());
        let uri = |p: PathBuf| json!({ "uri": zycode_ahp::file_uri(&p.to_string_lossy()) });
        let roots = [root.clone()];
        assert!(list(&uri(root.clone()), &roots, only_trusted).is_ok());
        assert!(list(&uri(trusted.clone()), &roots, only_trusted).is_ok());
        for link in [root.join("out"), trusted.join("out")] {
            let r = list(&uri(link.clone()), &roots, only_trusted);
            assert_eq!(code_of(r), codes::PERMISSION_DENIED, "{}", link.display());
            let r = resolve(&uri(link.join("missing")), &roots, only_trusted);
            assert_eq!(code_of(r), codes::PERMISSION_DENIED, "{}", link.display());
        }
    }

    #[test]
    fn the_start_folder_is_an_existing_absolute_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let folder = tmp.path().join("start");
        std::fs::create_dir_all(home.join("daemon")).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("f.txt"), "").unwrap();
        assert_eq!(start_folder(&home), None);
        let record = zycode_protocol::ahp_folder_path(&home);
        let write = |v: Value| std::fs::write(&record, v.to_string()).unwrap();
        write(json!({ "folder": folder.to_string_lossy() }));
        assert_eq!(
            start_folder(&home),
            Some(dunce::canonicalize(&folder).unwrap())
        );
        for bad in [
            json!({ "folder": "start" }),
            json!({ "folder": folder.join("f.txt").to_string_lossy() }),
            json!({ "folder": folder.join("missing").to_string_lossy() }),
            json!({ "folder": 1 }),
            json!(["x"]),
        ] {
            write(bad.clone());
            assert_eq!(start_folder(&home), None, "{bad}");
        }
        std::fs::write(&record, "not json").unwrap();
        assert_eq!(start_folder(&home), None);
    }

    /// A link inside the root that points out of it: a missing file behind it is
    /// "outside", so the answer does not tell whether it exists there.
    #[cfg(unix)]
    #[test]
    fn a_missing_file_behind_a_link_out_of_the_root_is_outside() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("out")).unwrap();
        let uri = zycode_ahp::file_uri(&root.join("out/missing.txt").to_string_lossy());
        let r = read(&json!({ "uri": uri }), &[root], |_| None);
        assert_eq!(code_of(r), codes::PERMISSION_DENIED);
    }
}
