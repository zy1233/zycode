# zycode App (`apps/zycode-app`)

Cross-platform desktop & mobile ADE built with [`longbridge/nsh`](https://github.com/longbridge/nsh) (`v0.7.2`, TSX UI + Rust `ext/zycode-nshm` mixed template).

Currently implements the **Phase 1.0 Technical Spike** (roadmap §5.2):

1. **Gate 1 — Streaming Markdown (`src/MarkdownSpike.tsx`)**: streams 200 chunks (2,200+ lines with headings, CJK emphasis, task lists, and fenced Rust/Python/TSX code blocks) at ≥ 60 chunks/s via `nsh/base` `TextView` (`options={{ streaming: true }}`, `streamingCaret`) and Rust `Callback::post`.
2. **Gate 2 — Large Diff Reviewer (`src/DiffSpike.tsx`)**: loads a 10-file, 80-hunk, 2,000+ line unified diff inside `SplitView` + `DiffView` with file collapse, hunk navigation, split/unified layout switching, and inline review annotations.
3. **Gate 3 — CJK IME Composer (`src/ImeSpike.tsx`)**: multiline `Input` (`submitBehavior="submit"`) with `onCompositionChange` guard, Enter-to-commit vs Enter-to-submit separation, and Esc isolation for manual sign-off on macOS 14+ (AppKit), Windows 10/11 (Win32 + IMM32), and Linux (GTK 4.14+).
4. **Gate 4 — TSX ↔ `ext/zycode-nshm` Bridge (`src/BridgeSpike.tsx`)**: Rust-owned RM-1 bounded 2,048-event ring buffer, `Callback::post` delivery, >2,500-event offline overflow → `gap: true` `SessionStateSnapshot` atomic replacement, and 100-iteration snapshot serialization micro-benchmark.
5. **Gate 5 — Test & Packaging Loop**: `nsh check`, `nsh build`, `nsh test` (Rust `cargo test` + headless TSX tests + `--trace`), and `nsh package --target <linux|macos|windows>`.

## Commands

Requires `nsh 0.7.2`, Rust, and platform SDKs (on Ubuntu 24.04+: `libgtk-4-dev clang`).

```bash
# Type-check Rust nshm + TSX (regenerates .nsh/types/zycode-nshm.d.ts)
nsh check apps/zycode-app

# Run Rust unit tests + headless TSX spike tests
nsh test apps/zycode-app

# Run with NSH commit/mount trace instrumentation
nsh test apps/zycode-app/App.test.tsx --trace

# Run interactively on the local desktop host (for manual CJK IME & scrolling sign-off)
nsh run apps/zycode-app --fps

# Package a standalone native app for the current desktop OS
nsh package apps/zycode-app --target linux   # or --target macos / --target windows
```

See [`docs/specs/2026-11-29-phase1-nsh-spike-report.md`](../../docs/specs/2026-11-29-phase1-nsh-spike-report.md) for measured results and platform sign-off status.
