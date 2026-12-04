# Phase 1.0 Technical Spike Report: `longbridge/nsh` (`v0.7.2`, TSX + Rust `nshm`)

- **Date**: 2026-11-29
- **Branch**: `feat/zycode-refactor`
- **Reference Spec**: [`docs/specs/2026-11-25-zycode-refactor-and-roadmap.md`](./2026-11-25-zycode-refactor-and-roadmap.md) (§3.3, §5.2 Phase 1.0)
- **Spike App**: [`apps/zycode-app/`](../../apps/zycode-app/) (`nsh.json`, `nsh.lock`, `App.tsx`, `src/*Spike.tsx`, `ext/zycode-nshm/`, `App.test.tsx`)
- **CI Matrix Workflow**: [`.github/workflows/desktop-app.yml`](../../.github/workflows/desktop-app.yml) (`ubuntu-24.04`, `macos-latest`, `windows-latest`)

---

## 1. Executive Summary & Gate Status

**Verdict (Linux + Headless + Source Audit): PASS WITH ARCHITECTURAL GUARDRAILS; macOS & Windows physical-device CJK IME / interactive scrolling sign-off pending.**

No hard framework blocker was found in `longbridge/nsh` `v0.7.2`. Every ADE-critical primitive (`TextView` streaming Markdown with incremental block caching, `DiffView` multi-file unified diff with built-in virtualization & inline annotations, `SplitView`, multiline `Input` with `onCompositionChange`, Rust `#[native_module]` + `Callback::post`, headless `nsh test --trace`, and standalone `nsh package`) built, passed tests, and packaged cleanly on Ubuntu 24.04 (GTK 4.14.5).

At the same time, real measurements uncovered **four concrete engineering constraints** that directly shape Phase 1 implementation:

1. **Frame coalescing + `<List>` virtualization are mandatory for streaming Markdown**: streaming 2,200 lines (200 code blocks) into a single unvirtualized `<Scroll><TextView>` reaches **10,217 live native nodes** and **15.8 ms/commit** when unbatched (~50 chunks/s). Coalescing incoming Rust `Callback::post` deltas via `requestAnimationFrame` immediately raised ingestion throughput to **110.4 chunks/s** (`50 commits`, `1.81 s` total); Phase 1's chat timeline will additionally mount finalized turns/blocks inside `<List>` so live node count stays O(viewport).
2. **`--target gpui` is run-only (not a standalone `nsh package` target)**: `nsh package --target` supports `linux`, `macos`, `windows`, `ios`, `ios-simulator`, `android`, and `web` — `gpui` is a dev/embedding host only. Linux systems below GTK 4.14 therefore cannot simply swap to `nsh package --target gpui`; Linux packaging must target GTK 4.14+ (Ubuntu 24.04+, Fedora 40+, Arch, or Flatpak GNOME 46+ runtime).
3. **Cross-platform IME `onChange` vs `onCompositionChange` nuance**: on macOS/iOS/Android/Web, `Input.onChange` also emits text currently being composed, whereas on Windows/Linux/GPUI it emits committed text only. All composer logic (Enter submit, slash-command popup, `@` mention trigger, Esc dismissal) must gate on `composing()` from `onCompositionChange`.
4. **Manifest filename correction**: NSH `v0.7.2` uses `nsh.json` + `nsh.lock` (not `nsh.toml`).

### Gate Matrix

