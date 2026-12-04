import { List, Scroll, signal, Text, View } from "nsh";
import { Button, Collapsible, Input, TextView } from "nsh/base";
import { OnboardingBanner } from "./SetupWizard";
import type { AdeStore } from "./store";
import type { CommittedMessage } from "./types";

function firstLinePreview(markdown: string, maxLen = 78): string {
  const first = markdown
    .split(/\r?\n/)
    .map((line) => line.replace(/^[#>*\-\s`]+/, "").trim())
    .find((line) => line.length > 0);
  if (!first) return "System notice";
  return first.length > maxLen ? `${first.slice(0, maxLen - 1)}…` : first;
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

  const snap = () => store.activeSnapshot();
  const status = () => snap()?.session_meta.status ?? "idle";
  const isBusy = () => status() === "busy";
  const committed = (): CommittedMessage[] => snap()?.committed_messages ?? [];
  const inFlight = () => snap()?.in_flight_assistant ?? null;
  const runningTools = () => snap()?.running_tools ?? [];
  const pendingApprovals = () => snap()?.pending_approvals ?? [];
  const pendingSteers = () => snap()?.pending_steers ?? [];

  const sessionHeading = () => {
    const cur = snap();
    if (!cur) return "Agent Chat";
    const firstUser = cur.committed_messages.find((m) => m.role === "user")?.text.trim();
    if (firstUser) {
      return firstUser.length > 52 ? `${firstUser.slice(0, 51)}…` : firstUser;
    }
    return `Session ${cur.session_meta.session_id.slice(0, 14)}`;
  };

  const handleComposerSubmit = (text: string) => {
    if (composing()) return;
    const trimmed = text.trim();
    if (!trimmed) return;
    draft.set("");
    void store.sendPromptOrSteer(trimmed);
  };

  const handleBtwSubmit = (text: string) => {
    if (btwComposing()) return;
    const trimmed = text.trim();
    if (!trimmed) return;
    btwDraft.set("");
    void store.askBtw(trimmed);
  };

  return (
    <View class="flex-1 flex-row bg-background">
      {/* Main Conversation Column */}
      <View class="flex-1 flex-col">
        {/* Single Contextual Session Header */}
        <View class="flex-row flex-wrap items-center justify-between gap-2 border-b border-border bg-card px-5 py-2.5">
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
            </View>
            <Text testID="chat-session-status" class="pl-4 text-xs text-muted-foreground">
              {snap()
                ? `status=${status()} | seq=${snap()!.snapshot_seq} | engine=${snap()!.session_meta.engine} | mode=${snap()!.session_meta.permission_mode}`
                : "Connect to zycode-daemon or start a new session to begin."}
            </Text>
          </View>

          <View class="flex-row items-center gap-2">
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
            <View class="w-full max-w-3xl self-center gap-2">
              <Text class="text-xs font-semibold text-foreground">
                {`⚠ Pending Approval (${pendingApprovals().length}): ${pendingApprovals()[0].tool_name} — ${pendingApprovals()[0].summary}`}
              </Text>
              <View class="flex-row flex-wrap gap-2">
                <Button
                  testID="chat-quick-allow-btn"
                  onPress={() => {
                    const ap = pendingApprovals()[0];
                    if (ap) {
                      void store.respondApproval(
                        ap.session_id,
                        ap.request_id,
                        ap.tool_name,
                        "allow_once",
                      );
                    }
                  }}
                  class="min-h-7 justify-center rounded-md bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <Text class="text-xs font-medium text-primary-foreground">Allow Once</Text>
                </Button>
                <Button
                  testID="chat-quick-reject-btn"
                  onPress={() => {
                    const ap = pendingApprovals()[0];
                    if (ap) {
                      void store.respondApproval(
                        ap.session_id,
                        ap.request_id,
                        ap.tool_name,
                        "reject",
                      );
                    }
                  }}
                  class="min-h-7 justify-center rounded-md bg-destructive px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <Text class="text-xs font-medium text-destructive-foreground">Reject</Text>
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
          </View>
        ) : null}

        {/* Virtualized Message Timeline (comfortable reading measure) */}
        <List<CommittedMessage>
          testID="chat-timeline"
          each={committed()}
          keyExtractor={(m) => m.id}
          initialScrollAtEnd
          class="flex-1 bg-background"
          contentClass="px-5 py-5 gap-3.5"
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
                  Send a message below. While the agent is working, sending again steers the active turn; prefix with /btw for a read-only side question.
                </Text>
              </View>

              <View class="gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">Try asking</Text>
                <View class="flex-row flex-wrap gap-2">
                  {STARTER_PROMPTS.map((sample) => (
                    <Button
                      onPress={() => draft.set(sample)}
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

              {/* Live running tool executions */}
              {runningTools().map((tool) => (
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
          {(item) =>
            item().role === "system" ? (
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
                <View class="flex-row items-center gap-1.5">
                  {item().role === "assistant" ? (
                    <View class="h-2 w-2 rounded-full bg-primary" />
                  ) : null}
                  <Text class="text-xs font-semibold text-muted-foreground">
                    {item().role === "user" ? "You" : "zycode"}
                  </Text>
                </View>
                {item().thinking ? (
                  <ThinkingDisclosure text={() => item().thinking ?? ""} />
                ) : null}
                <TextView markdown={item().text} selectable class="text-sm text-foreground" />
              </View>
            )
          }
        </List>

        {/* Elevated IME-Safe Composer Card */}
        <View class="border-t border-border bg-background px-5 py-3">
          <View class="w-full max-w-3xl self-center rounded-xl border border-input bg-card p-2.5 gap-2 focus-within:border-ring">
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
                    : "Message zycode... (or '/btw <question>' for side chat)"
              }
              onChange={({ value }) => draft.set(value)}
              onCompositionChange={({ composing: c }) => composing.set(c)}
              onSubmit={({ text }) => handleComposerSubmit(text)}
              class="h-20 rounded-lg bg-transparent px-2 py-1.5 text-sm text-foreground"
            />
            <View class="flex-row items-center justify-between gap-2 border-t border-border/60 pt-2">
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
        <View
          testID="btw-drawer"
          class="w-80 border-l border-border bg-sidebar flex-col"
        >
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
              onPress={() => store.btwOpen.set(false)}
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
              onCompositionChange={({ composing: c }) => btwComposing.set(c)}
              onSubmit={({ text }) => handleBtwSubmit(text)}
              class="rounded-lg border border-input bg-card px-2.5 py-2 text-xs text-foreground focus:border-ring"
            />
            <Button
              testID="btw-send-btn"
              busy={store.btwBusy()}
              onPress={() => handleBtwSubmit(btwDraft())}
              class="min-h-8 items-center justify-center rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-semibold text-primary-foreground">
                {store.btwBusy() ? "Asking..." : "Ask /btw"}
              </Text>
            </Button>
          </View>
        </View>
      ) : null}
    </View>
  );
}
