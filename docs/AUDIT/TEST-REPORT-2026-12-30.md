# 功能测试报告 · 2026-12-30

## 最新结论

按 CI 的 pip 清单新建独立环境后，所选 Python 功能测试 **1,867 通过、0 失败、18 跳过**。此前的 79 项失败在新环境中消失。Rust 核心、模型、会话和协议测试通过。TUI 渲染测试在 Windows 默认控制台检测下有 3 项失败，使用模块提供的非旧版控制台选项后通过。

使用本机已配置网关运行真实 LLM 测试，12 项全部通过。密钥和网关配置未写入报告。

本次覆盖所列功能测试。安全专用测试、其他网关矩阵及桌面驱动测试未执行，Rust 工作区和 TUI 也未全量运行。

## 环境

Windows，Python 3.12.7。原有 `.venv` 的项目可编辑安装元数据从 1.8.0 离线刷新到源码的 1.12.0，原有 LangChain 版本保持不变。按 CI 清单新建的独立环境解析出 langchain-openai 1.8.11、langchain-core 1.9.8。原环境分别为 1.4.3 和 1.5.4。两套环境使用同一份源码。

Rust 1.96.0 安装在工作区的独立缓存目录，未修改系统 PATH。

## CI 清单环境复跑

| 分组 | 通过 | 失败 | 跳过 |
|---|---:|---:|---:|
| core | 715 | 0 | 12 |
| harness | 334 | 0 | 1 |
| cli | 392 | 0 | 3 |
| extensions | 426 | 0 | 2 |

各组退出码均为 0。跳过项涉及特定模型条件、Windows 符号链接权限、POSIX 模式、bash 或命名管道。默认排除 real_llm 和 real_cua。

扩展组首次复跑因重排文件顺序触发同名 conftest 导入冲突。恢复原文件顺序后通过。测试命令如下。

## 原环境历史结果

原环境同一组 Python 测试为 1,788 通过、79 失败、18 跳过。刷新项目元数据后仍为同样结果。缺失的私有 API 导致原生路径回退；新环境的同一测试组通过。此前在旧环境复现的截断和参数解析行为未在新环境单独验证。

### 失败用例汇总

| 测试函数 | 失败数 |
|---|---:|
| `test_the_path_without_langchain_messages_finds_its_parts` | 1 |
| `test_both_paths_send_the_same_bytes_and_give_the_same_events` | 45 |
| `test_tool_calls_without_an_index_are_read_as_pi_reads_them` | 1 |
| `test_the_parameters_of_the_request_are_langchains` | 8 |
| `test_a_request_without_tools_or_system_prompt` | 1 |
| `test_a_system_prompt_from_the_hook_is_sent` | 3 |
| `test_a_refused_thinking_is_dropped_the_same_way` | 1 |
| `test_errors_and_retries_are_the_same` | 6 |
| `test_a_connection_error_is_retried_the_same` | 2 |
| `test_langchains_chunk_timeout_applies` | 1 |
| `test_structured_output_without_tools_goes_through_langchain` | 1 |
| `test_a_model_that_langchain_sends_to_the_responses_api_goes_through_langchain` | 1 |
| `test_langsmith_tracing_keeps_the_langchain_path` | 4 |
| `test_the_switch_and_the_test_doubles_keep_the_langchain_path` | 1 |
| `test_the_hook_gets_dicts_and_can_replace_them` | 1 |
| `test_each_chunk_gives_what_langchain_makes_of_it` | 2 |

## 前端

- VS Code 类型检查通过，22 个所选 Vitest 文件共 367 通过、1 跳过。
- 网站检查 46 个文件，0 错误、0 警告、1 条弃用提示。

## 真实 LLM

通过项目配置加载本机默认网关及凭据，在独立 CI 清单环境中运行 `test_real_llm.py` 和 `test_real_llm_replay.py`，退出码为 0，共 12 项通过。

覆盖文本流、多轮上下文、单工具和多工具调用、结构化输出、中途取消、用量统计、系统提示、空工具结果、长输出，以及思考内容回放开关。测试使用真实 API，会产生调用用量。未记录密钥、网关地址或模型名称。

## Rust

- `cargo test --manifest-path crates/Cargo.toml -p zycode-pi-core --locked --no-fail-fast` 通过，36 项。
- `cargo test --manifest-path crates/Cargo.toml -p zycode-pi-llm -p zycode-pi-session -p zycode-pi-protocol --locked --no-fail-fast` 退出码 0。
- 按项目基线脚本运行 `pi-pager-render`，默认环境 1,048 通过、3 失败、33 忽略。失败用例断言当前控制台为非旧版。
- 设置 `GROK_FORCE_LEGACY_CONSOLE=0` 后经基线脚本复跑，1,051 通过、0 失败、33 忽略。此结果仅代表显式选择的控制台模式。

## Python 复现

先在独立目录按 CI 清单安装，再运行下列分组。此处使用 `python` 创建环境。

```powershell
python -m venv .cache/ci-repro
$python = (Resolve-Path .cache/ci-repro/Scripts/python.exe).Path
& $python -m pip install -e ".[dev,deepseek]" -e "./packages/pi-agent-harness" -e "./packages/pi-agent-cli[tokens]" -e "./packages/pi-web-access" -e "./packages/pi-goal-x" -e "./packages/pi-dynamic-workflows" -e "./packages/pi-mcp" -e "./packages/pi-codemode" -e "./packages/pi-computer-use" -e "./packages/pi-chat-gateway[feishu,slack,wecom]"
```

