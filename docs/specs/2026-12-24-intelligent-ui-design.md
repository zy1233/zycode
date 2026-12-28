# Intelligent UI (`iui` blocks): design

Date: 2026-12-24. Revision 2: 2026-12-25. Status: direction **decided** by the owner (2026-12-24: "可以，先做vscode插件端到端，最终采取方案3"); the details in revision 2 are **proposed**. ACP extension X18.

Revision 2 keeps Option 3: one streaming parser and runtime that never runs model code, a small set of components, thin native adapters, an optional HTML escape hatch later. It replaces the rules for the language, errors, streaming, negotiation and fallback. Section 14 lists what changes in PR #279.

Files that belong to this spec:

- `crates/zycode-protocol/data/iui-catalog-v1.json`: the components, their props and their limits. The checker and the prompt use it. The Python package holds a copy, and a test keeps the two equal (as for `mcp_apps.html`).
- `crates/zycode-protocol/data/iui-prompt-v1.txt`: the prompt, with one gap for the components.
- `tests/conformance/iui/iui-v1.json`: test cases for every parser.

## 1. Rules

1. **Text first.** The Markdown of the reply holds the complete answer, with the numbers for the start values. A block only adds to it. (The same as rule 3 of X15.)
2. **A strict part of React.** Everything that the parser accepts means the same as in React and JavaScript, except for the deviations in section 3.5. Everything else is an error. The parser never guesses.
3. **No silent error.** A wrong block shows its source and the reason. A value that cannot be computed shows `n/a`. The view never shows `0` or an empty space for an error.
4. **No code runs.** No `eval`, no HTML, no URL, no image, no network, no tool call.
5. **The controls change the view only.** The model does not see them, and the prompt says so.
6. **Bounded.** Section 7 has the limits. A cut is always visible.

X15 stays as it is for tool results. Its rule 1 ("the model's text stays Markdown") gets the exception "and `iui` blocks (X18)".

## 2. Parts

```
assistant Markdown -> fence `iui` -> parser + checker -> Doc
                                                          |  state (kept by the frontend, for each block)
                                                          v
                                                       runtime -> View { status, nodes, error, warnings }
                                                          |                 |
                                                          v                 v
                                                     snapshot()        adapter (DOM, nsh)
                                                     (copy, TUI)
```

- `parse(source, closed) -> Doc` is a pure function. It gives an AST. Expressions are parsed once and evaluated many times.
- `Runtime.update(source, closed)`, `Runtime.dispatch(actionId, value)` and `Runtime.snapshot()` are the whole interface to an adapter.
- Status is `streaming`, `ready` or `error`.
- A node is `{ id, type, props, children }`. `id` is the path in the AST (`0.2.1`), so it does not change when more text arrives or when a sibling is hidden. An action id is `<node id>:<prop>`.

## 3. The language

### 3.1 The fence

- The fence name is `iui`, and nothing else. (`intelligent-ui` is removed.) Words after the name are ignored.
- A change that old clients cannot read gets a new fence name, `iui2`. Old clients then show it as code. New components and new props do not need a new name (section 9).
- A block that contains three backticks needs a longer outer fence. This is normal CommonMark.

### 3.2 Grammar

```
block     = { decl } element { element }
decl      = ("const" | "let") "[" name "," name "]" "=" ["React."] "useState" "(" expr ")" end
          | ("const" | "let") name "=" expr end
end       = ";" | end of line                     // outside brackets, an expression does not cross the end of the line
element   = "<" Name { prop } ( "/>" | ">" { child } "</" Name ">" )
prop      = name [ "=" ( quoted | "{" expr "}" | "{" action "}" ) ]
child     = text | element | "{" "}" | "{" expr "}"
          | "{" expr "&&" [ "(" ] element [ ")" ] "}"
          | "{" expr "?" [ "(" ] element [ ")" ] ":" ( "null" | [ "(" ] element [ ")" ] ) "}"
expr      = ?: over || ?? && == === != !== < <= > >= + - * / % and unary ! - +, with the JavaScript precedence
primary   = number | string | template | name | "true" | "false" | "null" | "[" list "]" | "(" expr ")"
postfix   = primary { "[" expr "]" | ".length" | ".toFixed(" [ expr ] ")" | ".toLocaleString()" }
          | "Math." ( round floor ceil abs sqrt pow log2 log10 min max ) "(" list ")"
action    = setter | params "=>" call | params "=>" "{" { call [ ";" ] } "}"
params    = name | "(" [ name ] ")"
call      = setter "(" expr ")" | setter "(" ( name | "(" name ")" ) "=>" expr ")"    // setX(p => p + 1)
```

