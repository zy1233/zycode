## TUI baseline — `gates`

| Check | Result | Detail |
|---|---|---|
| toolchain pin | ✅ | tui/rust-toolchain.toml=1.96.0, manifest=1.96.0 |
| deny crate pi-sampler | ✅ | absent from Cargo.lock and the graph |
| deny crate async-openai | ✅ | absent from Cargo.lock and the graph |
| deny crate sentry | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-mixpanel | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-agent | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-subagent-resolution | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-workspace-daemon | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-workspace-client | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-codebase-graph | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-hooks | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-hunk-tracker | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-diag-server | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-computer-hub-mcp-adapter | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-tools-api | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-proto-build | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-tracing | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-computer-hub-core | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-computer-hub-sdk | ✅ | absent from Cargo.lock and the graph |
| deny crate pi-workspace-types | ✅ | absent from Cargo.lock and the graph |
| deny words (MvpAgent, acp_session_impl, SamplerActor, spawn_permission_manager) | ✅ | no occurrences under tui/crates |
| residue ceilings (grok agent, leader, x.ai) | ✅ | grok agent 0/0, leader 157/157, x.ai 131/131 |
| no session file reads in pi-pager, pi-pager-bin, pi-pager-render, pi-shared | ✅ | no production code reads or locates session files |
| the pi-rust crates (zycode_*) only in in_process.rs, daemon.rs, daemon_map.rs, user_mcp.rs | ✅ | no other code names them, and only pi-pager depends on them |
| no secret in the tracing calls of crates/ | ✅ | no call names a header, key, token, password, cookie or request body |
| graph nodes x86_64-unknown-linux-gnu | ✅ | 838 packages (ceiling 838) |

Dependency graph (unique packages): x86_64-unknown-linux-gnu: 838

Leftover words under `tui/crates` (lines): `grok agent` 0, `leader` 157, `x.ai` 131

| Tracked crate | Direct dependents in `pi-pager-bin` |
|---|---|
| `pi-sampling-types` | pi-acp-lib, pi-chat-state, pi-compaction-transcript, pi-shell |
| `pi-tools` | pi-acp-lib, pi-announcements, pi-mcp, pi-pager, pi-pager-diff, pi-pager-render, pi-sampling-types, pi-shared, pi-shell |
| `pi-workspace` | pi-http, pi-pager, pi-pager-bin, pi-pager-render, pi-shell |
| `pi-mcp` | pi-config-types, pi-workspace |

