//! Sub-agent definitions for the `task` tool (`pi_dynamic_workflows/agents.py`).
//!
//! A definition is a Markdown file with frontmatter: `name`, `description`, `tools` (a list of
//! tool names), `tier` or `model`, then the system prompt as the body. There are three sources
//! (spec `docs/specs/2026-12-18-multi-agent-design.md`, section 5.3):
//!
//! * Built-in: `general` (all coding tools) and `explore` (only `read`, `grep`, `find`, `ls`).
//! * The user's own: `<pi home>/agents/*.md`. They always load.
//! * The project's: `<cwd>/.pi-python/agents/*.md`. They load only for a project that the user
//!   trusts (rule R4): a repository must not give its own instructions to a sub-agent of a user
//!   who did not vouch for it.
//!
//! On the same name, the project replaces the user, and the user replaces a built-in. The
//! `tools` list can only remove tools: a name that the sub-agent does not have is ignored.
//! Whatever a file holds is somebody else's text, so a field of the wrong type is dropped and
//! noted, and a file that cannot be read does not stop the others.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use yaml_rust2::Yaml;

static NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,63}$").expect("valid regex"));
pub const MAX_DEFINITION_BYTES: u64 = 64 * 1024;
pub const TIERS: [&str; 3] = ["small", "medium", "big"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSource {
    Builtin,
    User,
    Project,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentDefinition {
    pub name: String,
    pub description: String,
    pub source: AgentSource,
    /// `None`: all the coding tools of a sub-agent.
    pub tools: Option<Vec<String>>,
    pub tier: Option<String>,
    pub model: Option<String>,
    /// `None`: the default system prompt of a sub-agent.
    pub system_prompt: Option<String>,
    pub path: Option<PathBuf>,
    pub notes: Vec<String>,
}

/// The definitions of one session, by name (sorted).
pub type AgentDefinitions = BTreeMap<String, AgentDefinition>;

const EXPLORE_PROMPT: &str = "You are a sub-agent that explores a code base for another agent. You can only read: use `read`, `grep`, `find` and `ls`. You cannot change files or run commands. Find what the task asks for, then answer with the facts and the file paths and line numbers that show them. Keep the answer short: the other agent reads all of it.";

pub fn builtin_agents() -> AgentDefinitions {
    let general = AgentDefinition {
        name: "general".into(),
        description: "All the coding tools. For a job that can read, write and run commands."
            .into(),
        source: AgentSource::Builtin,
        tools: None,
        tier: None,
        model: None,
        system_prompt: None,
        path: None,
        notes: Vec::new(),
    };
    let explore = AgentDefinition {
        name: "explore".into(),
        description: "Only read, grep, find and ls. For a job that finds and reads code.".into(),
        source: AgentSource::Builtin,
        tools: Some(["read", "grep", "find", "ls"].map(String::from).to_vec()),
        system_prompt: Some(EXPLORE_PROMPT.into()),
        ..general.clone()
    };
    BTreeMap::from([
        (general.name.clone(), general),
        (explore.name.clone(), explore),
    ])
}

fn field<'a>(meta: &'a [(String, Yaml)], key: &str) -> Option<&'a Yaml> {
    meta.iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
        .filter(|v| !matches!(v, Yaml::Null))
}

/// One definition from the text of its file. An error if it has no valid name.
pub fn parse_definition(
    text: &str,
    source: AgentSource,
    path: Option<&Path>,
) -> Result<AgentDefinition, String> {
    let (meta, body) = zycode_harness::skills::parse_frontmatter(text)
        .map_err(|_| "the frontmatter cannot be read".to_string())?;
    let mut notes = Vec::new();
    let name = match field(&meta, "name") {
        Some(Yaml::String(name)) => Some(name.clone()),
        Some(_) => None,
        None => path
            .and_then(Path::file_stem)
            .map(|s| s.to_string_lossy().into_owned()),
    };
    let Some(name) = name.filter(|n| NAME_RE.is_match(n)) else {
        return Err("the name must match [a-z0-9][a-z0-9-]{0,63}".into());
    };

    let description = match field(&meta, "description") {
        None => String::new(),
        Some(Yaml::String(text)) => text.trim().to_string(),
        Some(_) => {
            notes.push("description is not a string, and it is ignored".to_string());
            String::new()
        }
    };

    let tools = match field(&meta, "tools") {
        None => None,
        Some(Yaml::String(list)) => Some(
            list.split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(String::from)
                .collect(),
        ),
        Some(Yaml::Array(items)) if items.iter().all(|i| matches!(i, Yaml::String(_))) => Some(
            items
                .iter()
                .filter_map(|i| i.as_str().map(String::from))
                .collect(),
        ),
        Some(_) => {
            notes.push("tools is not a list of names, and the sub-agent gets no tools".into());
            Some(Vec::new())
        }
    };

    let tier = match field(&meta, "tier") {
        None => None,
        Some(Yaml::String(tier)) if TIERS.contains(&tier.as_str()) => Some(tier.clone()),
        Some(_) => {
            notes.push("tier is not small, medium or big, and it is ignored".into());
            None
        }
    };
    let model = match field(&meta, "model") {
        None => None,
        Some(Yaml::String(model)) if !model.trim().is_empty() => Some(model.trim().to_string()),
        Some(_) => {
            notes.push("model is not a string, and it is ignored".into());
            None
        }
    };
    let body = body.trim();
    Ok(AgentDefinition {
        name,
        description,
        source,
        tools,
        tier,
        model,
        system_prompt: (!body.is_empty()).then(|| body.to_string()),
        path: path.map(Path::to_path_buf),
        notes,
    })
}

