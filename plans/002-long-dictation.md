# P2 — Long, robust dictation

Status: dropped
Base: 65b1e98
Created: 2026-12-06 · Approved: 2026-12-06

> **Executor:** read this whole file and `AGENTS.md` first. The Decisions are settled; don't relitigate them. Work the Steps in order, one commit per step where practical, and tick each box as it lands. Record baseline, results, deviations and follow-ups under Execution notes only. Stop and ask if a step conflicts with the code. Set Status to `review` when every step is done.

## Goal
Dictation keeps going for as long as the owner talks. It no longer stops at 5 minutes, and it no longer ends the session when transcription falls behind. A brief network or server error is retried instead of ending the session. If a session still fails, nothing said so far is lost: DFlow Dictation copies the partial transcript to the clipboard, saves it to the history folder and shows the error long enough to read. Every DFlow Dictation transcript is also saved to `history/`.

## Context
Verified at Base `65b1e98`. Both binaries share `src/audio.rs`, so S1–S3 also change the terminal app (`dflow.exe`) and the setup test dictation (`src/setup.rs`). That is intended.

- **5-minute cap.** `record()` → `capture` closure, `src/audio.rs:226-228`: `while state == RECORDING && started.elapsed() < Duration::from_secs(300)`. Present since the first commit `08fbb9d`, with no rationale recorded. When the cap is reached, capture ends as if Stop were pressed: `Update::Finishing`, the remaining chunks upload, then `Done`/`Cleaned`. `started` is still needed by `InputMonitor::new(started)`.
- **Bounded upload queue.** `src/audio.rs:200` `mpsc::sync_channel(8)` carries `Vec<i16>` chunks (pause-delimited, ≤ `MAX_CHUNK_SECONDS` = 7 s at 16 kHz) from capture to the `upload` thread. `send_chunk` (`src/audio.rs:547-573`) uses `try_send`. A full queue returns "Transcription could not keep up. Try a shorter dictation." That error goes to `report_failure` and ends the session. Only one request is in flight at a time (`REQUEST_SLOT`), and `upload` (`src/audio.rs:316-370`) merges waiting chunks up to 7 s per request. Each step can make two requests (combined `previous + current` for revision, then standalone).
- **No retries.** `request_transcript` (`src/audio.rs:403-426`) calls `Transcriber::transcribe` once. `Codex::transcribe` (`src/codex.rs:182-262`) maps a send timeout or connection error to a string, and does the same for HTTP 401, 403, 429 and every other status. The client timeout is 35 s (`src/codex.rs:146`). `Transcriber` (`src/codex.rs:133-135`) returns `Result<String, String>`. Implementations: `Codex`, plus four test fakes in `src/audio.rs` tests (`Fake` ×2, `Blocking`, `Next`).
- **Tray failure path.** `App::fail` (`src/tray/tray.rs:1558-1573`) keeps a non-empty partial in `last_transcript` (tray menu Copy). It shows `{error}\nPartial transcript available from the tray menu.` through `notice` (2 s, `src/tray/tray.rs:1969`) and then hides. It does **not** copy to the clipboard. A normal end (`finish_recording`, `src/tray/tray.rs:1490-1517`) copies through `copy_last_transcript(CopyOrigin::Final(id))`. `copy_feedback` (`src/tray/tray.rs:1519-1556`) handles `CopyOrigin::{Manual, BeforeCleanup, Final(u64)}`. `cancel_recording` (`src/tray/tray.rs:1375`) drops the session and its text.
- **History.** `src/history.rs` (`History::new(dir)`, `save(text, Operation)`, `poll()`, `finish()`; atomic `persist_noclobber` files named `%Y-%m-%dT%H-%M-%S%.3fZ-<hex16>.md`) is declared `mod history;` in the terminal binary (`src/main.rs:4`) only, not in `src/lib.rs`. The terminal app uses `directory.join("history")`, where `directory = config.path.parent().parent()` (`src/main.rs:112-119`), so on the playtest machine it is `D:\2. Library\.SYS\DFlow\history`. The tray `App` holds its settings path in `app.path` (tests reassign it to a temp dir, `src/tray/tray.rs:2485`).
- **Tray test harness.** The windowed test around `src/tray/tray.rs:2380-2500` builds `Recording` by hand with `Session::test_channel()`, drives it with `updates.send(..)` + `app.tick()`, and fakes clipboard results with `feedback.send(ClipboardFeedback::…)`.
- No matching approach in DFDesign `standards/patterns.md` (no retry or backlog pattern).

