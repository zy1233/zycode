//! The under-lock refresh protocol: the [`RefreshStep`] machine and its
//! per-step methods. Mutation stays in `manager.rs` (`apply_refresh_outcome`).

use std::sync::Arc;

use crate::auth::error::AuthError;
use crate::auth::model::GrokAuth;
use crate::auth::refresh::RefreshReason;
use crate::auth::storage::AuthFileLock;

use super::lock::{self, LockAcquire};
use super::{AuthManager, LOCK_TIMEOUT_WAIT, REFRESH_LOCK_TIMEOUT, TokenType};

/// `Held` is the live lock, proven before the irreversible IdP call; `Adopted`
/// is a sibling's freshly rotated token — return it without refreshing.
pub(super) enum LockOutcome {
    Held(AuthFileLock),
    Adopted(Box<GrokAuth>),
}

enum LockFailure {
    TimedOut { holder: Option<lock::LockHolder> },
    Io { error: std::io::Error },
}

/// One refresh attempt; only `Exchange` spends the refresh token.
enum RefreshStep {
    Recheck,
    AdoptBeforeLock,
    AcquireLock,
    Refreshed(Box<GrokAuth>),
    Failed(AuthError),
}


impl AuthManager {
    /// Runs one refresh attempt; all persistence and verdict recording happen
    /// in `apply_refresh_outcome`, the single mutation point.
    ///
    /// Callers that can be cancelled mid-exchange must go through
    /// `BoundedRefresh`/`SilentRefresh` (spawn-don't-drop); a dropped exchange
    /// loses the rotated token.
    #[tracing::instrument(skip(self), fields(?token_type, ?reason))]
    pub(crate) async fn refresh_chain(
        self: &Arc<Self>,
        token_type: TokenType,
        reason: RefreshReason,
    ) -> Result<GrokAuth, AuthError> {
        // Checked before the refresh lock so a backed-off chain doesn't block traffic.
        if let Some(err) = self.permanent_failure() {
            if let Some(refreshed) = self.try_adopt_disk_token(
                reason,
                "auth: adopted sibling token during PermanentFailure short-circuit",
            ) {
                return Ok(refreshed);
            }
            // Debug: the verdict transition is already logged once by `record_permanent_failure`.
            pi_telemetry::unified_log::debug(
                "auth: refresh_chain short-circuit on permanent failure",
                /*sid*/ None,
                Some(serde_json::json!({
                    "token_type": format!("{token_type:?}"),
                    "reason": format!("{reason:?}"),
                    "failure": format!("{err}"),
                })),
            );
            return Err(err);
        }

        let pre_lock_key = self.current().map(|a| a.key.clone());

        let _guard = self.refresh_lock.lock().await;

        let mut step = RefreshStep::Recheck;
        loop {
            step = match step {
                RefreshStep::Recheck => {
                    // A ServerRejected token counts only if it changed, since the
                    // unchanged one still needs fresh claims.
                    if let Some(auth) = self.current()
                        && (reason != RefreshReason::ServerRejected
                            || pre_lock_key.as_deref() != Some(&auth.key))
                    {
                        RefreshStep::Refreshed(Box::new(auth))
                    } else if let Some(err) = self.permanent_failure() {
                        // Re-checked under the mutex so a 401 burst costs one IdP call.
                        RefreshStep::Failed(err)
                    } else {
                        RefreshStep::AdoptBeforeLock
                    }
                }
                // Adopting before the flock keeps a convoy off the lock; safe only
                // under the mutex, after the re-checks above.
                RefreshStep::AdoptBeforeLock => {
                    match self.try_adopt_disk_token(
                        reason,
                        "auth: refresh adopted sibling token pre-lock",
                    ) {
                        Some(refreshed) => RefreshStep::Refreshed(Box::new(refreshed)),
                        None => RefreshStep::AcquireLock,
                    }
                }
                RefreshStep::AcquireLock => {
                    match self.acquire_refresh_lock_or_adopt(reason).await {
                        Ok(LockOutcome::Adopted(auth)) => RefreshStep::Refreshed(auth),
                        // zypi wires no token refresher: with the lock held and no sibling
                        // token to adopt, the attempt fails as transient.
                        Ok(LockOutcome::Held(_file_lock)) => {
                            tracing::warn!("auth: no refresher configured");
                            RefreshStep::Failed(AuthError::transient("no refresher configured"))
                        }
                        Err(err) => RefreshStep::Failed(err),
                    }
                }
                RefreshStep::Refreshed(auth) => return Ok(*auth),
                RefreshStep::Failed(err) => return Err(err),
            };
        }
    }

