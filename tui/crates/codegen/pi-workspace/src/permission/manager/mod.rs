
use crate::permission::auto_mode::{
    KUBECTL_UNSAFE_FLAGS, };
use crate::permission::exec_risk::{
    SAFE_GIT_SUBCOMMANDS, git_words_are_read_only_query,
    };

mod bash_grants;
pub(crate) mod reasons;
mod request_classification;

pub use bash_grants::always_allow_scope_persists;

/// True when `words` is an `rg` invocation that enables a preprocessor.
///
/// `rg --pre COMMAND` (or `--pre=COMMAND`) runs `COMMAND <file>` for every
/// searched file, so it can execute arbitrary programs. It must not ride the
/// built-in safe-command auto-allow (unlike a pipeline, `--pre` stays one
/// bash segment whose primary is still `rg`).
///
/// Deliberately does **not** match `--pre-glob`, which only filters when a
/// preprocessor runs and does not itself spawn processes.
fn rg_has_pre_flag(words: &[String]) -> bool {
    if words.first().map(String::as_str) != Some("rg") {
        return false;
    }
    words
        .iter()
        .any(|w| w == "--pre" || w.starts_with("--pre="))
}

/// True when `words` is a `kubectl` invocation that selects a caller-controlled
/// kubeconfig, endpoint, auth, or identity.
///
/// A kubeconfig `users[].user.exec` credential plugin runs an arbitrary local
/// process, so a read verb like `get`/`logs`/`describe` is not intrinsically
/// side-effect-free once any of these flags point kubectl at attacker-supplied
/// config/auth. Such invocations must not ride the safe-command auto-allow
/// (nor a broader whitelist *prefix* grant — see `evaluate_bash`). Flag list is
/// [`KUBECTL_UNSAFE_FLAGS`] so the two classifiers cannot drift.
fn kubectl_has_unsafe_flag(words: &[String]) -> bool {
    if words.first().map(String::as_str) != Some("kubectl") {
        return false;
    }
    words.iter().skip(1).any(|w| {
        let name = w.split_once('=').map_or(w.as_str(), |(name, _)| name);
        KUBECTL_UNSAFE_FLAGS.contains(&name)
    })
}

/// True when `words` is a `ps` that dumps process environments.
///
/// Dashless `e`/`E` dumps env on BSD/macOS/Linux (`ps e`, `ps auxe`).
/// Uppercase `E` dumps env on macOS (`-E`); we prompt on any `E` on all
/// platforms because the runtime OS is unknown (fail-safe) — lowercase
/// `-e` stays select-all. Linux procps reinterprets dash clusters that
/// contain lowercase BSD selectors `a`/`x` as BSD mode, so `-auxe`/`-axe`
/// dump env; plain UNIX `-e`/`-ef`/`-Ae` stay select-all (the `a`/`x`
/// match is deliberately case-sensitive so `-Ae` is not treated as BSD).
/// Value operands of format/select flags (`-o etime`, `o command`,
/// `-eo pid,cmd`) are skipped so they are not mistaken for option clusters.
fn ps_dumps_environment(words: &[String]) -> bool {
    if words.first().map(String::as_str) != Some("ps") {
        return false;
    }
    let mut skip_next = false;
    for w in words.iter().skip(1) {
        if skip_next {
            skip_next = false;
            continue;
        }
        let s = w.as_str();
        if s.starts_with("--format=") || s.starts_with("--sort=") {
            continue;
        }
        // Only flags whose VALUES can contain e/E need listing; an omission
        // merely over-prompts (never leaks). Skipping only ever swallows a
        // ps operand.
        if matches!(
            s,
            "-o" | "-O"
                | "--format"
                | "--sort"
                | "-p"
                | "-q"
                | "-t"
                | "-u"
                | "-U"
                | "-g"
                | "-G"
                | "-C"
                | "-s"
                | "--pid"
                | "--ppid"
                | "--sid"
                | "--tty"
                | "--user"
                | "--group"
                | "--cols"
                | "--columns"
                | "--width"
                // BSD dashless format selectors take a following format list.
                | "o"
                | "O"
        ) {
            skip_next = true;
            continue;
        }
        // Attached short form: `-oetime`, `-Opid`, …
        if s.starts_with("-o") || s.starts_with("-O") {
            continue;
        }

        // Env-dump option letters (checked before trailing-o skip so
        // `-Eo`/`-axeo` still force a prompt).
        let has_upper_e = s.contains('E');
        let has_lower_e = s.contains('e');
        let dashless = !s.starts_with('-');
        // Lowercase a/x only: `-Ae` is UNIX select-all, `-AE` has E → env.
        let bsd_selector_cluster =
            s.starts_with('-') && !s.starts_with("--") && s.contains(['a', 'x']);
        if has_upper_e || (has_lower_e && (dashless || bsd_selector_cluster)) {
            return true;
        }

        // Short cluster ending in arg-taking `o`/`O` (`-eo etime`, `-axo cmd`):
        // next word is the format list, not an option cluster.
        if s.starts_with('-') && !s.starts_with("--") && s.ends_with(['o', 'O']) {
            skip_next = true;
            continue;
        }
    }
    false
}

