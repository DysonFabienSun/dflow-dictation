# DFlow

**English** · [简体中文](README.zh-CN.md) · [Changelog](https://github.com/DysonFabienSun/dflow-dictation/releases)

**DFlow is a Windows tray app that uses your existing ChatGPT subscription to dictate into other apps.** Its optional companion, DFlow Notes, gives you a keyboard-first terminal editor for longer drafts.

<table><tr>
<td align="center" valign="top" width="392"><img src="assets/dflow.svg" alt="DFlow icon" width="64"><br><b>DFlow</b><br><sub>Tray app · dictate into any app</sub></td>
<td align="center" valign="top" width="392"><img src="assets/dflow-notes.svg" alt="DFlow Notes icon" width="64"><br><b>DFlow Notes</b><br><sub>Terminal note · dictate and edit drafts</sub></td>
</tr></table>

## See it in action

### DFlow (`dflow.exe`)

<img src="docs/media/dflow-demo-en.gif" alt="DFlow: press Ctrl+Shift+/, speak, and the transcript is copied" width="680">

Press `Ctrl+Shift+/`, speak, and press it again. The transcript goes to the clipboard, ready to paste.

### DFlow Notes (`dflow-notes.exe`)

<img src="docs/media/dflow-notes-demo-en.gif" alt="DFlow Notes: dictate with Ctrl+Space, keep typing, copy with Ctrl+C" width="680">

Press `Ctrl+Space` to dictate into the note, keep typing, and press `Ctrl+C` to copy it all.

## Before you start

DFlow is an unofficial project with no affiliation with or endorsement from OpenAI. Dictation and Voice Dictionary use private ChatGPT endpoints through your Codex sign-in. These endpoints may change or stop working at any time. DFlow sends dictation audio to OpenAI at `chatgpt.com`. Use DFlow at your discretion under the terms of your ChatGPT account.

## Highlights

- Use your existing ChatGPT Plus or Pro subscription without an API key or an extra dictation fee.
- Dictate into any app via the tray hotkey and clipboard, or write longer drafts in the keyboard-first terminal editor in DFlow Notes.
- See words as you speak. DFlow keeps recording through network drops and keeps the audio in memory for recovery.
- Use the app in English or Simplified Chinese and configure a built-in HTTP or SOCKS5 proxy for dictation.
- Filter English hesitations locally in the tray app, manage your ChatGPT Voice Dictionary, and let local agents such as Codex CLI write into the note through MCP.

## Install or upgrade on Windows

### Requirements

Windows 11 is supported. Windows 10 with Windows Terminal installed should work and is untested. Open DFlow Notes from any shell in Windows Terminal, including PowerShell (`pwsh`), Windows PowerShell, or Command Prompt. You can also double-click `dflow-notes.exe` if Windows Terminal is your default terminal app. DFlow runs in the notification area and needs no terminal.

### Download and setup

Download either or both executables under **Assets** and save them to a writable folder. Choose **DFlow** (`dflow.exe`) to dictate to the clipboard or **DFlow Notes** (`dflow-notes.exe`) to dictate into a saved note. [GitHub Releases](https://github.com/DysonFabienSun/dflow-dictation/releases)

The executables are unsigned, so Windows SmartScreen may show “Windows protected your PC.” Compare the file’s SHA-256 hash with the digest on the release page before choosing **More info → Run anyway**.

Open DFlow’s **Settings** to see the installed version at the bottom left. Select **Check for updates** beside it. DFlow uses the proxy shown in Settings if it’s enabled. When a newer version is available, **Get DFlow** opens its GitHub release page. Download the executable files you use, exit the apps, and replace the files in the same folder.

DFlow checks GitHub for the latest release once a day using your saved proxy settings. If a newer version is available, the welcome bar or the bar shown after copying a transcript can display a release link. Click it to open the release page and hide the notice for that version. Clear **Check for updates automatically** in **Settings → General** and save to turn off daily checks and the notice.

For cloud dictation, install Codex CLI, run `codex login` with your ChatGPT account, and allow Windows microphone access. DFlow uses the existing file-backed Codex sign-in. [OpenAI's Codex sign-in guide](https://learn.chatgpt.com/docs/auth)

Close both apps before upgrading. From 1.x: delete the old `dflow.exe` and `dflow-dictation.exe`, then save the new `dflow.exe` (DFlow) and `dflow-notes.exe` (DFlow Notes) in the same folder. Keep `config`, `cache` and `history`. Re-register MCP clients with `dflow-notes.exe`. Start with Windows carries over.

## Quick start

On the first interactive launch, including an upgrade from a version without consent settings, choose **Enable cloud dictation** or **Continue without dictation**. DFlow uses your existing Codex sign-in to stream microphone audio to OpenAI at `chatgpt.com` while you dictate. The service may keep session audio. You can edit locally in DFlow Notes after declining.

In the tray app's **Settings** or **Dictation setup** in DFlow Notes, check the sign-in, select a microphone, and configure a proxy if needed. The proxy starts disabled. Select **Test dictation** and speak to see the transcript in setup. You can skip the test. Its transcript stays out of the note and clipboard.

Before enabling dictation, use **Check ChatGPT availability** to check the connection to `chatgpt.com` and whether DFlow can find Codex CLI. **Check proxy** tests the entered address even when the proxy is off. Use **Test dictation** after enabling to verify account access.

If the connection drops during dictation, DFlow keeps recording. Text updates resume after reconnection, and DFlow transcribes the audio that still needs recovery when you stop. If a dictation ends early anyway, you can restore it and keep talking.

### DFlow (`dflow.exe`)

1. Launch `dflow.exe`. With dictation enabled, the tray app shows a seven-second shortcut guide. Select **Dismiss** to close it early, or turn off **Show startup tip** in **Settings**. Use the tray icon to open **Settings** or choose **Copy last transcript**.
2. Press **Ctrl+Shift+/** to start dictation. The default shortcut uses the slash/question-mark key on a US keyboard. The live preview appears as soon as words are ready and grows to fit up to three lines. The time beside **Listening** shows how long you’ve been recording. The red light is bright only while DFlow records.
3. Tap the shortcut again within 1.25 seconds, before DFlow recognizes speech, to discard the recording. Once DFlow recognizes speech or 1.25 seconds have elapsed, the preview button switches from **Cancel** to **Stop & copy**, and tapping the shortcut stops and copies the full transcript when it’s ready. After you stop, the preview shows **Transcribing…** while the transcript finishes. If DFlow receives no new or revised text for 5 seconds while transcribing, hold the shortcut or the **Hold to cancel** button for 750 ms to give up on it. DFlow saves any preview text to history without changing the clipboard. Click **Dismiss ×** to close the **Copied** preview immediately. To discard an active recording, hold the shortcut or the button at the bottom right of the preview for 750 ms. After 200 ms, **Hold to abort** appears and the timer, light, and progress dots turn orange.

Paste the transcript into any app with **Ctrl+V**. To start another recording while **Copied** is visible, press the dictation shortcut. Click **Copy last** in the preview or choose **Copy last transcript** in the tray menu to copy the most recently completed transcript, including while another recording is in progress. In **Settings**, click the shortcut button and press a new combination to change it, or press **Esc** to keep the current one. You can also enable **Start with Windows** there. To keep the preview calm, enable **Reduce motion**. The voice dots then rise and fall together, and the flying dots, the glow, the blinking colon and the sweeping animation turn off.

DFlow saves completed transcripts as Markdown files in `history/` beside `config/`. If dictation fails after producing some text, DFlow copies and saves that partial transcript. Cancelling a recording saves any text already shown in the preview to history.

If a dictation ends before it’s complete, start another within an hour and click **Restore previous** in the preview. Its text goes in front of what you say next. When you stop, DFlow transcribes its missing audio and copies everything as one transcript. To retry without adding anything, restore it and stop. This also works after you give up on a slow transcription. DFlow keeps the audio in memory only, so exiting or restarting discards it.

You can dictate with **Settings** open, or open it from the tray while recording or transcribing. Return to the same window from the Windows taskbar, with **Alt+Tab**, or by choosing **Settings** again. Switching away or minimizing the window keeps your unsaved edits.

Each recording uses the dictation settings already saved when you start it. Changes you save while recording or transcribing apply to the next recording. Use the original shortcut to stop the current one. **Cancel** in Settings closes the window without stopping dictation. To cancel the recording, choose **Cancel recording** from the tray menu. The preview and shortcut keep working while the menu is open.

Until transcription finishes, you can’t change the shortcut or cloud dictation permission, test dictation, open the Voice Dictionary, or choose **Move preview** or **Restart now**. If you’re entering a new shortcut or testing the microphone, finish or cancel that action before starting a recording.

Drag the preview to move it, or choose **Move preview** from the tray menu to place it using a sample with a **Reset position** button that restores the default.

Look for the dark-red microphone icon in the Windows notification area. If the preview stops appearing, right-click the icon and choose **Restart DFlow**. Both **Restart DFlow** and **Exit** discard any recording in progress and unsaved changes in Settings.

### DFlow Notes (`dflow-notes.exe`)

Run `.\dflow-notes.exe` from any shell in Windows Terminal, or double-click it when Windows Terminal is the default terminal app. It works like Notepad and saves your note as you edit. Tap **Ctrl+Space** to start or stop dictation. After you stop, the footer shows **Transcribing…** while the transcript finishes.

Drag to select text. Scroll with the wheel or drag to the top or bottom edge to extend a selection. `/copy` copies the whole note. **Ctrl+C** copies the selection, or the whole note if there’s no selection.

Press **Esc** or **Ctrl+/** to open commands. **Ctrl+A** saves a Markdown snapshot and selects all. `/clear` saves a snapshot before clearing the note. `/history` opens the timestamped snapshots in File Explorer. After an interrupted dictation, `/restore` continues it in place.

DFlow Notes underlines the latest dictation, paste, or text supplied by an agent. The first **/** you type while a new underline is active opens commands like **Ctrl+/**. Use `/lower` (short for `/lowercase`) on that text or select text yourself to lower it instead. Selecting text or changing the note clears the previous underline. Words with consecutive uppercase letters, such as NASA and OpenAI, keep their original case.

## Settings

Keep both executables in one folder to share consent, microphone, Codex auth, and proxy settings. DFlow creates `config/dflow.toml` beside the executable when you save a setting. Use separate folders for independent settings.

Open **Settings** from the tray menu or **Dictation setup** from the `/settings` menu in DFlow Notes to change consent or run another test. Both apps read the shared dictation settings before recording. After a change in another app, close and reopen Settings to load the new values.

Use **Interface language** in either app’s settings to follow the system language or select English or Simplified Chinese. The preference takes effect when you restart an app. In DFlow, select **Restart now** beside **Cancel** at the bottom of Settings to save and restart immediately. The config file accepts `auto`, `en`, and `zh-CN` for `language` under `[ui]`.

- **`/device`** chooses a microphone. DFlow uses the current Windows default unless you select a specific device.
- **`/provider`** shows whether DFlow can find your Codex login. Set an auth-file path there if needed. Automatic discovery uses `$CODEX_HOME/auth.json` when `CODEX_HOME` is set, or `%USERPROFILE%\.codex\auth.json` otherwise.
- **`/proxy`** configures an optional proxy for dictation. It starts disabled with a saved address of `http://127.0.0.1:10808`. Use `/proxyon` or `/proxyoff` to switch for the next dictation. Supported URLs use `http://`, `https://`, or `socks5://` with a host and optional port.

If something goes wrong, check `logs/dflow.log` or `logs/dflow-notes.log` beside `config/`. The logs record connections, reconnections and how each dictation ended. They never contain transcripts, note text, login details or proxy addresses. Each log is limited to 512 KB plus one older file.

The push-to-talk threshold defaults to one second. To shorten it, set `hold_delay_ms = 250` under `[audio]` in the config file and restart DFlow Notes.

## ChatGPT Voice Dictionary

With cloud dictation enabled, open the tray menu and select **ChatGPT Voice Dictionary…** just below **Move preview**. This uses your saved settings. Opening the dictionary from **Settings** uses the proxy and Codex auth file shown there, even before you save. In DFlow Notes, open it from **Dictation setup**.

You can view, add, or remove words and phrases. Dictionary edits also affect dictation in ChatGPT. Selecting **Cancel** in Settings won’t undo them. The service supplies the entry count and length limits.

## Tray transcript options

In **Settings → Transcript** or first-run setup, **Remove “um” and “uh”** is on by default. DFlow filters each revision locally for the preview, clipboard, and history. The filter makes no extra request and works in either interface language. To keep hesitations, clear the checkbox or set `remove_fillers = false` under `[transcription]` in `config/dflow.toml`.

- DFlow removes standalone `uh`, `uhm`, and stretched spellings such as `uhhh` and `umm`, including forms with an initial capital. In running text, `um` needs an adjacent comma or ellipsis, or a sentence-ending period right after it. DFlow keeps `um drei Uhr`.
- “Um, send it tomorrow.” becomes “Send it tomorrow.” and “We should, um, ship today.” becomes “We should ship today.” If the entire transcript consists of hesitations, DFlow leaves the clipboard, last transcript, and history alone.
- DFlow keeps `un`, `UN`, `UM`, `uh!`, `um?`, quoted words, text in backticks, and parts of accented or hyphenated words, identifiers, paths, and dotted names. It leaves Chinese fillers and phrases such as “like” and “you know” alone.

**Add a period at the end** is independent and off by default. When enabled, it adds a missing final period after filtering (`。` after Chinese or Japanese text, `.` otherwise). Cancelling saves the words already in the preview without adding a period or copying anything.

DFlow Notes and **Test dictation** keep the original recognition text. In Notes, one undo removes the entire dictation, including revisions.

## Connect a local agent

Open DFlow Notes and configure your local Windows MCP client to launch the same executable with `--mcp` over stdio. In PowerShell with Codex CLI, use the absolute path to your copy of DFlow Notes.

```powershell
codex mcp add dflow-notes -- 'C:\Tools\DFlow\dflow-notes.exe' --mcp
```

Start a new agent session and ask it to append text to the note or insert text below a line such as `## Next steps`. The `insert_after_line` tool takes the exact text of a unique line, the new text, and the revision from `read_note`. The tools can also list windows, insert at the caret, replace the note, and explicitly copy it. With multiple windows open, pass the chosen window ID. Replacing the note also requires its revision. Each edit is undoable. Edit tools return a busy result while a pane is open or dictation is active or finishing.

Agent access is local to your Windows logon session. Start DFlow Notes with `--no-agent-access` to disable it for that window.

## Build from source

With Rust and Cargo installed on Windows, run this from the repository root.

```powershell
cargo build --release --locked --bins
```

Launch `target\release\dflow.exe` to dictate to the clipboard or run `.\target\release\dflow-notes.exe` in Windows Terminal to open your note.

For maintainers, see the [release guide](.github/RELEASING.md).

## Report a bug

Include the DFlow version, Windows version, how you launched the app, and steps to reproduce the issue. [Open an issue](https://github.com/DysonFabienSun/dflow-dictation/issues/new/choose).

## Acknowledgements

DFlow was inspired by [KotDath/dsh-voice](https://github.com/KotDath/dsh-voice), which showed that ChatGPT dictation can be used through a Codex sign-in.

The tray app's lettering is [Saira](https://github.com/Omnibus-Type/Saira), under the [SIL Open Font License](assets/fonts/OFL.txt).

## Friends

- [LINUX DO](https://linux.do): a Chinese-language tech community
