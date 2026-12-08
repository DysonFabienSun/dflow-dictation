# P5 — zh-CN localization pass

Status: review
Base: 1a2798f
Created: 2026-12-08 · Approved: 2026-12-08

> **Executor:** read this whole file and `AGENTS.md` first. The Decisions are settled; don't relitigate them. Work the Steps in order, one commit per step where practical, and tick each box as it lands. Record baseline, results, deviations and follow-ups under Execution notes only. Stop and ask if a step conflicts with the code. Set Status to `review` when every step is done.

## Goal
Make DFlow's Simplified Chinese read like native Chinese UI copy, with one term for each concept across both apps and `README.zh-CN.md`. In both languages, the empty-note placeholder should look like a hint rather than note text.

## Context
- **String storage:** every UI string is a pair in `Locale::text("en", "zh")` (`src/locale.rs`). A few use `match locale { Locale::English => format!(..), Locale::SimplifiedChinese => format!(..) }`. They include `src/main.rs:173`, and `src/tray/settings.rs` uses the same pattern for the dictionary status.
- **Inventory:** the owner reviewed all 265 pairs at Base. They are listed with file:line in `.scratch/2026-12-08-l10n/strings.tsv` (git-ignored, UTF-8). Line numbers below are at Base and point to the `text(` call; the Chinese literal may be one or two lines below.
- **Placeholder:** `src/ui.rs:150` renders `Paragraph::new(locale.text("Type or dictate a note.", "输入或听写便笺")).style(SECONDARY)` when the note is empty and no pane is open. `SECONDARY` is `Style::new().fg(Color::DarkGray)` (`src/ui.rs:16`) and is shared with footers and menu context, so it must not change.
- **App names** are already translated in the UI: `DFlow 听写` (`src/locale.rs:110`) and `DFlow 便笺` (`src/main.rs:243` help text). `README.zh-CN.md` still says "DFlow Dictation" and "DFlow Scratchpad" throughout, and uses 便签 in several places.
- **Dismiss labels:** the startup tip and error notices share one label. `PreviewBadge::Dismiss | PreviewBadge::ErrorDismiss` map to `locale.text("DISMISS", "关闭提示")` (`src/tray/tray.rs:208`).
- **Left as is:** `src/codex.rs:318` "转写服务未返回转写结果" names the service's raw output, so Q6 does not apply (owner).
- **Tests that assert affected Chinese text:** `src/tray/settings.rs:1063` (`"启动提示"`). Others may assert English strings that change, such as `src/tray/tray.rs:2877`. Update any test that asserts a changed string in the same commit.
- **Rules:** the `dfs-localization` skill (`~/.claude/skills/dfs-localization/SKILL.md`, DFDesign `skills/dfs-localization/`) holds the zh-CN style rules this plan applies. Its sources are GB/T 15834, the Microsoft zh-CN style guide, and the sparanoid copywriting guide.

