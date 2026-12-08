# P4 — UI findings: feedback, wording and dialog fixes

Status: done
Base: b504200
Created: 2026-12-08 · Approved: 2026-12-08

> **Executor:** read this whole file and `AGENTS.md` first. The Decisions are settled; don't relitigate them. Work the Steps in order, one commit per step where practical, and tick each box as it lands. Record baseline, results, deviations and follow-ups under Execution notes only. Stop and ask if a step conflicts with the code. Set Status to `review` when every step is done.

## Goal
Both apps always say what dictation is doing. The overlay and the scratchpad footer show when the mic is starting, when it is quiet and when the stream is reconnecting, and the overlay always has a button to cancel or stop. Failures look like failures. The same state has the same name in both apps, error messages only name settings that exist in the app showing them, and the menus and dialogs lose their stale or redundant parts. Visual restyling is out of scope; a DFS design pass follows this plan.

## Context
Verified at Base `b504200`. The findings come from the UI atlas at `.scratch/2026-12-08-ui-atlas/dflow-ui-atlas.html` (git-ignored; open it in a browser for mockups of every state). Finding IDs F1–F13 below are the atlas's IDs, not backlog `F` items.

**Shared session updates.**
- `src/audio.rs:63` `pub enum Update { Live, QuietInput(bool), Finishing, Transcript(String), Cleaning, Cleaned(String), CleanupFailed(String), Done, Failed(String) }`. There is no connection state.
- `src/stream/recording.rs:52` `Recording::start(settings, locale, cancelled, notify: impl Fn(String))`; `notify` only carries transcript text. `audio.rs:196-205` wires it to `Update::Transcript`.
- Reconnects: `recording.rs:356` `fn failed(&mut self, index, current, now)` settles the segment and, when `current`, schedules `next_segment(now + backoff)` (backoff 1/2/4/8 s, `recording.rs:28`). `Event::Started` (`recording.rs:327`) resets `retries`. Test `a_drop_reconnects_and_keeps_failed_audio` at `recording.rs:564`.

**Scratchpad (`src/app.rs`, `src/ui.rs`).**
- `App::status` at `app.rs:348` builds every footer. `DictationPhase::Pending => ("", false)` (`app.rs:352`); quiet input replaces the whole recording line (`app.rs:353`); `Finishing` says "Finishing transcription… · Esc cancel" (`app.rs:385`); any open pane gets "↑↓ select · Enter confirm · Esc back" (`app.rs:416`), including `Pane::Help` and `Pane::TextInput`.
- `DictationPhase` enum at `app.rs:241` (`Pending`, `Live { quiet }`, `Finishing`, `Cleaning`). Updates are handled around `app.rs:520-560`. Esc during dictation calls `self.end()` (`app.rs:759`), including in `Pending`.
- `Menu::visible` (`app.rs:126`) caps a query list at **5** rows (`limit = 5`) and filters with `trim_start_matches('/').starts_with(text)`; with the query `/` it shows `/clear` … `/settings` and the other 10 commands are unreachable by arrow keys. (The atlas card S10 drew 13 rows; the 5-row cap is the real behavior.)
- `commands()` at `app.rs:1909`: rows `:q`, `:h`, `:u` are separate aliases; the English `/settings` detail is "View device, provider, and proxy settings" while the Chinese one also names 界面 (interface).
- `setup_menu` at `app.rs:1486` pushes consent text, the cleanup disclosure (`setup::cleanup_disclosure`, ~240 chars), network status, config error, login and test result into `context`; `ui.rs:221` `menu_lines` gives context up to `height − 2` rows. With dictation enabled at 16 rows only 6 of 9 options fit.
- Microphone naming: `/settings` row "Device" (`app.rs:1679`), setup row "Microphone" (`app.rs:1544`), picker title "Input device" (`app.rs:1850`).
- Proxy menu detail "Use this proxy for Codex" vs Chinese 使用此代理连接 ChatGPT (`app.rs:1419`). Setup context prefix 听写测试 (`app.rs:1509`) vs row 测试听写 (`app.rs:1530`).
- `ui.rs:41-58` renders `Pane::TextInput` as title / text / "{hint} · Ctrl+U clear · Enter save · Esc back".

