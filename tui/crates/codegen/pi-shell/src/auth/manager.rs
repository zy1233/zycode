//! `AuthManager` -- single source of truth for `auth.json` + the
//! in-memory bearer cache. Mutations go through `refresh_chain` or `update`; lock
//! and enrichment helpers live in submodules.

use chrono::{Duration, Utc};
use parking_lot::RwLock;
use pi_auth::bearer_suffix;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration as StdDuration;

#[path = "manager/enrichment.rs"]
mod enrichment;
#[path = "manager/lock.rs"]
pub(super) mod lock;
#[path = "manager/refresh_chain.rs"]
mod refresh_chain;

use lock::{LockAcquire, try_lock_auth_file_async};

use crate::util::dual_clock::DualClock;

use crate::auth::config::GrokComConfig;
use crate::auth::error::AuthError;
use crate::auth::token_type::TokenType;

#[cfg(test)]
use super::model::UserInfo;
use super::model::{
    AuthMode, GrokAuth, early_invalidation, is_expired, is_expired_with_buffer, lookup_auth,
};
use super::refresh::resolve_refresh_credential;
use super::storage::{
    read_auth_json, read_auth_json_or_empty_recovering_corrupt, write_auth_json,
};

#[cfg(test)]
use chrono::DateTime;
#[cfg(test)]
use enrichment::apply_user_info_enrichment;

#[cfg(test)]
use super::model::AuthStore;
use super::model::LEGACY_SCOPE;

/// Why a token refresh is being requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefreshReason {
    /// Pre-request check. Return cached token if still valid.
    PreRequest,
    /// Server returned 401/403. Must obtain a different token.
    ServerRejected,
}

/// Why [`AuthManager::try_use_disk_token`] — the single enforcement point
/// for disk-token adoption — declined a disk token. Names the decision
/// instead of collapsing every decline into a bare `None`, so callers can
/// carry it into the structured log and tests can assert the exact guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiskTokenDecline {
    /// No token on disk for this scope (or `auth.json` was unreadable).
    Missing,
    /// The disk token is expired (buffer-inclusive, like every adopt path).
    Expired,
    /// The disk token was minted before the live in-memory one (beyond skew
    /// tolerance): disk lagging memory (`update()` keeps a successful mint
    /// in memory when its disk write fails), not a sibling rotation.
    LaggingMemoryMint,
    /// `ServerRejected` only: the disk key matches the rejected bearer, so
    /// no sibling has refreshed yet.
    SameKeyAsRejected,
}

impl DiskTokenDecline {
    /// Stable name for structured-log payloads.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Expired => "expired",
            Self::LaggingMemoryMint => "lagging_memory_mint",
            Self::SameKeyAsRejected => "same_key_as_rejected",
        }
    }
}

/// Timeout for acquiring the advisory `auth.json.lock` file lock.
/// Used by advisory (non-critical) lock sites: `flow.rs`, `enrichment.rs`,
/// `recovery.rs`.
pub(crate) const AUTH_LOCK_TIMEOUT: StdDuration = StdDuration::from_secs(10);

/// Lock timeout for `refresh_chain`, held across the IdP call to prevent
/// refresh-token reuse. Sized against the OIDC exchange that actually holds
/// the flock: one refresh POST gets a 15s HTTP budget with up to two retries
/// (`refresh_retry_policy` in `auth/oidc/protocol.rs`), plus discovery and
/// JWKS fetches on a cold cache. A healthy single attempt fits with margin;
/// a degraded IdP running the full retry ladder does not — followers then go
/// transient at 25s + `LOCK_TIMEOUT_WAIT` instead of waiting the ladder out.
/// Deliberate tradeoff: adopt-or-transient is the design, so a follower that
/// cannot adopt a sibling's mint retries on its caller's backoff rather than
/// pinning startup-path callers behind a slow leader (pre-fix: 45s waits).
pub(crate) const REFRESH_LOCK_TIMEOUT: StdDuration = StdDuration::from_secs(25);

/// Budget for [`AuthManager::refresh_chain_bounded`] at RPC-path call sites:
/// covers one full healthy OIDC token attempt (15s HTTP budget) plus flock
/// acquisition margin, while staying below `REFRESH_LOCK_TIMEOUT`.
pub(crate) const BEST_EFFORT_REFRESH_TIMEOUT: StdDuration = StdDuration::from_secs(20);
const _: () = assert!(
    BEST_EFFORT_REFRESH_TIMEOUT.as_millis() < REFRESH_LOCK_TIMEOUT.as_millis(),
    "an RPC-path bounded refresh must never wait out a full lock convoy"
);
// Defense-in-depth pin of the pager's default 30s startup connect gate
// (30_000; not importable here): startup awaits are separately bounded well
// below it, but this keeps the flock budget from silently regrowing past the
// gate the field incident died on.
const _: () = assert!(
    REFRESH_LOCK_TIMEOUT.as_millis() + LOCK_TIMEOUT_WAIT.as_millis() < 30_000,
    "one lock acquisition attempt plus LOCK_TIMEOUT_WAIT must fit the pager's default startup gate"
);

/// How long to wait after a file lock timeout before re-reading disk,
/// giving the lock holder time to finish writing.
const LOCK_TIMEOUT_WAIT: StdDuration = StdDuration::from_secs(2);

/// Sticky permanent-refresh verdict, scoped to the credential that produced it
/// (`token_key`). The scope is what makes invalidation automatic: any other
/// credential reads through as "no failure", so no manual clearing is needed.
struct ScopedRefreshFailure {
    token_key: String,
    error: crate::auth::error::RefreshTokenFailedError,
    /// Two-clock timestamp (see [`DualClock`]): the TTL below is *real* time,
    /// so it must keep counting across a system sleep. The monotonic clock
    /// pauses during suspend — with it alone, a failure cached just before
    /// sleep would still short-circuit `auth()` for a further
    /// [`PERMANENT_FAILURE_TTL`] of *awake* time after wake, exactly when the
    /// user comes back and expects a recovered session.
    recorded_at: DualClock,
}

/// Auto-expiry safety net for the recoverable reasons (`ClientRejected`,
/// `Other`): they self-heal without re-login even if the credential never
/// changes. `RefreshTokenRejected` is excluded (see `is_sticky`). Independent
/// of `BACKOFF_INTERVAL` (equal value is coincidental). Measured on both
/// clocks — expires once *either* the monotonic or the wall clock passes the
/// bound, so it means "5 real minutes", not "5 awake minutes" (a suspend
/// doesn't extend it).
const PERMANENT_FAILURE_TTL: StdDuration = StdDuration::from_secs(300);

/// Single source of truth for `auth.json` + the in-memory bearer.
///
/// Lock order: `refresh_lock` (async) -> the sync locks (`inner` / `refresher`
/// / `permanent_failure`), never co-held; `permanent_failure()`
/// reads `permanent_failure` first and only then `inner` (via
/// `attempted_verdict_key`, when a verdict is stored), never co-held. Never hold
/// a `parking_lot` guard across `.await`. Refreshers return [`RefreshOutcome`]
/// for `refresh_chain` to apply.
/// Redacted `Debug` so `AuthManager` (held via `Arc` inside `Debug`-derived
/// types like `PersistenceMsg`) never leaks credentials into logs or panics.
impl std::fmt::Debug for AuthManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthManager").finish_non_exhaustive()
    }
}