## Decisions
- Q1 Placeholder style: (owner: Q1a). Use a new `PLACEHOLDER` style in `src/ui.rs`. English is `fg(DarkGray)` plus `Modifier::ITALIC`. Chinese is `fg(DarkGray)` without italic, because CJK italic is a synthetic slant, and its text is wrapped in full-width parentheses. `SECONDARY` is unchanged.
- Q2 English placeholder: "Type, or press Ctrl+Space to dictate" (owner: Q2a). It matches the Chinese wording and has no final period.
- Q3 Chinese placeholder: "（输入文字，或按 Ctrl+Space 开始听写）" (owner, 2026-12-08 term review Q1c, parentheses per Q1). It says what to do instead of naming the object.
- Q4 Note: 便笺 everywhere (owner). Fix every 便签 in `README.zh-CN.md`; the source already uses 便笺.
- Q5 App names: the UI keeps DFlow 听写 and DFlow 便笺 (owner). `README.zh-CN.md` uses those names too, and gives the English names once in the introduction for search: "DFlow 听写（DFlow Dictation）" and "DFlow 便笺（DFlow Scratchpad）".
- Q6 Transcript: 转写 for the process (正在转写…), 听写结果 for the copied or saved result (owner).
- Q7 Cleanup (owner wording): the setting is 听写后自动 AI 润色; skip is 跳过润色环节; the in-progress state is 正在润色…; errors name it AI 润色. 整理 and 清理 are not used for cleanup.
- Q8 Push-to-talk: 按住说话 (owner).
- Q9 Dismiss: the startup tip's button reads 知道了 and error notices read 关闭 (owner). English stays DISMISS for both.
- Q10 Agent: 智能体 (owner). 代理 means proxy only.
- Q11 Quotes: “ ”, not 「」 (owner).
- Q12 Ellipsis: a single … (owner). No change is needed; the source has no `...` or `……` in Chinese strings.
- Q13 Sentence-final 。: none on one-sentence strings (labels, buttons, status, hints, single-sentence notices). Keep 。 on every sentence of multi-sentence text (owner).
- Q14 One-off fixes: the owner accepted the list as a block. The exact strings are in S4.
- Q15 Glossary: add `## Localization` to `AGENTS.md` with the zh-CN term list (owner).
- Q16 Parity: English strings change only where listed: Q2, "Proxy enabled." in S4, and nothing else. This is a Chinese pass.

## Constraints
- **No behaviour changes.** Only UI text and the placeholder style change. Command names, slash commands, config keys, file formats and the MCP tool surface are unchanged.
- **Fixed widths:**
  - Footers and status lines must fit at 80 columns, with CJK counted as two cells.
  - Overlay button labels must fit the overlay. Button width now follows the label (`becc43d`).
- **Locale API:** keep `Locale::text`; add no new localization framework.
- **Scope:** don't touch English wording beyond Q16. Don't edit `ref-src/`.

## Steps
- [x] S1 Placeholder (Q1–Q3).
  - In `src/ui.rs`, add `PLACEHOLDER` as described in Q1 and render the placeholder with the locale's text and style.
  - Add a `ui` test that draws an empty note in each locale into a `TestBackend` buffer. Assert the text, that English cells are italic and Chinese cells are not, and that the fg is DarkGray in both.
  - Check: `cargo test --locked --bin dflow ui::`
- [x] S2 AI 润色 (Q7) — Chinese only:
  - `src/app.rs:420` "正在整理… · Esc 跳过整理" → "正在润色… · Esc 跳过润色环节".
  - `src/app.rs:1573` and `src/tray/settings.rs:261` "听写后自动整理" → "听写后自动 AI 润色".
  - `src/cleanup.rs`:
    - :24 → "AI 润色超时"
    - :27 → "已跳过润色环节"
    - :36 → "AI 润色需要 ChatGPT 账号 ID，请运行 codex login"
    - :40 → "AI 润色需要在 PATH 中安装新版 Codex CLI"
    - :169 → "Codex App Server 未能完成 AI 润色，请检查 Codex CLI 和网络连接"
    - :173 → "AI 润色登录失败，请运行 codex login"
    - :177 → "AI 润色已达到 Codex 用量或速率上限"
    - :181 → "GPT-6 Luna 暂无法用于 AI 润色"
  - `src/setup.rs:135` disclosure: "每次整理" → "每次 AI 润色", and "用量取决于转写和词表" → "用量取决于听写结果和词典".
  - `src/tray/tray.rs:207` (SKIP CLEANUP) and `:1721` (tray menu) "跳过整理" → "跳过润色环节".
  - Check: `cargo test --locked` and `rg -n "整理" src` → no matches.