## Decisions
- Q1 recording limit: remove it; record until the owner stops or cancels (owner: Q1a). Silence-only chunks are never uploaded (`send_chunk` → `has_speech`), so a forgotten session costs only an open microphone. The existing quiet-input warning stays.
- Q2 backlog: the upload queue becomes unbounded and capture never fails because transcription is behind (owner: Q2a). Memory is about 32 KB per second of queued speech. No new on-screen indicator; after Stop the existing Finishing/"Transcribing" state lasts until the queue drains. Keep the 7 s merge limit in `upload` (planner decision: larger merged requests would change the revision/alignment behaviour the tests pin).
- Q3 request failures: retry, then keep the text (owner: Q3a). Up to 3 attempts per request, waiting 1 s then 3 s. Retry only on: send timeout, connection/send error, HTTP 408, 429 and 500–599. Never retry: missing or invalid login, 401, 403, other 4xx, invalid response body, WAV prep errors. Wait inside the request slot (keeps one request in flight) and check for cancellation at least every 50 ms while waiting; a cancel during the wait returns `Ok(None)` like today. After the last failed attempt the session fails as today (`report_failure`), carrying the last error message.
- Q4 tray history: in scope (owner: Q4b). DFlow Dictation saves each session's non-empty transcript to the same `history/` folder as the terminal app (beside `config/`, derived from `app.path` at save time), in the same file format. It saves:
  - after `finish_recording`: the final text (cleaned, or raw if cleanup failed or was skipped). The cleanup error text is not saved.
  - after `fail`: the partial transcript.
  - after `cancel_recording` when the transcript is non-empty (planner decision: history is the safety net against an accidental long-press abort of a long dictation; cancelling still discards it from the clipboard and screen as today).
  Empty transcripts are never saved.
- Q5 typed transcription error (planner decision): `Transcriber::transcribe` returns `Result<String, TranscribeError>`. `pub struct TranscribeError { pub message: String, pub retryable: bool }` lives in `src/codex.rs`, with `impl From<String>` (non-retryable) so existing `?` on `settings_login` keeps working. `request_transcript` converts it back to `String` for the rest of the pipeline.
- Q6 retry delays in tests (planner decision): `upload` and `request_transcript` take the delays as a parameter (`&[Duration]`). Production passes `const RETRY_DELAYS: [Duration; 2] = [1 s, 3 s]`; tests pass `[Duration::ZERO; 2]`.
- Q7 queue send failure (planner decision): with an unbounded channel, `send` fails only when the upload thread has ended, which happens only after it has reported a failure or a cancellation. `send_chunk` then returns the existing "The transcription worker stopped unexpectedly." error; `report_failure` already ignores it when the state is `CANCELLED`. Delete the "could not keep up" strings.
- Q8 tray failure feedback (planner decision): `fail` keeps `last_transcript` as today. It also requests a clipboard copy of a non-empty partial with a new `CopyOrigin::Partial(u64)` (recording id) and saves it to history. It shows the notice for 6 s (`const FAILURE_NOTICE_TIME`) instead of 2 s, for every `fail` call. Hint text when a partial exists:
  - EN: "Partial transcript copied and saved to history."
  - ZH: "已转写的内容已复制并保存到历史记录"
  If clipboard feedback for that `Partial(id)` (matching id, no recording active) is `Failed`, re-show `{error}\n` + EN "Could not copy the partial transcript. It is in history and the tray menu." / ZH "无法复制已转写的内容，可在历史记录和托盘菜单中找到" for 6 s. A `Copied` result does nothing. Keep the error string in a field (e.g. `last_failure: Option<String>`) for that.
- Q9 tray history save failure (planner decision): the tray polls `History::poll()` in `tick`. On an `Err`, and only when no recording is active, show EN "Could not save the dictation to history." / ZH "无法将听写保存到历史记录" for 3 s. Successes are silent.
- Q10 history module location (planner decision): move `src/history.rs` into the library (`pub mod history;` in `src/lib.rs`), remove `mod history;` from `src/main.rs`, and import it as `dflow_scratchpad::history` in `src/app.rs` and `src/main.rs`. No behaviour change for the terminal app.

## Constraints
- Keep audio, network, clipboard and history I/O off the tray message loop and the terminal input loop (AGENTS.md). History writes go through the existing `History` worker thread.
- Do not change the chunking thresholds (`MAX_CHUNK_SECONDS`, `PAUSE_MS`, speech-energy constants), the endpoint request shape, the credentials handling or the 35 s client timeout.
- Keep one request in flight (`REQUEST_SLOT`) and the cancellation guarantees pinned by `cancellation_keeps_the_request_slot_until_the_backend_returns`.
- The terminal app keeps its current failure behaviour (inserted text stays in the note); it only gains S1–S3.
- History file name and content format stay byte-compatible with existing files.
- Credentials and note or transcript contents never appear in error messages.