pub struct AuthManager {
    /// In-memory bearer. Mutate via [`Self::with_inner_write`] or
    /// [`Self::refresh_chain`]; the closure helpers' sync return type
    /// enforces "no `.await` while holding the lock". `Arc`
    /// so the spawned `/user` enrichment task can write back.
    inner: Arc<RwLock<Option<GrokAuth>>>,
    path: PathBuf,
    scope: String,
    grok_com_config: GrokComConfig,
    proxy_base_url: String,
    /// Serializes concurrent refresh attempts (async, held across .await).
    refresh_lock: tokio::sync::Mutex<()>,
    permanent_failure: RwLock<Option<ScopedRefreshFailure>>,
    /// Last state `read_disk_auth` observed for this manager's scope.
    /// Drives transition-level unified logging: hot retry loops read the
    /// disk every few seconds, so per-read logging would flood and no
    /// logging leaves auth.json loss invisible in production captures.
    disk_state: RwLock<Option<DiskAuthState>>,
    /// See [`Self::cached_disk_api_key`].
    static_key_cache: parking_lot::Mutex<Option<StaticKeyCacheEntry>>,
    /// Model `api_key` / resolved `env_key` for voice/tools without a session.
    /// Not a session token (those live on `inner`). Prefers over disk; env wins.
    process_static_api_key: parking_lot::RwLock<Option<String>>,
    /// Test-only override for [`AuthManager::is_devbox_environment`]. CI runs in
    /// K8s pods where the real check is `true`, which would otherwise let
    /// `DevboxRecovery` adopt a seeded valid token; `Some(_)` pins the result.
    #[cfg(test)]
    devbox_override: parking_lot::Mutex<Option<bool>>,
}

/// Discriminated outcome of a disk read, for transition logging.
/// `Ok` = entry present (possibly expired); the rest explain *why*
/// `read_disk_auth` returned `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiskAuthState {
    /// auth.json readable and the scope entry exists.
    Ok,
    /// auth.json does not exist.
    FileMissing,
    /// auth.json readable but has no usable entry for this scope
    /// (scope removed, or only a skipped legacy WebLogin entry).
    EntryMissing,
    /// auth.json exists but could not be read (corrupt JSON, permission
    /// or I/O error).
    Unreadable,
}

/// On-disk outcome of [`AuthManager::remove_scope_impl`], emitted as the
/// `disk_mutation` field of the `auth: scope removed from auth.json` event so a
/// deliberate removal stays distinguishable from accidental credential loss.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeRemoval {
    /// Scope entry dropped; other scopes remain.
    EntryRemoved,
    /// Last scope dropped; auth.json deleted.
    FileDeleted,
    /// Lock unavailable (held by another process); disk left untouched.
    SkippedLockUnavailable,
    /// Lock held but auth.json was unreadable; disk left untouched.
    SkippedUnreadable,
}

impl ScopeRemoval {
    /// Stable telemetry label for the `disk_mutation` field.
    fn label(self) -> &'static str {
        match self {
            Self::EntryRemoved => "entry removed",
            Self::FileDeleted => "file deleted (no scopes left)",
            Self::SkippedLockUnavailable => "skipped (lock unavailable)",
            Self::SkippedUnreadable => "skipped (auth.json unreadable)",
        }
    }
}

// ── Construction + builders ──────────────────────────────────────────

