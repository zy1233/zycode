import path from "node:path";
import { describe, expect, it } from "vitest";

import {
  STREAM_TIMEOUT_KEY_SINCE,
  agentConfigPath,
  classifyAuthRequired,
  classifyTurnFailure,
  failureNotice,
  setupText,
  turnFailed,
} from "../src/core/first-run.js";

/**
 * The text of langchain-openai for a stream that went silent (`StreamChunkTimeoutError`, read from
 * `_client_utils.py` of langchain-openai 1.4.3). The agent writes it as the message `Error: <text>`. It ends with
 * a hint that has the words `stream_chunk_timeout` and `TCP timeout`.
 */
const stalledText = (seconds = "120.0", model = "model-x") =>
  `Error: No streaming chunk received for ${seconds}s (model=${model}, chunks_received=11). The connection may be alive at the TCP layer but is not producing content. ` +
  "Tune or disable via the `stream_chunk_timeout` constructor kwarg (set to None or 0 to disable) or the `LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S` env var. " +
  "See also `http_socket_options` for the kernel-level TCP timeout that catches dead TCP peers.";

describe("classifyAuthRequired", () => {
  it("knows the text of an agent with no model", () => {
    expect(classifyAuthRequired("No model is set. Choose the setup login.")).toEqual({ reason: "no-model" });
  });
  it("reads the name of the variable that has no value", () => {
    expect(classifyAuthRequired("The variable DEEPSEEK_API_KEY has no value. Run the setup.")).toEqual({ reason: "no-key", variable: "DEEPSEEK_API_KEY" });
  });
  it("does not guess about another text", () => {
    expect(classifyAuthRequired("Authentication required")).toEqual({ reason: "unknown" });
  });
});

describe("setupText", () => {
  it("has a text for each reason, and none of them asks for a key in the chat", () => {
    for (const info of [{ reason: "no-model" as const }, { reason: "no-key" as const, variable: "K" }, { reason: "unknown" as const }, undefined]) {
      expect(setupText(info)).not.toMatch(/paste|type .* here/i);
    }
    expect(setupText({ reason: "no-key", variable: "K" })).toContain("variable K");
  });
});

describe("classifyTurnFailure", () => {
  it("finds a key that the provider refuses", () => {
    expect(classifyTurnFailure("Error: Error code: 401 - {'error': {'message': 'Incorrect API key provided'}}")).toBe("key");
  });
  it("finds an agent that is not set up: pi-rust opens a session without a model, and says it in the turn", () => {
    expect(classifyTurnFailure("Error: No model is set. Add a [model] table to /home/me/.zycode/agent.toml.")).toBe("setup");
    expect(classifyTurnFailure("Error: The variable DEEPSEEK_API_KEY has no value. Set it.")).toBe("setup");
    expect(failureNotice("setup").actions.map((a) => a.id)).toEqual(["runSetup", "openGuide"]);
    expect(classifyTurnFailure("No model is set, you said.")).toBeUndefined();
  });
  it("finds a model that does not exist", () => {
    expect(classifyTurnFailure("Error: Error code: 404 - model_not_found, The model `x` does not exist")).toBe("model");
  });
  it("finds a server that cannot be reached", () => {
    expect(classifyTurnFailure("Error: Connection error.")).toBe("connection");
  });
  it("ignores an answer that only talks about keys and errors", () => {
    expect(classifyTurnFailure("Your API key is wrong, you said. A 401 is unauthorized.")).toBeUndefined();
    expect(classifyTurnFailure("Fine. Error: not a thing we know")).toBeUndefined();
  });
  it("reads the last error only", () => {
    expect(classifyTurnFailure("Error: Connection error.\nError: Error code: 401")).toBe("key");
  });
  it("finds a stream that went silent, and does not take it for a connection error", () => {
    // The hint at the end of the text has the word `timeout` twice. `CONNECTION` reads it, so the order matters.
    expect(classifyTurnFailure(stalledText())).toBe("stalled");
    expect(classifyTurnFailure(stalledText("900.0"))).toBe("stalled");
    expect(classifyTurnFailure("Error: Connection error.\nError: Request timed out.")).toBe("connection");
  });
  it("lets the model id in the text of a silent stream decide nothing", () => {
    // The id is the user's own text. Words in it must not make the failure a key or a model failure.
    expect(classifyTurnFailure(stalledText("120.0", "authentication-model-does-not-exist"))).toBe("stalled");
  });
  it("reads the last error only, also when an earlier one is a silent stream", () => {
    expect(classifyTurnFailure(`${stalledText()}\nError: Connection error.`)).toBe("connection");
  });
});

