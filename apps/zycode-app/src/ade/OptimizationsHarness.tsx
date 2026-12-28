// Standalone test harness for Optimizations.test.tsx covering real Sidebar history grouping and
// ToolCallCard narrow-viewport overflow behavior without launching zycode-daemon.

import { host, mount, Text, View } from "nsh";
import { Button } from "nsh/base";
import { ContextCardBody, ToolCallCard } from "./ChatWorkspace";
import type { ContextCardView } from "./contextBreakdown";
import { DiffWorkbench } from "./DiffWorkbench";
import { OnboardingBanner } from "./SetupWizard";
import { Sidebar } from "./Sidebar";
import { createAdeStore } from "./store";
import type { ConfigSummary, ToolCallRecord } from "./types";

function makeConfigSummary(hasModel: boolean): ConfigSummary {
  return {
    config_path: "/tmp/test/agent.toml",
    config_exists: hasModel,
    has_model: hasModel,
    provider: hasModel ? "openai" : null,
    model_id: hasModel ? "gpt-4.1" : null,
    base_url: null,
    api_key_env: hasModel ? "OPENAI_API_KEY" : null,
    permission: "ask",
    thinking_level: "off",
    has_api_key: hasModel,
    trust_store_path: "/tmp/test/trust.json",
    trusted_project_count: 0,
    skills_dir: "/tmp/test/skills",
    skills_count: 0,
    computer_use: {
      enabled: false,
      command: "",
      socket: "",
      direct: false,
      permission_mode: "standard",
      capability_manifest: "",
      approve_capability_manifest: false,
      text_only: null,
      overlay: null,
      native_wayland: false,
      telemetry: false,
      exposure: "curated",
      startup_timeout_seconds: 30,
      call_timeout_seconds: 60,
      max_screenshots_in_context: 5,
      save_screenshots: false,
    },
    cua_driver_binary: null,
    settings: [],
  };
}

function Harness() {
  const params = host.params as {
    mode?: "sidebar" | "tool-overflow" | "onboarding-reactive" | "diff-refresh" | "context-card";
  };
  if (params.mode === "context-card") {
    const card: ContextCardView = {
      header: "12.0k / 200k tokens (6.00%)",
      cells: [...Array<string>(6).fill("tool_definitions"), ...Array<null>(94).fill(null)],
      rows: [
        { kind: "tool_definitions", label: "Tool definitions", tokens: "3.4k", share: "34%", detail: "12 tools" },
        { kind: "free", label: "Free", tokens: "188k" },
      ],
      prefix: "Stable prefix: 5.0k tokens (50% of the estimate): system prompt, project files, skills, tools.",
      counter: "Part sizes are estimates (4 characters ≈ 1 token).",
      count: "local",
    };
    return (
      <View class="flex-1 bg-background p-4">
        <View
          testID="context-card-shell"
          class="w-full max-w-3xl self-center rounded-lg border border-border bg-card px-4 py-3 min-w-0"
        >
          <ContextCardBody card={card} />
        </View>
      </View>
    );
  }
  if (params.mode === "onboarding-reactive") {
    const store = createAdeStore();
    store.homeInfo.set({
      read_path: "/tmp/test",
      write_path: "/tmp/test",
      source: "override",
      dual_home_notice: false,
      legacy_path: null,
      legacy_exists: false,
      legacy_config_exists: false,
      needs_migration: false,
      daemon_endpoint: "/tmp/test/daemon.sock",
      daemon_discovery_path: "/tmp/test/daemon.json",
      trust_store_path: "/tmp/test/trust.json",
      config_path: "/tmp/test/agent.toml",
      config_exists: true,
      has_model: true,
      daemon_binary: null,
      agent_binary: null,
    });
    store.configSummary.set(makeConfigSummary(true));
    return (
      <View class="flex-1 bg-background gap-2 p-4">
        <OnboardingBanner store={store} />
        <View class="flex-row gap-2">
          <Button
            testID="toggle-model-missing"
            onPress={() => store.configSummary.set(makeConfigSummary(false))}
          >
            <Text>Set Missing</Text>
          </Button>
          <Button
            testID="toggle-model-present"
            onPress={() => store.configSummary.set(makeConfigSummary(true))}
          >
            <Text>Set Present</Text>
          </Button>
        </View>
      </View>
    );
  }
  if (params.mode === "diff-refresh") {
    // The Diff Reviewer of a trusted repository whose git state is read again each second: each
    // read gives a new status object, as `refreshGitState` in store.ts does.
    const store = createAdeStore();
    const read = () => ({ branch: "main", staged: ["notes.txt"], modified: [], untracked: [] });
    store.activeWorkspacePath.set("/work/alpha/repo");
    store.gitStatus.set(read());
    setInterval(() => store.gitStatus.set(read()), 1000);
    return (
      <View class="flex-1 bg-background">
        <DiffWorkbench store={store} />
      </View>
    );
  }
  if (params.mode === "tool-overflow") {
    const longToken = "a".repeat(240);
    const tc: ToolCallRecord = {
      tool_call_id: "tc-long",
      tool_name: "bash",
      title: `curl -sS https://example.com/${longToken}`,
      raw_input: {
        command: `curl -sS https://example.com/${longToken}\necho \`\`\`inside-backticks\`\`\``,
      },
      status: "completed",
      exit_code: 0,
      output: `OUTPUT_${"x".repeat(240)}`,
      started_at_ms: 1,
      finished_at_ms: 2,
    };
    return (
      <View class="flex-1 min-w-0 bg-background p-4 overflow-hidden">
        <View class="w-full min-w-0 overflow-hidden">
          <ToolCallCard tc={tc} />
        </View>
      </View>
    );
  }

  const store = createAdeStore();
  store.workspaces.set([
    { path: "/work/alpha/repo", trusted: true, registered_at_ms: 1 },
    { path: "/work/beta/repo", trusted: false, registered_at_ms: 2 },
  ]);
  store.activeWorkspacePath.set("/work/beta/repo");
  store.historySessions.set([
    {
      session_id: "h-beta-1",
      cwd: "/work/beta/repo",
      title: "Beta Main Session",
      created_at: "2026-12-18T00:00:00Z",
      updated_at_ms: 1000,
    },
    {
      session_id: "h-alpha-1",
      cwd: "/work/alpha/repo",
      title: "Alpha Main Session",
      created_at: "2026-12-18T00:01:00Z",
      updated_at_ms: 3000,
    },
    {
      session_id: "h-alpha-wt",
      cwd: "/work/alpha/repo/wt-feat",
      title: "Alpha Worktree Session",
      created_at: "2026-12-18T00:02:00Z",
      updated_at_ms: 2000,
    },
    {
      session_id: "h-other-1",
      cwd: "/tmp/scratch",
      title: "Scratch Session",
      created_at: "2026-12-18T00:03:00Z",
      updated_at_ms: 4000,
    },
  ]);

  return (
    <View class="flex-1 flex-row bg-background">
      <View class="w-64 h-full">
        <Sidebar store={store} />
      </View>
      <View class="flex-1" />
    </View>
  );
}

mount(() => <Harness />);
