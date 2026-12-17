//! Turn lifecycle hook payload types for `HookEvent::Custom`.
//!
//! These types ride inside `HookEvent::Custom { kind, payload }` and
//! provide typed serialization for `before_turn` and `after_turn`
//! custom hook payloads. They are NOT new `HookEvent` variants.

use serde::{Deserialize, Serialize};










/// Turn outcome as observed by the sampler.
///
/// Named `TurnHookOutcome` (not `TurnOutcome`) to avoid collision with the
/// shell's existing `TurnOutcome` and the telemetry crate's
/// `TurnOutcomeLabel`. Module-qualified usage (`turn_hook::TurnHookOutcome`)
/// is still recommended in shell code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TurnHookOutcome {
    /// Turn completed normally (model finished generating).
    Completed,
    /// Turn was cancelled by the user (Ctrl+C / abort).
    Cancelled,
    /// Turn ended due to an error.
    Error,
}









#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;






    #[test]
    fn outcome_variants_serialize_snake_case() {
        assert_eq!(
            serde_json::to_value(TurnHookOutcome::Completed).unwrap(),
            json!("completed"),
        );
        assert_eq!(
            serde_json::to_value(TurnHookOutcome::Cancelled).unwrap(),
            json!("cancelled"),
        );
        assert_eq!(
            serde_json::to_value(TurnHookOutcome::Error).unwrap(),
            json!("error"),
        );
    }

    #[test]
    fn outcome_deserializes_from_snake_case() {
        assert_eq!(
            serde_json::from_value::<TurnHookOutcome>(json!("completed")).unwrap(),
            TurnHookOutcome::Completed,
        );
        assert_eq!(
            serde_json::from_value::<TurnHookOutcome>(json!("cancelled")).unwrap(),
            TurnHookOutcome::Cancelled,
        );
        assert_eq!(
            serde_json::from_value::<TurnHookOutcome>(json!("error")).unwrap(),
            TurnHookOutcome::Error,
        );
    }


    #[test]
    fn unknown_outcome_variant_rejected() {
        let result = serde_json::from_value::<TurnHookOutcome>(json!("timeout"));
        assert!(result.is_err());
    }



















}