Comments (`//`, `/* */`) are allowed between tokens.

### 3.3 Declarations

- Declarations come before the first element. A later declaration is an error. Reason: a name must be known when the elements that use it are drawn.
- The first value of a state is a constant: it uses no name.
- A plain `const` is computed again at each draw. It can use only names that are declared before it.
- **A declaration ends at the end of its line.** In JavaScript, `const t = n * 5` and then `<Card>` on the next line is the comparison `n * 5 < Card`. Models leave out the `;`, so the parser must not read on.

### 3.4 Text and values

- A quoted prop is plain text, as in JSX: `label="{x}"` shows `{x}`. To put a value in a text, use a template: ``label={`${x} g`}``. This lets a text hold `{`, `}`, `,` and `;`.
- In element text, `{expr}` is a value. Lines are trimmed and joined with one space, as in JSX. A space between two values of one line stays (`{n} {unit}`); blank text with a line break does not. `&lt; &gt; &amp; &quot; &apos; &#39; &nbsp;` are decoded.
- `<` before a space, a digit or `=` is text (`latency < 5ms`). JSX refuses this. It has only one meaning, so we accept it.
- `null`, `true` and `false` draw nothing as a child, as in React.
- An event handler gets the value, not an event: `onChange={(v) => setN(v)}`.

### 3.5 Values and numbers

The values are number, string, boolean, null, list, and `n/a`. `n/a` is the result of a division by zero, a result that is not finite, a type that does not fit, an index outside the list, or a string over the limit. An operation on `n/a` gives `n/a`. As a condition, `n/a` is false. A setter never stores `n/a`: the old value stays.

Deviations from JavaScript, all for the user's eye or for equal results in two languages:

| Case | Rule |
|---|---|
| `==`, `!=` | the same as `===`, `!==` |
| Text of an integer up to 2^53 - 1 | exact |
| Text of another number | at most 12 significant digits (`0.1 + 0.2` is `0.3`) |
| Text above 2^53 - 1 or below 0.000001 | `1.84467e19` (6 significant digits) |
| `-0` | `0` |
| `toLocaleString()` | always `1,234.5`: comma, at most 3 decimals, on every computer |

The Rust port must not use `f64::round` or `{:.0}`. `Math.round(-2.5)` is `-2` and Rust gives `-3`; `(2.5).toFixed(0)` is `3` and Rust gives `2`. The `numbers` part of the test file covers this.

### 3.6 Not in version 1

`.map`, functions, objects, other hooks, `useEffect`, event objects, fragments, HTML tags, `style`, `className`, `import`, a component wrapper (`export default function App`). Each one gives the error `unsupported` with its name. The test in section 13 counts the errors, and the counts decide what version 1.1 adds.

## 4. Components (version 1)

`iui-catalog-v1.json` is the source. The names of #279 stay, except `TabPanel` (use `{tab === "A" && <Col>…</Col>}`) and `Diff` (use `Code`).

