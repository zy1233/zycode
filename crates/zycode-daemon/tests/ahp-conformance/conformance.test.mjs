// The zycode daemon's AHP endpoint (phases H0, H1 and H2), driven by the official TypeScript client
// `@microsoft/agent-host-protocol` — the client library VS Code's Agents window builds on.
//
// The test starts the daemon binary with the mock engine and the AHP endpoint, trusts a
// folder through the daemon's own control socket (as the zycode app does), and then, over
// AHP only: initialize, createSession, listSessions, subscribe, one turn with a `bash`
// permission question answered by the client, and the end of the turn. Phase H1: the
// settings schema, a session created with settings and the client's `activeClients`
// entry, the agent's models in the root and on the message, a settings change, and slash
// command completions. Each action is applied with the official TypeScript reducers; at
// the end the client's state must equal the host's snapshot. Phase H2: a second client
// reconnects with an older `serverSeq` and gets the missed actions (`replay`), which bring
// its state to the host's.
//
// Run: `cargo build -p zycode-daemon`, then `npm ci && npm test` in this folder.
// `ZYCODE_DAEMON_BIN` overrides the path of the daemon binary.
//
// With `ZYCODE_AGENT_BIN` set, the daemon runs that ACP agent instead of its mock engine (the
// daemon reads the same variable). The agent must call `bash` in its first turn and ask
// about it, as `packages/pi-agent-cli/tests/_tool_agent.py` does with
// `PI_TEST_TOOL_CALL='{"name":"bash","arguments":{"command":"echo hello"}}'` and
// `PI_TEST_PERMISSION=ask`.

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { chatReducer, rootReducer, sessionReducer } from '@microsoft/agent-host-protocol';
import { AhpClient } from '@microsoft/agent-host-protocol/client';
import { WebSocketTransport } from '@microsoft/agent-host-protocol/ws';

const here = dirname(fileURLToPath(import.meta.url));
const exe = process.platform === 'win32' ? 'zycode-daemon.exe' : 'zycode-daemon';
const daemonBin = process.env.ZYCODE_DAEMON_BIN ?? join(here, '..', '..', '..', 'target', 'debug', exe);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitFor(fn, what, timeoutMs = 15000) {
  const end = Date.now() + timeoutMs;
  for (;;) {
    const value = fn();
    if (value) return value;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(50);
  }
}

/** One JSON-RPC call on the daemon's control WebSocket (Bearer daemon.token). */
async function controlCall(port, token, method, params) {
  // Node's WebSocket (undici) takes extra headers in its second argument.
  const ws = new WebSocket(`ws://127.0.0.1:${port}`, { headers: { authorization: `Bearer ${token}` } });
  await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve, { once: true });
    ws.addEventListener('error', reject, { once: true });
  });
  const reply = new Promise((resolve) => {
    ws.addEventListener('message', (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id === 1) resolve(msg);
    });
  });
  ws.send(JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }));
  const msg = await reply;
  ws.close();
  assert.equal(msg.error, undefined, JSON.stringify(msg.error));
  return msg.result;
}

