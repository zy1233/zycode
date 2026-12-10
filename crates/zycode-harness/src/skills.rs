//! Skills: loading, checking and the prompt section (`pi_agent_harness/skills.py` and
//! `frontmatter.py`).
//!
//! A path is a `SKILL.md`-style file or a folder. A folder with a `SKILL.md` is one skill;
//! any other folder is searched: each `.md` file is a skill, each sub-folder is searched in
//! the same way. `.gitignore`, `.ignore` and `.fdignore` in a folder hide entries of that
//! folder and of the folders below it. Links are not followed (`LocalExecutionEnv` lists
//! them as `symlink`, which is neither a file nor a folder), and entries are read in name
//! order.

use std::path::{Path, PathBuf};

use yaml_rust2::{Yaml, YamlLoader};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub content: String,
    /// The path as it was found (forward slashes on every system).
    pub file_path: String,
    pub disable_model_invocation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDiagnostic {
    pub code: &'static str,
    pub message: String,
    pub path: String,
}

#[derive(Debug, Default, Clone)]
pub struct SkillLoadResult {
    pub skills: Vec<Skill>,
    pub diagnostics: Vec<SkillDiagnostic>,
}

/// `load_skills`: the skills under each path, sorted by name (a stable sort: two skills with
/// one name keep the order in which they were found).
pub fn load_skills(paths: &[String]) -> SkillLoadResult {
    let mut result = SkillLoadResult::default();
    for path in paths {
        load_path(&clean(path), &mut result, &[]);
    }
    result.skills.sort_by(|a, b| a.name.cmp(&b.name));
    result
}

/// `format_skills_for_system_prompt` (pi `formatSkillsForPrompt`).
pub fn format_skills_for_system_prompt(skills: &[Skill]) -> String {
    let visible: Vec<&Skill> = skills
        .iter()
        .filter(|s| !s.disable_model_invocation)
        .collect();
    if visible.is_empty() {
        return String::new();
    }
    let mut lines: Vec<String> = vec![
        String::new(),
        String::new(),
        "The following skills provide specialized instructions for specific tasks.".into(),
        "Use the read tool to load a skill's file when the task matches its description.".into(),
        "When a skill file references a relative path, resolve it against the skill directory (parent of SKILL.md / dirname of the path) and use that absolute path in tool commands.".into(),
        String::new(),
        "<available_skills>".into(),
    ];
    for skill in visible {
        lines.push("  <skill>".into());
        lines.push(format!("    <name>{}</name>", xml_escape(&skill.name)));
        lines.push(format!(
            "    <description>{}</description>",
            xml_escape(&skill.description)
        ));
        lines.push(format!(
            "    <location>{}</location>",
            xml_escape(&skill.file_path)
        ));
        lines.push("  </skill>".into());
    }
    lines.push("</available_skills>".into());
    lines.join("\n")
}

/// `PurePosixPath(path).parent` as text.
fn posix_parent(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        None => ".".into(),
        Some(0) => "/".into(),
        Some(i) => trimmed[..i].to_string(),
    }
}

/// `format_skill_invocation`: the prompt that `/skill:<name> [args]` stands for.
pub fn format_skill_invocation(skill: &Skill, additional_instructions: Option<&str>) -> String {
    let mut parts = vec![
        format!("Use skill `{}`.", skill.name),
        format!(
            "References are relative to {}.",
            posix_parent(&skill.file_path)
        ),
        String::new(),
        skill.content.clone(),
    ];
    if let Some(extra) = additional_instructions.filter(|e| !e.is_empty()) {
        parts.extend([
            String::new(),
            "Additional instructions:".into(),
            extra.into(),
        ]);
    }
    parts.join("\n")
}

const ADDITIONAL_INSTRUCTIONS: &str = "\n\nAdditional instructions:\n";