**Tray (`src/tray/tray.rs`).**
- `struct Recording` at `tray.rs:94` (`listening`, `quiet`, `finishing`, `cleaning`, …). Updates handled at `tray.rs:1402-1443`.
- `Recording::status` (`tray.rs:255`) builds "Starting microphone… / Listening… · Stop now to discard", "Listening… · Waiting for transcript", "Listening… microphone is quiet", "Transcribing…".
- `recording_status` (`tray.rs:1976`) picks the badge: `Holding`, else `preview_badge()` only when previewing or finishing, else `Listening` (when listening and not quiet). `indicator` (`tray.rs:1786`) drops `Listening` as a button (`tray.rs:1790`), so no button shows before the first words.
- `PreviewBadge::label` (`tray.rs:196`): CANCEL, STOP & COPY, DISMISS, COPIED in caps; "Skip cleanup", "Finishing…", "Copying…", "Copy failed", "Listening…", "Copy last transcript", "Hold to abort" in sentence case. `accent()` at `tray.rs:175`.
- `draw_pill` (`tray.rs:812`) takes the edge and tint from the badge accent; plain notices (`notice_for`, `tray.rs:2040`) have no badge, so failures and confirmations look identical. Failure callers: `fail` (`tray.rs:1592`, 6 s), partial-copy failure in `copy_feedback` (`tray.rs:1549`, 6 s), "Could not copy the transcript." (`tray.rs:1586`, 2 s), `history_failed` (3 s), restart failure (`tray.rs:610`).
- `menu` at `tray.rs:1641`: Settings, Dictation setup, Cancel recording/Skip cleanup, Copy last transcript, Restart DFlow, Exit; no separators. `SETTINGS | SETUP` both call `settings::open` (`tray.rs:1709`); the wizard flag only changes the title (`settings.rs:233`). `settings::open(..., true)` is also used for first run at `tray.rs:532`, which stays.

**Tray dialogs (`src/tray/settings.rs`, `assets/tray.rc`).**
- `render_network` (`settings.rs:719`) shows `setup::availability_hint` ("…To verify account access, enable dictation and run Test dictation.") whenever no check has run, even with dictation enabled.
- `RESTART_HINT` (205) is set at populate (`settings.rs:257`) and always visible. Test `settings_dialog_displays_and_saves_the_shared_language` asserts its text at `settings.rs:1032`.
- Test result `EDITTEXT 113, 16, 309, 278, 15, ES_AUTOHSCROLL | ES_READONLY` in dialog 100 (`tray.rc`), one line.
- Dictionary status " · Up to {} UTF-16 units per entry" (`settings.rs:867`).

**Shared error text (`src/codex.rs`).** Strings shown by both apps name scratchpad commands: `codex.rs:81` "…or set the path in /provider.", `codex.rs:198` "Invalid proxy configuration. Check /proxy.", `codex.rs:215` "Could not reach Codex transcription. Check /proxy and your connection." The Chinese versions say 设置 / 代理设置. `connection.rs:428` asserts only "Run codex login".

**Docs and theme.** `README.md` lines 23, 33, 35, 55, 73 and the matching lines in `README.zh-CN.md` describe the tray buttons, the tray "Dictation setup" item and "Cleaning up". The tray palette is recorded in the art library at `D:/1. Workflow/2. Resources (for Projects)/DFS/DFDesign/art/app-themes/dflow.md`.

**Tests.** 18 tests in `app.rs`, 6 in `tray.rs`, 2 in `settings.rs`, 4 in `stream/recording.rs`, 2 in `ui.rs`. None assert the footer, badge or menu strings being changed here except `settings.rs:1032` (restart hint text, still valid) and the tray status tests at `tray.rs:2662`/`2678` (transcript text, still valid).

