# DFlow

[English](README.md) · **简体中文** · [更新日志](https://github.com/DysonFabienSun/dflow-dictation/releases)

**DFlow 是一款 Windows 托盘应用，使用现有 ChatGPT 订阅进行听写，听写结果可粘贴到其他应用。** 搭配 DFlow 记事本（DFlow Notes），可在终端中听写和编辑长篇草稿。

<table><tr>
<td align="center" valign="top" width="392"><img src="assets/dflow.svg" alt="DFlow 图标" width="64"><br><b>DFlow</b><br><sub>托盘应用 · 听写到任意应用</sub></td>
<td align="center" valign="top" width="392"><img src="assets/dflow-notes.svg" alt="DFlow 记事本图标" width="64"><br><b>DFlow 记事本</b><br><sub>终端应用 · 听写并编辑草稿</sub></td>
</tr></table>

## 演示

### DFlow（`dflow.exe`）

<img src="docs/media/dflow-demo-zh-CN.gif" alt="DFlow：按 Ctrl+Shift+/ 说话，听写结果自动复制" width="680">

按 `Ctrl+Shift+/` 开始听写，说完再按一次，听写结果即复制到剪贴板，可直接粘贴。

### DFlow 记事本（`dflow-notes.exe`）

<img src="docs/media/dflow-notes-demo-zh-CN.gif" alt="DFlow 记事本：按 Ctrl+Space 听写，继续输入，按 Ctrl+C 复制" width="680">

按 `Ctrl+Space` 在记事本中听写，可接着用键盘输入，按 `Ctrl+C` 复制全文。

## 使用须知

DFlow 是非官方项目，与 OpenAI 无隶属关系，也未获得其认可。听写和 ChatGPT 听写词典通过 Codex 登录访问 ChatGPT 的私有接口。这些接口随时可能变更或停止工作。听写音频会发送至 OpenAI 的 `chatgpt.com`。请遵守 ChatGPT 账号的使用条款，自行决定是否使用 DFlow。

## 亮点

- 沿用现有的 ChatGPT Plus 或 Pro 订阅，无需配置 API 密钥，也无需为听写额外付费。
- 用托盘应用的全局快捷键听写，再通过剪贴板粘贴到任意应用，也可在记事本中用键盘编辑长篇草稿。
- 边说边看转写。网络中断时，DFlow 会继续录音并将音频保留在内存中，以便补转。
- 界面支持简体中文和英文，听写可使用内置的 HTTP 或 SOCKS5 代理。
- 托盘应用可在本机过滤英语中的“um”“uh”等语气词。还可管理 ChatGPT 听写词典，或让 Codex CLI 等本地智能体通过 MCP 写入笔记。

## 安装或升级

### 系统要求

支持 Windows 11。安装了 Windows Terminal 的 Windows 10 预计也能运行，目前尚未测试。在 Windows Terminal 中使用任意 shell 打开 DFlow 记事本，例如 PowerShell（`pwsh`）、Windows PowerShell 或命令提示符。如果默认终端应用是 Windows Terminal，也可以直接双击 `dflow-notes.exe`。DFlow 在通知区域运行，无需终端。

### 下载与配置

从 [GitHub 发布页](https://github.com/DysonFabienSun/dflow-dictation/releases)的 **Assets** 下载所需的程序，放入有写入权限的文件夹。

- **DFlow**（`dflow.exe`）将听写结果复制到剪贴板，供其他应用粘贴。
- **DFlow 记事本**（`dflow-notes.exe`）在记事本中听写和编辑，适合整理长段文字。

程序没有代码签名，Windows SmartScreen 可能提示“Windows 已保护你的电脑”。请先核对文件的 SHA-256 哈希值是否与发布页一致，再选择**更多信息 → 仍要运行**。

打开 DFlow 的**设置**，可在左下角查看当前版本号。点击旁边的**检查更新**即可查询新版本。如果设置中启用了代理，DFlow 会通过该代理检查。有新版本时，点击**获取 DFlow**可打开对应的 GitHub 发布页。下载你使用的程序，退出要更新的应用，再替换原文件夹中的程序文件。

DFlow 每天按已保存的代理设置向 GitHub 查询最新版本。有新版本时，启动提示或复制听写结果后显示的预览条上会出现发布链接。点击链接可打开发布页，并隐藏该版本的提示。如需关闭每日检查和提示，请在**设置 → 常规**中取消勾选**自动检查更新**并保存。

使用云端听写前，安装 Codex CLI，运行 `codex login` 登录 ChatGPT，并在 Windows 中允许访问麦克风。DFlow 使用 Codex 已保存到文件中的登录信息。[Codex 登录说明](https://learn.chatgpt.com/docs/auth)

从 1.x 升级时，先退出两款应用，删除旧版 `dflow.exe` 和 `dflow-dictation.exe`，再将新版 `dflow.exe`（DFlow）和 `dflow-notes.exe`（DFlow 记事本）放入同一文件夹。保留 `config`、`cache` 和 `history`。在 MCP 客户端中用 `dflow-notes.exe` 重新注册。原有的开机自启动设置会保留。

## 快速上手

首次交互启动时，包括从没有听写授权设置的版本升级，选择**启用云端听写**或**继续使用，暂不启用听写**。听写时，DFlow 使用现有 Codex 登录，将麦克风音频实时发送到 OpenAI 的 `chatgpt.com`。服务端可能保留会话录音。关闭云端听写时，仍可在记事本中编辑文字。

在托盘应用的**设置**或记事本的**听写设置**中检查登录状态、选择麦克风，并按需配置代理。代理默认关闭。选择**测试听写功能**后开始说话，转写会实时显示在设置窗口中。测试可以跳过，结果不会写入笔记或剪贴板。

启用听写前，可以选择**检查 ChatGPT 连接**，查看能否连接 `chatgpt.com` 以及 DFlow 能否找到 Codex CLI。即使代理处于关闭状态，也可以用**检查代理**测试所填地址。启用后，运行**测试听写功能**以确认账号权限。

听写时如果断网，DFlow 会继续录音。重新连接后，文字会继续更新。停止录音时，DFlow 会补转仍未转写的音频。如果听写仍然意外中断，可以恢复后继续说话。

### DFlow（`dflow.exe`）

1. 启动 `dflow.exe`。
2. 按 **Ctrl+Shift+/** 开始听写（默认使用美式键盘上的斜杠键）。转写结果会实时显示在预览条中，最多显示三行。**正在录音**旁会显示录音时长，红色指示灯只在录音时亮起。
3. 识别到语音后再按一下会停止并复制。录音满 1.25 秒后再按一下也一样。预览条会显示**正在转写…**，完成后 DFlow 将听写结果复制到剪贴板。转写期间，如果连续 5 秒没有收到新的转写内容或修订，按钮会变为**按住取消**。按住按钮或快捷键 750 毫秒即可取消转写。DFlow 会将预览条中已有的文字保存到历史记录，剪贴板内容保持不变。转写完成后，在目标应用中按 **Ctrl+V** 粘贴。点击**关闭 ×**可立即关闭显示**已复制**的预览条。

录音未满 1.25 秒且尚未识别到语音时，再按一下快捷键会取消录音。预览条按钮起初显示**取消**，识别到语音或录音满 1.25 秒后切换为**停止并复制**。录音期间，按住快捷键或预览条右下角的按钮 750 毫秒也会取消录音。按住 200 毫秒后，预览条会提示**继续按住以取消**，计时器、指示灯和进度光点会变为橙色。

启用听写后，启动时会显示 7 秒的快捷键提示。选择**知道了**可提前关闭，也可以在**设置**中关闭**启动时显示提示**。显示**已复制**时，按听写快捷键会开始下一次录音。选择预览条内或托盘菜单中的**复制上次听写结果**，可在下一次录音期间复制上一次完成的听写结果。在设置中点击快捷键按钮并按下新的组合键即可更换全局快捷键，按 **Esc** 保留当前快捷键。**开机自启动**也在设置中修改。开启**减少动态效果**后，点阵会统一显示麦克风的平均音量，光点不再飞入点阵，指示灯的光晕、冒号的闪烁和转写进度的扫动也会停止。

在 Windows 通知区域找到深红色的麦克风图标。如果预览条没有出现，右键单击该图标，选择**重启 DFlow**。重启会丢弃正在进行的录音。

打开托盘菜单后，预览条会继续更新，听写快捷键也照常可用。你可以在菜单中选择**取消录音**。从开始录音到转写完成，**设置**、**移动预览条**和 **ChatGPT 听写词典…** 暂不可用。

拖动预览条可调整位置，也可以在托盘菜单中选择**移动预览条**，用示例调整位置或点击**重置位置**恢复默认位置。

DFlow 将听写结果保存为 `config/` 同级的 `history/` 文件夹中的 Markdown 文件。听写失败时会复制并保存部分听写结果。取消录音时，已在预览条显示的文字也会保存到历史记录。

如果听写未完成就中断，在一小时内开始下一次听写，点击预览条内的**恢复上次听写**，上次的文字会排在新内容之前。停止录音后，DFlow 会补转上次缺失的音频，并将全部内容作为一份听写结果复制。只想重试时，恢复后直接停止即可。取消耗时过长的转写后，也可以这样恢复。音频只保存在内存中，退出或重启 DFlow 后无法恢复。

### DFlow 记事本（`dflow-notes.exe`）

在 Windows Terminal 中使用任意 shell 运行 `.\dflow-notes.exe`。如果默认终端应用是 Windows Terminal，也可以直接双击启动。笔记会随编辑自动保存。按一下 **Ctrl+Space** 开始听写，再按一下结束。停止录音后，底部状态栏会显示**正在转写…**，直到转写完成。

拖动鼠标选择文字。选取时可滚动滚轮，或拖到顶部或底部边缘扩大选区。`/copy` 复制整篇笔记。**Ctrl+C** 复制选中文字，未选中文字时复制整篇笔记。

按 **Esc** 或 **Ctrl+/** 呼出命令列表。**Ctrl+A** 保存 Markdown 快照并全选。`/clear` 保存快照后清空笔记。`/history` 在文件资源管理器中打开存放带时间戳快照的文件夹。听写中断后，`/restore` 可在原位置继续。

记事本会给最近一次听写、粘贴或由本地智能体写入的文字加上下划线。出现新的下划线后，首次按 **/** 会呼出命令列表。选中文字或修改笔记内容会清除原有的下划线。

`/lower`（`/lowercase` 的简写）将选中的文字或带下划线的文字转为小写。NASA、OpenAI 等含连续大写字母的词保留原有的大小写。

## 配置与设置

两款程序放在同一文件夹时，共用听写授权、麦克风、Codex 登录和代理设置。需要分别配置时，将两个 `.exe` 放在不同文件夹。保存设置时，DFlow 会在程序目录下创建 `config/dflow.toml`。

从托盘菜单打开**设置**，或从记事本的 `/settings` 菜单打开**听写设置**，可以更改听写授权或重新测试。两款程序在每次录音前读取共享配置。从另一款应用修改设置后，重新打开设置窗口。

在任一应用的设置中打开**界面语言**，选择跟随系统、英文或简体中文。手动编辑配置文件时，在 `[ui]` 下将 `language` 设为 `auto`、`en` 或 `zh-CN`。应用重启后加载新的语言设置。在 DFlow 中，点击设置窗口右下角的**立即重启**，即可保存设置并马上重启。

- **`/device`** 选择麦克风。未指定设备时，使用 Windows 当前的默认输入设备。
- **`/provider`** 检查 Codex 登录凭据，也可手动指定认证文件路径。设置了环境变量 `CODEX_HOME` 时，DFlow 读取 `$CODEX_HOME/auth.json`，否则读取 `%USERPROFILE%\.codex\auth.json`。
- **`/proxy`** 配置听写代理。代理默认关闭，预设地址为 `http://127.0.0.1:10808`。输入 `/proxyon` 启用代理，或输入 `/proxyoff` 关闭代理，从下一次听写起生效。代理地址支持 `http://`、`https://` 和 `socks5://`，须包含主机地址，端口可省略。

遇到问题时，可以查看 `config/` 同级的 `logs/dflow.log` 或 `logs/dflow-notes.log`。日志记录连接、重连和每次听写的结束原因，不包含听写内容、笔记文字、登录信息或代理地址。每份日志不超过 512 KB，另保留一份旧日志。

记事本默认在按住快捷键 1 秒后进入按住说话模式，松开按键结束录音。若要将触发时间缩短到 250 毫秒，在配置文件的 `[audio]` 下设置 `hold_delay_ms = 250`，保存后重启记事本。

## ChatGPT 听写词典

启用云端听写后，打开托盘菜单，点击**移动预览条**下方的 **ChatGPT 听写词典…**。从这里打开词典会使用已保存的设置。要使用刚填写但尚未保存的代理或 Codex 登录文件，请从**设置**中打开词典。在 DFlow 记事本中，可从**听写设置**打开词典。

你可以查看、添加或移除词条。修改也会影响 ChatGPT 中的听写。点击设置窗口中的**取消**不会撤销对词典的修改。词条数量和长度上限由服务端提供。

## 托盘应用的听写结果设置

在**设置 → 听写结果**或首次启动时的**听写设置**中，**过滤“um”和“uh”**默认勾选。无论界面语言是中文还是英文，DFlow 都会在本机过滤每次更新的转写内容，预览条、剪贴板和历史记录使用相同的过滤结果。过滤不会发起额外请求。如需保留这些语气词，请取消勾选，或在 `config/dflow.toml` 的 `[transcription]` 下设置 `remove_fillers = false`。

- DFlow 会过滤单独出现的 `uh`、`uhm` 以及 `uhhh`、`umm` 等拉长的写法，首字母大写时也一样。句中的 `um` 只有在紧邻逗号、省略号或后接句末的英文句点时才会被过滤。`um drei Uhr` 会原样保留。
- “Um, send it tomorrow.”会变为“Send it tomorrow.”，“We should, um, ship today.”会变为“We should ship today.”。如果过滤后没有文字，剪贴板、上次听写结果和历史记录都保持不变。
- DFlow 会保留 `un`、`UN`、`UM`、`uh!`、`um?`、引号或反引号中的内容，以及带重音符号或连字符的单词、标识符、路径和带点的名称中的字母组合。中文语气词和英语中的“like”“you know”等也会保留。

**在听写结果末尾添加句号**是独立选项，默认关闭。开启后，DFlow 会在过滤后补上缺失的句号（中文或日文末尾用“。”，其他情况用“.”）。取消听写时，只会将预览条中已有的文字保存到历史记录，不补句号，也不复制。

DFlow 记事本和**测试听写功能**均保留原始转写。在记事本中，撤销一次即可撤销整段听写及其修订。

## 接入本地智能体（MCP）

先启动 DFlow 记事本，再将本地 Windows MCP 客户端配置为通过 stdio 启动同一个 `.exe`，并传入 `--mcp`。下面是在 PowerShell 中为 Codex CLI 添加 DFlow 记事本的示例。将示例路径替换为本机 `dflow-notes.exe` 的绝对路径。

```powershell
codex mcp add dflow-notes -- 'C:\Tools\DFlow\dflow-notes.exe' --mcp
```

开启新的智能体会话后，可以让智能体在笔记末尾追加内容，或在指定行（如 `## Next steps`）下方插入内容。`insert_after_line` 需要提供目标行的完整原文、要插入的文本，以及 `read_note` 返回的修订号（revision）。目标行在笔记中必须只出现一次。

MCP 工具还支持列出窗口、在光标处插入文字、替换整篇笔记或主动将笔记复制到剪贴板。有多个窗口时，需要指定目标窗口 ID。替换笔记时也需要提供修订号。每次修改都可以撤销。面板打开、正在听写或等待转写完成时，编辑工具会返回忙碌状态（`busy`）。

智能体接口仅限当前 Windows 登录会话访问。启动时传入 `--no-agent-access` 可关闭该窗口的智能体访问。

## 从源码编译

在 Windows 上安装 Rust 和 Cargo 后，在项目根目录运行以下命令。

```powershell
cargo build --release --locked --bins
```

编译完成后，运行 `target\release\dflow.exe` 以使用剪贴板听写。在 Windows Terminal 中运行 `.\target\release\dflow-notes.exe` 以打开记事本。

项目维护者可参考[发布指南](.github/RELEASING.md)。

## 反馈问题

请注明 DFlow 版本、Windows 版本和应用启动方式，并附上复现步骤。[提交问题](https://github.com/DysonFabienSun/dflow-dictation/issues/new/choose)。

## 致谢

DFlow 的灵感来自 [KotDath/dsh-voice](https://github.com/KotDath/dsh-voice)。该项目展示了如何通过 Codex 登录使用 ChatGPT 听写。

托盘应用的西文字体为 [Saira](https://github.com/Omnibus-Type/Saira)，采用 [SIL 开源字体许可证](assets/fonts/OFL.txt)。

## 友情链接

- [LINUX DO](https://linux.do)：新的理想型社区
