"""Everything the gateway itself says in the chat, in each language it speaks.

The words of the agent (answers, Auto notices, the trust explanation) are not here: the agent
writes them, and the gateway only passes them on. Keep the two tables with the same keys;
a test in ``tests/test_chat_units.py`` checks that every placeholder of one language is in the
other.
"""

from __future__ import annotations

from typing import Final

LANGUAGES: Final = ("zh", "en")

_ZH: Final[dict[str, str]] = {
    "title": "zycode",
    "status_thinking": "思考中",
    "status_running": "运行中",
    "status_waiting": "等待审批",
    "status_done": "完成",
    "status_cancelled": "已停止",
    "status_error": "出错",
    "status_notice": "通知",
    "status_interrupted": "已中断",
    "interrupted_by_restart": "网关重启时这一轮还没结束，它已中断。需要的话请再发一次。",
    "tools_more": "……另有 {count} 个工具调用",
    "answer_continued": "（回答较长，后半部分见下面的消息）",
    "answer_part": "（续 {index}/{total}）",
    "stream_moved": "↓ 进展和结果在下面的新消息里",
    "footer": "用量 {used}",
    "footer_context": "上下文 {used}/{size}",
    "stop_max_tokens": "回答达到长度上限，被截断",
    "stop_max_turn_requests": "达到本轮的模型调用上限",
    "stop_refusal": "模型拒绝回答",
    "approval_title": "需要审批",
    "approval_title_allowed": "审批：已允许",
    "approval_title_rejected": "审批：已拒绝",
    "approval_title_timeout": "审批：已超时",
    "approval_title_cancelled": "审批：已取消",
    "approval_title_interrupted": "审批：已中断",
    "approval_tool": "工具：{title}",
    "approval_not_posted": "审批卡片发不出去，所以这个工具调用已被拒绝。",
    "approval_full_above": "完整内容超过卡片长度，全文在这张卡片上面的消息里。",
    "approval_full_part": "审批内容全文（{index}/{total}）",
    "approval_allowed": "已允许 · {who} · {time}",
    "approval_rejected": "已拒绝 · {who} · {time}",
    "approval_timeout": "超时，已自动拒绝",
    "approval_cancelled": "已取消",
    "approval_sent_to_dm": "等待所有者审批（审批卡片已发到所有者的私聊）",
    "approval_forbidden": "你不能审批这个请求",
    "approval_gone": "这个审批已经结束",
    "approval_ok": "已记录",
    "btn_allow_once": "允许一次",
    "btn_reject": "拒绝",
    "trust_rejected": (
        "这个项目自带的扩展、skills 或提示文件没有加载：聊天里不能信任项目。"
        "要启用，请在本机用 zypi 或 VS Code 打开这个项目并选择信任，"
        "或者把它列进 agent.toml 的 [extensions] trusted_projects。"
    ),
    "steer_queued": "已排队，agent 走到下一步时会读到这条。",
    "steer_not_delivered": "这条消息没有送达模型（这一轮已经结束）：{preview}。需要的话请重发。",
    "busy_later": "agent 正在处理别的事，请稍后再发。",
    "too_busy": "同时进行的任务太多（上限 {limit}），请稍后再发。",
    "stop_sent": "已请求停止。",
    "nothing_running": "现在没有在运行的任务。",
    "new_session": "已开新会话。项目：{project}",
    "no_projects": "还没有可用的项目。请在本机的 chat.toml 里加上 [[projects]]。",
    "choose_project": "有多个项目，请先选一个：/project <名字>。可选：{names}",
    "unknown_project": "没有这个项目：{name}。可选：{names}",
    "project_set": "项目：{name}。之后的消息在这个项目里开新会话。",
    "project_fixed": "这个群绑定的项目是 {name}，不能切换。",
    "projects_list": "项目：\n{lines}",
    "project_mark_current": "（当前）",
    "project_mark_chat": "（聊天里新建）",
    "project_usage": "用法：/project <名字> 切换；/project new <名字> 新建；/project remove <名字> 取消登记。",
    "project_new_off": (
        "聊天里不能新建项目。要打开它，请在本机 chat.toml 的 [gateway] 里设置 "
        "projects_root（一个已有的文件夹），再重启网关。"
    ),
    "project_name_bad": (
        "项目名只能用字母、数字、下划线和短横线，以字母或数字开头，最长 40 个字符；"
        "new、remove 这类词不能用。"
    ),
    "project_exists": "已经有叫 {name} 的项目。",
    "project_created": "已新建项目 {name}。",
    "project_adopted": "项目根目录下已经有叫 {name} 的文件夹，已把它登记为项目。",
    "project_path_bad": (
        "没有登记 {name}：项目根目录下的这个名字不是一个普通文件夹"
        "（它可能是文件，或是指向别处的链接）。"
    ),
    "project_create_failed": "没有新建项目 {name}：{error}",
    "project_removed": "已取消登记项目 {name}。它的文件夹和里面的文件都没有动。",
    "project_remove_config": "{name} 写在 chat.toml 里，聊天里不能取消登记。要去掉它，请在本机改 chat.toml。",
    "project_remove_unknown": "聊天里新建的项目中没有 {name}。",
    "project_in_use": "项目 {name} 里有任务在运行，请等它结束后再取消登记。",
    "resume_title": "选择要恢复的会话",
    "resume_none": "这个项目还没有会话。",
    "resume_none_group": "这个群里没有可恢复的会话。群里只列出在这个群里用过的会话。",
    "resume_recent": "（10 分钟内有改动，可能正在别处使用）",
    "resume_current": "（当前）",
    "resume_hint": "也可以发 /resume <序号> 恢复。",
    "resume_no_list": "先发 /sessions 看会话列表，再用 /resume <序号> 恢复。",
    "resume_bad_number": "没有第 {number} 个会话。可选：1 到 {count}。",
    "resume_button": "恢复",
    "resume_in_other_chat": "这个会话正绑定在另一个聊天里。一个会话只能在一个聊天里继续；请在那里发 /new，或恢复别的会话。",
    "resume_done": "已恢复会话：{title}",
    "resume_failed": "没有恢复这个会话：{error}",
    "btw_title": "BTW · 不进入会话",
    "btw_usage": "用法：/btw <问题>；/btw end 结束这次旁路问答",
    "btw_ended": "已结束这次旁路问答。",
    "btw_unsupported": "这个 agent 不支持 /btw（需要 1.2.0 或更新的版本）。",
    "btw_failed": "旁路问答出错：{error}",
    "mode_set": "模式：{mode}",
    "mode_set_always": (
        "模式：always-approve。这个会话里 agent 的每个工具调用都不再问你，包括 bash。"
        "它在你的电脑上，用你的权限运行。发 /mode ask 切回。"
    ),
    "mode_set_always_shared": (
        "模式：always-approve。这个会话里 agent 的每个工具调用都不再问你，包括 bash。"
        "它在你的电脑上，用你的权限运行。群里其他成员的消息暂时不处理，免得他们写的内容"
        "不经审批就被执行。发 /mode ask 切回，他们才能再用。"
    ),
    "mode_new_session_shared": (
        "群里可能有别人写过的内容，所以这里换成了一个新会话。旧会话还在：发 /mode ask 之后，"
        "用 /sessions 和 /resume 找回。"
    ),
    "owner_only_now": (
        "这个会话现在处于 always-approve，只处理所有者的消息。所有者发 /mode ask 之后，"
        "才能再给它发任务。"
    ),
    "resume_refused_always": (
        "always-approve 开着时，这个群不能恢复别的会话（里面可能有别人写的内容）。先发 /mode ask。"
    ),
    "mode_always_started": ("这个会话处于 always-approve：工具调用不再问你。发 /mode ask 切回。"),
    "mode_current": "当前模式：{mode}。可选：ask{more}",
    "mode_refused_always": "配置没有允许 always-approve（chat.toml 的 allow_always_approve）。",
    "mode_refused_auto": "配置没有允许 auto（chat.toml 的 allow_auto）。",
    "mode_unknown": "不认识的模式：{mode}。可选：ask{more}",
    "mode_forced_back": (
        "会话处于 {mode}，网关已把它切回 {target}。聊天会话的模式由 /mode 和 chat.toml 决定。"
    ),
    "mode_unsafe": "会话处于 {mode}，而且没能切换到 {target}，所以没有把消息交给它。",
    "mode_unknown_value": "未知模式",
    "mode_change_failed": "没能把会话切换到 {target}，它仍处于 {mode}。",
    "mode_always_failed": ("agent 没有进入 always-approve，会话处于 {mode}，工具调用仍会问你。"),
    "option_list": "{label}：{current}。可选：{values}",
    "option_set": "{label}：{value}",
    "option_missing": "这个 agent 没有公布 {label} 配置项。",
    "option_unknown": "{label} 没有这个值：{value}。可选：{values}",
    "label_model": "模型",
    "label_thinking": "思考强度",
    "status_line": "项目：{project}\n会话：{session}\n模式：{mode}\n状态：{state}",
    "state_idle": "空闲",
    "state_busy": "运行中",
    "session_none": "（还没有）",
    "help_title": "命令",
    "help_hint": "点下面的按钮，或直接发命令：",
    "help": (
        "直接发消息就是给 agent 派任务；任务进行中再发一条会作为补充（steer）交给它。\n"
        "/new 开新会话 · /sessions 会话列表 · /resume <序号> 恢复会话 · /stop 停止\n"
        "/projects 项目列表 · /project <名字> 选项目 · /project new <名字> 新建 · "
        "/project remove <名字> 取消登记\n"
        "/btw <问题> 旁路提问（不进入会话） · /mode ask|auto · /model · /thinking · /status"
    ),
    "btn_cmd_new": "新会话",
    "btn_cmd_stop": "停止",
    "btn_cmd_status": "状态",
    "btn_cmd_sessions": "会话列表",
    "btn_cmd_projects": "项目列表",
    "btn_cmd_model": "模型",
    "tap_command_ok": "已发送",
    "slash_not_here": (
        "这个命令要在和应用的私聊里用。在频道里，先 @ 本应用，再写命令，例如：@应用 /status"
    ),
    "slash_unknown": "不认识的命令：{command}",
    "help_agent_commands": "agent 的命令：{commands}",
    "pair_ok": "已配对：你是这个机器人的所有者。",
    "pair_bad": "配对码不对或已过期。请在本机运行 zycode-chat pair 取一个新的。",
    "pair_locked": "这个配对码错了 5 次，已作废。请在本机再运行 zycode-chat pair，用新的配对码。",
    "pair_taken": "这个机器人已经有所有者。要换人，请先在本机运行 zycode-chat unpair。",
    "image_too_large": "图片太大（上限 {limit} MB），没有交给 agent。",
    "image_failed": "图片没有下载下来，没有交给 agent。",
    "file_unsupported": "目前只收文字和图片，文件没有交给 agent。",
    "agent_failed": "agent 出错：{error}",
    "session_in_use": "这个会话正在另一个 zycode 进程里写入{who}：同一时间只有一个进程能写一个会话。等那边这一轮结束后再发一次。",
    "mode_refused_daemon": (
        "zycode-daemon 不让聊天进入 always-approve：这要在本机的 agent.toml 里打开 "
        "[daemon] remote_always_approve = true。聊天里不能打开它。"
    ),
    "turn_elsewhere": "这一轮从另一个客户端（桌面端或 zypi）开始。",
    "approval_title_elsewhere": "审批：已在别处处理",
    "approval_elsewhere": "已在另一个客户端处理 · {time}",
    "approval_elsewhere_allowed": "已在另一个客户端允许 · {time}",
    "approval_elsewhere_rejected": "已在另一个客户端拒绝 · {time}",
    "trust_waiting_local": (
        "这个项目在等本机信任：它自带的扩展、skills 或提示文件要先被信任。"
        "聊天不能回答这个问题。请在本机的桌面端或 zypi 里回答；需要的话，用 /stop 停止这一轮。"
    ),
    "daemon_turn_lost": "zycode-daemon 重启了，这一轮已中断。需要的话请再发一次。",
    "session_synced": "这个会话在别处继续过：那里的 {count} 轮对话已经带进上下文。",
    "agent_exited": "agent 进程退出了。下一条消息会重新启动它。",
    "agent_start_failed": "agent 没能启动：{error}",
    "turn_interrupted": "上一轮被中断了（agent 退出）。",
    "notice_from_agent": "agent 的消息",
}