/// `skill_invocation_command`: the `/skill:<name> [args]` line that the text of a skill prompt
/// stands for, or `None` when the text is not one. Only what a client shows changes.
pub fn skill_invocation_command(text: &str) -> Option<String> {
    let rest = text.strip_prefix("Use skill `")?;
    let end = rest.find('`')?;
    let name = &rest[..end];
    if name.is_empty() || name.contains('\n') {
        return None;
    }
    let rest = rest[end..].strip_prefix("`.\nReferences are relative to ")?;
    // `[^\n]*\.\n\n`: the rest of the line ends with a full stop, then an empty line.
    let line_end = rest.find('\n')?;
    if !rest[..line_end].ends_with('.') || !rest[line_end..].starts_with("\n\n") {
        return None;
    }
    let mut command = format!("/skill:{name}");
    if let Some(cut) = text.rfind(ADDITIONAL_INSTRUCTIONS) {
        let arguments = text[cut + ADDITIONAL_INSTRUCTIONS.len()..].trim();
        if !arguments.is_empty() {
            command = format!("{command} {arguments}");
        }
    }
    Some(command)
}

/// `_expand_skill_command`: `/skill:<name> [args]` becomes the skill's prompt; any other text,
/// or a name that no skill has, stays as it is.
pub fn expand_skill_command(text: &str, skills: &[Skill]) -> String {
    let stripped = text.trim();
    let Some(without_prefix) = stripped.strip_prefix("/skill:") else {
        return text.to_string();
    };
    // `str.split(None, 1)`.
    let without_prefix = without_prefix.trim_start();
    let (name, args) = match without_prefix.find(char::is_whitespace) {
        Some(i) => (&without_prefix[..i], without_prefix[i..].trim()),
        None => (without_prefix, ""),
    };
    if name.is_empty() {
        return text.to_string();
    }
    match skills.iter().find(|s| s.name == name) {
        Some(skill) => format_skill_invocation(skill, (!args.is_empty()).then_some(args)),
        None => text.to_string(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Directory,
    /// A link (not followed) or anything else.
    Other,
}

fn kind_of(path: &Path) -> Option<Kind> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let kind = meta.file_type();
    Some(if kind.is_symlink() {
        Kind::Other
    } else if kind.is_dir() {
        Kind::Directory
    } else if kind.is_file() {
        Kind::File
    } else {
        Kind::Other
    })
}

fn load_path(path: &str, result: &mut SkillLoadResult, inherited: &[String]) {
    let Some(kind) = kind_of(Path::new(path)) else {
        diagnose(
            result,
            "file_info_failed",
            format!("File not found: {path}"),
            path,
        );
        return;
    };
    if kind == Kind::File && path.ends_with(".md") {
        read_skill_file(path, &stem(path), result);
        return;
    }
    if kind != Kind::Directory {
        return;
    }
    let mut patterns = inherited.to_vec();
    patterns.extend(read_ignore_patterns(path));
    let matcher = (!patterns.is_empty()).then(|| {
        let mut builder = ignore::gitignore::GitignoreBuilder::new(path);
        for pattern in &patterns {
            // A line that is not a valid pattern is left out, as pathspec does.
            let _ = builder.add_line(None, pattern);
        }
        builder.build().ok()
    });
    let mut children: Vec<(String, Kind)> = match std::fs::read_dir(path) {
        Ok(read) => read
            .filter_map(Result::ok)
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let kind = kind_of(&entry.path()).unwrap_or(Kind::Other);
                (name, kind)
            })
            .collect(),
        Err(error) => {
            diagnose(result, "list_failed", error.to_string(), path);
            return;
        }
    };
    children.sort_by(|a, b| a.0.cmp(&b.0));
    if children.iter().any(|(name, _)| name == "SKILL.md") {
        read_skill_file(&join(path, "SKILL.md"), &file_name(path), result);
        return;
    }
    for (name, kind) in children {
        let child = join(path, &name);
        if let Some(Some(matcher)) = &matcher
            && matcher
                .matched(Path::new(&name), kind == Kind::Directory)
                .is_ignore()
        {
            continue;
        }
        match kind {
            Kind::Directory => load_path(&child, result, &patterns),
            Kind::File if name.ends_with(".md") => read_skill_file(&child, &stem(&name), result),
            _ => {}
        }
    }
}

/// `Path.read_text(encoding="utf-8")`: UTF-8, with `\r\n` and `\r` read as `\n`.
fn read_text(path: &str) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8(bytes)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

