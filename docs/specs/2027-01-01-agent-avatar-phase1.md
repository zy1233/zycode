# Agent Avatar & Companion (Phase 1)

## 1. Goal

Bring an approachable, stateful agent companion experience (inspired by Meta Muse's avatar layer) to `zycode` desktop and mobile:

1. **Stateful companion presence**: a single live visual indicator of what the active session is doing right now (`idle`, `thinking`, `working`, `waiting_approval`, `done`, `error`, plus connection states `offline` and `connecting`) computed once in `crates/zycode-protocol/src/companion.rs` and shared by desktop and mobile — with progressive disclosure on click rather than noisy chrome.
2. **Instant out-of-the-box presets**: 3 original built-in 6-mood vector characters (**Pipi**, **Mochi**, **Kuro**) matched to the Paper & Ink palette so the feature works with zero API keys configured.
3. **Local media import**: import a user-owned image (`png`, `jpg`, `jpeg`, `webp`, `gif` up to 10 MiB) or short looping clip (`mp4`, `mov`, `webm` up to 30 MiB) as either a new custom face or a single mood slot override on the active custom face, stored locally under `<home>/avatars/<face_id>/`.
4. **Display-only companion name & separate opt-in persona**:
   - Avatar visibility (`enabled`), active look (`active_id`), and companion `name` are strictly visual and **never** modify the agent system prompt (switching built-in presets or hiding the avatar leaves both `pi-rust` and `pi-python` system prompts byte-for-byte identical).
   - Custom persona instructions are controlled by a separate opt-in boolean (`persona_enabled`, default `false`) alongside `persona` in `<home>/agent.toml` (`[avatar]`). Only when `persona_enabled = true` and `persona` is non-empty do `pi-rust` and `pi-python` append `## Assistant Persona\n<persona>` (never injecting `name`).
5. **Explicit slash command only**: `/avatar` (and `/avatar import`) opens Avatar Studio. Ordinary chat prose (such as `"换装系统的数据库表怎么设计？"`) is never intercepted and is always sent to the agent.

## 2. Shared State Machine (`crates/zycode-protocol/src/companion.rs`)

Both desktop (`ZycodeEnv.deriveCompanionState`) and mobile (`zycode_client::phone::timeline::Status.companion`) evaluate companion state through a single Rust function, `derive_companion_state`.

| Priority | Condition | `mood` | `activity` | Shared visual cue (Desktop & Mobile) |
|---|---|---|---|---|
| 1 | Link is `offline` | `idle` | `offline` | Calm resting portrait + **neutral muted** dot (`bg-muted-foreground/50`) and muted border; labeled Offline (never green idle, never red error) |
| 2 | Link is `connecting` | `thinking` | `connecting` | Thinking portrait + accent ring; labeled Connecting |
| 3 | Online & pending approvals or questions (`> 0`) | `waiting_approval` | `approval` or `question` | Raised paw + amber shield + amber dot/ring |
| 4 | Online & busy with running Swarm | `working` | `swarm` | Headphones + mini terminal + terracotta dot/ring (`done/total`) |
| 5 | Online & busy with running tool | `working` | `tool` | Headphones + mini terminal + terracotta dot/ring |
| 6 | Online & busy streaming assistant text | `working` | `responding` | Headphones + mini terminal + terracotta dot/ring |
| 7 | Online & busy thinking (or waiting for first token) | `thinking` | `thinking` | Glancing up with thought bubbles + warm ring |
| 8 | Online & session error present (or `last_stop_reason == "error"`) | `error` | `error` | Dizzy eyes + sweat drop + rose dot/ring |
| 9 | Online & clean turn completion window (`~8 s`, excluding `cancelled`) | `done` | `done` | Crescent smile + golden star + green dot/ring |
| 10 | Online & ready | `idle` | `idle` | Calm smile + green ready dot |

## 3. Relationship with VS Code Extension Avatars (§7e)

The VS Code extension already has its own avatar system specified in [`docs/specs/2026-11-04-vscode-extension-design.md`](2026-11-04-vscode-extension-design.md) (§7e and decisions D40–D42). The two surfaces serve distinct roles and remain deliberately decoupled in Phase 1:

| Aspect | VS Code Extension (§7e) | Desktop & Mobile Companion (Phase 1) |
|---|---|---|
| Visual role | **Static per-message avatars** next to user and assistant bubbles in the transcript | **Single live stateful companion** in the session header / empty state reacting to live session, tool, Swarm, approval, error, and link states |
| Built-in looks | 7 static model-family mascots (`claude`, `gemini`, `deepseek`, `openai`, `grok`, `kimi`, `qwen`) in `vscode/media/avatars/*.png`, with optional auto-switching by active model (`zycode.autoModelAvatar`) | 3 original 6-mood SVG companions (`Pipi`, `Mochi`, `Kuro`) matched to Paper & Ink |
| User avatar & account picture | Supported (`zycode.userAvatar`, opt-in `zycode.accountAvatar` per D40) | Out of scope (assistant companion only) |
| Config & storage | VS Code `settings.json` (`machine`-scoped per D41) and `<globalStorage>/avatars/` | `<home>/agent.toml` (`[avatar]`) and `<home>/avatars/<face_id>/` |
| System prompt effect | None | None for appearance or display `name`; only separate opt-in `persona_enabled = true` appends `## Assistant Persona` |
| Accessibility | Non-focusable decorative avatar triggers (`tabindex="-1"` per D42) | Interactive companion popover button on desktop with descriptive `accessibilityLabel`; non-interactive status badge on mobile |

**Future alignment**: VS Code §7e stays untouched in Phase 1 so existing VS Code settings (`zycode.*Avatar*`), machine-scope isolation (D41), and opt-in account-avatar guarantees (D40) keep working with zero breaking changes. In a later phase, VS Code can optionally read custom local images from `<home>/avatars/` as an avatar picker source, and desktop can optionally offer VS Code's model-family preset icons — while keeping per-message transcript avatars and live session presence cleanly separated.

## 4. Storage & Security Invariants

- **Non-secret config** lives in `<home>/agent.toml` under `[avatar]`:
  - `enabled` (bool, default `false`): show/hide companion in the desktop chat UI. Off by default (the user, 2027-01-01); the switch is in Avatar Studio (`/avatar`) and in Settings
  - `name` (string, default `"Pipi"`, max 64 chars): display-only companion name (never sent to system prompt)
  - `active_id` (string, default `"preset:pipi"`): `"preset:<slug>"` or validated custom `<face_id>`
  - `persona_enabled` (bool, default `false`): independent opt-in switch for appending `persona` to system prompt
  - `persona` (string, default `""`, max 2,000 chars): optional custom persona instructions, active only when `persona_enabled = true`
- **Asset directory**: `<home>/avatars/<face_id>/` stores `manifest.json` (`version` 1) and one media file for each mood that has one (`<mood>-<id>.<ext>`). Each import gets a new file name, because the UI caches a picture by its URL. The new file and the manifest are written first, and the old file goes last, so a failed import keeps the old picture. Missing moods fall back to `idle`.
- **Path & media safety**: face IDs and mood keys are strictly allow-listed (`[a-zA-Z0-9_-]`, no `.` prefix, no `..`, no path separators); imported files enforce extension allow-lists, magic-byte validation, and byte-size limits (10 MiB images, 30 MiB videos) before atomic copy into `<home>/avatars/`.
- **One field at a time**: the app saves only the fields that the user changed (`update_avatar_config`). Its copy of the other fields can be older than the file, for example after an edit by hand.
- **Name and look**: the name follows the look (`nameForLook`) until the user gives a name.
- **Backward compatibility**: `[avatar]` is optional in `AgentConfigDocument` and `AgentConfigUpdateRequest`; no daemon `SessionEventKind` wire change is required in Phase 1; `zycode-client` adds zero new Cargo dependencies so `tui/Cargo.lock` and `zypi` stay untouched.

## 5. Architecture Map

- [`crates/zycode-protocol/src/avatar.rs`](../../crates/zycode-protocol/src/avatar.rs): `AvatarMood`, `AvatarConfig`, `AvatarFaceManifest`, `AvatarMoodAsset`, `render_avatar_persona_prompt`, safe `<home>/avatars/` CRUD and local media import/validation, `[avatar]` TOML inspection & atomic update.
- [`crates/zycode-client/src/companion.rs`](../../crates/zycode-client/src/companion.rs): canonical `CompanionLinkState`, `CompanionActivity`, `CompanionState`, `derive_companion_state`, and `derive_companion_state_from_projection` shared by desktop and mobile.
- [`crates/zycode-client/src/phone/timeline.rs`](../../crates/zycode-client/src/phone/timeline.rs): computes `Status.companion` via `derive_companion_state_from_projection`.
- [`crates/zycode-acp/src/agent.rs`](../../crates/zycode-acp/src/agent.rs), [`crates/zycode-acp/src/system_prompt.rs`](../../crates/zycode-acp/src/system_prompt.rs), and [`packages/pi-agent-cli/pi_agent_cli/factory.py`](../../packages/pi-agent-cli/pi_agent_cli/factory.py): opt-in `## Assistant Persona` injection with byte-identical prompt tests when switching built-in avatars.
- [`apps/zycode-app/ext/zycode-nshm/src/client_bridge.rs`](../../apps/zycode-app/ext/zycode-nshm/src/client_bridge.rs): `ZycodeEnv` native bridge methods for avatar config/gallery CRUD, native media file picker, and `derive_companion_state`.
- [`apps/zycode-app/src/ade/avatarModel.ts`](../../apps/zycode-app/src/ade/avatarModel.ts), [`AvatarPortrait.tsx`](../../apps/zycode-app/src/ade/AvatarPortrait.tsx), [`AvatarStudio.tsx`](../../apps/zycode-app/src/ade/AvatarStudio.tsx): built-in 6-mood SVG presets, Rust-backed companion state wrapper, `/avatar`-only command parser, companion header widget + popover, empty-chat greeting, Settings card, and Presets/Import studio dialog.
- [`apps/zycode-mobile/src/MobileAvatar.tsx`](../../apps/zycode-mobile/src/MobileAvatar.tsx) & [`SessionPage.tsx`](../../apps/zycode-mobile/src/SessionPage.tsx): lightweight companion badge rendering `status.companion` directly from `zycode-client`. The phone does not get the open questions of the agent and has no timer for the end of a turn, so it shows neither "question" nor "done". It always shows Pipi.

## 6. Future Phases (Out of Scope for Phase 1)

- **Phase 1b (BYOK AI Avatar Studio — separate PR)**: optional BYOK character generation and reference-image outfit/mood-pose editing behind a default-off `avatar-studio` Cargo feature enabled only by desktop, using current non-deprecated provider models (verified against live APIs for both generation and editing per provider), `/avatar <desc>` prefill-only (never auto-generating), explicit click-to-generate with visible request count / provider / model, and explicit user confirmation before reusing an auto-inferred chat API key.
- **Phase 2 (Motion & Desktop Companion; see [`2027-01-02-agent-avatar-phase2.md`](2027-01-02-agent-avatar-phase2.md), and [`2027-01-02-agent-avatar-clips.md`](2027-01-02-agent-avatar-clips.md) for the clips)**: optional BYOK image-to-video short looping mood clips, lightweight 2D mesh/rigged local animation, standalone always-on-top NSH desktop companion window, and **Omarchy Quickshell desktop overlay integration** (showing live `zycode` agent mood, active Swarm progress, and pending approval prompts directly in the Omarchy desktop shell).
- **Phase 3 (Realtime Voice & Embodiment)**: bidirectional low-latency voice paired with local 2D mesh lip-sync or pluggable realtime avatar backends, plus cross-device avatar sync over the paired-device channel.
