# Phase 3: Windows manual check results (2026-12-18)

This file records the first run of the [Windows manual checklist](2026-12-16-phase3-windows-manual-checklist.md). It states only what the run showed. If a part was not run, or has no record, the file says "not verified".

This file is part of a temporary pull request. The pull request only reports the results. The owner decides if the file stays in the repository.

The owner asked for no screenshots. This file has none. The assistant read some colors from screen captures. The captures are not in this repository.

## 1. Summary

- 10 of the 13 checks pass: 1, 2, 4, 5, 6, 9, 10, 11, 12 and 13. Check 5 passes with one reservation.
- Check 3 passes in part. The colors pass. The background does not match the terminal in the owner's profile.
- Check 7 is unstable. In run A, 1 of 10 pastes was sent in part, with no Enter from the assistant. In run B, 0 of 5 pastes were sent.
- Check 8 fails with Ctrl+V. It passes with Alt+V.
- Section 6 lists the differences from the checklist. Section 7 lists what is not verified.

## 2. How the run was done

An AI assistant ran the checks on the owner's Windows desktop. It used a screen-control tool for the keyboard and the mouse. The owner agreed not to use the keyboard or the mouse during the run.

The tool sends the keyboard and mouse events. A person who types by hand can get other results. This was not tested. In the paste checks (7 and 8), Windows Terminal sends the pasted text to `zypi`. The tool does not.

## 3. Environment

- Terminal: Windows Terminal 1.25.3131.0. The owner's profile uses a wallpaper and acrylic (opacity 0.26 to 0.4).
- Windows: 10 Enterprise 21H1 (build 19043.2251). The checklist names Windows 11. Windows 11 is not verified.
- `zypi --version`: `zypi 1.6.0 (7e454d03744c)`.
- Binary: the Windows `zypi` file from a manual run of the `Release` workflow (`release.yml`) on `main`, at commit `7e454d03`. The run did not publish a release (run 50208295200). The release tag `v1.6.0` is from 2026-12-14. It uses the older design with a Python agent subprocess. So the run did not use it.
- Shells: Windows PowerShell 5.1 for all checks. PowerShell 7.7.1 for checks 10 to 13.
- Input method: Microsoft Pinyin.
- Real model: the model of the owner's `agent.toml`, through the owner's gateway. The assistant used it for the checks that need a real answer, for example checks 1, 5 and 7. This file does not name the provider, the model or the gateway.
- Mock model: `PI_USE_MOCK=1`. It answers "Hello from mock". If `PI_TEST_TOOL_CALL` holds a JSON object such as `{"name":"bash","arguments":{"command":"sleep 60"}}`, the mock calls that tool in the first turn of the process. The assistant used the mock for the other checks.
- Home folder: `ZYCODE_HOME` and `PI_HOME` pointed to a scratch folder in `%TEMP%`. The folder held a copy of the owner's model configuration. The real home folder held the same 191 files before and after the run. One file changed: a database log file of the owner's chat program.
- Variables: step 3 of the checklist asks to leave `ZYCODE_AGENT_TRANSPORT`, `ZYCODE_ENGINE`, `PI_PYTHON` and `PI_AGENT_COMMAND` unset. The assistant did not set them. They are not set in the environment of the assistant's tool.

The run has two parts:

- Run A. The environment of the assistant's tool held `NO_COLOR=1`, `FORCE_COLOR=0` and `TERM=dumb`. The first terminal tab inherited them. So `zypi` showed no color.
- Run B. The assistant removed these variables and ran again.

## 4. Results

| # | Check | Result | Run | What was seen |
|---|---|---|---|---|
| 1 | Chinese IME | Pass | A | The candidate window is next to the input line. The committed text is complete. The sent message equals the typed text. |
| 2 | IME cancel | Pass | A | Esc removes the pinyin. No message is sent. A running turn is not canceled. |
| 3 | True color | Partial | B | The colors pass. "The background matches the terminal" fails in the owner's profile. See section 5. |
| 4 | Resize | Pass | A | After narrow, wide, maximize and restore, the layout flows again. The input box stays at the bottom. |
| 5 | Resize in long output | Pass, with one reservation | A | As in check 4. After the output ended, scrolling up worked. The widen step happened just as the output ended. So the evidence is weak. |
| 6 | Copy | Pass | B | See section 5. |
| 7 | Paste | Unstable | A and B | See section 5. |
| 8 | Large paste | Fail with Ctrl+V. Pass with Alt+V. | A | See section 5. |
| 9 | Permission question | Pass | A (`bash`), B (`edit`, `write`) | For the 3 tools, the question appears after the tool-call line. The tool runs after Enter. The assistant read the files that `edit` and `write` wrote. The content was correct. |
| 10 | Ctrl-C | Pass | B | The same in PowerShell 5.1 and 7.7.1. "Operation aborted" shows. `sleep` and its `bash` are gone. `zypi` keeps running. Only `sleep 60` ran. The `ping` variant did not. |
| 11 | Close the window | Pass | B | In PowerShell 5.1 and 7.7.1, 5 seconds after the window closed, no `zypi`, `sleep` or new `bash` was left. |
| 12 | Exit code | Pass | B | `$LASTEXITCODE` is `0` in both shells. |
| 13 | Continue a session | Pass | B | In both shells, `zypi --continue` shows the previous session. The new turn gets an answer. |

## 5. Details

### Check 3: true color

The assistant read these values from the pixels of screen captures:

- Tokyo Night theme: background `#24283b`, removed line `#560e14`, added line `#0f4215`.
- Day theme (the default): background `#efefef`.

None of these colors is in the 16-color palette or in the xterm 256-color palette. So `zypi` did not reduce the colors. The colors pass.

