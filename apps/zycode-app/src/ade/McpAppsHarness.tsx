// A test entry for McpApps.test.tsx: the card of one page alone, with no daemon. The engine
// answers with an address where nothing listens; `id:harness-ask-link` posts what the host page
// posts when the page of the MCP server wants to open a link.

import { mount, openUrl, Text, View } from "nsh";
import { Button } from "nsh/base";
import { McpAppView } from "./McpAppView";
import { createMcpApps, pageId } from "./mcpApps";

const KEY = "ab".repeat(32);

function Harness() {
  const apps = createMcpApps({
    open: async () => ({ app_id: "a1", url: `http://127.0.0.1:9/${KEY}/` }),
    close: async () => {},
    webViewAvailable: async () => true,
    openUrl: async (url) => {
      await openUrl(url);
    },
  });
  const askLink = () => {
    const message = { key: KEY, type: "open-link", link: 1, url: "https://example.com/docs" };
    apps.onMessage(pageId("s1", "c1"), JSON.stringify(message));
  };
  return (
    <View class="flex-1 bg-background p-4 gap-3">
      <McpAppView
        apps={apps}
        sessionId="s1"
        toolCallId="c1"
        app={{ server: "charts", tool: "chart", resourceUri: "ui://charts/chart" }}
      />
      <Button testID="harness-ask-link" onPress={askLink}>
        <Text>ask</Text>
      </Button>
    </View>
  );
}

mount(() => <Harness />);