## Steps
- [ ] S1 Remove the 5-minute cap: drop `&& started.elapsed() < Duration::from_secs(300)` from the capture loop in `src/audio.rs`. — check: `cargo test --lib audio` passes; `rg -n "from_secs\(300" src` finds nothing.
- [ ] S2 Unbounded upload queue (Q2, Q7): `chunk_tx/chunk_rx` become `mpsc::channel()`. `Chunker::push/flush/finish` and `send_chunk` take `&Sender<Vec<i16>>` and use `send`. Delete the "could not keep up" message. Update the chunker tests to `mpsc::channel()`. Add test `capture_queues_any_backlog_without_failing`: push 20 × 7 s of speech with no consumer → every push is `Ok` and 20 chunks are queued. — check: `cargo test --lib audio` passes; `rg -n "keep up|跟不上" src` finds nothing.
- [ ] S3 Typed errors and retries (Q3, Q5, Q6): add `TranscribeError` and classify the errors in `Codex::transcribe`. Add the retry loop with the delay parameter in `request_transcript` and thread `RETRY_DELAYS` from `record` through `upload`. Update the four test fakes to the new signature. New tests with zero delays:
  - (a) one retryable failure, then success → the transcript is used and 2 calls are made;
  - (b) a non-retryable failure → `Update::Failed` after 1 call;
  - (c) 3 retryable failures → `Update::Failed` with the last message after 3 calls;
  - (d) a cancel between attempts → no further call and no `Failed` update.
  Unit-test the status classification as a pure function `fn retryable_status(u16) -> bool` (408, 429, 500–599 true; 400, 401, 403, 404 false). — check: `cargo test --lib` passes.
- [ ] S4 Move history into the library (Q10). — check: `cargo test` passes; `cargo build --release` succeeds; existing `app.rs` history tests still pass unchanged.
- [ ] S5 Tray history saves (Q4, Q9): add a `History` field to the tray `App`, with the directory taken from `app.path` at save time (`path.parent().parent().join("history")`; if the path has no parent, treat it as a save failure, Q9). Save in `finish_recording`, `fail` and `cancel_recording` per Q4. Poll results in `tick` per Q9. Tray tests, in the windowed test harness with `app.path` in a temp dir:
  - Cleaned → 1 history file containing exactly the cleaned text;
  - Failed with partial → 1 file with the partial;
  - cancel with a non-empty transcript → 1 file;
  - Failed with an empty transcript → no file.
  Read the files after calling `History::finish()` (or an equivalent flush). — check: `cargo test --bin dflow-dictation` passes.
- [ ] S6 Tray failure feedback (Q8): add `CopyOrigin::Partial(u64)`, the clipboard copy in `fail`, `FAILURE_NOTICE_TIME` = 6 s, the new hint strings and the copy-failed re-notice. Tray tests:
  - Failed with partial → a clipboard copy is requested with the partial text, `status_until` is about 6 s out, and the pill text contains the error and the EN hint;
  - then `ClipboardFeedback::Failed` → the pill text contains the copy-failed line.
  — check: `cargo test --bin dflow-dictation` passes; `rg -n "available from the tray menu" src` finds nothing.
- [ ] S7 Release build and playtest copy: `cargo build --release`, then replace both playtest executables per AGENTS.md (check for running instances first). Record the results in Execution notes. — check: `D:\2. Library\.SYS\DFlow\dflow-dictation.exe` and `dflow.exe` timestamps match the build.

## Acceptance checks
- [ ] `cargo test` → all tests pass, including the new S2, S3, S5 and S6 tests.
- [ ] `cargo clippy --all-targets -- -D warnings` → clean.
- [ ] `rg -n "from_secs\(300|keep up|跟不上|available from the tray menu" src` → no matches.
- [ ] Manual, owner, DFlow Dictation (playtest build), English UI: dictate continuously for **6–7 minutes** through the configured proxy, then stop. The overlay stays up past 5:00, the final text is on the clipboard, and a new `.md` file in `D:\2. Library\.SYS\DFlow\history` contains it.
- [ ] Manual, owner, DFlow Dictation: start dictating, speak for about 20 s, then disable the proxy (or disconnect the network) for about 30 s while speaking, then restore it. Expected: either the session keeps going after the retries, or it fails with the error shown for about 6 s, the partial text on the clipboard and a matching file in `history/`. In neither case is the text lost.
- [ ] Manual, owner, terminal `dflow.exe`: a 6-minute dictation keeps inserting text past 5:00.

## Out of scope
- A visible backlog/lag indicator (Q2 alternative).
- Skipping a failed chunk and continuing the session (Q3 alternative).
- A tray menu item to open the history folder; incremental history saves during a recording; history retention or pruning.
- Larger merged requests to catch up faster; changing the 35 s request timeout.
- Changes to cleanup (`src/cleanup.rs`, 12 s deadline). On a very long transcript cleanup may time out, and that already falls back to the raw text.

## Execution notes

## Review
