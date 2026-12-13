# hertc

基于 [herdr-core](https://github.com/followcat/herdr-core)（命令 `hc`）的终端工作区 TUI。

herdr 自带的界面把结构、布局、agent 识别、git 与通知都放在服务端；herdr-core 只保留终端原语（PTY、VT、流、事件、文档）。本项目把 herdr 的服务端投影职责搬到客户端：一个独立的 Rust TUI，用 core 做终端引擎，自己维护 space / tab / pane 结构、渲染、输入与配置。

## 现状

结构编排到交互式运行已可用：多 space / tab / pane，分屏、切换、缩放、关闭，断线重连，多实例结构收敛，键位与主题配置及热重载。agent 识别与状态：按前台进程判定 22 个 agent，按随代码发布的 manifest 判定工作中 / 等人 / 空闲，侧栏、tab bar 与状态行显示与聚合。侧栏分 space 区与 agent 区两段：space 区每个 space 一组行，agent 区每个 pane 一组行且跨全部 space；每组的行与 token 由 `[ui.sidebar.spaces]` / `[ui.sidebar.agents]` 的 `rows` 决定，token 可选状态标记与状态词、机器前缀、space、tab、pane、agent、终端标题、分支与领先/落后，并能带 `fg`/`bold`/`dim` 与按值生效的 `rules`（命中隐藏或改色）。`$<名字>` 是自定义 token，值取该 pane 终端的 core 标签：`pi` 与 `opencode` 装了 integration 后每轮把上下文用量写进 `context`（前者百分比、后者已用/上限），`claude` 与 `codex` 只保留通道。git 状态：在 pane 的 cwd 所属机器上只读探针取分支与领先/落后上游，tab bar 显示聚焦 tab 的压缩形，侧栏的 `branch`/`git_status` 与状态行显示聚焦 pane 的同源事实。worktree：`ctrl+b shift+g` 按分支名新建并落到 checkout；列出现有 checkout 与删除 worktree 分别是 `open_worktree` 与 `remove_worktree` 两个动作，上游没有默认键，本仓库也不设（见下文键位），需要在配置里绑定。删除先判脏，脏则要求再确认一次才强制；强制删除先结束该 checkout 的终端并保留 pane，失败后在仍有效的 pane 中重建终端。删除成功后关闭仍归属该 checkout 的 space。命令都在仓库所属机器上执行。

通知与声音：agent 在后台 tab 里等人或完成时按 `ui.toast.delivery` 四档投递，`herdr` 档在内容区画 toast 卡片，`terminal` 档写外层终端的通知序列，`system` 档调桌面通知；`ui.sound` 在后台 agent 状态变化时播放内嵌声音。卡片队列最多一条可见加 8 条排队，`prefix+o` 跳到当前卡片对应的 pane。复制成功在内容区显示 2 秒的反馈卡片，位置由 `[ui.toast.clipboard]` 决定。

Settings 的 Integrations 节按上游顺序逐行列出全部 17 个内置 target（`pi`、`omp`、`claude`、`codex`、`copilot`、`devin`、`droid`、`kimi`、`opencode`、`kilo`、`hermes`、`qodercli`、`qwen`、`cursor`、`mastracode`、`antigravity-cli`、`grok`）在目标机器上的安装状态（`not installed` / `up to date` / `outdated`）与可用性，`enter` 处理可用但未安装或已过期的 targets，`u` 确认后卸载高亮 target。安装对象是聚焦 pane 所属终端地址里的那台机器（`box/t7` 是 `box`，无前缀即本机），路径与 `command -v` 都在那台机器上求值，文件读写走 core 的 `file.read`/`file.write`/`file.edit`。装的是各 agent 的 hook 或进程内插件/扩展：在 `OSC7577_TOKEN` 存在时按该 agent 真实的续用命令写 `OSC 7577` 恢复指令，core 重启后按它拉起同一个会话；`pi`、`omp`、`opencode`、`kilo`、`hermes`、`kimi`、`mastracode` 另外按 `OSC 7501` 上报 `working`/`blocked`/`idle`，其余 10 个只报会话沿用屏幕判定。安装对之后启动的 agent 生效，已跑着的 agent 要重启才带上 hook。

尚未发布的是托管地址本身：`distribution/install.sh` 里的默认 manifest 基址与 `v0.1.0` Release 需要先确认远端仓库 URL（见下文「安装」）。第三方 plugin 宿主不在本仓库范围。


## 架构

```
hertc (二进制 + 编排 + 渲染 + 输入 + 配置)
   │
   ├── hertc-engine ── hc-proto ── herdr-core（hc server，JSON-RPC over Unix socket / ssh）
   │                     └ hc-vt ──── libghostty-vt（VT 解析与编码）
   └── ratatui + crossterm（终端绘制与原始输入）
```

- **结构权威在客户端**：结构以 JSON 存在 core 的命名文档 `hertc.state` 中，写入带版本号做 CAS，冲突时重读 → 重放 → 重试；多个 TUI 实例通过文档事件收敛。
- **core 只负责内容**：每个 pane 对应一个 core 终端，字节经 attach 流进客户端 VT 解析器，再画到 ratatui 缓冲区。
- **依赖方向单向**：`hertc-engine` 只依赖 `hc-proto`、`serde_json`、`tokio`，不含任何 UI 库；结构状态只由 `workspace::State` 持有。

| 目录 | 内容 |
|---|---|
| `crates/hertc` | 结构模型与操作、结构文档、渲染、输入、配置、`app` 编排、`main` 事件循环 |
| `crates/hertc-engine` | 会话连接、终端 RPC、attach 流、事件订阅、文档 CAS、退避重连 |
| `crates/hc-proto` | vendored 协议底座（来源见 [`crates/hc-proto/NOTICE`](crates/hc-proto/NOTICE)） |
| `crates/hc-vt` | vendored VT 底座，从 `vendor/ghostty` 构建 `libghostty-vt`（来源见 [`crates/hc-vt/NOTICE`](crates/hc-vt/NOTICE)） |

## 与 herdr-app 的关系

TUI 读取 herdr 桌面 app 维护的 `herdr-app` 文档，把其中 app 拥有的 space、tab、pane 与布局采纳进本地结构；该文档只读，TUI 不写它。对象归属按 id 命名空间判定：`sp`/`tb`/`p` + 32 位十六进制的 space/tab/pane 归 app，其余归 TUI。布局按 `row`/`column` 与 `size.weight` 折成二叉 split，`floating` 并入所属 tab；只有 core inventory 里存活的终端进入结构。

关系是单向的：TUI 新建的 space、tab、pane 不会出现在 app 里，本地结构文档 `hertc.state` 是 TUI 对象的唯一真相源。`herdr-app` 文档事件在 100 ms 去抖窗口内合并后触发一次重新采纳，启动时先采纳一次；读取失败保留上一次结构并在状态行报出。

在 TUI 里重命名 app 拥有的 space 或 tab 时，名字写本地 `hertc.state` 的 `adoptions`，不改 `herdr-app` 文档；app 之后再改名不覆盖本地名字。app 对其拥有对象的布局改动会覆盖 TUI 对同一对象的改动。

## 安装

发布后是一条命令：

```sh
curl -fsSL https://raw.githubusercontent.com/miko-mepro/HerTc/HEAD/distribution/install.sh | sh
```

- 只产出 `linux-x86_64` 的静态二进制 `hertc-linux-x86_64`；其他操作系统或架构直接报错并列出支持的平台，不做近似替代。
- 装到 `${HERDC_INSTALL_DIR:-$HOME/.local/bin}/hertc`；目标已存在即为原地升级。`HERDC_VERSION=<版本>` 装 `distribution/latest.json` 的 `releases` 里记录的历史版本。
- 需要 herdr-core：`hc --version` 低于 manifest 的 `core_min_version` 时打印 `hc update` 并以非零退出；完全没有 `hc` 时先执行 herdr-core 的官方安装脚本。
- 安装目录不在 `PATH` 时只打印提示，不修改任何 shell 配置。
- 安装或升级成功后把 release notes 与公告写到 `$XDG_STATE_HOME/hertc/`（未设置时为 `~/.local/state/hertc/`），TUI 从那里读取，不联网。
- `hertc --version` 打印安装到的版本。

托管地址是 `https://raw.githubusercontent.com/miko-mepro/HerTc/HEAD/distribution`（`distribution/install.sh` 与 `distribution/latest.json` 走 raw，二进制资产走该仓库的 Release）。用 `HERDC_RELEASES_URL` 可整体换镜像或指向本地目录演练：

```sh
HERDC_RELEASES_URL=file:///path/to/mirror sh distribution/install.sh
```

## 构建

```sh
git submodule update --init --depth 1
./scripts/toolchain.sh cargo build --workspace
```

工具链装在仓库内（`.tools/`），不写用户目录：

- `scripts/toolchain.sh` 按 `rust-toolchain.toml` 把 Rust 装到 `.tools/rustup`，按 `.zig-version` 把 Zig 装到 `.tools/zig-<版本>`，并把二者加入本次命令的 `PATH`。
- `CARGO_TARGET_DIR` 默认 `~/.cache/hertc-target`。仓库可能位于 fuseblk 卷，Zig 构建的原子重命名在那里不可用。
- Zig 拉取构建依赖需要直连网络；经不透明的 HTTP 代理会以连接中断失败。

`vendor/ghostty` 是固定到 `1e5cdb8` 的 git submodule。CI 见 [`.github/workflows/ci.yml`](.github/workflows/ci.yml)，tag 触发的发布流程见 [`.github/workflows/release.yml`](.github/workflows/release.yml)。

## 运行

先启动一个 core 会话，再连接：

```sh
HC_SESSION=demo hc server start
./scripts/toolchain.sh cargo run -p hertc -- --session demo
```

- `--remote <ssh 目标>` 经 `ssh <目标> hc connect` 连远端 core，必须与 `--session` 同用。
- 用 `hertc machine add <ssh 目标> --remote-session <名称>` 登记已启动的远端 core。可以用 `--label` 指定标签。`hertc machine list` 显示各项的 `ProfileId`，用 `hertc machine select <ProfileId|local>` 选择下次无参数启动的 endpoint。显式 `--session` 连接单一会话。
- 连接失败、协议代不符或 core 未声明必需特性时以退出码 1 报错，不做降级解析。
- 标准输出接到管道或 CI 时，hertc 完成 `hello` 握手后打印连接信息和 attach 首帧说明，随后退出 0。此入口可用于检查空 session。

## 键位

前缀键默认 `ctrl+b`。按前缀键后第二键触发下表动作；前缀键两次把前缀键本身发给聚焦终端，`esc` 取消。动作名与默认键取 herdr 的 `KeybindAction` 与 `Keybinds`。

| 键 | 动作 | 动作名 |
|---|---|---|
| `h` `j` `k` `l` | 焦点左 / 下 / 上 / 右 | `focus_pane_left` `focus_pane_down` `focus_pane_up` `focus_pane_right` |
| `shift+h` `shift+j` `shift+k` `shift+l` | 与方向相邻的 pane 交换 | `swap_pane_left` `swap_pane_down` `swap_pane_up` `swap_pane_right` |
| `tab` `shift+tab` | 循环切换到下一个 / 上一个 pane | `cycle_pane_next` `cycle_pane_previous` |
| `p` `n` | 上一个 / 下一个 tab | `previous_tab` `next_tab` |
| `1`…`9` | 按编号切 tab | `switch_tab` |
| `c` `shift+t` `shift+x` | 新建 / 重命名 / 关闭 tab | `new_tab` `rename_tab` `close_tab` |
| `shift+n` `shift+w` `shift+d` | 新建 / 重命名 / 关闭 space | `new_workspace` `rename_workspace` `close_workspace` |
| `v` `minus` | 左右 / 上下分屏 | `split_vertical` `split_horizontal` |
| `x` | 关闭焦点 pane | `close_pane` |
| `shift+p` | 重命名焦点 pane | `rename_pane` |
| `[` | 进入 copy mode | `copy_mode` |
| `o` | 跳到可见通知对应的 pane | `open_notification_target` |
| `z` | 切换 zoom | `zoom` |
| `r` | 进入调整模式 | `resize_mode` |
| `b` | 展开 / 收起侧栏 | `toggle_sidebar` |
| `g` | 打开 Navigator | `goto` |
| `shift+g` | 新建 worktree | `new_worktree` |
| `shift+r` | 重载配置 | `reload_config` |
| `q` | 退出（core 的会话与终端保留） | `detach` |
| `?` | 打开键位帮助 | `help` |
| `s` | 打开 Settings 的 Theme 节 | `settings` |

调整模式内 `h` `j` `k` `l` 与四个方向键改变聚焦 pane 相邻的分割比例，`esc`、`enter` 或再按 `resize_mode` 的绑定键退出；模式条显示 `RESIZE`。

Navigator 初始选中当前 pane。`/` 搜索当前 core 的 space 与 pane，`b`、`w`、`i`、`d` 分别筛选 blocked、working、idle、done，`a` 清除搜索和筛选。上下键或 `j`、`k` 移动一行，左右键跨 space，`ctrl+u`、`ctrl+d` 移动八行。`enter` 或点击行跳转，`esc` 退出搜索编辑或关闭浮层。`keys.goto` 支持覆盖和 `unset`。

copy mode 用 `h` `j` `k` `l` 与方向键移动光标，`pageup` `pagedown` 与 `ctrl+b` `ctrl+f` `ctrl+u` `ctrl+d` 翻页，`g` `G` 到历史首末，`0` `^` `$` 到行首、首个非空白与行尾，`w` `b` `e` `W` `B` `E` 按词与大词移动，`{` `}` 按段落移动；`v` 或 `space` 起字符选区、`V` 起整行选区，`y` 或 `enter` 复制并退出，`q` 退出，`esc` 先清掉选区与查询、再按一次退出；`/` `?` 搜索，`n` `N` 重复。模式条显示 `COPY` 与当前可用键，搜索时显示方向标记、查询与光标。退出后该 pane 回到进入前的滚动位置。

键位帮助浮层按当前键位表生成 `global`、`workspaces / tabs`、`panes` 三组：`/` 进入过滤，搜索态下 `esc` 退回列表（清空查询）、`enter` 关闭，非搜索态下 `j` `k`、方向键、`pageup` `pagedown`、`home` `end` 滚动，`esc`、`enter` 或 `?` 关闭；鼠标滚轮每次 3 行，拖动右侧滚动条滚动，点击框外关闭。

Settings 的 `Tab` 与 `Shift+Tab` 在 Theme、Indicators、Sound、Toast、Integrations 间切换。方向键选择项目，`enter` 应用，`esc` 关闭。Theme 随选中项预览，确认后写入配置并关闭 Settings。Integrations 支持 `j`、`k` 选行，`enter` 处理推荐项，`u` 请求确认后卸载。浮层打开期间按键与鼠标只作用于浮层。

关闭 space、space 里最后一个 tab 或最后一个 tab 的唯一 pane 前，确认框会显示 space 名称与 pane 数。按 `enter` 复核关闭范围并提交，按 `esc` 回到原焦点。范围变化时可重新发起关闭。部分终端结束失败时，状态行显示实际结果，仍存活且归属有效的终端可恢复原引用。`ui.confirm_close = false` 关掉确认。

上游没有默认键的动作本仓库也不设：`open_worktree`、`remove_worktree`、`move_tab_previous`、`move_tab_next`、`previous_workspace`、`next_workspace`、`switch_workspace`、`resize_pane_left`、`resize_pane_down`、`resize_pane_up`、`resize_pane_right`、`last_pane`。它们的动作名照常可用，需要时在配置里绑定。

`ctrl+b shift+g` 打开创建浮层。直接输入即可替换预填的 `worktree/...` 分支名。输入 `feat/login` 时，checkout 路径的末段显示为 `feat-login`。按 `enter` 创建并打开。

在 `open_worktree` 列表中按 `/` 或点击搜索区可筛选分支、路径或状态。用方向键、`ctrl+n`、`ctrl+p` 或滚轮移动，用 `enter` 或点击某一行打开。`open` 表示已有 space，`root` 表示主 checkout。列表也标出 `detached`、`bare`、`prunable` 和 `locked`。列表保留 Git 给出的路径，`open` 按目标 machine 上解析出的物理目录匹配。按 `enter` 时会再次复核。符号链接改指其他 checkout 或所选目录已变成普通子目录时，浮层显示原因，焦点留在原 space。

不在键位表里的按键与粘贴原样转发给聚焦终端，编码方式由该终端当前的键盘 / 括号粘贴 / 鼠标协议决定。鼠标点击聚焦 pane，拖动分割线调整比例，在未上报鼠标的程序上拖拽选中文本、双击选词，拖到 pane 上下边缘会自动滚动；`ui.copy_on_select` 打开时选中即复制到剪贴板，复制成功时内容区短暂显示反馈卡片。终端请求鼠标上报时改为转发。pane 里的程序自己发出的 OSC 52 复制请求同样写进剪贴板。浮层打开时按键与鼠标都只作用于浮层。鼠标上报始终开启：拖动浮层滚动条滚动正文，需要外层终端自身选中文本时用它自己的旁路手势。

pane 的历史输出可以回看：滚轮在未上报鼠标的程序上滚动该 pane 的视图（每次 `ui.mouse_scroll_lines` 行，默认 3），滚轮轨迹朝上时先聚焦命中的 pane；`pageup` / `pagedown` 在普通 shell 里整页滚动且不下发给程序。pane 右侧固定留一列画滚动条，有历史时显示轨道与滑块，点轨道跳转、拖滑块连续滚动。滚轮落在 alternate screen 的程序上时转成上/下方向键，落在已上报鼠标的程序上时按原样转发。任何发给该 pane 的按键、粘贴与鼠标按键事件都会把视图放回贴底，之后继续跟随新输出。调整分屏或终端尺寸时，pane 保留离底部的行数，超出新历史范围时显示最早一行。`ui.pane_scrollbars = false` 关掉滚动条并让内容占满 pane 宽度。

## 配置

读取 `$XDG_CONFIG_HOME/herdr/config.toml`（默认 `~/.config/herdr/config.toml`），与 herdr 共用同一份文件；文件不存在时用内置默认值，且不会创建文件。配置项覆盖内置默认值，会话名由 `--session` 或 `HC_SESSION` 单独给出。改动按 mtime 轮询热重载，无效配置保留上一份并在状态行提示。

```toml
[keys]
prefix = "ctrl+b"          # 前缀键；也可以写成 ["ctrl+b", "ctrl+g"]
new_tab = "prefix+c"       # prefix+ 是前缀触发，不带 prefix+ 是直连
switch_tab = "prefix+1..9" # 1..9 一次展开为九个绑定
close_tab = ["prefix+shift+x", "prefix+x"]  # 一个动作可以绑多个键

[theme]
accent = "#78b4ff"       # 接受 #rrggbb 与 ANSI 颜色名
background = "#101218"
foreground = "#dcdfe4"
border = "#464c5a"
status = "#969caa"
surface_dim = "#1e212a"  # pane 滚动条的轨道（未聚焦）
overlay0 = "#565c6c"     # 滚动条滑块（未聚焦）与轨道（聚焦）
overlay1 = "#969caa"     # 滚动条滑块（聚焦）
selection_bg = "#20242c" # 选区统一底色；缺省由 background 向白或黑混合派生

[ui]
sidebar_min_width = 80          # 低于此宽度隐藏侧栏；0 表示不看宽度
prompt_new_tab_name = true      # 新建 tab 前先问名字
prompt_new_workspace_name = false  # 新建 space 前先问名字
confirm_close = true            # 关 space / 最后一个 tab / 最后一个 pane 前确认
pane_scrollbars = true          # pane 右侧留一列画滚动条
mouse_scroll_lines = 3          # 滚轮一格滚动多少行
copy_on_select = true           # 鼠标拖拽或双击选中后立即复制
graphics = "off"                # ui.graphics：off（缺省）| kitty，呈现 pane 里的 kitty 图像
graphics_cell_px = "10x20"      # ui.graphics_cell_px：可选的单元格像素尺寸；缺省时取宿主终端确认的尺寸

# [ui.sidebar.spaces]           # 侧栏 space 区；缺省两行见下
# rows = [["state_icon", "workspace"], ["branch", "git_status"]]
# row_gap = 0                 # 相邻 space 的行组之间空的行数
#
# [ui.sidebar.agents]           # 侧栏 agent 区；缺省两行见下
# rows = [["state_icon", "machine", "workspace", "tab"], ["agent"]]
# row_gap = 0
# [ui.sidebar.agents.rows_by_agent]
# opencode = [["state_icon", "agent", "$context"]]

[ui.toast]
delivery = "off"            # off / herdr / terminal / system；旧写法 ui.toast.enabled 布尔
delay_seconds = 1           # 投递前等待的秒数，0..3600
[ui.toast.herdr]
position = "bottom-right"   # top-left / top-right / bottom-left / bottom-right
[ui.toast.clipboard]
enabled = true              # 复制成功是否显示反馈卡片
position = "bottom-center"  # 四角加 top-center / bottom-center

[ui.sound]
enabled = true              # 后台 agent 状态变化时是否发声
# path = "sounds/notify.mp3"  # 也可用 done_path / request_path 分开指定；相对路径按配置文件目录解析
# [ui.sound.agents]
# claude = "off"            # default / on / off，缺省跟随 enabled

[advanced]
scrollback_limit_bytes = 10000000   # 每个 pane 保留的历史字节上限，别名 scrollback_lines

[worktrees]
directory = "~/worktrees"  # 新建 checkout 的目录，`~` 由仓库所属机器展开
```

侧栏的行与 token：`rows` 是行数组，每行最多 16 个 token，最多 16 行；space 行可用 `state_icon`、`state_text`、`workspace`、`branch`、`git_status`，agent 行可用 `state_icon`、`state_text`、`machine`、`workspace`、`tab`、`pane`、`agent`、`terminal_title`、`terminal_title_stripped`。token 也可以写成表格形式带样式与规则：

```toml
[ui.sidebar.agents]
rows = [["state_icon", "agent", { token = "$context", rules = [{ gt = 80, fg = "#ff0000" }, { lt = 20, fg = "#00aa00" }] }]]
```

`fg` 取 `#RGB` 或 `#RRGGBB`，`bold` / `dim` 取布尔；`rules` 最多 16 条，每条恰好一个 `equals` / `contains` / `starts_with` / `gt` / `lt`，可带 `ignore_case` 与 `fg` / `bold` / `dim` / `hide`，按书写顺序首条命中生效。`state_icon` 与 `git_status` 没有文本值，配规则报诊断。`$<名字>` 取该 pane 终端的 core 标签（`hc label` 写的键），标签不存在或为空时该 token 省略，space 行上的 `$<名字>` 恒无值；`terminal_title` 取终端标题，`machine` 只在终端地址带机器前缀（`box/t7`）时出现。

解析错误报文件与行号；未知表、未知键与非法值作为诊断显示在状态行。配置 `keys.clear_pane` 会提示 core 缺少清除终端屏幕与 scrollback 的操作，无法识别的名字报「未知动作」。冲突的组合键被移除并报出涉及的键与动作。

TUI 自己的偏好（上次会话、侧栏开关）写到 `$XDG_STATE_HOME/hertc/preferences.toml`，不改动上面的配置文件。改名前的 `herdrtui.state` 与 `$XDG_STATE_HOME/herdrtui/preferences.toml` 各读一次：结构文档在 `hertc.state` 还没有内容时整份写进新名字，偏好在下一次写回落成新路径，两者都在状态行报一次。

## 验证示例

这些示例是可执行程序，输出 `PASS` / `FAIL` 行与 `failures=` 计数，`failures=0` 即通过。

| 示例 | 覆盖 | 需要 core |
|---|---|---|
| `engine-check` | 握手、终端 RPC、attach、事件、文档 CAS | 是 |
| `file-check` | `file.read`/`file.write`/`file.edit` 的失败分类、精确替换与不可用文案 | 否 |
| `reconnect` | core 重启后的退避重连与重新订阅 | 是 |
| `workspace-check` | 结构模型与 space / tab / pane 操作、adoptions 与名字优先级 | 否 |
| `workspace-persist-check` | 持久化、冲突重放、merge、两阶段关闭、app 结构采纳的 CAS 与去重写入 | 是 |
| `doc-adopt-check` | `herdr-app` 文档映射、id 形状、布局折叠、floating、inventory 仲裁与所有权合并 | 否 |
| `render-check` | BSP 布局、VT 帧、侧栏两段几何与模式条 | 否 |
| `sidebar-check` | 侧栏行组成、token 取值、按值规则、分隔与宽度分配 | 否 |
| `input-check` | 键位覆盖与冲突、模式路由、鼠标、粘贴、输入模式协商 | 否 |
| `config-check` | 默认值、覆盖顺序、诊断、热重载、偏好隔离 | 否 |
| `runtime-check` | 视图同步、输出绘制、双宽字符、样式、光标 | 否 |
| `render-loop-check` | 16ms 刷新上限与脏标记 | 否 |
| `app-check` | 开终端、分屏、切 tab、重启后恢复结构、app 对象重命名写 adoptions | 是 |
| `overlay-check` | 浮层文本输入、列表过滤、键位与动作序列、居中框、单槽位、关闭确认出口 | 否 |
| `help-check` | help 分组与标签、索引合并、过滤、折行布局、逐键滚动与关闭 | 否 |
| `worktree-check` | worktree 命令构造、porcelain 解析、分支名闸门与转义 | 否 |
| `worktree-flow-check` | 真实仓库上列、建、开、脏拒绝、强制删、主工作树拒绝 | 是 |
| `selection-check` | 选区文本抽取（折行拼接、行尾空白、双宽字符、两种模式）、11 项 motion、词边界、字面搜索、视口与绝对行换算 | 否 |
| `clipboard-check` | 剪贴板选路（SSH / VS Code / WSL 与平台工具）、OSC 52 编码、平台工具写入与失败、pane OSC 52 解码、采集上限与分片 | 否 |
| `copy-mode-check` | copy mode 的进入与退出、移动与夹取、选区与复制产出、搜索与计数、模式条文本、高亮与块光标 | 否 |
| `mouse-selection-check` | 选区手势三阶段、边缘自动滚动行数、双击选词与按词扩展 | 否 |
| `scrollback-check` | 滚动状态换算、视图落位与归底、gutter 列宽、滚动条几何与取色 | 否 |
| `notification-check` | 迁移判定与文案、完成证据复查、卡片队列与替换、抑制、通知目标出队 | 否 |
| `notify-out-check` | OSC 9 / OSC 99 与 tmux passthrough、桌面通知命令与回落、跳过与失败 | 否 |
| `sound-check` | 播放器链顺序、跳过条件、自定义与内嵌声选择、超时与失败汇总 | 否 |
| `integration-check` | 17 个 target 的路径求值、asset 版本头与恢复指令编码、三档状态与可用性、各类配置的登记与撤销 | 否 |
| `integration-flow-check` | 真实 core 上在临时 `$HOME` 装、判状态、卸载与四类失败回填 | 是 |
| `perf-check` | 三 pane 输出吞吐、帧耗时、输入延迟 | 否 |

```sh
./scripts/toolchain.sh cargo run -p hertc --example input-check
HC_SESSION=demo ./scripts/toolchain.sh cargo run -p hertc --example app-check
```

## 已知限制

- 终端进程结束后所属 pane 自动关闭；core 里已经没有该终端（attach 或屏幕读取回 `not_found`）时同样把 pane 从结构移除。关掉 tab 里最后一个 pane 时 tab 与空 space 一起收起，workspace 空了会自动开一个新 space。核心停止或连接丢失导致的结束只在状态行说明（如 `终端已结束（server_stop），结构保留`），结构不动。
- 首次 attach 和重连时按 core 的首个 `DATA` 重绘。若该帧缺少程序的光标形状、默认色、调色板、OSC 8 链接或 Kitty 图形，相应外观需由后续终端输出提供。在 Navigator 选中在线 endpoint 后按 `r` 可查看说明。
- 事件积压的 `missed` 快照路径由注入构造验证，未制造真实 core 丢事件。
- SSH 只验证失败路径。
- 关闭确认只拦键盘与鼠标触发的关闭动作；终端自行退出、删 worktree 时的程序化关闭不弹确认框。确认框弹着时目标被别处改动，`enter` 只关框并在状态行提示「关闭目标已变化，请重新关闭」。
- pane 的滚动位置是运行时状态，不随结构持久化：重连或重启回到贴底。
- `ui.pane_scrollbars` 默认开，pane 内容宽度因此比 pane 窄一列；关掉后内容恢复整宽，pane 里的程序会各收到一次新的列数。
- `pageup` / `pagedown` 只在普通 shell（非 alternate screen、未上报鼠标、非应用光标模式或已开括号粘贴）里回看历史，其余情况照旧下发给程序。
- `advanced.scrollback_limit_bytes` 在 pane 的 VT 创建时生效：改配置后新建的 pane 用新上限，已存在的 pane 保持旧上限。
- 通知卡片画在内容区之上：显示期间它占住的那几格 pane 内容不可见，关闭后由下一帧重绘恢复。
- 通知只在触发时投递：agent 在聚焦 tab 里变成等人或完成时不弹卡片、也不发外部通道（声音照旧）；切走之后不会补发。
- 声音与桌面通知在 TUI 进程所在机器上发出：`--remote` 时出的是本机而不是远端。
- 外层终端不上报焦点事件时按「有焦点」处理，因此聚焦 tab 里的完成通知不发外部通道。
- integration 只对之后启动的 agent 生效：已经跑着的 agent 要重启才带上 hook，安装完成的提示行也这么写。
- integration 的 hook 与配置格式与上游当前 agent 版本绑定；agent 版本升级后事件名与配置键可能变化，状态仍按文件头版本判 `up to date`。新增的 13 个 target 本机未装真实 agent，未做真实 agent 端到端状态实测，已在 `integration-check` 与真实 core 上的 `integration-flow-check` 中完成路径、恢复指令、安装与撤销验证。
- 侧栏的 `$<名字>` 读终端标签，标签没有过期时间：侧栏显示的是该终端最后一次上报的值；agent 崩溃导致 hook 没跑清理时会留下旧值，正常退出会删键。
- `claude` 与 `codex` 的 hook 拿不到上下文用量，两者的 asset 不写 `context` 标签。
- space 行的 `$<名字>` 恒无值：core 只有终端级标签，没有 space 级 metadata。
- `git_status` 只表示与上游的领先/落后，不含未提交改动数。

## 许可

`crates/hc-proto`、`crates/hc-vt` 为 Apache-2.0 的 vendored 源码，来源与 commit 见各自 `NOTICE`。
