# P1 — Separate tray icon for DFlow Dictation
<!-- File plans/001-tray-icon.md; ID P1. IDs: DFDesign standards/ids.md. -->

Status: done
Base: 9769223
Created: 2026-12-06 · Approved: 2026-12-06

> **Executor:** read this whole file and `AGENTS.md` first. The Decisions are settled; don't relitigate them. Work the Steps in order, one commit per step where practical, and tick each box as it lands. Record baseline, results, deviations and follow-ups under Execution notes only. Stop and ask if a step conflicts with the code. Set Status to `review` when every step is done.

## Goal
The DFlow Dictation icon in the Windows notification area (tray) becomes easy to spot: a solid dark-red square with coral corner ticks, a white mic and text lines. Everywhere else (exe in Explorer, Start menu shortcut, window class icon) keeps the current app icon.

## Context
- Design settled in the DFS art library, passes D1–D5: `D:/1. Workflow/2. Resources (for Projects)/DFS/DFDesign/art/icon-themes/dflow-dictation/` (`README.md`, `FEEDBACK.md`). Final ICO: `.../dflow-dictation/final/dflow-dictation-tray.ico`, frames 16, 20, 24, 32, 48, 256, checked with DFDesign `design/generate/check-icons.py`. Rebuilt by `.../passes/05-tray-red/src/build-tray.py <outDir>`.
- `assets/tray.rc:3` embeds the app icon as resource `1 ICON "assets/dflow-dictation.ico"`; the same file holds dialogs 100–102.
- `build.rs` compiles `assets/tray.rc` for the `dflow-dictation` binary and lists `rerun-if-changed` for `assets/tray.rc` and `assets/dflow-dictation.ico`.
- `src/tray/tray.rs`:
  - `SmallIcon` (lines 371–401) loads an icon resource at the taskbar's DPI (`GetDpiForWindow(Shell_TrayWnd)`, `SM_CXSMICON`) with `LoadImageW`, and destroys it on drop.
  - `run()` (line 407): `icon_resource = 1` (line 422); `icon = LoadIconW(instance(), icon_resource)` for `WNDCLASSW.hIcon` (line 429); `tray_icon = SmallIcon::load(icon_resource)` (line 424) feeds `NOTIFYICONDATAW.hIcon` (lines 487–491), falling back to `icon` when the load returns null.
  - The tray icon is loaded once; nothing reloads it on DPI or taskbar change (`TaskbarCreated` re-adds the same handle).
- Pattern: DFDesign `standards/patterns.md` row "Multi-size app icon embedded in a Rust exe" is this repo's own `build.rs`; follow it.

## Decisions
- Q1 Scope: only the tray (`NOTIFYICONDATAW.hIcon`) uses the new icon. Exe icon, window class icon, dialogs and the `dflow` scratchpad are unchanged (owner, D0). The tray icon is the only place the old icon read poorly.
- Q2 Resource: new ICO copied to `assets/dflow-dictation-tray.ico`, embedded as resource ID `2` in `assets/tray.rc`. Resource 1 stays first, so Windows keeps using it as the exe icon. (planner)
- Q3 Fallback: if resource 2 fails to load, use the small app icon from resource 1 as today, then the class icon. Startup must never fail because of the tray icon. (planner)
- Q4 Source: the ICO is copied from the art library final as-is. Do not regenerate or edit it in this repo; record its source in AGENTS.md. (planner, follows AGENTS.md "Releases" icon rule)
- Q5 DPI: keep the current load-once behaviour at the taskbar's DPI. Reloading on DPI change is out of scope (F1). (planner)

## Constraints
- `dflow.exe` and the `dflow-dictation.exe` file icon must stay the current app icons (resource 1 of each `.rc`).
- No change to tray menus, tooltips, hotkeys, settings or the pill window.
- Keep `assets/dflow-dictation.ico` and its SVGs untouched.

