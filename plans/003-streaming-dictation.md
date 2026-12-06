# P3 — Streaming dictation

Status: done
Base: 5b66918
Branch: `p3-streaming-dictation` (created from `main` at Base; all P3 commits go here, not on `main`)
Created: 2026-12-06 · Approved: 2026-12-06

> **Executor:** read this whole file and `AGENTS.md` first. The Decisions are settled; don't relitigate them. Work the Steps in order, one commit per step where practical, and tick each box as it lands. Record baseline, results, deviations and follow-ups under Execution notes only. Stop and ask if a step conflicts with the code. Set Status to `review` when every step is done.

## Goal
Dictation streams audio continuously to ChatGPT's streaming dictation service. Text appears word by word while the owner speaks, and the final text is ready about half a second after Stop. Recordings have no length limit. A dropped connection never loses speech: audio is kept and transcribed through the existing batch endpoint when the stream can't finish it. In DFlow Dictation a failed session still copies its text and saves it to `history/`. This replaces the clip-and-stitch pipeline and supersedes the dropped P2.

## Context
Verified at Base `5b66918`.

**Reference behaviour.** `.scratch/2026-12-06-dictation-re/findings.md` (git-ignored; copy anything you need, it may be pruned). Key facts:
- The Codex desktop app streams to `wss://chatgpt.com/backend-api/dictation/stream`.
- An owner-approved live probe (2026-12-06, `.scratch/2026-12-06-dictation-re/probe/src/main.rs`, logs `probe-*.log`) confirmed that the **Codex CLI login token works from DFlow**, with only:
  - subprotocols `chatgpt-dictation, openai-bearer.<access token>`;
  - headers `User-Agent` and `Origin: https://chatgpt.com`;
  - no query string;
  - transport through the configured HTTP proxy with CONNECT.
- Protocol, as observed:
  - Client sends `session.start {dictation_session_id, attempt_id, client_capabilities:["server_stop_requested"], config:{input_audio_format:"pcm16", sample_rate_hz, num_channels:1, max_buffer_size_bytes:4194304, max_utterance_duration_ms:30000, session_ttl_ms:300000, provider_mode:"streaming_sse", transcript_delivery_mode:"segment", vad:{type:"server_vad", threshold:0.5, prefix_padding_ms:300, silence_duration_ms:500}}}`, then `audio.append {audio: base64 PCM16 LE}`, then `session.close`.
  - Server sends `session.started`, `session.updated` (one per audio frame; status `active|closed`), `speech.started/stopped {utterance_id}`, `transcript.segment|delta|final {utterance_id, revision, text}`, `session.stop_requested {reason, grace_period_ms}`, `transcript.failed {utterance_id?, error}`, `session.error {fatal, error{code,message,retryable}}`, `audio.frame_processed`.
  - Measured timings: first word about 1.0 s after speech onset, then a word every 0.2–0.4 s. After `session.close`: `transcript.final` +0.52 s, `session.updated{closed}` +0.55 s. Segment text has a leading space; the final is trimmed.
  - The desktop app splits recordings into new sessions because `session_ttl_ms` is 300 s, and recovers a failed session by posting that session's kept audio as a WAV to `/transcribe`.

**DFlow today.**
- `src/audio.rs` (956 lines) `record()` contains:
  - capture: CPAL, mono f32 mixed in the callback, `sync_channel(48)` of `Vec<f32>`, `stream_failed` flag;
  - `Chunker` (energy VAD, 350 ms pause / 7 s hard cut, downsample to 16 kHz in `send_chunk`);
  - a bounded `sync_channel(8)` to `upload()`, which makes 1–2 `/transcribe` requests per clip under `REQUEST_SLOT` and stitches the results with `transcript::Transcript::merge`;
  - a hard `300 s` capture limit (`audio.rs:227`).
- What survives:
  - `InputMonitor` (quiet-input warning);
  - `complete_recording` (cleanup hand-off);
  - `report_failure`;
  - `wav()`;
  - `request_transcript` / `REQUEST_SLOT` (for fallback).
