// The companion in a small window of its own, off by default (`[avatar] window`). It stays above
// other windows on Windows and macOS. GTK has no such level, so on Linux it is an ordinary window
// that the window manager can keep on top.
//
// It shows a state and opens the main window; it never answers an approval itself. It shows the
// name of the folder and of the tool, never the text of a prompt or a command, because it is on
// the screen also while the user shares it.

import { Text, untracked, View } from "nsh";
import { Button } from "nsh/base";
import { type Display, displays, Window } from "nsh/desktop";
import { AvatarPortrait } from "./AvatarPortrait";
import { moodRingClass } from "./avatarModel";
import { createCompanionFeed } from "./companionFeed";
import { companionActivityText, companionMoodLabel } from "./companionText";
import { t } from "./i18n";
import { AppIcon } from "./icons";
import type { AdeStore } from "./store";

export const COMPANION_WINDOW_ID = "companion";

const SIZE = { width: 264, height: 88 };
const MARGIN = 16;

/** Where it opens the first time: the bottom right corner, away from the work in the center. */
export function firstPosition(all: readonly Display[]): { x: number; y: number } | "center" {
  const display = all.find((d) => d.primary) ?? all[0];
  if (!display) return "center";
  const { origin, size } = display.visibleBounds;
  return {
    x: Math.max(origin.x, origin.x + size.width - SIZE.width - MARGIN),
    y: Math.max(origin.y, origin.y + size.height - SIZE.height - MARGIN),
  };
}

export interface CompanionWindowProps {
  store: AdeStore;
  /** The session whose chat the user looks at now, or null. */
  watched: () => string | null;
  showMainWindow: () => void;
}

export function CompanionWindow(props: CompanionWindowProps) {
  const feed = createCompanionFeed(props.store, () => props.watched());
  const state = () => feed.overview().state;
  const name = () => props.store.avatarConfig().name.trim() || "Pipi";

  /** The folder of the session, and how many others work. */
  const where = () => {
    const { label, busy } = feed.overview();
    const many = busy > 1 ? t("avatar.window.busy", { count: busy }) : null;
    return [label, many].filter(Boolean).join(" · ");
  };

  const openSession = () => {
    const store = props.store;
    const { session_id: sessionId, state: now } = feed.overview();
    props.showMainWindow();
    if (now.activity === "approval") {
      store.setupWizardOpen.set(false);
      store.activeTab.set("approvals");
      return;
    }
    if (now.activity === "question") {
      store.openPendingQuestion();
      return;
    }
    if (!sessionId) return;
    store.setupWizardOpen.set(false);
    store.activeTab.set("chat");
    if (store.activeSessionId() !== sessionId) void store.selectSession(sessionId);
    feed.markSeen(sessionId);
  };

  const hide = () => {
    props.store.updateAvatarConfig({ window: false });
  };

  return (
    <Window
      id={COMPANION_WINDOW_ID}
      kind="panel"
      title={t("avatar.window.title")}
      frame="none"
      transparent
      shadow={false}
      resizable={false}
      workspaces="all"
      defaultSize={SIZE}
      defaultPosition={untracked(() => firstPosition(displays()))}
      restoreBounds
      closeOnPress={false}
      onClosePress={hide}
    >
      <View class="flex-1 p-1">
        <View
          testID="companion-card"
          desktop={{ windowDrag: true }}
          class={`flex-1 flex-row items-center gap-2.5 rounded-2xl border bg-popover px-2.5 ${moodRingClass(state().mood, state().activity).split(" ")[0]}`}
        >
          <Button
            testID="companion-open-btn"
            onPress={openSession}
            accessibilityLabel={t("avatar.window.open", {
              name: name(),
              activity: companionActivityText(state()),
            })}
            class="min-w-0 flex-1 flex-row items-center gap-2.5 rounded-xl focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AvatarPortrait
              store={props.store}
              mood={state().mood}
              activity={state().activity}
              size={56}
              showRing={false}
              showMoodDot
              animate
              testID="companion-portrait"
            />
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="line-clamp-1 text-xs font-semibold text-foreground">
                {`${name()} · ${companionMoodLabel(state())}`}
              </Text>
              <Text
                testID="companion-activity"
                class="line-clamp-2 text-[11px] text-muted-foreground"
              >
                {companionActivityText(state())}
              </Text>
              {where() ? (
                <Text
                  testID="companion-where"
                  class="line-clamp-1 text-[11px] text-muted-foreground"
                >
                  {where()}
                </Text>
              ) : null}
            </View>
          </Button>
          <Button
            testID="companion-hide-btn"
            onPress={hide}
            accessibilityLabel={t("avatar.window.hide")}
            class="self-start mt-2 h-5 w-5 items-center justify-center rounded-md hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="x" size={11} class="tint-muted-foreground" />
          </Button>
        </View>
      </View>
    </Window>
  );
}