- [x] S3 Transcript, push-to-talk, dismiss, agent (Q6, Q8, Q9, Q10):
  - `src/tray/tray.rs`:
    - :214 and :1711 "复制上次转写结果" → "复制上次听写结果"
    - :296 "正在录音… · 等待转写结果" → "正在录音… · 等待转写"
    - :1612 → "无法复制部分听写结果，可在历史记录和托盘菜单中找到"
    - :1647 "已复制转写结果" → "已复制听写结果"
    - :1651 "无法复制转写结果" → "无法复制听写结果"
    - :1664 → "部分听写结果已复制并保存到历史记录"
    - :215 HOLD TO ABORT "长按取消听写" → "继续按住以取消"
  - Split `src/tray/tray.rs:208`: `Self::Dismiss` → `locale.text("DISMISS", "知道了")` and `Self::ErrorDismiss` → `locale.text("DISMISS", "关闭")`.
  - `src/app.rs:401` "● 正在录音 · 松开后继续录音 · 按住可持续听写" → "● 正在录音 · 松开后继续录音 · 继续按住切换为按住说话".
  - `src/ui.rs:58` "Ctrl+Space 听写 · 按住可持续听写" → "Ctrl+Space 听写 · 长按切换为按住说话".
  - `src/main.rs:173` "无法启用本地代理访问：{error}" → "无法启用本地智能体访问：{error}".
  - Check: `cargo test --locked`.
- [x] S4 One-off fixes (Q14):
  - `src/app.rs`:
    - :1561, :1606 and :1622 "关闭听写设置" → "完成" (all three rows)
    - :384 and `src/tray/tray.rs:280` "麦克风音量较低" / "麦克风输入音量较低" → "麦克风音量过低"
    - :1877 "当前输入设备" → "当前使用"
    - :1881 "所选麦克风不可用，请选择输入设备" → "所选麦克风不可用，请选择麦克风"
    - :1988 "查看麦克风、登录、代理和界面设置" → "麦克风、登录、代理、界面语言和听写设置"
    - English :1423 "Proxy enabled for Codex." → "Proxy enabled."
  - `src/tray/settings.rs`:
    - :252 "启动提示" → "启动时显示提示", and update the assertion at `:1063`
    - :451 "所选麦克风不可用" → "所选麦克风（不可用）"
  - `src/locale.rs:31` "跟随系统语言设置" → "跟随系统".
  - `src/dictionary.rs:96` "请输入占 1–{} 个 UTF-16 单元的词或短语" → "请输入 1–{} 个字符的词或短语".
  - Check: `cargo test --locked` and `rg -n "关闭听写设置" src` → no matches.
- [x] S5 Punctuation (Q11, Q13):
  - `src/setup.rs:22`: replace 「测试听写」 with “测试听写”.
  - Drop the final 。 from these one-sentence strings:
    - `src/setup.rs`: :76, :80, :88, :94, :106, :108, :126, :142, :149
    - `src/tray/settings.rs:322`
    - `src/tray/tray.rs:1448` "无法重启 DFlow。"
  - Keep 。 in the multi-sentence strings at `src/setup.rs:15`, `:22` and `:135`.
  - Check: `cargo test --locked`. An awk pass over a fresh inventory shows 。-final Chinese strings only at those three lines.
- [x] S6 `README.zh-CN.md`:
  - Apply Q4–Q11: 便签 → 便笺; app names per Q5; 自动整理/正在整理/跳过整理/每次整理 → the Q7 wording; 词表 → 词典; and the heading "ChatGPT 语音词典和自动 AI 润色".
  - Where the copied result is meant, 转写结果 → 听写结果: lines 9 and 15. Leave "转写结果会实时显示" (line 37, live text) and "原始转写" (line 82) as they are. Where a UI name is quoted, use the new label: **知道了** (line 42) and **复制上次听写结果**.
  - 命令栏 → 命令列表 (line 54).
  - Keep "适合整理长段文字" (line 16); it means organizing text, not cleanup.
  - Check: `rg -n "便签|命令栏|关闭提示|词表|自动整理|跳过整理|正在整理|每次整理|DFlow Dictation|DFlow Scratchpad" README.zh-CN.md`. Only the two Q5 intro mentions of the English names remain.
