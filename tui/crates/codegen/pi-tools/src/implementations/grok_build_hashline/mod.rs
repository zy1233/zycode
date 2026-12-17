//! `GrokBuildHashline` namespace — hashline-anchored read/edit/search tools.
//!
//! This module provides the anchor engine used by the hashline toolset:
//! - [`AnchorScheme`] trait and implementations (Candidates A, B, C)
//! - Anchor parsing, rendering, and validation
//! - Bounded recovery helpers for shifted/stale anchors
//!
//! The hashline tools themselves (`hashline_read`, `hashline_edit`,
//! `hashline_grep`) build on the reusable core this module provides (also
//! used by the benchmark harness).

pub(crate) mod edit;