The background fails in the owner's profile. The profile uses a wallpaper with acrylic. `zypi` paints an opaque background of its own theme. So a margin in the color of the wallpaper shows around the interface. The default theme, Day, is light.

Not tested: a plain profile with no wallpaper and no acrylic.

### Check 6: copy

- Copy on select in `zypi`: the assistant selected 2 lines. The clipboard held exactly these 2 lines (58 characters). There was no border character.
- Copy in Windows Terminal (Shift and drag, then Ctrl+Shift+C), plain answer text: the line was "Hello from mock". The drag went slightly past the text. So the clipboard held the text with one space before it and one space after it. There was no border character and no non-ASCII character.
- The same copy over a diff block: the clipboard held 2 box-drawing characters (`│`), the line numbers and trailing spaces.
- Not tested: copy with the right mouse button.

### Check 7: paste

The text had 5 lines of Chinese text and code. The assistant pressed Ctrl+V in the input box.

| Run | Pastes | Sent in part, with no Enter from the assistant |
|---|---|---|
| A | 10 | 1. The first 4 lines were sent as a message. Line 5 stayed in the input box. |
| B | 5 | 0 |

The result depends on timing. A paste that is sent in part fails the check. So the check is unstable.

A possible cause comes from reading the source. A test did not confirm it. On Windows, `zypi` gets no bracketed-paste event. It gets the pasted text as single key events. So it guesses a paste from the key timing. The code is in `tui/crates/codegen/pi-pager/src/app/event_loop.rs`:

1. After a key event, `zypi` waits 2 ms for the next key event.
2. If one comes, `zypi` waits up to 10 ms for each next event. The limit is 5000 events.
3. `coalesce_rapid_keys` makes one paste from a run of character, Enter and Tab keys. It does this only if the run has at least 3 events and an Enter is followed by more characters.
4. If the run does not meet these conditions, the keys are normal key presses. An Enter then sends the message.

A pause of more than 10 ms in the pasted keys ends a batch. If the batch ends right before an Enter, that Enter sends the message. This agrees with run A: the first 4 lines were sent and line 5 stayed in the input box.

### Check 8: large paste

The text had 2501 lines (about 202 KiB). The assistant ran this check in run A only.

- Ctrl+V: Windows Terminal first shows its own warning for a large paste. After the assistant confirmed it, `zypi` needed about 25 seconds. It showed no paste block. It sent the text by itself as 2 messages (214 lines and 2286 lines). This fails the check.
- Alt+V: in `zypi`, Alt+V is a paste key for Windows only. `zypi` reads the clipboard itself. It showed `[Pasted: 202 KB]` at once. It sent nothing. It did not hang. This passes the check.

## 6. Differences from the checklist

1. Run A and run B. Run B ran checks 3, 6, 9 (`edit` and `write`), 10, 11, 12 and 13, and new pastes for check 7. Run A ran checks 1, 2, 4, 5 and 8, and the `bash` variant of check 9. The assistant did not repeat these in run B. Source reading shows that `NO_COLOR` only changes the colors. `TERM` only identifies the terminals kitty, alacritty, rio and foot. So the assistant expects the same results for the IME and layout checks. This is an inference. It is not a run result.
2. The owner decided to skip a new run of check 8 (section 8).
3. The owner decided to skip `cmd.exe` (section 8).
4. PowerShell 7 ran checks 10 to 13 only. The MSIX package from winget did not start on this machine. The error was "No applicable app licenses found". The assistant downloaded the same package from the official address and checked its SHA-256. It unpacked the package and ran `pwsh.exe` from the folder. Then it removed the winget package with `winget uninstall`.
5. Check 10 used `sleep 60` only. The `ping -n 60 127.0.0.1` variant did not run.

## 7. Not verified

- Windows 11.
- A plain Windows Terminal profile with no wallpaper and no acrylic (check 3, background).
- Copy with the right mouse button (check 6).
- The `ping` variant (check 10).
- Checks 1, 2, 4 and 5 in a color environment (run B).
- Check 8 in run B.
- Garbled Chinese text after a paste (check 7): the run has no record of this.
- `cmd.exe`: all checks.
- PowerShell 7: checks 1 to 9.
- A person who types and pastes by hand (section 2).

## 8. Decisions of the owner (2026-12-18)

- Get the binary with a manual run of `release.yml` that does not publish.
- Use the owner's own gateway for the real model. The assistant may change the permission settings of the test configuration. The assistant used a copy of the configuration. It did not change the owner's files.
- Install PowerShell 7 with winget.
- Skip a new run of check 8. Skip `cmd.exe`.

## 9. Open items (not decided)

- Paste on Windows (checks 7 and 8): if and how to fix it. Alt+V works today.
- Check 3, background: if `zypi` must match a transparent profile, or if the pass condition changes.
- If this round goes into the execution log of `docs/PLAN`.

## 10. Method notes for the next run

- If a tool starts the terminal, look at `Get-ChildItem Env:` first. Remove `NO_COLOR`, `FORCE_COLOR` and `TERM`. A normal Windows Terminal session has none of them.
- Use a scratch home. Set `ZYCODE_HOME` and `PI_HOME` to the same scratch folder. For a real-model check, copy the model configuration into it. Compare the file list of the real home before and after.
- The mock model calls the tool in the first turn of a process only. Start `zypi` again for each tool call.
- To find leftover processes, run `Get-Process zypi, sleep, bash, ping -ErrorAction SilentlyContinue` before and after the check.
- To read what a copy put on the clipboard, run `Get-Clipboard -Raw`. To see what a paste sent, read the session files in the scratch home.
- If the winget MSIX package of PowerShell 7 does not start, use the package from the official address as in section 6, item 4.
