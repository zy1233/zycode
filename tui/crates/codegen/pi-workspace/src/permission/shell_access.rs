//! Detect file reads/writes inside a shell command so a managed `Read`/`Edit`
//! deny/ask can't be bypassed via a shell reader/writer/redirect.

/// ACP `_meta` payload for protected-edit prompts (pager reads this for description).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectedEditPermission {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl ProtectedEditPermission {}

#[cfg(test)]
mod tests {

    /// `protected_edit_reason` lowercases path components before matching, so
    /// the canonical filename constants must stay lowercase or the const
    /// patterns silently stop firing.
    #[test]
    fn protected_config_filename_constants_are_lowercase() {
        for name in [
            pi_config::USER_CONFIG_FILENAME,
            pi_config::MANAGED_CONFIG_FILENAME,
            pi_config::REQUIREMENTS_FILENAME,
        ] {
            assert_eq!(name, name.to_ascii_lowercase(), "{name}");
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn private_etc_alias_requires_prompt() {
        assert!(edit_target_protection(Path::new("/private/etc/hosts")).is_some());
    }

}