| Component | Props (**required**) | Children |
|---|---|---|
| `Card` | title, subtitle | any |
| `Row`, `Col` | none | any |
| `Grid` | cols (1 to 4) | any |
| `Text` | variant, tone | text |
| `Badge` | **label**, tone | none |
| `Metric` | **label**, **value**, delta, tone | none |
| `Button` | **label**, **onClick**, variant | none |
| `Slider` | **label**, **value**, **min**, **max**, **onChange**, step | none |
| `Tabs` | **value**, **options** (list, at most 8), **onChange** | none |
| `Table` | **columns** (list, at most 12) | `Tr` only |
| `Tr` | **cells** (list; not more than the columns) | none |
| `BarChart` | **items** (list of `[label, number]`, at most 24), unit | none |
| `Code` | **code**, lang (`diff`, `ts`, ...) | none |
| `Progress` | **label**, **value**, max | none |
| `Divider` | none | none |

- `variant` of `Text`: `body muted bold mono heading`. `variant` of `Button`: `primary secondary ghost`. `tone`: `default ok warn danger accent`.
- A list prop is an array literal, the name of a declaration that is one, or `a ? list : list`. A string is an error. So `"1,234 USD"` stays one cell.
- `Code` uses the highlighter that the frontend has. For a plain code change without a control, the prompt asks for a normal `diff` fence.
- A component has no style props. It must look right with only its required props.

## 5. Errors

| Kind | Examples | What the user sees |
|---|---|---|
| Block error | `syntax`, `unexpected-end`, `unsupported`, `unknown-component`, `unknown-name`, `missing-prop`, `bad-prop`, `bad-child`, `not-constant`, `duplicate-name`, `too-large`, `empty` | The source as a code block, and one line: `This view cannot be drawn: unknown name "count" (line 4)` |
| Warning | `unknown-prop`, `bad-value` (an enum value that is not known) | The view, without that prop. The warning goes to the log |
| Value | `n/a` | The view, with `n/a` in that place |

- The checker looks at the whole block, also at branches that are not drawn.
- A block error is final: more text cannot repair it (section 6). So the frontend can switch to the source at once.
- There is no automatic repair turn in version 1. It costs tokens, and the answer is already in the Markdown. Phase 2 adds a button that puts the error into the input box (section 8.4).

## 6. Streaming

`closed` is true when the fence has its closing line, or when the message has ended. A fence that is still open when the message ends (stop, token limit) is `unexpected-end`.

| At the end of an open text | Rule |
|---|---|
| A declaration without its end | waits |
| A start tag without `>` | waits |
| `{…}` without `}` | waits, except for the element in `{cond && <X>…` |
| An open element | is closed for now |
| Element text | is shown as it arrives |
| No element yet | the frontend shows one quiet line, "Preparing the view" |

Three rules, tested on every prefix of every valid test case and of damaged copies:

- **P1.** A prefix of a valid block never gives an error, and the last update gives the same view as one parse of the whole text.
- **P2.** When a prefix gives an error, every longer prefix gives an error too.
- **P3.** A node keeps its `id` and `type` while text arrives.

State:

- The frontend keeps one runtime for each block, by the message id and the number of the `iui` fence in the message (first, second, ...). It does not use the index of the Markdown block, because more text can join two blocks.
- A state gets its first value once, when its declaration is complete. A value that the user changed stays.
- The state is not saved. After the session is opened again, the view shows the start values.

## 7. Limits

| Limit | Value | When it is reached |
|---|---|---|
| Source | 16,000 characters | `too-large` |
| Elements / levels | 300 / 12 | `too-large` |
| Declarations | 48 | `too-large` |
| Levels of an expression | 24 | `too-large` |
| Operators, indexes and members in one expression | 500 | `too-large` |
| Text of one value | 2,000 characters | `n/a` |
| Evaluation steps for one draw | 20,000 | `n/a` |
| Rows of a table | 100 | `+N more rows` under the table |

Without the text limit, a source of 967 characters makes 268 million characters. Without the limit of operators, `1+1+...` uses up the stack of a recursive evaluator, although nothing in it is nested. Lengths are in UTF-16 units, as in JavaScript.

## 8. Frontends

### 8.1 All