impl AuthManager {
    pub fn new(grok_home: &Path, grok_com_config: GrokComConfig) -> Self {
        let scope = grok_com_config.auth_scope();
        let proxy_base_url =
            crate::agent::config::EndpointsConfig::from_effective_config().proxy_url();

        pi_telemetry::unified_log::info(
            "AuthManager::new",
            None,
            Some(serde_json::json!({
                "scope": &scope,
                "grok_home": grok_home.display().to_string(),
                "HOME": std::env::var("HOME").unwrap_or_else(|_| "(unset)".into()),
                "GROK_HOME": std::env::var("GROK_HOME").unwrap_or_else(|_| "(unset)".into()),
                "GROK_AUTH_PATH": std::env::var("GROK_AUTH_PATH").unwrap_or_else(|_| "(unset)".into()),
                "GROK_AUTH": std::env::var("GROK_AUTH").map(|_| "(set)".to_string()).unwrap_or_else(|_| "(unset)".into()),
            })),
        );

        // GROK_AUTH_PATH: custom file path (overrides default $GROK_HOME/auth.json).
        // Resolved before the GROK_AUTH branch so inline-credential managers
        // also honor it: their later refresh persistence (`update()`) writes to
        // this path, and previously the inline branch hardcoded the default —
        // silently splitting reads (inline) from writes (default path).
        let path = std::env::var("GROK_AUTH_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| grok_home.join("auth.json"));

        // GROK_AUTH: inline JSON credentials (highest priority, read-only).
        if let Ok(inline_json) = std::env::var("GROK_AUTH") {
            if let Ok(auth) = serde_json::from_str::<GrokAuth>(&inline_json) {
                return Self::assemble(
                    Some(auth),
                    path,
                    scope,
                    grok_com_config,
                    proxy_base_url,
                    None,
                );
            }
            tracing::warn!("GROK_AUTH set but failed to parse as JSON, falling back to file");
        }

        let (auth, auth_read_detail, initial_disk_state) = match read_auth_json(&path) {
            Ok(map) => {
                let found = lookup_auth(&map, &scope);
                // If lookup_auth skipped a legacy WebLogin token, remove the
                // stale scope entry from auth.json so it is not re-evaluated
                // on every launch.
                if found.is_none()
                    && map
                        .get(LEGACY_SCOPE)
                        .is_some_and(|a| a.auth_mode == AuthMode::WebLogin)
                {
                    // Best-effort cleanup under advisory lock (consistent with
                    // other auth.json writers). Non-blocking: if the lock is
                    // held by a concurrent process, skip — retried next launch.
                    if let Some(_lock) = lock::try_lock_auth_file_nonblocking(&path) {
                        let mut cleaned = map.clone();
                        cleaned.remove(LEGACY_SCOPE);
                        let _ = write_auth_json(&path, &cleaned);
                        tracing::debug!("auth: removed stale WebLogin scope from auth.json");
                        // lock released on drop
                    } else {
                        tracing::debug!("auth: skipped WebLogin cleanup (lock unavailable)");
                    }
                }
                let detail = serde_json::json!({
                    "read": "ok",
                    "resolved_path": path.display().to_string(),
                    "scopes_on_disk": map.keys().collect::<Vec<_>>(),
                    "target_scope": &scope,
                    "found": found.is_some(),
                    "auth_mode": found.as_ref().map(|a| format!("{:?}", a.auth_mode)),
                    "is_expired": found.as_ref().map(is_expired),
                    "key_prefix": found.as_ref().map(|a| bearer_suffix(&a.key).to_owned()),
                });
                let state = if found.is_some() {
                    DiskAuthState::Ok
                } else {
                    DiskAuthState::EntryMissing
                };
                (found, detail, state)
            }
            Err(e) => {
                let detail = serde_json::json!({
                    "read": "error",
                    "error": e.to_string(),
                    "path": path.display().to_string(),
                    "path_exists": path.exists(),
                });
                let state = if e.kind() == std::io::ErrorKind::NotFound {
                    DiskAuthState::FileMissing
                } else {
                    DiskAuthState::Unreadable
                };
                (None, detail, state)
            }
        };
        pi_telemetry::unified_log::info(
            "AuthManager::new auth.json load result",
            None,
            Some(auth_read_detail),
        );

        let manager = Self::assemble(
            auth,
            path,
            scope,
            grok_com_config,
            proxy_base_url,
            Some(initial_disk_state),
        );
        // Clear a wrong-team session left on disk before the pin was deployed,
        // so the first launch forces a compliant login.
        manager.enforce_pin_on_loaded_token();
        manager
    }

    /// Single field-assembly point for [`Self::new`]'s two construction paths
    /// (inline `GROK_AUTH` vs. on-disk `auth.json`), which differ only in the
    /// threaded fields. One literal means a newly added field can't be silently
    /// dropped from one branch.
    fn assemble(
        inner: Option<GrokAuth>,
        path: PathBuf,
        scope: String,
        grok_com_config: GrokComConfig,
        proxy_base_url: String,
        disk_state: Option<DiskAuthState>,
    ) -> Self {
        Self {
            inner: Arc::new(RwLock::new(inner)),
            path,
            scope,
            grok_com_config,
            proxy_base_url,
            refresh_lock: tokio::sync::Mutex::new(()),
            permanent_failure: RwLock::new(None),
            disk_state: RwLock::new(disk_state),
            static_key_cache: parking_lot::Mutex::new(None),
            process_static_api_key: parking_lot::RwLock::new(None),
            #[cfg(test)]
            devbox_override: parking_lot::Mutex::new(None),
        }
    }

    /// Clear the disk-loaded token if it violates the team pin (startup only;
    /// the read/dispense gates cover everything cached afterwards).
    fn enforce_pin_on_loaded_token(&self) {
        let loaded = self.inner.read().clone();
        if let Some(auth) = loaded
            && let Some(e) = self.cached_token_policy_error(&auth)
        {
            self.reject_and_clear(&e);
        }
    }

    // ── State mutation (clear, hot_swap, update) ──────────────────────

    pub(crate) fn clear(&self) -> std::io::Result<()> {
        self.remove_scope(&self.scope)
    }

    /// Remove a scope entry from auth.json. When `scope == self.scope`, also
    /// drops in-memory auth so a later `auth()` reports `NotLoggedIn`, not stale
    /// `invalid_grant` (the scoped verdict reads inert with no credential).
    /// Empties auth.json by deleting the file.
    ///
    /// Best-effort: takes a non-blocking lock and skips the disk write if
    /// another process holds it (the stale entry is cleaned up on next launch).
    pub(crate) fn remove_scope(&self, scope: &str) -> std::io::Result<()> {
        self.remove_scope_impl(scope)
    }

    fn remove_scope_impl(&self, scope: &str) -> std::io::Result<()> {
        let disk_mutation = if let Some(_lock) = lock::try_lock_auth_file_nonblocking(&self.path) {
            self.write_scope_removal(scope)? // lock released on drop
        } else {
            ScopeRemoval::SkippedLockUnavailable
        };
        // Intentional removal must be attributable from unified.jsonl:
        // downstream, a deliberately deleted auth.json is indistinguishable
        // from accidental loss (corruption, external deletion).
        pi_telemetry::unified_log::warn(
            "auth: scope removed from auth.json",
            None,
            Some(serde_json::json!({
                "scope": scope,
                "is_current_scope": scope == self.scope,
                "disk_mutation": disk_mutation.label(),
                "path": self.path.display().to_string(),
            })),
        );
        if scope == self.scope {
            self.clear_inner();
            // Intentional logout/scope removal: drop sticky permanent so the
            // next state is NotLoggedIn, not a retained invalid_grant verdict.
            *self.permanent_failure.write() = None;
        }
        Ok(())
    }

    /// Drop `scope` from auth.json and persist, deleting the file when the last
    /// scope is gone. Caller holds the `auth.json` lock (taken by
    /// [`Self::remove_scope_impl`]).
    fn write_scope_removal(&self, scope: &str) -> std::io::Result<ScopeRemoval> {
        let Ok(mut auth_store) = read_auth_json(&self.path) else {
            return Ok(ScopeRemoval::SkippedUnreadable);
        };
        auth_store.remove(scope);
        if auth_store.is_empty() {
            let _ = std::fs::remove_file(&self.path);
            Ok(ScopeRemoval::FileDeleted)
        } else {
            write_auth_json(&self.path, &auth_store)?;
            Ok(ScopeRemoval::EntryRemoved)
        }
    }

    /// Drop the in-memory auth. Sticky `RefreshTokenRejected` still
    /// short-circuits with no live credential until a wire-valid login;
    /// non-sticky verdicts read absent once their scoped key is gone.
    fn clear_inner(&self) {
        *self.inner.write() = None;
    }

    // ── Read methods ─────────────────────────────────────────────────
    //
    // | wire-bound bearer            | `auth().await` / `get_valid_token().await` |
    // | cached, no refresh           | `current()` (5-min buffer) |
    // | any in-memory bearer         | `current_or_expired()` |
    // | expired entry (for its RT)   | `expired_auth()` |
    // | "have credentials at all?"   | `is_expired()` |
    // | bypass memory, read disk     | `read_disk_auth()` |

    // ── Login-policy enforcement (force_login_team_uuid) ──────────────
    //
    // The team pin is enforced wherever the manager hands out a session token,
    // not only on fresh login: sync reads (`current`/`expired_auth`) hide a
    // violating token; the async gates (`auth`, recovery) and `new()` also
    // clear `auth.json` to force a compliant re-login.

    /// `Some(error)` when a `force_login_team_uuid` pin is set and the token's
    /// team principal isn't allowed; `None` when compliant or unpinned.
    ///
    /// Reads the principal from the token's own (unverified) JWT claim —
    /// fail-fast defense-in-depth, not the security boundary (the server is
    /// authoritative). An API-key session is rejected under the kill switch,
    /// else allowed.
    pub(crate) fn cached_token_policy_error(&self, auth: &GrokAuth) -> Option<AuthError> {
        if auth.auth_mode == AuthMode::ApiKey {
            // Else enforce_disable_api_key_auth swaps the key for itself (no-op).
            return self
                .grok_com_config
                .api_key_auth_disabled()
                .then_some(AuthError::ApiKeyAuthDisabled);
        }
        let policy = crate::auth::oidc::login_principal_policy(&self.grok_com_config)?;
        let actual = crate::auth::oidc::peek_access_token_principal_id(&auth.key);
        crate::auth::oidc::enforce_login_principal(Some(&policy), actual.as_deref())
            .err()
            .map(|e| AuthError::PinnedTeamMismatch {
                message: e.to_string(),
            })
    }

    /// Log and clear a policy-violating session (disk + memory) so the next
    /// launch forces a fresh, compliant login.
    pub(crate) fn reject_and_clear(&self, error: &AuthError) {
        let policy = match error {
            AuthError::PinnedTeamMismatch { .. } => "team_pin",
            AuthError::ApiKeyAuthDisabled => "api_key_disabled",
            _ => "login_policy",
        };
        pi_telemetry::unified_log::warn(
            "auth: cached session rejected by login policy; clearing",
            None,
            Some(serde_json::json!({ "policy": policy, "reason": error.to_string() })),
        );
        if let Err(e) = self.clear() {
            tracing::warn!(error = %e, "auth: failed to clear policy-violating session");
        }
    }

    /// Hide a cached token rejected by the login policy. No clear here (keeps
    /// the sync read path lock-free); `auth()`/recovery/`new()` do the clearing.
    fn vet_cached(&self, auth: GrokAuth) -> Option<GrokAuth> {
        match self.cached_token_policy_error(&auth) {
            None => Some(auth),
            Some(e) => {
                tracing::debug!(error = %e, "auth: hiding cached session rejected by login policy");
                None
            }
        }
    }

    /// Cached in-memory token if outside the early-invalidation buffer.
    pub(crate) fn current(&self) -> Option<GrokAuth> {
        let auth = self
            .inner
            .read()
            .as_ref()
            .filter(|a| !self.is_token_expired(a))
            .cloned()?;
        self.vet_cached(auth)
    }

    /// Closure-scoped write. Sync return type prevents `.await` while
    /// the lock is held. Prefer this over `self.inner.write()`.
    #[inline]
    pub(crate) fn with_inner_write<R>(&self, f: impl FnOnce(&mut Option<GrokAuth>) -> R) -> R {
        let mut guard = self.inner.write();
        f(&mut guard)
    }

    /// Closure-scoped read counterpart to [`Self::with_inner_write`].
    #[inline]
    pub(crate) fn with_inner_read<R>(&self, f: impl FnOnce(Option<&GrokAuth>) -> R) -> R {
        let guard = self.inner.read();
        f(guard.as_ref())
    }


    /// In-memory bearer regardless of the early-invalidation buffer.
    /// Prefer [`Self::auth`] when `.await` is available.
    pub(crate) fn current_or_expired(&self) -> Option<GrokAuth> {
        self.current().or_else(|| self.expired_auth())
    }

    /// Cached token if still wire-valid ([`Self::is_token_hard_expired`]),
    /// ignoring the early-invalidation buffer. For sync callers that cannot
    /// refresh and must not demote a still-accepted token.
    pub(crate) fn current_wire_valid(&self) -> Option<GrokAuth> {
        let auth = self
            .inner
            .read()
            .as_ref()
            .filter(|a| !self.is_token_hard_expired(a))
            .cloned()?;
        self.vet_cached(auth)
    }

    /// Expired in-memory entry (for its `refresh_token`).
    pub(crate) fn expired_auth(&self) -> Option<GrokAuth> {
        let auth = self
            .inner
            .read()
            .as_ref()
            .filter(|a| self.is_token_expired(a))
            .cloned()?;
        self.vet_cached(auth)
    }

    /// Expiry policy: `expires_at - early_invalidation` if present;
    /// `External` with `auth_token_ttl` -> `create_time + ttl`;
    /// fallback `create_time + 30d` (WebLogin-style).
    fn is_token_expired(&self, auth: &GrokAuth) -> bool {
        self.token_expired_with_buffer(auth, early_invalidation())
    }

    /// Actual (hard) expiry: the instant the proxy would actually reject the
    /// token, with no early-invalidation margin. The export gate
    /// ([`Self::has_usable_token`]) uses this instead of [`Self::is_token_expired`]
    /// because a token still inside the buffer is sent — and accepted — on the
    /// wire via `current_or_expired()`, so it must not count as unusable.
    fn is_token_hard_expired(&self, auth: &GrokAuth) -> bool {
        self.token_expired_with_buffer(auth, Duration::zero())
    }

    fn token_expired_with_buffer(&self, auth: &GrokAuth, buffer: Duration) -> bool {
        if auth.expires_at.is_some() {
            return is_expired_with_buffer(auth, buffer);
        }
        if auth.auth_mode == AuthMode::External
            && let Some(ttl) = self.grok_com_config.auth_token_ttl
        {
            let age = Utc::now().signed_duration_since(auth.create_time);
            return age >= Duration::seconds(ttl as i64) - buffer;
        }
        is_expired_with_buffer(auth, buffer)
    }

    // ── Persistence + enrichment ──────────────────────────────────────


    /// Persist to disk and cache without spawning the background `/user` task
    /// (already merged inline, or a stale fetch must not race a fresh write).
    pub(crate) async fn save_without_enrichment(
        &self,
        auth: GrokAuth,
    ) -> std::io::Result<GrokAuth> {
        let started = std::time::Instant::now();
        let map = match read_auth_json_or_empty_recovering_corrupt(&self.path) {
            Ok(map) => map,
            Err(e) => {
                // Non-recoverable error — keep conservative.
                tracing::warn!(error = %e, "auth: read failed, updating in-memory only (no enrichment)");
                pi_telemetry::unified_log::warn(
                    "auth update skipped disk write (read failed, no enrichment)",
                    None,
                    Some(serde_json::json!({ "error": e.to_string() })),
                );
                self.with_inner_write(|inner| *inner = Some(auth.clone()));
                return Ok(auth);
            }
        };
        let mut map = map;
        tracing::debug!(scope = %self.scope, "auth: storing token (no enrichment)");
        map.insert(self.scope.clone(), auth.clone());
        let write_result = write_auth_json(&self.path, &map);
        let elapsed_ms = started.elapsed().as_millis() as u64;
        match &write_result {
            Ok(()) => pi_telemetry::unified_log::info(
                "auth update disk written (no enrichment)",
                None,
                Some(serde_json::json!({
                    "rt_prefix": auth.refresh_token.as_deref().map(bearer_suffix),
                    "key_prefix": bearer_suffix(&auth.key),
                    "elapsed_ms": elapsed_ms,
                })),
            ),
            Err(e) => pi_telemetry::unified_log::error(
                "auth update disk write failed (no enrichment)",
                None,
                Some(serde_json::json!({
                    "error": e.to_string(),
                    "elapsed_ms": elapsed_ms,
                })),
            ),
        }
        // Always update in-memory, even if disk write failed (see update()).
        *self.permanent_failure.write() = None;
        self.with_inner_write(|inner| *inner = Some(auth.clone()));
        write_result?;
        Ok(auth)
    }

    /// Spawn the `/user` enrichment task; body in the `enrichment` submodule.
    fn spawn_user_info_enrichment(self: &Arc<Self>, auth: GrokAuth) {
        enrichment::spawn(Arc::clone(self), auth);
    }


    /// Hot-swap credentials (called by config watcher). Does NOT write to disk.
    /// Clears a sticky permanent verdict only when the new bearer is wire-valid
    /// (login / sibling adopt). Hard-expired swaps keep the sticky short-circuit
    /// so a dead RT is not re-tried until a real login.
    pub(crate) fn hot_swap(&self, new_auth: GrokAuth) {
        if !self.is_token_hard_expired(&new_auth) {
            *self.permanent_failure.write() = None;
        }
        self.with_inner_write(|inner| *inner = Some(new_auth));
    }

    // ── Disk I/O helpers ──────────────────────────────────────────────

    /// Accept a sibling-rotated disk token. On `ServerRejected`, the
    /// disk key must differ from in-memory (else no one refreshed).
    ///
    /// Single enforcement point for disk adoption: `try_adopt_disk_token`
    /// (refresh chains) and `pick_up_sibling_token` (`auth()` / proactive
    /// loop) both route here, so the guards and the shared `hot_swap`
    /// cannot drift between the two paths.
    pub(crate) fn try_use_disk_token(
        &self,
        disk_auth: Option<&GrokAuth>,
        reason: RefreshReason,
    ) -> Result<GrokAuth, DiskTokenDecline> {
        let Some(disk_auth) = disk_auth else {
            return Err(DiskTokenDecline::Missing);
        };
        if self.is_token_expired(disk_auth) {
            return Err(DiskTokenDecline::Expired);
        }
        // A disk token minted before the live in-memory one is not a sibling
        // rotation — it's disk lagging memory (`update()` keeps a successful
        // mint in memory when its disk write fails). Adopting it would clobber
        // the fresher credential; on `ServerRejected` it would restore the very
        // bearer the caller is rejecting. Skew tolerance: on a shared/networked
        // auth.json a sibling machine's clock can stamp a genuinely newer
        // rotation slightly older, so fail toward adoption within the window —
        // a wrong adopt self-corrects via 401 -> ServerRejected, a wrong mint
        // burns the refresh-token family (60s matches PROVIDER_TOKEN_EXPIRY_SKEW).
        const DISK_MINT_SKEW_TOLERANCE: Duration = Duration::seconds(60);
        // `current_or_expired()`, not `current()`: adoption runs exactly when
        // the live bearer needs a refresh — canonically inside the five-minute
        // early-invalidation buffer, which `current()` hides. Reading through
        // `current()` skipped this guard in precisely the window that routes
        // callers here; a buffered bearer is still the newest local mint and
        // must not be clobbered by a lagging disk token.
        if let Some(current) = self.current_or_expired()
            && disk_auth.create_time + DISK_MINT_SKEW_TOLERANCE < current.create_time
        {
            return Err(DiskTokenDecline::LaggingMemoryMint);
        }
        if reason == RefreshReason::ServerRejected {
            let current_key = self.inner.read().as_ref().map(|a| a.key.clone());
            if current_key.as_deref() == Some(&disk_auth.key) {
                return Err(DiskTokenDecline::SameKeyAsRejected);
            }
        }
        tracing::info!("auth: another process already refreshed, using disk token");
        self.hot_swap(disk_auth.clone());
        Ok(disk_auth.clone())
    }

    /// Re-read disk and try to adopt a sibling-written token, emitting
    /// telemetry on success. Combines `read_disk_auth` +
    /// `try_use_disk_token` + the structured log that was previously
    /// duplicated at each callsite in `refresh_chain`.
    fn try_adopt_disk_token(&self, reason: RefreshReason, msg: &str) -> Option<GrokAuth> {
        let disk_auth = self.read_disk_auth();
        // Snapshot the pre-adoption key BEFORE `try_use_disk_token` hot-swaps
        // the in-memory bearer: reading it afterwards always yielded `None` /
        // `key_changed: true`, corrupting the prev/adopted attribution this
        // log exists to capture.
        let prev = self
            .current_or_expired()
            .map(|a| bearer_suffix(&a.key).to_owned());
        let refreshed = match self.try_use_disk_token(disk_auth.as_ref(), reason) {
            Ok(refreshed) => refreshed,
            // `Missing` / `Expired` are the steady state at every
            // refresh-chain callsite (usually there is no sibling token to
            // adopt); only the two guard declines are decisions worth a
            // structured-log line when reconstructing a rotation chain.
            Err(
                decline @ (DiskTokenDecline::LaggingMemoryMint
                | DiskTokenDecline::SameKeyAsRejected),
            ) => {
                pi_telemetry::unified_log::info(
                    "auth: disk token declined",
                    None,
                    Some(serde_json::json!({
                        "decline": decline.as_str(),
                        "refresh_reason": format!("{reason:?}"),
                        "prev_key_prefix": prev,
                        "disk_key_prefix": disk_auth.as_ref().map(|a| bearer_suffix(&a.key)),
                    })),
                );
                return None;
            }
            Err(_) => return None,
        };
        let adopted = bearer_suffix(&refreshed.key);
        pi_telemetry::unified_log::info(
            msg,
            None,
            Some(serde_json::json!({
                "adopted_key_prefix": adopted,
                "prev_key_prefix": prev,
                "key_changed": prev.as_deref() != Some(adopted),
            })),
        );
        Some(refreshed)
    }




    /// Re-read `auth.json` from disk without updating in-memory state.
    pub(crate) fn read_disk_auth(&self) -> Option<GrokAuth> {
        self.read_disk_auth_with_state().0
    }

    /// Disk read for the configured scope with NO observation side effects (no
    /// `disk_state` write, no transition telemetry). For side-effect-free
    /// getters like [`Self::attempted_verdict_key`]; prefer [`Self::read_disk_auth`]
    /// when the read should drive transition logging.
    fn read_disk_auth_silent(&self) -> Option<GrokAuth> {
        read_auth_json(&self.path)
            .ok()
            .and_then(|map| lookup_auth(&map, &self.scope))
    }

    /// Like [`read_disk_auth`] but also returns the [`DiskAuthState`] so callers
    /// can tell a transient disk anomaly (`FileMissing`/`Unreadable`) apart from
    /// a genuine logout (`EntryMissing`). Observes the state for transition
    /// logging, exactly like `read_disk_auth`.
    pub(crate) fn read_disk_auth_with_state(&self) -> (Option<GrokAuth>, DiskAuthState) {
        let (auth, state, err_detail) = match read_auth_json(&self.path) {
            Ok(map) => {
                let found = lookup_auth(&map, &self.scope);
                let state = if found.is_some() {
                    DiskAuthState::Ok
                } else {
                    DiskAuthState::EntryMissing
                };
                (found, state, None)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (None, DiskAuthState::FileMissing, None)
            }
            Err(e) => {
                tracing::warn!(
                    path = %self.path.display(),
                    error = %e,
                    "auth: failed to read auth.json"
                );
                (None, DiskAuthState::Unreadable, Some(e.to_string()))
            }
        };
        self.observe_disk_state(state, auth.as_ref(), err_detail);
        (auth, state)
    }

    /// Transition-level unified logging for the on-disk auth state:
    /// exactly one line per state change. Hot retry loops must produce
    /// neither a log flood nor silence — a single attributable event at
    /// the moment auth.json disappears (and one when it returns).
    fn observe_disk_state(
        &self,
        new_state: DiskAuthState,
        auth: Option<&GrokAuth>,
        err_detail: Option<String>,
    ) {
        let prev = {
            let mut guard = self.disk_state.write();
            let prev = *guard;
            *guard = Some(new_state);
            prev
        };
        if prev == Some(new_state) {
            return;
        }
        let ctx = serde_json::json!({
            "from": prev.map(|s| format!("{s:?}")),
            "to": format!("{new_state:?}"),
            "path": self.path.display().to_string(),
            "scope": &self.scope,
            "error": err_detail,
            "key_prefix": auth.map(|a| bearer_suffix(&a.key).to_owned()),
            "has_refresh_token": auth.map(|a| a.refresh_token.is_some()),
            "is_expired": auth.map(is_expired),
        });
        match new_state {
            // Recovery (or first observation in GROK_AUTH mode).
            DiskAuthState::Ok => {
                pi_telemetry::unified_log::info("auth disk state: entry present", None, Some(ctx));
            }
            // Credential loss on disk — the line that answers "when did
            // auth.json disappear and what did this process see".
            DiskAuthState::FileMissing
            | DiskAuthState::EntryMissing
            | DiskAuthState::Unreadable => {
                pi_telemetry::unified_log::warn("auth disk state: entry lost", None, Some(ctx));
            }
        }
    }

    pub(crate) async fn try_lock_auth_file_async(
        &self,
        timeout: StdDuration,
        heartbeat: lock::Heartbeat,
    ) -> LockAcquire {
        try_lock_auth_file_async(&self.path, timeout, heartbeat).await
    }

    // ── Refresher setup ─────────────────────────────────────────────


    // ── Pre-request dispatch ──────────────────────────────────────────

    /// Pre-request entry point: per-`TokenType` dispatch. For just the key:
    /// [`Self::get_valid_token`].
    ///
    /// Also the team-pin gate: a cached/refreshed wrong-team session is cleared
    /// and rejected here, never handed to a consumer.
    #[tracing::instrument(skip(self), fields(token_type = tracing::field::Empty))]
    pub(crate) async fn auth(self: &Arc<Self>) -> Result<GrokAuth, AuthError> {
        let auth = self.auth_dispatch().await?;
        if let Some(e) = self.cached_token_policy_error(&auth) {
            self.reject_and_clear(&e);
            return Err(e);
        }
        Ok(auth)
    }

    async fn auth_dispatch(self: &Arc<Self>) -> Result<GrokAuth, AuthError> {
        // Snapshot inner ONCE for dispatch atomicity (closes a TOCTOU
        // where a concurrent `clear()` raced `token_type()` + `inner.read()`).
        let snapshot: Option<GrokAuth> = self.with_inner_read(|inner| inner.cloned());
        // Kept alongside `snapshot`, which the grace arm below consumes: the
        // devbox arms still need to name the credential they gave up on.
        let snapshot_key: Option<String> = snapshot.as_ref().map(|a| a.key.clone());
        let token_type = TokenType::from_auth(snapshot.as_ref());
        tracing::Span::current().record("token_type", tracing::field::debug(token_type));

        // Fast path (before permanent_failure so a hot_swap after
        // re-login isn't blocked by a stale failure).
        if let Some(ref auth) = snapshot
            && !self.is_token_expired(auth)
        {
            return Ok(auth.clone());
        }

        if let Some(err) = self.permanent_failure() {
            // The verdict is about the *refresh* token; a cached access token
            // that is still wire-valid ([`Self::is_token_hard_expired`]) is
            // usable regardless (no IdP).
            if let Some(ref auth) = snapshot
                && !self.is_token_hard_expired(auth)
            {
                return Ok(auth.clone());
            }
            // A sibling process may have refreshed while we were in
            // PermanentFailure. Check disk before giving up.
            if let Some(refreshed) = self.try_adopt_disk_token(
                RefreshReason::PreRequest,
                "auth: adopted sibling token during PermanentFailure in auth()",
            ) {
                return Ok(refreshed);
            }
            // On devboxes, try minting fresh credentials before giving up.
            // preferred_method=api_key forbids automatic OIDC mint.
            if !self.grok_com_config.blocks_automatic_oidc()
                && self.is_devbox_environment()
                && let Ok(auth) = self.try_devbox_recovery(snapshot_key.as_deref()).await
            {
                return Ok(auth);
            }
            return Err(err);
        }

        let result = match token_type {
            TokenType::None => Err(AuthError::NotLoggedIn),
            TokenType::ApiKey => {
                // The fast path above already returned for the valid case.
                // Reaching here means either the snapshot was empty (no
                // ApiKey loaded — surface NotLoggedIn) or the cached
                // api_key has aged past the 30-day TTL (surface
                // TokenExpiredNoRefresh so downstream consumers see
                // the same view as the UI's login screen, instead of
                // cloning the stale key and hitting 401 right after.
                if snapshot.is_some() {
                    Err(AuthError::TokenExpiredNoRefresh)
                } else {
                    Err(AuthError::NotLoggedIn)
                }
            }
            TokenType::LegacySession => {
                // Deliberate side effect: re-read auth.json under the
                // assumption that a sibling process (`grok login` from
                // another shell, the desktop app, etc.) may have refreshed
                // the on-disk credentials. `pick_up_sibling_token` only
                // mutates inner when the disk holds a *different valid*
                // token, so the common cache-hit case is a single read.
                // Documented at module level under "Lock ordering".
                self.pick_up_sibling_token();
                self.current().ok_or(AuthError::TokenExpiredNoRefresh)
            }
            TokenType::OidcSession | TokenType::ExternalBinary => {
                match self
                    .refresh_chain(token_type, RefreshReason::PreRequest)
                    .await
                {
                    Ok(auth) => Ok(auth),
                    Err(e) => {
                        // Grace for still wire-valid ATs on transient failures
                        // and retain-path permanents (ClientRejected / Other).
                        // RefreshTokenRejected discards AT+RT — never re-serve
                        // that snapshot even when it is only soft-expired.
                        let deny_grace = matches!(
                            &e,
                            AuthError::Refresh(crate::auth::RefreshTokenError::Permanent(pe))
                                if pe.reason
                                    == crate::auth::error::RefreshTokenFailedReason::RefreshTokenRejected
                        );
                        if !deny_grace
                            && let Some(auth) = snapshot
                            && !self.is_token_hard_expired(&auth)
                        {
                            tracing::debug!(
                                "auth: refresh failed but token still valid (grace), using cached"
                            );
                            Ok(auth)
                        } else {
                            Err(e)
                        }
                    }
                }
            }
        };

        // Devbox last-resort recovery: if all normal auth/refresh paths
        // failed and we're on a devbox, try minting fresh credentials via
        // the remote devbox login helper. Purges existing auth.json and writes only
        // the new OIDC entry so we start from a clean state.
        // preferred_method=api_key forbids automatic OIDC mint.
        if result.is_err()
            && !self.grok_com_config.blocks_automatic_oidc()
            && self.is_devbox_environment()
            && let Ok(auth) = self.try_devbox_recovery(snapshot_key.as_deref()).await
        {
            return Ok(auth);
        }

        result
    }

    /// Whether we're running inside a devbox environment. Wraps the free function
    /// so tests can pin it per-instance (CI may run in a container where it is `true`).
    pub(crate) fn is_devbox_environment(&self) -> bool {
        #[cfg(test)]
        if let Some(forced) = *self.devbox_override.lock() {
            return forced;
        }
        crate::auth::devbox_login::is_devbox_environment()
    }

    /// Force [`Self::is_devbox_environment`] in tests.
    #[cfg(test)]
    pub(crate) fn set_devbox_env_for_test(&self, is_devbox: bool) {
        *self.devbox_override.lock() = Some(is_devbox);
    }

    /// Last-resort devbox auth recovery: purge existing auth.json entirely
    /// and mint fresh OIDC credentials via the remote devbox login helper.
    /// Only callable on devboxes (where the local service-account token is
    /// available).
    ///
    /// Fail-closed under `preferred_method=api_key` (no automatic OIDC mint),
    /// including direct callers such as sampler 401 recovery.
    ///
    /// `unusable` is the credential the caller has already established cannot
    /// work — the bearer the server rejected, or the snapshot that failed to
    /// refresh. It is what makes the wait-on-the-lock double-check below mean
    /// "somebody else fixed this" instead of "the dead token is still here".
    pub(crate) async fn try_devbox_recovery(
        self: &Arc<Self>,
        unusable: Option<&str>,
    ) -> Result<GrokAuth, AuthError> {
        if self.grok_com_config.blocks_automatic_oidc() {
            tracing::debug!(
                "auth: devbox recovery skipped (preferred_method=api_key blocks automatic OIDC)"
            );
            pi_telemetry::unified_log::info(
                "auth: devbox recovery skipped (preferred_method=api_key)",
                None,
                None,
            );
            return Err(AuthError::NotLoggedIn);
        }

        let _guard = self.refresh_lock.lock().await;

        // Double-check: another task may have recovered while we waited. Only
        // a credential that is not the caller's `unusable` one counts. Without
        // that filter a 401 on a still-locally-valid bearer reports recovery
        // with the very token the server just rejected, and the caller
        // resubmits it until its retry budget runs out.
        if let Some(auth) = self
            .current()
            .filter(|auth| unusable != Some(auth.key.as_str()))
        {
            return Ok(auth);
        }

        tracing::info!("auth: attempting devbox recovery (purge + re-mint)");
        pi_telemetry::unified_log::info("auth: devbox recovery starting", None, None);

        // Raw mint: the `/user` merge would block up to 10s under refresh_lock.
        let new_auth = super::devbox_login::mint_devbox_auth_raw()
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "auth: devbox recovery mint failed");
                AuthError::transient_source(e)
            })?;

        // Purge auth.json so we start clean — removes any corrupted,
        // revoked, or legacy entries that caused the failure.
        let _ = tokio::fs::remove_file(&self.path).await;
        self.clear_inner();

        let auth = self.save_without_enrichment(new_auth).await.map_err(|e| {
            tracing::warn!(error = %e, "auth: devbox recovery save failed");
            AuthError::transient_source(e)
        })?;

        // ZDR flags arrive via the background `/user` merge, off the lock.
        self.spawn_user_info_enrichment(auth.clone());

        pi_telemetry::unified_log::info(
            "auth: devbox recovery succeeded",
            None,
            Some(serde_json::json!({
                "user_id": auth.user_id,
                "has_refresh_token": auth.refresh_token.is_some(),
                "expires_at": auth.expires_at.map(|e| e.to_rfc3339()),
            })),
        );

        Ok(auth)
    }

    /// Return the current valid token string, or an error.
    pub(crate) async fn get_valid_token(self: &Arc<Self>) -> Result<String, AuthError> {
        self.auth().await.map(|a| a.key)
    }

    // ── Refresh chain (single mutation point) ─────────────────────────


    /// Re-read auth.json from disk and update the in-memory cache (used by the
    /// refresh chains). Non-destructive: only updates in-memory if disk has a
    /// different valid token that passes the shared adoption guards in
    /// [`Self::try_use_disk_token`] (a sibling process wrote a fresher one).
    ///
    /// Returns `true` only when in-memory state was actually replaced, so
    /// callers can log adoption truthfully instead of inferring it from
    /// "we have a token now" — which is also true when our own token was fine
    /// all along, and made the proactive-refresh log actively misleading when
    /// reconstructing a rotation chain after an incident.
    pub(crate) fn pick_up_sibling_token(&self) -> bool {
        let auth = match read_auth_json(&self.path) {
            Ok(map) => lookup_auth(&map, &self.scope),
            _ => None,
        };
        // Same-key disk state is "nothing to adopt" under this caller's
        // contract (return `true` only on an actual replacement), not a
        // decline — filtered before the shared path so it never logs as one.
        let Some(auth) = auth.filter(|a| self.is_different_token(a)) else {
            return false;
        };
        // Shared enforcement point: expiry, the lagging-mint guard, and the
        // `hot_swap` all live in `try_use_disk_token`, so this path can no
        // longer replace a newer in-memory mint with an older disk token or
        // bypass the sticky-verdict handling in the shared swap.
        match self.try_use_disk_token(Some(&auth), RefreshReason::PreRequest) {
            Ok(adopted) => {
                pi_telemetry::unified_log::info(
                    "auth: pick_up_sibling_token adopted",
                    None,
                    Some(serde_json::json!({
                        "adopted_key_prefix": bearer_suffix(&adopted.key),
                        "expires_at": adopted.expires_at.map(|e| e.to_rfc3339()),
                        "rt_prefix": adopted.refresh_token.as_deref().map(bearer_suffix),
                    })),
                );
                true
            }
            Err(decline) => {
                // `auth()` calls this per-request: a persistently lagging or
                // expired disk token would spam unified_log from here, so
                // declines carry their name at trace level only.
                tracing::debug!(
                    decline = decline.as_str(),
                    "auth: sibling disk token declined"
                );
                false
            }
        }
    }

    /// Check if a candidate auth has a different token than what's in memory.
    pub(crate) fn is_different_token(&self, candidate: &GrokAuth) -> bool {
        let current_key = self.inner.read().as_ref().map(|a| a.key.clone());
        current_key.as_deref() != Some(&candidate.key)
    }


    /// Key the sticky verdict is scoped to: the credential a refresh for
    /// `reason` would send, via the shared [`resolve_refresh_credential`] (so
    /// record and check can't drift). Does a synchronous `auth.json` read; that
    /// read is load-bearing (it detects a sibling's freshly rotated token, so an
    /// in-memory-only check could leave a stale verdict on a now-valid
    /// credential). Called from [`Self::permanent_failure`] (only when a verdict
    /// is stored) and once per active `refresh_chain` as the fallback verdict
    /// key; both are pre-IdP paths where the read cost is bounded.
    fn attempted_verdict_key(&self, reason: RefreshReason) -> Option<String> {
        resolve_refresh_credential(self, self.read_disk_auth_silent(), reason).map(|a| a.key)
    }

    /// Sticky verdict for the *attempted* credential, or `None` once it changes
    /// (key mismatch) or, for the recoverable reasons, ages out past
    /// [`PERMANENT_FAILURE_TTL`]. Reads the stored verdict first (cheap lock):
    /// the common no-verdict case returns before any disk I/O; only a stored
    /// verdict triggers [`Self::attempted_verdict_key`]'s disk read.
    ///
    /// After a permanent failure **discards** credentials, sticky reasons
    /// (`RefreshTokenRejected`) still short-circuit with no live credential so
    /// concurrent callers cannot re-hit the IdP with a dead RT. Login
    /// (`hot_swap` / `update`) and logout clear the verdict.
    ///
    /// Sticky applies only to the **same** rejected key or to **no** live
    /// credential (post-discard). A different attempted key (sibling RT/AT
    /// on disk) must be allowed to refresh — otherwise a hard-expired sibling
    /// AT strands a process that could still refresh a live RT.
    ///
    /// TTL expiry is judged on *both* clocks (see [`DualClock`]): the monotonic
    /// clock pauses during a system suspend, so a wall-clock arm is required
    /// for the TTL to elapse across sleep. Without it, a recoverable failure
    /// cached just before the lid closes (e.g. a transient escalation while
    /// the network was already down) would keep short-circuiting `auth()` —
    /// surfacing "run /login" — for up to 5 *awake* minutes after wake, even
    /// though the blip is long over. A genuine revocation simply re-caches on
    /// the next refresh attempt, so expiring "early" costs one IdP roundtrip.
    pub(crate) fn permanent_failure(&self) -> Option<AuthError> {
        let (token_key, reason) = {
            let guard = self.permanent_failure.read();
            let pf = guard.as_ref()?;
            if !pf.error.reason.is_sticky() {
                let (mono, wall) = pf.recorded_at.elapsed();
                if mono >= PERMANENT_FAILURE_TTL || wall >= PERMANENT_FAILURE_TTL {
                    return None;
                }
            }
            (pf.token_key.clone(), pf.error.reason)
        };
        // Verdict exists: confirm it still scopes to the credential a refresh
        // would attempt. Guard dropped above so `inner` isn't co-held.
        // Deliberately `ServerRejected` (the widest resolution) regardless of
        // the caller's reason, so the read never misses a stored verdict.
        match self.attempted_verdict_key(RefreshReason::ServerRejected) {
            Some(k) if k == token_key => Some(AuthError::permanent(reason)),
            // Different credential key: never sticky-block a sibling RT.
            Some(_) => None,
            // No live credential after discard: sticky short-circuit until login.
            None if reason.is_sticky() => Some(AuthError::permanent(reason)),
            None => None,
        }
    }



    // ── 401 recovery entry point ──────────────────────────────────────

    // ── Proactive refresh ─────────────────────────────────────────────
}

