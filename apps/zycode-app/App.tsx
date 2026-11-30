import { horizontalSizeClass, mount, signal, Text, View } from "nsh";
import {
  type ColumnVisibility,
  createNavStack,
  NavPage,
  NavStack,
  SplitView,
} from "nsh/base";
import { Window } from "nsh/desktop";
import { ApprovalCenter } from "./src/ade/ApprovalCenter";
import { ChatWorkspace } from "./src/ade/ChatWorkspace";
import { DiffWorkbench } from "./src/ade/DiffWorkbench";
import { SettingsPanel } from "./src/ade/SettingsPanel";
import { Sidebar } from "./src/ade/Sidebar";
import { SpikeLab } from "./src/ade/SpikeLab";
import { createAdeStore } from "./src/ade/store";
import type { AdeTab } from "./src/ade/types";

const TAB_TITLES: Record<AdeTab, { title: string; subtitle: string }> = {
  chat: {
    title: "Agent Chat",
    subtitle: "Streaming Markdown · X9 Mid-Turn Steer · X10 /btw Drawer",
  },
  diff: {
    title: "Diff Reviewer",
    subtitle: "RM-3 TrustedRepoGate · Split/Unified Diff & Worktrees",
  },
  approvals: {
    title: "HITL Approval Center",
    subtitle: "RM-1 Authoritative ApprovalBroker · Full Payload Inspection",
  },
  settings: {
    title: "Settings & Project Trust",
    subtitle: "RM-7 Home Dir · RM-3 Trust Store · RM-2 Daemon Lifecycle",
  },
  spike: {
    title: "Phase 1.0 Spike Lab",
    subtitle: "NSH v0.7.2 Gate 1–4 Automated Benchmarks",
  },
};

const sidebarNav = createNavStack(["sidebar"]);
const detailNav = createNavStack(["detail"]);

function HeaderBar(props: { title: string; subtitle?: string }) {
  return (
    <View class="flex-row items-center justify-between border-b border-border bg-card px-4 py-3">
      <View class="gap-0.5">
        <Text class="text-base font-semibold text-foreground">{props.title}</Text>
        {props.subtitle ? (
          <Text class="text-xs text-muted-foreground">{props.subtitle}</Text>
        ) : null}
      </View>
    </View>
  );
}

function ZycodeAdeApp() {
  const store = createAdeStore();
  const visibility = signal<ColumnVisibility>("automatic");

  const handleNavigate = () => {
    if (horizontalSizeClass() === "compact") {
      visibility.set("detailOnly");
    }
  };

  const tabMeta = () => TAB_TITLES[store.activeTab()];

  return (
    <SplitView
      class="flex-1 bg-background"
      columnVisibility={visibility()}
      onColumnVisibilityChange={({ columnVisibility }) => visibility.set(columnVisibility)}
      sidebar={
        <NavStack state={sidebarNav} class="flex-1">
          {() => (
            <NavPage
              title="zycode"
              header={
                <HeaderBar
                  title="zycode ADE"
                  subtitle="Phase 1 Desktop · Independent zycode-daemon"
                />
              }
            >
              <Sidebar store={store} onNavigate={handleNavigate} />
            </NavPage>
          )}
        </NavStack>
      }
      detail={
        <NavStack state={detailNav} class="flex-1">
          {() => (
            <NavPage
              title={tabMeta().title}
              header={<HeaderBar title={tabMeta().title} subtitle={tabMeta().subtitle} />}
            >
              <View class="flex-1 bg-background">
                {store.activeTab() === "chat" ? <ChatWorkspace store={store} /> : null}
                {store.activeTab() === "diff" ? <DiffWorkbench store={store} /> : null}
                {store.activeTab() === "approvals" ? <ApprovalCenter store={store} /> : null}
                {store.activeTab() === "settings" ? <SettingsPanel store={store} /> : null}
                {store.activeTab() === "spike" ? <SpikeLab /> : null}
              </View>
            </NavPage>
          )}
        </NavStack>
      }
    />
  );
}

mount(() => (
  <Window id="main" title="zycode — Agent Development Environment">
    <ZycodeAdeApp />
  </Window>
));