- A block is drawn only in the text of an assistant message. In a user message, a plan, a question, a permission card or a thought, `iui` is a normal code block.
- The frame is drawn by the frontend, not by the model. It has the label "Interactive view · changes only this view" and the actions `Source` and `Copy source`. The view cannot draw outside its frame.
- "Copy message" copies the Markdown with each block replaced by its `snapshot()`.
- `snapshot()` is plain text: `label: value` for a metric, a slider and a progress bar, `a | b` for a table row. The open tab is written in its place. Then each other tab is written with its name and the lines that differ.

### 8.2 VS Code

1. **Closed fence.** `Block` of kind `code` gets `closed: boolean`. In markdown-it, a fence token covers one line more than its content plus the opening line when it has a closing line.
2. **Keep the element.** `drawText` now removes and builds the tail at each draw (every 80 ms). A slider that the user drags is then removed from the page. Keep the root element of each block in the store. Compare the wanted child nodes with the present ones by identity, and change only the ones that differ. The root element must not leave the document.
3. **Update, do not rebuild.** After `dispatch`, compare nodes by `id`. Same `id` and `type`: set the changed props on the same element. Do not write `value` to an input that the user holds.
4. **CSS.** `.iui-stage[hidden] { display: none; }`. Set sizes with `element.style`, not with a `style` attribute, because the content security policy blocks the attribute. Use `--vscode-*` colours, and `--vscode-contrastBorder` in high contrast.
5. **Keyboard and screen reader.** `Slider`: a native range input with a label and `aria-valuetext`. `Tabs`: the full tab pattern (arrow keys, one tab stop) or plain buttons with `aria-pressed`, not `role="tab"` without the keys. `BarChart`: the value as text beside each bar. A tone is never the only sign. A redraw is not a live region.

### 8.3 Desktop app

- nsh 0.10 `TextView` takes `extensions={[{ name: "iui", language: "iui" }]}` and `renderCustom`. The text is not split by the app. `nsh/base` has `Slider`, `Tabs`, `Progress` and `Button`.
- nsh renders the custom block again while it is being written, so the runtime is kept outside the component, as in VS Code.
- The runtime makes new node objects at each action. The view keeps its elements: `Each` with the node id as the key, and `If` around a control. `.map()` and `? :` build again when what they read changes, and a slider that is built again loses the drag.
- The answer that is being written has one key for all answers of the session. A source that does not go on from the last one is another block: it starts with its own values.
- The app is TypeScript. It uses a copy of the core of the extension, and a test keeps the two equal.

### 8.4 Values for the model (phase 2)

When the user changed something, the frame shows "Use these values". It puts a line such as `Bagels = 12, tab = After` into the input box. The user can edit it and sends it, or not. Nothing is sent by the click. The same way, "Ask for a fix" puts the text of a block error into the input box.

### 8.5 Terminal (`zypi`)

A closed `iui` fence is drawn as `snapshot()` in a frame, with the hook that Mermaid uses (`pi-markdown/src/parse.rs`), the same `Copy Source` action, and a setting `auto | on | off`. An open fence shows its source. There are no controls. `zypi` does not announce X18 itself: it shows the blocks of a session of the daemon (`zypi attach`), and of an old session. This needs the parser, the checker, the evaluator and `snapshot()` in Rust, and no streaming, state or actions. The crate is in the `tui` workspace, because the pager must not depend on `zycode_*` crates.

### 8.6 Before a frontend can draw blocks

Desktop app, `zypi` and the Agents window show one line, "Interactive view (open this chat in VS Code)", in place of the source, with `Copy source`. The Agents window gets text in small parts, so its projection holds back at most one line, until it knows if the line opens an `iui` fence. A block that is not closed ends with the list item or the quote that it is in, as in CommonMark: the text after it stays.

The chat gateway shows the same line. With `backend = "daemon"` it is a client of the daemon, and a chat of the desktop app can go on there.

## 9. Negotiation (X18)

