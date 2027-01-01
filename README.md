<a id="hertc"></a>

![hertc · 夜色中的桌面，一只猫望着分屏的 terminal](assets/cover.png)

<p align="center"><strong>一个终端界面，管理多个项目、Git worktree 和 AI 编程助手。</strong></p>

<p align="center">
  <a href="https://github.com/miko-mepro/HerTc/releases/latest"><img alt="最新发布版本" src="https://img.shields.io/github/v/release/miko-mepro/HerTc?label=release&color=4776b4"></a>
  <a href="https://github.com/miko-mepro/HerTc/actions/workflows/ci.yml"><img alt="public 分支构建状态" src="https://github.com/miko-mepro/HerTc/actions/workflows/ci.yml/badge.svg?branch=public"></a>
</p>

<p align="center">
  <a href="#安装">安装</a> · <a href="#第一次使用">快速上手</a> · <a href="#管理多个项目">多项目</a> · <a href="#跟进-ai-助手">AI 助手</a> · <a href="#常用快捷键">快捷键</a> · <a href="#个性化设置">配置</a> · <a href="#常见问题">常见问题</a>
</p>

**hertc** 将 [herdr](https://github.com/herdrdev/herdr) 的终端界面（TUI）移植到 [herdr-core](https://github.com/herdrdev/herdr-core)。hertc 负责侧栏、分屏和键盘交互，herdr-core（命令为 `hc`）在后台运行 terminal。离开界面后，只要后台服务和任务还在运行，你就能重新连接，继续工作。

| 想做什么 | 从这里开始 |
| --- | --- |
| 一边看服务日志，一边跑测试 | [搭建双栏布局](#第一次使用) |
| 同时处理两个分支，保留手头的修改 | [在侧栏管理 Git worktree](#在侧栏管理-git-worktree) |
| 找出哪个助手在等你回复 | [用 Navigator 筛选任务](#跟进-ai-助手) |
| 从大量输出中找到并复制报错 | [搜索与复制](#搜索与复制) |
| 从本机接回服务器上的任务 | [连接远端机器](#连接远端机器) |

## 安装

从 v1.1.1 起仅维护 Linux 和 Windows x64，macOS 停止更新，旧版本仍可在发行历史中查找。

选一条适合你系统的命令。安装器会自动识别架构，在替换程序前校验 SHA-256。已安装的用户可以直接查看[更新 hertc](#更新-hertc)。

### Linux

支持 Linux x86_64 和 ARM64。默认安装到 `~/.local/bin`。

```sh
curl -fsSL https://raw.githubusercontent.com/miko-mepro/HerTc/HEAD/distribution/install.sh | sh
```

### Windows

支持 Windows x64。在 Windows Terminal 中打开 PowerShell，运行以下命令。升级前请先退出 hertc。

```powershell
irm https://raw.githubusercontent.com/miko-mepro/HerTc/HEAD/distribution/install.ps1 | iex
```

默认安装到 `%LOCALAPPDATA%\Programs\hertc`。安装脚本会把 hertc 和 hc 所在目录加入当前 PowerShell 和用户 `Path`。如果已打开的 Windows Terminal 没有读到更新，请完全退出后重新打开。Git worktree 和 agent 集成需要 [Git for Windows](https://gitforwindows.org/) 提供的 `sh.exe`。hertc 会从 Git 的 `cmd` 目录定位 `bin\sh.exe`，也会查找默认安装目录和 `Path`。使用 Bash hook 的集成还需要对应的 agent 能执行 Bash 命令并访问 `/dev/tty`。

<details>
<summary>在 Windows x64 从源码构建</summary>

安装 Git for Windows、Visual Studio 2022 的 C++ 桌面开发工具和 Windows SDK、Rustup 及 Zig 0.16.0。使用仓库 `rust-toolchain.toml` 指定的 Rust，在仓库根目录的 PowerShell 中运行以下命令。

```powershell
git submodule update --init --recursive
rustup target add x86_64-pc-windows-msvc
$env:ZIG = (Get-Command zig.exe).Source
$env:RUSTFLAGS = '-C target-feature=+crt-static'
cargo build --release --locked --target x86_64-pc-windows-msvc -p hertc --bin hertc
.\target\x86_64-pc-windows-msvc\release\hertc.exe --version
```

构建脚本为主线程预留 16 MiB 栈空间。运行前请确认 `hc.exe` 在 Path 中。Git 和集成脚本使用 Git for Windows 的 shell，普通 terminal 仍可使用 PowerShell。

</details>

### 检查安装

```sh
hertc --version
hc --version
```

两条命令都应显示版本号。hertc 需要 `hc` 0.1.23 或更高版本。缺少 `hc` 时，安装脚本会调用 herdr-core 官方安装器。Windows 安装脚本检测到已有 `hc` 时会自动执行 `hc update`，更新失败会停止安装。Linux 上已有版本过低时，先运行 `hc update`，再重试安装。

<details>
<summary><strong>指定安装目录、固定版本或手动校验</strong></summary>

两个安装脚本都支持 `HERDC_INSTALL_DIR` 和 `HERDC_VERSION`。例如，在 Linux 上将 0.1.9 安装到 `~/bin`，可以运行以下命令。

```sh
curl -fsSL https://raw.githubusercontent.com/miko-mepro/HerTc/HEAD/distribution/install.sh \
  | HERDC_INSTALL_DIR="$HOME/bin" HERDC_VERSION=0.1.9 sh
```

手动下载时，打开[发行清单](https://github.com/miko-mepro/HerTc/blob/public/distribution/latest.json)，在 `assets` 中找到对应平台的 `url` 和 `sha256`。旧版本的文件和校验值在 `releases` 中。

[查看 Shell 脚本](distribution/install.sh) · [查看 PowerShell 脚本](distribution/install.ps1) · [查看更新说明](https://github.com/miko-mepro/HerTc/releases)

</details>

### 更新 hertc

从 `0.1.9 (fix)` 起，在 shell 中运行 `hertc update` 即可升级。原版 `0.1.9` 和更早版本的用户，请先重新运行一次上方的安装命令。

| 命令 | 作用 |
| --- | --- |
| `hertc update --check` | 查看当前版本和最新版本，不安装 |
| `hertc update` | 安装更新，包括同版本的修复 |
| `hertc update --force` | 即使已是最新版也重新安装，仍会跳过降级 |

更新前按 `Ctrl+B` → `q` 离开界面。更新命令通过 `curl` 下载对应平台的程序，校验 SHA-256 后替换当前可执行文件。运行 `hertc --version` 核对结果，再启动 hertc 接回 session。更新期间无需停止 core。如果提示 hc 版本过低，先运行 `hc update`。

## 第一次使用

![hertc 中的 shop 项目。左侧列出三个 space，当前 tab 左边显示服务日志，右边显示测试结果。](assets/hertc.png)

<p align="center"><sub>在 shop 中并排查看服务日志和测试结果。切到 website 时，服务仍会继续运行。</sub></p>

进入项目目录，用 hertc 连接一个名为 `demo` 的 session。本地 core 没有运行时，hertc 会先启动它。

**Linux**

```sh
hertc --session demo
```

**Windows PowerShell**

```powershell
hertc --session demo
```

也可以先手动启动 core，再连接：

```sh
HC_SESSION=demo hc server start
hertc --session demo
```

按首次启动提示进入 terminal。接下来用一个提供 `dev` 和 `test` 脚本的 Node.js 项目演示。其他项目可以换成自己的启动和测试命令。

> [!TIP]
> 默认前缀键是 <kbd>Ctrl</kbd> + <kbd>B</kbd>。看到 `Ctrl+B` → `v` 时，先同时按下 Ctrl 和 B，松开后再按 v。按 `Esc` 可以取消。

1. 在当前 pane 运行 `npm run dev`，等服务启动。
2. 按 `Ctrl+B` → `v` 左右分屏。左边继续显示服务日志，在右边运行 `npm test`。
3. 按 `Ctrl+B` → `z` 放大当前 pane，查看完整的报错。再按一次同样的组合键恢复分屏。
4. 按 `Ctrl+B` → `Tab` 切回服务日志，对照刚才的请求和测试结果。

### 离开并重新连接

按 `Ctrl+B` → `q` 离开界面（detach），保留运行中的任务。稍后打开一个新窗口，直接连接同一个 session。

```sh
hertc --session demo
```

如果只想暂时离开，请按 `Ctrl+B` → `q`。`Ctrl+B` → `x` 会关闭当前 pane。

### 连接远端机器

如果任务跑在另一台机器上，先确认你能通过 SSH 登录，并且远端已经启动了对应的 `hc` session。将 `user@host` 和 `demo` 换成实际地址和 session 名称，在本机运行以下命令。

```sh
hertc --remote user@host --session demo
```

`--remote` 需要与 `--session` 一起使用。声音和桌面通知会在运行 hertc 的本机发出。

## 管理多个项目

假设你在调试 `shop` 的结账流程，同时要维护 `website`。可以按项目、任务和需要同时看到的输出安排界面。

| 层级 | 怎么用 | 示例 |
| --- | --- | --- |
| **space** | 在侧栏按项目分组 | `shop` 和 `website` 各占一个 space |
| **tab** | 在同一项目中切换任务 | `preview` 看运行结果，`review` 做代码审查 |
| **pane** | 在同一个 tab 中并排操作 | 左边运行 `git diff`，右边让助手审查改动 |

按 `Ctrl+B` → `Shift+N` 新建 space。回到 `shop` 后，按 `Ctrl+B` → `c` 新建 tab，再按 `Ctrl+B` → `Shift+T` 将它命名为 `review`。

在侧栏中可以上下拖动 space 调整顺序。项目名太长时，拖动侧栏边缘加宽，名称会随可用宽度重新显示。

### 打开聚焦 pane 的目录

展开侧栏，左键单击左下角与 `«` 同行的 **Folder**（``）。系统资源管理器会打开松开鼠标时聚焦 pane 的工作目录。切换 pane、tab 或 space 后，下一次点击会使用新聚焦 pane 的目录。

例如，在 `/repo/shop` 执行 `cd docs` 后点击 Folder，会打开 `/repo/shop/docs`。执行 `cd ..` 后再次点击，会打开 `/repo/shop`。在 worktree 的 `/repo/feature/src` 中点击，会直接打开这个子目录。

hertc 优先使用该 terminal 报告的非空 `foreground.cwd`，否则使用同一 terminal 的启动目录 `cwd`。目录无效时会在状态行提示原因，不会改用 space 的创建目录。

Folder 只打开能确认属于本机的目录。远程 endpoint、受管 machine、断线或目录归属不明时，单击变暗的图标可在状态行查看原因。

Folder 的点击区域为左下角 2×2 区域，图标仍只占一格，画在区域最下一行（与 `«` 同行、左侧留一列）。鼠标移到区域内任意一格，图标都会高亮；在区域内按下并释放（不要求同一格）触发一次。底部能为 2×2 区域预留两行、在按钮区域与 `«` 之间留出一列空白，且预留后 agent 正文至少还有两行时，才会显示 Folder。折叠、隐藏侧栏或使用单列布局时，图标隐藏。建议为外层 terminal 选用 Nerd Font Mono。hertc 测得字形宽度不是一列时会显示 `F`，无法自动识别字体缺字。

### 在侧栏管理 Git worktree

想临时修一个紧急问题，又想保留当前目录里的修改？在宽屏侧栏右键点击 Git 项目的 space，选择 **New worktree**，为另一个分支准备独立目录。已有 checkout 时，选择 **Open worktree...** 打开它。

| 右键位置 | 菜单项 | 效果 |
| --- | --- | --- |
| 父行 | **Collapse** / **Expand** | 收起或展开该组 worktree |
| 父行 | **Close group** | 只有一个父项时可用，关闭整组 space，保留磁盘上的 checkout |
| 子项 | **Delete worktree checkout...** | 确认后删除磁盘上的 checkout |

> [!WARNING]
> 如果只是想让侧栏更简洁，选 **Collapse**。删除 checkout 前，请先检查该目录里有没有需要保留的修改。

### 在窄屏上切换项目

<p align="center"><img src="assets/spaces.png" width="508" alt="switch 菜单列出 shop、website 和 notes，shop 下方标有当前 tab preview。"></p>

默认宽度不超过 64 列时，点击顶部的 **switch**，或按 `Ctrl+B` → `w` 打开切换菜单。每个项目名下方会显示当前 tab。宽屏下，同一快捷键会在侧栏中选择 space。

## 跟进 AI 助手

让 Codex 在 `shop` 的 `review` 里审查改动，然后切到 `website`。侧栏的 **agents** 会列出识别到的助手及其状态。宽屏展开侧栏处于 `grouped` 模式时，**agents** 按 `space` 一层分组（两行组头展示聚合状态与按优先级汇总的状态数量，组内子项保持紧凑单行），默认仅展开当前 `space`（切换 `space` 自动收敛并定位），左键点击组头可手动展开或收起；切到 `priority`、`compact` 侧栏或单列布局时保持平铺。

<p align="center"><img src="assets/notification.png" width="348" alt="codex needs attention，位置为 shop · review · 1。"></p>

看到 `codex needs attention` 时，第二行告诉你任务在哪个 space、tab 和 pane。趁通知还在，按 `Ctrl+B` → `o` 就能直接跳过去。

**错过了通知？** 按 `Ctrl+B` → `g` 打开 **Navigator**，按 `b` 只看等待处理的任务，选中目标后按 `Enter`。以下按键在 Navigator 内直接使用。

| 按键 | 显示内容 |
| --- | --- |
| `/` | 输入项目名、Git 分支或 pane 名称搜索 |
| `b` / `w` | 等待处理（blocked）或正在工作（working） |
| `i` / `d` | 空闲（idle）或已完成（done） |
| `a` | 清除搜索和筛选，显示全部 |

<details>
<summary><strong>为助手启用集成 · 17 个内置选项</strong></summary>

按 `Ctrl+B` → `s` 打开设置，用 `Tab` 切到 **integrations**。选择需要的助手，按界面提示安装集成，再重新启动对应的助手。

在 Windows 上，如果前台进程显示为 PowerShell，hertc 还会根据当前 terminal 上报的 `app` 识别 agent。已安装旧版 Pi 或 OpenCode 集成的用户，请在设置中更新集成并重启对应的 agent。OpenCode 优先使用 `OPENCODE_CONFIG_DIR`，其次是 `XDG_CONFIG_HOME` 下的 `opencode` 目录，默认使用 `~/.config/opencode`。

内置集成标识包括 `claude`、`codex`、`copilot`、`cursor`、`opencode`、`pi`、`omp`、`devin`、`droid`、`kimi`、`kilo`、`hermes`、`qodercli`、`qwen`、`mastracode`、`antigravity-cli` 和 `grok`。

</details>

## 搜索与复制

日志滚出屏幕后，按 `Ctrl+B` → `[` 进入 **copy mode**。例如，要复制包含 `ERROR` 的一整行，可以这样操作。

1. 按 `/`，输入 `ERROR`，按 `Enter` 确认搜索。
2. 在目标行按 `Shift+V` 选中整行。只想选一部分时，按 `v` 开始选择，再移动光标。
3. 按 `y` 复制并退出。要放弃选择，按 `Esc` 清除选区，再按 `q` 退出。

默认也可以用鼠标拖选，松开后自动复制。剪贴板写入使用 OSC 52，需要外层 terminal 支持并允许该操作。

## 常用快捷键

先按 <kbd>Ctrl</kbd> + <kbd>B</kbd>，松开后再按表中的键。按 `Ctrl+B` → `?` 打开帮助，按 `/` 查找操作。

| 范围 | 操作 | 前缀之后按 |
| --- | --- | --- |
| space | 新建 / 重命名 / 切换 | `Shift+N` / `Shift+W` / `w` |
| worktree | 新建 | `Shift+G` |
| tab | 新建 / 重命名 | `c` / `Shift+T` |
| tab | 上一个 / 下一个 / 按序号切换 | `p` / `n` / `1` 至 `9` |
| pane | 左右分屏 / 上下分屏 | `v` / `-` |
| pane | 焦点向左、下、上、右移动 | `h` / `j` / `k` / `l` |
| pane | 下一个 / 上一个 | `Tab` / `Shift+Tab` |
| pane | 放大或恢复 / 调整大小 | `z` / `r` 后按方向键，回车完成 |
| pane | 重命名 / 关闭 | `Shift+P` / `x` |
| 输出 | 进入 copy mode / 用编辑器打开历史输出 | `[` / `e` |
| 导航 | 展开或收起侧栏 / 打开 Navigator | `b` / `g` |
| 通知 | 跳到通知对应的 pane | `o` |
| 设置 | 打开设置 / 重新加载配置 | `s` / `Shift+R` |
| session | 离开并保留任务 | `q` |

## 个性化设置

按 `Ctrl+B` → `s` 打开设置。用上下键选择主题，按 `Enter` 应用。按 `Tab` 切换页面，可以调整界面语言、状态标记、声音、通知和助手集成。

<p align="center"><img src="assets/theme.png" width="680" alt="设置中的 theme 页面，当前选择 catppuccin。"></p>

界面文字支持简体中文和 English。没有写 `ui.language` 时按 `LANG` 判定，以 `zh` 开头用简体中文，其余用 English；想固定语言时在设置的 **language** 页选择，或直接写配置：

```toml
[ui]
language = "zh-Hans"
```

### 自定义选区颜色和快捷键

hertc 和 herdr 共用 `~/.config/herdr/config.toml`。设置了 `XDG_CONFIG_HOME` 时，路径为 `$XDG_CONFIG_HOME/herdr/config.toml`。保存后 hertc 会自动重新加载。

下面的示例使用 `tokyo-night` 主题，将选区底色改成灰色，关闭鼠标拖选后的自动复制，并为打开已有 worktree 设置快捷键。已有同名配置段时，只需合并其中的键。

```toml
[theme]
name = "tokyo-night"
auto_switch = false

[theme.custom]
selection_bg = "#606063"

[ui]
copy_on_select = false
mobile_width_threshold = 64

[keys]
open_worktree = "prefix+shift+o"
```

`selection_bg` 也会影响侧栏导航时的选中行。关闭自动复制后，仍可在 copy mode 中按 `y` 复制。示例中的 `prefix+shift+o` 对应 `Ctrl+B` → `Shift+O`。

### 关闭自动启动 core

hertc 启动时如果本地 core 没有运行，会先执行 `hc server start` 再连接。使用 `--remote` 或已选远端机器时不会启动远端的 core。要关闭这个行为，在配置文件顶层加入：

```toml
autostart = false
```

关闭后，core 未运行时会直接报告会话不可达。

### 关闭自动检查更新

TUI 默认在启动后通过 `curl` 读取 GitHub 上的[发行清单](https://raw.githubusercontent.com/miko-mepro/HerTc/public/distribution/latest.json)，每 24 小时最多自动检查一次。发现新版时，从全局菜单打开 **update ready** 查看更新说明。只有手动运行更新命令才会下载程序。

要关闭后台检查，在 `~/.config/herdr/config.toml` 的第一个配置段之前加入以下设置，下次启动生效。手动更新命令仍然可用。

```toml
update_check = false
```

## 在桌面端离线时共享结构

同一 core 和 session 上，hertc 会在后台更新 `herdr-app` doc。普通 space、tab 和 pane 的创建、显式命名、顺序、split、swap、比例和关闭结果都能同步。操作先在本地生效，其他客户端稍后看到结果。焦点、zoom 和临时命令 pane 留在本地。

新建 terminal 沿用 `herdr.space` 和 `herdr.tab`。归属确认后，`where` 显示为 `BookuAI / dev` 或 `hertc / 2`。未命名的 space 在共享 doc 中保持空名。hertc 按首个 pane 所在项目显示，herdr-mobile 可按当前目录显示，home 可能显示为 `~`。要让两端使用相同的名字，可以显式命名 space 和 tab。

共享写入失败时查看状态行。遇到同一字段冲突，先核对最新名字或布局，再决定是否重新编辑。连接中断时，已提交但未确认的操作保存在 `hertc.state`。正常退出最多等 2 秒，若仍有待同步项，重新连接原 core 和 session 即可继续。文档格式或容量错误需先解决，避免用旧备份覆盖共享 doc。同一 session 的 hertc 实例应一起升级。

## 常见问题

### 安装成功后找不到 hertc 或 hc

在 Linux 的当前窗口运行以下命令。如果有效，将它加入 shell 启动配置，让新窗口也能找到程序。

```sh
export PATH="$HOME/.local/bin:$PATH"
```

在 Windows 上，检查用户 `Path` 是否包含实际安装目录，然后重新打开 PowerShell。默认目录分别是 `%LOCALAPPDATA%\Programs\hertc` 和 `%LOCALAPPDATA%\Programs\herdr-core`。

### 为什么图片没有显示

hertc 默认使用 Kitty 图像协议。先确认外层 terminal 支持该协议。如果无法获取单元格像素尺寸，在 `[ui]` 中加入 `graphics_cell_px = "10x20"`，将示例值换成实际的宽和高。要关闭图片显示，设置 `graphics = "off"`。

### 如何查看本次更新

从全局菜单打开 **what's new** 查看本地保存的更新说明。也可以浏览 [GitHub Releases](https://github.com/miko-mepro/HerTc/releases)。

## 社区

感谢 [LINUX DO](https://linux.do/) 社区。

## 致谢与许可

感谢 Herdr 团队开源 [herdr](https://github.com/herdrdev/herdr) 和 [herdr-core](https://github.com/herdrdev/herdr-core)。hertc 沿用了 herdr 的界面设计与交互，以及 hc-tui 的部分代码。

组件来源与许可见 [hc-tui](crates/hertc/NOTICE.hc-tui)、[hc-proto](crates/hc-proto/NOTICE) 和 [hc-vt](crates/hc-vt/NOTICE)。本文配图基于 hertc 界面制作，项目名、命令输出和通知均为示例。

<p align="center"><a href="#hertc">回到顶部 ↑</a></p>
