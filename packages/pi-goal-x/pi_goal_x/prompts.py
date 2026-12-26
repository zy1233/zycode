"""Prompt snippets and guidelines for goal-driven mode."""

# The goal tools stay registered after a goal has ended, so these guidelines are also in the
# system prompt of a session with no active goal. Each line must therefore hold there too:
# describe when the tools apply, never claim that goal mode is on.
GOAL_SYSTEM_GUIDELINES = [
    "Goal mode starts only when the user runs /goal <description>. "
    "Call goal_update and goal_complete only while a goal is active.",
    "While a goal is active, break it into discrete, actionable steps and call goal_update "
    "after each step (status='blocked' with details when you hit a blocker).",
    "When every step of an active goal is done, call goal_complete with a summary of what "
    "was accomplished.",
]

GOAL_UPDATE_SNIPPET = "Report progress on a goal step (mark as pending/in_progress/done/blocked)"
GOAL_COMPLETE_SNIPPET = "Mark the current goal as completed and provide a summary"
