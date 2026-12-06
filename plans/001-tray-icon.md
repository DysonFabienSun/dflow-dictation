# P1 — Separate tray icon for DFlow Dictation
<!-- File plans/001-tray-icon.md; ID P1. IDs: DFDesign standards/ids.md. -->

Status: ready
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
- [ ] S1 Embed the tray icon: copy `D:/1. Workflow/2. Resources (for Projects)/DFS/DFDesign/art/icon-themes/dflow-dictation/final/dflow-dictation-tray.ico` to `assets/dflow-dictation-tray.ico`; add `2 ICON "assets/dflow-dictation-tray.ico"` on the line after resource 1 in `assets/tray.rc`; add `println!("cargo:rerun-if-changed=assets/dflow-dictation-tray.ico");` to `build.rs`. — check: `cargo build --release --bin dflow-dictation` succeeds, and the ExtractIconEx check in Acceptance reports `2`.
- [ ] S2 Load it in the tray: in `src/tray/tray.rs` `run()`, add `let tray_resource = 2usize as *const u16;` and load `tray_icon` from it. If that handle is null, load `SmallIcon::load(icon_resource)`, and if that is null too, fall back to `icon`. Keep the `SmallIcon` value alive for the app's lifetime, as today. Leave `WNDCLASSW.hIcon` on resource 1. — check: `cargo build --release --bin dflow-dictation`; `cargo test` passes; running the exe shows the new icon in the tray.
- [ ] S3 Document: in AGENTS.md "Releases", after the `assets/dflow.ico` bullet, add: "Embed `assets/dflow-dictation-tray.ico` as resource 2 of `assets/tray.rc`; only the notification-area icon loads it. Its source is the DFS art library `icon-themes/dflow-dictation/final/`; replace it from there, never edit it here." — check: `git diff AGENTS.md` shows only that bullet.

## Acceptance checks
- [ ] `cargo build --release --bin dflow-dictation` → succeeds with no new warnings.
- [ ] `cargo test` → passes (same count as baseline).
- [ ] In PowerShell 7 from the repo root: `Add-Type -Namespace W -Name S -MemberDefinition '[DllImport("shell32.dll", CharSet=CharSet.Unicode)] public static extern uint ExtractIconEx(string f, int i, System.IntPtr[] l, System.IntPtr[] s, uint n);'; [W.S]::ExtractIconEx((Resolve-Path target\release\dflow-dictation.exe).Path, -1, $null, $null, 0)` → `2`.
- [ ] Tray, 100% display scale, dark taskbar (the owner's setup): after launching `target\release\dflow-dictation.exe`, the notification-area icon matches `D:/1. Workflow/2. Resources (for Projects)/DFS/DFDesign/art/icon-themes/dflow-dictation/final/dflow-dictation-tray-16.png` (dark-red square, coral ticks top-left and bottom-right, white mic, white lines). Capture under `.scratch/2026-12-06-001/tray.png`.
- [ ] Explorer shows `target\release\dflow-dictation.exe` with the unchanged app icon (mascot badge), not the tray icon.
- [ ] Restarting Explorer (`Stop-Process -Name explorer`; it restarts) brings the tray icon back as the new icon (`TaskbarCreated` path).
- [ ] Playtest: following AGENTS.md "Playtest Builds", close running `dflow-dictation.exe` from `D:\2. Library\.SYS\DFlow`, copy `target\release\dflow-dictation.exe` there, and relaunch it.

## Out of scope
- Reloading the tray icon on DPI change (F1).
- A different tray icon while recording or transcribing.
- Changing the app icon or the `dflow` scratchpad icon.
- Release, tag or changelog.

## Execution notes

## Review