    /// On lock timeout, adopts a sibling's fresh token or returns transient — never
    /// proceeds unlocked.
    pub(super) async fn acquire_refresh_lock_or_adopt(
        &self,
        reason: RefreshReason,
    ) -> Result<LockOutcome, AuthError> {
        let lock_started = std::time::Instant::now();
        let acquire = self
            .try_lock_auth_file_async(REFRESH_LOCK_TIMEOUT, lock::Heartbeat::Attach)
            .await;
        self.resolve_refresh_acquire(
            acquire,
            lock_started,
            reason,
            "auth: refresh used disk token",
        )
        .await
    }

    /// Sole owner of the refresh-path acquire outcome; refresh callers never
    /// touch `into_guard`.
    async fn resolve_refresh_acquire(
        &self,
        acquire: LockAcquire,
        lock_started: std::time::Instant,
        reason: RefreshReason,
        adopt_msg: &'static str,
    ) -> Result<LockOutcome, AuthError> {
        let file_lock = match acquire {
            LockAcquire::Acquired(lock) => lock,
            LockAcquire::TimedOut { holder } => {
                return self
                    .adopt_or_bail_without_lock(
                        reason,
                        lock_started,
                        LockFailure::TimedOut { holder },
                    )
                    .await;
            }
            LockAcquire::Failed { error } => {
                return self
                    .adopt_or_bail_without_lock(reason, lock_started, LockFailure::Io { error })
                    .await;
            }
        };
        if let Some(refreshed) = self.try_adopt_disk_token(reason, adopt_msg) {
            return Ok(LockOutcome::Adopted(Box::new(refreshed)));
        }
        Ok(LockOutcome::Held(file_lock))
    }

    /// Wait out the holder, adopt its token, or return transient — never proceed unlocked.
    async fn adopt_or_bail_without_lock(
        &self,
        reason: RefreshReason,
        lock_started: std::time::Instant,
        failure: LockFailure,
    ) -> Result<LockOutcome, AuthError> {
        let elapsed_ms = lock_started.elapsed().as_millis() as u64;
        let mut payload = serde_json::json!({
            "elapsed_ms": elapsed_ms,
            "reason": format!("{reason:?}"),
        });
        match &failure {
            LockFailure::TimedOut { holder } => {
                tracing::warn!("auth: file lock timed out, waiting for sibling to finish");
                payload["outcome"] = "timed_out".into();
                payload["timeout_ms"] = elapsed_ms.into();
                payload["holder_pid"] = serde_json::json!(holder.and_then(|h| h.pid));
                payload["holder_state"] = serde_json::json!(holder.map(|h| h.state.label()));
                payload["holder_age_secs"] = serde_json::json!(holder.and_then(|h| h.age_secs));
            }
            LockFailure::Io { error } => {
                tracing::warn!(error = %error, "auth lock: acquire failed (io)");
                payload["outcome"] = "io_failed".into();
                payload["error"] = error.to_string().into();
            }
        }
        pi_telemetry::unified_log::warn(
            "auth.refresh.lock_timeout",
            /*sid*/ None,
            Some(payload),
        );
        tokio::time::sleep(LOCK_TIMEOUT_WAIT).await;
        if let Some(refreshed) = self.try_adopt_disk_token(
            reason,
            "auth: refresh adopted sibling token after lock timeout",
        ) {
            return Ok(LockOutcome::Adopted(Box::new(refreshed)));
        }
        tracing::warn!("auth: returning transient to avoid refresh token reuse");
        let message = match failure {
            LockFailure::TimedOut { holder } => {
                let holder_hint = match holder.and_then(|h| h.pid) {
                    Some(pid) => format!(" (holder pid {pid})"),
                    None => String::new(),
                };
                format!(
                    "could not acquire auth.json.lock within timeout{holder_hint}; \
                     sibling may be mid-refresh"
                )
            }
            LockFailure::Io { error } => {
                format!("could not open or lock auth.json.lock: {error}")
            }
        };
        Err(AuthError::transient(message))
    }



}