/// Check whether the command words (already parsed by tree-sitter) match one of
/// the known safe command prefixes.
fn is_safe_command_words(words: &[String]) -> bool {
    if words.is_empty() {
        return false;
    }
    if rg_has_pre_flag(words) {
        return false;
    }
    if kubectl_has_unsafe_flag(words) {
        return false;
    }
    if ps_dumps_environment(words) {
        return false;
    }
    // Git rides its own shared decision helper (verb allowlist + unsafe-option
    // table in `exec_risk.rs`), not the string prefixes below.
    if words.first().map(String::as_str) == Some("git") {
        return git_words_are_read_only_query(words);
    }
    let joined = words.join(" ");
    is_safe_command_words_str(&joined)
}

fn matches_command_prefix(cmd: &str, pattern: &str) -> bool {
    cmd == pattern || (cmd.starts_with(pattern) && cmd.as_bytes().get(pattern.len()) == Some(&b' '))
}

/// `git <read-only verb>` prefix match, derived from the single
/// [`SAFE_GIT_SUBCOMMANDS`] verb table. String-level only (whitelist scope /
/// fallback) — the words paths decide via
/// [`git_words_are_read_only_query`], which also rejects unsafe options.
fn is_safe_git_query_prefix(cmd: &str) -> bool {
    cmd.strip_prefix("git ").is_some_and(|rest| {
        SAFE_GIT_SUBCOMMANDS
            .iter()
            .any(|verb| matches_command_prefix(rest, verb))
    })
}

/// Shared prefix check used by both the tree-sitter path and the fallback path.
fn is_safe_command_words_str(cmd: &str) -> bool {
    matches_command_prefix(cmd, "ls")
        || matches_command_prefix(cmd, "cat")
        || matches_command_prefix(cmd, "pwd")
        || matches_command_prefix(cmd, "date")
        || is_safe_git_query_prefix(cmd)
        || matches_command_prefix(cmd, "whoami")
        || matches_command_prefix(cmd, "hostname")
        || matches_command_prefix(cmd, "uptime")
        || matches_command_prefix(cmd, "grep")
        || matches_command_prefix(cmd, "rg")
        || matches_command_prefix(cmd, "kubectl get")
        || matches_command_prefix(cmd, "kubectl logs")
        || matches_command_prefix(cmd, "kubectl describe")
        || matches_command_prefix(cmd, "ps")
        || matches_command_prefix(cmd, "bin/explorer ls")
        || matches_command_prefix(cmd, "head")
        || matches_command_prefix(cmd, "tail")
        || matches_command_prefix(cmd, "wc")
        || matches_command_prefix(cmd, "sort")
        || matches_command_prefix(cmd, "uniq")
        || matches_command_prefix(cmd, "tr")
        || matches_command_prefix(cmd, "cut")
    // CWE-863: `tee` removed from safe-command list — it writes stdin
    // to arbitrary files, enabling pipelines like `cat data | tee /target` to
    // bypass edit permissions.
    //
    // `rg --pre` is excluded at the words level via [`rg_has_pre_flag`] — the
    // string form here cannot see flag structure reliably after join.
}