## Steps
- [x] S1 Embed the tray icon: copy `D:/1. Workflow/2. Resources (for Projects)/DFS/DFDesign/art/icon-themes/dflow-dictation/final/dflow-dictation-tray.ico` to `assets/dflow-dictation-tray.ico`; add `2 ICON "assets/dflow-dictation-tray.ico"` on the line after resource 1 in `assets/tray.rc`; add `println!("cargo:rerun-if-changed=assets/dflow-dictation-tray.ico");` to `build.rs`. — check: `cargo build --release --bin dflow-dictation` succeeds, and the ExtractIconEx check in Acceptance reports `2`.
- [x] S2 Load it in the tray: in `src/tray/tray.rs` `run()`, add `let tray_resource = 2usize as *const u16;` and load `tray_icon` from it. If that handle is null, load `SmallIcon::load(icon_resource)`, and if that is null too, fall back to `icon`. Keep the `SmallIcon` value alive for the app's lifetime, as today. Leave `WNDCLASSW.hIcon` on resource 1. — check: `cargo build --release --bin dflow-dictation`; `cargo test` passes; running the exe shows the new icon in the tray.
- [x] S3 Document: in AGENTS.md "Releases", after the `assets/dflow.ico` bullet, add: "Embed `assets/dflow-dictation-tray.ico` as resource 2 of `assets/tray.rc`; only the notification-area icon loads it. Its source is the DFS art library `icon-themes/dflow-dictation/final/`; replace it from there, never edit it here." — check: `git diff AGENTS.md` shows only that bullet.