- **The UI contract is the `Update` enum and `Session` API** (`start`, `start_from_config`, `test_dictation`, `stop`, `test_channel`, `Drop` → cancel). Callers:
  - `src/app.rs:518-562`: the terminal app. `Update::Transcript(text)` calls `editor.transcript(&mut range, &text)`, which replaces the whole dictated span, so a growing or revised full text just works.
  - `src/tray/tray.rs:1380-1437`: the tray.
  - `src/setup.rs:278-312`: setup's test dictation.
- `src/transcript.rs`: `Transcript` (`has_tail/append/merge`) is used only by `audio.rs`. `clean_text` is used by `app.rs` and `audio.rs`; `needs_space` by `editor.rs`.
- `src/codex.rs`:
  - `settings_login` (`pub(crate)`) reads the login before each session;
  - `Codex::transcribe` does `/transcribe` with UA `dsh-voice`, maps 401/403/429/other, and has a 35 s timeout;
  - `client()` builds the proxy-aware reqwest client.
- Proxy settings (`src/config.rs:53-95`): `ProxySettings {url, enabled}`; the scheme is `http`, `https` or `socks5`, without credentials, path or query. Default `http://127.0.0.1:10808`; the owner's playtest config uses it enabled.
- Tray failure path: `App::fail` (`tray.rs:1558`) keeps `last_transcript`, shows a 2 s notice and does not copy. `finish_recording` (`tray.rs:1490`) copies through `CopyOrigin::Final`. `cancel_recording` drops the text.
- History: `src/history.rs` is a terminal-binary module (`main.rs:4 mod history;`). It writes atomic `%Y-%m-%dT%H-%M-%S%.3fZ-<hex16>.md` files into `history/` beside `config/` (`main.rs:112-119`).
- Live-state UI strings: terminal footer `app.rs:353-385` (`DictationPhase::Live {quiet}`); tray `Recording::status` (`tray.rs:253`).