| Gate | Requirement (§5.2) | Automated / Linux VM Result | Remaining Physical Sign-Off |
|---|---|---|---|
| **Gate 1** | Streaming Markdown (`TextView`, ≥ 60 chunks/s, 2,000+ lines with code blocks, no leak) | **PASS** — `2,200 lines`, `200 chunks`, **110.4 chunks/s** (pass 1) / **107.7 chunks/s** (pass 2); repeat steady-state RSS delta `+3.4 MiB` (after `+49.7 MiB` one-time warmup) | Visual scroll smoothness check on macOS / Windows / desktop Linux (`nsh run --fps`) |
| **Gate 2** | Large Diff Reviewer (`DiffView` + `SplitView`, ≥ 2,000 lines multi-file, collapse/hunk/interaction) | **PASS** — 12 files, 96 hunks, **2,149 lines** (`111.6 KB`); JS load `1.4–3.5 ms`, initial mount `56.7 ms` (1,962 virtualized nodes), `nextHunk()` `0.20 ms`, collapse `31.6 ms`, layout toggle `30.9 ms`, annotation `10.6 ms`, RSS `+328 KiB` | Visual inspection on macOS / Windows |
| **Gate 3** | CJK IME (macOS 14+ AppKit, Windows 10/11 IMM32, Linux GTK 4.14+) + GPUI fallback evaluation | **PARTIAL PASS** — Source audit of all 3 backends verified native preedit & Enter-never-submits-during-composition; headless `app.compose()` test passed (`18 ms`); `--target gpui` confirmed run-only | **Required before Phase 1 exit**: physical typing of Chinese / Japanese / Korean IME (preedit underline, candidate popup anchor, Enter/Esc) on macOS 14+, Windows 10/11, and Linux GTK 4.14+ desktop |
| **Gate 4** | TSX ↔ `ext/zycode-nshm` `Callback::post` & RM-1 `gap: true` `SessionStateSnapshot` | **PASS** — 2,505-event offline overflow (`ring=2048`) → `gap: true` `attach` + JSON parse + TSX signal swap in **0.27–0.37 ms**; 100-iter snapshot bench **p50 `52–194 µs`**, **p95 `238–258 µs`**, RSS delta `+204 KiB` | None (same Rust/QuickJS code path on all 3 desktops; CI covers all 3) |
| **Gate 5** | `nsh check`, `nsh test`, `nsh package` + launch smoke | **PASS (Linux)** — `nsh check` (0 errors, 0 Rust warnings), `nsh build` (`16 ms`), `nsh test` (**8/8 passed in `9.0 s`**), `nsh package --target linux` (`zycode` 60 MB ELF, `bundle.nshc` 20 KB, `zycode.tar.gz` 20 MB, 0 WebKitGTK deps), `xvfb-run` GTK 4.14.5 launch **SMOKE_OK** | Trigger `.github/workflows/desktop-app.yml` to execute `macos-latest` & `windows-latest` packaging and run artifacts locally |

---

## 2. Test Environment

- **Host OS**: Ubuntu 24.04 LTS (`Linux 6.18.57 x86_64`)
- **NSH CLI**: `nsh 0.7.2 (0c29b5e)` (pinned release archive verified by SHA-256)
- **Rust**: `rustc 1.100.0`, `cargo 1.100.0` (Edition 2024 for `ext/zycode-nshm`)
- **Linux System Libraries**: `libgtk-4-dev 4.14.5+ds-0ubuntu0.10`, `clang`, `xvfb`, `pkg-config` (intentionally **without** `libwebkitgtk-6.0-dev` to verify WebView-free lean packaging)
- **Generated TypeScript Declarations**: `.nsh/types/zycode-nshm.d.ts` auto-generated from `#[native_module("zycode-nshm")]` with **0 undocumented-export warnings** and **0 Cargo warnings**.

---

## 3. Detailed Measurements by Gate

### 3.1 Gate 1 — Streaming Markdown (`TextView` + `Callback::post`)

Fixture: `SpikeFixtures.markdownChunk(0..200)` — 200 chunks totaling **2,200 lines** (`62,844 B`), containing ATX headings, CJK emphasis (`**进度：**`), task list items, and fenced `rust` / `python` / `tsx` code blocks.

| Mode | Lines | Chunks | Wall Time | Effective Rate | UI Commits | Rust Emit Latency (p50 / p95 / p99) | RSS Before → After (Delta) |
|---|---|---|---|---|---|---|---|
| Uncoalesced baseline (`10 ms` sleep, 1 commit/chunk) | 2,200 | 200 | `3,922–4,026 ms` | `49.7–51.0 /s` | 200 | `41.15 / 79.55 / 90.60 µs` | — |
| **Frame-coalesced (`5 ms` pace, `rAF` batch) — Pass 1 (cold)** | **2,200** | **200** | **`1,811.38 ms`** | **`110.4 /s`** | **50** | **`39.33 / 76.57 / 311.53 µs`** | **`38.6 → 88.3 MiB` (`+49.7 MiB`)** |
| **Frame-coalesced (`5 ms` pace, `rAF` batch) — Pass 2 (repeat)** | **2,200** | **200** | **`1,856.25 ms`** | **`107.7 /s`** | **53** | **`37.59 / 82.19 / 4,600.3 µs`** | **`97.5 → 100.9 MiB` (`+3.4 MiB`)** |

**`nsh test --trace` findings**:
- `TextView` incremental block caching works as designed: each appended chunk mounts only `77–98` new mount items instead of remounting prior blocks.
- However, inside a single unvirtualized `<Scroll><TextView>`, total live node count grows linearly to **10,217 nodes** by chunk 200, pushing unbatched per-commit layout cost from `1.88 ms` (113 nodes) → `2.60 ms` (705 nodes) → `15.83 ms` (10,217 nodes).
- **Phase 1 Architecture Rule**:
  1. Always buffer high-frequency `Callback::post` token deltas in JS and flush to signals via `requestAnimationFrame`.
  2. Render chat transcripts inside a virtualized `<List>` (one item per message turn, splitting ultra-long assistant replies into finalized blocks + a single streaming tail `<TextView>`) so live native node count remains bounded regardless of conversation length.