## Acceptance checks
- [x] `cargo build --release --bin dflow-dictation` → succeeds with no new warnings.
- [x] `cargo test` → passes (same count as baseline).
- [x] In PowerShell 7 from the repo root: `Add-Type -Namespace W -Name S -MemberDefinition '[DllImport("shell32.dll", CharSet=CharSet.Unicode)] public static extern uint ExtractIconEx(string f, int i, System.IntPtr[] l, System.IntPtr[] s, uint n);'; [W.S]::ExtractIconEx((Resolve-Path target\release\dflow-dictation.exe).Path, -1, $null, $null, 0)` → `2`.
- [x] Tray, 100% display scale, dark taskbar (the owner's setup): after launching `target\release\dflow-dictation.exe`, the notification-area icon matches `D:/1. Workflow/2. Resources (for Projects)/DFS/DFDesign/art/icon-themes/dflow-dictation/final/dflow-dictation-tray-16.png` (dark-red square, coral ticks top-left and bottom-right, white mic, white lines). Capture under `.scratch/2026-12-06-001/tray.png`.
- [x] Explorer shows `target\release\dflow-dictation.exe` with the unchanged app icon (mascot badge), not the tray icon.
- [x] Restarting Explorer (`Stop-Process -Name explorer`; it restarts) brings the tray icon back as the new icon (`TaskbarCreated` path).
- [x] Playtest: following AGENTS.md "Playtest Builds", close running `dflow-dictation.exe` from `D:\2. Library\.SYS\DFlow`, copy `target\release\dflow-dictation.exe` there, and relaunch it.

## Out of scope
- Reloading the tray icon on DPI change (F1).
- A different tray icon while recording or transcribing.
- Changing the app icon or the `dflow` scratchpad icon.
- Release, tag or changelog.

## Execution notes

Baseline: `1b896aa`, 2026-12-06. The diff from Base contains only the plan and index. Working tree clean. `cargo build --release --bin dflow-dictation` succeeded without warnings. `cargo test` passed (61 passed, 1 ignored). `ExtractIconEx` returned `1`.

- S1: `2813001`. Release build succeeded and `ExtractIconEx` returned `2`. Copied ICO SHA-256 matches the art-library final.

- S2: `e739352`. Release build succeeded, `cargo test` passed (61 passed, 1 ignored), and the release exe showed the new icon in the dark notification-area overflow at 96 DPI.

- S3: Added the single requested bullet to the local AGENTS.md. `git diff -- AGENTS.md` is empty because `.gitignore` explicitly ignores this untracked file. Verified the one-bullet edit locally and kept the repository's existing tracking rule.
- Final `cargo build --release --bin dflow-dictation` succeeded without warnings. `cargo test` passed with the baseline count of 61 passed and 1 ignored. `cargo fmt --check` passed. PowerShell 7 `ExtractIconEx` returned `2`.
- At 96 DPI with the dark taskbar, the icon in the notification-area overflow matched the art-library 16 px frame.
- Explorer visibly showed the mascot badge for the release executable. The file icons rendered by `SHGetFileInfo` for the baseline and release builds were byte-identical after PNG encoding.
- Restarted the Explorer process that owned the taskbar (PID 12900 to 21372). The same Dictation process (PID 33436) re-registered its new icon and showed it in the overflow again.
- Closed the prior playtest instance before starting the release executable (single-instance mutex). Closed the release instance after verification, copied the matching executable to `D:\2. Library\.SYS\DFlow\dflow-dictation.exe`, and verified it relaunched and registered its tray icon (PID 19524).

Evidence is under `.scratch/2026-12-06-001/` in `tray.png`, `tray-after-explorer-restart.png`, `explorer.png`, `explorer-icon.png`, `explorer-icon-baseline.png`, `release-build.log` and `cargo-test.log`.

Summary: Resource 2 contains the approved tray artwork and resource 1 supplies the executable and window class icons. The tray retains the small app icon and class icon fallbacks. All acceptance checks passed. The source note lives in the ignored local AGENTS.md.

## Review

### R1 — 2026-12-06
Verdict: pass
Reviewed: 9769223..d6f7e14
Checks run:
- `git status --short` → clean; `git log 9769223..HEAD` → 1b896aa (plan), 2813001 (S1), e739352 (S2), d6f7e14 (notes).
- `git diff 9769223..HEAD -- src assets/tray.rc build.rs` → only `2 ICON "assets/dflow-dictation-tray.ico"`, one `rerun-if-changed` line, and `run()` loading resource 2 with fallback to `SmallIcon::load(1)`, then to the class icon. `WNDCLASSW.hIcon` is still resource 1. Matches Q1–Q3 and Q5.
- `Get-FileHash assets\dflow-dictation-tray.ico` vs the art-library final → identical (Q4).
- `cargo build --release --bin dflow-dictation` → finished, no warnings.
- `cargo test` → 61 passed, 1 ignored (30+24+7), same as the baseline.
- `ExtractIconEx(target\release\dflow-dictation.exe, -1)` → 2.
- Playtest `D:\2. Library\.SYS\DFlow\dflow-dictation.exe` hash = `target\release\dflow-dictation.exe` hash; running as PID 19524 from the playtest folder.
- Executor captures `.scratch/2026-12-06-001/tray.png` and `tray-after-explorer-restart.png`, matched against `final/dflow-dictation-tray-16.png` by exhaustive 16×16 search → mean absolute difference 0.05 per channel (pixel-identical apart from rounding), both before and after the Explorer restart. `explorer-icon.png` shows the unchanged mascot badge.
- Not re-run: restarting Explorer, which would disrupt the owner's session. Judged from the executor's before/after captures above.
Findings:
- **R1-A** [note] S3: `AGENTS.md` is git-ignored (`.gitignore:5 /AGENTS.md`), so the tray-icon source note exists only in the local copy, and S3's `git diff AGENTS.md` check could not apply (planner miss, not an executor fault). Whether AGENTS.md should be tracked is the owner's call.
- **R1-B** [note] Suggest a DFDesign `standards/patterns.md` row: "Separate notification-area icon (Rust/Win32)" → dflow `assets/tray.rc` (resource 2), `src/tray/tray.rs` `run()` / `SmallIcon`; note "exe and window icon stay resource 1; tray falls back to them".

Owner, 2026-12-06: accepted. R1-A: keep AGENTS.md untracked (no change). R1-B: adopted, row added to DFDesign standards/patterns.md.
