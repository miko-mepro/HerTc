# hertc

**hertc 将 Herdr 团队开发的 [herdr](https://github.com/herdrdev/herdr) 原版终端界面（TUI）移植到了 [herdr-core](https://github.com/herdrdev/herdr-core) 上。**

原版 herdr 的侧栏、分屏和快捷键在这里都能用。你可以把服务日志和测试结果并排放在一起，也可以切去另一个项目，等 AI 编程助手需要你回复时再跳回来。

[安装](#安装) · [第一次使用](#第一次使用) · [管理多个项目](#同时处理多个项目) · [跟进 AI 助手](#跟进-ai-助手) · [快捷键](#常用快捷键)

![hertc 分屏示意图。侧栏列出三个项目，左侧显示本地服务的请求日志，右侧显示测试结果。](assets/hertc.png)

*本文配图基于 hertc 界面制作，项目名、命令输出和通知均为示例。*

## 安装

选择系统对应的命令。安装器会自动识别架构，下载程序并校验 SHA-256。以后重新运行同一条命令就能升级。

| 系统 | 支持的处理器 | 默认安装目录 |
| --- | --- | --- |
| Linux | x86_64、ARM64 | `~/.local/bin` |
| macOS | Intel、Apple 芯片 | `~/.local/bin` |
| Windows | x64 | `%LOCALAPPDATA%\Programs\hertc` |

### Linux 和 macOS

```sh
curl -fsSL https://raw.githubusercontent.com/miko-mepro/HerTc/HEAD/distribution/install.sh | sh
```

如果提示找不到 `hc` 或 `hertc`，在当前终端运行 `export PATH="$HOME/.local/bin:$PATH"`。

### Windows

打开 Windows Terminal，在 PowerShell 中运行以下命令。升级前先退出正在运行的 hertc。

```powershell
irm https://raw.githubusercontent.com/miko-mepro/HerTc/HEAD/distribution/install.ps1 | iex
```

安装后可以在当前窗口使用 `hertc`。要在新窗口中使用，请将 `%LOCALAPPDATA%\Programs\hertc` 加入用户的 Path。部分命令需要 `sh`，可以安装 [Git for Windows](https://gitforwindows.org/) 并确保 PowerShell 中能找到 `sh.exe`。

### 检查安装

运行 `hertc --version` 和 `hc --version`，应该能分别看到两个程序的版本。hertc 使用 herdr-core（命令为 `hc`）在后台运行终端。如果系统里没有 `hc`，安装脚本会调用官方安装器一并安装。

[查看 Shell 安装脚本](distribution/install.sh) · [查看 PowerShell 安装脚本](distribution/install.ps1) · [手动下载与校验](distribution/latest.json)

## 第一次使用

进入项目目录，启动一个名为 `demo` 的 session，然后打开 hertc。

**Linux 和 macOS**

```sh
HC_SESSION=demo hc server start
hertc --session demo
```

**Windows PowerShell**

```powershell
$env:HC_SESSION = 'demo'
hc server start
hertc --session demo
```

跟着首次启动的提示进入终端，就可以像平时一样输入命令了。试试搭出上图的布局。

1. **启动服务。** 在当前终端运行项目的启动命令，例如 `npm run dev`。
2. **左右分屏。** 按下 <kbd>Ctrl</kbd> + <kbd>B</kbd>，松开后再按 <kbd>V</kbd>。每个独立的终端区域叫一个 **pane**。
3. **运行测试。** 在右边的 pane 输入测试命令，例如 `npm test`。左边的服务会继续输出日志。
4. **放大查看。** 先按 `Ctrl+B`，再按 `Z`，就能放大当前 pane。重复一次恢复分屏。

### 离开，稍后回来

先按 `Ctrl+B`，再按 `Q`，就能退出 hertc 并保留运行中的命令。只要后台的 `hc` 服务还在运行，重新打开终端后执行下面这一行就能回来。

```sh
hertc --session demo
```

## 同时处理多个项目

假设你正在调试商店的结账流程，临时要去改官网。你可以把商店的服务和测试留在原处，切到官网工作，回来时依然能看到刚才的输出。

1. **一个项目用一个 space。** 先按 `Ctrl+B`，再按 `Shift+N` 新建 space。给商店和官网分别取名 `shop` 和 `website`，从侧栏就能切换。项目使用 Git 时，侧栏还会显示当前分支。
2. **同一项目里的不同任务用 tab 分开。** 在 `shop` 里，保留第一个 tab 看服务和测试。按 `Ctrl+B`，再按 `C` 新建一个 tab 做代码审查。用 `Ctrl+B` 后接 `Shift+T` 把它命名为 `review`。
3. **需要对照的内容放在同一个 tab。** 比如左边运行 `git diff`，右边让 AI 助手解释改动。用 `Ctrl+B` 后接 `Tab` 在两个 pane 之间切换。

![窄屏下的 switch 菜单列出 shop、website 和 notes，当前选中 shop。](assets/spaces.png)

当 terminal 宽度不超过 64 列时，点击顶部的 `switch`，或按 `Ctrl+B` 再按 `W`，就能打开图中的菜单。宽屏下，同一快捷键会在侧栏中选择 space。可以在 `[ui]` 中设置 `mobile_width_threshold` 调整切换宽度。

在宽屏侧栏右键点击 Git 项目的 space，选择 `New worktree` 新建，或用 `Open worktree...` 打开已有 checkout。打开子项后，右键父行可用 `Collapse` 收起、`Expand` 展开。只有一个父项时，`Close group` 会关闭整组 space，保留磁盘上的 checkout。要删除 checkout，右键子项，选择 `Delete worktree checkout...` 并确认。

## 跟进 AI 助手

让 Codex 在 `shop` 里审查改动时，你可以继续在 `website` 里工作。侧栏的 **agents** 会列出 hertc 识别到的助手和它们的状态。

![Codex 通知示例，shop 项目里的 review tab 需要你处理。](assets/notification.png)

看到 `codex needs attention` 时，通知下方会标出任务所在的位置。趁通知还在屏幕上，按 `Ctrl+B`，再按 `O`，就能直接跳到对应的 pane。

**错过了通知？** 按 `Ctrl+B`，再按 `G` 打开 Navigator。按 `B` 只看等待你处理的任务，按 `W` 查看仍在工作的助手，按 `A` 恢复全部。也可以按 `/` 搜索项目或 pane，按回车跳转。

## 选择主题和提醒方式

按 `Ctrl+B`，再按 `S` 打开设置。用上下键选择主题，按回车应用。喜欢浅色背景可以试试 `catppuccin-latte`，偏爱深色可以试试 `tokyo-night`。

<img src="assets/theme.png" width="680" alt="hertc 的主题选择界面，当前使用 catppuccin，可切换到浅色或深色主题。">

在设置里按 `Tab` 切换到其他页面。想安静地工作，可以在 `sound` 里关闭提示音，再到 `toasts` 调整屏幕上的通知。要为 AI 助手启用集成，打开 `integrations`，按提示安装后重新启动对应的助手。

## 常用快捷键

默认先按 `Ctrl+B`，松开后再按表中的键。按 `Esc` 可以取消。

| 想做什么 | 接着按 |
| --- | --- |
| 左右分屏 / 上下分屏 | `V` / `-` |
| 切换到下一个 pane | `Tab` |
| 放大当前 pane / 恢复布局 | `Z` |
| 调整分屏大小 | `R`，再按方向键，按回车完成 |
| 展开或收起侧栏 | `B` |
| 新建 tab / 切到第一个 tab | `C` / `1` |
| 新建 space | `Shift+N` |
| 打开 Navigator 搜索和切换 | `G` |
| 跳到当前通知对应的 pane | `O` |
| 打开设置，选择主题 | `S` |
| 查看快捷键帮助 | `?` |
| 离开并保留 session | `Q` |

## 常见问题

**可以连接远端机器吗？**

可以。如果能通过 SSH 登录远端机器，并且远端已经启动了名为 `demo` 的 `hc` session，把下面的 `user@host` 换成你的 SSH 登录地址即可。

```sh
hertc --remote user@host --session demo
```

**需要先写配置文件吗？**

直接启动就能用。想自定义快捷键或侧栏时，可以编辑 `~/.config/herdr/config.toml`。hertc 与 herdr 共用这份配置，保存后会自动重新加载。

hertc 默认使用 Kitty 图像协议显示图片。外层 terminal 需要支持该协议并提供单元格像素尺寸。如果无法获取尺寸，可以在 `[ui]` 中设置 `graphics_cell_px`（例如 `"10x20"`，请按实际尺寸填写）。要关闭图片显示，设置 `graphics = "off"`。

**安装时提示 `hc` 版本过低怎么办？**

先运行 `hc update`，再重新执行安装命令。

## 致谢与许可

原版 [herdr](https://github.com/herdrdev/herdr) 的界面设计与交互来自 Herdr 团队。感谢他们的开源工作，让这次移植成为可能。

hertc 也沿用了 hc-tui 的部分代码。组件来源与许可见 [hc-tui](crates/hertc/NOTICE.hc-tui)、[hc-proto](crates/hc-proto/NOTICE) 和 [hc-vt](crates/hc-vt/NOTICE)。