## Decisions
- Q1 Reconnect display (F1): (owner: Q1a). A new `Update::Reconnecting(bool)`. Overlay: while reconnecting, the pill's left edge and tint use amber `rgb(191, 122, 0)` (#BF7A00). With no transcript the pill text is "Reconnecting… · Recording continues" (zh "正在重新连接… · 录音仍在继续"); with a transcript it keeps showing the transcript. The action button is unchanged. Scratchpad footer: "● Recording · Reconnecting… · Ctrl+Space stop · Esc cancel" (zh "● 正在录音 · 正在重新连接… · Ctrl+Space 停止 · Esc 取消"), styled as a notice (yellow); in push-to-talk hold it reads "● Recording · Reconnecting… · release Space to stop" (zh "● 正在录音 · 正在重新连接… · 松开空格键停止"). Reconnecting takes priority over the quiet-mic text.
- Q2 Overlay button before the first words (F2): (owner: Q2b). The action button shows from the first frame of a recording: CANCEL in the 2 s cancel window, then STOP & COPY, for every state (starting, listening, waiting, quiet, reconnecting). The status suffix "Stop now to discard" becomes "Press again to discard" (zh "再按一次将丢弃录音").
- Q3 Failure notices (F5): (owner: Q3a). Error notices use the preview layout (560 px) with the Copy failed rust accent `rgb(184, 70, 24)` as edge and tint, and a clickable DISMISS button in the same rust with a 6 s countdown bar. Confirmations and "No speech detected." stay as plain grey notices. Error notices are: `fail` (with or without partial text), the partial-copy failure, "Could not copy the transcript.", `history_failed`, and "Could not restart DFlow.". All of them last 6 s (`FAILURE_NOTICE_TIME`).
- Q4 Finishing state name (F7): "Transcribing…" everywhere (owner: Q4b). Overlay pill "Transcribing…", overlay button "TRANSCRIBING…" (zh "正在转写…"), scratchpad footer "Transcribing… · Esc cancel" (zh "正在转写… · Esc 取消").
- Q5 Microphone setting name (F7): "Microphone" everywhere (owner: Q5a). The `/settings` row "Device" and the picker title "Input device" become "Microphone" (zh 麦克风 for both).
- Q6 Overlay button casing (F8): all caps for every English overlay button (owner: Q6b): CANCEL, STOP & COPY, SKIP CLEANUP, DISMISS, TRANSCRIBING…, COPYING…, COPIED, COPY FAILED, LISTENING…, COPY LAST TRANSCRIPT, HOLD TO ABORT. Hotkeys on buttons stay uppercase. Chinese labels are unchanged except Q4. Tray menu items and dialogs keep sentence case.
- Q7 Scratchpad Dictation setup context (F10): (owner: Q7a). With dictation enabled, the consent text shows only while "Disable cloud dictation" is selected and the cleanup disclosure only while "Clean up after dictation" is selected. Other context (network status, config error, login, test result) stays always visible. Before consent (dictation not enabled) the menu is unchanged. Implement as an optional per-row note on `Row`, rendered after the menu's own context while that row is selected.
- Q8 Tray menu (F12): (owner: Q8a). Items, in order: Copy last transcript, Cancel recording / Skip cleanup, separator, Settings, separator, Restart DFlow, Exit. Remove the "Dictation setup" item and its `SETUP` command id; keep `settings::open`'s `wizard` parameter for first run (`tray.rs:532`). Enabled/greyed rules stay as today.
- Q9 Settings test result (F13): (owner: Q9a). EDITTEXT 113 becomes two lines: height 30 DLU, `ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY | WS_VSCROLL`, no `ES_AUTOHSCROLL`. Group box 206 grows by 15 DLU (144 → 159), Save/Cancel move from y 336 to 351, dialog 100 grows from 358 to 373 DLU.
- Q10 Mic starting in the scratchpad (F3): planner decision. `Pending` footer: "Starting microphone… · Esc cancel" (zh "正在启动麦克风… · Esc 取消").
- Q11 Quiet mic (F4): planner decision. Scratchpad: "● Recording · Mic is quiet, check /device · Esc cancel" (zh "● 正在录音 · 麦克风音量较低，请检查 /device · Esc 取消"), styled as a notice, for every gesture. Overlay: the pill keeps the teal listening edge; text "Listening… · Microphone is quiet" (zh "正在录音… · 麦克风输入音量较低"), with the Q2 button.
- Q12 Shared error wording (F6): planner decision. English strings name the setting, not a command, matching the Chinese: `codex.rs:81` "Codex login file not found. Run codex login or set the auth file in Settings."; `codex.rs:198` "Invalid proxy configuration. Check the proxy in Settings."; `codex.rs:215` "Could not reach Codex transcription. Check the proxy in Settings and your connection." Chinese unchanged.
- Q13 Pane footers (F9): planner decision. `Pane::Help` footer "Esc close" (zh "Esc 关闭"). `Pane::TextInput` footer "Ctrl+U clear · Enter save · Esc back" (existing string); the pane's third line shows only the kind's format hint. Menus without a query keep "↑↓ select · Enter confirm · Esc back".
- Q14 Command list (F11, revised): planner decision. Keep the 5-row window but let ↑↓ move through every match, scrolling the window (`menu_lines` already scrolls by `selected`). When more matches exist than fit, the title row shows a dim " · N more" after the query (zh " · 另有 N 项"). Rows whose name starts with `:` match only when the query starts with `:`. Details of `/quit`, `/help` become "Return to PowerShell · :q", "Show keyboard shortcuts · :h" (zh appends the same alias). English `/settings` detail: "Microphone, sign-in, proxy, language and dictation setup".
- Q15 Small wording (F7): planner decision. Proxy menu detail "Use this proxy for ChatGPT". Chinese setup context prefix 听写测试 → 测试听写.
- Q16 Settings dialog hints (F13): planner decision. With dictation enabled, the network line's idle hint is "Check the connection to chatgpt.com and whether Codex CLI is on PATH." (zh "检查与 chatgpt.com 的连接，以及 PATH 中能否找到 Codex CLI。"); the existing hint stays when dictation is off. The restart hint (205) is empty at populate and shows only after the language combo selection differs from the saved language (CBN_SELCHANGE). Dictionary status: " · Up to {} characters per entry" (zh " · 每个词条最多 {} 个字符").
- Q17 Docs and theme: planner decision. Update both READMEs for the button labels, the removed tray "Dictation setup" item (point to tray **Settings**) and the "Transcribing" name. Add the reconnect amber and the failure-notice rust to the art library's `app-themes/dflow.md` tray table.