## Decisions
- Q1 transport: a streaming WebSocket session to `wss://chatgpt.com/backend-api/dictation/stream` replaces the clip pipeline (owner, 2026-12-06: "Do that instead"). Remove `Chunker`, the speech-energy constants used only by it, `upload`/`transcribe_chunk`, the 300 s cap, and `transcript::Transcript` and its tests. Keep `clean_text` and `needs_space`. No setting to switch back to clips: `/transcribe` stays as the fallback (Q6).
- Q2 identity (planner, probe-proven): the subprotocols are exactly `chatgpt-dictation` and `openai-bearer.<access token>`, with no `codex-desktop` and no query string. Headers: `User-Agent: DFlow/<CARGO_PKG_VERSION>` and `Origin: https://chatgpt.com`. No `chatgpt-account-id`. `dictation_session_id` is `dflow-<32 random hex>` per session; `attempt_id` is the 1-based segment number as a string. Read the login with `settings_login` before each session, as today.
- Q3 library (planner): sync `tungstenite` (rustls with webpki roots, matching reqwest's rustls) on dedicated threads, like the current thread design. No new async runtime use.
- Q4 proxy (planner): when the proxy is enabled, tunnel to `chatgpt.com:443`:
  - `http`: plain `CONNECT`;
  - `https`: TLS to the proxy, then `CONNECT`;
  - `socks5`: no-auth method, domain address type.

  Then do the WebSocket TLS inside the tunnel. A proxy failure maps to the existing "Could not reach Codex transcription. Check /proxy and your connection." text. Connect timeout 10 s; `session.started` timeout 10 s.
- Q5 audio (planner): stream **24 kHz mono PCM16** (the probe-proven rate), downsampled from the device rate with the existing box-average method generalised to any target rate, in frames of 1024 samples (about 43 ms). Keep each session segment's 24 kHz samples in memory until that segment completes, then free them. The fallback WAV is resampled to 16 kHz (the format `/transcribe` is known to accept).
- Q6 segments and recovery (planner, mirrors the desktop app). A recording is an ordered list of **segments**, each one server session, holding at most 300 s of audio.
  - **Rotate:** start the next segment once a `speech.stopped` arrives after the current segment has 240 s of audio. Rotate anyway at 285 s, or immediately on `session.stop_requested`. Audio after the switch goes to the new segment and is queued until its `session.started` arrives. The old segment gets `session.close` and finishes in the background.
  - **Failure mid-recording:** a connect, handshake, socket, `transcript.failed` or fatal `session.error` failure marks the segment `failed`. Its kept audio stays, capture continues, and a new segment connects, retrying with backoff of 1, 2, 4 then 8 s (capped) while recording. Audio captured while no connection is up is kept in the current segment.
  - **Stop:** append 250 ms of silence, send `session.close` to every live segment, and wait up to 15 s each for `session.updated{status:"closed"}`. A segment becomes `failed` if it closes uncleanly or an utterance produced non-empty partial text without a `transcript.final`.
  - **Recovery:** each `failed` segment with audio is transcribed through `/transcribe` (existing `Codex::transcribe` under `REQUEST_SLOT`, 16 kHz WAV). Allow 120 s per request and retry up to 2 times (1 s, 3 s) on timeout, connection error, 408, 429 or 5xx. Its text replaces that segment's partial text.
  - **Errors:** 401 and 403 are not retryable. They end the session with the existing login or denied messages, keeping the text so far.
- Q7 live text (planner): the transcript is built per segment, in segment order, with utterances in the order of their first event. For each utterance use `transcript.final` if present, else the highest-revision `segment`/`delta` text. Trim each part and join with `needs_space` rules (no space between CJK). Recovered text replaces a whole failed segment. Ignore `session.updated` except `status:"closed"`, `audio.frame_processed`, and unknown event types. After any change, send `Update::Transcript(full text)` with `clean_text` applied.
- Q8 reconnect presentation (superseded by the owner on 2026-12-06, `3290595`): keep the normal recording status, existing quiet-input behavior, and the last preview during a reconnect. Live transcript updates resume after reconnection.
- Q9 tray failure handling (carried from P2 Q8): `fail` keeps `last_transcript`, copies a non-empty partial to the clipboard with a new `CopyOrigin::Partial(u64)`, and shows the notice for 6 s (`FAILURE_NOTICE_TIME`) for every failure.
  - Hint: EN "Partial transcript copied and saved to history." / ZH "已转写的内容已复制并保存到历史记录".
  - On a `Failed` clipboard result for that id, re-show `{error}\n` + EN "Could not copy the partial transcript. It is in history and the tray menu." / ZH "无法复制已转写的内容，可在历史记录和托盘菜单中找到".
- Q10 tray history (carried from P2 Q4, Q9, Q10):
  - Move `history` into the library (`pub mod history;` in `lib.rs`; import it as `dflow_scratchpad::history`).
  - The tray saves the non-empty final text after `finish_recording`, the partial after `fail`, and a non-empty transcript on `cancel_recording`. The folder is `history/` beside `config/`, derived from `app.path` at save time.
  - If saving fails while no recording is active, show EN "Could not save the dictation to history." / ZH "无法将听写保存到历史记录" for 3 s.
- Q11 cleanup: unchanged in P3. It still starts `codex app-server` per run with the 12 s deadline. A warm app-server and the cleanup prompt are F2.
- Q13 one backend for both apps (owner, 2026-12-06): `dflow.exe`, `dflow-dictation.exe` and setup's test dictation all use the same streaming backend through `dflow_scratchpad::audio::Session`. The `src/stream/` module, the endpoint constant, segments and recovery live only in the library crate. The binaries (`src/app.rs`, `src/main.rs`, `src/tray/*`, `src/setup.rs`) contain no transport, endpoint or recovery code; they only react to `Update`s. Today all three already start `Session` (`app.rs:894`, `tray.rs:1298`, `setup.rs:235`); keep it that way.
- Q12 docs (planner): update README "Quick start" and the dictation sections:
  - DFlow streams microphone audio to OpenAI at `chatgpt.com` while you dictate;
  - the service may keep session audio (the server reports `session_asset_mode: "session_wav"`);
  - DFlow keeps recording if the connection drops, resumes live text after reconnecting, and transcribes audio that still needs recovery when you stop;
  - remove any 5-minute or "shorter dictation" wording.

  Update the AGENTS.md "Transcription" section to describe the streaming endpoint, the `/transcribe` fallback, segments, and kept audio.

## Constraints
- The `Update`/`Session` contract stays source-compatible for the editor, the tray and setup. `Session::test_channel` keeps working.
- No audio, network or clipboard I/O on the terminal input loop or the tray message loop (AGENTS.md). Credentials never appear in settings, logs, errors or test output. The access token travels only in the subprotocol header.
- One recording at a time per process. Keep `REQUEST_SLOT` and the behaviour pinned by `cancellation_keeps_the_request_slot_until_the_backend_returns` for fallback requests.
- Cancellation (`Session` drop or `CANCELLED`): close every socket without sending `session.close`, discard kept audio, and send no further updates, as today.
- Keep inserted text on cancellation or failure in the terminal app, and keep the dictated span as one undo step (`editor.begin`/`finish`).
- Unrelated TOML keys and the settings schema are unchanged; there are no new settings.

## Steps
- [x] S1 Protocol and transcript assembly, pure (Q7): add a `src/stream/` module with outgoing message builders (`session.start` per Q2/Q5, `audio.append`, `session.close`), serde parsing of incoming events (unknown types tolerated), and a `StreamTranscript` that applies events per Q7. Unit tests:
  - revisions are applied and lower revisions ignored;
  - a final replaces a partial;
  - utterance order is kept;
  - CJK joins without a space;
  - recovered segment text replaces that segment;
  - `session.updated` noise is ignored.

  Check: `cargo test --lib stream` passes.
- [x] S2 Connection and tunnel (Q3, Q4): `tungstenite` dependency; a connect function taking an endpoint URL (production `wss://chatgpt.com/backend-api/dictation/stream`; tests use `ws://127.0.0.1:<port>`) plus `ProxySettings`. Add direct, `http` CONNECT, `https` CONNECT and `socks5` tunnels. Map handshake statuses (401, 403, 429, other) to the existing `codex.rs` texts, without the token. Tests:
  - a local fake HTTP CONNECT proxy and a fake SOCKS5 proxy each relay to a local fake WebSocket server that checks the subprotocols and returns `session.started`;
  - a 401 handshake maps to the login message;
  - no error string contains the token (assert on a sentinel token).

  Check: `cargo test --lib stream` passes.
- [x] S3 Segment manager (Q5, Q6, Q8): a worker that owns segments, takes 24 kHz PCM16 frames from capture over an unbounded channel, sends them to the open segment, applies events, rotates, reconnects with backoff, keeps and frees audio, emits `Update::Transcript`, and on stop closes segments and returns the list of failed segments with their audio. Drive it with a fake server, using injectable timings (rotation thresholds, backoff, close timeout) so tests run fast:
  - (a) live segments produce growing `Transcript` updates;
  - (b) `session.stop_requested` rotates, and text from both segments is kept in order;
  - (c) after a server drop mid-recording, live transcript updates resume once the new segment connects and the dropped segment is reported failed with its audio;
  - (d) a missing final after non-empty partial text marks the segment failed. A textless utterance can close successfully;
  - (e) cancel sends nothing further and sends no `session.close`.

  Check: `cargo test --lib stream` passes.
- [x] S4 Wire into `Session` (Q1, Q6 recovery): `record()` keeps device setup, capture, `InputMonitor` and `stream_failed`, downsamples to 24 kHz and feeds the segment manager. On stop it runs recovery for failed segments through `request_transcript` with retries (fake `Transcriber` in tests), then `complete_recording`. Remove the cap, `Chunker`, `upload`, `transcribe_chunk`, `transcript::Transcript` and their tests; keep the slot/cancellation test. Tests:
  - a failed segment's audio is recovered as a 16 kHz WAV whose duration matches the kept audio, and its text lands in its slot;
  - a retryable `/transcribe` failure is retried, while 401 is not;
  - if recovery fails, `Update::Failed` carries the error, and the earlier `Transcript` update still holds the other segments' text.

  Check: `cargo test` passes; `rg -n "from_secs\(300|Chunker|fn upload|has_tail" src` finds nothing.
- [x] S5 Live transcript UI (Q8): keep the normal recording status and the last transcript during a reconnect. Show live revisions in setup's Test dictation. Check: `cargo test` passes.
- [x] S6 Move history into the library (Q10): no behaviour change. Check: `cargo test` passes and the existing `app.rs` history tests pass unchanged.
- [x] S7 Tray history and failure handling (Q9, Q10). Tray tests in the existing windowed harness, with `app.path` in a temp dir:
  - Cleaned → 1 history file with the cleaned text;
  - Failed with partial → 1 file, a clipboard copy requested with the partial, `status_until` about 6 s out, and the EN hint in the pill;
  - `ClipboardFeedback::Failed` → the copy-failed line;
  - cancel with text → 1 file;
  - Failed with empty text → no file.

  Check: `cargo test --bin dflow-dictation` passes; `rg -n "available from the tray menu" src` finds nothing.
- [x] S8 Docs (Q12): update README and AGENTS.md. Check: `rg -n -i "shorter dictation|5 min|five min" README.md AGENTS.md` finds nothing relevant; the README says audio streams and may be kept by the service.
- [x] S9 Build, playtest and live verification: `cargo build --release`, then replace both playtest executables per AGENTS.md. Run one short opt-in live dictation through the tray and record the timings in Execution notes. Check: the playtest executable timestamps match the build.

## Acceptance checks
- [x] `cargo test` → all pass, including the new `stream` tests (fake server, fake proxies), the recovery tests and the tray tests.
- [x] `cargo clippy --all-targets -- -D warnings` → clean.
- [x] `rg -n "from_secs\(300|Chunker|keep up|跟不上|has_tail|available from the tray menu" src` → no matches.
- [x] A sentinel-token test proves no error or update text contains the token.
- [x] One backend (Q13): `rg -n "dictation/stream|tungstenite|openai-bearer" src` → matches only under `src/stream/` (and `Cargo.toml` for the dependency); `rg -n "Session::(start|start_from_config|test_dictation)" src/app.rs src/tray src/setup.rs` → still the three call sites, none of which builds its own connection.
- [x] `git branch --show-current` → `p3-streaming-dictation`; `main` is unchanged from Base.
- [ ] Manual, owner, DFlow Dictation playtest, English UI, through the configured proxy: speak normally for about 30 s. Words appear in the pill while speaking, roughly a second behind. After Stop & Copy the text is on the clipboard within about 2 s (plus cleanup if enabled), and a new `history/*.md` file holds it.
- [ ] Manual, owner, DFlow Dictation: dictate for **6–7 minutes**. Text keeps appearing past 5:00 (segment rotation), and the final text covers the whole recording with no gap or duplicated sentence around the rotation.
- [ ] Manual, owner, DFlow Dictation: about 20 s in, disable the proxy for about 20 s while speaking, then re-enable it.
  - The pill retains the last preview during the outage. Live text resumes after reconnecting.
  - After Stop, the sentences spoken during the outage appear (recovered through `/transcribe`).
- [ ] Manual, owner, terminal `dflow.exe`: a 1-minute dictation inserts text word by word mid-note, keeps the surrounding text, and undoes as one step. During the same outage test, the normal recording footer and the inserted transcript stay visible. Live text resumes after reconnecting, and the sentences spoken during the outage appear after Stop.
- [ ] Manual, owner, setup **Test dictation** (from either app) shows word-by-word text from the same stream.

## Out of scope
- Cleanup changes: warm app-server, Codex-style cleanup prompt, cleanup model (F2).
- Language selection, dictation context or surrounding text sent to the server, speak-challenge mode, `v2/stream`.
- Client-side noise suppression or echo cancellation; device sample rates other than through the downsampler.
- Any setting to choose between streaming and clips.
- Incremental history saves during a recording; history pruning; a tray item to open history.

## Execution notes
Baseline: 9bd586f (2026-12-06), clean worktree. HEAD differs from Base only by the P3 plan and index commit. Local main is 5b66918. cargo test: 61 passed, one fixture ignored.


- S1: 778b252. cargo test --lib stream: 4 passed.

- S2: b8a4327. cargo test --offline --lib stream: 6 passed, including the two proxy relays and sanitized 401 handshake.

- S3: 2b06526. cargo test --offline --lib stream: 10 passed, including live revisions, stop-requested rotation, drop and reconnect, missing final, and cancellation. The production entry point is wired in S4.

- S4: 5125fb9. cargo test --offline: 69 passed, one fixture ignored. Old pipeline search returned no matches. The rotation fixture accepts either cross-socket final-arrival order and checks the assembled order.

- S5: 6de309b. cargo test --offline: 70 passed, one fixture ignored. Setup now displays its latest transcript while recording to meet the setup acceptance check. The shared setup regression test verifies live and final text.

- S6: 89a18f8. cargo test --offline: 70 passed, one fixture ignored, including the unchanged scratchpad history checks.

- S7: 12e1483. cargo test --offline --bin dflow-dictation: 8 passed. The obsolete partial-transcript hint is absent. Kept Stop & Copy available when the pause or quiet notice replaces an existing preview.

- S8: 79ae7d6. README and local AGENTS.md document streaming, retention, and recovery. The obsolete wording search returned no matches. AGENTS.md is intentionally Git-ignored.

- S9 (build and deployment): cargo build --offline --release --locked passed. Both playtest executables match the release outputs by SHA-256 and UTC timestamp. dflow.exe: 2026-12-06T10:27:30.5348030Z. dflow-dictation.exe: 2026-12-06T10:27:24.7614344Z. Closed the verified old tray process using the authorized fallback and relaunched the updated tray. The short opt-in live run and timings are pending.
- Acceptance: cargo test --locked --quiet passed (71 passed, one fixture ignored). The obsolete-code search returned no matches. The sentinel tests checked both sanitized handshake errors and streaming transcript updates. Streaming transport references are all in src/stream/; the three UI entry points still call Session. The branch is p3-streaming-dictation and main remains at 5b66918.
- Acceptance: strict Clippy reports pre-existing lints for Clipboard::new, two Win32 icon resource identifiers, a tray test iterator, and the tray settings test-module location. All are present at 5b66918. The diagnostic rerun with just those four lint categories allowed passed.
- Owner update (2026-12-06): The owner reported very fast first words and fast Stop & Copy on the live tray playtest. Timing was qualitative. The playtest history folder contained new Markdown files after deployment. Recording length and the extended owner scenarios remain unverified.
- Owner revision (2026-12-06, 3290595): Supersedes Q8 and the pause-message assertions in S3, S5, and the owner outage checks. Display the usual recording status and retain the last visible preview during a reconnect. Reconnection and audio recovery remain part of acceptance. Cleanup already defaulted to off. Set the shared playtest config's explicit cleanup override to false and document the opt-in use cases in both languages.
- S9 follow-up: cargo test --offline --locked --quiet passed (71 passed, one fixture ignored). The diagnostic Clippy run allowing the same four baseline lint categories passed. cargo build --offline --release --locked passed. Both playtest files matched by SHA-256 and UTC timestamp after redeployment. dflow.exe: 2026-12-06T10:36:31.1549207Z. dflow-dictation.exe: 2026-12-06T10:36:23.2399169Z. Relaunched the tray with cleanup verified off.
- Blocked: The strict Clippy check and remaining owner acceptance scenarios are open.

### Response to R1 — 2026-12-06

- R1-A [should] fixed in c118d53. A clean close accepts textless utterances and still recovers utterances that produced non-empty partial text without a final. The rotation fixture sends a textless utterance alongside finalized text. Check: `cargo test --offline --locked --lib stream --quiet` passed (10).
- R1-B [should] fixed in c6639b7. The fallback client uses a 120 s total request timeout. The recovery constructor test verifies the timeout passed to the HTTP client builder. Check: `cargo test --offline --locked --lib recovery --quiet` passed (4).
- R1-C [should] fixed in 01f70d5. Addressed all four baseline lint categories. Check: `cargo clippy --offline --locked --all-targets -- -D warnings` passed.
- R1-D [should] fixed in d437051. Updated the reconnect decision, implementation steps and manual outage checks to match the owner revision. The worktree plan and index both say `review`.
- R1-E, R1-F and R1-G [note] remain follow-ups: batch adjacent failed segments during extended outages, rename the classification method, and decide how to version the local AGENTS.md update.

`cargo test --offline --locked --quiet` passed (72 passed, one ignored fixture). The source searches confirmed the retired pipeline remains absent, the three entry points still use the shared Session, and the transport stays within the library. The branch is `p3-streaming-dictation` and main remains at `5b66918`. Both playtest executables were rebuilt with `cargo build --offline --release --locked`, copied, and verified against the release outputs by SHA-256 and UTC timestamp. The tray was relaunched. Extended live acceptance scenarios remain owner checks.

## Review
### R1 — 2026-12-06
Verdict: pass. The code matches the Decisions as revised by the owner. The owner's manual scenarios are still open; see the checks below.
Reviewed: 5b66918..4155934 (branch `p3-streaming-dictation`; worktree clean, nothing uncommitted)
Checks run:
- `cargo test --offline --locked` → 71 passed, 0 failed, 1 ignored (the intended `cleanup::tests::fake_app_server` stdio fixture).
- `git grep -n -E "from_secs\(300|Chunker|keep up|跟不上|has_tail|available from the tray menu" -- src` → no matches.
- `git grep -E "dictation/stream|tungstenite|openai-bearer" -- src Cargo.toml` → only `Cargo.toml` and `src/stream/{connection,recording,socket}.rs` (Q13 holds).
- `git grep -E "Session::(start|start_from_config|test_dictation)" -- src/app.rs src/tray src/setup.rs` → `app.rs:893`, `tray.rs:1308`, `setup.rs:235`, as before; none builds a connection (Q13 holds).
- `git branch --show-current` → `p3-streaming-dictation`; `git rev-parse --short main` → `5b66918` (main unchanged).
- Sentinel-token coverage: `connection.rs` `handshake_401_uses_a_static_message_and_discards_the_response_body` and `recording.rs` `next()` assert the token is absent from errors and updates → pass (in the 71).
- `cargo clippy --offline --locked --all-targets -- -D warnings` → **fails** on 4 lints. `git blame` and the diff show all four predate Base (`clipboard.rs:27`, `tray.rs:429-430` from `e739352`/`8b89caa`, `tray.rs:2272` from `01f2278`, `tray/settings.rs:888` unchanged). Plain `cargo clippy --all-targets` reports no warning in code added by this branch. See R1-C.
- Cleanup change: the code default was already off (`config.rs:46`, `:405`, unchanged). The playtest `config/dflow.toml` has `cleanup = false`. README/README.zh-CN and the setup hint describe it as off by default and opt-in → consistent.
- Owner revision `3290595` (no "Live text paused" state; keep the last preview during reconnects): verified. `Update::LiveText` and its strings are gone from `app.rs`, `tray.rs`, `setup.rs` and `stream/`, and the reconnect test now asserts reconnection and kept audio without a pause notice.
- Not run here (owner, microphone needed): the 30 s tray scenario (owner reported fast first words and Stop & Copy, qualitatively), 6–7 min rotation, proxy-outage recovery, terminal mid-note insertion and undo, setup Test dictation.
- UI inspection: no screenshots. P3 changes only status text, notice timing and the setup live preview, which the tray and setup tests cover; there is no layout or theme change to compare.
Findings:
- **R1-A** [should] `src/stream/mod.rs:157` `has_unfinished_utterances` counts every utterance without a `transcript.final`, including ones that only got `speech.started` (for example a cough or a click that triggers server VAD but yields no text). One such utterance makes `recording.rs:344` mark the whole segment failed. Stop then re-transcribes up to 285 s of audio through `/transcribe`, replacing good streamed text and slowing Stop. It's not known whether the server sends an empty `transcript.final` in that case. Expected: either treat an utterance that never produced text as finished when the session closes, or confirm the server behaviour with a short noise-only probe and record it.
- **R1-B** [should] `src/audio.rs:253` recovery uses `Codex::new`, whose client timeout is still 35 s (`codex.rs:167`), sized for 7 s clips. A failed segment can now hold up to 285 s of audio (about 9 MB as a 16 kHz WAV) and goes through the proxy. It can time out on all 3 attempts and end in `Update::Failed`, keeping only the streamed partial. Expected: a recovery timeout scaled to the upload (for example 120 s, or proportional to duration), with a test that the recovery client is built with it.
- **R1-C** [should] The strict Clippy acceptance check can't pass because of the 4 pre-existing lints listed above. This branch introduces none. Owner's call: waive for P3, or a one-commit follow-up (`impl Default for Clipboard`, `std::ptr::without_provenance` for the two icon IDs, `next_back()` at `tray.rs:2272`, move the item above the test module in `tray/settings.rs`).
- **R1-D** [should] The plan text is stale after the owner revision: Decision Q8, step S5 and the third and fourth manual checks still describe the "Live text paused" pill and footer. Expected: mark Q8 superseded by the owner (2026-12-06, `3290595`: keep the normal recording status and the last preview during a reconnect), and reword the outage checks to "live text resumes after reconnect; sentences spoken during the outage appear after Stop".
- **R1-E** [note] During a long outage each failed reconnect attempt leaves a short failed segment (backoff up to 8 s plus the 10 s connect timeout). At Stop each one gets its own `/transcribe` request, so Stop is slow and each piece loses context. A follow-up could merge adjacent failed segments (up to 285 s) before recovery.
- **R1-F** [note] `Transcriber::transcribe_with_retry` (`codex.rs:136`) doesn't retry; it only classifies errors, and the retry loop is in `audio.rs:366`. Rename it (for example `transcribe_classified`) so it doesn't suggest a second retry layer.
- **R1-G** [note] `AGENTS.md` is git-ignored (`.gitignore:5`), so the S8 Transcription-section update exists only in this working copy and isn't versioned with the code it describes. Owner's call whether that's intended.

### R2 — 2026-12-06
Verdict: pass (accepted by the owner, 2026-12-06). All four R1 `should` findings are fixed and verified; the three notes are recorded as follow-ups. The owner's live scenarios are still open.
Reviewed: 4155934..a9034b7 (worktree: only this review's plan and index edits are uncommitted)
Checks run:
- `cargo test --offline --locked --quiet` → 72 passed (39 lib, 25 `dflow`, 8 `dflow-dictation`), 0 failed, 1 ignored (the `fake_app_server` fixture).
- `cargo clippy --offline --locked --all-targets -- -D warnings` → passes, no warnings.
- `git diff 4155934..HEAD -- src/tray/settings.rs`: 73 lines added, 73 removed, identical as sets → a pure move of the item above the test module, no behaviour change.
- `git grep -nE "Chunker|MAX_RECORDING|Live text paused|LiveText" -- src` → no matches.
- `git rev-parse --short main` → `5b66918` (main unchanged).
- Playtest: `dflow.exe` and `dflow-dictation.exe` match `target/release` by SHA-256. They were built at 10:46Z, after the last code commit (`01f70d5`, 10:44Z).
Earlier findings:
- R1-A [should] fixed (c118d53). `stream/mod.rs` now tracks `had_partial_text`, and `has_unfinished_utterances` counts only utterances that had non-empty partial text and no final. An utterance with only speech events or a blank partial no longer fails its segment. The rotation fixture adds a blank "click" utterance next to finalized text and still assembles without recovery. `stream_keeps_latest_revision_and_prefers_the_final` still asserts that a non-empty partial without a final is unfinished. Verified by the test run above.
- R1-B [should] fixed (c6639b7). `RECOVERY_TIMEOUT` is 120 s in `codex.rs`, passed through `Codex::with_client_builder`. `recovery_client_allows_two_minutes_for_the_upload_and_response` asserts the value. The streaming socket's own timeouts are unchanged.
- R1-C [should] fixed (01f70d5): `impl Default for Clipboard`, `std::ptr::without_provenance` for the icon IDs, `next_back()` in the tray test, and the `settings.rs` move. Verified by strict Clippy above.
- R1-D [should] fixed (d437051). Q8 is marked superseded by the owner revision (`3290595`), and no "paused" wording remains outside the R1 text that quotes it.
- R1-E, R1-F [note] → index Ideas F3, F4.
- R1-G [note] still the owner's call (`AGENTS.md` is git-ignored).
Findings:
- **R2-A** [note] Execution notes line 190 still says "Blocked: The strict Clippy check … are open". Clippy now passes; only the owner's live scenarios remain. Reword it when the owner checks are recorded.