- Client: `clientCapabilities._meta["pi/capabilities"].intelligentUi = {"version": 1, "components": ["Card", "Row", ...]}`.
- Agent: `agentCapabilities._meta["pi/capabilities"].intelligentUi = {"version": 1}`, only when the feature is on.
- A client that announces X18 draws at least the `base` components of the catalog (`Card Row Metric Slider Button Text`), which the example in the prompt uses. The engine adds only those of the other components that the client named. So a new engine never teaches an old client's model a component that the client cannot draw. A version that the engine does not know: no prompt.
- `true` is not a valid value.
- The engine adds the prompt when: the setting is on, **and** the client announced X18, **and** the session is interactive (no sub-agent, no headless run, no chat gateway). This is its own condition. It does not use the one of Plan mode.
- The daemon serves several clients with one prompt. It announces X18 only after 8.6 is in all its clients. For the engine, the client is then the daemon and not the chat gateway. So the daemon opens the session of a remote client with `_meta.intelligentUi: false`, and the engine leaves the prompt out. This is a key of its own, not `planMode`.

Setting, off by default, read by both engines (`~/.zycode/agent.toml`):

```toml
[intelligent_ui]
enabled = true
```

The setting is for writing new blocks. A client draws the blocks of old sessions also when it is off.

## 10. Prompt

