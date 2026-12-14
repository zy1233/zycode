import { Scroll, Text, View } from "nsh";
import { Button, TextView } from "nsh/base";
import type { AdeStore } from "./store";
import type { PendingApproval } from "./types";

function isProjectTrustApproval(ap: PendingApproval): boolean {
  return ap.kind === "project_trust" || ap.tool_name === "project_trust";
}

export function ApprovalCenter(props: { store: AdeStore }) {
  const { store } = props;
  const pending = () => store.allPendingApprovals();

  return (
    <Scroll class="flex-1 bg-background" contentClass="p-5 gap-4">
      <View class="w-full max-w-3xl self-center gap-4">
        <View class="rounded-xl border border-border bg-card p-4 gap-1">
          <Text testID="approvals-count" class="text-sm font-semibold text-foreground">
            {`HITL Approval Center — pending=${pending().length} | resolved=${store.resolvedApprovals().length}`}
          </Text>
          <Text class="text-xs text-muted-foreground">
            Single-winner arbitration across Desktop, TUI, and Mobile. Full command and tool payloads are always shown unclipped.
          </Text>
        </View>

        {pending().length === 0 ? (
          <View class="rounded-xl border border-border bg-card p-6 gap-1">
            <Text testID="approvals-empty" class="text-sm font-medium text-foreground">
              ✓ No pending approvals right now.
            </Text>
            <Text class="text-xs text-muted-foreground">
              When an agent requests permission to run a command or edit outside auto rules, the full payload will appear here.
            </Text>
          </View>
        ) : (
          pending().map((ap, idx) => {
            if (isProjectTrustApproval(ap)) {
              return (
                <View
                  testID={idx === 0 ? "approval-project-trust-card" : `approval-card-${ap.request_id}`}
                  class="rounded-xl border border-warn/70 bg-card p-4 gap-3"
                >
                  <View class="flex-row flex-wrap items-center justify-between gap-2">
                    <View class="flex-row items-center gap-2">
                      <Text class="text-xs font-semibold text-warn">🛡</Text>
                      <Text class="text-sm font-semibold text-foreground">
                        {`Project Trust Decision · ${ap.request_id}`}
                      </Text>
                    </View>
                    <View class="flex-row items-center gap-2">
                      <Text class="text-xs text-muted-foreground">
                        {`session=${ap.session_id.slice(0, 12)} · seq=${ap.seq}`}
                      </Text>
                      <Button
                        testID={`approval-jump-${ap.request_id}`}
                        onPress={() => {
                          void store.selectSession(ap.session_id);
                          store.activeTab.set("chat");
                        }}
                        class="min-h-7 justify-center rounded border border-border bg-background px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <Text class="text-xs text-foreground">Jump to Session</Text>
                      </Button>
                    </View>
                  </View>

                  <Text class="text-xs font-medium text-foreground">{ap.summary}</Text>
                  <Text class="text-xs text-muted-foreground">
                    Trusting a project loads its local Python extensions, saved workflows, SYSTEM prompts, and project skills. There is no temporary "Allow Once" grant for project code.
                  </Text>

                  <Scroll
                    class="max-h-56 rounded-lg border border-border bg-background"
                    contentClass="p-3"
                  >
                    <TextView
                      markdown={`\`\`\`json\n${JSON.stringify(ap.payload, null, 2)}\n\`\`\``}
                      selectable
                      class="text-xs text-foreground"
                    />
                  </Scroll>

                  <View class="flex-row flex-wrap gap-2 pt-0.5">
                    <Button
                      testID={idx === 0 ? "trust-project-remember-btn" : `trust-remember-${ap.request_id}`}
                      onPress={() =>
                        void store.respondApproval(
                          ap.session_id,
                          ap.request_id,
                          ap.tool_name,
                          "allow_always",
                        )
                      }
                      class="min-h-8 justify-center rounded-lg bg-primary px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <Text class="text-xs font-semibold text-primary-foreground">
                        Trust and remember
                      </Text>
                    </Button>
                    <Button
                      testID={idx === 0 ? "approve-first-reject-btn" : `approve-reject-${ap.request_id}`}
                      onPress={() =>
                        void store.respondApproval(
                          ap.session_id,
                          ap.request_id,
                          ap.tool_name,
                          "reject",
                        )
                      }
                      class="min-h-8 justify-center rounded-lg bg-destructive px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <Text class="text-xs font-semibold text-destructive-foreground">
                        Don't trust
                      </Text>
                    </Button>
                  </View>
                </View>
              );
            }

            const hasAllowOnce =
              !ap.options?.length || Boolean(ap.options.some((o) => o.kind === "allow_once"));
            const hasAllowAlways = Boolean(ap.options?.some((o) => o.kind === "allow_always"));
            const onceLabel =
              ap.options?.find((o) => o.kind === "allow_once")?.name ?? "Allow Once";
            const alwaysLabel =
              ap.options?.find((o) => o.kind === "allow_always")?.name ?? "Allow Always";
            const rejectLabel =
              ap.options?.find((o) => o.kind === "reject_once")?.name ?? "Reject";

            return (
              <View
                testID={`approval-card-${ap.request_id}`}
                class="rounded-xl border border-primary/60 bg-card p-4 gap-3"
              >
                <View class="flex-row flex-wrap items-center justify-between gap-2">
                  <View class="flex-row items-center gap-2">
                    <Text class="text-xs font-semibold text-warn">⚠</Text>
                    <Text class="text-sm font-semibold text-foreground">
                      {`${ap.tool_name} · ${ap.request_id}`}
                    </Text>
                  </View>
                  <View class="flex-row items-center gap-2">
                    <Text class="text-xs text-muted-foreground">
                      {`session=${ap.session_id.slice(0, 12)} · seq=${ap.seq}`}
                    </Text>
                    <Button
                      testID={`approval-jump-${ap.request_id}`}
                      onPress={() => {
                        void store.selectSession(ap.session_id);
                        store.activeTab.set("chat");
                      }}
                      class="min-h-7 justify-center rounded border border-border bg-background px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <Text class="text-xs text-foreground">Jump to Session</Text>
                    </Button>
                  </View>
                </View>

                <Text class="text-xs font-medium text-foreground">{ap.summary}</Text>

                <Scroll
                  class="max-h-56 rounded-lg border border-border bg-background"
                  contentClass="p-3"
                >
                  <TextView
                    markdown={`\`\`\`json\n${JSON.stringify(ap.payload, null, 2)}\n\`\`\``}
                    selectable
                    class="text-xs text-foreground"
                  />
                </Scroll>

                {!hasAllowAlways ? (
                  <Text class="text-xs text-muted-foreground">
                    Approves this call once. To reduce prompts for safe commands, switch Session → Permission Mode → Auto.
                  </Text>
                ) : null}

                <View class="flex-row flex-wrap gap-2 pt-0.5">
                  {hasAllowOnce ? (
                    <Button
                      testID={idx === 0 ? "approve-first-once-btn" : `approve-once-${ap.request_id}`}
                      onPress={() =>
                        void store.respondApproval(
                          ap.session_id,
                          ap.request_id,
                          ap.tool_name,
                          "allow_once",
                        )
                      }
                      class="min-h-8 justify-center rounded-lg bg-primary px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <Text class="text-xs font-semibold text-primary-foreground">{onceLabel}</Text>
                    </Button>
                  ) : null}
                  {hasAllowAlways ? (
                    <Button
                      testID={
                        idx === 0 ? "approve-first-always-btn" : `approve-always-${ap.request_id}`
                      }
                      onPress={() =>
                        void store.respondApproval(
                          ap.session_id,
                          ap.request_id,
                          ap.tool_name,
                          "allow_always",
                        )
                      }
                      class="min-h-8 justify-center rounded-lg bg-secondary px-3.5 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <Text class="text-xs font-medium text-secondary-foreground">
                        {alwaysLabel}
                      </Text>
                    </Button>
                  ) : null}
                  <Button
                    testID={
                      idx === 0 ? "approve-first-reject-btn" : `approve-reject-${ap.request_id}`
                    }
                    onPress={() =>
                      void store.respondApproval(
                        ap.session_id,
                        ap.request_id,
                        ap.tool_name,
                        "reject",
                      )
                    }
                    class="min-h-8 justify-center rounded-lg bg-destructive px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <Text class="text-xs font-semibold text-destructive-foreground">
                      {rejectLabel}
                    </Text>
                  </Button>
                </View>
              </View>
            );
          })
        )}

        {/* Resolved Audit Trail */}
        {store.resolvedApprovals().length > 0 ? (
          <View
            testID="approvals-resolved-log"
            class="rounded-xl border border-border bg-card p-4 gap-2"
          >
            <Text class="text-xs font-semibold text-foreground">Recent Decisions</Text>
            {store.resolvedApprovals().map((item) => (
              <Text class="text-xs text-muted-foreground">
                {`${item.decision === "reject" ? "✕" : "✓"} ${item.request_id} (${item.tool_name}) -> ${item.decision} [claimed=${item.claimed}]`}
              </Text>
            ))}
          </View>
        ) : null}
      </View>
    </Scroll>
  );
}