/// Tools + pager voice bearer. Static: env → process model key → disk.
/// Kill-switch / `preferred_method = oidc` block static keys.
pub(crate) struct SharedAuthKeyProvider(pub Arc<AuthManager>);

impl pi_tools::types::ApiKeyProvider for SharedAuthKeyProvider {
    fn current_api_key(&self) -> Option<String> {
        if prefers_static_api_key(&self.0) {
            return resolve_static_api_key(&self.0);
        }
        // Wire-valid session > static key > expired session (last resort).
        // Hard expiry, not the refresh buffer: sync cannot refresh, so a
        // buffered-but-valid token must still beat static.
        self.0
            .current_wire_valid()
            .map(|a| a.key)
            .or_else(|| resolve_static_api_key(&self.0))
            .or_else(|| self.0.current_or_expired().map(|a| a.key))
    }

    fn current_api_key_async(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + '_>> {
        let am = self.0.clone();
        Box::pin(async move {
            if prefers_static_api_key(&am) {
                return resolve_static_api_key(&am);
            }
            am.get_valid_token()
                .await
                .ok()
                .or_else(|| resolve_static_api_key(&am))
        })
    }
}

fn prefers_static_api_key(am: &AuthManager) -> bool {
    matches!(
        am.grok_com_config.preferred_method,
        Some(super::config::PreferredAuthMethod::ApiKey)
    )
}