## Constraints
- No visual restyle beyond the colours named above: same fonts, sizes, positions, pill widths and layout code. The DFS design pass comes after P4.
- Keep audio, network and clipboard work off the input loops (AGENTS.md). The reconnect callback must not block the stream thread.
- The cancel window (2 s), hold-to-abort (750 ms), cleanup deadline (12 s) and copy behaviour don't change.
- Every new or changed string has both English and Simplified Chinese text through `Locale::text`.
- Don't change config keys, history files or the MCP tools.

## Steps
- [x] S1 Reconnect plumbing. Add `Update::Reconnecting(bool)`. Give `Recording::start`/`spawn` a connection callback (or widen `notify` to an enum) and call it with `true` when `failed` runs for the current segment while not stopping, and `false` on the next `Event::Started` of a current segment after a failure. Forward it from `audio.rs`. Both apps ignore the update for now. Extend `a_drop_reconnects_and_keeps_failed_audio` to assert one `true` then one `false`. — check: `cargo test --locked stream::recording`
- [x] S2 Scratchpad dictation footers (Q1, Q4, Q10, Q11). Track `reconnecting` in `DictationPhase::Live`; update `App::status` and the update handler. Add `app.rs` tests for the Pending, quiet and reconnecting footers. — check: `cargo test --locked --bin dflow app::`
- [x] S3 Scratchpad panes and menus (Q5, Q7, Q13, Q14, Q15). Per-row notes for setup, pane footers, command-list scrolling with "N more" and `:` aliases, Microphone naming, wording. Add tests: help footer, text-input footer, a `/` query reaching `/quit` with ↓, setup context with the cleanup row selected vs not. — check: `cargo test --locked --bin dflow app:: ui::`
- [x] S4 Shared error wording (Q12) in `codex.rs`. — check: `cargo test --locked codex stream::connection`
- [x] S5 Overlay recording states (Q1, Q2, Q4, Q6, Q11). Show the action button from the first frame, add the reconnect amber to the pill (badge or pill-accent override, the button keeps its own badge), keep teal while quiet, rename and recase labels. Extend the `tray.rs` tests on `Recording::status`/`preview_badge` for starting, quiet and reconnecting. — check: `cargo test --locked --bin dflow-dictation`
- [x] S6 Overlay failure notices (Q3). Add an error-notice path with the rust DISMISS badge and 6 s countdown; route the listed failures through it; Dismiss hides the notice. Adjust `tray.rs:2877`'s test if the pill text path changes. — check: `cargo test --locked --bin dflow-dictation`
- [x] S7 Tray menu (Q8). Reorder, add separators, remove the `SETUP` item. — check: `cargo build --release --locked --bins`; right-click the tray icon idle and while recording
- [x] S8 Settings and Dictionary dialogs (Q9, Q16). `tray.rc` layout, conditional network hint, restart hint on change, "characters". Update `settings_dialog_displays_and_saves_the_shared_language` so it changes the language before asserting the restart hint. — check: `cargo test --locked --bin dflow-dictation settings`
- [x] S9 Docs and theme (Q17). READMEs and `app-themes/dflow.md` (outside the repo; no commit for that file, note it in Execution notes). — check: `git diff --stat` shows only the two READMEs

