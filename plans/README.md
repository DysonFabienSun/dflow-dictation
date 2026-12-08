# Plans

Status board for this repository. One plan is `in progress` at a time. Statuses: draft, ready, in progress, review, done, dropped. Standard: DFDesign `standards/plans.md`; IDs `standards/ids.md` (P7 = plan 007, F3 = idea 3).

| ID | Plan | Status | Updated | Note |
|---|---|---|---|---|
| P1 | [Separate tray icon for DFlow Dictation](001-tray-icon.md) | done | 2026-12-06 | Design: art library dflow-dictation D1–D5 |
| P2 | [Long, robust dictation](002-long-dictation.md) | dropped | 2026-12-06 | Retracted: superseded by a streaming-dictation redesign (see .scratch/2026-12-06-dictation-re) |
| P3 | [Streaming dictation](003-streaming-dictation.md) | done | 2026-12-06 | WebSocket streaming, segments, /transcribe recovery, tray history |
| P4 | [UI findings: feedback, wording and dialog fixes](004-ui-findings.md) | done | 2026-12-08 | Accepted; R1-A waived. Overlay button fit in becc43d |
| P5 | [zh-CN localization pass](005-zh-localization.md) | in progress | 2026-12-08 | Owner term review 2026-12-08; placeholder Q1a/Q2a |

## Ideas
<!-- One line each, numbered F1, F2, … and never renumbered. When promoted, mark it "→ P<N>". -->
- F1 Reload the tray icon when the taskbar's DPI changes (WM_DPICHANGED / display-scale change), so it stays sharp after moving between monitors or changing scale.
- F2 Faster, stronger cleanup: keep one `codex app-server` warm per process instead of starting one per cleanup, and consider the Codex desktop cleanup prompt (removes filler words, applies self-corrections; see `.scratch/2026-12-06-dictation-re/findings.md`).
- F3 Merge adjacent failed stream segments (up to 285 s) before `/transcribe` recovery, so a long outage costs one request with full context instead of one per reconnect attempt (P3 R1-E).
- F4 Rename `Transcriber::transcribe_with_retry` (`codex.rs`) to something like `transcribe_classified`; it only classifies errors and the retry loop is in `audio.rs` (P3 R1-F).