### core

```powershell
$files = @(
    'pi_agent_core/tests/test_agent_loop.py'
    'pi_agent_core/tests/test_agent.py'
    'pi_agent_core/tests/test_convert.py'
    'pi_agent_core/tests/test_transform.py'
    'pi_agent_core/tests/test_transform_properties.py'
    'pi_agent_core/tests/test_usage.py'
    'pi_agent_core/tests/test_usage_properties.py'
    'pi_agent_core/tests/test_langchain_stream.py'
    'pi_agent_core/tests/test_langchain_tools.py'
    'pi_agent_core/tests/test_langchain_private_api.py'
    'pi_agent_core/tests/test_openai_native.py'
    'pi_agent_core/tests/test_openai_reasoning.py'
    'pi_agent_core/tests/test_openai_replay.py'
    'pi_agent_core/tests/test_deepseek_replay.py'
    'pi_agent_core/tests/test_deepseek_thinking.py'
    'pi_agent_core/tests/test_thinking.py'
    'pi_agent_core/tests/test_reasoning_details.py'
    'pi_agent_core/tests/test_stream_chunk_timeout.py'
    'pi_agent_core/tests/test_result_blocks.py'
    'pi_agent_core/tests/test_truncate_properties.py'
    'pi_agent_core/tests/test_sdk_passthrough.py'
)
& $python -m pytest @files -q -p no:cacheprovider --tb=short --disable-warnings --basetemp (Join-Path ([System.IO.Path]::GetTempPath()) ('zycode-test-report-' + [guid]::NewGuid().ToString('N')))
```

### harness

```powershell
$files = @(
    'packages/pi-agent-harness/tests/test_harness_compaction.py'
    'packages/pi-agent-harness/tests/test_harness_session.py'
    'packages/pi-agent-harness/tests/test_harness_lifecycle.py'
    'packages/pi-agent-harness/tests/test_harness_tool_execution.py'
    'packages/pi-agent-harness/tests/test_harness_agent.py'
    'packages/pi-agent-harness/tests/test_harness_session_page.py'
    'packages/pi-agent-harness/tests/test_harness_head_lines.py'
    'packages/pi-agent-harness/tests/test_harness_list_dir.py'
    'packages/pi-agent-harness/tests/test_command_prompt.py'
    'packages/pi-agent-harness/tests/test_harness_extension_state.py'
)
& $python -m pytest @files -q -p no:cacheprovider --tb=short --disable-warnings --basetemp (Join-Path ([System.IO.Path]::GetTempPath()) ('zycode-test-report-' + [guid]::NewGuid().ToString('N')))
```

### cli

```powershell
$files = @(
    'packages/pi-agent-cli/tests/test_background_turns.py'
    'packages/pi-agent-cli/tests/test_blank_session_reopen.py'
    'packages/pi-agent-cli/tests/test_context_usage.py'
    'packages/pi-agent-cli/tests/test_context_breakdown.py'
    'packages/pi-agent-cli/tests/test_model_reasoning.py'
    'packages/pi-agent-cli/tests/test_agent_info.py'
    'packages/pi-agent-cli/tests/test_memory.py'
    'packages/pi-agent-cli/tests/test_cli_version.py'
    'packages/pi-agent-cli/tests/test_headless.py'
    'packages/pi-agent-cli/tests/test_config.py'
)
& $python -m pytest @files -q -p no:cacheprovider --tb=short --disable-warnings --basetemp (Join-Path ([System.IO.Path]::GetTempPath()) ('zycode-test-report-' + [guid]::NewGuid().ToString('N')))
```

### extensions

```powershell
$files = @(
    'packages/pi-goal-x/tests/test_goal_lifecycle.py'
    'packages/pi-goal-x/tests/test_goal_x.py'
    'packages/pi-dynamic-workflows/tests/test_journal_replay.py'
    'packages/pi-dynamic-workflows/tests/test_workflow_cancellation.py'
    'packages/pi-dynamic-workflows/tests/test_workflow_lifecycle.py'
    'packages/pi-mcp/tests/test_mcp_units.py'
    'packages/pi-mcp/tests/test_mcp_deferred.py'
    'packages/pi-chat-gateway/tests/test_chat_units.py'
    'packages/pi-chat-gateway/tests/test_chat_result_last.py'
    'packages/pi-chat-gateway/tests/test_chat_commands.py'
)
& $python -m pytest @files -q -p no:cacheprovider --tb=short --disable-warnings --basetemp (Join-Path ([System.IO.Path]::GetTempPath()) ('zycode-test-report-' + [guid]::NewGuid().ToString('N')))
```

## VS Code 测试范围

运行 `npm.cmd exec -- vitest run` 时传入以下文件，路径相对于 `vscode`。

```text
avatars chat-css composer-flow composer context-breakdown copy diff-view diff
markdown-stream markdown protocol session-list sessions status-row steer-and-btw
thinking throttle tool-blocks tool-calls tool-progress usage version
```

文件名均为 `test/<名称>.test.ts`。