_EN: Final[dict[str, str]] = {
    "title": "zycode",
    "status_thinking": "Thinking",
    "status_running": "Running",
    "status_waiting": "Waiting for approval",
    "status_done": "Done",
    "status_cancelled": "Stopped",
    "status_error": "Error",
    "status_notice": "Notice",
    "status_interrupted": "Interrupted",
    "interrupted_by_restart": "The gateway restarted before this turn ended, so it was interrupted. Send it again if you still need it.",
    "tools_more": "... and {count} more tool calls",
    "answer_continued": "(The answer is long: the rest is in the messages below.)",
    "answer_part": "(part {index}/{total})",
    "stream_moved": "↓ The progress and the result are in the new message below",
    "footer": "usage {used}",
    "footer_context": "context {used}/{size}",
    "stop_max_tokens": "The answer hit the length limit and was cut",
    "stop_max_turn_requests": "Hit the limit of model calls for one turn",
    "stop_refusal": "The model refused to answer",
    "approval_title": "Approval needed",
    "approval_title_allowed": "Approval: allowed",
    "approval_title_rejected": "Approval: rejected",
    "approval_title_timeout": "Approval: timed out",
    "approval_title_cancelled": "Approval: cancelled",
    "approval_title_interrupted": "Approval: interrupted",
    "approval_tool": "Tool: {title}",
    "approval_not_posted": "The approval card could not be posted, so this tool call was rejected.",
    "approval_full_above": "The full text does not fit on the card; it is in the messages above this card.",
    "approval_full_part": "Full text of the request ({index}/{total})",
    "approval_allowed": "Allowed · {who} · {time}",
    "approval_rejected": "Rejected · {who} · {time}",
    "approval_timeout": "Timed out, rejected",
    "approval_cancelled": "Cancelled",
    "approval_sent_to_dm": "Waiting for the owner (the approval card went to the owner's direct chat)",
    "approval_forbidden": "You cannot approve this request",
    "approval_gone": "This request is closed",
    "approval_ok": "Recorded",
    "btn_allow_once": "Allow once",
    "btn_reject": "Reject",
    "trust_rejected": (
        "The extensions, skills or prompt files of this project were not loaded: a project "
        "cannot be trusted from the chat. To use them, open the project in zypi or VS Code on "
        "this machine and trust it there, or list it under [extensions] trusted_projects in "
        "agent.toml."
    ),
    "steer_queued": "Queued: the agent reads it at its next step.",
    "steer_not_delivered": (
        "This message did not reach the model (the turn ended first): {preview}. "
        "Send it again if you still need it."
    ),
    "busy_later": "The agent is busy with something else. Send it again in a moment.",
    "too_busy": "Too many tasks at once (limit {limit}). Send it again later.",
    "stop_sent": "Asked the agent to stop.",
    "nothing_running": "Nothing is running.",
    "new_session": "New session. Project: {project}",
    "no_projects": "No project is set up. Add [[projects]] to chat.toml on the machine.",
    "choose_project": "There are several projects. Pick one first: /project <name>. Choices: {names}",
    "unknown_project": "No such project: {name}. Choices: {names}",
    "project_set": "Project: {name}. The next message starts a session there.",
    "project_fixed": "This group is bound to the project {name}; it cannot change.",
    "projects_list": "Projects:\n{lines}",
    "project_mark_current": "(current)",
    "project_mark_chat": "(made in the chat)",
    "project_usage": (
        "Usage: /project <name> switches; /project new <name> makes one; "
        "/project remove <name> forgets one."
    ),
    "project_new_off": (
        "The chat cannot make projects. To allow it, set projects_root (a folder that exists) "
        "under [gateway] in chat.toml on the machine, and restart the gateway."
    ),
    "project_name_bad": (
        "A project name has letters, digits, _ and - only, starts with a letter or a digit, "
        "and has 40 characters at most. Words such as new and remove are not allowed."
    ),
    "project_exists": "A project named {name} exists already.",
    "project_created": "Made the project {name}.",
    "project_adopted": "The project root has a folder named {name} already. It is now a project.",
    "project_path_bad": (
        "{name} was not made a project: in the project root, that name is not a plain folder "
        "(it may be a file, or a link that leads elsewhere)."
    ),
    "project_create_failed": "Could not make the project {name}: {error}",
    "project_removed": "Forgot the project {name}. Its folder and the files in it are untouched.",
    "project_remove_config": (
        "{name} is in chat.toml. The chat cannot forget it; edit chat.toml on the machine."
    ),
    "project_remove_unknown": "No project that the chat made is called {name}.",
    "project_in_use": "A task runs in the project {name}. Forget it after the task ends.",
    "resume_title": "Pick a session to resume",
    "resume_none": "This project has no sessions yet.",
    "resume_none_group": "This group has no session to resume. A group lists only the sessions that it has used.",
    "resume_recent": "(changed in the last 10 minutes: it may be open elsewhere)",
    "resume_current": "(current)",
    "resume_hint": "You can also send /resume <number>.",
    "resume_no_list": "Send /sessions for the list first, then /resume <number>.",
    "resume_bad_number": "There is no session {number}. Choose 1 to {count}.",
    "resume_button": "Resume",
    "resume_in_other_chat": "This session is bound to another chat. A session goes on in one chat only: send /new there, or resume another session.",
    "resume_done": "Resumed: {title}",
    "resume_failed": "Could not resume the session: {error}",
    "btw_title": "BTW · not saved in the session",
    "btw_usage": "Usage: /btw <question>; /btw end ends the side chat",
    "btw_ended": "Side chat ended.",
    "btw_unsupported": "This agent has no /btw (it needs version 1.2.0 or later).",
    "btw_failed": "The side chat failed: {error}",
    "mode_set": "Mode: {mode}",
    "mode_set_always": (
        "Mode: always-approve. No tool call of the agent asks you any more in this session, "
        "bash included. The agent runs on your machine with your permissions. Send /mode ask "
        "to go back."
    ),
    "mode_set_always_shared": (
        "Mode: always-approve. No tool call of the agent asks you any more in this session, "
        "bash included. The agent runs on your machine with your permissions. The messages of "
        "the other members of this group are not taken for now, so that what they write does "
        "not run with no question. Send /mode ask to go back; then they can use the bot again."
    ),
    "mode_new_session_shared": (
        "Others in this group may have written in the old session, so this is a new session. "
        "The old one is still there: after /mode ask, find it with /sessions and /resume."
    ),
    "owner_only_now": (
        "This session is in always-approve now, and it takes the owner's messages only. It "
        "takes yours again after the owner sends /mode ask."
    ),
    "resume_refused_always": (
        "While always-approve is on, this group cannot resume another session (it may hold "
        "what others wrote). Send /mode ask first."
    ),
    "mode_always_started": (
        "This session is in always-approve: no tool call asks you. Send /mode ask to go back."
    ),
    "mode_current": "Mode: {mode}. Choices: ask{more}",
    "mode_refused_always": (
        "always-approve is not allowed by the configuration (allow_always_approve in chat.toml)."
    ),
    "mode_refused_auto": "auto is not allowed by the configuration (allow_auto in chat.toml).",
    "mode_unknown": "Unknown mode: {mode}. Choices: ask{more}",
    "mode_forced_back": (
        "The session was in {mode}; the gateway put it back to {target}. "
        "The mode of a chat session is set with /mode and chat.toml."
    ),
    "mode_unsafe": (
        "The session is in {mode} and could not be put in {target}, so the message was "
        "not given to it."
    ),
    "mode_unknown_value": "an unknown mode",
    "mode_change_failed": "The session could not be put in {target}; it stays in {mode}.",
    "mode_always_failed": (
        "The agent did not go into always-approve. The session is in {mode}, and tool calls "
        "still ask you."
    ),
    "option_list": "{label}: {current}. Choices: {values}",
    "option_set": "{label}: {value}",
    "option_missing": "This agent does not offer a {label} option.",
    "option_unknown": "{label} has no value {value}. Choices: {values}",
    "label_model": "Model",
    "label_thinking": "Thinking level",
    "status_line": "Project: {project}\nSession: {session}\nMode: {mode}\nState: {state}",
    "state_idle": "idle",
    "state_busy": "running",
    "session_none": "(none yet)",
    "help_title": "Commands",
    "help_hint": "Tap a button, or send a command:",
    "help": (
        "Send a message to give the agent a task; a message sent while it works is added to "
        "the task (steer).\n"
        "/new new session · /sessions list the sessions · /resume <number> resume one · "
        "/stop stop\n"
        "/projects list the projects · /project <name> pick one · /project new <name> make one "
        "· /project remove <name> forget one\n"
        "/btw <question> side question (not saved) · /mode ask|auto · /model · /thinking · "
        "/status"
    ),
    "btn_cmd_new": "New",
    "btn_cmd_stop": "Stop",
    "btn_cmd_status": "Status",
    "btn_cmd_sessions": "Sessions",
    "btn_cmd_projects": "Projects",
    "btn_cmd_model": "Model",
    "tap_command_ok": "Sent",
    "slash_not_here": (
        "Use this command in a direct message with the app. In a channel, mention the app "
        "first, then write the command, for example: @app /status"
    ),
    "slash_unknown": "Unknown command: {command}",
    "help_agent_commands": "Commands of the agent: {commands}",
    "pair_ok": "Paired: you are the owner of this bot.",
    "pair_bad": "Wrong or expired code. Run zycode-chat pair on the machine for a new one.",
    "pair_locked": "This code was wrong 5 times and is burned. Run zycode-chat pair on the machine again for a new code.",
    "pair_taken": "This bot has an owner. Run zycode-chat unpair on the machine first.",
    "image_too_large": "The image is too large (limit {limit} MB); it was not given to the agent.",
    "image_failed": "The image could not be downloaded; it was not given to the agent.",
    "file_unsupported": "Only text and images are taken for now; the file was not passed on.",
    "agent_failed": "The agent failed: {error}",
    "session_in_use": "This session is being written by another zycode process{who}: one process writes a session at a time. Send it again once the turn there has ended.",
    "mode_refused_daemon": (
        "zycode-daemon does not let the chat turn on always-approve: turn on "
        "[daemon] remote_always_approve = true in agent.toml on this machine. The chat cannot."
    ),
    "turn_elsewhere": "This turn was started in another client (the desktop app or zypi).",
    "approval_title_elsewhere": "Approval: answered elsewhere",
    "approval_elsewhere": "Answered in another client · {time}",
    "approval_elsewhere_allowed": "Allowed in another client · {time}",
    "approval_elsewhere_rejected": "Rejected in another client · {time}",
    "trust_waiting_local": (
        "This project waits for trust on this machine: its own extensions, skills or prompt "
        "files must be trusted first. The chat cannot answer this question. Answer it in the "
        "desktop app or zypi on this machine; use /stop to stop this turn if needed."
    ),
    "daemon_turn_lost": "zycode-daemon restarted, and this turn was lost. Send it again if needed.",
    "session_synced": "This session was continued elsewhere: the {count} turns taken there are now in its context.",
    "agent_exited": "The agent process exited. The next message starts it again.",
    "agent_start_failed": "The agent did not start: {error}",
    "turn_interrupted": "The last turn was interrupted (the agent exited).",
    "notice_from_agent": "From the agent",
}

TABLES: Final[dict[str, dict[str, str]]] = {"zh": _ZH, "en": _EN}


class Texts:
    """The strings of one language. ``t("key", name=value)`` formats one of them."""

    def __init__(self, language: str = "zh") -> None:
        if language not in TABLES:
            raise ValueError(f"unknown language {language!r}; choose one of {', '.join(LANGUAGES)}")
        self.language = language
        self._table = TABLES[language]

    def __call__(self, key: str, **values: object) -> str:
        return self._table[key].format(**values)
