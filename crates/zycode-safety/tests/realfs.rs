//! `RealFs::realpath` follows links as `os.path.realpath` of Python 3.13 does (POSIX). The
//! answers below are Python's for the same tree.

#![cfg(unix)]

use std::os::unix::fs::symlink;

use zycode_safety::{FsProbe, RealFs};

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "a POSIX-only test: there is no verbatim form"
)]
fn realpath_follows_links_as_python_does() {
    let tmp = tempfile::tempdir().unwrap();
    // The temporary folder may itself be under a link (macOS: /var -> /private/var).
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let t = base.join("t");
    std::fs::create_dir_all(t.join("dir/sub")).unwrap();
    std::fs::write(t.join("dir/a"), "").unwrap();
    symlink("dir", t.join("rel")).unwrap();
    symlink(t.join("dir"), t.join("abs")).unwrap();
    symlink("loop2", t.join("loop1")).unwrap();
    symlink("loop1", t.join("loop2")).unwrap();
    symlink("nowhere", t.join("dangling")).unwrap();
    symlink("rel/sub", t.join("chain")).unwrap();
    symlink("../t/rel/..", t.join("updown")).unwrap();
    symlink(".", t.join("self")).unwrap();
    let t = t.to_string_lossy().into_owned();
    let cases = [
        ("rel", "dir"),
        ("rel/a", "dir/a"),
        ("abs/sub/..", "dir"),
        ("loop1", "loop1"),
        ("loop1/x", "loop1/x"),
        ("dangling/x", "nowhere/x"),
        ("chain", "dir/sub"),
        ("chain/../a", "dir/a"),
        ("updown/dir", "dir"),
        ("self/self/rel", "dir"),
        ("rel/../rel/./a", "dir/a"),
        ("missing/../rel", "dir"),
    ];
    for (path, want) in cases {
        assert_eq!(
            RealFs.realpath(&format!("{t}/{path}")),
            format!("{t}/{want}"),
            "{path}"
        );
    }
    assert_eq!(RealFs.realpath("/x/.."), "/");
    assert!(RealFs.lexists(&format!("{t}/dangling")));
    assert!(!RealFs.lexists(&format!("{t}/missing")));
    assert!(
        !RealFs.in_git_worktree(&format!("{t}/dir/a"))
            || base.ancestors().any(|p| p.join(".git").exists())
    );
}
