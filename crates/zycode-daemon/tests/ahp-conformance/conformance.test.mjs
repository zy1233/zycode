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
// its state to the host's. Phase H3: a `bash` call carries VS Code's terminal hint; a folder
// that zycode does not trust gets the client's trust prompt (`vscode/requestWorkspaceTrust`);
// and, with the mock engine, a steering message, a file edit read back with `resourceRead`,
// and the tokens of a turn. Phase F1: the session's changeset follows the file edit. Phase F2:
// the `bash` call's terminal channel.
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

import { changesetReducer, chatReducer, rootReducer, sessionReducer } from '@microsoft/agent-host-protocol';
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

  // The person trusts the folder in the zycode app (invariant 9). (AHP can only ask the client
  // to show its trust prompt: phase H3, below.)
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
  // Phase H3: VS Code shows a `bash` call as a command with its output.
  assert.equal(start._meta.toolKind, 'terminal');
  const ready = seen.find((e) => e.action.type === 'chat/toolCallReady').action;
  assert.equal(JSON.parse(ready.toolInput).command, 'echo hello');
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
  // Phase F2: the `bash` call has a terminal channel with its output; it is not a pty.
  const call = chat.turns[0].responseParts.find((p) => p.kind === 'toolCall').toolCall;
  const termRef = call.content.find((c) => c.type === 'terminal');
  assert.equal(termRef.isPty, false);
  assert.equal(termRef.result.exitCode, 0);
  const term = (await client.subscribe(termRef.resource)).result.snapshot.state;
  assert.equal(term.isPty, false);
  assert.deepEqual(term.lifecycle, { status: 'exited', exitCode: 0 });
  // The output itself: the mock engine writes the command line, the real agent the command's
  // output (`_meta.terminal_output` of its ACP updates; review of PR 167, finding 1).
  const termText = term.content.map((p) => p.value ?? p.output ?? '').join('');
  if (realAgent) assert.equal(termText.trim(), 'hello', JSON.stringify(term.content));
  else assert.match(termText, /\$ echo hello/);
  if (realAgent) assert.equal(termRef.result.preview.trim(), 'hello');
  else assert.match(termRef.result.preview, /\$ echo hello/);
  assert.equal(term.claim.kind, 'session');
  assert.equal(term.claim.toolCallId, call.toolCallId);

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

  // Phase H3 (D5): a folder that zycode does not trust. The host asks the client for its
  // trust prompt; the person trusts it, and the session starts.
  const untrusted = join(tmp, 'untrusted');
  mkdirSync(untrusted);
  const asked = [];
  client.setServerRequestHandler(async (method, params) => {
    asked.push({ method, params });
    if (method === 'vscode/requestWorkspaceTrust') return { trusted: true };
    throw new Error(`unexpected ${method}`);
  });
  const trustedUri = `ahp-session:/${crypto.randomUUID()}`;
  await client.request('createSession', {
    channel: trustedUri,
    provider: 'zycode',
    workingDirectories: [pathToFileURL(realpathSync(untrusted)).href],
  });
  assert.deepEqual(asked.map((a) => a.method), ['vscode/requestWorkspaceTrust']);
  assert.equal(asked[0].params.workspace, pathToFileURL(realpathSync(untrusted)).href);

  if (!realAgent) {
    // Phase H3 with the mock engine: a steering message, a file edit with its two texts, and
    // the tokens of a turn. The official reducers apply every action.
    let c3 = (await client.subscribe(chatUri)).result.snapshot.state;
    const third = client.attachSubscription(chatUri);
    const actions3 = [];
    let turnsDone = 0;
    const thirdDone = (async () => {
      for await (const ev of third) {
        if (ev.type !== 'action') continue;
        assert.equal(ev.params.rejectionReason, undefined, `rejected: ${ev.params.rejectionReason}`);
        c3 = chatReducer(c3, ev.params.action);
        actions3.push(ev.params.action);
        if (ev.params.action.type === 'chat/turnComplete' && ++turnsDone === 3) return;
      }
    })();
    const turn = (text) => client.dispatch(chatUri, {
      type: 'chat/turnStarted', turnId: crypto.randomUUID(), startedAt: new Date().toISOString(),
      message: { text, origin: { kind: 'user' } },
    });
    turn('/slow go');
    await waitFor(() => actions3.some((a) => a.type === 'chat/responsePart'), 'the slow turn');
    client.dispatch(chatUri, {
      type: 'chat/pendingMessageSet', kind: 'steering', id: 'steer-1',
      message: { text: 'also this', origin: { kind: 'user' } },
    });
    await waitFor(() => turnsDone === 1, 'the end of the steered turn');
    assert.ok(actions3.some((a) => a.type === 'chat/pendingMessageRemoved' && a.id === 'steer-1'));
    assert.equal(c3.queuedMessages, undefined);
    // Phase F1: the session's changeset, from the chat's catalogue, follows the edit.
    const changesetUri = c3.changesets.find((c) => c.changeKind === 'session').uriTemplate;
    let cs = (await client.subscribe(changesetUri)).result.snapshot.state;
    assert.deepEqual(cs, { status: 'ready', files: [] });
    const changes = client.attachSubscription(changesetUri);
    const changesDone = (async () => {
      for await (const ev of changes) {
        if (ev.type !== 'action') continue;
        cs = changesetReducer(cs, ev.params.action);
        if (ev.params.action.type === 'changeset/fileSet') return;
      }
    })();
    turn('/edit src/a.txt');
    await waitFor(() => turnsDone === 2, 'the edit turn');
    await changesDone;
    assert.equal(cs.files.length, 1);
    assert.deepEqual(cs.files[0].edit.diff, { added: 2, removed: 1 });
    assert.deepEqual(cs, (await client.subscribe(changesetUri)).result.snapshot.state);
    turn('/usage');
    await thirdDone;
    const editCall = c3.turns.at(-2).responseParts.find((p) => p.kind === 'toolCall').toolCall;
    const fileEdit = editCall.content.find((c) => c.type === 'fileEdit');
    const after = await client.request('resourceRead', { channel: chatUri, uri: fileEdit.after.content.uri });
    assert.equal(after.data, 'one\nb\nthree\nfour\n');
    assert.equal(c3.turns.at(-1).usage.inputTokens, 1200);
    assert.deepEqual(wire(c3), (await client.subscribe(chatUri)).result.snapshot.state);
  }

  assert.doesNotMatch(stderr, new RegExp(ahpToken), 'the daemon log never holds the token');
});