/// Whether an always-allow grant for `words` must pin to the exact full
/// command instead of a narrower prefix. Two families qualify: dangerous verbs
/// (`rm`, `git push`, …), which enforcement honors only as exact whole-command
/// grants, and exec vehicles (interpreters, package runners, `sudo`/`ssh`),
/// where a bare `python3`/`sudo git` prefix would authorize "run anything with
/// these arguments". Both [`default_always_allow_scope`] and
/// [`minimum_always_allow_scope`] pin to the full command for these, so the
/// offered default scope is never below the minimum and the two cannot drift
/// (see [`always_allow_scope_persists`], the predicate the prompt arrows use).
fn always_allow_scope_pinned(words: &[String]) -> bool {
    is_dangerous_command_words(words) || crate::permission::policy::head_is_exec_vehicle(words)
}

/// Default always-allow whitelist scope (word count) for a parsed command.
///
/// Safe-listed prefixes (`ls`, `grep`, `git status`, `kubectl get`, …) scope
/// to exactly the safe prefix: persisting it grants nothing beyond the
/// built-in safe-command auto-allow, while baking the first path or pattern
/// into the prefix made every different-arg invocation re-prompt.
/// Everything else keeps the first-two-words-plus-flags default.
///
/// Scope narrowing applies only when the **full** invocation is safe-listed.
/// Otherwise a non-auto-allowed form like `rg --pre …` would still scope to
/// bare `rg`, and "Always allow" would re-open the preprocessor exec hole.
pub fn default_always_allow_scope(words: &[String]) -> usize {
    if words.is_empty() {
        return 0;
    }
    // Pinned commands (dangerous verbs, exec vehicles) offer only the full
    // command: a narrowed default like "Always allow: git push" would save a
    // rule that can never match, and "Always allow: sudo git" / "python3"
    // would authorize arbitrary arguments. Wrapped/chained forms whose
    // full-scope grant still cannot match get no row at all
    // (`always_allow_row_is_effective`).
    if always_allow_scope_pinned(words) {
        return words.len();
    }
    base_scope(words)
}

/// Default "Never allow" scope (word count) for a parsed command. Denies
/// honor prefixes for every command — "Never allow: git push" blocking all
/// pushes is the point — so the dangerous full-command pin does not apply.
pub fn default_always_deny_scope(words: &[String]) -> usize {
    if words.is_empty() {
        return 0;
    }
    base_scope(words)
}

/// Verb-plus-flags scope shared by the allow default (non-dangerous arm) and
/// the deny default.
fn base_scope(words: &[String]) -> usize {
    if is_safe_command_words(words) {
        if is_safe_command_words_str(&words[0]) {
            return 1;
        }
        if words.len() >= 2 && is_safe_command_words_str(&words[..2].join(" ")) {
            return 2;
        }
    }
    let mut n = words.len().min(2);
    while n < words.len() && words[n].starts_with('-') {
        n += 1;
    }
    n
}

/// Narrowest always-allow scope (word count) the prompt may offer for a
/// parsed command. Pinned commands ([`always_allow_scope_pinned`]: dangerous
/// verbs and exec vehicles) are held at the full command — only the exact
/// command the user saw may persist. Everything else narrows down to one word.
/// Deny scopes are not pinned (see [`default_always_deny_scope`]).
pub(crate) fn minimum_always_allow_scope(words: &[String]) -> usize {
    if always_allow_scope_pinned(words) {
        words.len()
    } else {
        1
    }
}