describe("turnFailed", () => {
  it("is true when a message of the turn starts with `Error: `", () => {
    expect(turnFailed("Error: Connection error.")).toBe(true);
    expect(turnFailed("Fine.\nError: boom")).toBe(true);
    expect(turnFailed(stalledText())).toBe(true);
  });
  it("is false for a normal answer, also one that talks about errors", () => {
    expect(turnFailed("")).toBe(false);
    expect(turnFailed("Hello")).toBe(false);
    expect(turnFailed("The tool printed Error: boom, which is fine.")).toBe(false);
    expect(turnFailed("An error: not a failed call")).toBe(false);
  });
});

describe("failureNotice", () => {
  it("offers the setup for a key and the config file for a model", () => {
    expect(failureNotice("key").actions.map((a) => a.id)).toContain("runSetup");
    expect(failureNotice("model").actions.map((a) => a.id)).toContain("openAgentConfig");
    expect(failureNotice("connection").actions.map((a) => a.id)).toContain("openLog");
  });

  describe("for a silent stream", () => {
    it("says that the server sent nothing, and not that it could not be reached", () => {
      const notice = failureNotice("stalled", { text: stalledText() });
      expect(notice.text).toContain("The model server sent nothing for 120 seconds, so zycode stopped waiting.");
      expect(notice.text).not.toMatch(/could not reach|network/i);
      expect(notice.text).toMatch(/thinking level/i);
    });
    it("names the seconds of the limit that it reads, rounded", () => {
      expect(failureNotice("stalled", { text: stalledText("900.0") }).text).toContain("for 900 seconds");
      expect(failureNotice("stalled", { text: stalledText("7200.4") }).text).toContain("for 7200 seconds");
      expect(failureNotice("stalled", { text: stalledText("1.0") }).text).toContain("for 1 second,");
    });
    it("says `for a long time` when the text has no number", () => {
      expect(failureNotice("stalled").text).toContain("sent nothing for a long time,");
      expect(failureNotice("stalled", { text: "Error: No streaming chunk received." }).text).toContain("for a long time");
    });
    it("does not say that a part of the answer came: the text holds chunks_received=0 too", () => {
      const none = stalledText().replace("chunks_received=11", "chunks_received=0");
      expect(failureNotice("stalled", { text: none }).text).not.toMatch(/answered|started to answer/i);
    });
    it("names the key of agent.toml to an agent that reads it, and the variable to an older one", () => {
      const key = "stream_chunk_timeout_seconds";
      const variable = "LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S";
      expect(failureNotice("stalled", { agentVersion: STREAM_TIMEOUT_KEY_SINCE }).text).toContain(key);
      expect(failureNotice("stalled", { agentVersion: STREAM_TIMEOUT_KEY_SINCE }).text).not.toContain(variable);
      expect(failureNotice("stalled", { agentVersion: "9.0.0" }).text).toContain(key);
      for (const older of ["1.4.0", "0.9.1", "1.5.0rc1", "unknown", undefined]) {
        const text = failureNotice("stalled", { agentVersion: older }).text;
        expect(text, String(older)).toContain(variable);
        expect(text, String(older)).not.toContain(key);
      }
    });
    it("offers the config file and the log", () => {
      expect(failureNotice("stalled").actions.map((a) => a.id)).toEqual(["openAgentConfig", "openLog"]);
    });
    it("has a release number that is a plain release", () => {
      expect(STREAM_TIMEOUT_KEY_SINCE).toMatch(/^\d+\.\d+\.\d+$/);
    });
  });
});

describe("agentConfigPath", () => {
  const none = (): boolean => false;

  it("uses ZYCODE_HOME over PI_HOME and expands ~", () => {
    expect(agentConfigPath({ ZYCODE_HOME: "/x/z", PI_HOME: "/x/p" }, "/h", none)).toBe(path.join("/x/z", "agent.toml"));
    expect(agentConfigPath({ PI_HOME: "/x/home" }, "/h", none)).toBe(path.join("/x/home", "agent.toml"));
    expect(agentConfigPath({ PI_HOME: "~/pi" }, "/h", none)).toBe(path.join("/h", "pi", "agent.toml"));
  });

  it("uses ~/.zycode on a fresh install, ignores GROK_HOME, and falls back to ~/.pi-python when only legacy exists", () => {
    expect(agentConfigPath({}, "/h", none)).toBe(path.join("/h", ".zycode", "agent.toml"));
    expect(agentConfigPath({ ZYCODE_HOME: "  ", PI_HOME: "", GROK_HOME: "/g" }, "/h", none)).toBe(
      path.join("/h", ".zycode", "agent.toml"),
    );
    const onlyLegacy = (p: string): boolean => p === path.join("/h", ".pi-python");
    expect(agentConfigPath({}, "/h", onlyLegacy)).toBe(path.join("/h", ".pi-python", "agent.toml"));
  });
});
