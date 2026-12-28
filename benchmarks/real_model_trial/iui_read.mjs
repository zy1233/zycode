// Reads assistant Markdown with the parser of the VS Code extension.
// node iui_read.mjs <repository> < [{"id","question","text"}]  ->  [{"id","plain","blocks":[{source,closed,error,warnings,snapshot,chain,moved}]}]
import { cpSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { move } from "./moves.mjs";
const core = join(process.argv[2], "vscode/src/core");
const dir = mkdtempSync(join(tmpdir(), "iui-"));
cpSync(join(core, "iui-catalog-v1.json"), join(dir, "iui-catalog-v1.json"));
const code = readFileSync(join(core, "intelligent-ui.ts"), "utf8");
const line = 'import catalogData from "./iui-catalog-v1.json";';
if (!code.includes(line)) throw new Error("the import of the catalog has changed");
writeFileSync(join(dir, "iui.ts"), code.replace(line, line.replace(";", ' with { type: "json" };')));
const { IntelligentUiRuntime, parse, replaceIuiBlocksWithSnapshots } = await import(join(dir, "iui.ts"));

// The same fences as replaceIuiBlocksWithSnapshots.
function split(text) {
  const lines = text.split("\n"), blocks = [], plain = [];
  for (let i = 0; i < lines.length; i++) {
    const open = /^([ \t>]*)(`{3,}|~{3,})[ \t]*([^\s]*).*$/.exec(lines[i]);
    if (!open) { plain.push(lines[i]); continue; }
    const close = new RegExp(`^[ \\t>]*${open[2][0]}{${open[2].length},}[ \\t]*$`);
    let j = i + 1;
    while (j < lines.length && !close.test(lines[j])) j++;
    if (open[3] === "iui") blocks.push({ source: lines.slice(i + 1, j).map((l) => l.slice(l.startsWith(open[1]) ? open[1].length : 0)).join("\n"), closed: j < lines.length });
    else plain.push(...lines.slice(i, j + 1));
    i = j;
  }
  return { blocks, plain: plain.join("\n") };
}
const out = [];
for (const { id, question, text } of JSON.parse(readFileSync(0, "utf8"))) {
  const { blocks, plain } = split(text);
  let count = 0;
  replaceIuiBlocksWithSnapshots(text, () => { count++; return ""; });
  if (count !== blocks.length) throw new Error(`${id}: ${count} blocks in the extension, ${blocks.length} here`);
  out.push({ id, plain, blocks: blocks.map(({ source, closed }) => {
    const chain = /:\s*(?:[^{}:?<]|<(?=[\s\d=]))+\?\s*\(?\s*</.test(source);
    if (!closed) return { source, closed, chain, error: { code: "unexpected-end", message: "the fence is not closed" }, warnings: [], snapshot: "" };
    const runtime = new IntelligentUiRuntime();
    const view = runtime.update(source, true);
    const open = () => { const fresh = new IntelligentUiRuntime(); return { runtime: fresh, view: fresh.update(source, true) }; };
    const error = parse(source, true).error ?? view.error ?? null;
    return { source, closed, chain, error, warnings: view.warnings, snapshot: view.error ? "" : runtime.snapshot(), moved: error ? null : move(question, open) };
  }) });
}
process.stdout.write(JSON.stringify(out));
