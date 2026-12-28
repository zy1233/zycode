// Tokens of the files of measure_request.py (o200k_base). node count_tokens.mjs <folder> <path of gpt-tokenizer>
import { readFileSync, readdirSync } from "node:fs";
import { createRequire } from "node:module";
const [dir, lib] = process.argv.slice(2);
const { countTokens } = createRequire(import.meta.url)(lib);
const rows = {};
for (const f of readdirSync(dir).filter((f) => f.endsWith(".json"))) {
  const { system, tools } = JSON.parse(readFileSync(`${dir}/${f}`, "utf8"));
  const t = Object.fromEntries(tools.map((x) => [x.function.name, countTokens(JSON.stringify(x))]));
  rows[f.slice(0, -5)] = { system: countTokens(system), tools: countTokens(JSON.stringify(tools)), t };
}
const base = rows.base;
for (const [k, v] of Object.entries(rows)) console.log(k, { system: v.system, tools: v.tools, sum: v.system + v.tools, more: v.system + v.tools - base.system - base.tools });
console.log(rows.all.t);