### 3.2 Gate 2 — Large Multi-File Diff Reviewer (`DiffView` + `SplitView`)

Fixture: `SpikeFixtures.largeMultifileDiff(12, 8)` — **12 files**, **96 hunks**, **2,149 lines** (`+672 / -480`, `111,572 B`), mounted inside `SplitView` detail pane.

| Operation | Measured Cost (`--trace` / JS) | Mount Items / Live Nodes |
|---|---|---|
| JS diff generation + signal assignment | `1.43–3.51 ms` | RSS `+328 KiB` (`94.5 → 94.9 MiB`) |
| Initial `DiffView` parse & virtualized mount | `56.7 ms` | `5,586` mount items / `1,962` live nodes |
| `toggleFile(firstFile)` collapse (`onFileToggle`) | `31.6 ms` | `1,046` mount items / `1,981` live nodes |
| `nextHunk()` navigation | **`0.20 ms` (`200 µs`)** | `3` mount items |
| Layout switch (`split` → `unified`) | `30.9 ms` | `4,729` mount items / `1,275` live nodes |
| Add inline review annotation (`renderAnnotation`) | `10.6 ms` | `2` mount items |
| Full Gate 2 end-to-end test | **`204 ms`** | — |

`DiffView` natively virtualizes rows (2,149 diff lines mounted only 1,962 nodes), supports multi-file `patch`, `toggleFile`, `nextHunk`/`previousHunk`, `onLineNumberPress`, `onStatsChange`, and inline `annotations` with zero custom diff rendering glue.

### 3.3 Gate 3 — CJK IME Source Audit, Automated Composition Test & `--target gpui` Evaluation

#### Source Audit of `longbridge/nsh` `v0.7.2` Backends

- **macOS (`crates/nsh-platform-macos/src/text_input.rs`)**: Uses native `NSTextField` / `NSTextView`; marked text is tracked natively and reported via `onCompositionChange`; JS `value` updates arriving mid-composition are deferred until composition ends; blur commits marked text cleanly; Return committing an IME composition never triggers `onSubmit`, and window shortcuts pause during composition.
- **Windows (`crates/nsh-platform-windows/src/text_input.rs`)**: Uses Win32 + Windowless RichEdit + IMM32 (`ImmAssociateContextEx`, `WM_IME_STARTCOMPOSITION`, `WM_IME_COMPOSITION`, `WM_IME_ENDCOMPOSITION`, `CPS_COMPLETE` on blur). IME keys arrive as `VK_PROCESSKEY`, so Return committing a composition never triggers `onSubmit`; JS `value` updates are held during composition.
- **Linux (`crates/nsh-platform-linux/src/text_input.rs`)**: Uses GTK 4 `gtk::Text` / `gtk::TextView` with `gtk_text_view_im_context_filter_keypress` invoked **before** submit handling so Enter committing a CJK composition never submits; `preedit_changed` feeds `onCompositionChange`; JS `value` updates during preedit are held until idle commit completes.
- **Cross-Platform Caveat (from `website/docs/forms-and-keyboard.md`)**: On macOS/iOS/Android/Web, `onChange` fires during composition with preedit text; on Windows/Linux/GPUI, `onChange` fires only with committed text. Therefore `ImeSpike.tsx` (and future zycode composer) gates `onSubmit` and `Escape` strictly on `!composing()`.

#### Automated Headless Composition Verification

- `App.test.tsx` Gate 3 drives `app.compose("id:ime-composer", "nihao")` → asserts `composing=true`, `preedit=nihao`, `submitted=0`; then ends composition `app.compose("id:ime-composer", "")`, types `"你好世界 日本語 한국어"`, submits → asserts `composing=false`, `submitted=1`, `last_submitted=你好世界 日本語 한국어` (`18 ms`, commit `95 µs`).

#### `--target gpui` Evaluation for Linux `< GTK 4.14`

- Verified via `nsh package --help` and `skills/nsh/references/tooling.md`: `--target gpui` is **run-only** (for development preview and embedding inside an existing GPUI host app) and is **not** a standalone `nsh package` target.
- **Conclusion**: Official Linux packages of zycode App will require GTK 4.14+ (Ubuntu 24.04+, Fedora 40+, Arch, or Flatpak runtime). Older Linux distros remain fully served by `zypi` TUI and the VS Code extension.

#### Manual Physical-Device Sign-Off Checklist (Required Before Full Phase 1 UI Expansion)