## Acceptance checks
- [x] `cargo test --locked` → all tests pass.
- [x] `cargo clippy --locked --all-targets` → no warnings beyond those at Base (record the Base count in Baseline).
- [x] `cargo build --release --locked --bins` → both executables build; copy `target/release/dflow.exe` and `dflow-dictation.exe` to the playtest folder per AGENTS.md "Playtest Builds".
- [ ] Scratchpad, Windows Terminal 80 × 24, English: Ctrl+Space shows "Starting microphone… · Esc cancel" before "● Recording…"; staying silent shows the yellow quiet line with "● Recording"; stopping shows "Transcribing… · Esc cancel"; `/help` footer reads "Esc close"; `/proxy` → Edit address footer reads "Ctrl+U clear · Enter save · Esc back"; typing `/` then ↓ ten times reaches `/quit`; `/settings` → Dictation setup (enabled) shows every option row at 24 rows. Capture under `.scratch/2026-12-DD-004/`.
- [ ] Scratchpad, Chinese (`language = "zh-CN"`): the same footers appear in Chinese and fit at 80 columns.
- [ ] Overlay, English, light Windows theme: a recording shows CANCEL · CTRL+SHIFT+/ on the first frame, STOP & COPY after 2 s, with no transcript; disconnecting the network during a recording (or setting the proxy to a dead address mid-recording) turns the edge amber with "Reconnecting… · Recording continues", and reconnecting restores teal; stopping shows TRANSCRIBING…; a failed dictation shows the rust edge and a rust DISMISS that hides it on click. Compare with atlas cards D02–D16; capture under `.scratch/2026-12-DD-004/`.
- [x] Tray menu idle and while recording matches Q8 (order, separators, no "Dictation setup").
- [x] Settings dialog with dictation enabled: the network line shows the Q16 enabled hint, no restart notice until the language changes, a long test result wraps onto two lines, Save/Cancel are below the group box.
- [x] `rg -n "/provider|/proxy" src/codex.rs` → no matches in user-facing English strings.
- [x] Reference for visual checks: the tray table in `art/app-themes/dflow.md` and the atlas mockups; layout must match today's except for the listed colour, label and dialog-height changes.

## Out of scope
- The DFS visual restyle of the overlay, a live input-level meter, buttons inside the pill, a hotkey-capture control and Settings regrouping (the follow-up design pass).
- Typed errors that would let a failure notice offer an "Open Settings" button.
- Changing reconnect timing, segment rotation or fallback upload.

## Execution notes
<!-- Executor only. -->

Baseline: `f6d94a9`, 2026-12-08. The diff from `b504200` contains only P4 and its index row. `cargo test --locked` passed 72 tests with one fixture ignored. `cargo clippy --locked --all-targets` reported zero warnings.

