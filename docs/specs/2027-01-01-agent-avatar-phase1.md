# Agent Avatar & Persona (Phase 1)

## 1. Goal

Bring an approachable, stateful agent companion experience (inspired by Meta Muse's avatar layer) to `zycode`:

1. **Stateful companion presence**: a live visual indicator of what the agent is doing right now (`idle`, `thinking`, `working`, `waiting_approval`, `done`, `error`) driven directly by `zycode`'s existing session, tool, Swarm, approval, and question signals — with progressive disclosure on click rather than noisy chrome.
2. **Instant out-of-the-box presets**: 3 original built-in 6-mood vector characters (**Pipi**, **Mochi**, **Kuro**) matched to the Paper & Ink palette so the feature works with zero API keys configured.
3. **BYOK Avatar Studio & chat-driven customization**:
   - Describe a look in Avatar Studio or directly in chat (`/avatar <description>`, `换个形象：…`, `change avatar: …`, `换装：…`, `change outfit: …`).
   - Generate 4 candidate portraits via the user's own image provider key (OpenAI Images, Google Gemini native image output, Alibaba DashScope / Bailian `qwen-image`, or any OpenAI-compatible image endpoint).
   - Adopt one candidate as the active `idle` face, then optionally generate matching reference-edited poses for the other 5 moods (`thinking`, `working`, `waiting_approval`, `done`, `error`), falling back cleanly to `idle` if any pose fails or is skipped.
4. **Local media import**: import a user-owned image (`png`, `jpg`, `jpeg`, `webp`, `gif` up to 10 MiB) or short looping clip (`mp4`, `mov`, `webm` up to 30 MiB) as either the default look or a single mood override.
5. **Assistant name & persona**: configure the assistant's display name and optional persona instruction in `<home>/agent.toml` (`[avatar]`), applied to `pi-rust` and `pi-python` system prompts only when explicitly customized (keeping default prompts byte-identical).

## 2. State Machine

| Mood | Trigger priority (highest first) | Visual cue |
|---|---|---|
| `waiting_approval` | Active session has pending approvals or pending questions (`pending_approvals.length + pending_questions.length > 0`) | Raised paw holding amber approval shield + amber ring |
| `error` | Session error present or last turn ended in error (while idle) | Dizzy eyes, sweat drop, tilted wrench + rose ring |
| `working` | Busy with active/running tool calls, or a running Swarm in the session | Studio headphones + glowing mini laptop + terracotta ring |
| `thinking` | Busy without active tool calls (streaming thinking/text or aborting) | Glancing up with thought bubbles + warm ring |
| `done` | Turn transitioned from `busy` → `idle` cleanly (brief ~8 s celebration window) | Crescent smile hugging a golden star + green ring |
| `idle` | Ready / default resting state | Calm smile + neutral studio border |

## 3. Storage & Security Invariants

- **Non-secret config** lives in `<home>/agent.toml` under `[avatar]`:
  - `enabled` (bool, default `true`)
  - `name` (string, default `"Pipi"`)
  - `persona` (string, default `""`, max 2,000 chars)
  - `active_id` (string, default `"preset:pipi"`; either `"preset:<slug>"` or `"<custom-face-id>"`)
  - `image_provider` (`"openai"` | `"gemini"` | `"dashscope"` | `"openai-compatible"`, optional)
  - `image_model` (optional string)
  - `image_base_url` (optional HTTPS/HTTP URL)
  - `image_api_key_env` (env/keychain variable name only, e.g. `OPENAI_API_KEY`)
- **Secrets never touch `agent.toml` or JS/TSX**: image provider API keys are resolved exclusively in Rust via `zycode_protocol::keychain::load_secrets_for_env_names` (OS Keychain → `<home>/local.env` → process env). Error messages redact raw tokens.
- **Asset directory**: `<home>/avatars/<face_id>/` stores `manifest.json` and per-mood media files (`idle.<ext>`, `thinking.<ext>`, `working.<ext>`, `waiting_approval.<ext>`, `done.<ext>`, `error.<ext>`). Staging candidates live in `<home>/avatars/.staging/<batch_id>/`.
- **Path safety**: face IDs and mood keys are strictly allow-listed (`[a-zA-Z0-9_-]`, no `..`, no path separators); imported files enforce extension allow-lists and byte-size limits before copying into `<home>/avatars/`.
- **Backward compatibility**: `[avatar]` is optional in `AgentConfigDocument` and `AgentConfigUpdateRequest`; no daemon `SessionEventKind` wire change is required in Phase 1.

## 4. Architecture Map

- [`crates/zycode-protocol/src/avatar.rs`](../../crates/zycode-protocol/src/avatar.rs): `AvatarMood`, `AvatarConfig`, `AvatarFaceManifest`, `AvatarMoodAsset`, safe `<home>/avatars/` CRUD and local media import/validation, `[avatar]` TOML inspection & atomic update.
- [`crates/zycode-client/src/avatar_studio.rs`](../../crates/zycode-client/src/avatar_studio.rs): BYOK image generation (4 candidates), reference-image pose generation (5 moods), and outfit/look editing across OpenAI, Gemini, DashScope, and OpenAI-compatible endpoints (gated behind the `avatar-studio` Cargo feature so `zycode-mobile-nshm` stays lightweight).
- [`crates/zycode-acp/src/config.rs`](../../crates/zycode-acp/src/config.rs) & [`crates/zycode-acp/src/system_prompt.rs`](../../crates/zycode-acp/src/system_prompt.rs) (plus `pi-python` parity): optional `## Assistant Identity` prompt block when custom persona/name is set.
- [`apps/zycode-app/ext/zycode-nshm/src/client_bridge.rs`](../../apps/zycode-app/ext/zycode-nshm/src/client_bridge.rs): `ZycodeEnv` native bridge methods for avatar config/gallery CRUD, native media file picker, and async BYOK generation/pose synthesis.
- [`apps/zycode-app/src/ade/avatarPresets.ts`](../../apps/zycode-app/src/ade/avatarPresets.ts), `AvatarView.tsx`, `AvatarStudio.tsx`: built-in 6-mood presets, mood derivation, chat intent parser, companion header widget + progressive-disclosure popover, empty-chat hero greeting, Settings card, `/avatar` slash command, and full Avatar Studio modal.
- [`apps/zycode-mobile/src/SessionPage.tsx`](../../apps/zycode-mobile/src/SessionPage.tsx): lightweight stateful companion indicator in the mobile session header.

## 5. Future Phases (Out of Scope for Phase 1)

- **Phase 2 (Motion & Desktop Companion)**: optional BYOK image-to-video short looping mood clips, lightweight 2D mesh/rigged local animation, standalone always-on-top NSH desktop companion window, and **Omarchy Quickshell desktop overlay integration** (showing live `zycode` agent mood, active Swarm progress, and pending approval prompts directly in the Omarchy desktop shell).
- **Phase 3 (Realtime Voice & Embodiment)**: bidirectional low-latency voice (Gemini Live / OpenAI Realtime) paired with local 2D mesh lip-sync or pluggable realtime avatar backends, plus cross-device avatar sync over the paired-device channel.
