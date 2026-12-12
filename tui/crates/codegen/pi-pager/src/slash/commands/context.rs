//! `/context` -- show what the next model call carries, part by part (ACP extension X13).

use crate::app::actions::Action;
use crate::slash::command::{CommandExecCtx, CommandResult, SlashCommand};

/// Ask the agent for its context part by part and show it as a heatmap in scrollback. A click
/// on the context chip in the status bar does the same.
pub struct ContextCommand;

impl SlashCommand for ContextCommand {
    fn name(&self) -> &str {
        "context"
    }

    fn description(&self) -> &str {
        "Show what fills the context window, part by part"
    }

    fn run(&self, _ctx: &mut CommandExecCtx, _args: &str) -> CommandResult {
        CommandResult::Action(Action::ShowContextBreakdown)
    }
}
