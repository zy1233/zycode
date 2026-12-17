//! Requirement expressions for tool dependency validation.
//!
//! Three layers of evaluation, bottom-up:
//!
//! ```text
//! Expr<ToolRequirement>::eval(|req| req.eval(&ctx))       // top: walk requirement tree
//!   └─ Expr<ToolParamsRequirement>::eval(|pr| pr.check(params))  // mid: walk param conditions
//!       └─ Expr<serde_json::Value>::eval(|v| actual == v)        // leaf: value equality
//! ```
//!
//! `Expr<T>` is the generic boolean expression tree. Each domain type
//! (`ToolRequirement`, `ToolParamsRequirement`, `serde_json::Value`) plugs
//! in as the closure to `eval()`.

use crate::types::tool::ToolKind;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Expr<T> {
    Value(T),
    And(Vec<Expr<T>>),
    Or(Vec<Expr<T>>),
    Not(Box<Expr<T>>),
    True,
    False,
}

impl<T> From<T> for Expr<T> {
    fn from(value: T) -> Self {
        Self::Value(value)
    }
}

impl<T> Expr<T> {}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ToolParamsRequirement {
    pub key: String,
    pub value: Expr<serde_json::Value>,
}

impl ToolParamsRequirement {}



#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum ToolRequirement {
    /// Require a specific tool (by namespace + id), optionally only when
    /// that tool's params satisfy `if_params`.
    Tool {
        namespace: String,
        id: String,
        if_params: Option<Expr<ToolParamsRequirement>>,
    },
    /// Require any tool of the given kind, optionally only when that
    /// tool's params satisfy `if_params`.
    ToolKind {
        kind: Expr<ToolKind>,
        /// When set, at least one tool of this kind must have params
        /// satisfying this expression.
        #[serde(skip_serializing_if = "Option::is_none")]
        if_params: Option<Expr<ToolParamsRequirement>>,
    },
    /// Conditional: only impose `requirement` when our own params
    /// satisfy `condition`.
    IfParams {
        condition: Expr<ToolParamsRequirement>,
        requirement: Box<ToolRequirement>,
    },
    /// Require that a tool of the given kind has a visible input param.
    ///
    /// Used when description templates reference `${{ params.<kind>.<param> }}`
    /// — ensures the param exists and isn't hidden/pinned by the client config.
    /// Validation fails if the param is missing from the tool's input schema.
    InputParam { kind: Expr<ToolKind>, param: String },
}

impl ToolRequirement {}

impl ToolRequirement {}