- [x] S7 `AGENTS.md` `## Localization` (Q15), at most about 15 lines:
  - Follow the `dfs-localization` skill.
  - Glossary: 便笺, DFlow 听写 / DFlow 便笺, 转写 vs 听写结果, AI 润色 / 跳过润色环节, 按住说话, 知道了 / 关闭, 智能体 vs 代理, 麦克风, 跟随系统, 个字符.
  - Style overrides: “ ”, single …, no 。 on one-line strings, and the placeholder style from Q1.
  - Check: `git diff --stat` shows only `AGENTS.md`.

## Acceptance checks
- [x] `cargo fmt --check` → clean.
- [x] `cargo test --locked` → all pass, including the new placeholder test.
- [x] `cargo clippy --locked --all-targets` → no warnings.
- [x] `rg -n "整理|「|」|UTF-16 单元|关闭提示|按住可持续|跟随系统语言设置|本地代理|输入或听写便笺" src` → no matches.
- [x] A fresh inventory (the script in `.scratch/2026-12-08-l10n/`, or rerun its regex) has 。-final Chinese strings only at `src/setup.rs:15`, `:22` and `:135`.
- [x] `cargo build --release --locked --bins`; copy both executables to the playtest folder per AGENTS.md "Playtest Builds".
- [ ] The owner checks by hand (the executor does not automate keystrokes or windows):
  - The empty scratchpad in Windows Terminal 80 × 24, English and `language = "zh-CN"`, shows the Q1–Q3 placeholder: grey italic in English, grey upright in （ ） in Chinese.
  - The Chinese overlay shows 知道了 on the startup tip, 关闭 on an error notice, and 跳过润色环节 / 复制上次听写结果 on its buttons, and each label fits its button.

## Out of scope
- **Pill text:** fonts for the overlay pill's main text. The button font changed in `becc43d`.
- **English copy edits** beyond Q16.
- **Other locales,** and moving strings out of `Locale::text`.
- **Visual design:** the DFS design pass on the overlay is a later plan.

## Execution notes
<!-- Executor only. -->

- **Baseline (2026-12-08, `28d482c`, clean main):** `cargo fmt --check` passed. `cargo test --locked` passed 73 tests, failed 1, and left 1 ignored. The isolated rerun of `tray::tests::preview_shortcut_centres_labels_and_accepts_clicks` reproduced the failure at `src/tray/tray.rs:2789`. The Stop button rect was (385, 73, 560, 96) and the Transcribing rect was (457, 73, 560, 96).
- **Baseline deviation:** The coordinator approved a separate test-only fix before S1. `6fb4379` replaces the stale equal-rectangle assertion with checks for label fit, shared top and right edges, and equal height. The isolated tray test passed after the fix.
- **S1:** `cargo test --locked --bin dflow ui::` passed all four UI tests, including the new bilingual placeholder test at 80 × 24.
- **S2:** `cargo test --locked` passed (75 passed, 1 ignored fixture). `rg -n "整理" src` returned no matches.
- **S3:** `cargo test --locked` passed (75 passed, 1 ignored fixture).
- **S4:** `cargo test --locked` passed (75 passed, 1 ignored fixture). `rg -n "关闭听写设置" src` returned no matches.
- **S5:** `cargo test --locked` passed (75 passed, 1 ignored fixture). The regenerated inventory found sentence-final 。 only at `src/setup.rs:15`, `:22` and `:135`.
- **S6:** The README `rg` check found only the two introductory English app names. The live-text wording, original transcript references, and 整理长段文字 were retained.
- **S7 deviation:** The coordinator approved keeping `AGENTS.md` local. The file is untracked and explicitly ignored by `.gitignore:5`, so the planned `git diff --stat` check does not apply. Compared the current file with the original and verified that the only change is the new Localization section.

**Step commits (S1–S7)** — `575dc18`, `224e16c`, `47563b1`, `c61dfa4`, `b88d184`, `a067b90`, `e6b0d16`.