fn read_skill_file(path: &str, default_name: &str, result: &mut SkillLoadResult) {
    let raw = match read_text(path) {
        Ok(raw) => raw,
        Err(error) => {
            diagnose(result, "read_failed", error.to_string(), path);
            return;
        }
    };
    let (metadata, content) = match parse_frontmatter(&raw) {
        Ok(parsed) => parsed,
        Err(error) => {
            diagnose(result, "parse_failed", error, path);
            return;
        }
    };
    let field = |key: &str| metadata.iter().find(|(k, _)| k == key).map(|(_, v)| v);
    let name = field("name")
        .filter(|v| truthy(v))
        .map(python_str)
        .unwrap_or_else(|| default_name.to_string());
    let description = field("description")
        .filter(|v| truthy(v))
        .map(python_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let disable = field("disable-model-invocation").is_some_and(truthy)
        || field("disableModelInvocation").is_some_and(truthy);
    if let Some(reason) = validate(&name, &description, default_name) {
        diagnose(result, "invalid_metadata", reason, path);
        return;
    }
    result.skills.push(Skill {
        name,
        description,
        content: content.trim().to_string(),
        file_path: path.to_string(),
        disable_model_invocation: disable,
    });
}

/// `parse_frontmatter`: the keys of the YAML block between the first two `---` lines, and
/// the text after it. No block: no keys, all of the text. A block that is not a mapping has
/// no keys; one that is not YAML is an error.
pub fn parse_frontmatter(text: &str) -> Result<(Vec<(String, Yaml)>, String), String> {
    let Some(rest) = text.strip_prefix("---\n") else {
        return Ok((Vec::new(), text.to_string()));
    };
    let Some(end) = rest.find("\n---") else {
        return Ok((Vec::new(), text.to_string()));
    };
    let raw = &rest[..end];
    let mut body = &rest[end + 4..];
    if let Some(stripped) = body.strip_prefix('\n') {
        body = stripped;
    }
    let docs = YamlLoader::load_from_str(raw).map_err(|e| e.to_string())?;
    let mut keys = Vec::new();
    if let Some(Yaml::Hash(map)) = docs.into_iter().next() {
        for (key, value) in map {
            keys.push((python_str(&key), value));
        }
    }
    Ok((keys, body.to_string()))
}

/// The truth of a value as Python sees what `yaml.safe_load` gave. `yaml-rust2` reads YAML
/// 1.2, where `yes`, `no`, `on` and `off` are text; PyYAML (YAML 1.1) reads them as true or
/// false, so they are taken as that here.
fn truthy(value: &Yaml) -> bool {
    match value {
        Yaml::Boolean(b) => *b,
        Yaml::Integer(i) => *i != 0,
        Yaml::Real(r) => r.parse::<f64>().map(|f| f != 0.0).unwrap_or(true),
        Yaml::String(s) => yaml11_bool(s).unwrap_or(!s.is_empty()),
        Yaml::Array(a) => !a.is_empty(),
        Yaml::Hash(h) => !h.is_empty(),
        Yaml::Null | Yaml::BadValue | Yaml::Alias(_) => false,
    }
}

fn yaml11_bool(text: &str) -> Option<bool> {
    match text {
        "yes" | "Yes" | "YES" | "on" | "On" | "ON" => Some(true),
        "no" | "No" | "NO" | "off" | "Off" | "OFF" => Some(false),
        _ => None,
    }
}

/// `str(value)` of what `yaml.safe_load` gave, for the scalars a frontmatter holds.
fn python_str(value: &Yaml) -> String {
    match value {
        Yaml::String(s) => match yaml11_bool(s) {
            Some(true) => "True".into(),
            Some(false) => "False".into(),
            None => s.clone(),
        },
        Yaml::Boolean(true) => "True".into(),
        Yaml::Boolean(false) => "False".into(),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Real(r) => r.clone(),
        Yaml::Null => "None".into(),
        // A list or mapping as a name or description is not valid: its text fails the check.
        other => format!("{other:?}"),
    }
}

fn is_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn validate(name: &str, description: &str, default_name: &str) -> Option<String> {
    if description.is_empty() || description.chars().count() > 1024 {
        return Some("Skill description is required and must be <= 1024 characters".into());
    }
    if name.chars().count() > 64 || !is_skill_name(name) {
        return Some("Skill name must be lowercase kebab-case and <= 64 characters".into());
    }
    if !default_name.is_empty() && name != default_name {
        return Some(format!(
            "Skill name `{name}` must match directory or file name `{default_name}`"
        ));
    }
    None
}

fn read_ignore_patterns(path: &str) -> Vec<String> {
    let mut patterns = Vec::new();
    for name in [".gitignore", ".ignore", ".fdignore"] {
        if let Ok(text) = read_text(&join(path, name)) {
            patterns.extend(text.lines().map(str::to_string));
        }
    }
    patterns
}

fn diagnose(result: &mut SkillLoadResult, code: &'static str, message: String, path: &str) {
    tracing::debug!(code, %message, path, "a skill was not loaded");
    result.diagnostics.push(SkillDiagnostic {
        code,
        message,
        path: path.to_string(),
    });
}

/// `PurePosixPath(path)`: repeated and trailing slashes and `.` parts go.
fn clean(path: &str) -> String {
    let absolute = path.starts_with('/');
    let parts: Vec<&str> = path
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let joined = parts.join("/");
    match (absolute, joined.is_empty()) {
        (true, _) => format!("/{joined}"),
        (false, true) => ".".into(),
        (false, false) => joined,
    }
}

fn join(base: &str, name: &str) -> String {
    if base.ends_with('/') {
        format!("{base}{name}")
    } else {
        format!("{base}/{name}")
    }
}

fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn stem(path: &str) -> String {
    let name = file_name(path);
    match name.rfind('.') {
        Some(0) | None => name,
        Some(dot) => name[..dot].to_string(),
    }
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// A path as `load_skills` takes it: forward slashes (`Path.as_posix()`).
pub fn posix_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Where a path of [`load_skills`] points, for the file system.
pub fn native_path(path: &str) -> PathBuf {
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn skill(name: &str, description: &str) -> String {
        format!("---\nname: {name}\ndescription: {description}\n---\nBody of {name}.\n")
    }

    #[test]
    fn folders_files_and_ignore_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "zeta/SKILL.md", &skill("zeta", "Last one"));
        write(
            root,
            "zeta/extra.md",
            &skill("extra", "Not read: zeta has a SKILL.md"),
        );
        write(root, "alpha.md", &skill("alpha", "A file skill"));
        write(root, "group/beta/SKILL.md", &skill("beta", "Nested"));
        write(root, "group/hidden/SKILL.md", &skill("hidden", "Ignored"));
        write(root, "group/.gitignore", "hidden/\n");
        write(root, "notes.txt", "not markdown");
        let paths = vec![posix_path(root)];
        let result = load_skills(&paths);
        let names: Vec<&str> = result.skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["alpha", "beta", "zeta"], "{:?}", result.diagnostics);
        let zeta = &result.skills[2];
        assert_eq!(zeta.content, "Body of zeta.");
        assert_eq!(
            zeta.file_path,
            format!("{}/zeta/SKILL.md", posix_path(root))
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "real/demo/SKILL.md", &skill("demo", "Real"));
        std::fs::create_dir(dir.path().join("scan")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("real/demo"), dir.path().join("scan/demo"))
            .unwrap();
        let result = load_skills(&[posix_path(&dir.path().join("scan"))]);
        assert!(result.skills.is_empty());
    }

    #[test]
    fn metadata_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "Bad/SKILL.md", &skill("Bad", "Upper case"));
        write(root, "nodesc/SKILL.md", "---\nname: nodesc\n---\nbody");
        write(root, "other/SKILL.md", &skill("mismatch", "Wrong name"));
        write(root, "broken/SKILL.md", "---\nname: [unclosed\n---\nbody");
        write(root, "plain.md", "No frontmatter at all");
        write(
            root,
            "crlf/SKILL.md",
            "---\r\nname: crlf\r\ndescription: >\r\n  Folded\r\n  text\r\n---\r\nBody\r\n",
        );
        write(
            root,
            "quiet/SKILL.md",
            "---\nname: quiet\ndescription: Hidden\ndisable-model-invocation: yes\n---\n",
        );
        write(
            root,
            "loud/SKILL.md",
            "---\nname: loud\ndescription: Shown\ndisable-model-invocation: no\n---\n",
        );
        let result = load_skills(&[posix_path(root)]);
        let names: Vec<&str> = result.skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["crlf", "loud", "quiet"], "{:?}", result.diagnostics);
        assert_eq!(result.skills[0].description, "Folded text");
        assert!(!result.skills[1].disable_model_invocation);
        assert!(result.skills[2].disable_model_invocation);
        let codes: Vec<&str> = result.diagnostics.iter().map(|d| d.code).collect();
        assert_eq!(
            codes,
            [
                "invalid_metadata",
                "parse_failed",
                "invalid_metadata",
                "invalid_metadata",
                "invalid_metadata"
            ],
            "{:?}",
            result.diagnostics
        );
        assert!(load_skills(&["/no/such/skills".into()]).diagnostics[0].code == "file_info_failed");
    }

    #[test]
    fn the_prompt_section_matches_pi_python() {
        let skills = vec![
            Skill {
                name: "a".into(),
                description: "Use <this> & 'that'".into(),
                content: String::new(),
                file_path: "/s/a/SKILL.md".into(),
                disable_model_invocation: false,
            },
            Skill {
                name: "b".into(),
                description: "hidden".into(),
                content: String::new(),
                file_path: "/s/b.md".into(),
                disable_model_invocation: true,
            },
        ];
        assert_eq!(
            format_skills_for_system_prompt(&skills),
            "\n\nThe following skills provide specialized instructions for specific tasks.\n\
             Use the read tool to load a skill's file when the task matches its description.\n\
             When a skill file references a relative path, resolve it against the skill directory (parent of SKILL.md / dirname of the path) and use that absolute path in tool commands.\n\
             \n<available_skills>\n  <skill>\n    <name>a</name>\n    \
             <description>Use &lt;this&gt; &amp; &apos;that&apos;</description>\n    \
             <location>/s/a/SKILL.md</location>\n  </skill>\n</available_skills>"
        );
        assert_eq!(format_skills_for_system_prompt(&skills[1..]), "");
    }

    #[test]
    fn a_skill_command_expands_and_reads_back() {
        let skill = Skill {
            name: "demo".into(),
            description: "d".into(),
            content: "Do the demo.".into(),
            file_path: "/s/demo/SKILL.md".into(),
            disable_model_invocation: false,
        };
        let skills = vec![skill.clone()];
        let expanded = expand_skill_command("  /skill:demo  fix   the bug ", &skills);
        assert_eq!(
            expanded,
            "Use skill `demo`.\nReferences are relative to /s/demo.\n\nDo the demo.\n\nAdditional instructions:\nfix   the bug"
        );
        assert_eq!(
            skill_invocation_command(&expanded).as_deref(),
            Some("/skill:demo fix   the bug")
        );
        let bare = expand_skill_command("/skill:demo", &skills);
        assert_eq!(
            bare,
            "Use skill `demo`.\nReferences are relative to /s/demo.\n\nDo the demo."
        );
        assert_eq!(
            skill_invocation_command(&bare).as_deref(),
            Some("/skill:demo")
        );
        for kept in [
            "/skill:",
            "/skill:other x",
            "hello /skill:demo",
            "/skills:demo",
        ] {
            assert_eq!(expand_skill_command(kept, &skills), kept);
        }
        assert_eq!(
            skill_invocation_command("Use skill `x`.\nOther line.\n\nbody"),
            None
        );
        assert_eq!(skill_invocation_command("plain text"), None);
        assert_eq!(posix_parent("SKILL.md"), ".");
        assert_eq!(posix_parent("/SKILL.md"), "/");
    }

    #[test]
    fn frontmatter_needs_both_fences() {
        let (keys, body) = parse_frontmatter("---\nname: x\nno end").unwrap();
        assert!(keys.is_empty());
        assert_eq!(body, "---\nname: x\nno end");
        let (keys, body) = parse_frontmatter("---\n- a list\n---\n\nbody").unwrap();
        assert!(keys.is_empty());
        assert_eq!(body, "\nbody");
        assert_eq!(clean("a//b/./c/"), "a/b/c");
        assert_eq!(clean("/x/"), "/x");
        assert_eq!(stem("dir/.hidden"), ".hidden");
        assert_eq!(stem("a.b.md"), "a.b");
    }
}
