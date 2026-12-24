// The page of an MCP tool under the message that called it (MCP Apps, ACP extension X17): the
// button that opens it, the web view, and the question about a link. See `mcpApps.ts`.
import { colorScheme, computed, effect, If, Text, View, WebView, type WebViewRef } from "nsh";
import { Button } from "nsh/base";
import { currentLocaleTag, t } from "./i18n";
import { AppIcon } from "./icons";
import { type McpApps, pageId } from "./mcpApps";
import type { McpAppRef } from "./types";

const PLAIN_BUTTON =
  "shrink-0 min-h-6 flex-row items-center justify-center gap-1.5 rounded border border-border bg-card px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring";

export function McpAppView(props: {
  apps: McpApps;
  sessionId: string;
  toolCallId: string;
  app: McpAppRef;
}) {
  // One view is one page: the list makes another view for another call.
  const { apps, sessionId, toolCallId, app } = props;
  const id = pageId(sessionId, toolCallId);
  const testID = `mcp-app-${toolCallId}`;
  const page = () => apps.page(id);
  // `computed`: a change of the height or a link does not build the parts again.
  const phase = computed(() => page()?.phase);
  const url = computed(() => page()?.url ?? "");
  const theme = () => (colorScheme() === "dark" ? "dark" : "light") as "dark" | "light";
  let web: WebViewRef | undefined;

  // The page follows a change of the app's appearance.
  effect(() => {
    const now = theme();
    if (phase() === "open") {
      void web?.injectJavaScript(`window.zycodeAppHost?.setTheme(${JSON.stringify(now)})`);
    }
  });

  const open = () =>
    void apps.open(sessionId, toolCallId, app, { theme: theme(), locale: currentLocaleTag() });

  const tellLink = (link: number, opened: boolean) =>
    void web?.injectJavaScript(`window.zycodeAppHost?.linkAnswer(${link}, ${opened})`);
  const answer = async (yes: boolean) => {
    const answered = await apps.answerLink(id, yes);
    if (answered) tellLink(answered.id, answered.opened);
  };
  const onMessage = (data: string) => {
    const refused = apps.onMessage(id, data);
    if (refused !== null) tellLink(refused, false);
  };

  const errorLine = () => {
    const error = page()?.error;
    if (!error) return "";
    return error.gone ? t("chat.mcpApp.gone") : t("chat.mcpApp.failed", { error: error.text });
  };

  return (
    <View
      testID={testID}
      class="w-full max-w-3xl self-center min-w-0 mt-2 gap-1.5 rounded-xl border border-border bg-card px-4 py-3"
    >
      <View class="w-full min-w-0 flex-row flex-wrap items-center gap-2">
        <Text class="flex-1 min-w-0 line-clamp-1 text-xs text-muted-foreground">
          {t("chat.mcpApp.from", { server: app.server })}
        </Text>
        {phase() === "open" || phase() === "browser" || phase() === "opening" ? (
          <Button
            testID={`${testID}-close`}
            onPress={() => void apps.close(id)}
            class={PLAIN_BUTTON}
          >
            <Text class="text-xs text-foreground">{t("chat.mcpApp.close")}</Text>
          </Button>
        ) : (
          <Button testID={`${testID}-open`} onPress={open} class={PLAIN_BUTTON}>
            <AppIcon name="external-link" size={12} class="tint-foreground" />
            <Text class="text-xs text-foreground">{t("chat.mcpApp.open")}</Text>
          </Button>
        )}
      </View>

      {phase() === "opening" ? (
        <Text class="text-xs text-muted-foreground">{t("chat.mcpApp.opening")}</Text>
      ) : null}
      {phase() === "browser" ? (
        <Text testID={`${testID}-browser`} class="text-xs text-muted-foreground">
          {t("chat.mcpApp.inBrowser")}
        </Text>
      ) : null}
      {phase() === "error" ? (
        <Text testID={`${testID}-error`} class="w-full min-w-0 text-xs text-destructive">
          {errorLine()}
        </Text>
      ) : null}

      <If when={page()?.link}>
        <View
          testID={`${testID}-link`}
          class="w-full min-w-0 gap-1.5 rounded border border-warn/50 bg-card px-2.5 py-2"
        >
          <Text class="text-xs text-foreground">
            {t("chat.mcpApp.linkQuestion", { server: app.server })}
          </Text>
          <Text selectable class="w-full min-w-0 font-mono text-xs text-muted-foreground">
            {page()?.link?.url ?? ""}
          </Text>
          <View class="flex-row gap-2">
            <Button testID={`${testID}-link-yes`} onPress={() => void answer(true)} class={PLAIN_BUTTON}>
              <Text class="text-xs text-foreground">{t("chat.mcpApp.linkOpen")}</Text>
            </Button>
            <Button testID={`${testID}-link-no`} onPress={() => void answer(false)} class={PLAIN_BUTTON}>
              <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
            </Button>
          </View>
        </View>
      </If>

      <If when={phase() === "open"}>
        <View
          class={
            page()?.border
              ? "w-full min-w-0 overflow-hidden rounded border border-border"
              : "w-full min-w-0 overflow-hidden"
          }
        >
          {/* `incognito`: the page of one server leaves nothing for the page of another one, which
              can get the same port later. The page itself is in a sandboxed frame of the host page
              of the engine, on another origin. */}
          <WebView
            testID={`${testID}-web`}
            ref={(ref: WebViewRef) => {
              web = ref;
            }}
            src={url()}
            allowNavigation={["127.0.0.1"]}
            incognito
            style={{ width: "100%", height: page()?.height ?? 0 }}
            onMessage={(e) => onMessage(e.data)}
            onError={(e) => apps.onError(id, e.message)}
          />
        </View>
      </If>
    </View>
  );
}