/// Env → process model key → disk. Off under kill-switch / oidc pin.
fn resolve_static_api_key(am: &AuthManager) -> Option<String> {
    if am.grok_com_config.api_key_auth_disabled() {
        return None;
    }
    if matches!(
        am.grok_com_config.preferred_method,
        Some(super::config::PreferredAuthMethod::Oidc)
    ) {
        return None;
    }
    non_empty_key(crate::agent::auth_method::read_pi_api_key_env().ok())
        .or_else(|| non_empty_key(am.process_static_api_key.read().clone()))
        .or_else(|| am.cached_disk_api_key())
}

fn api_key_from_auth_file(path: &Path) -> Option<String> {
    let map = read_auth_json(path).ok()?;
    non_empty_key(map.get(super::model::API_KEY_SCOPE).map(|a| a.key.clone()))
}

/// Memo for [`AuthManager::cached_disk_api_key`]. `stamp == None` = file absent.
struct StaticKeyCacheEntry {
    stamp: Option<AuthFileStamp>,
    key: Option<String>,
}

/// (inode, mtime, len). `write_auth_json`'s temp+rename allocates a new inode
/// per rewrite, so even a same-length same-mtime rewrite misses the memo.
/// Windows has no stable inode (0 there); its fine mtimes suffice.
type AuthFileStamp = (u64, Option<std::time::SystemTime>, u64);

