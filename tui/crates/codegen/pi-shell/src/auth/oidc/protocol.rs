//! Pure OIDC protocol mechanics: PKCE, discovery, token exchange,
//! refresh_tokens, JWT validation, principal extraction.
//!
//! No `AuthManager` mutation here. The login orchestration is in
//! [`super::login`]; refresh primitives are in [`super::refresh`].
use super::super::config::{ForceLoginTeam, GrokComConfig};
#[derive(Debug, Clone, thiserror::Error)]
pub(super) enum OidcError {
    #[error(
        "This deployment requires logging into {expected}; your login returned {}",
        actual.as_deref().unwrap_or("no team principal")
    )]
    PinnedPrincipalMismatch {
        /// Pre-formatted requirement, e.g. `team <id>` or `one of teams: a, b`.
        expected: String,
        actual: Option<String>,
    },
    #[error(
        "Login is blocked by your administrator: force_login_team_uuid is an empty \
         list, so no team is permitted to sign in"
    )]
    ForceLoginNoPrincipalsAllowed,
}
/// Extract just the `principal_id` claim for `force_login_team_uuid` matching,
/// regardless of whether `principal_type` is present. A token can carry the
/// team id in `principal_id` without a `principal_type`; the pin must still
/// match it. Matching the id alone is safe because a user id never collides
/// with a team uuid (distinct id spaces), and the server re-validates the
/// signed token anyway. Returns `None` only when no non-empty `principal_id`
/// is present (which `enforce_login_principal` treats as fail-closed).
pub(crate) fn peek_access_token_principal_id(access_token: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct PrincipalIdClaim {
        #[serde(default, alias = "principalId")]
        principal_id: Option<String>,
    }
    jsonwebtoken::dangerous::insecure_decode::<PrincipalIdClaim>(access_token)
        .ok()?
        .claims
        .principal_id
        .filter(|s| !s.is_empty())
}
/// Resolved allowed-team set from the dedicated `force_login_team_uuid` lockdown
/// knob, or `None` (unrestricted). The legacy `oauth2.principal_id` is
/// intentionally NOT an enforcement gate — it only pre-selects the team on the
/// consent page — so deployments that set it for pre-selection keep letting
/// users pick a team (no surprise login failures on upgrade). Pure for testing.
pub(crate) fn resolve_login_principal_policy(
    force_login_team_uuid: Option<&ForceLoginTeam>,
) -> Option<ForceLoginTeam> {
    force_login_team_uuid.cloned()
}
pub(crate) fn login_principal_policy(cfg: &GrokComConfig) -> Option<ForceLoginTeam> {
    resolve_login_principal_policy(cfg.force_login_team_uuid.as_ref())
}
/// Reject a token whose principal isn't allowed, BEFORE persisting (no partial
/// state). A restriction also rejects a token with no principal (else picking
/// "personal" on the consent page defeats it); an empty `AnyOf` fails closed.
///
/// The `actual` principal comes from the access-token claim
/// (`peek_access_token_principal`, an unverified `insecure_decode`). This
/// client-side check is fail-fast UX / defense-in-depth — NOT the security
/// boundary: the server re-validates the signed token on every API call and
/// is authoritative, so a locally tampered token still cannot reach the API.
pub(crate) fn enforce_login_principal(
    policy: Option<&ForceLoginTeam>,
    actual: Option<&str>,
) -> anyhow::Result<()> {
    let allowed: &[String] = match policy {
        None => return Ok(()),
        Some(ForceLoginTeam::Single(id)) => std::slice::from_ref(id),
        Some(ForceLoginTeam::AnyOf(ids)) if ids.is_empty() => {
            tracing::warn!("OIDC: force_login_team_uuid is an empty list; failing closed");
            return Err(anyhow::Error::new(OidcError::ForceLoginNoPrincipalsAllowed));
        }
        Some(ForceLoginTeam::AnyOf(ids)) => ids,
    };
    if let Some(actual) = actual
        && allowed.iter().any(|a| a == actual)
    {
        return Ok(());
    }
    let expected = if allowed.len() == 1 {
        format!("team {}", allowed[0])
    } else {
        format!("one of teams: {}", allowed.join(", "))
    };
    tracing::warn!(
        expected = %expected,
        actual = ?actual,
        "OIDC: login principal does not satisfy required policy; rejecting"
    );
    Err(anyhow::Error::new(OidcError::PinnedPrincipalMismatch {
        expected,
        actual: actual.map(str::to_owned),
    }))
}
#[cfg(test)]
mod tests {

    use super::*;
    /// Enforcement matrix: None passes; Single/AnyOf require a match (and reject
    /// a no-principal token); empty AnyOf fails closed.
    #[test]
    fn enforce_login_principal_matrix() {
        assert!(enforce_login_principal(None, None).is_ok());
        assert!(enforce_login_principal(None, Some("team-abc")).is_ok());
        let single = ForceLoginTeam::Single("team-abc".into());
        assert!(enforce_login_principal(Some(&single), Some("team-abc")).is_ok());
        let err = enforce_login_principal(Some(&single), Some("team-other")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "This deployment requires logging into team team-abc; \
             your login returned team-other",
        );
        let err = enforce_login_principal(Some(&single), None).unwrap_err();
        assert_eq!(
            err.to_string(),
            "This deployment requires logging into team team-abc; \
             your login returned no team principal",
        );
        let any_of = ForceLoginTeam::AnyOf(vec!["team-a".into(), "team-b".into()]);
        assert!(enforce_login_principal(Some(&any_of), Some("team-b")).is_ok());
        let err = enforce_login_principal(Some(&any_of), Some("team-c")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "This deployment requires logging into one of teams: team-a, team-b; \
             your login returned team-c",
        );
        let err = enforce_login_principal(Some(&ForceLoginTeam::AnyOf(vec![])), Some("team-a"))
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Login is blocked by your administrator: force_login_team_uuid is an empty \
             list, so no team is permitted to sign in",
        );
    }
    /// Only the dedicated `force_login_team_uuid` knob produces an enforcement
    /// policy; the legacy `oauth2.principal_id` is pre-select-only and never an
    /// enforcement gate (regression guard for the upgrade-behavior concern).
    #[test]
    fn resolve_login_principal_policy_uses_force_login_team_only() {
        assert_eq!(resolve_login_principal_policy(None), None);
        assert_eq!(
            resolve_login_principal_policy(Some(&ForceLoginTeam::Single("team-locked".into()))),
            Some(ForceLoginTeam::Single("team-locked".into())),
        );
        assert_eq!(
            resolve_login_principal_policy(Some(&ForceLoginTeam::AnyOf(vec![
                "a".into(),
                "b".into()
            ]))),
            Some(ForceLoginTeam::AnyOf(vec!["a".into(), "b".into()])),
        );
    }
}