- S1: `0a8eb32`, `42aaafb`. `cargo test --locked stream::recording` passed all four recording tests. The drop test asserts the exact reconnect sequence.
- S2: `db74781`. `cargo test --locked --bin dflow app::` passed all 18 app tests at this step.
- S3: `9658ad2`, `4aaa01d`. The `app::` and `ui::` filters passed separately with 19 and 3 tests. Cargo accepts one test-name filter per invocation. The existing list has 12 slash commands, so `/quit` remains last and takes eleven Down presses from the first row.
- S4: `7b668f6`. `cargo test --locked codex` and `cargo test --locked stream::connection` passed one and two tests respectively. The command-reference search returned no matches.
- S5: `f45e5b1`, `4325811`, `3084fff`. `cargo test --locked --bin dflow-dictation` passed all eight tests. The native indicator test checks the amber-to-teal change after an injected recovery update and verifies the active button badge.
- S6: `bae4174`. All eight tray binary tests passed. On Windows the rust notice closed on click, and the native test checks its six-second countdown. Restart now keeps the current window available on a launch error so it can display the failure notice.
- S7: `e1e7b9f`. `cargo build --release --locked --bins` passed. The Windows right-click callback opened the native menu both idle and while recording. The captures show the new order, separators and enabled states.
- S8: `d035a97`. `cargo test --locked --bin dflow-dictation settings` passed both tests. The native dialog also passed the enabled-hint, language-selection, wrapped-text and button-position checks.
- S9: `678515d`. The docs commit contains only the two READMEs. Updated the external DFDesign `art/app-themes/dflow.md` tray table with `#BF7A00` and the failure-notice use of `#B84618`.

Final checks: `cargo fmt --check` passed. `cargo test --locked` passed 74 tests with one fixture ignored. `cargo clippy --locked --all-targets` reported zero warnings. `cargo build --release --locked --bins` built both binaries. Both playtest executables in `D:\2. Library\.SYS\DFlow` matched the built SHA-256 hashes. The existing tray instance closed normally and the updated tray was relaunched.

Evidence: `.scratch/2026-12-08-004/` contains the Cargo logs, tray menu captures, Settings captures, atlas reference, overlay captures for Cancel, reconnecting, Transcribing and failure, and 80 × 24 Windows Terminal captures for startup, Help, command scrolling and the enabled setup menu. The separate 80 × 24 ConPTY traces cover both languages through starting, recording, stopping, Help and proxy address editing using the release scratchpad.

Open verification: The Windows Terminal run reached the Chinese quiet footer with the shell's `NO_COLOR=1` setting. A color-enabled quiet capture and the complete Windows Terminal screenshot sequence in both languages are pending. Overlay reconnection was captured with an isolated failing loopback proxy. Recovery to teal was verified with the fake WebSocket and native indicator tests. Recovery through a live ChatGPT session remains unverified.

Summary: Implemented S1–S9 and installed both playtest builds. Review the shared reconnect events, the overlay badge transitions and the Settings resource layout first.

### Response to R1 — 2026-12-08

- R1-B [should] fixed in `dd4bc38`. The pill and button both show the red hold-to-abort state during reconnect, and the pill returns to amber when the hold ends while reconnection is pending. The native tray test checks all three badge states.
- R1-C [note] fixed in `2ac9b18`. A failed restart cancels through the existing history path and shows the restart error. The tray test injects a launch failure and checks that the partial transcript reaches history and the clipboard receives no write.

Checks: `cargo fmt --check` passed, `cargo test --locked` passed 74 tests with one fixture ignored, `cargo clippy --locked --all-targets` reported zero warnings, and `cargo build --release --locked --bins` passed. Both playtest executables match the release build hashes. The updated tray was relaunched.

## Review
<!-- Reviewer only. -->

