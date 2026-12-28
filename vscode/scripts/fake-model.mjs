// An OpenAI-format server on 127.0.0.1 for the start tests: it answers every request with FAKE_ANSWER.
import http from "node:http";

export const FAKE_ANSWER = "SMOKE-ANSWER";

const raw = (value) => `data: ${JSON.stringify(value)}\n\n`;

export async function startFakeModel() {
  const server = http.createServer((req, res) => {
    req.resume();
    req.on("end", () => {
      const base = { id: "chatcmpl-smoke", object: "chat.completion.chunk", created: 0, model: "smoke-model" };
      res.writeHead(200, { "Content-Type": "text/event-stream", Connection: "close" });
      res.write(raw({ ...base, choices: [{ index: 0, delta: { role: "assistant", content: FAKE_ANSWER }, finish_reason: null }] }));
      res.write(raw({ ...base, choices: [{ index: 0, delta: {}, finish_reason: "stop" }] }));
      res.write(raw({ ...base, choices: [], usage: { prompt_tokens: 3, completion_tokens: 2, total_tokens: 5 } }));
      res.end("data: [DONE]\n\n");
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { port: server.address().port, close: () => server.close() };
}

/** The text of an `agent.toml` with this server as the model. The key is in `SMOKE_API_KEY`. */
export function fakeModelToml(port) {
  return `[model]\nprovider = "openai"\nid = "smoke-model"\nbase_url = "http://127.0.0.1:${port}/v1"\napi_key_env = "SMOKE_API_KEY"\n`;
}
