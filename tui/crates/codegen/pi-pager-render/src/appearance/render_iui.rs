//! The `render_iui` user setting (`auto | on | off`).
//!
//! Closed ` ```iui ` blocks in assistant messages are rendered inline as a
//! framed plain-text `snapshot()` by `pi-markdown` (via `pi-iui`). `auto`/`on`
//! draw the framed snapshot plus a clickable affordance row
//! (`◇ iui   [Copy Source]`); `off` shows the raw source alone with no
//! affordance row. Open fences always show their raw source while streaming.

/// User preference for rendering Intelligent UI (` ```iui `) blocks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum RenderIui {
    /// Show the framed `snapshot()` and `[Copy Source]` row. The default.
    #[default]
    Auto,
    /// Explicit opt-in; behaves identically to [`Auto`](Self::Auto).
    On,
    /// Show the raw source code block alone, with no frame or affordance row.
    Off,
}

impl RenderIui {
    /// Canonical persisted string (matches the settings-registry choices).
    pub fn as_canonical(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }

    /// Parse a canonical string, returning `None` for unrecognized input so
    /// callers can fall back to the default rather than guess.
    pub fn from_canonical(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "on" => Some(Self::On),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_round_trips() {
        for kind in [RenderIui::Auto, RenderIui::On, RenderIui::Off] {
            assert_eq!(RenderIui::from_canonical(kind.as_canonical()), Some(kind));
        }
    }

    #[test]
    fn default_is_auto() {
        assert_eq!(RenderIui::default(), RenderIui::Auto);
        assert_eq!(RenderIui::default().as_canonical(), "auto");
    }

    #[test]
    fn unknown_canonical_is_none() {
        assert_eq!(RenderIui::from_canonical("yes"), None);
        assert_eq!(RenderIui::from_canonical(""), None);
        assert_eq!(RenderIui::from_canonical("Auto"), None);
    }
}