test('one turn with a permission question over AHP', { timeout: 60000 }, async (t) => {
  assert.ok(existsSync(daemonBin), `build the daemon first: ${daemonBin}`);
  const tmp = mkdtempSync(join(tmpdir(), 'zycode-ahp-'));
  const home = join(tmp, 'home');
  const project = join(tmp, 'project');
  mkdirSync(project, { recursive: true });

  const realAgent = Boolean(process.env.ZYCODE_AGENT_BIN);
  const args = ['--home', home, '--ahp', '--idle-timeout-secs', '0'];
  if (!realAgent) args.push('--mock-engine');
  const daemon = spawn(daemonBin, args, { stdio: ['ignore', 'ignore', 'pipe'] });
  let stderr = '';
  daemon.stderr.on('data', (d) => (stderr += d));
  t.after(() => {
    daemon.kill();
    rmSync(tmp, { recursive: true, force: true });
  });

  const discovery = await waitFor(() => {
    try {
      const d = JSON.parse(readFileSync(join(home, 'daemon', 'daemon.json'), 'utf8'));
      return d.ahp_port ? d : null;
    } catch {
      return null;
    }
  }, 'daemon.json with ahp_port');
  assert.equal(discovery.ahp_path, '/ahp');
  const ahpToken = readFileSync(join(home, 'daemon', 'ahp.token'), 'utf8').trim();
  const daemonToken = readFileSync(join(home, 'daemon', 'daemon.token'), 'utf8').trim();

  // The person trusts the folder in the zycode app (invariant 9); AHP cannot.
  const projectPath = realpathSync(project);
  await controlCall(discovery.ws_port, daemonToken, 'zycode/workspace/trust_set', {
    path: projectPath,
    trusted: true,
  });

  const transport = await WebSocketTransport.connect(
    `ws://127.0.0.1:${discovery.ahp_port}${discovery.ahp_path}?tkn=${ahpToken}`,
  );
  const client = new AhpClient(transport);
  client.connect();
  t.after(() => client.shutdown());

  const init = await client.initialize({
    clientId: 'conformance',
    protocolVersions: ['1.1.0'],
    initialSubscriptions: ['ahp-root://'],
  });
  assert.equal(init.protocolVersion, '1.1.0');
  // VS Code sends `completions` only after a character listed here.
  assert.deepEqual(init.completionTriggerCharacters, ['/']);
  let root = init.snapshots[0].state;
  assert.equal(root.agents[0].provider, 'zycode');
  const rootSub = client.attachSubscription('ahp-root://');
  const rootEvents = [];
  (async () => {
    for await (const ev of rootSub) {
      rootEvents.push(ev);
      if (ev.type === 'action') root = rootReducer(root, ev.params.action);
    }
  })();

  // Settings, as the Agents window asks for them before it creates a session.
  const resolved = await client.request('resolveSessionConfig', {
    channel: 'ahp-root://',
    provider: 'zycode',
    workingDirectory: pathToFileURL(projectPath).href,
    config: { 'zycode.permissionMode': 'ask' },
  });
  assert.deepEqual(resolved.values, { 'zycode.permissionMode': 'ask' });
  assert.ok(resolved.schema.properties['zycode.permissionMode'].enum.includes('auto'));

  const sessionUri = `ahp-session:/${crypto.randomUUID()}`;
  await client.request('createSession', {
    channel: sessionUri,
    provider: 'zycode',
    workingDirectories: [pathToFileURL(projectPath).href],
    config: resolved.values,
    activeClient: { clientId: 'conformance', displayName: 'Conformance', tools: [] },
  });
  await waitFor(() => rootEvents.find((e) => e.type === 'sessionAdded'), 'root/sessionAdded');
  assert.equal(root.activeSessions, 1);
  // The mock engine offers two models; the root lists them after `default`.
  const models = realAgent ? null : await waitFor(
    () => root.agents[0].models.length > 1 && root.agents[0].models.map((m) => m.id),
    'root/agentsChanged',
  );
  if (models) assert.deepEqual(models, ['default', 'mock-small', 'mock-large']);

  const list = await client.request('listSessions', { channel: 'ahp-root://' });
  const item = list.items.find((s) => s.resource === sessionUri);
  assert.ok(item, 'the new session is listed');
  const chatUri = item.defaultChat;

  const { result: sessRes, subscription: sessSub } = await client.subscribe(sessionUri);
  let session = sessRes.snapshot.state;
  assert.equal(session.config.values['zycode.permissionMode'], 'ask');
  assert.equal(session.activeClients[0].clientId, 'conformance');
  (async () => {
    for await (const ev of sessSub) {
      if (ev.type === 'action') session = sessionReducer(session, ev.params.action);
    }
  })();

  // VS Code's Agents window always offers windowed delivery. The host declines the offer by
  // leaving `flowControl` out of the result, and sends the snapshot in the result.
  const chatSub = client.attachSubscription(chatUri);
  const chatRes = await client.request('subscribe', {
    channel: chatUri,
    flowControl: { receive: { windowBytes: 1 << 20 } },
  });
  assert.equal(chatRes.flowControl, undefined);
  let chat = chatRes.snapshot.state;
  const seen = [];
  const done = (async () => {
    for await (const ev of chatSub) {
      if (ev.type !== 'action') continue;
      const env = ev.params;
      assert.equal(env.rejectionReason, undefined, `rejected: ${env.rejectionReason}`);
      chat = chatReducer(chat, env.action);
      seen.push(env);
      const a = env.action;
      if (a.type === 'chat/toolCallReady' && a.options) {
        // The host never answers itself: the person (here, the client) does.
        assert.equal(a.confirmed, undefined);
        const allow = a.options.find((o) => o.kind === 'approve');
        client.dispatch(chatUri, {
          type: 'chat/toolCallConfirmed',
          turnId: a.turnId,
          toolCallId: a.toolCallId,
          approved: true,
          confirmed: 'user-action',
          selectedOptionId: allow.id,
        });
      }
      if (a.type === 'chat/turnComplete' || a.type === 'chat/error') return;
    }
  })();

  client.dispatch(chatUri, {
    type: 'chat/turnStarted',
    turnId: crypto.randomUUID(),
    startedAt: new Date().toISOString(),
    // The mock engine asks about `echo hello` on `/approve`; a real agent gets its own prompt.
    message: {
      text: realAgent ? 'Run echo hello.' : '/approve echo hello',
      origin: { kind: 'user' },
      model: { id: realAgent ? 'default' : 'mock-large' },
    },
  });
  await done;

  // A settings change, applied by the TypeScript session reducer.
  client.dispatch(sessionUri, { type: 'session/configChanged', config: { 'zycode.permissionMode': 'auto' } });
  await client.ping();
  await waitFor(() => session.config.values['zycode.permissionMode'] === 'auto', 'session/configChanged');

  // Slash commands from the agent, for the text before the cursor.
  if (!realAgent) {
    const done = await client.request('completions', { channel: chatUri, kind: 'userMessage', text: '/ap', offset: 3 });
    assert.deepEqual(done.items.map((i) => i.insertText), ['/approve ']);
  }

  const types = seen.map((e) => e.action.type);
  const order = [
    'chat/turnStarted',
    'chat/toolCallStart',
    'chat/toolCallReady',
    'chat/toolCallConfirmed',
    'chat/toolCallComplete',
    'chat/turnComplete',
  ];
  let at = -1;
  for (const type of order) {
    const next = types.indexOf(type, at + 1);
    assert.ok(next > at, `${type} after ${order[order.indexOf(type) - 1]}: ${types.join(', ')}`);
    at = next;
  }
  const start = seen.find((e) => e.action.type === 'chat/toolCallStart').action;
  assert.equal(start.toolName, 'bash');
  const seqs = seen.map((e) => e.serverSeq);
  assert.deepEqual(seqs, [...seqs].sort((a, b) => a - b));

  // The TypeScript reducers and the host's Rust reducers agree on the result, as JSON on
  // the wire (the TypeScript reducers set some fields to `undefined`, which JSON drops).
  const wire = (v) => JSON.parse(JSON.stringify(v));
  const fresh = await client.subscribe(chatUri);
  assert.deepEqual(wire(chat), fresh.result.snapshot.state);
  await fresh.subscription.close();
  const freshSession = (await client.subscribe(sessionUri)).result.snapshot.state;
  // A session's activity bits reach clients through root summaries, not session actions.
  assert.deepEqual(wire({ ...session, status: 0 }), { ...freshSession, status: 0 });
  const freshRoot = (await client.subscribe('ahp-root://')).result.snapshot.state;
  assert.deepEqual(wire(root), freshRoot);
  assert.equal(chat.turns.length, 1);
  assert.equal(chat.turns[0].state, 'complete');

  // A read mark changes no summary: VS Code answered each summary change with another read
  // mark, in a loop.
  const summariesBefore = rootEvents.filter((e) => e.type === 'sessionSummaryChanged').length;
  for (let i = 0; i < 3; i++) client.dispatch(chatUri, { type: 'chat/isReadChanged', isRead: true });
  await client.ping();
  await sleep(200);
  const summariesAfter = rootEvents.filter((e) => e.type === 'sessionSummaryChanged').length;
  assert.equal(summariesAfter, summariesBefore);

  // Phase H2: a client that saw the chat up to `before.fromSeq` reconnects after another
  // turn and gets the actions it missed.
  const before = (await client.subscribe(chatUri)).result.snapshot;
  const second = client.attachSubscription(chatUri);
  const secondDone = (async () => {
    for await (const ev of second) {
      if (ev.type !== 'action') continue;
      const a = ev.params.action;
      if (a.type === 'chat/toolCallReady' && a.options) {
        const allow = a.options.find((o) => o.kind === 'approve');
        client.dispatch(chatUri, {
          type: 'chat/toolCallConfirmed', turnId: a.turnId, toolCallId: a.toolCallId,
          approved: true, confirmed: 'user-action', selectedOptionId: allow.id,
        });
      }
      if (a.type === 'chat/turnComplete' || a.type === 'chat/error') return;
    }
  })();
  client.dispatch(chatUri, {
    type: 'chat/turnStarted',
    turnId: crypto.randomUUID(),
    startedAt: new Date().toISOString(),
    message: { text: realAgent ? 'Say hello.' : 'hello', origin: { kind: 'user' } },
  });
  await secondDone;
  const other = new AhpClient(
    await WebSocketTransport.connect(`ws://127.0.0.1:${discovery.ahp_port}${discovery.ahp_path}?tkn=${ahpToken}`),
  );
  other.connect();
  t.after(() => other.shutdown());
  const resumed = await other.reconnect({
    clientId: 'conformance-2',
    lastSeenServerSeq: before.fromSeq,
    subscriptions: [chatUri],
  });
  assert.equal(resumed.type, 'replay');
  assert.deepEqual(resumed.missing, []);
  assert.ok(resumed.actions.every((e) => e.serverSeq > before.fromSeq && e.channel === chatUri));
  let replayed = before.state;
  for (const env of resumed.actions) replayed = chatReducer(replayed, env.action);
  const now = (await client.subscribe(chatUri)).result.snapshot.state;
  assert.deepEqual(wire(replayed), now);
  assert.equal(now.turns.length, 2);

  assert.doesNotMatch(stderr, new RegExp(ahpToken), 'the daemon log never holds the token');
});
