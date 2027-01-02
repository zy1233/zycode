# Agent avatar, phase 2: motion, a window of its own, and the Omarchy bar

Phase 1: [`2027-01-01-agent-avatar-phase1.md`](2027-01-01-agent-avatar-phase1.md). This phase adds three parts. Each one works without the others, none of them needs a key or the network, and the two that show something outside the chat are off by default.

| Part | Setting in `[avatar]` | Default |
|---|---|---|
| The pictures of the companion move | `motion` | `true` (the companion itself is off) |
| A small window that shows all sessions | `window` | `false` |
| A status file for the bar of a desktop | `status_file` | `false` |

Not in this phase: clips that a provider makes from an image (see "Left out").

## 1. One state for all sessions

The chat shows one session. The window and the bar show all of them, so they need one answer to "what happens now". `derive_companion_overview` in `crates/zycode-protocol/src/companion.rs` gives it, and the desktop app and the daemon both call it:

1. The link is offline or connects.
2. A session waits for the user. The count is for all sessions.
3. A session works. A swarm comes before another turn.
4. A turn ended that the user has not seen. An error comes before a success.
5. Idle.

The state machine of one session moved from `zycode-client` into the same file, because the daemon does not use the client crate. Its rules did not change.

**When has the user seen a turn that ended?** The app knows: a click on the window counts, and so do 8 seconds with that chat on the screen in a window that has the focus. The daemon cannot know it, so its file shows a turn that ended for 60 seconds. A turn that the user stopped is never news.

**What the two never show:** the text of a prompt, a command, an error, or the title of a tool call. They are on the screen while the user shares it. They show the state, the name of the tool, counts, and the name of the folder.

## 2. Motion

The built-in companions are now drawn as parts (`avatarPresets.ts`): backdrop, antenna or ears, body, eyes, face, paw, and the sign of the mood. `avatarMotion.ts` is a table of motions for each mood, and `AvatarFigure.tsx` gives them to the animations of NSH, so no JavaScript runs for a frame. An imported picture moves as one part. A clip or a GIF moves by itself.

- **Only a turn that runs moves without a pause** (thinking, working), at 30 frames each second. The moods that can stay for hours (idle, waiting, done, error) move once and then rest for 3.5 to 6 seconds, so an idle app does not draw all day.
- Offline stands still.
- With "reduce motion" of the system, or `motion = false`, the companion is one still picture, as in phase 1.

## 3. The companion window

`CompanionWindow.tsx` is a second window of the desktop app, 264 by 88 points, without a frame. It stays when the main window goes to the tray, it remembers its place, and it does not take the focus when it opens.

- **It opens, it does not decide.** A click shows the main window at the approvals, at the question, or at the session. An approval is never answered from the small window.
- The switch is in Avatar Studio, in the tray menu and in the command palette. The x on the window turns it off.

**Above other windows:** on Windows and macOS the level `floating` of NSH does it, on all workspaces. GTK 4 has no such level, and NSH ignores the setting there. So on Linux this is an ordinary window, and the Studio says so: the user sets "always on top" in the window manager.

## 4. The Omarchy bar

The daemon knows all sessions, also when only `zypi` or VS Code is open. With `status_file = true` it writes `<home>/daemon/companion.json` (`crates/zycode-daemon/src/companion_file.rs`):

```json
{"version":1,"pid":4242,"updated_at_ms":1798866000000,"stale_after_ms":90000,"name":"Pipi",
 "state":{"mood":"working","activity":"swarm","swarm_done":2,"swarm_total":7},
 "session_id":"…","label":"shop","busy":1,"waiting":0}
```

- Only the user can read it (mode `0600` in a folder of mode `0700`). Each write replaces the file in one step.
- It changes at most twice each second and at least every 30 seconds. A reader shows "offline" when it is older than `stale_after_ms`. The daemon removes the file when it ends.
- The daemon reads the setting again when `agent.toml` changes, so no restart is necessary.

`packaging/omarchy/zycode.companion/` is the plugin for Omarchy 4: one icon in the bar with the progress of a swarm or the number of requests that wait. It is a bar widget and not an overlay, because a bar widget is always there and covers nothing. It watches the file; it does not poll. Like the window, it never answers an approval.

## 5. Left out

- **Clips that a provider makes from an image, with the key of the user.** They need the consent, cost and key rules of phase 1b (see phase 1, §6), and a provider has to be chosen and tried with a real key. An imported clip already plays in phase 1. This is a pull request of its own.
- **A 2D mesh.** The parts are enough for the built-in companions, and an imported picture has no mesh.
- **Answers to approvals in the bar or in the small window.** A wrong click there would run a command.

## 6. Tests

- `crates/zycode-protocol/src/companion.rs`, `crates/zycode-daemon/src/companion_file.rs`, `crates/zycode-daemon/tests/companion_file.rs` (a real daemon with the mock engine).
- `apps/zycode-app/CompanionWindow.test.tsx` (the last test uses the real app, daemon and tray path) and `apps/zycode-app/AvatarStudio.test.tsx`.
- `packages/pi-agent-cli/tests/test_omarchy_companion.py`.

**Not verified:** the window on a real Windows or macOS desktop (its level, its transparent corners, all workspaces, its place after a restart), the plugin in a real Omarchy, and the processor time of the motions on a laptop.