`iui-prompt-v1.txt` is about 2,600 characters with all components (#279 has about 1,500). The gap `{{components}}` gets the `prompt` text of each component from the catalog. Both engines use the same two files. An engine leaves out `ask_user_question` when the session does not have it. It says, in this order: when to use a block, the rules (text first, no TeX because VS Code shows it as source, controls change only the view, only what is shown works), one example that uses most of the language, the rest of the language (two setters in one button, `Math.ceil` for a count that must be enough) and of the components. Tests parse the example, and run the button that sets two values and the count that is rounded up.

Use a block for: a sizing or cost calculation, a trade-off, measured numbers side by side. Do not use it for: status, plans, lists, code changes, questions (`ask_user_question`), a table that nothing changes. At most one block in a reply.

## 11. Security

| Threat | Answer |
|---|---|
| Model text runs as code | No `eval`; own parser; text only through `textContent` or a native text control |
| Data leaves through a link or an image | There is no URL in any prop |
| A view that looks like an approval ("Approve" button) | The frame says that it changes only the view. A block is not drawn in a card of zycode. The prompt forbids it. A click has no effect outside the block |
| Prototype access | Names are looked up in a map; the only members are the ones in 3.2; the catalog lookup uses own keys only |
| Too much work | Section 7 |
| `<HtmlView>` | Not in this design. It needs its own spec and the owner's decision. X17 already shows pages of MCP servers |

## 12. Work and order

| Step | Content | Size (estimate) |
|---|---|---|
| 1. #279, reworked | Core (parser, checker, evaluator, snapshot), VS Code adapter, catalog, setting, X18, prompt from one file, tests | about 1,000 lines core, 450 lines adapter |
| 2. Test with real models | Section 13. **Gate:** no further step before the numbers are met | a script and one run |
| 3. Fallback | 8.6 in three clients | about 200 lines |
| 4. Desktop app | 8.3, 8.4; the daemon announces X18 | about 400 lines |
| 5. Terminal | 8.5 | about 1,200 lines Rust |

`<HtmlView>` is after step 5, if ever.

State on 2026-12-27: steps 3 to 5 were written before the gate of step 2. The test with real models was not run (the owner, 2026-12-25: not yet). So the setting stays off by default until the numbers of section 13 are met.

## 13. Tests

- `tests/conformance/iui/iui-v1.json`: `cases` (source, warnings, snapshot, steps with a snapshot after each), `errors` (source, code, line), `numbers`. TypeScript and Rust run the same file.
- P1, P2 and P3 on every prefix of each case, and on damaged copies.
- VS Code, in Chrome: drag the slider while text arrives; two `input` events keep the focus; `Source` hides the view; the block in a list; a stopped answer.
- The prompt of both engines is equal, and it is there only in the cases of section 9.

**Real models.** 24 questions, 3 models, 3 runs each. 12 questions should get a block (for example: "How many workers do I need for N requests per second at 80 ms each?", "Compare the three cache sizes that you just measured", "What does this cost for each month if traffic doubles?"). 12 should not (for example: "What failed in CI?", "Rename this function", "Which of these two libraries do you want me to use?").

| Number | Goal |
|---|---|
| Blocks without an error at the first try | 95 % or more |
| Replies whose Markdown has the complete answer | 95 % or more |
| Blocks for the 12 questions that need none | 10 % or less |
| A number in the block that differs from the Markdown | none |

If the first number is under 95 %, use the error counts to change the prompt or the language, and test again. If the owner does not find the blocks useful, stop here: the setting stays off, and only VS Code and the prompt have code for it.

## 14. What changes in #279

| # | Now | Change |
|---|---|---|
| 1 | A wrong name, a missing function, a division by zero give `0` or nothing | Sections 3.5 and 5 |
| 2 | Evaluates while it parses, at each draw | AST, check once, evaluate many times |
| 3 | `"{x} g"` in quoted props | ``{`${x} g`}``; a quoted prop is plain text |
| 4 | `cells="a,b"`, `options="A,B"`, `items="A:10; B:25"`, `columns="A,B"` | Lists |
| 5 | `Diff`, `TabPanel`, 12 helper functions | `Code`, `{cond && <X/>}`, `Math.*`, `toFixed`, `toLocaleString` |
| 6 | `const total = …`, `setN(n => n + 1)`, two setters in one click do not work | They work |
| 7 | `intelligentUi: true` | Version and component list |
| 8 | Always on | `[intelligent_ui] enabled`, off |
| 9 | The condition of Plan mode | Its own condition |
| 10 | The slider is rebuilt at each event and at each draw of the text | 8.2, points 2 and 3 |
| 11 | Two prompt texts | One file |
| 12 | The key of a block is its index | The number of the fence |

## 15. Not checked

- No real model wrote a block in this format. No frontend was run with it.
- The rules in 3 to 7 ran in a prototype of about 370 lines: 20 valid and 28 wrong sources with P1 to P3 on each prefix (8,041), and 18,000 damaged copies without a crash or an endless loop. The code of #279 draws a view and gives no error for 25 of the 28 wrong sources. The nsh parts come from the nsh 0.10.0 documentation. The rule for the closed fence in markdown-it comes from its known behaviour and was not run.
- The sizes in section 12 are estimates.

## 16. Sources

- [How we built Intelligent UI](https://openai.com/index/how-we-built-intelligent-ui/) (OpenAI) and the [report of The New Stack](https://thenewstack.io/chatgpt-intelligent-ui-compiler/): real syntax, defaults, open tags closed while streaming, state kept, a wrong colour replaced.
- [A2UI 1.0](https://a2ui.org/specification/v1.0-a2ui/) and its [catalogs](https://a2ui.org/concepts/catalogs/): the client names what it can draw, the agent chooses from that; error codes; input stays local until an action.
- [OpenUI renderer](https://www.openui.com/docs/openui-lang/renderer) and [its benchmark](https://www.openui.com/blog/generative-ui-benchmark) (by the maker): error codes; 96.5 %, 95.7 % and 80.2 % valid output for three formats; about 7 % errors at the first try in production.
- [json-render](https://unpkg.com/@json-render/core@0.22.0/README.md): the prompt is made from the catalog.
- [Adaptive Cards](https://learn.microsoft.com/en-us/adaptive-cards/rendering-cards/implement-a-renderer): a card with a version that is too new shows its fallback text.
- [ChatGPT help](https://help.openai.com/en/articles/20001598-intelligent-ui-in-chatgpt) and a [request for an off switch](https://community.openai.com/t/feature-request-add-a-toggle-to-disable-intelligent-ui-interactive-buttons/1408083).
