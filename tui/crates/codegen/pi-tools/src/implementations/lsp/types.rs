







#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LspOperation {
    GoToDefinition,
    FindReferences,
    Hover,
    GoToImplementation,
    DocumentSymbol,
    WorkspaceSymbol,
}

impl std::fmt::Display for LspOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::GoToDefinition => write!(f, "goToDefinition"),
            Self::FindReferences => write!(f, "findReferences"),
            Self::Hover => write!(f, "hover"),
            Self::GoToImplementation => write!(f, "goToImplementation"),
            Self::DocumentSymbol => write!(f, "documentSymbol"),
            Self::WorkspaceSymbol => write!(f, "workspaceSymbol"),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct LspToolInput {
    #[schemars(description = "The LSP operation to perform.")]
    pub operation: LspOperation,
    #[schemars(description = "Absolute path to the file.")]
    #[serde(default)]
    pub file_path: Option<String>,
    #[schemars(description = "0-indexed line number.")]
    #[serde(default)]
    pub line: Option<u32>,
    #[schemars(description = "0-indexed column number.")]
    #[serde(default)]
    pub character: Option<u32>,
    #[schemars(description = "Symbol name or partial name (workspaceSymbol only).")]
    #[serde(default)]
    pub query: Option<String>,
}
