# zycode mobile (`apps/zycode-mobile`)

An Android app for the sessions of your own computer. It is a **trial**: step M4.4 of [the plan](../../docs/specs/2026-12-22-phase4-remote-and-mobile-plan.md) (in Chinese). No release has it, and nobody has tried it on a real phone yet. There was no independent security audit.

The app is written with [NSH](https://github.com/longbridge/nsh) 0.10.1: pages in TSX, and native code in Rust.

| Part | What it does |
|---|---|
| `crates/zycode-client/src/phone/` | The logic: pairing, connections, the rows of a session, approvals. Its tests use a real daemon and need no phone |
| `ext/zycode-mobile-nshm/` | The native module: the Android Keystore, the screen lock, the camera and the QR reader (`src/android.rs`, `src/qr.rs`) |
| `src/` | The pages. `src/backend.ts` says what they need from the native side |
| `Phone.test.tsx`, `src/Harness.tsx` | The tests of the pages, with a stand-in for the native side |

## Rules

- **The Rust side confirms the owner before it sends an answer to an approval** (`Watch::answer`). A page cannot go around it.
- **The pairing link and its QR code are secrets.** Do not write them to a log or into an error.
- **Only the button sends a message.** The Enter key also takes a word from an input method.
- **A change of a session sends the changed rows only.** A new row type must keep this: `new_text_sends_the_last_part_only` in `timeline.rs` tests it.
- **The standard library of Rust has no file locks on Android.** `File::lock` compiles, and fails on the phone. Use `lock_alone` in `zycode-client/src/remote_store.rs`.

## Commands

You need `nsh` 0.10.1 and Rust. On Linux, NSH also needs `libgtk-4-dev` and `clang`.

```bash
nsh check apps/zycode-mobile      # types, and the native module for this computer
nsh test apps/zycode-mobile       # the pages and the native module, without a phone
(cd crates && cargo test -p zycode-client --test phone)
```

**Build an APK.** This also needs a JDK, and the Android SDK with its NDK in `ANDROID_HOME`:

```bash
nsh package apps/zycode-mobile --target android --abi arm64-v8a -o dist
```

The APK has the debug signature of your computer. Android installs it after you allow apps from this source.

To run the pages with the real native module on a desktop, set `ZYCODE_MOBILE_HOME` to an empty folder. There, the key is not encrypted, the camera does not work, and approvals cannot be answered.

## Try it on a phone

You need Android 8 or later (only Android 11 was tried, in an emulator), a screen lock, and a computer with remote access turned on ([steps 1 to 3](../../docs/REMOTE-ACCESS.md)).

1. Install the APK.
2. On the computer, select **Settings**, **Daemon & Trust**, **Pair a Device** in the desktop app, or run `zycode daemon pair`.
3. In the app, take a photo of the QR code, or paste the link. zycode 1.12.0 and older show no QR code.
4. Open a session, write a message, and answer an approval.

If the phone is lost, run `zycode daemon revoke <name>` on the computer.
