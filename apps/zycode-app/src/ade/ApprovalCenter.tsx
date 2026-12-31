import { Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";
import { ThemedTextView as TextView } from "./ThemedTextView";
import { t } from "./i18n";
import { AppIcon } from "./icons";
import { optionName, planQuestion } from "./planApproval";
import type { AdeStore } from "./store";
import { extractApprovalPreview, toolIconName } from "./toolPresentation";
import { AppTooltip } from "./tooltip";
import { GHOST_ICON_BTN_SM } from "./uiStyles";
import type { PendingApproval } from "./types";

function isProjectTrustApproval(ap: PendingApproval): boolean {
  return ap.kind === "project_trust" || ap.tool_name === "project_trust";
}

export function ApprovalCenter(props: { store: AdeStore }) {
  const { store } = props;
  const pending = () => store.allPendingApprovals();

  return (
    <Scroll class="flex-1 bg-background" contentClass="p-5 gap-4">
      <View class="w-full max-w-3xl self-center gap-4 min-w-0">
        <View class="rounded-2xl border border-border/75 bg-card p-4 gap-1 min-w-0 overflow-hidden">
          <View class="flex-row items-center gap-2">
            <AppIcon name="shield-check" size={15} class="tint-primary" />
            <Text testID="approvals-count" class="text-sm font-semibold text-foreground">
              {t("approvals.header", {
                pending: pending().length,
                resolved: store.resolvedApprovals().length,
              })}
            </Text>
          </View>
          <Text class="text-xs text-muted-foreground">{t("approvals.subtitle")}</Text>
        </View>

        {pending().length === 0 ? (
          <View class="rounded-2xl border border-border/70 bg-card p-8 items-center gap-2 min-w-0 overflow-hidden">
            <View class="h-10 w-10 items-center justify-center rounded-full bg-ok/15">
              <AppIcon name="circle-check" size={18} class="tint-ok" />
            </View>
            <Text testID="approvals-empty" class="text-sm font-semibold text-foreground text-center">
              {t("approvals.emptyTitle")}
            </Text>
            <Text class="text-xs text-muted-foreground text-center max-w-md">
              {t("approvals.emptyBody")}
            </Text>
          </View>
        ) : (
          pending().map((ap, idx) => {
            if (isProjectTrustApproval(ap)) {
              return (
                <View
                  testID={
                    idx === 0 ? "approval-project-trust-card" : `approval-card-${ap.request_id}`
                  }
                  class="rounded-2xl border border-warn/60 bg-card p-4 gap-3 shadow-sm min-w-0 overflow-hidden"
                >
                  <View class="flex-row flex-wrap items-center justify-between gap-2 min-w-0">
                    <View class="flex-row items-center gap-2 flex-1 min-w-0">
                      <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg bg-warn/15">
                        <AppIcon name="shield-alert" size={13} class="tint-warn" />
                      </View>
                      <Text class="flex-1 min-w-0 line-clamp-2 text-sm font-semibold text-foreground">
                        {t("approvals.projectTrustTitle", { id: ap.request_id })}
                      </Text>
                    </View>
                    <View class="shrink-0 flex-row items-center gap-1.5">
                      <Text class="font-mono text-[11px] text-muted-foreground">
                        {t("approvals.sessionSeq", {
                          session: ap.session_id.slice(0, 12),
                          seq: ap.seq,
                        })}
                      </Text>
                      <Button
                        testID={`approval-jump-${ap.request_id}`}
                        accessibilityLabel={t("approvals.jumpToSession")}
                        tooltip={<AppTooltip label={t("approvals.jumpToSession")} />}
                        onPress={() => {
                          void store.selectSession(ap.session_id);
                          store.activeTab.set("chat");
                        }}
                        class={GHOST_ICON_BTN_SM}
                      >
                        <AppIcon name="external-link" size={12} class="tint-muted-foreground" />
                      </Button>
                    </View>
                  </View>

                  <Text class="w-full min-w-0 text-xs font-medium text-foreground">
                    {ap.summary}
                  </Text>
                  <Text class="w-full min-w-0 text-xs text-muted-foreground">
                    {t("approvals.projectTrustBody")}
                  </Text>

                  <Scroll
                    class="max-h-56 w-full min-w-0 rounded-xl border border-border/70 bg-background"
                    contentClass="p-3"
                  >
                    <TextView
                      markdown={`\`\`\`json\n${JSON.stringify(ap.payload, null, 2)}\n\`\`\``}
                      selectable
                      typography="compact"
                      class="w-full min-w-0 text-foreground"
                    />
                  </Scroll>

                  <View class="flex-row flex-wrap gap-2 pt-0.5">
                    <Button
                      testID={
                        idx === 0 ? "trust-project-remember-btn" : `trust-remember-${ap.request_id}`
                      }
                      onPress={() =>
                        void store.respondApproval(
                          ap.session_id,
                          ap.request_id,
                          ap.tool_name,
                          "allow_always",
                        )
                      }
                      class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="shield-check" size={13} class="tint-primary-foreground" />
                      <Text class="text-xs font-semibold text-primary-foreground">
                        {t("approvals.trustRemember")}
                      </Text>
                    </Button>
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
                      class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-destructive px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="x" size={13} class="tint-destructive-foreground" />
                      <Text class="text-xs font-semibold text-destructive-foreground">
                        {t("approvals.dontTrust")}
                      </Text>
                    </Button>
                  </View>
                </View>
              );
            }

            const plan = planQuestion(ap);
            const preview = !plan ? extractApprovalPreview(ap) : null;
            const hasAllowOnce =
              !ap.options?.length || Boolean(ap.options.some((o) => o.kind === "allow_once"));
            const hasAllowAlways = Boolean(ap.options?.some((o) => o.kind === "allow_always"));
            const onceLabel = optionName(ap, "allow_once") ?? t("approvals.allowOnce");
            const alwaysLabel = optionName(ap, "allow_always") ?? t("approvals.allowAlways");
            const rejectLabel = optionName(ap, "reject_once") ?? t("approvals.reject");

            return (
              <View
                testID={`approval-card-${ap.request_id}`}
                class="rounded-2xl border border-primary/50 bg-card p-4 gap-3 shadow-sm min-w-0 overflow-hidden"
              >
                <View class="flex-row flex-wrap items-center justify-between gap-2 min-w-0">
                  <View class="flex-row items-center gap-2 flex-1 min-w-0">
                    <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg bg-primary/15">
                      <AppIcon
                        name={plan ? "compass" : toolIconName(ap.tool_name)}
                        size={13}
                        class="tint-primary"
                      />
                    </View>
                    <Text class="flex-1 min-w-0 line-clamp-2 text-sm font-semibold text-foreground">
                      {plan ? plan.title : `${ap.tool_name} · ${ap.request_id}`}
                    </Text>
                  </View>
                  <View class="shrink-0 flex-row items-center gap-1.5">
                    <Text class="font-mono text-[11px] text-muted-foreground">
                      {t("approvals.sessionSeq", {
                        session: ap.session_id.slice(0, 12),
                        seq: ap.seq,
                      })}
                    </Text>
                    <Button
                      testID={`approval-jump-${ap.request_id}`}
                      accessibilityLabel={t("approvals.jumpToSession")}
                      tooltip={<AppTooltip label={t("approvals.jumpToSession")} />}
                      onPress={() => {
                        void store.selectSession(ap.session_id);
                        store.activeTab.set("chat");
                      }}
                      class={GHOST_ICON_BTN_SM}
                    >
                      <AppIcon name="external-link" size={12} class="tint-muted-foreground" />
                    </Button>
                  </View>
                </View>

                {plan ? (
                  <Scroll
                    class="max-h-96 w-full min-w-0 rounded-xl border border-border/70 bg-background"
                    contentClass="p-3.5"
                  >
                    <TextView
                      testID={`approval-plan-${ap.request_id}`}
                      markdown={plan.plan}
                      selectable
                      typography="reading"
                      class="w-full min-w-0 text-foreground"
                    />
                  </Scroll>
                ) : (
                  <View class="w-full gap-2.5 min-w-0">
                    <Text class="w-full min-w-0 text-xs font-medium text-foreground">
                      {ap.summary}
                    </Text>
                    {preview ? (
                      <Scroll
                        class="max-h-36 w-full min-w-0 rounded-xl border border-border/60 bg-muted/60"
                        contentClass="px-3 py-2"
                      >
                        <Text class="w-full min-w-0 font-mono text-xs text-foreground">
                          {preview.kind === "bash" ? `$ ${preview.content}` : preview.content}
                        </Text>
                      </Scroll>
                    ) : null}
                    <Scroll
                      class="max-h-56 w-full min-w-0 rounded-xl border border-border/70 bg-background"
                      contentClass="p-3"
                    >
                      <TextView
                        markdown={`\`\`\`json\n${JSON.stringify(ap.payload, null, 2)}\n\`\`\``}
                        selectable
                        typography="compact"
                        class="w-full min-w-0 text-foreground"
                      />
                    </Scroll>
                  </View>
                )}

                {!hasAllowAlways && !plan ? (
                  <Text class="w-full min-w-0 text-xs text-muted-foreground">
                    {t("approvals.onceOnlyHint")}
                  </Text>
                ) : null}

                <View class="flex-row flex-wrap gap-2 pt-0.5">
                  {hasAllowOnce ? (
                    <Button
                      testID={
                        idx === 0 ? "approve-first-once-btn" : `approve-once-${ap.request_id}`
                      }
                      onPress={() =>
                        void store.respondApproval(
                          ap.session_id,
                          ap.request_id,
                          ap.tool_name,
                          "allow_once",
                        )
                      }
                      class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="check" size={13} class="tint-primary-foreground" />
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
                      class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-secondary px-3.5 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="check-check" size={13} class="tint-secondary-foreground" />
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
                    class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-destructive px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="x" size={13} class="tint-destructive-foreground" />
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
            class="rounded-2xl border border-border/75 bg-card p-4 gap-2 min-w-0 overflow-hidden"
          >
            <Text class="text-xs font-semibold text-foreground">
              {t("approvals.recentDecisions")}
            </Text>
            {store.resolvedApprovals().map((item) => (
              <Text class="w-full min-w-0 font-mono text-xs text-muted-foreground">
                {t("approvals.decisionLine", {
                  icon: item.decision === "reject" ? "✕" : "✓",
                  id: item.request_id,
                  tool: item.tool_name,
                  decision: item.decision,
                  claimed: String(item.claimed),
                })}
              </Text>
            ))}
          </View>
        ) : null}
      </View>
    </Scroll>
  );
}
