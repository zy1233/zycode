//! Intelligent UI (`iui` blocks, ACP extension X18,
//! `docs/specs/2026-12-24-intelligent-ui-design.md`).
//!
//! Single source of truth for the X18 capability wire shape, the v1 component catalog
//! (`data/iui-catalog-v1.json`), and the system prompt template (`data/iui-prompt-v1.txt`).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Capability key in `_meta["pi/capabilities"]`.
pub const ACP_INTELLIGENT_UI_CAPABILITY: &str = "intelligentUi";
/// Current Intelligent UI protocol and catalog version.
pub const IUI_VERSION: u32 = 1;
/// Embedded v1 component catalog JSON (shared with `pi_agent_cli` and `vscode`).
pub const IUI_CATALOG_JSON: &str = include_str!("../data/iui-catalog-v1.json");
/// Embedded v1 system prompt template (shared with `pi_agent_cli`).
pub const IUI_PROMPT_TEMPLATE: &str = include_str!("../data/iui-prompt-v1.txt");

const ASK_USER_QUESTION_CLAUSE: &str = "To ask the user, use `ask_user_question` or plain text.";
const PLAIN_TEXT_ONLY_CLAUSE: &str = "To ask the user, use plain text.";

/// Client capability advertised in `clientCapabilities._meta["pi/capabilities"]["intelligentUi"]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntelligentUiClientCap {
    pub version: u32,
    pub components: Vec<String>,
}

/// Ordered catalog view used to validate X18 capabilities and build the `{{components}}` section.
#[derive(Debug, Clone)]
struct CatalogPromptSpec {
    version: u32,
    base: Vec<String>,
    /// `(component_name, prompt_snippet)` in JSON object order for optional components with prompts.
    optional_prompts: Vec<(String, String)>,
}

fn load_catalog_spec() -> CatalogPromptSpec {
    // Parse with `serde_json::Value` (preserve_order is not required if we read raw JSON or
    // use a custom visitor; use a small `serde` visitor to preserve exact JSON key order).
    #[derive(Deserialize)]
    struct RawCatalog {
        version: u32,
        base: Vec<String>,
        #[serde(deserialize_with = "deserialize_ordered_components")]
        components: Vec<(String, Option<String>)>,
    }

    fn deserialize_ordered_components<'de, D>(
        deserializer: D,
    ) -> Result<Vec<(String, Option<String>)>, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Vec<(String, Option<String>)>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("component map")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut out = Vec::new();
                while let Some((name, val)) = map.next_entry::<String, Value>()? {
                    let prompt = val
                        .get("prompt")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    out.push((name, prompt));
                }
                Ok(out)
            }
        }
        deserializer.deserialize_map(Visitor)
    }

    let raw: RawCatalog =
        serde_json::from_str(IUI_CATALOG_JSON).expect("iui-catalog-v1.json must be valid JSON");
    let optional_prompts = raw
        .components
        .into_iter()
        .filter_map(|(name, prompt)| prompt.map(|p| (name, p)))
        .collect();
    CatalogPromptSpec {
        version: raw.version,
        base: raw.base,
        optional_prompts,
    }
}

/// Agent capability value for `agentCapabilities._meta["pi/capabilities"]["intelligentUi"]`.
pub fn intelligent_ui_agent_cap() -> Value {
    json!({ "version": IUI_VERSION })
}

/// Client capability value announcing v1 with every component in `iui-catalog-v1.json`,
/// preserving JSON object order.
pub fn intelligent_ui_full_client_cap() -> Value {
    #[derive(Deserialize)]
    struct RawCatalogNames {
        #[serde(deserialize_with = "deserialize_component_names")]
        components: Vec<String>,
    }

    fn deserialize_component_names<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Vec<String>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("component map")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut names = Vec::new();
                while let Some((name, _)) = map.next_entry::<String, Value>()? {
                    names.push(name);
                }
                Ok(names)
            }
        }
        deserializer.deserialize_map(Visitor)
    }

    let raw: RawCatalogNames =
        serde_json::from_str(IUI_CATALOG_JSON).expect("iui-catalog-v1.json must be valid JSON");
    json!({
        "version": IUI_VERSION,
        "components": raw.components,
    })
}

