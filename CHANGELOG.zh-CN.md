# DFlow 更新日志

[使用指南](README.zh-CN.md) · [GitHub 发布页](https://github.com/DysonFabienSun/dflow-dictation/releases)

<a name="release-v2.1.1"></a>

## v2.1.1

### 修复

- 听写或转写过程中按 **Alt+Tab** 切换应用后，预览条会保持在其他窗口上方。此前预览条可能被遮挡，直到点击托盘图标才重新出现。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v2.1.0...v2.1.1)

<a name="release-v2.1.0"></a>

## v2.1.0

### 改进

- 在 DFlow 设置中点击快捷键按钮，再按下新的组合键即可更换听写快捷键，无需手动输入。按 **Esc** 保留当前快捷键。
- 更改界面语言后，提示旁会显示**立即重启**，可保存设置并马上重启 DFlow。
- 拼接中文听写结果或将其插入笔记时，中文标点前后不再多出空格。
- 简体中文界面用词更新：**检查 ChatGPT 连接**、**测试听写功能**、**ChatGPT 听写词典**，登录和云端听写状态的表述更清楚，AI 润色说明更简短。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v2.0.0...v2.1.0)

<a name="release-v2.0.0"></a>

## v2.0.0

### 重大变更

- 托盘听写应用现在叫 **DFlow**（`dflow.exe`），终端应用现在叫 **DFlow 记事本**（`dflow-notes.exe`）。
- 从 1.x 升级时，先退出两款应用，删除旧版 `dflow.exe` 和 `dflow-dictation.exe`，再将两个新版程序放入同一文件夹。保留 `config`、`cache` 和 `history`。在 MCP 客户端中用 `dflow-notes.exe` 重新注册。原有的开机自启动设置会保留。

### 改进

- DFlow 的误触取消时限缩短至 1.25 秒。出现转写文字或超过时限后，再按一次快捷键会停止并复制听写结果。
- 点击 **已复制 ×** 或 **复制失败 ×** 可立即关闭预览条。
- 中英文使用指南展示两款应用的图标和更新后的演示 GIF。发布下载说明和问题反馈表已更新为新名称。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v1.4.0...v2.0.0)

<a name="release-v1.4.0"></a>

## v1.4.0

### 改进

- 将 Windows Terminal 设为默认终端应用后，双击 `dflow.exe` 即可启动 DFlow 便笺。多行文字会作为一个文本块粘贴，按一次 **Ctrl+Z** 即可撤销整次粘贴。
- 在旧版 Windows 控制台中启动 DFlow 便笺时，底栏会提示使用 Windows Terminal 以完整显示内容。该提示可以关闭。
- DFlow 便笺的帮助和安装说明现在明确支持在 Windows Terminal 中使用任意 shell。退出命令显示为**退出 DFlow 便笺**。
- DFlow 直接向 ChatGPT 发送的所有请求均使用自身的 `DFlow/1.4.0` User-Agent，包括流式听写、补转和 ChatGPT 语音词典请求。

### 文档

- 中英文使用指南开头新增使用须知，说明 ChatGPT 私有接口和音频处理方式，随后列出两款应用的亮点。
- 安装说明新增 Windows 系统要求，并说明遇到 Windows SmartScreen 提示时如何核对下载文件的 SHA-256 哈希值。
- 中英文使用指南均链接到双语问题反馈表，并注明 DFlow 的灵感来自 KotDath/dsh-voice。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v1.3.0...v1.4.0)

<a name="release-v1.3.0"></a>

## v1.3.0

### 改进

- 录音期间如果连接中断，DFlow 听写和 DFlow 便笺都会提示正在重新连接。录音继续，连接恢复后会回到正常录音提示。
- DFlow 便笺的底栏会提示麦克风正在启动、音量过低或正在转写。空白便笺会用灰色提示说明如何输入文字或按 **Ctrl+Space** 开始听写。
- DFlow 便笺的命令栏可用方向键浏览所有匹配项，并显示还有多少项未显示。帮助和设置面板会提示当前可用的快捷键，云端听写和 AI 润色的说明会在选中对应设置时显示。
- DFlow 听写从录音开始就显示操作按钮。可以在最初两秒内取消，之后可以停止并复制。按钮会随文字调整宽度，简体中文按钮使用微软雅黑界面字体。
- DFlow 听写的托盘菜单统一从**设置**进入听写配置。测试听写结果可在设置中滚动查看，仅在更改界面语言时才提示重启。
- 两款应用及简体中文使用指南统一了按住说话、听写结果和 AI 润色等用语。

### 修复

