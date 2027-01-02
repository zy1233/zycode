# Agent avatar: clips that Google makes from a picture, with the key of the user

The last part of phase 2 ([`2027-01-02-agent-avatar-phase2.md`](2027-01-02-agent-avatar-phase2.md)). The user has an avatar with a picture. Avatar Studio can now ask Google for a loop of 3 seconds for one mood of it. The rules come from phase 1, §6: the key of the user, a visible price, and no request without a press.

## 1. What the user does

1. Import a picture (phase 1). It becomes the avatar.
2. Open **Clips** in Avatar Studio, or type `/avatar clips`.
3. Set a key. It is a key for clips only, or the Gemini key of the chat model. The app uses the key of the chat only after a press on **Use it for clips too**.
4. Pick a mood and a size, and press **Make a clip…**. The app shows the question: one request, the provider, the model, the length, the price, and what Google gets.
5. Press **Send and pay about $0.07**. Only this press sends a request.

The clip then plays for that mood. **Remove the clip** brings the picture back.

## 2. The provider

Read on 2027-01-02 in the documentation of Google: [the model](https://aistudio.google.com/docs/omni), [the prices](https://aistudio.google.com/docs/pricing), [the errors](https://aistudio.google.com/docs/api-errors), [the terms](https://aistudio.google.com/docs/terms).

| | |
|---|---|
| Model | `gemini-omni-1.2-flash`. The Veo models of the Gemini API were shut down on 2026-10-22. |
| Call | `POST /v1beta/interactions`, one request and one answer, `store: false`, the clip inline |
| Length | 3 s, the shortest one between a first and a last picture. The default of the API is 10 s, so the request always has the length. |
| Price | about $0.07 for 360p and $0.21 for 720p. There is no free tier for this model. |
| People | No pictures of children in the EEA, Switzerland and the UK. Some well-known people are refused everywhere. Google checks the picture and the clip. |
| Use | Adults only. Google calls the API a tool for professional or business use. |
| Data | For paid use, Google does not use the picture to improve its products, but it keeps prompts and answers for a limited time to find abuse. Each clip has an invisible watermark (SynthID). |

The prices are in `google.rs` with the date of this list. Google decides what it charges.

## 3. Decisions

- **The same picture is the first and the last one**, so the loop has no jump.
- **The app cuts the picture, not the provider.** The model makes only 16:9 and 9:16, and a portrait is a square. The middle square of the picture goes into the middle of a 16:9 canvas, and the portrait shows that square. The new JPEG has no metadata, so the place where a photo was taken does not leave the computer. Transparent parts get a light background.
- **The text is fixed**, one for each mood. Google gets no name of the avatar, no persona and nothing of a chat.
- **The picture stays beside the clip** (`still` in the manifest). It shows with "reduce motion", at small sizes, and where the system cannot play the clip. The next clip starts from it again. A mood without a picture starts from the one of `idle`. A GIF does not count: it moves already.
- **No retry.** A request that failed late can be charged too, so the user decides. For the same reason the texts for "stop" and for a timeout say that Google can still charge.
- **One clip at a time.** It goes on when the Studio closes, and stops when the app closes.

## 4. The key

- It is in the key store of the system, or in `local.env` (mode `0600`) when there is none: the same place as the other keys of zycode. Its name is `ZYCODE_AVATAR_GEMINI_API_KEY`.
- `clip_key` in `[avatar]` has the choice of the user: `"own"`, `"chat"` (`GEMINI_API_KEY`), or `""`. It never has a key, and another word counts as none. So a changed file cannot make the app send another secret to Google.
- The window gets only "set" or "not set". The key goes into the header of the request and nowhere else. The app does not follow a redirect, and it takes the key out of an error text of Google.

## 5. Where the code is

`crates/zycode-avatar` has the request, the key and the picture. Only the desktop app depends on it. Phase 1 planned a Cargo feature that is off by default; a crate of its own does the same, and the tests of it run in CI as they are. `zypi`, `pi-rust`, the daemon and the phone app do not contain it. Its feature `system-proxy` is for the desktop app, which has no proxy variables of a shell.

The manifest and the files are in `crates/zycode-protocol/src/avatar.rs`, the page is `apps/zycode-app/src/ade/AvatarClipPanel.tsx`.

## 6. Tests

- `crates/zycode-avatar/src/tests.rs`: a server on this computer plays Google. It checks the request, each kind of error, the redirect, the picture that goes out, and that no key shows in an error.
- `crates/zycode-protocol/src/avatar.rs`: the picture stays and comes back.
- `apps/zycode-app/AvatarStudio.test.tsx`: the price comes before the request, one press is one request, and the key of the chat needs its own press.

**Not verified:** a request to the real Google, so also not how the clips look, whether the loop is smooth, how long one takes, and what it costs. The clip on a real desktop.
