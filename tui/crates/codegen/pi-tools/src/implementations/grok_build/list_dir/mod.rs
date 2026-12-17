//! `list_dir` tool — new architecture (`Tool` trait).
//!
//! This is the new-architecture implementation of the directory listing tool.
//! It reads `Cwd` from `Resources` and `max_output_chars` from its own
//! `Params<ListDirParams>` instead of receiving them via `ToolContext`.
//!
//! Seeds depth-1 children (capped at `MAX_SEED_ITEMS`) before the budgeted deep walk
//! so a fat early sibling cannot starve later top-level dirs (`MAX_GLOBAL_ITEMS`
//! applies only to depth ≥ 2). Then BFS-expands dirs within the char budget
//! (`continue` on fat dirs). When either seed or walk hits its item limit, the
//! agent-visible cutoff notice is emitted (copy unchanged from `main`).
//!
//! Partial-output case: when `walk_truncated` is true, a sibling surfaced by the
//! seed may be listed by name only while its descendants are absent (the walk cap
//! was exhausted inside an earlier sibling). The agent-visible notice copy is
//! intentionally left identical to `main`; this behavior is documented in the
//! CHANGELOG rather than via new model-facing wording.
//!
//! Under `legacy-0.4.10`, the old depth-threshold algorithm is used instead
//! (see `versions::legacy_0_4_10` module).
mod versions;
#[allow(unused_imports)]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ListDirInput {
    #[schemars(
        description = "Path to directory to list contents of, relative to the workspace root or absolute."
    )]
    pub target_directory: String,
}
crate::register_resource!("grok_build", "ListDir", ListDirParams);
/// Hard cap on deep-walk (depth ≥ 2) items; depth-1 seed is not counted. Matches
/// the Python SWE tool's `MAX_GLOBAL_ITEMS`.
const MAX_GLOBAL_ITEMS: usize = 100_000;
/// Cap on depth-1 seed entries so a pathological flat root (millions of direct
/// children) cannot fully materialize into `DirNode` before the char budget truncates.
/// Independent in role from `MAX_GLOBAL_ITEMS`, but pinned equal to it (see guard below) so
/// the cutoff notice's shared count stays correct whichever cap triggers truncation.
const MAX_SEED_ITEMS: usize = 100_000;
const _: () = assert!(MAX_SEED_ITEMS == MAX_GLOBAL_ITEMS);
#[cfg(test)]
mod tests {}
