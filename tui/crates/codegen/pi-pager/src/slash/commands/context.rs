//! `/context` -- show what the next model call carries, part by part (ACP extension X13).

use crate::app::actions::Action;
use crate::slash::command::{AppCtx, ArgItem, CommandExecCtx, CommandResult, SlashCommand};

/// Ask the agent for its context part by part and show it as a heatmap in scrollback. A click
/// on the context chip in the status bar does the same. `/context exact` asks the agent to get
/// the counts from the provider (`count: "provider"`), which only some providers can do and
/// which costs a few requests; plain `/context` uses the tokenizer of the model.
pub struct ContextCommand;

/// The argument of `/context` that asks the provider.
const EXACT: &str = "exact";

impl SlashCommand for ContextCommand {
    fn name(&self) -> &str {
        "context"
    }

    fn description(&self) -> &str {
        "Show what fills the context window, part by part"
    }

    fn takes_args(&self) -> bool {
        true
    }

    fn arg_placeholder(&self) -> Option<&str> {
        Some("[exact]")
    }

    fn suggest_args(&self, _ctx: &AppCtx, _args_query: &str) -> Option<Vec<ArgItem>> {
        Some(vec![ArgItem {
            display: EXACT.to_string(),
            match_text: EXACT.to_string(),
            insert_text: EXACT.to_string(),
            description: "Ask the provider for the counts (some providers only)".to_string(),
        }])
    }

    fn run(&self, _ctx: &mut CommandExecCtx, args: &str) -> CommandResult {
        match args.trim() {
            "" => CommandResult::Action(Action::ShowContextBreakdown { exact: false }),
            EXACT => CommandResult::Action(Action::ShowContextBreakdown { exact: true }),
            other => CommandResult::Error(format!(
                "Unknown argument `{other}`. Use /context or /context exact."
            )),
        }
    }
}
