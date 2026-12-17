use std::sync::Arc;

use super::types::{
    BashExecutionBackgrounded, BashExecutionComplete, BashExecutionFailed, BashExecutionTimeout,
    BashOutputChunk, FileWritten, LspServerCrashed, LspServerFailed, LspServerReady,
    LspServerRetrying, LspServerStarting, MonitorEvent, PlanModeEntered, PlanModeExited,
    ScheduledTaskCreated, ScheduledTaskFired, ScheduledTaskRemoved, SubagentCompleted,
    ToolNotification, UserQuestionAsked,
};
use crate::types::TaskSnapshot;


#[derive(Clone)]
enum ToolNotificationTarget {
    Plain(tokio::sync::mpsc::UnboundedSender<ToolNotification>),
}


/// Cloneable notification fan-out with per-target FIFO ordering.
#[derive(Clone)]
pub struct ToolNotificationHandle {
    targets: Arc<[ToolNotificationTarget]>,
}

impl Default for ToolNotificationHandle {
    fn default() -> Self {
        Self::noop()
    }
}

macro_rules! convenience_sends {
    ($($method:ident, $ty:ty, $variant:ident);+ $(;)?) => {
        $(pub fn $method(&self, value: $ty) { self.send(ToolNotification::$variant(value)); })+
    };
}

impl ToolNotificationHandle {
    pub(crate) fn new(sender: tokio::sync::mpsc::UnboundedSender<ToolNotification>) -> Self {
        Self {
            targets: Arc::from([ToolNotificationTarget::Plain(sender)]),
        }
    }


    pub fn channel() -> (Self, tokio::sync::mpsc::UnboundedReceiver<ToolNotification>) {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        (Self::new(sender), receiver)
    }


    pub fn noop() -> Self {
        let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
        Self::new(sender)
    }


    pub(crate) fn send(&self, notification: ToolNotification) {
        let last = self.targets.len().saturating_sub(1);
        let mut notification = Some(notification);
        for (index, target) in self.targets.iter().enumerate() {
            let notification = if index == last {
                let Some(notification) = notification.take() else {
                    break;
                };
                notification
            } else {
                let Some(notification) = notification.as_ref() else {
                    break;
                };
                notification.clone()
            };
            match target {
                ToolNotificationTarget::Plain(target) => {
                    let _ = target.send(notification);
                }
            }
        }
    }


    convenience_sends! {
        send_output_chunk, BashOutputChunk, BashOutputChunk;
        send_complete, BashExecutionComplete, BashExecutionComplete;
        send_timeout, BashExecutionTimeout, BashExecutionTimeout;
        send_backgrounded, BashExecutionBackgrounded, BashExecutionBackgrounded;
        send_failed, BashExecutionFailed, BashExecutionFailed;
        send_file_written, FileWritten, FileWritten;
        send_task_complete, TaskSnapshot, TaskCompleted;
        send_subagent_completed, SubagentCompleted, SubagentCompleted;
        send_plan_mode_entered, PlanModeEntered, PlanModeEntered;
        send_plan_mode_exited, PlanModeExited, PlanModeExited;
        send_user_question_asked, UserQuestionAsked, UserQuestionAsked;
        send_lsp_starting, LspServerStarting, LspServerStarting;
        send_lsp_ready, LspServerReady, LspServerReady;
        send_lsp_crashed, LspServerCrashed, LspServerCrashed;
        send_lsp_retrying, LspServerRetrying, LspServerRetrying;
        send_lsp_failed, LspServerFailed, LspServerFailed;
        send_scheduled_task_fired, ScheduledTaskFired, ScheduledTaskFired;
        send_scheduled_task_removed, ScheduledTaskRemoved, ScheduledTaskRemoved;
        send_scheduled_task_created, ScheduledTaskCreated, ScheduledTaskCreated;
        send_monitor_event, MonitorEvent, MonitorEvent;
    }
}