- DFlow 听写从托盘菜单重启失败时，如果已经显示了部分听写结果，会将其保存到历史记录。听写、复制和保存等失败提示现在可以手动关闭，也会在六秒后自动消失。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v1.2.0...v1.3.0)

<a name="release-v1.2.0"></a>

## v1.2.0

### 新功能

- DFlow Dictation 和 DFlow Scratchpad 改用实时流式转写。说话时文字会持续出现，停止后很快完成转写。**听写设置**中的测试也会实时显示文字。
- 长时间听写会自动切换转写会话，录音不再受固定时长限制。断线时继续录音，恢复连接后继续显示文字。停止后会补转遗漏的音频。
- DFlow Dictation 将转写保存为 `history/` 中的 Markdown 文件。听写失败时会复制并保存已转写的部分。取消录音时，已显示的文字也会保存到历史记录。
- DFlow Scratchpad 支持保存 Markdown 快照。按 **Ctrl+A** 保存快照并全选，用 `/clear` 保存快照后清空便笺，用 `/history` 在文件资源管理器中打开历史记录。

### 改进

- 用 `/copy` 复制整篇便笺。**Ctrl+C** 复制选中文字，未选中文字时复制整篇便笺。
- 便笺支持滚轮滚动。拖动选取文字时，可滚动滚轮或把鼠标拖到便笺顶部或底部边缘，将选区扩大到当前视野之外。
- 更新两款应用的 Windows 图标，修正小尺寸图标底边被裁切的问题。DFlow Dictation 在通知区域使用独立的深红色麦克风图标。
- **听写后自动整理**默认关闭。对标点和格式要求较高，或经常听写少见的缩写、专名和术语时，可以开启。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v1.0.0...v1.2.0)

<a name="release-v1.1.0"></a>

## v1.1.0

### 新功能

- DFlow Scratchpad 新增 Markdown 便笺历史。按 **Ctrl+A** 保存快照并全选，使用 `/clear` 会先保存快照再清空便笺。用 `/history` 在文件资源管理器中打开带时间戳的快照。
- 用 `/copy` 可复制整篇便笺。**Ctrl+C** 复制选中文字，未选中文字时复制整篇便笺。

### 改进

- 便笺支持滚轮滚动。拖动选取文字时，可滚动滚轮或把鼠标拖到便笺顶部或底部边缘，将选区扩大到当前视野之外。
- 更新两款应用的 Windows 图标，修正 16 像素图标底边被裁切的问题。
- DFlow Dictation 在 Windows 通知区域使用独立的深红色麦克风图标，方便辨认。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v1.0.0...v1.1.0)

<a name="release-v1.0.0"></a>

## v1.0.0

### 改进

- DFlow Dictation 的托盘菜单新增**重启 DFlow**。如果预览条没有出现，可直接从菜单重启听写程序。重启会丢弃正在进行的录音。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v0.5.1...v1.0.0)

<a name="release-v0.5.1"></a>

## v0.5.1

### 新功能

- DFlow Dictation 支持按住听写快捷键或预览条右上方的按钮 750 毫秒来取消录音。橙色进度条会显示按住的进度。
- 预览条上方新增**复制上次转写结果**按钮。录音期间可复制上一次完成的转写，本次听写完成后，按钮会变为蓝色。

### 改进

- 转写收尾、整理和复制阶段使用不同颜色和滚动进度条。再次按下听写快捷键，或选择**跳过整理**，可保留原始转写。
- 托盘程序在整理开始时先复制原始转写，整理成功后再将结果写入剪贴板。
- 启动欢迎提示使用白色背景。录音状态提示与单行转写预览等高，文本更新时闪烁更少。

### 修复

- 在录音停顿或结束时，跳过只含短促杂音的音频段，减少咂嘴声和快捷键声触发额外转写的情况。
- **已复制**提示只显示复制状态。此时按听写快捷键可立即开始下一次录音。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v0.5.0...v0.5.1)

<a name="release-v0.5.0"></a>

## v0.5.0

### 新功能

- 两款应用在首次启动或从旧版本升级后，请用户选择是否启用云端听写。选择暂不启用后，仍可在便签中编辑文字。
- 两款应用均可从设置打开**听写设置**。启用前可检查 ChatGPT 连接、Codex CLI 和代理。启用后可测试麦克风和转写，结果只显示在设置中。
- 在 **ChatGPT 语音词典**中查看、添加或移除词条。更改会同步用于 ChatGPT 中的听写。
- 新增可选的**听写后自动整理**，由 GPT-6 Luna 修正标点和明显的转写错误。此功能默认关闭，启用后会额外使用 Codex 额度。跳过整理或整理失败时保留原始转写。

### 改进