fn auth_file_stamp(path: &Path) -> Option<AuthFileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let ino = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let ino = 0;
    Some((ino, meta.modified().ok(), meta.len()))
}

impl AuthManager {
    /// `pi::api_key` from this manager's auth file, memoized on
    /// [`AuthFileStamp`]: bearer resolution runs per tool call, so this
    /// costs a `stat` instead of a read+parse on the hot path.
    fn cached_disk_api_key(&self) -> Option<String> {
        let stamp = auth_file_stamp(&self.path);
        let mut cache = self.static_key_cache.lock();
        match cache.as_ref() {
            Some(entry) if entry.stamp == stamp => entry.key.clone(),
            _ => {
                let key = stamp
                    .is_some()
                    .then(|| api_key_from_auth_file(&self.path))
                    .flatten();
                *cache = Some(StaticKeyCacheEntry {
                    stamp,
                    key: key.clone(),
                });
                key
            }
        }
    }
}

fn non_empty_key(key: Option<String>) -> Option<String> {
    key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty())
}

/// Per-request bearer for out-of-crate consumers (e.g. pager voice).
pub fn shared_api_key_provider(
    auth_manager: Arc<AuthManager>,
) -> pi_tools::types::SharedApiKeyProvider {
    Arc::new(SharedAuthKeyProvider(auth_manager))
}

/// Compile-time check that `AuthManager` is `Send + Sync` (so the
/// proactive refresh task and arbitrary `Arc<AuthManager>` consumers can
/// safely cross a multi-threaded executor / thread boundary). A future
/// refactor that adds a `!Send` field would otherwise fail to compile in
/// `tokio::spawn(... this.clone() ...)` with a confusing trait-bound
/// error far from the offending field.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<AuthManager>();
};

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;