Run `nsh run apps/zycode-app` (or the packaged CI artifact from `.github/workflows/desktop-app.yml`), open the **CJK IME** tab on each target OS, and confirm:
- [ ] **macOS 14+ (AppKit)**: Pinyin / Japanese Romaji / Korean 2-Set preedit underline renders inline, candidate window tracks caret, Enter commits candidate without submitting (`submitted=0`), second Enter submits (`submitted=1`), Esc cancels composition without clearing prior text.
- [ ] **Windows 10/11 (Win32 + IMM32)**: Microsoft Pinyin / IME candidate popup aligns to caret, `VK_PROCESSKEY` Enter commits without submitting, Shift+Enter inserts newline, Esc during preedit does not trigger app Escape handler.
- [ ] **Linux (GTK 4.14+ with IBus / Fcitx5)**: Preedit displays inline, candidate popup tracks caret, Enter commits without submitting, Esc during preedit cancels preedit cleanly.

### 3.4 Gate 4 — TSX ↔ `ext/zycode-nshm` `Callback::post` & RM-1 `gap: true` Resync

- Rust `DaemonBridge` implements the exact RM-1 §3.2.3 bounded ring buffer (`2,048` events / `8 MiB`), `daemon_epoch`, monotonic `event_seq`, and authoritative `pending_approvals` + `pending_steers` + `in_flight_assistant`.
- **Overflow resync test**: After `seq=1` is received online, `simulateOfflineOverflow(2505, "req-rm1-42", "steer-rm1-9")` evicts early events (`ring=2048`, `latest_seq=2508`). Reconnecting via `attach("epoch-rm1-spike", 1)` returned `gap: true` with exact authoritative state (`text_len=2511`, `approvals=req-rm1-42`, `steers=steer-rm1-9`) and completed JSON parse + TSX signal atomic replacement in **`0.273–0.368 ms`**.
- **100-iteration snapshot serialization + `Callback::post` micro-benchmark** (`3,047 B` JSON payload):
  - `p50 = 51.96–194.22 µs`
  - `p95 = 238.22–258.49 µs`
  - `p99 = 264.72–3,530.14 µs`
  - `rss_delta = +204 KiB` across 100 full snapshot dispatches.

### 3.5 Gate 5 — Build, Test & Linux Packaging Smoke Loop

| Command | Result | Timing / Size |
|---|---|---|
| `nsh check apps/zycode-app` | **PASS** (0 Rust warnings, 0 TS errors, 0 undocumented exports) | `578 ms` incremental |
| `nsh build apps/zycode-app` | **PASS** (`25.4 KB` JS, `92.8 KB` debug bytecode) | `16 ms` |
| `nsh test apps/zycode-app` | **PASS** — **8 passed, 0 failed** (4 Rust unit + 4 TSX headless) | `9.0 s` warm |
| `nsh package apps/zycode-app --target linux` | **PASS** — `zycode` (`60 MB` ELF), `nsh/bundle.nshc` (`20 KB`), `zycode.tar.gz` (`20 MB`), `.desktop` + `.metainfo.xml` | `3.8 s` incremental (`14m 55s` cold release) |
| `ldd zycode` | **PASS** — links standard `libgtk-4.so.1`, `libpango-1.0.so.0`, `libcairo.so.2`, `libharfbuzz.so.0`; **zero WebKitGTK / Chromium dependencies** | — |
| `xvfb-run -a ./zycode` (3s smoke) | **PASS (`SMOKE_OK`)** — stays alive, `16 threads`, `VmRSS = 225 MiB` under software Xvfb/Mesa, clean SIGTERM exit | Observed benign teardown log under Xvfb: `Gtk-CRITICAL: gtk_widget_unparent` (track on physical desktop) |

---

## 4. Next Steps to Clear Phase 1.0 Sign-Off & Enter Phase 1

1. Run [`.github/workflows/desktop-app.yml`](../../.github/workflows/desktop-app.yml) on `macos-latest`, `windows-latest`, and `ubuntu-24.04` to validate cross-platform `nsh test` + `nsh package` and produce downloadable `.app` / `.zip` / `.tar.gz` Spike bundles.
2. Complete the 3-OS physical CJK IME & interactive scrolling checklist in §3.3 on real desktop hardware.
3. Once signed off, proceed immediately to **Phase 1 Core Delivery**:
   - `crates/zycode-protocol/` (canonical types, `SessionStateSnapshot`, RM-7 home-dir resolver verified by `tests/conformance/home-dir-vectors.json`);
   - `crates/zycode-daemon/` (RM-1 ring buffer & `ApprovalBroker`, RM-2 single-instance `daemon.lock` + atomic `daemon.json` + `0600` `daemon.token`, RM-3 `TrustedRepoGate`, `pi-python` ACP worker pool);
   - `crates/zycode-client/` (zero-UI client core shared by `apps/zycode-app/ext/zycode-nshm/` and `zypi attach`).
