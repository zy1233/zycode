import { List, Scroll, signal, Text, View } from "nsh";
import { Button, Collapsible, Input, TextView } from "nsh/base";
import type { ContextCardView } from "./contextBreakdown";
import { OnboardingBanner } from "./SetupWizard";
import type { AdeStore, ContextCardState } from "./store";
import type {
  CommittedMessage,
  FileDiff,
  PendingApproval,
  PromptAttachment,
  ToolCallRecord,
} from "./types";

function firstLinePreview(markdown: string, maxLen = 78): string {
  const first = markdown
    .split(/\r?\n/)
    .map((line) => line.replace(/^[#>*\-\s`]+/, "").trim())
    .find((line) => line.length > 0);
  if (!first) return "System notice";
  return first.length > maxLen ? `${first.slice(0, maxLen - 1)}…` : first;
}

function extractFirstFencedCode(markdown: string): string | null {
  const match = /```[a-zA-Z0-9_-]*\r?\n([\s\S]*?)```/.exec(markdown);
  return match && match[1].trim() ? match[1].replace(/\n$/, "") : null;
}

function formatFileDiffPatch(d: FileDiff): string {
  const oldLines = (d.old_text ?? "").split("\n");
  const newLines = d.new_text.split("\n");
  return [
    `--- a/${d.path}`,
    `+++ b/${d.path}`,
    `@@ -1,${oldLines.length} +1,${newLines.length} @@`,
    ...oldLines.filter((l, i) => !(i === oldLines.length - 1 && l === "")).map((l) => `-${l}`),
    ...newLines.filter((l, i) => !(i === newLines.length - 1 && l === "")).map((l) => `+${l}`),
  ].join("\n");
}

function isProjectTrustApproval(ap: PendingApproval): boolean {
  return ap.kind === "project_trust" || ap.tool_name === "project_trust";
}

/** Grid colour of a part kind (Tailwind palette; the legend uses the same). */
function contextCellClass(kind: string | null): string {
  switch (kind) {
    case null:
      return "bg-muted";
    case "system_prompt":
      return "bg-zinc-500";
    case "context_files":
      return "bg-sky-500";
    case "skills":
      return "bg-fuchsia-500";
    case "tool_definitions":
      return "bg-indigo-500";
    case "user_messages":
      return "bg-emerald-500";
    case "assistant_text":
      return "bg-amber-500";
    case "reasoning":
      return "bg-violet-400";
    case "tool_calls":
      return "bg-orange-500";
    case "tool_results":
      return "bg-rose-500";
    case "summaries":
      return "bg-teal-500";
    default:
      return "bg-stone-400";
  }
}

/** The detailed usage card (`/context`): a grid of 100 cells, a legend, and how it was counted. */
function ContextCardBody(props: { card: ContextCardView }) {
  const card = props.card;
  const rows: (string | null)[][] = [];
  for (let r = 0; r < 10; r++) rows.push(card.cells.slice(r * 10, r * 10 + 10));
  return (
    <View class="gap-2">
      <Text testID="context-card-header" class="text-xs font-medium text-foreground">
        {card.header}
      </Text>
      <View testID="context-card-grid" class="gap-0.5 self-start">
        {rows.map((row) => (
          <View class="flex-row gap-0.5">
            {row.map((kind) => (
              <View class={`h-2.5 w-2.5 rounded-sm ${contextCellClass(kind)}`} />
            ))}
          </View>
        ))}
      </View>
      <View testID="context-card-legend" class="gap-1">
        {card.rows.map((row) => (
          <View class="flex-row items-center gap-2">
            <View
              class={`h-2.5 w-2.5 rounded-sm ${contextCellClass(row.kind === "free" ? null : row.kind)}`}
            />
            <Text class="flex-1 text-xs text-foreground">
              {row.detail ? `${row.label} (${row.detail})` : row.label}
            </Text>
            <Text class="text-xs text-foreground">{`${row.tokens} tokens`}</Text>
            <Text class="w-12 text-right text-xs text-muted-foreground">
              {row.share ? `(${row.share})` : ""}
            </Text>
          </View>
        ))}
      </View>
      {card.files && card.files.length > 0 ? (
        <View testID="context-card-files" class="gap-0.5">
          <Text class="text-xs text-muted-foreground">Project files:</Text>
          {card.files.map((line) => (
            <Text class="pl-3 text-xs text-muted-foreground">{line}</Text>
          ))}
          {card.filesHint ? (
            <Text testID="context-card-files-hint" class="text-xs text-foreground">
              {card.filesHint}
            </Text>
          ) : null}
        </View>
      ) : null}
      {card.prefix ? (
        <Text class="text-xs text-muted-foreground">
          {card.prefix}
        </Text>
      ) : null}
      <Text testID="context-card-counter" class="text-xs text-muted-foreground">
        {card.counter}
      </Text>
    </View>
  );
}

function ContextCardPanel(props: { state: ContextCardState; onClose: () => void }) {
  const st = props.state;
  return (
    <View
      testID="context-card"
      class="mx-5 mt-3 w-full max-w-3xl self-center gap-2 rounded-lg border border-border bg-card px-4 py-3"
    >
      <View class="flex-row items-center justify-between gap-2">
        <Text role="header" accessibilityLevel={2} class="text-sm font-semibold text-foreground">
          {st.count === "provider" ? "Context (the provider's count)" : "Context"}
        </Text>
        <Button
          testID="context-card-close-btn"
          accessibilityLabel="Close the context card"
          onPress={props.onClose}
          class="min-h-7 justify-center rounded-md border border-border bg-background px-2.5 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Text class="text-xs font-medium text-foreground">Close</Text>
        </Button>
      </View>
      {st.loading ? (
        <Text class="text-xs text-muted-foreground">Reading the context…</Text>
      ) : st.card ? (
        <ContextCardBody card={st.card} />
      ) : (
        <Text testID="context-card-notice" class="text-xs text-muted-foreground">
          {st.notice ?? ""}
        </Text>
      )}
    </View>
  );
}

function NoticeCard(props: { text: () => string; testID: string }) {
  const open = signal(false);
  return (
    <View
      testID={props.testID}
      class="w-full max-w-3xl self-center rounded-lg border border-border bg-muted/60 px-3 py-2"
    >
      <Collapsible
        open={open()}
        reveal
        class="gap-2"
        content={
          <View class="border-t border-border/70 pt-2">
            <TextView markdown={props.text()} selectable class="text-xs text-muted-foreground" />
          </View>
        }
      >
        <View
          role="button"
          accessibilityLabel="Toggle system notice details"
          accessibilityState={{ expanded: open() }}
          onPress={() => open.update((v) => !v)}
          class="flex-row items-center justify-between gap-2 rounded bg-transparent py-0.5 hover:opacity-85 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <View class="flex-1 flex-row items-center gap-2">
            <Text class="text-xs font-semibold text-muted-foreground">ⓘ Notice</Text>
            <Text class="flex-1 line-clamp-1 text-xs text-muted-foreground">
              {firstLinePreview(props.text())}
            </Text>
          </View>
          <Text class="text-xs font-medium text-muted-foreground">
            {open() ? "Hide ▴" : "Details ▾"}
          </Text>
        </View>
      </Collapsible>
    </View>
  );
}

function ThinkingDisclosure(props: { text: () => string }) {
  const open = signal(false);
  return (
    <View class="rounded-lg border border-border/80 bg-muted/50 px-2.5 py-1.5">
      <Collapsible
        open={open()}
        reveal
        class="gap-1.5"
        content={
          <View class="border-t border-border/60 pt-1.5">
            <Text class="text-xs text-muted-foreground">{props.text()}</Text>
          </View>
        }
      >
        <View
          role="button"
          accessibilityLabel="Toggle assistant reasoning"
          accessibilityState={{ expanded: open() }}
          onPress={() => open.update((v) => !v)}
          class="flex-row items-center justify-between gap-2 rounded bg-transparent py-0.5 hover:opacity-85 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Text class="text-xs font-medium text-muted-foreground">
            {`${open() ? "▾" : "▸"} Reasoning (${props.text().length} chars)`}
          </Text>
          <Text class="text-xs text-muted-foreground">{open() ? "Hide" : "Show"}</Text>
        </View>
      </Collapsible>
    </View>
  );
}

function ToolCallCard(props: { tc: ToolCallRecord; persisted?: boolean }) {
  const expanded = signal(false);
  const { tc } = props;
  const label = tc.tool_name ? `${tc.tool_name}: ${tc.title}` : tc.title;
  const isDone = tc.status === "completed";
  const isFailed = tc.status === "failed";
  const icon = isDone ? "✓" : isFailed ? "✕" : "◌";
  const hasDetails =
    Boolean(tc.output?.trim()) ||
    Boolean(tc.diffs && tc.diffs.length > 0) ||
    tc.raw_input !== undefined;

  return (
    <View
      testID={props.persisted ? `persisted-tool-${tc.tool_call_id}` : `chat-tool-${tc.tool_call_id}`}
      class={
        isFailed
          ? "rounded-lg border border-destructive/40 bg-background/70 px-3 py-2 gap-1.5"
          : isDone
            ? "rounded-lg border border-ok/30 bg-background/70 px-3 py-2 gap-1.5"
            : "rounded-lg border border-border bg-card px-3.5 py-2.5 gap-1.5"
      }
    >
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="flex-1 flex-row items-center gap-2">
          <Text
            class={
              isFailed
                ? "text-xs font-semibold text-destructive"
                : isDone
                  ? "text-xs font-semibold text-ok"
                  : "text-xs font-semibold text-warn"
            }
          >
            {icon}
          </Text>
          <Text class="text-xs font-semibold text-foreground">{`Tool: ${label}`}</Text>
          <Text class="text-xs text-muted-foreground">{`(${tc.status})`}</Text>
          {typeof tc.exit_code === "number" ? (
            <Text
              class={
                tc.exit_code === 0
                  ? "text-xs text-ok"
                  : "text-xs font-semibold text-destructive"
              }
            >
              {`exit=${tc.exit_code}`}
            </Text>
          ) : null}
        </View>
        {hasDetails ? (
          <Button
            onPress={() => expanded.update((v) => !v)}
            class="min-h-6 justify-center rounded border border-border bg-card px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs text-muted-foreground">
              {expanded() ? "Hide output" : "Inspect"}
            </Text>
          </Button>
        ) : null}
      </View>

      {tc.progress_lines && tc.progress_lines.length > 0 ? (
        <View class="pl-4 gap-0.5">
          {tc.progress_lines.slice(-4).map((line) => (
            <Text class="text-xs text-muted-foreground">{line}</Text>
          ))}
        </View>
      ) : null}

      {expanded() ? (
        <View class="gap-2 border-t border-border/60 pt-1.5">
          {tc.output?.trim() ? (
            <TextView
              markdown={`\`\`\`text\n${tc.output}\n\`\`\``}
              selectable
              class="text-xs text-foreground"
            />
          ) : null}
          {(tc.diffs ?? []).map((d) => (
            <TextView
              markdown={`\`\`\`diff\n${formatFileDiffPatch(d)}\n\`\`\``}
              selectable
              class="text-xs text-foreground"
            />
          ))}
        </View>
      ) : !expanded() && !tc.progress_lines?.length && tc.output?.trim() ? (
        <Text class="line-clamp-2 pl-4 text-xs text-muted-foreground">{tc.output.trim()}</Text>
      ) : null}
    </View>
  );
}

const STARTER_PROMPTS = [
  "Summarize the structure of this workspace",
  "Review my current unstaged changes",
  "/btw What tools do you have available?",
];

export function ChatWorkspace(props: { store: AdeStore }) {
  const { store } = props;
  const draft = signal("");
  const composing = signal(false);
  const btwDraft = signal("");
  const btwComposing = signal(false);
  const attachOpen = signal(false);
  const attachPath = signal("");
  const attachError = signal<string | null>(null);
  const attachments = signal<PromptAttachment[]>([]);
  const fileSuggestions = signal<string[]>([]);
  const copiedMsgId = signal<string | null>(null);

  const snap = () => store.activeSnapshot();
  const status = () => snap()?.session_meta.status ?? "idle";
  const isBusy = () => status() === "busy";
  const committed = (): CommittedMessage[] => store.activeCommittedMessages();
  const inFlight = () => snap()?.in_flight_assistant ?? null;
  const activeToolCalls = (): ToolCallRecord[] => snap()?.active_tool_calls ?? [];
  const runningTools = () => snap()?.running_tools ?? [];
  const pendingApprovals = () => snap()?.pending_approvals ?? [];
  const pendingSteers = () => snap()?.pending_steers ?? [];

  const sessionHeading = () => {
    const cur = snap();
    if (!cur) return "Agent Chat";
    const firstUser = committed().find((m) => m.role === "user")?.text.trim();
    if (firstUser) {
      return firstUser.length > 52 ? `${firstUser.slice(0, 51)}…` : firstUser;
    }
    return `Session ${cur.session_meta.session_id.slice(0, 14)}`;
  };

  const slashSuggestions = () => {
    const text = draft();
    const m = /^\/([^\s]*)$/.exec(text.trimStart());
    if (!m) return [];
    const q = m[1].toLowerCase();
    const base = [
      ...(snap()?.session_meta.commands ?? []),
      { name: "compact", description: "Summarize older turns to free context space" },
      { name: "context", description: "Show the context, part by part (/context exact: the provider's count)" },
      { name: "btw", description: "Ask a read-only side question" },
    ];
    const seen = new Set<string>();
    return base
      .filter((c) => {
        const clean = c.name.replace(/^\//, "");
        if (seen.has(clean)) return false;
        seen.add(clean);
        return !q || clean.toLowerCase().includes(q);
      })
      .slice(0, 8);
  };

  const handleDraftChange = (val: string) => {
    draft.set(val);
    const atMatch = /(?:^|\s)@([^\s@]*)$/.exec(val);
    if (atMatch && store.connected()) {
      const q = atMatch[1];
      void store.listWorkspaceFiles(q, 10).then((items) => {
        fileSuggestions.set(items);
      });
    } else if (fileSuggestions().length > 0) {
      fileSuggestions.set([]);
    }
  };

  const agentCommand = (name: string) =>
    (snap()?.session_meta.commands ?? []).some((c) => c.name.replace(/^\//, "") === name);

  const applySlashCommand = (name: string) => {
    const clean = name.replace(/^\//, "");
    if (clean === "compact") {
      draft.set("");
      void store.compactActiveSession();
      return;
    }
    if (clean === "context" && !agentCommand("context")) {
      draft.set("");
      void store.showContext("local");
      return;
    }
    draft.set(`/${clean} `);
  };

  const applyFileSuggestion = (relPath: string) => {
    const next = draft().replace(/@([^\s@]*)$/, `@${relPath} `);
    draft.set(next);
    fileSuggestions.set([]);
  };

  const handleAttachImage = () => {
    attachError.set(null);
    const p = attachPath().trim();
    if (!p) return;
    try {
      const att = store.readImageAttachment(p);
      attachments.update((prev) => [...prev, att]);
      attachPath.set("");
      attachOpen.set(false);
    } catch (err) {
      attachError.set(err instanceof Error ? err.message : String(err));
    }
  };

  const handleComposerSubmit = (text: string) => {
    if (composing()) return;
    const trimmed = text.trim();
    const atts = attachments();
    if (!trimmed && atts.length === 0) return;
    draft.set("");
    attachments.set([]);
    attachError.set(null);
    fileSuggestions.set([]);
    void store.sendPromptOrSteer(trimmed, atts);
  };

  const handleBtwSubmit = (text: string) => {
    if (btwComposing()) return;
    const trimmed = text.trim();
    if (!trimmed) return;
    btwDraft.set("");
    void store.askBtw(trimmed);
  };

  const copyCode = async (msgId: string, code: string) => {
    const ok = await store.copyTextToClipboard(code);
    if (ok) {
      copiedMsgId.set(msgId);
    }
  };

  const contextMeterText = () => {
    const ctx = snap()?.session_meta.context_usage;
    if (ctx && ctx.size > 0) {
      const pct = Math.round((ctx.used / ctx.size) * 100);
      return `Context ${ctx.used.toLocaleString()}/${ctx.size.toLocaleString()} (${pct}%)`;
    }
    const u = snap()?.session_meta.last_usage;
    if (u && u.total_tokens > 0) {
      return `Last turn ${u.total_tokens.toLocaleString()} tok`;
    }
    return "Context: —";
  };

  return (
    <View class="flex-1 flex-row bg-background">
      {/* Main Conversation Column */}
      <View class="flex-1 flex-col">
        {/* Single Contextual Session Header */}
        <View class="border-b border-border bg-card px-5 py-2.5 gap-2">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="flex-1 gap-0.5">
              <View class="flex-row items-center gap-2">
                <Text
                  class={
                    isBusy()
                      ? "text-xs font-semibold text-primary"
                      : snap()
                        ? "text-xs text-ok"
                        : "text-xs text-muted-foreground"
                  }
                >
                  {isBusy() ? "●" : snap() ? "○" : "◌"}
                </Text>
                <Text
                  testID="chat-session-title"
                  role="header"
                  accessibilityLevel={1}
                  class="text-sm font-semibold text-foreground"
                >
                  {sessionHeading()}
                </Text>
                {snap()?.session_meta.last_stop_reason === "cancelled" && !isBusy() ? (
                  <View
                    testID="chat-cancelled-chip"
                    class="rounded-md border border-border bg-muted px-2 py-0.5"
                  >
                    <Text class="text-xs font-medium text-muted-foreground">Cancelled</Text>
                  </View>
                ) : null}
              </View>
              <Text testID="chat-session-status" class="pl-4 text-xs text-muted-foreground">
                {snap()
                  ? `status=${status()} | seq=${snap()!.snapshot_seq} | engine=${snap()!.session_meta.engine} | mode=${snap()!.session_meta.permission_mode}`
                  : "Connect to zycode-daemon or start a new session to begin."}
              </Text>
            </View>

            <View class="flex-row flex-wrap items-center gap-2">
              {snap() ? (
                <View
                  testID="chat-context-btn"
                  role="button"
                  accessibilityLabel="Show the context, part by part"
                  onPress={() => void store.showContext("local")}
                  class="rounded px-1 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <Text testID="chat-context-usage" class="text-xs text-muted-foreground">
                    {contextMeterText()}
                  </Text>
                </View>
              ) : null}
              {snap() && !isBusy() ? (
                <Button
                  testID="chat-compact-btn"
                  accessibilityLabel="Compact session context"
                  onPress={() => void store.compactActiveSession()}
                  class="min-h-8 justify-center rounded-lg border border-border bg-background px-2.5 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <Text class="text-xs font-medium text-foreground">Compact</Text>
                </Button>
              ) : null}
              {isBusy() ? (
                <Button
                  testID="chat-cancel-btn"
                  accessibilityLabel="Cancel active turn"
                  onPress={() => void store.cancelActiveTurn()}
                  class="min-h-8 justify-center rounded-lg bg-destructive px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <Text class="text-xs font-medium text-destructive-foreground">Cancel</Text>
                </Button>
              ) : null}
              <Button
                testID="btw-toggle-btn"
                selected={store.btwOpen()}
                accessibilityLabel="Toggle ephemeral side chat drawer"
                onPress={() => store.btwOpen.update((v) => !v)}
                class={
                  store.btwOpen()
                    ? "min-h-8 justify-center rounded-lg bg-secondary px-3 py-1.5 border border-primary/50 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <Text class="text-xs font-medium text-foreground">
                  {store.btwOpen() ? "Close /btw" : "/btw Side Chat"}
                </Text>
              </Button>
            </View>
          </View>

          {/* Session Model / Thinking / Permission Controls */}
          {snap() ? (
            <View class="flex-row flex-wrap items-center gap-3 pl-4">
              {snap()!.session_meta.models && snap()!.session_meta.models!.length > 0 ? (
                <View class="flex-row flex-wrap items-center gap-1">
                  <Text class="text-xs text-muted-foreground">Model:</Text>
                  {snap()!.session_meta.models!.map((m) => {
                    const active = snap()!.session_meta.model === m.id;
                    return (
                      <Button
                        testID={`chat-model-${m.id}`}
                        selected={active}
                        onPress={() => void store.setActiveModel(m.id)}
                        class={
                          active
                            ? "min-h-6 justify-center rounded bg-primary px-2 py-0.5"
                            : "min-h-6 justify-center rounded border border-border bg-background px-2 py-0.5 hover:bg-accent"
                        }
                      >
                        <Text
                          class={
                            active
                              ? "text-xs font-medium text-primary-foreground"
                              : "text-xs text-foreground"
                          }
                        >
                          {m.name || m.id}
                        </Text>
                      </Button>
                    );
                  })}
                </View>
              ) : null}

              {snap()!.session_meta.thinking_levels &&
              snap()!.session_meta.thinking_levels!.length > 0 ? (
                <View class="flex-row flex-wrap items-center gap-1">
                  <Text class="text-xs text-muted-foreground">Think:</Text>
                  {snap()!.session_meta.thinking_levels!.map((lvl) => {
                    const active = snap()!.session_meta.thinking_level === lvl;
                    return (
                      <Button
                        testID={`chat-think-${lvl}`}
                        selected={active}
                        onPress={() => void store.setActiveThinkingLevel(lvl)}
                        class={
                          active
                            ? "min-h-6 justify-center rounded bg-secondary px-2 py-0.5 border border-primary/50"
                            : "min-h-6 justify-center rounded border border-border bg-background px-2 py-0.5 hover:bg-accent"
                        }
                      >
                        <Text class="text-xs text-foreground">{lvl}</Text>
                      </Button>
                    );
                  })}
                </View>
              ) : null}
            </View>
          ) : null}
        </View>

        {/* Detailed usage card (`/context`, ACP X13) of the active session */}
        {store.contextCard() && store.contextCard()!.sessionId === store.activeSessionId() ? (
          <ContextCardPanel state={store.contextCard()!} onClose={() => store.closeContextCard()} />
        ) : null}

        {/* Protocol Version Mismatch Force-Drain Banner */}
        {store.protocolMismatch() ? (
          <View
            testID="chat-protocol-mismatch-banner"
            role="alert"
            class="flex-row flex-wrap items-center justify-between gap-2 border-b border-warn/50 bg-card px-5 py-2"
          >
            <Text class="flex-1 text-xs font-medium text-warn">
              {`⚠ Daemon protocol mismatch: ${store.protocolMismatch()}`}
            </Text>
            <Button
              testID="chat-force-drain-reconnect-btn"
              onPress={() => void store.forceDrainAndReconnect()}
              class="min-h-7 justify-center rounded-md bg-destructive px-3 py-1 hover:opacity-90"
            >
              <Text class="text-xs font-medium text-destructive-foreground">
                Force Drain & Restart Daemon
              </Text>
            </Button>
          </View>
        ) : null}

        {/* First-run setup & legacy ~/.pi-python migration strip */}
        <OnboardingBanner store={store} />

        {/* Visible session/engine error banner */}
        {store.sessionError() ? (
          <View
            testID="chat-session-error"
            role="alert"
            accessibilityLiveRegion="assertive"
            class="flex-row items-center justify-between gap-3 border-b border-destructive/30 bg-card px-5 py-2"
          >
            <Text class="flex-1 text-xs font-medium text-destructive">
              {`⚠ ${store.sessionError()}`}
            </Text>
            <Button
              accessibilityLabel="Dismiss session error"
              onPress={() => store.sessionError.set(null)}
              class="min-h-7 justify-center rounded-md border border-border bg-background px-2.5 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs text-foreground">Dismiss</Text>
            </Button>
          </View>
        ) : null}

        {/* Inline HITL Approval Banner for active session */}
        {pendingApprovals().length > 0 ? (
          <View
            testID="chat-approval-banner"
            role="alert"
            accessibilityLiveRegion="assertive"
            class="border-b border-primary/40 bg-card px-5 py-2.5 gap-2"
          >
            {(() => {
              const ap = pendingApprovals()[0];
              const isTrust = isProjectTrustApproval(ap);
              return (
                <View class="w-full max-w-3xl self-center gap-2">
                  <Text class="text-xs font-semibold text-foreground">
                    {`⚠ Pending Approval (${pendingApprovals().length}): ${ap.tool_name} — ${ap.summary}`}
                  </Text>
                  <View class="flex-row flex-wrap gap-2">
                    {isTrust ? (
                      <Button
                        testID="chat-trust-remember-btn"
                        onPress={() =>
                          void store.respondApproval(
                            ap.session_id,
                            ap.request_id,
                            ap.tool_name,
                            "allow_always",
                          )
                        }
                        class="min-h-7 justify-center rounded-md bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <Text class="text-xs font-medium text-primary-foreground">
                          Trust and remember
                        </Text>
                      </Button>
                    ) : (
                      <Button
                        testID="chat-quick-allow-btn"
                        onPress={() =>
                          void store.respondApproval(
                            ap.session_id,
                            ap.request_id,
                            ap.tool_name,
                            "allow_once",
                          )
                        }
                        class="min-h-7 justify-center rounded-md bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <Text class="text-xs font-medium text-primary-foreground">Allow Once</Text>
                      </Button>
                    )}
                    <Button
                      testID="chat-quick-reject-btn"
                      onPress={() =>
                        void store.respondApproval(
                          ap.session_id,
                          ap.request_id,
                          ap.tool_name,
                          "reject",
                        )
                      }
                      class="min-h-7 justify-center rounded-md bg-destructive px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <Text class="text-xs font-medium text-destructive-foreground">
                        {isTrust ? "Don't trust" : "Reject"}
                      </Text>
                    </Button>
                    <Button
                      testID="chat-open-approvals-btn"
                      onPress={() => store.activeTab.set("approvals")}
                      class="min-h-7 justify-center rounded-md border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <Text class="text-xs font-medium text-foreground">Inspect Payload</Text>
                    </Button>
                  </View>
                </View>
              );
            })()}
          </View>
        ) : null}

        {/* Virtualized Message Timeline */}
        <List<CommittedMessage>
          testID="chat-timeline"
          each={committed()}
          keyExtractor={(m) => m.id}
          initialScrollAtEnd
          class="flex-1 bg-background"
          contentClass="px-5 py-5 gap-3.5"
          header={
            store.activeHasMoreHistory() ? (
              <View class="w-full max-w-3xl self-center pb-2 items-center">
                <Button
                  testID="chat-load-earlier-btn"
                  busy={store.loadingEarlier()}
                  onPress={() => void store.loadEarlierHistory(100)}
                  class="min-h-8 justify-center rounded-lg border border-border bg-card px-4 py-1.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <Text class="text-xs font-medium text-foreground">
                    {store.loadingEarlier() ? "Loading history..." : "Load earlier messages"}
                  </Text>
                </Button>
              </View>
            ) : undefined
          }
          empty={
            <View class="w-full max-w-xl self-center my-8 rounded-xl border border-border bg-card p-6 gap-4">
              <View class="gap-1.5">
                <View class="flex-row items-center gap-2">
                  <View class="h-2.5 w-2.5 rounded-full bg-primary" />
                  <Text class="text-base font-semibold text-foreground">
                    Ready to build with zycode.
                  </Text>
                </View>
                <Text class="text-xs text-muted-foreground">
                  Send a message below. Use / for commands, @ for workspace files, or /btw for a read-only side question.
                </Text>
              </View>

              <View class="gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">Try asking</Text>
                <View class="flex-row flex-wrap gap-2">
                  {STARTER_PROMPTS.map((sample) => (
                    <Button
                      onPress={() => handleDraftChange(sample)}
                      class="rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <Text class="text-xs text-foreground">{sample}</Text>
                    </Button>
                  ))}
                </View>
              </View>
            </View>
          }
          footer={
            <View class="w-full max-w-3xl self-center gap-3 pt-1">
              {/* Live in-flight streaming assistant output */}
              {inFlight() ? (
                <View
                  testID="chat-inflight-card"
                  class="rounded-xl border border-primary/60 bg-card px-4 py-3.5 gap-2"
                >
                  <View class="flex-row items-center gap-2">
                    <Text class="text-xs font-semibold text-primary">●</Text>
                    <Text class="text-xs font-semibold text-foreground">zycode</Text>
                    <Text class="text-xs text-muted-foreground">Streaming…</Text>
                  </View>
                  {inFlight()!.thinking ? (
                    <View class="rounded-lg border border-border/70 bg-muted/50 px-2.5 py-2">
                      <Text class="text-xs text-muted-foreground">
                        {`Reasoning: ${inFlight()!.thinking}`}
                      </Text>
                    </View>
                  ) : null}
                  <TextView
                    markdown={inFlight()!.text || "..."}
                    selectable
                    options={{ streaming: true }}
                    streamingCaret={<View class="ml-1 h-4 w-2 rounded-sm bg-primary" />}
                    class="text-sm text-foreground"
                  />
                </View>
              ) : null}

              {/* Live tool executions (U2: immediate running -> completed transition mid-turn) */}
              {activeToolCalls().length > 0
                ? activeToolCalls().map((tc) => <ToolCallCard tc={tc} />)
                : runningTools().map((tool) => (
                    <View
                      testID={`chat-tool-${tool.tool_call_id}`}
                      class="rounded-lg border border-border bg-card px-3.5 py-2.5 gap-1.5"
                    >
                      <View class="flex-row items-center gap-2">
                        <Text class="text-xs font-semibold text-warn">◌</Text>
                        <Text class="text-xs font-semibold text-foreground">
                          {`Tool: ${tool.name}`}
                        </Text>
                        <Text class="text-xs text-muted-foreground">{`(${tool.status})`}</Text>
                      </View>
                      {tool.output_tail ? (
                        <Text class="text-xs text-muted-foreground">{tool.output_tail}</Text>
                      ) : null}
                    </View>
                  ))}

              {/* Active Mid-Turn Steer Queue */}
              {pendingSteers().length > 0 ? (
                <View
                  testID="chat-steer-queue"
                  class="rounded-lg border border-primary/40 bg-card px-3.5 py-2.5 gap-1"
                >
                  <Text class="text-xs font-semibold text-primary">
                    {`Queued Steers (${pendingSteers().length})`}
                  </Text>
                  {pendingSteers().map((st) => (
                    <Text class="text-xs text-muted-foreground">
                      {`• ${st.preview} (${st.steer_id})`}
                    </Text>
                  ))}
                </View>
              ) : null}
            </View>
          }
        >
          {(item) => {
            const firstCode = () => extractFirstFencedCode(item().text);
            return (
              <View class="w-full">
                {item().role === "system" ? (
                  <NoticeCard testID={`chat-msg-${item().id}`} text={() => item().text} />
                ) : (
                  <View
                    testID={`chat-msg-${item().id}`}
                    class={
                      item().role === "user"
                        ? "w-full max-w-3xl self-center rounded-xl border border-border bg-secondary/80 px-4 py-3 gap-1.5"
                        : "w-full max-w-3xl self-center rounded-xl border border-border bg-card px-4 py-3.5 gap-2"
                    }
                  >
                    <View class="flex-row items-center justify-between gap-2">
                      <View class="flex-row items-center gap-1.5">
                        {item().role === "assistant" ? (
                          <View class="h-2 w-2 rounded-full bg-primary" />
                        ) : null}
                        <Text class="text-xs font-semibold text-muted-foreground">
                          {item().role === "user" ? "You" : "zycode"}
                        </Text>
                        {item().steered ? (
                          <View class="rounded bg-primary/15 px-1.5 py-0.5">
                            <Text class="text-xs font-medium text-primary">Steered</Text>
                          </View>
                        ) : null}
                      </View>
                      {item().role === "assistant" && firstCode() ? (
                        <Button
                          testID={`chat-copy-code-${item().id}`}
                          onPress={() => void copyCode(item().id, firstCode()!)}
                          class="min-h-6 justify-center rounded border border-border bg-background px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                        >
                          <Text class="text-xs text-muted-foreground">
                            {copiedMsgId() === item().id ? "✓ Copied code" : "Copy code"}
                          </Text>
                        </Button>
                      ) : null}
                    </View>
                    {item().thinking ? (
                      <ThinkingDisclosure text={() => item().thinking ?? ""} />
                    ) : null}
                    {(item().attachments ?? []).length > 0 ? (
                      <View
                        testID={`chat-msg-attachments-${item().id}`}
                        class="flex-row flex-wrap gap-1.5"
                      >
                        {(item().attachments ?? []).map((att) => {
                          const kb =
                            typeof att.size_bytes === "number" && att.size_bytes > 0
                              ? ` (${Math.max(1, Math.round(att.size_bytes / 1024))} KB)`
                              : "";
                          return (
                            <View class="flex-row items-center rounded-md border border-border bg-background/80 px-2 py-0.5">
                              <Text class="text-xs text-muted-foreground">
                                {`🖼 ${att.name ?? att.mime_type}${kb}`}
                              </Text>
                            </View>
                          );
                        })}
                      </View>
                    ) : null}
                    {(item().tool_calls ?? []).map((tc) => (
                      <ToolCallCard tc={tc} persisted />
                    ))}
                    <TextView markdown={item().text} selectable class="text-sm text-foreground" />
                  </View>
                )}
              </View>
            );
          }}
        </List>

        {/* Elevated IME-Safe Composer Card */}
        <View class="border-t border-border bg-background px-5 py-3 gap-2">
          {/* Slash Command Autocomplete Palette */}
          {slashSuggestions().length > 0 ? (
            <View
              testID="chat-slash-palette"
              class="w-full max-w-3xl self-center rounded-lg border border-border bg-card p-2 gap-1"
            >
              <Text class="px-1 text-xs font-semibold text-muted-foreground">
                Slash Commands
              </Text>
              <View class="flex-row flex-wrap gap-1.5">
                {slashSuggestions().map((cmd) => (
                  <Button
                    testID={`chat-slash-item-${cmd.name}`}
                    onPress={() => applySlashCommand(cmd.name)}
                    class="min-h-7 justify-center rounded-md border border-border bg-background px-2.5 py-1 hover:bg-accent"
                  >
                    <Text class="text-xs text-foreground">
                      {`/${cmd.name}${cmd.description ? ` — ${cmd.description}` : ""}`}
                    </Text>
                  </Button>
                ))}
              </View>
            </View>
          ) : null}

          {/* @file Path Autocomplete Palette */}
          {fileSuggestions().length > 0 ? (
            <View
              testID="chat-file-palette"
              class="w-full max-w-3xl self-center rounded-lg border border-border bg-card p-2 gap-1"
            >
              <Text class="px-1 text-xs font-semibold text-muted-foreground">
                Workspace Files
              </Text>
              <View class="flex-row flex-wrap gap-1.5">
                {fileSuggestions().map((f) => (
                  <Button
                    testID={`chat-file-item-${f}`}
                    onPress={() => applyFileSuggestion(f)}
                    class="min-h-7 justify-center rounded-md border border-border bg-background px-2.5 py-1 hover:bg-accent"
                  >
                    <Text class="text-xs text-foreground">{`@${f}`}</Text>
                  </Button>
                ))}
              </View>
            </View>
          ) : null}

          <View class="w-full max-w-3xl self-center rounded-xl border border-input bg-card p-2.5 gap-2 focus-within:border-ring">
            {/* Attached Images Strip */}
            {attachments().length > 0 ? (
              <View class="flex-row flex-wrap gap-1.5">
                {attachments().map((att, idx) => (
                  <View
                    testID={`chat-attach-chip-${idx}`}
                    class="flex-row items-center gap-1.5 rounded-md border border-border bg-background px-2 py-1"
                  >
                    <Text class="text-xs text-foreground">
                      {`🖼 ${att.name ?? att.mime_type}`}
                    </Text>
                    <Button
                      onPress={() =>
                        attachments.update((prev) => prev.filter((_, i) => i !== idx))
                      }
                      class="px-1"
                    >
                      <Text class="text-xs text-muted-foreground">×</Text>
                    </Button>
                  </View>
                ))}
              </View>
            ) : null}

            {/* Inline Image Path Attachment Picker */}
            {attachOpen() ? (
              <View class="flex-row flex-wrap items-center gap-2 rounded-lg border border-border bg-background p-2">
                <Input
                  testID="chat-attach-path-input"
                  accessibilityLabel="Image file path"
                  value={attachPath()}
                  placeholder="/path/to/image.png"
                  onChange={({ value }) => attachPath.set(value)}
                  onSubmit={() => handleAttachImage()}
                  class="flex-1 rounded border border-input bg-card px-2 py-1 text-xs text-foreground"
                />
                <Button
                  testID="chat-attach-add-btn"
                  onPress={handleAttachImage}
                  class="min-h-7 justify-center rounded bg-primary px-2.5 py-1"
                >
                  <Text class="text-xs font-medium text-primary-foreground">Attach</Text>
                </Button>
              </View>
            ) : null}

            {attachError() ? (
              <Text testID="chat-attach-error" class="w-full text-xs text-destructive">
                {`⚠ ${attachError()}`}
              </Text>
            ) : null}

            <Input
              testID="chat-composer"
              accessibilityLabel="Message composer"
              multiline
              submitBehavior="submit"
              value={draft()}
              placeholder={
                store.creatingSession()
                  ? "Starting agent session..."
                  : isBusy()
                    ? "Agent is working — type to steer the current turn..."
                    : "Message zycode... (/ for commands, @ for files, /btw for side chat)"
              }
              onChange={({ value }) => handleDraftChange(value)}
              onCompositionChange={({ composing: c }) => composing.set(c)}
              onSubmit={({ text }) => handleComposerSubmit(text)}
              class="h-20 rounded-lg bg-transparent px-2 py-1.5 text-sm text-foreground"
            />
            <View class="flex-row items-center justify-between gap-2 border-t border-border/60 pt-2">
              <View class="flex-row items-center gap-1.5">
                <Button
                  testID="chat-attach-toggle-btn"
                  onPress={() => {
                    void store.pickImageAttachments().then((res) => {
                      if (!res.available) {
                        attachOpen.update((v) => !v);
                        return;
                      }
                      if (res.attachments.length > 0) {
                        attachments.update((prev) => [...prev, ...res.attachments]);
                      }
                      if (res.errors.length > 0) {
                        attachError.set(res.errors.join("; "));
                      } else if (res.attachments.length > 0) {
                        attachError.set(null);
                      }
                    });
                  }}
                  class="min-h-7 justify-center rounded border border-border bg-background px-2.5 py-1 hover:bg-accent"
                >
                  <Text class="text-xs text-foreground">+ Image</Text>
                </Button>
                <Button
                  testID="chat-attach-path-toggle-btn"
                  accessibilityLabel="Toggle manual image path input"
                  onPress={() => attachOpen.update((v) => !v)}
                  class="min-h-7 justify-center rounded border border-border bg-background px-2 py-1 hover:bg-accent"
                >
                  <Text class="text-xs text-muted-foreground">Path</Text>
                </Button>
              </View>
              <Text testID="chat-composer-hint" class="flex-1 text-xs text-muted-foreground">
                {store.creatingSession()
                  ? "Starting agent session..."
                  : (store.lastSteerStatus() ??
                    (isBusy()
                      ? "Turn active · Enter queues a mid-turn steer without cancelling."
                      : "Enter to send · Shift+Enter for newline · /btw for side Q&A"))}
              </Text>
              <Button
                testID="chat-send-btn"
                busy={store.creatingSession()}
                accessibilityLabel={isBusy() ? "Send mid-turn steer" : "Send message"}
                onPress={() => handleComposerSubmit(draft())}
                class="min-h-8 justify-center rounded-lg bg-primary px-4 py-1.5 hover:opacity-90 active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text class="text-xs font-semibold text-primary-foreground">
                  {store.creatingSession() ? "Starting..." : isBusy() ? "Steer" : "Send"}
                </Text>
              </Button>
            </View>
          </View>
        </View>
      </View>

      {/* Ephemeral /btw Side Drawer */}
      {store.btwOpen() ? (
        <View testID="btw-drawer" class="w-80 border-l border-border bg-sidebar flex-col">
          <View class="flex-row items-center justify-between border-b border-sidebar-border px-3.5 py-2.5">
            <View class="gap-0.5">
              <Text class="text-sm font-semibold text-sidebar-foreground">Side Chat (/btw)</Text>
              <Text class="text-xs text-muted-foreground">
                Ephemeral · never alters main history
              </Text>
            </View>
            <Button
              testID="btw-close-btn"
              accessibilityLabel="Close side chat drawer"
              onPress={() => {
                btwComposing.set(false);
                store.btwComposing.set(false);
                store.btwOpen.set(false);
              }}
              class="min-h-7 justify-center rounded-md border border-sidebar-border bg-card px-2.5 py-1 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs text-foreground">Close</Text>
            </Button>
          </View>

          <Scroll testID="btw-turns" class="flex-1" contentClass="p-3 gap-2.5">
            {store.btwTurns().length === 0 ? (
              <View class="rounded-lg border border-sidebar-border bg-card p-3">
                <Text class="text-xs text-muted-foreground">
                  Ask a quick side question against the current conversation snapshot without interrupting the main turn.
                </Text>
              </View>
            ) : (
              store.btwTurns().map((turn) => (
                <View
                  testID={`btw-turn-${turn.id}`}
                  class="rounded-lg border border-sidebar-border bg-card p-3 gap-1.5"
                >
                  <Text class="text-xs font-semibold text-foreground">{`Q: ${turn.question}`}</Text>
                  <TextView
                    markdown={turn.answer || (turn.status === "streaming" ? "Thinking..." : "")}
                    selectable
                    options={{ streaming: turn.status === "streaming" }}
                    class="text-xs text-foreground"
                  />
                  {turn.error ? (
                    <Text class="text-xs text-destructive">{`⚠ ${turn.error}`}</Text>
                  ) : null}
                </View>
              ))
            )}
          </Scroll>

          <View class="border-t border-sidebar-border p-3 gap-2">
            <Input
              testID="btw-input"
              accessibilityLabel="Side chat question"
              value={btwDraft()}
              placeholder="Ask a /btw side question..."
              onChange={({ value }) => btwDraft.set(value)}
              onCompositionChange={({ composing: c }) => {
                btwComposing.set(c);
                store.btwComposing.set(c);
              }}
              onSubmit={({ text }) => handleBtwSubmit(text)}
              class="rounded-lg border border-input bg-card px-2.5 py-2 text-xs text-foreground focus:border-ring"
            />
            <View class="flex-row gap-2">
              <Button
                testID="btw-send-btn"
                busy={store.btwBusy()}
                onPress={() => handleBtwSubmit(btwDraft())}
                class="flex-1 min-h-8 items-center justify-center rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text class="text-xs font-semibold text-primary-foreground">
                  {store.btwBusy() ? "Asking..." : "Ask /btw"}
                </Text>
              </Button>
              {store.btwBusy() ? (
                <Button
                  testID="btw-cancel-btn"
                  onPress={() => void store.cancelBtw()}
                  class="min-h-8 items-center justify-center rounded-lg bg-destructive px-3 py-1.5 hover:opacity-90"
                >
                  <Text class="text-xs font-semibold text-destructive-foreground">Cancel</Text>
                </Button>
              ) : null}
            </View>
          </View>
        </View>
      ) : null}
    </View>
  );
}
