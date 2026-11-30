import { Scroll, Text, View } from "nsh";
import { Button, TextView } from "nsh/base";
import type { AdeStore } from "./store";

export function ApprovalCenter(props: { store: AdeStore }) {
  const { store } = props;
  const pending = () => store.allPendingApprovals();

  return (
    <Scroll class="flex-1 bg-background" contentClass="p-4 gap-4">
      <View class="rounded-md border border-border bg-card p-3 gap-1">
        <Text testID="approvals-count" class="text-sm font-semibold text-foreground">
          {`HITL Approval Center — pending=${pending().length} | resolved=${store.resolvedApprovals().length}`}
        </Text>
        <Text class="text-xs text-muted-foreground">
          Backed directly by zycode-daemon ApprovalBroker (RM-1 single-winner arbitration across Desktop, TUI, and Mobile). Full command/tool payloads are always shown unclipped.
        </Text>
      </View>

      {pending().length === 0 ? (
        <View class="rounded-md border border-border bg-card p-4">
          <Text testID="approvals-empty" class="text-xs text-muted-foreground">
            No pending approvals right now.
          </Text>
        </View>
      ) : (
        pending().map((ap, idx) => (
          <View
            testID={`approval-card-${ap.request_id}`}
            class="rounded-md border border-primary bg-card p-3.5 gap-2.5"
          >
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-sm font-semibold text-foreground">
                {`${ap.tool_name} · ${ap.request_id}`}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {`session=${ap.session_id.slice(0, 12)} · seq=${ap.seq}`}
              </Text>
            </View>

            <Text class="text-xs font-medium text-foreground">{ap.summary}</Text>

            <Scroll class="max-h-48 rounded border border-border bg-background" contentClass="p-2.5">
              <TextView
                markdown={`\`\`\`json\n${JSON.stringify(ap.payload, null, 2)}\n\`\`\``}
                selectable
                class="text-xs text-foreground"
              />
            </Scroll>

            <View class="flex-row flex-wrap gap-2">
              <Button
                testID={idx === 0 ? "approve-first-once-btn" : `approve-once-${ap.request_id}`}
                onPress={() =>
                  void store.respondApproval(ap.session_id, ap.request_id, ap.tool_name, "allow_once")
                }
                class="rounded-md bg-primary px-3 py-1.5"
              >
                <Text class="text-xs font-medium text-primary-foreground">Allow Once</Text>
              </Button>
              <Button
                testID={idx === 0 ? "approve-first-always-btn" : `approve-always-${ap.request_id}`}
                onPress={() =>
                  void store.respondApproval(ap.session_id, ap.request_id, ap.tool_name, "allow_always")
                }
                class="rounded-md bg-secondary px-3 py-1.5"
              >
                <Text class="text-xs font-medium text-secondary-foreground">Allow Always</Text>
              </Button>
              <Button
                testID={idx === 0 ? "approve-first-reject-btn" : `approve-reject-${ap.request_id}`}
                onPress={() =>
                  void store.respondApproval(ap.session_id, ap.request_id, ap.tool_name, "reject")
                }
                class="rounded-md bg-destructive px-3 py-1.5"
              >
                <Text class="text-xs font-medium text-white">Reject</Text>
              </Button>
            </View>
          </View>
        ))
      )}

      {/* Resolved Audit Trail */}
      {store.resolvedApprovals().length > 0 ? (
        <View
          testID="approvals-resolved-log"
          class="rounded-md border border-border bg-card p-3 gap-1.5"
        >
          <Text class="text-xs font-semibold text-foreground">Recent Decisions</Text>
          {store.resolvedApprovals().map((item) => (
            <Text class="text-xs text-muted-foreground">
              {`${item.request_id} (${item.tool_name}) -> ${item.decision} [claimed=${item.claimed}]`}
            </Text>
          ))}
        </View>
      ) : null}
    </Scroll>
  );
}
