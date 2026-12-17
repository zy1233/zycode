use strum::AsRefStr;

/// Scope/priority of a skill based on where it was discovered.
/// Lower values have higher priority (Local overrides Repo overrides User).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
    AsRefStr,
)]
#[repr(u8)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum SkillScope {
    /// cwd/.grok/skills (highest priority)
    Local = 0,
    /// repo_root/.grok/skills
    Repo = 1,
    /// ~/.grok/skills
    User = 2,
    /// ~/.grok/server-skills (synced from the skill store)
    Server = 3,
    /// platform built-in skills (lowest precedence)
    Bundled = 4,
    /// plugin-provided skills (lowest priority for bare-name resolution)
    Plugin = 5,
}




/// Extract the skill name from a path if it points to a `SKILL.md` file.
///
/// Returns the parent directory name (e.g. `"/skills/deploy/SKILL.md"` → `"deploy"`).
/// Returns `None` for non-SKILL.md paths or bare `"SKILL.md"` with no parent.
pub fn skill_name_from_path(path: &str) -> Option<&str> {
    let p = std::path::Path::new(path);
    if p.file_name()?.to_str()? == "SKILL.md" {
        p.parent()?.file_name()?.to_str()
    } else {
        None
    }
}


#[cfg(test)]
mod tests {
    use super::skill_name_from_path;


    #[test]
    fn extracts_skill_name() {
        assert_eq!(
            skill_name_from_path("/home/user/.grok/skills/deploy/SKILL.md"),
            Some("deploy"),
        );
    }

    #[test]
    fn nested_path() {
        assert_eq!(
            skill_name_from_path("/repo/.grok/skills/my-skill/SKILL.md"),
            Some("my-skill"),
        );
    }

    #[test]
    fn non_skill_returns_none() {
        assert_eq!(skill_name_from_path("/src/main.rs"), None);
    }

    #[test]
    fn lowercase_returns_none() {
        assert_eq!(skill_name_from_path("/skills/deploy/skill.md"), None);
    }

    #[test]
    fn bare_skill_md_returns_none() {
        assert_eq!(skill_name_from_path("SKILL.md"), None);
    }
}
