// The world of a script, apart from the JavaScript language itself. `vm.rs` evaluates this file
// before the script. It gives back what `vm.rs` needs: how to settle a tool call, and how to show
// a value as text.
(function (native, catalog) {
  'use strict';
  const { parse, stringify } = JSON;
  const pending = new Map();

  // --- values as text ---------------------------------------------------------------------

  const plain = (_key, value) => {
    if (typeof value === 'bigint') return String(value);
    if (value instanceof Map) return Object.fromEntries(value);
    if (value instanceof Set) return [...value];
    if (value instanceof Error) return String(value);
    return value;
  };
  const show = (value) => {
    if (typeof value === 'string') return value.toWellFormed();
    if (value instanceof Error) return String(value);
    let text;
    try {
      text = stringify(value, plain);
    } catch {
      // A cycle.
    }
    return (text ?? String(value)).toWellFormed();
  };

  // --- tools ------------------------------------------------------------------------------

  class ToolError extends Error {
    constructor(message, tool) {
      super(message);
      this.name = 'ToolError';
      this.tool = tool;
    }
  }

  const call = (entry, args) => {
    if (args === undefined) args = {};
    if (args === null || typeof args !== 'object' || Array.isArray(args)) {
      throw new TypeError(
        `tools.${entry.callName} takes one object with named arguments: ${entry.signature}`,
      );
    }
    // Made here, because the stack of an error that is made when the answer comes does not
    // have the line of the call.
    const failure = new ToolError('', entry.name);
    const id = native.call(entry.name, stringify(args));
    return new Promise((resolve, reject) => pending.set(id, { resolve, reject, failure }));
  };

  const settle = (id, ok, payload) => {
    const waiting = pending.get(id);
    if (waiting === undefined) return;
    pending.delete(id);
    if (ok) {
      waiting.resolve(parse(payload));
    } else {
      waiting.failure.message = payload;
      waiting.reject(waiting.failure);
    }
  };

  const entries = parse(catalog);
  const functions = Object.create(null);
  for (const entry of entries) functions[entry.callName] = (args) => call(entry, args);

  const distance = (a, b) => {
    let row = Array.from({ length: b.length + 1 }, (_, i) => i);
    for (let i = 1; i <= a.length; i++) {
      const next = [i];
      for (let j = 1; j <= b.length; j++) {
        next[j] = Math.min(row[j] + 1, next[j - 1] + 1, row[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
      }
      row = next;
    }
    return row[b.length];
  };
  const find = (name) => {
    const wanted = String(name).replace(/^tools\./, '');
    const entry = entries.find((e) => e.callName === wanted || e.name === wanted);
    if (entry) return entry;
    const short = wanted.slice(0, 64).toLowerCase();
    const near = entries
      .map((e) => [e.callName, distance(short, e.callName.toLowerCase())])
      .filter(([other, d]) => d <= Math.max(2, other.length / 3))
      .sort((a, b) => a[1] - b[1])[0];
    throw new ReferenceError(
      `There is no tool "${wanted}" for scripts. ` +
        (near ? `Did you mean "${near[0]}"? ` : '') +
        'ALL_TOOLS lists the tools; searchTools("words") finds one.',
    );
  };

  const tools = new Proxy(functions, {
    get: (target, name) => {
      if (typeof name === 'symbol' || name in target) return target[name];
      // `await tools` and JSON ask for these; they must not see an error.
      if (name === 'then' || name === 'toJSON') return undefined;
      // The real name of a tool (`tools["mcp__a-b__c"]`) works too.
      return functions[find(name).callName];
    },
    set: () => false,
    defineProperty: () => false,
    deleteProperty: () => false,
  });

  const summary = ({ callName, description, signature }) =>
    Object.freeze({ name: callName, description, signature });
  const all = Object.freeze(entries.map(summary));

  const searchTools = (query, limit = 8) => {
    const words = String(query).toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean);
    return all
      .map((entry, index) => {
        const name = entry.name.toLowerCase();
        const text = `${entry.description} ${entry.signature}`.toLowerCase();
        let score = 0;
        for (const word of words) score += name.includes(word) ? 3 : text.includes(word) ? 1 : 0;
        return { entry, index, score };
      })
      .filter(({ score }) => score > 0)
      .sort((a, b) => b.score - a.score || a.index - b.index)
      .slice(0, limit)
      .map(({ entry }) => entry);
  };

  const describeTool = (name) => {
    const entry = find(name);
    return {
      name: entry.callName,
      description: entry.description,
      signature: entry.signature,
      parameters: parse(stringify(entry.parameters)),
    };
  };

  // --- output -----------------------------------------------------------------------------

  const text = (...values) => native.text(values.map(show).join(' '));
  const image = (picture) => {
    let data = picture?.data ?? picture;
    let mimeType = picture?.mimeType ?? 'image/png';
    const url = /^data:([^;,]+);base64,/.exec(typeof data === 'string' ? data.slice(0, 200) : '');
    if (url) {
      mimeType = url[1];
      data = data.slice(url[0].length);
    }
    if (typeof data !== 'string') {
      throw new TypeError('image() takes { data, mimeType } with base64 data, or a data: URL');
    }
    native.image(data, String(mimeType));
  };
  const log = (...values) => native.log(values.map(show).join(' '));
  const console = {};
  for (const level of ['log', 'info', 'debug', 'warn', 'error', 'trace', 'table', 'dir']) {
    console[level] = log;
  }

  // --- the globals ------------------------------------------------------------------------

  // Not needed by a script, and each of them lets a script wait or watch outside the limits, or
  // is new code in the engine that has had few readers.
  for (const name of [
    'Atomics',
    'SharedArrayBuffer',
    'WeakRef',
    'FinalizationRegistry',
    'DisposableStack',
    'AsyncDisposableStack',
  ]) {
    delete globalThis[name];
  }
  for (const name of ['zip', 'zipKeyed', 'concat']) delete Iterator[name];

  Object.assign(globalThis, {
    tools,
    ALL_TOOLS: all,
    searchTools,
    describeTool,
    text,
    image,
    console,
  });
  return { settle, show };
})