/// Check whether parsed command words begin with a known dangerous command.
///
/// Applied per chained segment. Critically, a segment matching this check
/// is NEVER auto-approved via a user whitelist — the user must always be
/// prompted for it. This preserves the invariant from the previous
/// `is_dangerous_command` script-level check, but applied to every
/// segment in a chain instead of only the start of the script.
fn is_dangerous_command_words(words: &[String]) -> bool {
    if words.is_empty() {
        return false;
    }
    let joined = words.join(" ");
    matches_command_prefix(&joined, "rm")
        || matches_command_prefix(&joined, "chmod")
        || matches_command_prefix(&joined, "chown")
        || matches_command_prefix(&joined, "chgrp")
        || matches_command_prefix(&joined, "chattr")
        || matches_command_prefix(&joined, "pkill")
        || matches_command_prefix(&joined, "kill")
        || matches_command_prefix(&joined, "killall")
        || matches_command_prefix(&joined, "git push")
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Managed-policy pin: yolo clamp + persisted bash clamp ──

    // ── Prompt-loop regression: a managed `Ask Bash(...)` rule on an
    //    auto-allowed command must reach the user prompt, never silently
    //    auto-allow ──
    //
    // The `Ask` helpers above wire a *dropped* gateway receiver and only infer
    // "a prompt was attempted" from a non-`Allow` decision. These tests instead
    // drive the real request loop end to end through a live `acp_gateway`
    // receiver and a mock client that RECORDS each prompt, so we can positively
    // assert whether the user was prompted — the exact behavior the segment
    // loop's `!policy_forced_prompt` guard protects.

    /// Boundary tests for the auto-mode gate-ask deferral and the invariant
    /// that MCP / web_fetch reach the classifier. Deferral eligibility itself
    /// is unit-tested in `gate_preflight`; these pin the end-to-end manager
    /// behavior (decision, prompt count, classifier calls, trigger label).
    mod auto_classifier_boundaries {}

    // ── Test-only bridging helpers ─────────────────────────────────
    //
    // The production helpers operate on parsed segment word lists. These
    // shims preserve the previous string-based test signatures so existing
    // assertions translate verbatim while exercising the new word-based
    // helpers.

    #[test]
    fn test_matches_command_prefix() {
        assert!(matches_command_prefix("ls", "ls"));
        assert!(matches_command_prefix("ls -la", "ls"));
        assert!(!matches_command_prefix("lsof", "ls"));
        assert!(matches_command_prefix("git status", "git status"));
        assert!(matches_command_prefix("git status --short", "git status"));
        assert!(!matches_command_prefix("git statusx", "git status"));
        assert!(matches_command_prefix("rm", "rm"));
        assert!(matches_command_prefix("rm -rf /", "rm"));
        assert!(!matches_command_prefix("rmdir", "rm"));
    }

    #[test]
    fn test_default_always_allow_scope() {
        let words = |s: &str| -> Vec<String> { s.split_whitespace().map(str::to_owned).collect() };
        // Safe single-word binaries scope to the binary alone.
        assert_eq!(default_always_allow_scope(&words("ls src/foo")), 1);
        assert_eq!(default_always_allow_scope(&words("ls -la src/")), 1);
        assert_eq!(default_always_allow_scope(&words("grep -r pattern .")), 1);
        assert_eq!(default_always_allow_scope(&words("rg -n pattern .")), 1);
        assert_eq!(default_always_allow_scope(&words("cat /etc/hosts")), 1);
        // Safe two-word prefixes scope to the prefix, dropping flags and args.
        assert_eq!(default_always_allow_scope(&words("git status --short")), 2);
        assert_eq!(
            default_always_allow_scope(&words("kubectl get pods -o json")),
            2
        );
        // Non-safe commands keep the two-words-plus-flags default.
        // `rg --pre` is not fully safe-listed, so do not narrow to bare `rg`.
        assert_eq!(
            default_always_allow_scope(&words("rg --pre cat pattern")),
            2
        );
        assert_eq!(
            default_always_allow_scope(&words("cargo check --workspace")),
            3
        );
        assert_eq!(default_always_allow_scope(&words("cargo test --lib")), 3);
        assert_eq!(default_always_allow_scope(&words("npm run build")), 2);
        // Prefix collisions with safe binaries stay on the default path.
        assert_eq!(default_always_allow_scope(&words("lsof -i :8080")), 2);
        assert_eq!(default_always_allow_scope(&[]), 0);
        assert_eq!(default_always_allow_scope(&words("pwd")), 1);
        assert_eq!(default_always_allow_scope(&words("git")), 1);
        // Dangerous commands honor only exact whole-command grants, so their
        // default scope is the full command — a "git push" prefix would save
        // a rule that can never match.
        assert_eq!(
            default_always_allow_scope(&words("git push origin main")),
            4
        );
        assert_eq!(default_always_allow_scope(&words("rm -rf target/debug")), 3);
        // …and the minimum pins there too, so narrowing cannot reach a
        // prefix that enforcement would never honor.
        assert_eq!(
            minimum_always_allow_scope(&words("git push origin main")),
            4
        );
        assert_eq!(minimum_always_allow_scope(&words("cargo test --lib")), 1);

        // Exec vehicles (interpreters, package runners, privilege escalators,
        // remote shells) pin the default AND the minimum to the full command:
        // a bare `python3`/`sudo git` prefix would authorize arbitrary args.
        // The two must agree so the offered default is never below the floor.
        for cmd in [
            "sudo git status",
            "python3 -u foo.py arg",
            "python3.13t script.py",
            "nodejs server.js",
            "/usr/bin/python3 tool.py",
            "ssh host uname -a",
        ] {
            let w = words(cmd);
            assert_eq!(
                default_always_allow_scope(&w),
                w.len(),
                "exec vehicle {cmd:?} must default to the full command",
            );
            assert_eq!(
                minimum_always_allow_scope(&w),
                w.len(),
                "exec vehicle {cmd:?} must floor to the full command",
            );
        }
    }

    // ── pipe-aware is_safe_command tests (tree-sitter based) ────────

    // CWE-183: Verify starts_with prefix collision is fixed.
    #[test]
    fn test_v020_prefix_collision_matches_command_prefix() {
        // Exact match (no args) must still be safe
        assert!(matches_command_prefix("tr", "tr"));
        // Command followed by a space (args) must be safe
        assert!(matches_command_prefix("tr a-z A-Z", "tr"));
        // Prefix collision: "tr" must NOT match "truncate"
        assert!(!matches_command_prefix("truncate", "tr"));
        assert!(!matches_command_prefix("truncate --size=0 file", "tr"));
        assert!(!matches_command_prefix("traceroute example.com", "tr"));
        assert!(!matches_command_prefix("trap handler SIGINT", "tr"));

        // Other short prefixes that could collide
        assert!(matches_command_prefix("ls", "ls"));
        assert!(matches_command_prefix("ls -la", "ls"));
        assert!(!matches_command_prefix("lsof", "ls"));
        assert!(!matches_command_prefix("lsblk", "ls"));

        assert!(matches_command_prefix("ps", "ps"));
        assert!(matches_command_prefix("ps aux", "ps"));
        assert!(!matches_command_prefix("psql", "ps"));

        assert!(matches_command_prefix("cat", "cat"));
        assert!(matches_command_prefix("cat file.txt", "cat"));
        assert!(!matches_command_prefix("catdoc file.doc", "cat"));

        assert!(matches_command_prefix("head", "head"));
        assert!(matches_command_prefix("head -5", "head"));
        assert!(!matches_command_prefix("headless-chrome", "head"));

        // Multi-word prefix
        assert!(matches_command_prefix("git log", "git log"));
        assert!(matches_command_prefix("git log --oneline", "git log"));
        assert!(!matches_command_prefix("git logger", "git log"));
    }

    // ── evaluate_bash_segments: per-segment scrutiny tests ─────────
    //
    // These cover the security bypasses that the previous primary-only
    // check allowed (`ls && rm -rf`, `cargo test && git push --force`, ...)
    // plus the natural multi-segment cases.

    mod mcp_pre_decision {}

    mod web_fetch_deny {}

}