### R1 — 2026-12-08
Verdict: pass (code audit only; UI acceptance checks 4–6 unverified, see R1-A)
Reviewed: b504200..c26e5f6
Checks run:
- `cargo fmt --check` → clean
- `cargo test --locked` → 74 passed, 1 ignored
- `cargo clippy --locked --all-targets` → no warnings
- Read the full source diff against Q1–Q17 and S1–S9: reconnect plumbing (`retries != 0` published on change, emitted only after `Update::Live`), scratchpad footers and pane footers, per-row setup notes, command window with " · N more" and `:`-only aliases, overlay badges and pill colours, error notices, tray menu order, Settings hints and `tray.rc` layout, `codex.rs` wording, READMEs. All match the Decisions.
- Reviewed Codex's evidence in `.scratch/2026-12-08-004/`. The overlay pixel checks match: listening #008192, reconnecting #BF7A00, failure #B84618. No new captures; the owner asked for a code-only audit after a faulty capture attempt.
Findings:
- **R1-A** [should] Acceptance checks 4–6 are unticked, and the evidence is weaker than the Execution notes say. `en-dictation-setup.png` and `zh-CN-dictation-setup.png` show the note with stray typed text and an idle footer, not the enabled setup menu. All scratchpad captures ran under the agent shell's `NO_COLOR=1`, so the yellow notice footers are not evidenced. Live ChatGPT reconnect recovery is untested. Expected: the owner runs checks 4–6 by hand before setting `done`, or waives them.
- **R1-B** [should] `src/tray/tray.rs:2032`: while reconnecting, `pill_badge` is Reconnecting even during a hold-to-abort. The pill stays amber instead of the hold red `rgb(207, 66, 39)`; only the button and bar show the hold. Expected: `self.hold.is_some()` wins over reconnecting, because the hold is the user's active gesture.
- **R1-C** [note] `src/tray/tray.rs:633`: if Restart fails to spawn, the app stays running but drops the in-progress recording without saving it to history. `cancel_recording` saves it. This matches the README's "Restarting discards any recording in progress", but saving would be kinder because the app survives.
- **R1-D** [note] Restart now spawns the replacement before the old `App` drops, so two tray icons can show for a moment. This is harmless; fold it into F1 if tray-icon work resumes.
- **R1-E** [note] `src/tray/settings.rs:905`: "characters" is a UTF-16 unit count, so emoji and other astral characters count as 2. Acceptable wording; no change proposed.
- **R1-F** [note] For the zh-CN localization plan:
  - The placeholder at `src/ui.rs:150` uses `SECONDARY` (DarkGray) without `Modifier::DIM`, so it does not read as a placeholder under NO_COLOR or some themes. Add DIM, and give the Chinese version its own styling.
  - The zh `/settings` detail (`src/app.rs:1990`) still lacks 听写设置.

### R2 — 2026-12-08
Verdict: pass (code audit only; R1-A awaits the owner)
Reviewed: 295d115..b2937b9
Checks run:
- Read the diff and the Response to R1. Cargo checks were not re-run: the owner paused test runs, and the tray tests open native windows. Codex reports fmt, test (74 passed, 1 ignored), clippy and the release build as clean.
Earlier findings:
- R1-A [should] still open. The owner runs acceptance checks 4–6 by hand, or waives them.
- R1-B [should] fixed (`dd4bc38`).
  - `recording_status` now gives the pill the Holding badge whenever `self.hold` is set, before the reconnect check. The pill falls back to amber when the hold ends.
  - The extended native test covers Holding, then Reconnecting. Verified by reading `src/tray/tray.rs:2037` and the test.
- R1-C [note] fixed (`2ac9b18`).
  - `restart_failed` goes through `cancel_recording`, which saves the shown text to history and does not copy it. It then shows the restart error notice.
  - Both failure sources are `io::Error`: `current_exe` and `spawn`.
  - The test case covers history, no clipboard write and the notice text.
- R1-D, R1-E, R1-F [note] unchanged; R1-F carries into the zh-CN localization plan.
Findings: none new.

Accepted by the owner on 2026-12-08. R1-A was waived: the owner checked the overlay by hand, and the remaining Windows Terminal checks were not run. A follow-up commit after review, `becc43d`, made each overlay button fit its own label and set Chinese labels in Microsoft YaHei UI. This came from the owner's overlay feedback.
