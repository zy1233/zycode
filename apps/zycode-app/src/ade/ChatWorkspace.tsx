import { List, Scroll, signal, Text, View } from "nsh";
import { Button, Input, TextView } from "nsh/base";
import { OnboardingBanner } from "./SetupWizard";
import type { AdeStore } from "./store";
import type { CommittedMessage } from "./types";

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
        {/* Session Status & Controls Bar */}
        <View class="flex-row flex-wrap items-center justify-between gap-2 border-b border-border bg-card px-4 py-2.5">
          <View class="gap-0.5">
            <Text testID="chat-session-title" class="text-sm font-semibold text-foreground">
              {snap()
                ? `Session ${snap()!.session_meta.session_id.slice(0, 18)}`
                : "No Active Session"}
            </Text>
            <Text testID="chat-session-status" class="text-xs text-muted-foreground">
              {snap()
                ? `status=${status()} | seq=${snap()!.snapshot_seq} | engine=${snap()!.session_meta.engine} | mode=${snap()!.session_meta.permission_mode}`
                : "Connect to zycode-daemon and create a session to begin."}
            </Text>
          </View>

          <View class="flex-row items-center gap-2">
            {isBusy() ? (
              <Button
                testID="chat-cancel-btn"
                onPress={() => void store.cancelActiveTurn()}
                class="rounded-md bg-destructive px-2.5 py-1.5"
              >
                <Text class="text-xs font-medium text-white">Cancel</Text>
              </Button>
            ) : null}
            <Button
              testID="btw-toggle-btn"
              onPress={() => store.btwOpen.update((v) => !v)}
              class={
                store.btwOpen()
                  ? "rounded-md bg-primary px-2.5 py-1.5"
                  : "rounded-md border border-border bg-background px-2.5 py-1.5"
              }
            >
              <Text
                class={
                  store.btwOpen()
                    ? "text-xs font-medium text-primary-foreground"
                    : "text-xs text-foreground"
                }
              >
                {store.btwOpen() ? "Close /btw" : "/btw Side Chat"}
              </Text>
            </Button>
          </View>
        </View>

        {/* First-run setup & legacy ~/.pi-python migration banner */}
        <OnboardingBanner store={store} />

        {/* Visible session/engine error banner */}
        {store.sessionError() ? (
          <View
            testID="chat-session-error"
            class="flex-row items-center justify-between gap-2 border-b border-border bg-card px-4 py-2"
          >
            <Text class="flex-1 text-xs text-destructive">{store.sessionError()}</Text>
            <Button
              onPress={() => store.sessionError.set(null)}
              class="rounded border border-border px-2 py-0.5"
            >
              <Text class="text-xs text-foreground">Dismiss</Text>
            </Button>
          </View>
        ) : null}

        {/* Inline HITL Approval Banner for active session */}
        {pendingApprovals().length > 0 ? (
          <View
            testID="chat-approval-banner"
            class="border-b border-border bg-card px-4 py-2.5 gap-2"
          >
            <Text class="text-xs font-semibold text-foreground">
              {`Pending Approval (${pendingApprovals().length}): ${pendingApprovals()[0].tool_name} — ${pendingApprovals()[0].summary}`}
            </Text>
            <View class="flex-row gap-2">
              <Button
                testID="chat-quick-allow-btn"
                onPress={() => {
                  const ap = pendingApprovals()[0];
                  if (ap) {
                    void store.respondApproval(ap.session_id, ap.request_id, ap.tool_name, "allow_once");
                  }
                }}
                class="rounded bg-primary px-2.5 py-1"
              >
                <Text class="text-xs text-primary-foreground">Allow Once</Text>
              </Button>
              <Button
                testID="chat-quick-reject-btn"
                onPress={() => {
                  const ap = pendingApprovals()[0];
                  if (ap) {
                    void store.respondApproval(ap.session_id, ap.request_id, ap.tool_name, "reject");
                  }
                }}
                class="rounded bg-destructive px-2.5 py-1"
              >
                <Text class="text-xs text-white">Reject</Text>
              </Button>
              <Button
                testID="chat-open-approvals-btn"
                onPress={() => store.activeTab.set("approvals")}
                class="rounded border border-border bg-background px-2.5 py-1"
              >
                <Text class="text-xs text-foreground">Inspect Payload</Text>
              </Button>
            </View>
          </View>
        ) : null}

        {/* Virtualized Message Timeline */}
        <List<CommittedMessage>
          testID="chat-timeline"
          each={committed()}
          keyExtractor={(m) => m.id}
          initialScrollAtEnd
          class="flex-1 bg-background"
          contentClass="p-4 gap-3"
          empty={
            <View class="p-6 gap-2">
              <Text class="text-sm font-medium text-foreground">
                Ready for multi-workspace agent coding.
              </Text>
              <Text class="text-xs text-muted-foreground">
                Send a prompt below. While busy, typing queues X9 mid-turn steer. Prefix with /btw for ephemeral side questions that never touch main history.
              </Text>
            </View>
          }
          footer={
            <View class="gap-2 pt-2">
              {/* Live in-flight streaming assistant output */}
              {inFlight() ? (
                <View
                  testID="chat-inflight-card"
                  class="rounded-md border border-primary bg-card p-3 gap-2"
                >
                  <Text class="text-xs font-semibold text-primary">Assistant (streaming)</Text>
                  {inFlight()!.thinking ? (
                    <Text class="text-xs text-muted-foreground">
                      {`Thinking: ${inFlight()!.thinking}`}
                    </Text>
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
                  class="rounded-md border border-border bg-card p-2.5 gap-1"
                >
                  <Text class="text-xs font-semibold text-foreground">
                    {`Tool: ${tool.name} (${tool.status})`}
                  </Text>
                  {tool.output_tail ? (
                    <Text class="text-xs text-muted-foreground">{tool.output_tail}</Text>
                  ) : null}
                </View>
              ))}

              {/* Active X9 Steer Queue */}
              {pendingSteers().length > 0 ? (
                <View
                  testID="chat-steer-queue"
                  class="rounded-md border border-border bg-card p-2.5 gap-1"
                >
                  <Text class="text-xs font-semibold text-foreground">
                    {`Queued Steers (X9: ${pendingSteers().length})`}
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
          {(item) => (
            <View
              testID={`chat-msg-${item().id}`}
              class={
                item().role === "user"
                  ? "rounded-md border border-border bg-secondary p-3 gap-1"
                  : item().role === "system"
                    ? "rounded-md border border-border bg-background p-2.5 gap-1"
                    : "rounded-md border border-border bg-card p-3 gap-1"
              }
            >
              <Text class="text-xs font-semibold text-muted-foreground">
                {item().role === "user"
                  ? "You"
                  : item().role === "system"
                    ? "Notice"
                    : "zycode"}
              </Text>
              {item().thinking ? (
                <Text class="text-xs text-muted-foreground">
                  {`Thinking: ${item().thinking}`}
                </Text>
              ) : null}
              <TextView
                markdown={item().text}
                selectable
                class={
                  item().role === "system"
                    ? "text-xs text-muted-foreground"
                    : "text-sm text-foreground"
                }
              />
            </View>
          )}
        </List>

        {/* IME-Safe Composer (Gate 3 composing() guard preserved) */}
        <View class="border-t border-border bg-card p-3 gap-2">
          <Input
            testID="chat-composer"
            multiline
            submitBehavior="submit"
            value={draft()}
            placeholder={
              store.creatingSession()
                ? "Starting agent session..."
                : isBusy()
                  ? "Agent is busy — type to queue X9 mid-turn steer..."
                  : "Message zycode... (or '/btw <question>' for ephemeral side chat)"
            }
            onChange={({ value }) => draft.set(value)}
            onCompositionChange={({ composing: c }) => composing.set(c)}
            onSubmit={({ text }) => handleComposerSubmit(text)}
            class="h-20 rounded-md border border-border bg-background p-2.5 text-sm text-foreground"
          />
          <View class="flex-row items-center justify-between gap-2">
            <Text testID="chat-composer-hint" class="text-xs text-muted-foreground">
              {store.creatingSession()
                ? "Starting agent session..."
                : (store.lastSteerStatus() ??
                  (isBusy()
                    ? "Busy turn active: Enter queues X9 steer without aborting."
                    : "IME-safe Enter to send · /btw runs read-only side Q&A."))}
            </Text>
            <Button
              testID="chat-send-btn"
              onPress={() => handleComposerSubmit(draft())}
              class="rounded-md bg-primary px-3.5 py-2"
            >
              <Text class="text-xs font-medium text-primary-foreground">
                {store.creatingSession()
                  ? "Starting..."
                  : isBusy()
                    ? "Steer (X9)"
                    : "Send"}
              </Text>
            </Button>
          </View>
        </View>
      </View>

      {/* X10 Ephemeral /btw Side Drawer */}
      {store.btwOpen() ? (
        <View
          testID="btw-drawer"
          class="w-80 border-l border-border bg-card flex-col"
        >
          <View class="flex-row items-center justify-between border-b border-border px-3 py-2.5">
            <View class="gap-0.5">
              <Text class="text-sm font-semibold text-foreground">/btw Side Chat (X10)</Text>
              <Text class="text-xs text-muted-foreground">
                Ephemeral · never mutates main session JSONL
              </Text>
            </View>
            <Button
              testID="btw-close-btn"
              onPress={() => store.btwOpen.set(false)}
              class="rounded border border-border px-2 py-1"
            >
              <Text class="text-xs text-foreground">Close</Text>
            </Button>
          </View>

          <Scroll testID="btw-turns" class="flex-1" contentClass="p-3 gap-2.5">
            {store.btwTurns().length === 0 ? (
              <Text class="text-xs text-muted-foreground">
                Ask a quick side question against the current conversation snapshot without interrupting the main turn.
              </Text>
            ) : (
              store.btwTurns().map((turn) => (
                <View
                  testID={`btw-turn-${turn.id}`}
                  class="rounded-md border border-border bg-background p-2.5 gap-1.5"
                >
                  <Text class="text-xs font-semibold text-foreground">{`Q: ${turn.question}`}</Text>
                  <TextView
                    markdown={turn.answer || (turn.status === "streaming" ? "Thinking..." : "")}
                    selectable
                    options={{ streaming: turn.status === "streaming" }}
                    class="text-xs text-foreground"
                  />
                  {turn.error ? (
                    <Text class="text-xs text-destructive">{turn.error}</Text>
                  ) : null}
                </View>
              ))
            )}
          </Scroll>

          <View class="border-t border-border p-2.5 gap-2">
            <Input
              testID="btw-input"
              value={btwDraft()}
              placeholder="Ask a /btw side question..."
              onChange={({ value }) => btwDraft.set(value)}
              onCompositionChange={({ composing: c }) => btwComposing.set(c)}
              onSubmit={({ text }) => handleBtwSubmit(text)}
              class="rounded-md border border-border bg-background px-2.5 py-2 text-xs text-foreground"
            />
            <Button
              testID="btw-send-btn"
              onPress={() => handleBtwSubmit(btwDraft())}
              class="rounded-md bg-primary px-3 py-1.5"
            >
              <Text class="text-xs font-medium text-primary-foreground">
                {store.btwBusy() ? "Asking..." : "Ask /btw"}
              </Text>
            </Button>
          </View>
        </View>
      ) : null}
    </View>
  );
}