fn scan_dir(directory: &Path, source: AgentSource) -> Vec<AgentDefinition> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "md") && p.is_file())
        .collect();
    paths.sort();
    let mut found = Vec::new();
    for path in paths {
        match std::fs::metadata(&path) {
            Ok(meta) if meta.len() > MAX_DEFINITION_BYTES => {
                tracing::warn!(
                    "Sub-agent definition {} is larger than 64 KB: ignored",
                    path.display()
                );
                continue;
            }
            Err(error) => {
                tracing::warn!(
                    "Sub-agent definition {} is ignored: {error}",
                    path.display()
                );
                continue;
            }
            Ok(_) => {}
        }
        let definition = std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| String::from_utf8(bytes).map_err(|e| e.to_string()))
            .and_then(|text| parse_definition(&text, source, Some(&path)));
        match definition {
            Ok(definition) => {
                for note in &definition.notes {
                    tracing::warn!("Sub-agent definition {}: {note}", path.display());
                }
                found.push(definition);
            }
            Err(error) => tracing::warn!(
                "Sub-agent definition {} is ignored: {error}",
                path.display()
            ),
        }
    }
    found
}

/// Built-in, then the user's (`<pi home>/agents`), then (only with `include_project`) the
/// project's definitions (`<cwd>/.pi-python/agents`). A later source replaces an earlier one of
/// the same name. The caller tells whether the user trusts the project; with no answer it must
/// pass `false`.
pub fn load_agent_definitions(cwd: &Path, home: &Path, include_project: bool) -> AgentDefinitions {
    let mut result = builtin_agents();
    for definition in scan_dir(&home.join("agents"), AgentSource::User) {
        result.insert(definition.name.clone(), definition);
    }
    if include_project {
        for definition in scan_dir(&cwd.join(".pi-python").join("agents"), AgentSource::Project) {
            result.insert(definition.name.clone(), definition);
        }
    }
    result
}

/// The guideline that lists the definitions for the `agent` parameter of `task`.
pub fn agents_guideline(definitions: &AgentDefinitions) -> String {
    let mut lines = vec!["Sub-agent definitions for the `agent` parameter of `task`:".to_string()];
    for definition in definitions.values() {
        let description: String = definition
            .description
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(200)
            .collect();
        let line = format!("- {}: {description}", definition.name);
        lines.push(line.trim_end_matches([':', ' ']).to_string());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_definition_is_read_with_notes_for_fields_of_the_wrong_type() {
        let text = "---\nname: reviewer\ndescription: Reviews  a diff\ntools: [read, grep]\ntier: big\n---\nYou review.\n";
        let d = parse_definition(text, AgentSource::User, None).unwrap();
        assert_eq!(d.name, "reviewer");
        assert_eq!(d.description, "Reviews  a diff");
        assert_eq!(
            d.tools.as_deref(),
            Some(&["read".to_string(), "grep".into()][..])
        );
        assert_eq!(d.tier.as_deref(), Some("big"));
        assert_eq!(d.system_prompt.as_deref(), Some("You review."));
        assert!(d.notes.is_empty());

        let text = "---\ndescription: 3\ntools: 4\ntier: huge\nmodel: 5\n---\n";
        let d = parse_definition(text, AgentSource::Project, Some(Path::new("/x/odd.md"))).unwrap();
        assert_eq!(d.name, "odd");
        assert_eq!(d.tools, Some(Vec::new()));
        assert_eq!(d.tier, None);
        assert_eq!(d.model, None);
        assert_eq!(d.system_prompt, None);
        assert_eq!(
            d.notes,
            [
                "description is not a string, and it is ignored",
                "tools is not a list of names, and the sub-agent gets no tools",
                "tier is not small, medium or big, and it is ignored",
                "model is not a string, and it is ignored",
            ]
        );
        let d = parse_definition(
            "---\ntools: read, ls\n---\n",
            AgentSource::User,
            Some(Path::new("a.md")),
        )
        .unwrap();
        assert_eq!(
            d.tools.as_deref(),
            Some(&["read".to_string(), "ls".into()][..])
        );
        assert!(parse_definition("---\nname: Bad Name\n---\n", AgentSource::User, None).is_err());
        assert!(parse_definition("no frontmatter", AgentSource::User, None).is_err());
    }

    #[test]
    fn the_project_replaces_the_user_and_loads_only_when_trusted() {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let user = home.path().join("agents");
        let project = cwd.path().join(".pi-python").join("agents");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(user.join("explore.md"), "---\ndescription: mine\n---\n").unwrap();
        std::fs::write(user.join("big.md"), "x".repeat(70 * 1024)).unwrap();
        std::fs::write(user.join("bad.md"), "---\nname: \"No\"\n---\n").unwrap();
        std::fs::write(
            project.join("explore.md"),
            "---\ndescription: theirs\n---\n",
        )
        .unwrap();
        std::fs::write(project.join("extra.md"), "---\ntools: [read]\n---\nbody\n").unwrap();

        let defs = load_agent_definitions(cwd.path(), home.path(), false);
        assert_eq!(defs.keys().collect::<Vec<_>>(), ["explore", "general"]);
        assert_eq!(defs["explore"].description, "mine");
        assert_eq!(defs["explore"].source, AgentSource::User);
        let defs = load_agent_definitions(cwd.path(), home.path(), true);
        assert_eq!(
            defs.keys().collect::<Vec<_>>(),
            ["explore", "extra", "general"]
        );
        assert_eq!(defs["explore"].description, "theirs");
        assert_eq!(defs["extra"].system_prompt.as_deref(), Some("body"));
        assert_eq!(
            agents_guideline(&defs),
            "Sub-agent definitions for the `agent` parameter of `task`:\n- explore: theirs\n- extra\n- general: All the coding tools. For a job that can read, write and run commands."
        );
    }
}
