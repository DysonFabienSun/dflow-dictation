## Install or upgrade on Windows

Windows 11 is supported. Windows 10 with Windows Terminal installed should work and is untested.

Download either or both executables under **Assets** and save them to a writable folder.

The executables are unsigned, so Windows SmartScreen may show “Windows protected your PC.” Compare the file’s SHA-256 hash with the digest on the release page before choosing **More info → Run anyway**.

- **DFlow (`dflow.exe`)** runs in the Windows notification area without a terminal and dictates to the clipboard. Press **Ctrl+Shift+/** to start recording and see a live preview as words arrive. Press the shortcut again within 1.25 seconds, before DFlow recognizes speech, to discard. Once DFlow recognizes speech or 1.25 seconds elapse, the button switches to **Stop & copy** and the shortcut stops and copies the transcript. Click **Dismiss ×** to close the preview.
- **DFlow Notes (`dflow-notes.exe`)** opens a saved note from any shell in Windows Terminal. You can also double-click it if Windows Terminal is your default terminal app. Click to place the caret, drag to select text, press **Ctrl+Space** to dictate, and press **Ctrl+C** to copy.

Close both apps before upgrading. From 1.x: delete the old `dflow.exe` and `dflow-dictation.exe`, then save the new `dflow.exe` (DFlow) and `dflow-notes.exe` (DFlow Notes) in the same folder. Keep `config`, `cache` and `history`. Re-register MCP clients with `dflow-notes.exe`. Start with Windows carries over.

## Set up cloud dictation

Install Codex CLI, run `codex login` with your ChatGPT account, and allow Windows microphone access. On first launch, choose **Enable cloud dictation** to use that sign-in and send audio to OpenAI at `chatgpt.com`. Choose **Continue without dictation** to edit locally in DFlow Notes.

Open **Settings** from the tray menu or **Dictation setup** from the `/settings` menu in DFlow Notes to check sign-in, choose a microphone, and run an optional test recording. The proxy starts disabled. Use **ChatGPT Voice Dictionary** to add or remove entries for your account. Changes also affect dictation in ChatGPT.

In the tray app’s **Settings → Transcript** or first-run setup, **Remove “um” and “uh”** starts checked. It filters the preview, clipboard, and history locally without an extra request. Clear it to keep hesitations. DFlow Notes and **Test dictation** keep the original text.

The filter removes standalone `uh`, `uhm`, and stretched forms such as `umm` and `uhhh`, including initial capitals. In running text, `um` needs an adjacent comma or ellipsis, or a sentence-ending period right after it. DFlow keeps `un`, `UN`, `UM`, `um drei Uhr`, `uh!`, `um?`, quoted words, code in backticks, paths, identifiers, and Chinese fillers. **Add a period at the end** is a separate option, off by default.

DFlow is unofficial and uses private ChatGPT endpoints through your Codex sign-in. Dictation audio goes to OpenAI at `chatgpt.com`, and the endpoints may change or stop working.

## Use the two apps together

Both apps can run independently. Keep the executables in the same folder to share consent, microphone, Codex login path, and proxy settings through `config/dflow.toml`. Both apps read the shared settings before each recording.

DFlow Notes keeps its note separate from tray transcripts. To move a tray transcript into DFlow Notes, use **Copy last transcript** and paste it into the note.