- DFlow Scratchpad 将听写和整理合并为一次撤销。DFlow Dictation 只复制一次最终结果，并将「正在完成转写」提示居中显示。
- 英文和简体中文使用指南，以及发布页的快速上手说明，补充了听写授权、代理检查、词典和整理用量。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v0.4.0...v0.5.0)

<a name="release-v0.4.0"></a>

## v0.4.0

### 新功能

- 两款应用新增**界面语言**设置，默认跟随系统，也可选择英文或简体中文。两款应用使用同一配置文件时共享语言设置。更改后重启应用生效。
- GitHub 发布说明新增对应版本的**更新日志**和**安装或升级**指南链接。

### DFlow Scratchpad

- `/lower` 现在将选中的文字或最近加下划线的文字转为小写。NASA、OpenAI 等含连续大写字母的词保留原有的大小写。
- 最近一次听写、粘贴或由本地智能体写入的文字会加上下划线。出现新的下划线后，首次按 `/` 会呼出命令栏。
- 在 Windows Terminal 中，每次粘贴多行文字或包含 Unicode 字符的文字都按一次编辑处理。按住快捷键说话时，松开按键仍会结束录音。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v0.3.1...v0.4.0)

<a name="release-v0.3.1"></a>

## v0.3.1

### 新功能

- DFlow Dictation 新增 7 秒的启动快捷键提示，可提前关闭，也可在设置中停用。
- MCP 新增 `insert_after_line` 工具，支持在便签的指定行下方插入内容。调用时需要提供目标行的完整原文、要插入的文本，以及 `read_note` 返回的修订号。目标行在便签中必须只出现一次。

### 改进

- 选择**停止并复制**后，预览条会继续更新，并在转写完成后显示完整结果 3 秒。**已复制**提示会显示剩余时间。
- 单行结果会跳过转写收尾提示。预览条增高时，文字保持居中。
- 精简快速上手指南，并补充便签中 `/lower` 的用法。
- 发布页提供两款应用的独立下载。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v0.3.0...v0.3.1)

<a name="release-v0.3.0"></a>

## v0.3.0

### DFlow Dictation

- DFlow Tray 更名为 DFlow Dictation（`dflow-dictation.exe`），并采用独立的麦克风图标。
- 停止录音后，完整转写结果会复制到剪贴板。录音未满 2 秒时，再按快捷键会取消录音。
- 实时预览条从一行增至最多三行，随后滚动显示新内容。
- 预览条上方新增**取消**和**停止并复制**按钮，可在当前应用中完成与全局快捷键相同的操作。

### DFlow Scratchpad

- 支持单击定位光标和拖动选择文字。复制跨自动折行的文字时，保留便签原有的换行。
- 自动折行优先在词与词之间断开，仅在单个词超出行宽时拆开该词。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v0.2.0...v0.3.0)

<a name="release-v0.2.0"></a>

## v0.2.0

### 新功能

- 新增 DFlow Tray。按 **Ctrl+Shift+/** 在其他 Windows 应用中听写，结果会插入受支持的输入框。托盘菜单提供复制上次转写结果的功能。
- 托盘设置支持修改全局快捷键和启用**开机自启动**。两款应用放在同一文件夹时，共用麦克风、Codex 登录和代理设置。
- 便签自动保存内容和光标位置，并在下次启动时恢复。保存暂时失败时，程序会在后台重试。

### 改进

- 支持用键盘选择文字，并复制、剪切或替换选中的内容。
- 新增重做，并将连续输入或删除合并为一次撤销操作。
- 按 **Esc** 或 **Ctrl+/** 呼出命令栏，其中列出 `/help`、`/quit` 等命令。继续支持以冒号开头的命令别名。
- 发布页提供安装和升级说明。两个程序可单独下载，也可通过一个 ZIP 文件下载。

### 修复

- 修复阿拉伯语文本在换行处的选区高亮问题。
- 扫描麦克风后保留已选设备。

[查看完整变更](https://github.com/DysonFabienSun/dflow-dictation/compare/v0.1.0...v0.2.0)

<a name="release-v0.1.0"></a>

## v0.1.0

### 新功能

- DFlow 首次发布，提供以键盘操作为主的 Windows 便签，支持输入、听写和复制。便签内容保留到本次会话结束。
- 支持按 **Ctrl+Space** 在光标处听写，按 **Ctrl+C** 复制便签，也可通过本地 MCP 客户端编辑便签。

### 快速上手

- 从发布页下载 `dflow.exe`，放入有写入权限的文件夹。在 Windows Terminal 中用 PowerShell 7 运行 `.\dflow.exe`。
- 听写前先登录 Codex CLI。输入 `/device` 选择麦克风，或输入 `/provider` 检查登录状态。