**Acceptance results**

- `cargo fmt --check` passed. `cargo test --locked` passed all 75 active tests, including the placeholder test. The pre-existing fake app server fixture remains ignored. `cargo clippy --locked --all-targets` completed without warnings.
- The source `rg` check returned no matches. The regenerated inventory found Chinese strings ending in 。 only at `src/setup.rs:15`, `:22` and `:135`. A direct source search for 。 before a closing quote found the same three strings. Evidence is in `.scratch/2026-12-08-l10n/inventory.py` and `.scratch/2026-12-08-l10n/strings-final.tsv`.
- The changed footer and status samples fit within 78 content cells in an 80-column terminal. The widest was 54 cells.
- `cargo build --release --locked --bins` passed. Replaced both executables in `D:\2. Library\.SYS\DFlow` and verified that each copy matched its release build by SHA-256. The existing playtest tray process had no main window and was terminated under the playtest instructions before copying.
- **Owner checks pending:** Verify the English and Chinese placeholders in Windows Terminal at 80 × 24. Verify that 知道了, 关闭, 跳过润色环节 and 复制上次听写结果 appear in their respective overlay states and fit their buttons.

**Summary** — The bilingual placeholder, Chinese UI copy and Chinese README are ready for review. The glossary is present in the local `AGENTS.md`. The baseline tray test fix and local glossary verification are recorded above.

## Review
<!-- Reviewer only. -->

### R1 — 2026-12-08
Verdict: pass (owner's manual checks pending)
Reviewed: 28d482c..45db530
Checks run:
- `git status` → clean. `git diff 28d482c..HEAD --stat` → 12 files, all in scope (src, README.zh-CN.md, plans).
- Read the full diff of `src/` and `README.zh-CN.md`. Every S1–S6 string matches the plan's wording, including all three "完成" rows (S4) and the split 知道了 / 关闭 labels (S3). `src/codex.rs:318` is unchanged, as decided.
- `cargo fmt --check` → clean.
- `cargo clippy --locked --all-targets` → no warnings.
- `cargo test --locked` → 75 passed, 1 ignored (the existing fake app server fixture), 0 failed.
- `rg -n "整理|「|」|UTF-16 单元|关闭提示|按住可持续|跟随系统语言设置|本地代理|输入或听写便笺|关闭听写设置" src` → no matches.
- `rg -n "便签|命令栏|关闭提示|词表|自动整理|跳过整理|正在整理|每次整理|DFlow Dictation|DFlow Scratchpad" README.zh-CN.md` → only line 9, the two Q5 introduction mentions.
- `rg -n '[\p{Han}]。"' src` plus reading `setup.rs:17` and `:24` → strings ending in 。 appear only in the three multi-sentence strings (`setup.rs:15`, `:22`, `:135`).
- `AGENTS.md` (local, git-ignored) → `## Localization` is 11 lines and covers the S7 glossary and style overrides.
- `cargo build --release --locked --bins` → up to date. SHA-256 of `target/release/dflow.exe` and `dflow-dictation.exe` match the playtest copies.
- Not run by the reviewer: the owner's manual checks (placeholder at 80 × 24 in both languages, overlay labels and fit).
Findings:
- **R1-A** [note] `6fb4379` replaced the stale equal-rectangle tray test with checks for label fit, shared top and right edges, and equal height. This is a fair test of the `becc43d` behaviour, not a weaker one. It was approved as a baseline deviation.
- **R1-B** [note] The plan's S7 check (`git diff --stat` shows only `AGENTS.md`) could not work because `AGENTS.md` is git-ignored here. Future plans that edit `AGENTS.md` in this repo should check the file's contents instead.
- **R1-C** [note] `src/dictionary.rs:101` "1–{} 个字符" counts UTF-16 units, so emoji and CJK Extension B characters count as two. Accepted as wording in Q14.
