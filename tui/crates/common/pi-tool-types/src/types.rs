use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ext::Extensions;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ToolDescription {
    /// Tool name (e.g. "web_search", "read_file") that is called by
    /// the model.
    pub name: String,

    /// Optional namespace grouping (e.g. "github", "slack").
    /// None for pi native tools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,

    /// Display name (e.g. "Web Search") can be shown to the model.
    /// If absent, derive the title from 'name'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,

    /// Description of the tool.
    pub description: String,

    /// Raw JSON Schema describing the tool's arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments_schema: Option<Value>,

    /// High-level tool kind (stable snake_case, e.g. "read"), set by the tool
    /// server so consumers can group tools by kind. `None` if undeclared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,

    /// Metadata attached by downstream libraries to support
    /// custom tool behavior. NOT serialized and NOT sent over
    /// the wire.
    ///
    /// Note: 'Extensions' always compares as equal (it carries opaque
    /// runtime data), so 'ToolDescription's derived 'PartialEq' ignores
    /// this field. See 'Extensions' for details.
    #[serde(skip)]
    pub extra: Extensions,
}

impl ToolDescription {
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            namespace: None,
            title: None,
            description: description.into(),
            arguments_schema: None,
            kind: None,
            extra: Extensions::new(),
        }
    }

    pub fn with_namespace(mut self, namespace: impl Into<String>) -> Self {
        self.namespace = Some(namespace.into());
        self
    }







}

impl fmt::Display for ToolDescription {
    /// Note: this is used for display and debugging purposes only.
    /// This is not a canonical identifier format.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.namespace {
            Some(ns) => write!(f, "{ns}.{}", self.name)?,
            None => write!(f, "{}", self.name)?,
        }
        if !self.description.is_empty() {
            write!(f, " — {}", self.description)?;
        }
        Ok(())
    }
}















// -- Helpers
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidationError {
    pub field: String,
    pub message: String,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}

impl std::error::Error for ValidationError {}

/// Wrapper around multiple ValidationError.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidationErrors(pub Vec<ValidationError>);

impl ValidationErrors {}

impl fmt::Display for ValidationErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, e) in self.0.iter().enumerate() {
            if i > 0 {
                write!(f, "; ")?;
            }
            write!(f, "{e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ValidationErrors {}

impl IntoIterator for ValidationErrors {
    type Item = ValidationError;
    type IntoIter = std::vec::IntoIter<ValidationError>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a ValidationErrors {
    type Item = &'a ValidationError;
    type IntoIter = std::slice::Iter<'a, ValidationError>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}


// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;





    // -- SchemaType -----------------------------------------------------------




























    #[test]
    fn description_display() {
        let tool = ToolDescription::new("search", "Search").with_namespace("github");
        assert_eq!(tool.to_string(), "github.search — Search");

        let plain = ToolDescription::new("stop", "Stop execution");
        assert_eq!(plain.to_string(), "stop — Stop execution");
    }







}