/// Parse and validate `clientCapabilities._meta["pi/capabilities"]["intelligentUi"]`.
///
/// Returns `None` when the key is absent, not an object (including `true`), has an unknown
/// `version`, or is missing any `base` component from `iui-catalog-v1.json`.
pub fn parse_intelligent_ui_client_cap(meta: Option<&Value>) -> Option<IntelligentUiClientCap> {
    let cap = meta?
        .get("pi/capabilities")?
        .get(ACP_INTELLIGENT_UI_CAPABILITY)?;
    let obj = cap.as_object()?;
    let version = u32::try_from(obj.get("version")?.as_u64()?).ok()?;
    let spec = load_catalog_spec();
    if version != spec.version {
        return None;
    }
    let items = obj.get("components")?.as_array()?;
    let mut components = Vec::with_capacity(items.len());
    for item in items {
        components.push(item.as_str()?.to_string());
    }
    let set: HashSet<&str> = components.iter().map(String::as_str).collect();
    if !spec.base.iter().all(|b| set.contains(b.as_str())) {
        return None;
    }
    Some(IntelligentUiClientCap {
        version,
        components,
    })
}

/// Render the Intelligent UI system prompt from `iui-prompt-v1.txt` and `iui-catalog-v1.json`
/// for the given client component list and whether `ask_user_question` is available in this
/// session. Returns `None` if the client does not support all `base` components.
pub fn render_intelligent_ui_prompt(
    client_components: &[String],
    has_ask_user_question: bool,
) -> Option<String> {
    let spec = load_catalog_spec();
    let supported: HashSet<&str> = client_components.iter().map(String::as_str).collect();
    if !spec.base.iter().all(|b| supported.contains(b.as_str())) {
        return None;
    }

    let snippets: Vec<&str> = spec
        .optional_prompts
        .iter()
        .filter(|(name, _)| {
            if name == "Table" {
                supported.contains("Table") && supported.contains("Tr")
            } else {
                supported.contains(name.as_str())
            }
        })
        .map(|(_, snippet)| snippet.as_str())
        .collect();

    let mut prompt = IUI_PROMPT_TEMPLATE.trim_end_matches('\n').to_string();
    if snippets.is_empty() {
        prompt = prompt.replace("\n- Other elements: {{components}}.", "");
    } else {
        prompt = prompt.replace("{{components}}", &snippets.join(", "));
    }
    if !has_ask_user_question {
        prompt = prompt.replace(ASK_USER_QUESTION_CLAUSE, PLAIN_TEXT_ONLY_CLAUSE);
    }
    Some(prompt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_v1_components() -> Vec<String> {
        let val: Value = serde_json::from_str(IUI_CATALOG_JSON).unwrap();
        val["components"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    }

    #[test]
    fn rejects_boolean_true_unknown_version_and_missing_base() {
        assert!(
            parse_intelligent_ui_client_cap(Some(&json!({
                "pi/capabilities": { "intelligentUi": true }
            })))
            .is_none()
        );
        assert!(parse_intelligent_ui_client_cap(Some(&json!({
            "pi/capabilities": { "intelligentUi": { "version": 2, "components": all_v1_components() } }
        })))
        .is_none());
        assert!(parse_intelligent_ui_client_cap(Some(&json!({
            "pi/capabilities": { "intelligentUi": { "version": 1, "components": ["Card", "Text"] } }
        })))
        .is_none());
    }

    #[test]
    fn accepts_v1_with_base_components_and_filters_prompt() {
        let base_only: Vec<String> = vec![
            "Card".into(),
            "Row".into(),
            "Metric".into(),
            "Slider".into(),
            "Button".into(),
            "Text".into(),
        ];
        let cap = parse_intelligent_ui_client_cap(Some(&json!({
            "pi/capabilities": { "intelligentUi": { "version": 1, "components": base_only } }
        })))
        .expect("base components should be accepted");
        assert_eq!(cap.version, 1);

        let prompt_base = render_intelligent_ui_prompt(&cap.components, false).unwrap();
        assert!(!prompt_base.contains("Other elements:"));
        assert!(!prompt_base.contains("ask_user_question"));
        assert!(prompt_base.contains("To ask the user, use plain text."));

        let prompt_all = render_intelligent_ui_prompt(&all_v1_components(), true).unwrap();
        assert!(prompt_all.contains("Other elements: <Col>, <Grid cols={2}>"));
        assert!(prompt_all.contains("ask_user_question"));
        assert!(!prompt_all.contains("{{components}}"));
    }

    #[test]
    fn full_client_cap_contains_all_catalog_components_and_round_trips() {
        let cap_val = intelligent_ui_full_client_cap();
        let all = all_v1_components();
        assert_eq!(cap_val["version"], json!(IUI_VERSION));
        assert_eq!(cap_val["components"], json!(all));
        let parsed = parse_intelligent_ui_client_cap(Some(&json!({
            "pi/capabilities": { "intelligentUi": cap_val }
        })))
        .expect("full client cap must negotiate");
        assert_eq!(parsed.version, IUI_VERSION);
        assert_eq!(parsed.components, all);
    }
}
