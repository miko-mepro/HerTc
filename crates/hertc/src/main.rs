//! TUI 二进制：事件循环连接输入、终端流、结构文档与渲染。

mod agents;
mod cli;
mod endpoint_activation;
mod image_paste;
mod input_lease;
mod integrations;
mod peek;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::collections::btree_map::Entry;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::cursor::SetCursorStyle;
use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange,
    Event as CEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    DisableLineWrap, EnableLineWrap, EnterAlternateScreen, LeaveAlternateScreen,
    disable_raw_mode, enable_raw_mode,
};
use hc_proto::client::{AttachError, CloseReason};
use hc_proto::endpoint::Endpoint;
use hc_proto::events::event_kind;
use hc_proto::terminal::{AttachParams, InitialSize, RunParams, Terminal as TerminalRecord};
use hc_vt::{
    Action as KeyAction, Key, Mods, MouseAction, MouseButton as VtButton, MouseInput,
    MousePosition, OscScanner, VtKeyEvent,
};
use hertc::agent::board::AgentBoard;
use hertc::agent::aggregate::aggregate_agent_rows;
use hertc::app::{self, App};
use hertc::clipboard::{self, PaneClipboard, WritePlan};
use hertc::config::{self, prefs, reload::Reload, reload::Watcher};
use hertc::endpoint::{
    ActivateEndpoint, ClientEndpointId, EndpointCatalog, EndpointChange, EndpointFocusTarget,
    EndpointRegistry, EndpointState, EndpointUpdate, MachineTarget,
};
use hertc::extensions;
use hertc::git::board::{Finished, GitBoard, PanePlace, ProbeRequest};
use hertc::git::probe::{self, RepoFacts};
use hertc::graphics::{self, Graphics, GraphicsOp, Occluder, PaneView};
use hertc::host;
use hertc::input::copy_mode::{CopyOutcome, CopyState};
use hertc::input::keys::{Action, KeyMap};
use hertc::input::link;
use hertc::input::modes::Mode;
use hertc::input::mouse::{self, SelectionGesture, autoscroll, edge_scroll_lines};
use hertc::input::navigate::{Confirm, NavEntry, Navigate};
use hertc::input::paste;
use hertc::input::reader::{Event as InputEvent, Reader as InputReader, TerminalKey};
use hertc::input::route::{NavigateKey, Routed, Router};
use hertc::input::scroll;
use hertc::notification::{self, Focus, PaneState, Policy};
use hertc::notify;
use hertc::overlay::navigator::{Navigator, PaneFacts, Target as NavigatorTarget};
use hertc::overlay::global_menu::{GlobalMenu, GlobalMenuAction};
use hertc::overlay::overlay::{
    ApplyKind, ApplyRequest, ExecKind, ExecRequest, Overlay,
    OverlayKind, OverlayOutcome, RenameRequest, RenameTarget,
};
use hertc::overlay::slot::Overlays;
use hertc::overlay::worktree::{open_create, open_list, open_remove};
use hertc::popup::{self, PopupGeometry, PopupPane, PopupSize, PopupSnapshot};
use hertc::render::ansi::{AnsiBackend, HostCursorMemory};
use hertc::render::hits::Surface;
use hertc::render::overlay as overlay_render;
use hertc::render::pane;
use hertc::render::schedule::RenderLoop;
use hertc::render::scrollbar;
use hertc::render::title::WindowTitle;
use hertc::render::{chrome, hits, layout, mobile, sidebar, theme::Palette, toast};
use hertc::runtime::View;
use hertc::selection::geom;
use hertc::selection::text::selection_text;
use hertc::selection::word::word_at;
use hertc::selection::{Point, Selection};
use hertc::shared_sync::{SharedSync, SyncReport};
use hertc::sound;
use hertc::ui::tab_bar_status;
use hertc::workspace::adopt;
use hertc::workspace::model::{Dir, Nav, Rect, Workspace};
use hertc::workspace::naming;
use hertc::workspace::ops::{OpError, Target as StructureTarget};
use hertc::workspace::{state, sync as workspace_sync, worktree as workspace_worktree};
use hertc::worktree::model::{RawEntry, Source, WorktreeSpaceMembership};
use hertc::worktree::probe as wt;
use hertc_engine::attach::{Attached, StreamEvent};
use hertc_engine::document::Documents;
use hertc_engine::session;
use hertc_engine::terminal::{ExecError, ExecResult, Terminals};
use ratatui::Terminal;
use ratatui::style::Style;
use tokio::sync::mpsc;

use agents::Agents;
use input_lease::InputLeaseTable;
use endpoint_activation::{Activation, ActivationLayout, PreparedEndpoint};
use integrations::IntegrationUi;
use peek::Peek;

/// 宿主终端的 ratatui 类型：帧字节由 [`AnsiBackend`] 按同步块顺序提交。
type HostTerminal = Terminal<AnsiBackend<std::io::Stdout>>;

/// 状态行里消息的保留时长。
const STATUS_TTL: Duration = Duration::from_secs(5);
/// 复制反馈卡片的显示时长。
const CLIPBOARD_FEEDBACK_TTL: Duration = Duration::from_secs(2);
/// 配置热重载的轮询间隔。
const CONFIG_POLL: Duration = Duration::from_millis(500);
/// 空闲时等待事件的切片。
const WAIT_SLICE: Duration = Duration::from_millis(8);
/// `herdr-app` 文档事件的去抖窗口：窗口内多个事件只读一次。
const APP_DEBOUNCE: Duration = Duration::from_millis(100);

/// 拖拽到 pane 边缘之后，自动滚动每次重复的间隔。
const EDGE_SCROLL_REPEAT: Duration = Duration::from_millis(50);

/// 双击判定窗口：同一格在这个时间内再按一次算双击。
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);
/// 打开 kitty 图形却缺少单元格像素尺寸时的状态行文本。
const KITTY_MISSING_PX: &str =
    "Kitty 缺少单元格像素尺寸（ui.graphics_cell_px 或宿主答复）";

/// 主循环事件。
enum UiEvent {
    /// 宿主终端送来的输入或答复。
    Input(InputEvent),
    /// 一个 endpoint 的连接或快照变化。
    Endpoint(EndpointUpdate),
    /// 目标结构和可见 attach 已准备完毕，或准备过程失败。
    Activation(Result<PreparedEndpoint, String>),
    /// Peek 的观察连接或输出。
    Peek(Result<peek::Update, String>),
    /// attach 的输出、首帧或结束，带流打开时的目标。
    Attach {
        target: Arc<AttachTarget>,
        event: PaneEvent,
    },
    /// 隐藏 pane 的屏幕文本或读取失败。
    HiddenRead {
        endpoint: ClientEndpointId,
        generation: u64,
        target: AttachTarget,
        result: Result<String, (String, bool)>,
    },
    /// 一次 git 探针的结果。
    GitFacts {
        endpoint: ClientEndpointId,
        generation: u64,
        request: ProbeRequest,
        result: Result<RepoFacts, probe::ProbeError>,
    },
    WorktreePlace {
        purpose: WorktreeProbe,
        result: Result<PanePlace, String>,
    },
    WorktreeList(Result<Vec<RawEntry>, String>),
    /// 一次 worktree 查询或创建命令的结果。
    WorktreeDone {
        kind: ExecKind,
        result: Result<ExecResult, ExecError>,
    },
    WorktreeRemoved(Result<(), String>),
    WorktreeRecovered(Result<(), String>),
    /// Integrations 查询或操作的原目标与结果。
    Integration(integrations::Update),
    /// 宿主读取或 core 文件上传的结果。
    ImageRead(Result<image_paste::ImageRead, tokio::task::JoinError>),
    ImagePut(Result<image_paste::ImagePut, tokio::task::JoinError>),
    /// 启动时求值一次的 integration 状态：存在 outdated 的 target 时为 `true`。
    IntegrationStatus { outdated: bool },
    /// 窗口标题和 tab bar 共用的活动 endpoint hostname。
    Hostname { generation: u64, result: Result<String, String> },
    /// 活动 endpoint 的本地时间，供同一配置中的 datetime 共用。
    TabBarDatetime { generation: u64, result: Result<time::PrimitiveDateTime, String> },
    /// tab bar 右侧一条命令的结果。
    TabBarCommand {
        generation: u64,
        index: usize,
        result: Result<Option<String>, String>,
    },
    /// 后台自定义命令的结果。
    ShellCommandDone(String),
    /// popup 创建结果，归属此次调用的 endpoint 连接。
    PopupCommandDone(Result<PopupSnapshot, popup::Error>),
    /// 本机 opener 的启动或退出错误。
    OpenLinkFailed(String),
    ExtensionFailed(extensions::Failure),
    /// 共享结构后台同步任务的结果。
    SharedSync(SyncReport),
}

enum PaneEvent {
    Output(Vec<u8>),
    Repaint(Vec<u8>),
    Closed(PaneEnd),
}

/// 一个 pane 的 attach 流为什么结束。
enum PaneEnd {
    /// 程序自己结束：pane 随终端关闭。
    Ended {
        exit_code: Option<i32>,
        signal: Option<i32>,
    },
    /// core 里已经没有这个终端：pane 从结构里移除。
    Gone,
    /// 终端因核心或连接原因结束：结构保留，只在状态行说明。
    Kept(String),
}

/// 结束词里表示程序自己结束的取值。
const PROGRAM_ENDS: [&str; 3] = ["exited", "killed", "signaled"];

impl PaneEnd {
    /// 从 core 的关闭帧读出结束类型。
    fn from_close(reason: &CloseReason) -> PaneEnd {
        let CloseReason::Json(value) = reason else {
            let text = match reason {
                CloseReason::Raw(_) => "终端流以未知格式结束",
                _ => "终端流已结束",
            };
            return PaneEnd::Kept(text.to_string());
        };
        Self::from_terminal_end(value)
    }

    fn from_terminal_end(value: &serde_json::Value) -> PaneEnd {
        let field = |name: &str| value.get(name).and_then(serde_json::Value::as_i64);
        let word = value.get("reason").and_then(serde_json::Value::as_str);
        match word {
            Some(word) if PROGRAM_ENDS.contains(&word) => PaneEnd::Ended {
                exit_code: field("exit_code").map(|code| code as i32),
                signal: field("signal").map(|signal| signal as i32),
            },
            Some(word) => PaneEnd::Kept(format!("终端已结束（{word}）")),
            None => PaneEnd::Kept("终端已结束".to_string()),
        }
    }

    /// 状态行文案。
    fn text(&self) -> String {
        match self {
            PaneEnd::Ended {
                exit_code: Some(code),
                ..
            } => format!("进程已退出（退出码 {code}）"),
            PaneEnd::Ended {
                signal: Some(signal),
                ..
            } => format!("进程被信号 {signal} 终止"),
            PaneEnd::Ended { .. } => "进程已结束".to_string(),
            PaneEnd::Gone => "终端已不存在，pane 已从结构移除".to_string(),
            PaneEnd::Kept(text) => text.clone(),
        }
    }

    /// 从 attach 打开失败读出结束类型：`not_found` 说明 core 里已没有该终端。
    fn from_attach_error(error: &AttachError) -> PaneEnd {
        if error.is_not_found() {
            return PaneEnd::Gone;
        }
        PaneEnd::Kept(error.to_string())
    }
}

/// 任务和结果通道由同一条 core 连接持有。
struct EndpointJobs {
    client: hc_proto::client::Client,
    hostname: String,
    tx: mpsc::UnboundedSender<UiEvent>,
    rx: mpsc::UnboundedReceiver<UiEvent>,
    worktree: mpsc::UnboundedSender<WorktreeJob>,
    worktree_recovery_due: Option<Instant>,
    tab_bar: mpsc::UnboundedSender<tab_bar_status::TabBarCommandRequest>,
}

impl EndpointJobs {
    fn new(client: &hc_proto::client::Client) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let status_client = client.clone();
        let status_tx = tx.clone();
        tokio::spawn(async move {
            let outdated = integrations::status(status_client).await;
            let _ = status_tx.send(UiEvent::IntegrationStatus { outdated });
        });
        Self {
            client: client.clone(),
            hostname: String::new(),
            worktree: spawn_worktree(client.clone(), tx.clone()),
            worktree_recovery_due: Some(Instant::now()),
            tab_bar: spawn_tab_bar_command(client.clone(), tx.clone()),
            tx,
            rx,
        }
    }

    fn configure_chrome(
        &mut self,
        ui: &config::Ui,
        tab_bar: &mut tab_bar_status::TabBarStatus,
        title: &mut WindowTitle,
    ) {
        tab_bar.configure(&ui.tab_bar_right, &ui.tab_bar_right_separator, Instant::now());
        self.hostname = self.client.hello().core.hostname.as_deref()
            .unwrap_or_default().trim().to_owned();
        title.configure(&ui.window_title, &self.hostname);
        if self.hostname.is_empty() && !self.tx.is_closed()
            && (title.uses_hostname() || tab_bar.uses_hostname())
        {
            let client = self.client.clone();
            let tx = self.tx.clone();
            let generation = tab_bar.generation();
            tokio::spawn(async move {
                let result = endpoint_hostname(&client).await;
                let _ = tx.send(UiEvent::Hostname { generation, result });
            });
        }
    }
}

enum WorktreeJob {
    Locate { intent: WorktreeIntent, terminal: String },
    CheckoutPath { place: PanePlace, expected: Option<String> },
    List(PanePlace),
    Exec {
        kind: ExecKind,
        line: String,
        cwd: String,
        on: Option<String>,
    },
    Remove {
        space: String,
        checkout: WorktreeSpaceMembership,
        force: bool,
    },
    Recover,
}

/// worktree 命令的超时。
const WORKTREE_TIMEOUT: Duration = Duration::from_secs(30);
const WORKTREE_RECOVERY_INTERVAL: Duration = Duration::from_secs(5);

/// 一次 worktree 入口的意图：决定取到来源后打开哪个浮层。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorktreeIntent {
    Create,
    Open,
    Remove,
}

impl WorktreeIntent {
    fn overlay_kind(self) -> OverlayKind {
        match self {
            Self::Create => OverlayKind::WorktreeCreate,
            Self::Open => OverlayKind::WorktreeOpen,
            Self::Remove => OverlayKind::WorktreeRemove,
        }
    }
}

/// 已捕获位置的 worktree 查询。
#[derive(Debug, Clone, Copy)]
enum WorktreeProbe {
    Source(WorktreeIntent),
    OpenCheckout,
}

/// worktree 命令在途状态与浮层接线。
struct WorktreeUi {
    source: Option<Source>,
    intent: Option<WorktreeIntent>,
    remove_space: Option<String>,
    create_path: Option<String>,
    create_label: Option<String>,
    probe: Option<(PanePlace, WorktreeProbe)>,
    busy: bool,
    last_failure: Option<String>,
    unavailable: Option<String>,
}

impl WorktreeUi {
    fn new(unavailable: Option<String>) -> Self {
        Self {
            source: None,
            intent: None,
            remove_space: None,
            create_path: None,
            create_label: None,
            probe: None,
            busy: false,
            last_failure: None,
            unavailable,
        }
    }

    /// 打开一个 worktree 入口：先确定聚焦 pane 的来源，再打开对应浮层。
    #[allow(clippy::too_many_arguments)]
    fn begin(
        &mut self,
        intent: WorktreeIntent,
        target_space: Option<&str>,
        git: Option<&GitBoard>,
        app: &App<'_>,
        records: &BTreeMap<String, TerminalRecord>,
        machines: &[hc_proto::machine::MachineView],
        jobs: &mpsc::UnboundedSender<WorktreeJob>,
        overlays: &mut Overlays,
        router: &mut Router,
        status: &mut String,
        status_until: &mut Option<Instant>,
    ) {
        if self.busy || overlays.active().is_some() {
            return;
        }
        if let Some(reason) = self.unavailable.clone() {
            self.fail(
                intent,
                format!("machine.exec 不可用：{reason}"),
                overlays,
                router,
                status,
                status_until,
            );
            return;
        }
        let loading = Overlay::new(intent.overlay_kind());
        overlays.open(loading, router);
        let space_id = target_space.unwrap_or_else(|| app.space());
        let place = if target_space.is_some() || intent == WorktreeIntent::Remove {
            app.workspace().space(space_id).and_then(|space| {
                if let Some(checkout) = &space.worktree {
                    return Some(PanePlace { cwd: checkout.checkout_path.clone(), machine: checkout.machine.clone() });
                }
                if let Some(place) = git.and_then(|board| board.space_place(space)) {
                    return place.resolve_machine(machines);
                }
                workspace_worktree::identity_place(space, |terminal| records.get(terminal))
                    .and_then(|place| place.resolve_machine(machines))
            })
        } else {
            worktree_place(app, records).and_then(|place| place.resolve_machine(machines))
        };
        if let Some(place) = place {
            self.busy = true;
            self.remove_space = (intent == WorktreeIntent::Remove).then(|| space_id.to_owned());
            self.probe = Some((place, WorktreeProbe::Source(intent)));
            return;
        }
        // 新 pane 已写入结构时，当前 viewer 可能仍在等它的 created 事件。
        let reason = if target_space.is_none() && intent != WorktreeIntent::Remove
            && let Some(terminal) = app.focus().and_then(|pane| app.terminal_of(&pane))
        {
            if jobs.send(WorktreeJob::Locate { intent, terminal }).is_ok() {
                self.busy = true;
                return;
            }
            "worktree 命令连接已断开"
        } else {
            "无法确定 worktree 的来源目录"
        };
        self.fail(intent, reason.to_string(), overlays, router, status, status_until);
    }

    /// 来源已确定：新建立即打开浮层，打开与删除先列一次。
    fn start_intent(
        &mut self,
        intent: WorktreeIntent,
        jobs: &mpsc::UnboundedSender<WorktreeJob>,
        overlays: &mut Overlays,
        router: &mut Router,
        config: &config::Config,
    ) {
        let Some(source) = self.source.clone() else {
            self.show_failure(
                intent.overlay_kind(),
                "worktree 来源缺失".to_string(),
                overlays,
                router,
            );
            return;
        };
        match intent {
            WorktreeIntent::Create => {
                let directory = &config.worktrees.directory;
                self.intent = None;
                if let Some(line) = wt::directory_line(directory) {
                    self.busy = true;
                    self.send(jobs, ExecKind::Directory(directory.clone()), line, source.repo_root, source.machine);
                } else {
                    self.busy = false;
                    overlays.open(open_create(&source, directory), router);
                }
            }
            WorktreeIntent::Open | WorktreeIntent::Remove => {
                overlays.open(Overlay::new(intent.overlay_kind()), router);
                self.intent = Some(intent);
                self.busy = true;
                let place = PanePlace {
                    cwd: source.repo_root,
                    machine: source.machine,
                };
                if jobs.send(WorktreeJob::List(place)).is_err() {
                    self.show_failure(intent.overlay_kind(), "worktree 命令连接已断开".into(), overlays, router);
                }
            }
        }
    }

    /// 浮层收到一个按键。
    #[allow(clippy::too_many_arguments)]
    fn key(
        &mut self,
        key: crossterm::event::KeyEvent,
        jobs: &mpsc::UnboundedSender<WorktreeJob>,
        overlays: &mut Overlays,
        router: &mut Router,
        status: &mut String,
        status_until: &mut Option<Instant>,
    ) {
        if self.busy {
            return;
        }
        let Some(outcome) = overlays.active_mut().map(|overlay| overlay.handle_key(key)) else {
            return;
        };
        self.apply(
            outcome,
            jobs,
            overlays,
            router,
            status,
            status_until,
        );
    }

    /// 处理浮层的出口。
    #[allow(clippy::too_many_arguments)]
    fn apply(
        &mut self,
        outcome: OverlayOutcome,
        jobs: &mpsc::UnboundedSender<WorktreeJob>,
        overlays: &mut Overlays,
        router: &mut Router,
        status: &mut String,
        status_until: &mut Option<Instant>,
    ) {
        match outcome {
            OverlayOutcome::None => {}
            OverlayOutcome::Close => self.close_overlay(overlays, router),
            OverlayOutcome::Exec(request) => {
                self.exec(request, jobs, overlays, status, status_until)
            }
            OverlayOutcome::Apply(request) => {
                self.apply_request(request, jobs, overlays, router, status, status_until)
            }
            OverlayOutcome::Rename(_) => {}
            OverlayOutcome::Confirm(_) => {}
            OverlayOutcome::Integration(_) => {}
            OverlayOutcome::SettingsSectionChanged
            | OverlayOutcome::SettingsEdit(_)
            | OverlayOutcome::OpenReleaseNotes | OverlayOutcome::DismissRelease
            | OverlayOutcome::CompleteOnboarding => {}
            OverlayOutcome::Navigate(_) | OverlayOutcome::Peek(_) | OverlayOutcome::MachineDiagnostics(_) => {}
            OverlayOutcome::Action(_) => {}
            OverlayOutcome::Context(_) => {}
        }
    }

    /// 把浮层要求的命令交给 worker。
    fn exec(
        &mut self,
        request: ExecRequest,
        jobs: &mpsc::UnboundedSender<WorktreeJob>,
        overlays: &mut Overlays,
        status: &mut String,
        status_until: &mut Option<Instant>,
    ) {
        let Some(source) = self.source.clone() else {
            let reason = "worktree 来源缺失".to_string();
            self.set_error(overlays, reason.clone());
            self.report(reason, status, status_until);
            return;
        };
        if request.kind == ExecKind::Create {
            let Some(plan) = overlays.active().and_then(Overlay::create_plan) else {
                return;
            };
            self.create_path = Some(plan.path);
            self.create_label = Some(plan.label);
        }
        self.busy = true;
        self.send(jobs, request.kind, request.line, source.repo_root, request.on);
    }

    fn send(
        &self,
        jobs: &mpsc::UnboundedSender<WorktreeJob>,
        kind: ExecKind,
        line: String,
        cwd: String,
        on: Option<String>,
    ) {
        let _ = jobs.send(WorktreeJob::Exec {
            kind,
            line,
            cwd,
            on,
        });
    }

    fn resolve_checkout(
        &mut self,
        path: String,
        expected: Option<String>,
        jobs: &mpsc::UnboundedSender<WorktreeJob>,
        overlays: &mut Overlays,
        status: &mut String,
        status_until: &mut Option<Instant>,
    ) {
        let reason = if let Some(source) = &self.source {
            let place = PanePlace { cwd: path, machine: source.machine.clone() };
            if jobs.send(WorktreeJob::CheckoutPath { place, expected }).is_ok() {
                self.busy = true;
                return;
            }
            "worktree 命令连接已断开"
        } else {
            "worktree 来源缺失"
        };
        self.set_error(overlays, reason.to_owned());
        self.report(reason.to_owned(), status, status_until);
    }

    /// 执行结构动作。
    fn apply_request(
        &mut self,
        request: ApplyRequest,
        jobs: &mpsc::UnboundedSender<WorktreeJob>,
        overlays: &mut Overlays,
        router: &mut Router,
        status: &mut String,
        status_until: &mut Option<Instant>,
    ) {
        match request.kind {
            ApplyKind::Focus | ApplyKind::Open => {
                self.create_label = Some(request.label);
                self.resolve_checkout(request.path, request.checkout_path, jobs, overlays, status, status_until);
            }
            ApplyKind::Remove => {
                let (Some(source), Some(space), Some(checkout_path)) = (
                    self.source.as_ref(), self.remove_space.as_ref(), request.checkout_path,
                ) else {
                    let reason = "worktree 来源缺失".to_string();
                    self.set_error(overlays, reason.clone());
                    self.report(reason, status, status_until);
                    return;
                };
                let checkout = WorktreeSpaceMembership {
                    key: source.repo_key.clone(),
                    label: source.repo_name.clone(),
                    checkout_path,
                    is_linked_worktree: true,
                    machine: source.machine.clone(),
                };
                let job = WorktreeJob::Remove {
                    space: space.clone(),
                    checkout,
                    force: request.force,
                };
                if jobs.send(job).is_ok() {
                    self.busy = true;
                } else {
                    self.removed(
                        Err("worktree 命令连接已断开".to_string()), overlays, router, status, status_until,
                    );
                }
            }
        }
    }

    /// Git 列出的路径用于显示，物理目录用于关联当前 machine 的 checkout。
    async fn listed(
        &mut self,
        result: Result<Vec<RawEntry>, String>,
        app: &App<'_>,
        overlays: &mut Overlays,
        router: &mut Router,
        status: &mut String,
        status_until: &mut Option<Instant>,
    ) {
        self.busy = false;
        let intent = self.intent.take().unwrap_or(WorktreeIntent::Open);
        let result = async {
            let raw = result?;
            let source = self.source.as_ref().ok_or("worktree 来源缺失")?;
            let memberships = app.worktree_memberships(source.machine.as_deref()).await
                .map_err(|error| error.to_string())?;
            let entries = workspace_worktree::entries(app.workspace(), &memberships, source, raw);
            if intent == WorktreeIntent::Remove {
                let entry = entries.iter().find(|entry| entry.checkout_path.as_ref() == Some(&source.repo_root))
                    .ok_or("当前 space 不对应任何 worktree")?;
                Ok(open_remove(source, entry))
            } else {
                Ok(open_list(source, entries))
            }
        }.await;
        match result {
            Ok(overlay) => overlays.open(overlay, router),
            Err(reason) => self.fail(intent, reason, overlays, router, status, status_until),
        }
    }

    /// 处理 worker 回包。
    #[allow(clippy::too_many_arguments)]
    fn done(
        &mut self,
        kind: ExecKind,
        result: Result<ExecResult, ExecError>,
        jobs: &mpsc::UnboundedSender<WorktreeJob>,
        overlays: &mut Overlays,
        router: &mut Router,
        status: &mut String,
        status_until: &mut Option<Instant>,
    ) {
        self.busy = false;
        match kind {
            ExecKind::Directory(configured) => {
                let directory = exec_output(result).and_then(|path| {
                    if probe::absolute_path(&path) && !path.contains('\0') {
                        Ok(path)
                    } else {
                        Err("worktrees.directory 无法在目标机器上展开为绝对路径".to_string())
                    }
                });
                match directory {
                    Ok(path) => {
                        if let Some(source) = &self.source {
                            let mut overlay = open_create(source, &configured);
                            overlay.set_resolved_directory(path);
                            overlays.open(overlay, router);
                        }
                    }
                    Err(reason) => {
                        self.show_failure(OverlayKind::WorktreeCreate, reason.clone(), overlays, router);
                        self.report(reason, status, status_until);
                    }
                }
            }
            ExecKind::BranchCheck => {
                let exists = result
                    .map_err(wt::WorktreeError::from)
                    .and_then(|exec| wt::branch_exists(&exec));
                match exists {
                    Ok(exists) => {
                        let outcome = overlays
                            .active_mut()
                            .map(|overlay| overlay.resolve_branch_exists(exists));
                        if let Some(outcome) = outcome {
                            self.apply(
                                outcome,
                                jobs,
                                overlays,
                                router,
                                status,
                                status_until,
                            );
                        }
                    }
                    Err(error) => {
                        let reason = error.to_string();
                        self.set_error(overlays, reason.clone());
                        self.report(reason, status, status_until);
                    }
                }
            }
            ExecKind::Create => match exec_output(result) {
                Ok(_) => {
                    let Some(path) = self.create_path.clone() else {
                        let reason = "创建成功但缺少 checkout 路径".to_string();
                        self.set_error(overlays, reason.clone());
                        self.report(reason, status, status_until);
                        return;
                    };
                    self.resolve_checkout(path, None, jobs, overlays, status, status_until);
                }
                Err(reason) => {
                    self.set_error(overlays, reason.clone());
                    self.report(reason, status, status_until);
                }
            },
            ExecKind::Dirty => match result
                .map_err(wt::WorktreeError::from)
                .and_then(|exec| wt::checkout_has_dirty_files(&exec))
            {
                Ok(dirty) => {
                    let outcome = overlays
                        .active_mut()
                        .map(|overlay| overlay.resolve_dirty(dirty));
                    if let Some(outcome) = outcome {
                        self.apply(
                            outcome,
                            jobs,
                            overlays,
                            router,
                            status,
                            status_until,
                        );
                    }
                }
                Err(error) => {
                    let reason = error.to_string();
                    self.set_error(overlays, reason.clone());
                    self.report(reason, status, status_until);
                }
            },
        }
    }

    fn removed(
        &mut self,
        result: Result<(), String>,
        overlays: &mut Overlays,
        router: &mut Router,
        status: &mut String,
        status_until: &mut Option<Instant>,
    ) {
        self.busy = false;
        match result {
            Ok(()) => {
                self.close_overlay(overlays, router);
                self.last_failure = None;
            }
            Err(reason) => {
                if let Some(overlay) = overlays.active_mut() {
                    overlay.retry_remove();
                    overlay.set_error(Some(reason.clone()));
                }
                self.report(reason, status, status_until);
            }
        }
    }

    /// 应用与显示查询共用的探针结果。
    #[allow(clippy::too_many_arguments)]
    async fn probe_done(
        &mut self,
        places: &BTreeSet<PanePlace>,
        result: Result<RepoFacts, probe::ProbeError>,
        app: &mut App<'_>,
        jobs: &mpsc::UnboundedSender<WorktreeJob>,
        overlays: &mut Overlays,
        router: &mut Router,
        config: &config::Config,
        status: &mut String,
        status_until: &mut Option<Instant>,
    ) {
        if self.probe.as_ref().is_none_or(|(place, _)| !places.contains(place)) {
            return;
        }
        let (place, purpose) = self.probe.take().expect("worktree 查询已匹配");
        self.busy = false;
        match (purpose, result) {
            (WorktreeProbe::Source(intent), Ok(facts)) => {
                let membership = WorktreeSpaceMembership::from_facts(&facts, place.machine.clone());
                self.source = Some(Source {
                    repo_key: membership.key,
                    repo_name: membership.label,
                    repo_root: membership.checkout_path,
                    machine: place.machine,
                });
                self.start_intent(intent, jobs, overlays, router, config);
            }
            (WorktreeProbe::Source(intent), Err(error)) => {
                self.fail(intent, error.to_string(), overlays, router, status, status_until);
            }
            (WorktreeProbe::OpenCheckout, result) => {
                let result = match result {
                    Ok(facts) if self.source.as_ref().is_some_and(|source| {
                        source.repo_key == facts.common_dir && source.machine == place.machine
                            && facts.repo_root == place.cwd
                    }) => {
                        let label = self.create_label.as_deref().unwrap_or_default();
                        let checkout = WorktreeSpaceMembership::from_facts(&facts, place.machine);
                        app.open_checkout(&checkout, label).await.map_err(|error| error.to_string())
                    }
                    Ok(_) => Err("所选 checkout 的仓库归属已变化".to_string()),
                    Err(error) => Err(error.to_string()),
                };
                match result {
                    Ok(()) => {
                        self.close_overlay(overlays, router);
                        self.last_failure = None;
                    }
                    Err(reason) => {
                        self.set_error(overlays, reason.clone());
                        self.report(reason, status, status_until);
                    }
                }
            }
        }
    }

    fn close_overlay(&mut self, overlays: &mut Overlays, router: &mut Router) {
        overlays.close(router);
        self.source = None;
        self.intent = None;
        self.remove_space = None;
        self.create_path = None;
        self.create_label = None;
        self.probe = None;
        self.busy = false;
    }

    fn show_failure(
        &mut self,
        kind: OverlayKind,
        reason: String,
        overlays: &mut Overlays,
        router: &mut Router,
    ) {
        let mut overlay = Overlay::new(kind);
        overlay.set_error(Some(reason));
        overlays.open(overlay, router);
        self.intent = None;
        self.busy = false;
    }

    fn fail(
        &mut self,
        intent: WorktreeIntent,
        reason: String,
        overlays: &mut Overlays,
        router: &mut Router,
        status: &mut String,
        status_until: &mut Option<Instant>,
    ) {
        self.show_failure(intent.overlay_kind(), reason.clone(), overlays, router);
        self.report(reason, status, status_until);
    }

    fn set_error(&mut self, overlays: &mut Overlays, reason: String) {
        if let Some(overlay) = overlays.active_mut() {
            overlay.set_error(Some(reason));
        }
    }

    fn report(&mut self, reason: String, status: &mut String, status_until: &mut Option<Instant>) {
        if self.last_failure.as_deref() != Some(reason.as_str()) {
            *status = reason.clone();
            *status_until = Some(Instant::now() + STATUS_TTL);
        }
        self.last_failure = Some(reason);
    }
}

/// 一次 worktree 命令的输出；非零退出、超时与连接失败都带原因。
fn exec_output(result: Result<ExecResult, ExecError>) -> Result<String, String> {
    let exec = result.map_err(|error| wt::WorktreeError::from(error).to_string())?;
    wt::output_text(&exec).map_err(|error| error.to_string())
}

/// 聚焦 pane 的位置。
fn worktree_place(app: &App<'_>, records: &BTreeMap<String, TerminalRecord>) -> Option<PanePlace> {
    let terminal = app.terminal_of(&app.focus()?)?;
    records.get(&terminal).and_then(pane_place)
}

async fn locate_worktree_terminal(terminals: &Terminals<'_>, address: &str) -> Result<PanePlace, String> {
    let record = terminals.get(address).await.map_err(|error| error.to_string())?;
    if record.address != address || record.state == "finished" {
        return Err(format!("worktree 来源终端已变化：{address}"));
    }
    let place = pane_place(&record).ok_or_else(|| format!("无法确定终端 {address} 的 cwd"))?;
    if place.machine.is_none() {
        return Ok(place);
    }
    let machines = terminals.machines().await.map_err(|error| error.to_string())?;
    place.resolve_machine(&machines).ok_or_else(|| format!("无法确定终端 {address} 的 machine"))
}

/// worktree 命令 worker：一次只跑一条，结果回主循环。
fn spawn_worktree(
    client: hc_proto::client::Client,
    tx: mpsc::UnboundedSender<UiEvent>,
) -> mpsc::UnboundedSender<WorktreeJob> {
    let (job_tx, mut job_rx) = mpsc::unbounded_channel::<WorktreeJob>();
    tokio::task::spawn_local(async move {
        let terminals = Terminals::new(&client);
        let docs = Documents::new(&client);
        while let Some(job) = job_rx.recv().await {
            let event = match job {
                WorktreeJob::Locate { intent, terminal } => UiEvent::WorktreePlace {
                    purpose: WorktreeProbe::Source(intent),
                    result: locate_worktree_terminal(&terminals, &terminal).await,
                },
                WorktreeJob::List(place) => UiEvent::WorktreeList(
                    wt::list(&terminals, &place.cwd, place.machine.as_deref(), WORKTREE_TIMEOUT)
                        .await.map_err(|error| error.to_string())
                ),
                WorktreeJob::CheckoutPath { place, expected } => {
                    let result = wt::resolve_checkout_path(&terminals, &place.cwd, place.machine.as_deref()).await
                        .map_err(|error| error.to_string())
                        .and_then(|cwd| {
                            if expected.as_ref().is_some_and(|path| *path != cwd) {
                                return Err("所选 checkout 的路径已变化".into());
                            }
                            Ok(PanePlace { cwd, machine: place.machine })
                        });
                    UiEvent::WorktreePlace { purpose: WorktreeProbe::OpenCheckout, result }
                }
                WorktreeJob::Exec { kind, line, cwd, on } => {
                    let result = terminals.exec_sh(
                        &line, Some(&cwd), probe::probe_env(), on.as_deref(), WORKTREE_TIMEOUT,
                    ).await;
                    UiEvent::WorktreeDone { kind, result }
                }
                WorktreeJob::Remove { space, checkout, force } => {
                    let result = workspace_worktree::remove::execute(&docs, &terminals, &space, &checkout, force).await;
                    UiEvent::WorktreeRemoved(result)
                }
                WorktreeJob::Recover => {
                    UiEvent::WorktreeRecovered(workspace_worktree::remove::recover(&docs, &terminals).await)
                }
            };
            if tx.send(event).is_err() {
                return;
            }
        }
    });
    job_tx
}

/// 侧栏的自定义 token 与标题是否随记录变化。
///
/// 侧栏的 `$<名字>` 取终端标签、`terminal_title` 取终端标题，两者都不参与
/// 结构或状态判定，只影响这一帧的侧栏文本。
fn sidebar_metadata_changed(
    previous: &BTreeMap<String, TerminalRecord>,
    next: &[TerminalRecord],
) -> bool {
    next.iter().any(|record| {
        previous
            .get(&record.address)
            .is_none_or(|before| before.labels != record.labels || before.title != record.title)
    })
}

/// 一个 pane 的位置：cwd 取前台进程，缺失时回退终端起始目录；机器取自地址前缀。
fn pane_place(record: &TerminalRecord) -> Option<PanePlace> {
    let cwd = terminal_cwd(record)?;
    let machine = probe::machine_of(&record.address).map(|(machine, _)| machine.to_string());
    Some(PanePlace {
        cwd: cwd.to_string(),
        machine,
    })
}

/// cwd 优先取前台进程，其次取终端起始目录。
fn terminal_cwd(record: &TerminalRecord) -> Option<&str> {
    record
        .foreground
        .as_ref()
        .map(|foreground| foreground.cwd.as_str())
        .filter(|cwd| !cwd.is_empty())
        .or_else(|| (!record.cwd.is_empty()).then_some(record.cwd.as_str()))
}

fn refresh_navigator(
    overlay: &mut Overlay,
    app: &App<'_>,
    records: &BTreeMap<String, TerminalRecord>,
    git_enabled: bool,
    endpoints: &EndpointRegistry,
    active: &ClientEndpointId,
) {
    let Some(state) = overlay.navigator_state_mut() else {
        return;
    };
    let federated = endpoints.entries().len() > 1;
    let rows = endpoints
        .entries()
        .iter()
        .flat_map(|entry| {
            let current = entry.id == *active;
            let workspace = if current {
                Some(app.workspace())
            } else {
                endpoint_workspace(entry)
            };
            let focus = current.then(|| app.focus()).flatten();
            let board = &entry.agents;
            let git = git_enabled.then_some(&entry.git);
            state.project(
                entry,
                federated,
                workspace,
                focus.as_deref(),
                |space| git?.space_facts(space)?.branch_or_sha(),
                |pane, terminal| {
                    let record = if current {
                        records.get(terminal)
                    } else {
                        entry.snapshot.as_ref().and_then(|snapshot| {
                            snapshot
                                .terminals
                                .iter()
                                .find(|record| record.address == terminal)
                        })
                    };
                    PaneFacts {
                        created_ms: record.map(|record| record.created_ms),
                        name: record.and_then(|record| record.name.as_deref()),
                        title: record.map(|record| record.title.as_str()),
                        cwd: record.and_then(terminal_cwd),
                        start_cwd: record.map(|record| record.cwd.as_str()),
                        branch: git.and_then(|git| git.facts(pane)?.branch_or_sha()),
                        agent: board.get(pane)
                            .and_then(|entry| entry.agent.map(hertc_agent::agent_label)),
                        attention: board.attention(pane),
                    }
                },
            )
        })
        .collect();
    state.refresh(rows);
}

fn endpoint_workspace(entry: &EndpointState) -> Option<&Workspace> {
    entry.snapshot.as_ref()?.workspace.as_ref()
}

fn machine_endpoint<'a>(
    endpoints: &'a EndpointRegistry,
    target: &MachineTarget,
) -> Option<&'a EndpointState> {
    let entry = endpoints.get(target.endpoint())?;
    match target {
        MachineTarget::Endpoint(_) => Some(entry),
        MachineTarget::Managed { id, .. } => entry.machine(id).map(|_| entry),
    }
}

struct EndpointNavigation<'a> {
    endpoints: &'a EndpointRegistry,
    active: &'a ClientEndpointId,
    request: Option<ActivateEndpoint>,
    peek: Option<ActivateEndpoint>,
    diagnostic: Option<MachineTarget>,
    notification: Option<u64>,
    online: bool,
}

impl EndpointNavigation<'_> {
    fn focus(&mut self, target: EndpointFocusTarget) {
        self.request = Some(ActivateEndpoint {
            id: self.active.clone(),
            target: Some(target),
        });
    }

    fn select_machine(&mut self, target: MachineTarget, diagnostics: bool) {
        match target {
            MachineTarget::Endpoint(id) if !diagnostics => {
                self.request = Some(ActivateEndpoint { id, target: None });
            }
            target => self.diagnostic = Some(target),
        }
    }

    fn pane_target(&self, app: &App<'_>, pane: &str) -> Result<EndpointFocusTarget, app::Error> {
        let (space, tab) = app.space_tab_of(pane).ok_or_else(|| OpError::PaneNotFound(pane.to_owned()))
            .map_err(app::Error::Workspace)?;
        let mut target = EndpointFocusTarget::pane(app.workspace(), &space, &tab, pane)
            .map_err(app::Error::Workspace)?;
        if let EndpointFocusTarget::Pane { terminal, created_ms, .. } = &mut target {
            *created_ms = self.endpoints.get(self.active)
                .and_then(|entry| entry.snapshot.as_ref())
                .and_then(|snapshot| snapshot.terminals.iter().find(|record| record.address == *terminal))
                .map(|record| record.created_ms);
        }
        Ok(target)
    }

    fn focus_notification(&mut self, hits: &hits::Hits, notifications: &Policy) {
        if let Some(card) = notifications.visible().filter(|card| hits.notification_id == Some(card.id)) {
            self.request = Some(card.target.clone());
            self.notification = Some(card.id);
        }
    }

    fn agent_targets(&self, app: &App<'_>, sort: config::AgentPanelSort) -> Vec<ActivateEndpoint> {
        let active = self.endpoints.get(self.active).expect("活动 endpoint 已登记");
        aggregate_agent_rows(
            app.workspace(),
            &active.agents,
            sort,
            Some((self.endpoints.entries(), self.active)),
            Some((app.space(), app.tab())),
        )
            .into_iter()
            .filter(|row| !row.stale())
            .filter_map(|row| row.target())
            .collect()
    }

    fn focus_agent(&mut self, app: &App<'_>, sort: config::AgentPanelSort, action: Action) {
        let agents = self.agent_targets(app, sort);
        if agents.is_empty() {
            return;
        }
        let index = match action {
            Action::FocusAgent(index) => index.saturating_sub(1),
            Action::NextAgent | Action::PreviousAgent => {
                let focus = app.focus();
                let current = agents.iter().position(|entry| {
                    &entry.id == self.active && entry.target.as_ref().is_some_and(|target| Some(target.id()) == focus.as_deref())
                });
                match (current, action == Action::NextAgent) {
                    (Some(index), true) => (index + 1) % agents.len(),
                    (Some(index), false) => (index + agents.len() - 1) % agents.len(),
                    (None, true) => 0,
                    (None, false) => agents.len() - 1,
                }
            }
            _ => return,
        };
        self.request = agents.into_iter().nth(index);
    }

    fn entries(&self, app: &App<'_>) -> Vec<NavEntry> {
        self.endpoints.entries().iter().flat_map(|entry| {
            if entry.id == *self.active {
                app.space_ids().into_iter().map(NavEntry::Space).collect()
            } else if entry.connection().is_some() && let Some(workspace) = endpoint_workspace(entry) {
                workspace.spaces.iter().map(|space| NavEntry::EndpointSpace {
                    endpoint: entry.id.clone(), space: space.id.clone(),
                }).collect()
            } else {
                Vec::new()
            }
        }).collect()
    }
}

/// 当前 space 在 `workspace.spaces` 里的下标。
fn active_space_index(app: &App<'_>) -> usize {
    app.workspace()
        .spaces
        .iter()
        .position(|space| space.id == app.space())
        .unwrap_or(0)
}

/// 当前 tab 在当前 space 的 `tabs` 里的下标。
fn active_tab_index(app: &App<'_>) -> usize {
    app.workspace()
        .spaces
        .get(active_space_index(app))
        .and_then(|space| space.tabs.iter().position(|tab| tab.id == app.tab()))
        .unwrap_or(0)
}

/// 聚焦 pane 的原始 terminal title；记录缺失时为空。
fn focused_terminal_title<'a>(
    app: &App<'_>,
    records: &'a BTreeMap<String, TerminalRecord>,
) -> &'a str {
    app.focus()
        .and_then(|pane| {
            app.workspace()
                .panes()
                .into_iter()
                .find(|(id, _)| *id == pane)
                .map(|(_, terminal)| terminal.to_string())
        })
        .and_then(|terminal| records.get(&terminal))
        .map(|record| record.title.as_str())
        .unwrap_or("")
}

/// tab bar 右侧命令的兼容环境变量、执行目录与执行机器。
///
/// 事实取自连接的 core：socket 与会话来自本地端点；目录与机器取自聚焦 pane 的
/// 终端记录，目录不存在时留空。
fn tab_bar_command_context(
    endpoint: &Endpoint,
    records: &BTreeMap<String, TerminalRecord>,
    app: &App<'_>,
) -> (BTreeMap<String, String>, Option<String>, Option<String>) {
    let mut env = BTreeMap::new();
    if let Endpoint::Local(local) = endpoint {
        env.insert("HC_SOCKET".to_string(), local.socket.display().to_string());
        env.insert("HC_SESSION".to_string(), local.session.clone());
    }
    if let Some(terminal) = std::env::var_os("HC_TERMINAL_ID") {
        env.insert(
            "HC_TERMINAL_ID".to_string(),
            terminal.to_string_lossy().into_owned(),
        );
    }
    let Some(place) = worktree_place(app, records) else {
        return (env, None, None);
    };
    let cwd = std::path::Path::new(&place.cwd)
        .is_dir()
        .then(|| place.cwd.clone());
    (env, cwd, place.machine)
}

/// 聚焦 tab 里的 pane。
fn focused_tab_panes(app: &App<'_>) -> Vec<String> {
    let Some(tab) = app.workspace().tab(app.space(), app.tab()) else {
        return Vec::new();
    };
    let mut panes = Vec::new();
    tab.tree.panes(&mut panes);
    panes
        .into_iter()
        .map(|(pane, _)| pane.to_string())
        .collect()
}

/// 执行通知层给出的一组投递；外发失败写状态行并保留原因。
fn apply_notification_effects(
    effects: Vec<notification::Effect>,
    config: &config::Config,
    status: &mut String,
    status_until: &mut Option<Instant>,
    render: &mut RenderLoop,
) {
    for effect in effects {
        match effect {
            notification::Effect::Repaint => render.mark_dirty(),
            notification::Effect::Terminal { title, body } => {
                if let Err(reason) = notify::terminal::emit(
                    &notify::terminal::env_from_process(),
                    &title,
                    body.as_deref(),
                ) {
                    *status = format!("终端通知失败：{reason}");
                    *status_until = Some(Instant::now() + STATUS_TTL);
                }
            }
            notification::Effect::System { title, body } => {
                if let Err(reason) = notify::system::emit(&title, body.as_deref()) {
                    *status = format!("桌面通知失败：{reason}");
                    *status_until = Some(Instant::now() + STATUS_TTL);
                }
            }
            notification::Effect::Sound { kind, agent } => {
                let kind = match kind {
                    notification::Kind::NeedsAttention => sound::Kind::Request,
                    notification::Kind::Finished => sound::Kind::Done,
                };
                if let Err(reason) = sound::play(kind, agent, &config.ui.sound) {
                    *status = format!("声音播放失败：{reason}");
                    *status_until = Some(Instant::now() + STATUS_TTL);
                }
            }
        }
    }
}

/// 通知正文所需的结构上下文：space 名、序号，space 有多个 tab 时再给 tab 名。
fn notification_context(workspace: &Workspace, space: &str, tab: &str) -> Option<notification::Context> {
    let (index, space) = workspace.spaces.iter().enumerate().find(|(_, entry)| entry.id == space)?;
    let tab = space.tabs.iter().find(|entry| entry.id == tab)?;
    Some(notification::Context {
        space_label: space.label.clone(),
        space_index: index + 1,
        tab_label: (space.tabs.len() > 1).then(|| tab.label.clone()),
    })
}

/// 发给某个 attach 流的命令。
enum PaneCmd {
    Bytes(Vec<u8>),
    Release(Vec<u8>),
    Focus(bool),
    Resize(u16, u16),
}

type Attachments = BTreeMap<String, PaneAttachment>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct AttachTarget {
    space: String,
    tab: String,
    pane: String,
    terminal: String,
    created_ms: Option<u64>,
    popup: bool,
}

impl AttachTarget {
    /// 终端地址相同、生命周期身份是否一致。
    ///
    /// attach 可能在 terminal record 到达之前就建立，那时 `created_ms` 还是
    /// 未知。未知一侧是同一地址的同一 attach，不判为换代；两侧都已知时
    /// 必须相等。这条规则是「未知收敛到已知、已知不回退」的唯一判据，
    /// 所有跨来源（attach 目标、检测目标、record）的比较都走它。
    fn lifetime_matches(&self, created_ms: Option<u64>) -> bool {
        match (self.created_ms, created_ms) {
            (Some(mine), Some(theirs)) => mine == theirs,
            _ => true,
        }
    }

    /// 是否同一个 attach 目标（结构位置、终端地址与生命周期身份都一致）。
    fn same_target(&self, other: &AttachTarget) -> bool {
        self.space == other.space
            && self.tab == other.tab
            && self.pane == other.pane
            && self.terminal == other.terminal
            && self.popup == other.popup
            && self.lifetime_matches(other.created_ms)
            && other.lifetime_matches(self.created_ms)
    }

    fn is_current(&self, app: &App<'_>, records: &BTreeMap<String, TerminalRecord>) -> bool {
        app.workspace().tab(&self.space, &self.tab)
            .and_then(|tab| tab.tree.terminal(&self.pane)) == Some(self.terminal.as_str())
            && records
                .get(&self.terminal)
                .is_none_or(|record| self.lifetime_matches(Some(record.created_ms)))
    }

    fn is_current_with_popup(
        &self,
        app: &App<'_>,
        records: &BTreeMap<String, TerminalRecord>,
        popup: Option<&PopupPane>,
    ) -> bool {
        if !self.popup {
            return self.is_current(app, records);
        }
        app.workspace().tab(&self.space, &self.tab).is_some()
            && popup.is_some_and(|popup| {
                popup.owner_tab == self.tab && popup.pane_id() == self.pane
                    && popup.active_terminal().is_some_and(|terminal| {
                        terminal.address == self.terminal
                            && self.lifetime_matches(Some(terminal.created_ms))
                    })
            })
            && records.get(&self.terminal).is_none_or(|record| {
                record.state == "live" && self.lifetime_matches(Some(record.created_ms))
            })
    }
}

fn notification_target_presented(
    request: &ActivateEndpoint,
    active: &ClientEndpointId,
    app: &App<'_>,
    hits: &hits::Hits,
    attachments: &Attachments,
) -> bool {
    let Some(EndpointFocusTarget::Pane { space, tab, pane, terminal, created_ms }) = &request.target else {
        return false;
    };
    request.id == *active
        && space == app.space()
        && tab == app.tab()
        && hits.pane_visible(pane)
        && attachments.get(terminal).is_some_and(|attach| {
            attach.ready && attach.target.space == *space && attach.target.tab == *tab
                && attach.target.pane == *pane && attach.target.lifetime_matches(*created_ms)
        })
}

struct PaneAttachment {
    target: Arc<AttachTarget>,
    command: mpsc::UnboundedSender<PaneCmd>,
    ready: bool,
}

fn verify_activation(
    entry: &EndpointState,
    generation: u64,
    prepared: &PreparedEndpoint,
) -> Result<(), String> {
    if entry.generation() != generation || entry.connection().is_none_or(|connection| connection.client().is_closed()) {
        return Err(entry.error.clone().unwrap_or_else(|| "准备画面期间连接已变化".into()));
    }
    let snapshot = entry.snapshot.as_ref().expect("已连接的 endpoint 有快照");
    if snapshot.state_doc.version > prepared.app.doc_version() {
        return Err("准备画面期间结构已变化".into());
    }
    for pane in &prepared.panes {
        if let Some(record) = snapshot.terminals.iter().find(|record| record.address == pane.target.terminal)
            && Some(record.created_ms) != pane.target.created_ms
        {
            return Err(format!("终端 {} 的身份已变化", pane.target.terminal));
        }
    }
    Ok(())
}

/// 终端进入备用屏幕并在退出时恢复。
///
/// 只有 `ui.mouse_capture` 打开时才发鼠标开启序列；关掉时外层终端的鼠标
/// 事件不会到达本程序，右键菜单与拖拽随之不生效。
struct Screen {
    mouse: bool,
    #[cfg(unix)]
    keyboard_pushed: Cell<bool>,
}

impl Screen {
    fn enter(mouse_capture: bool) -> std::io::Result<Self> {
        let screen = Self {
            mouse: mouse_capture,
            #[cfg(unix)]
            keyboard_pushed: Cell::new(false),
        };
        screen.activate()?;
        Ok(screen)
    }

    fn activate(&self) -> std::io::Result<()> {
        enable_raw_mode()?;
        execute!(
            std::io::stdout(),
            EnterAlternateScreen,
            // 全屏绘制按绝对坐标换行，禁止宿主在右下角自动滚动。
            DisableLineWrap,
            EnableFocusChange,
            EnableBracketedPaste,
            crossterm::style::Print(host::HOST_COLOR_SCHEME_REPORT_ENABLE_SEQUENCE)
        )?;
        #[cfg(unix)]
        if !self.keyboard_pushed.get() {
            use crossterm::event::{KeyboardEnhancementFlags as Flags, PushKeyboardEnhancementFlags};
            let flags = Flags::DISAMBIGUATE_ESCAPE_CODES | Flags::REPORT_EVENT_TYPES | Flags::REPORT_ALTERNATE_KEYS;
            execute!(std::io::stdout(), PushKeyboardEnhancementFlags(flags))?;
            self.keyboard_pushed.set(true);
        }
        if self.mouse {
            write_stdout(&hertc::input::mouse::capture_sequence(true))
                .map_err(std::io::Error::other)?;
        }
        Ok(())
    }

    fn release(&self) -> std::io::Result<()> {
        // 先结束可能还开着的同步输出块：出错或中途退出时终端不会停在
        // "半帧" 状态。
        let sync = write_stdout(b"\x1b[?2026l");
        #[cfg(unix)]
        let keyboard = if self.keyboard_pushed.replace(false) {
            execute!(std::io::stdout(), crossterm::event::PopKeyboardEnhancementFlags)
        } else {
            Ok(())
        };
        #[cfg(not(unix))]
        let keyboard = Ok(());
        let tracking = execute!(
            std::io::stdout(),
            DisableFocusChange,
            DisableBracketedPaste,
            crossterm::style::Print(host::HOST_COLOR_SCHEME_REPORT_DISABLE_SEQUENCE)
        );
        let mouse = if self.mouse {
            write_stdout(&hertc::input::mouse::capture_sequence(false))
                .map_err(std::io::Error::other)
        } else {
            Ok(())
        };
        let screen = execute!(
            std::io::stdout(),
            crossterm::cursor::Show,
            EnableLineWrap,
            LeaveAlternateScreen,
            SetCursorStyle::DefaultUserShape
        );
        sync.map_err(|_| std::io::Error::other("结束同步输出失败"))
            .and(keyboard)
            .and(tracking)
            .and(mouse)
            .and(screen)
            .and(disable_raw_mode())
    }

    fn set_mouse_capture(&mut self, input: &InputReader, enabled: bool) -> Result<(), String> {
        if self.mouse != enabled {
            write_stdout(&hertc::input::mouse::capture_sequence(enabled))?;
            self.mouse = enabled;
            input.set_mouse_capture(enabled);
        }
        Ok(())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

/// 退出时清掉已放置的 kitty 图像。
///
/// 声明在 `Screen` 之后，保证先于离开备用屏执行；只有真正启用过图形才写。
struct KittyCleanup {
    active: Rc<Cell<bool>>,
}

impl KittyCleanup {
    fn new(active: Rc<Cell<bool>>) -> Self {
        Self { active }
    }
}

impl Drop for KittyCleanup {
    fn drop(&mut self) {
        if self.active.get() {
            let _ = write_stdout(&graphics::encode(&[GraphicsOp::Clear]));
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let (session_name, remote) = match cli::parse() {
        Ok(cli::Command::Connect { session, remote }) => (session, remote),
        Ok(cli::Command::Version) => {
            println!("hertc {}", hertc::update::current_label());
            return ExitCode::SUCCESS;
        }
        Ok(cli::Command::Update(mode)) => {
            return match hertc::update::run(mode).await {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("更新失败：{error}");
                    ExitCode::FAILURE
                }
            };
        }
        Ok(cli::Command::Machine(command)) => {
            return match command.run() {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            };
        }
        Err(message) => {
            if !message.is_empty() {
                eprintln!("{message}");
            }
            eprintln!("{}", cli::USAGE);
            return ExitCode::FAILURE;
        }
    };

    let catalog = if session_name.is_none() {
        match EndpointCatalog::load() {
            Ok(catalog) => Some(catalog),
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    let profile = catalog.as_ref().and_then(EndpointCatalog::selected);
    let (session_name, remote) = match profile {
        Some(profile) => (Some(profile.session.as_str()), Some(profile.target.as_str())),
        None => (session_name.as_deref(), remote.as_deref()),
    };
    let config_path = config::config_path();
    let (config, diagnostics) = match config::load(&config_path) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    hertc::i18n::set_language(config.ui.language);
    let connection =
        match session::connect_or_start(session_name, remote, config.autostart).await {
            Ok(connection) => connection,
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
        };
    let hello = connection.hello();
    if !std::io::stdout().is_terminal() {
        println!(
            "已连接会话 {}（{}）",
            connection.session(),
            connection.target()
        );
        println!(
            "core {} 协议代 {} framed={} 方法 {} 特性 {}",
            hello.version,
            hello.generation,
            hello.framed,
            hello.methods.len(),
            hello.features.join(",")
        );
        println!("{}", hertc::endpoint::attach_diagnostic(&connection));
        return ExitCode::SUCCESS;
    }

    let endpoint = connection.endpoint().clone();
    let reader = connection.client().clone();
    let mut app = match App::open(Terminals::owned(reader.clone()), Documents::owned(reader.clone())).await
    {
        Ok(app) => app,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let (endpoints, active_endpoint) = EndpointRegistry::start(connection, catalog.as_ref());
    let tasks = tokio::task::LocalSet::new();
    match tasks
        .run_until(run(
            endpoint,
            &mut app,
            reader,
            endpoints,
            active_endpoint,
            config_path,
            config,
            diagnostics,
        ))
        .await
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn start_shared_sync(
    endpoint: &Endpoint,
) -> (SharedSync, mpsc::UnboundedReceiver<SyncReport>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (SharedSync::start(endpoint.clone(), tx), rx)
}

async fn run(
    mut endpoint: Endpoint,
    app: &mut App<'static>,
    mut reader: hc_proto::client::Client,
    mut endpoints: EndpointRegistry,
    mut active_endpoint: ClientEndpointId,
    config_path: PathBuf,
    mut config: config::Config,
    diagnostics: Vec<config::Diagnostic>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (mut theme, theme_diagnostics) =
        hertc::render::theme::resolve_effective_theme(&config.theme, None, config.ui.accent);
    let mut watcher = Watcher::new(config_path.clone(), config.clone());
    let mut status = String::new();
    if app.migrated() {
        status.push_str(hertc::workspace::state::MIGRATION_NOTE);
        status.push(' ');
    }
    for diagnostic in &diagnostics {
        status.push_str(&diagnostic.to_string());
        status.push(' ');
    }
    for diagnostic in &theme_diagnostics {
        status.push_str(&diagnostic.to_string());
        status.push(' ');
    }
    let mut status_until: Option<Instant> = None;
    if !status.is_empty() {
        status_until = Some(Instant::now() + STATUS_TTL);
    }

    let mut router = Router::new(KeyMap::with_commands(&config.keys, &config.commands));
    for line in router.map().diagnostics() {
        status.push_str(line);
        status.push(' ');
    }
    if !status.is_empty() {
        status_until = Some(Instant::now() + STATUS_TTL);
    }
    if config.ui.sidebar_min_width == 0 {
        if !status.is_empty() {
            status.push(' ');
        }
        status.push_str("ui.sidebar_min_width 为 0，侧栏始终显示");
    }
    let mut notifications = Policy::new(&config.ui.toast, &config.ui.sound);
    let mut notification_focus = None;
    let mut tab_bar_status = tab_bar_status::TabBarStatus::new();
    let mut window_title = WindowTitle::new();
    for line in config::ui_diagnostics(&config.ui) {
        append_status(&mut status, &line);
    }
    if !status.is_empty() {
        status_until = Some(Instant::now() + STATUS_TTL);
    }
    let mut outer_focus = Focus::Unknown;
    let mut screen = Screen::enter(config.ui.mouse_capture)?;
    let kitty_active = Rc::new(Cell::new(false));
    let _kitty_cleanup = KittyCleanup::new(Rc::clone(&kitty_active));
    let mut terminal = Terminal::new(AnsiBackend::new(std::io::stdout()))?;
    // 全屏 resize 清除显示和绘制缓冲，stdin 始终由 reader 独占。
    terminal.resize(terminal.size()?.into())?;

    let mut input = InputReader::spawn(screen.mouse)?;
    let mut host_facts = host::unprobed_facts();
    let cell_query = host_facts.cell_px.is_none();
    input.expect_theme_replies(cell_query);
    host::send_theme_query(cell_query)?;

    let mut jobs = EndpointJobs::new(&reader);
    jobs.configure_chrome(&config.ui, &mut tab_bar_status, &mut window_title);
    let (shared_sync, mut sync_rx) = start_shared_sync(&endpoint);
    let mut shared_sync = Some(shared_sync);
    let mut shared_view = workspace_sync::SharedView::default();
    let mut last_sync_fingerprint = app.pending_sync_fingerprint();
    let mut where_sent: BTreeMap<String, String> = BTreeMap::new();
    let mut endpoint_error = None::<String>;
    let mut activation = None::<Activation>;
    let mut peek = None::<Peek>;
    let mut online = true;
    let mut agents = Agents::new();
    if config.ui.git {
        if let Some(reason) = Terminals::new(&reader).exec_unavailable() {
            status = format!("git：{reason}");
            status_until = Some(Instant::now() + STATUS_TTL);
        }
    }
    let (git_tx, mut git_rx) = mpsc::unbounded_channel();
    let mut git_focus = None;
    let worktree_unavailable = Terminals::new(&reader).exec_unavailable();
    let mut worktree = WorktreeUi::new(worktree_unavailable);
    let mut integration = IntegrationUi::new();
    let mut image_paste = image_paste::ImagePaste::new();
    if config.update_check {
        tokio::spawn(hertc::update::background());
    }
    let mut release_files = hertc::release_notes::ReleaseFiles::new();
    let mut tab_bar_state = chrome::TabBarState::default();
    let mut overlays = Overlays::new();
    if let Some((data, errors)) = release_files.poll() {
        overlays.releases = data;
        for error in errors {
            append_status(&mut status, &error);
            status_until = Some(Instant::now() + STATUS_TTL);
        }
    }
    let mut surface_hits = hits::Hits::default();
    let mut overlay_grab: Option<u16> = None;
    let (preferences, prefs_restored) = prefs::restore();
    let mut sidebar = Sidebar::new(preferences, config.ui.clone(), prefs::endpoint_key(&endpoint));
    if prefs_restored {
        if !status.is_empty() {
            status.push(' ');
        }
        status.push_str("偏好已从 herdrtui 迁移到 hertc");
        status_until = Some(Instant::now() + STATUS_TTL);
    }
    let mut reload_requested = false;

    let mut view = View::new(
        config.advanced.scrollback_limit_bytes,
        config.ui.pane_scrollbars,
    );
    let mut graphics = Graphics::new();
    let mut render = RenderLoop::default();
    let mut cursor_memory = HostCursorMemory::default();
    let mut full_redraw = false;
    let mut attachments = Attachments::new();
    let mut applied_rects: Vec<(String, String, Rect)> = Vec::new();
    let mut applied_popup = None;
    let mut popup_pending = None::<String>;
    let mut popup_pane = None;
    let mut input_leases = InputLeaseTable::default();
    let mut terminal_focus = None;
    let mut drag: Option<SplitterDrag> = None;
    let mut scroll_drag: Option<ScrollDrag> = None;
    let mut copy: Option<CopyState> = None;
    let mut navigate: Option<Navigate> = None;
    let mut sidebar_drag = None;
    let mut reorder: Option<ReorderDrag> = None;
    let mut osc: BTreeMap<String, OscScanner> = BTreeMap::new();
    let mut gesture: Option<SelectionGesture> = None;
    let mut pane_mouse_gesture: Option<PaneMouseGesture> = None;
    let mut link_pressed = false;
    let mut last_click: Option<(String, Point, Instant)> = None;
    let mut edge_scroll: Option<(isize, usize, u16)> = None;
    let mut edge_deadline: Option<Instant> = None;
    let mut clipboard_queue: Vec<String> = Vec::new();
    let mut clipboard_feedback: Option<Instant> = None;
    let mut last_poll = Instant::now();
    let mut app_due: Option<Instant> = None;
    let mut quit = false;
    let mut pending_mouse: VecDeque<MouseEvent> = VecDeque::new();
    // 队列里的事件还需要等一帧提交后才能按命中处理。
    let mut pending_mouse_wait = false;

    if let Err(error) = app.reconcile_command_panes().await {
        report_app_error(&mut status, &mut status_until, error);
    }
    // 首帧之前采纳一次 app 结构，避免先显示本地结构再跳。
    if let Some(entry) = endpoints.get(&active_endpoint)
        && let Some(snapshot) = entry.snapshot.as_ref()
        && adopt_app(&reader, snapshot, app, &mut status, &mut status_until,
            &mut shared_view, &entry.git, &agents.records, &mut where_sent).await {
        render.mark_dirty();
    }
    if config.onboarding.unwrap_or(true) {
        overlays.open(Overlay::new(OverlayKind::Onboarding), &mut router);
    }

    while !quit {
        let allow_announcement = online && peek.is_none() && activation.is_none() && !config.onboarding.unwrap_or(true);
        if overlays.reconcile_releases(&mut router, allow_announcement) {
            overlay_grab = None;
            render.mark_dirty();
        }
        let popup_slot = endpoints.get(&active_endpoint).and_then(|entry| entry.popup.pane.as_ref());
        let popup = popup_slot.filter(|popup| online && popup.occupies(app.tab()));
        let next_popup = popup.map(PopupPane::pane_id);
        if next_popup != popup_pane {
            if next_popup.is_some() {
                if !startup_overlay(&overlays) {
                    integration.close();
                    overlays.close(&mut router);
                }
                close_navigate(&mut router, &mut navigate);
                if let Some(state) = copy.take() {
                    exit_copy(&state, &mut view, &mut router);
                }
                router.reset_for_popup();
                drag = None;
                scroll_drag = None;
                sidebar_drag = None;
                reorder = None;
                gesture = None;
                last_click = None;
                edge_scroll = None;
                edge_deadline = None;
            }
            popup_pane = next_popup;
            render.mark_dirty();
        }
        if pane_mouse_gesture.as_ref().is_some_and(|gesture| {
            !config.ui.mouse_capture || outer_focus == Focus::Unfocused || startup_overlay(&overlays)
                || !gesture.is_current(app, &agents.records, &attachments, popup_slot)
        }) && let Some(gesture) = pane_mouse_gesture.take()
        {
            gesture.release(&mut view);
        }
        let cell_px = match config.ui.graphics {
            config::Graphics::Kitty => config.ui.graphics_cell_px.or(host_facts.cell_px),
            config::Graphics::Off => None,
        };
        let kitty_enabled = cell_px.is_some();
        if view.cell_px() != cell_px {
            if kitty_active.get() {
                clear_graphics(&mut graphics).map_err(std::io::Error::other)?;
            }
            view.set_cell_px(cell_px);
            view.reset_kitty();
            kitty_active.set(kitty_enabled);
            render.mark_dirty();
        }
        if (!config.ui.mouse_capture || outer_focus == Focus::Unfocused)
            && view.clear_link_hover()
        {
            render.mark_dirty();
        }
        if clipboard_feedback.is_some_and(|deadline| Instant::now() >= deadline) {
            clipboard_feedback = None;
            render.mark_dirty();
        }
        // 同步输出压住的帧到点就放行：程序不写结束标记时 pane 只等这一帧。
        if view.release_sync(Instant::now()) {
            render.mark_output();
        }
        // 只有队列里的事件确实要读新命中时才等这一帧；同一稳定区域里的
        // 连续滚轮在一次等待之后按序逐个处理，不再逐个等 16ms。
        if pending_mouse_wait
            && let Some(deadline) = render.next_frame_at()
        {
            tokio::time::sleep_until(deadline.into()).await;
        }
        if render.tick(Instant::now()) {
            pending_mouse_wait = false;
            if std::mem::take(&mut full_redraw) {
                // Fullscreen resize 重新写出整帧，stdin 始终由 reader 独占。
                terminal.resize(terminal.size()?.into())?;
                if kitty_enabled {
                    clear_graphics(&mut graphics).map_err(std::io::Error::other)?;
                    view.reset_kitty();
                }
            }
            let mut lifecycle = endpoints.get(&active_endpoint).and_then(|entry| {
                (entry.status() != "online")
                    .then_some((entry.label.as_str(), entry.status(), entry.status()))
            });
            // 重连详情可能长于整行，先显示有时限的操作反馈。
            let mut frame_status = status.clone();
            if let Some(reason) = &endpoint_error {
                append_status(&mut frame_status, reason);
            }
            if let Some(pending) = &activation
                && let Some(entry) = endpoints.get(&pending.request.id)
            {
                let progress = if pending.opening.is_some() {
                    "准备画面"
                } else if entry.connecting {
                    "连接中"
                } else {
                    entry.error.as_deref().unwrap_or("连接中")
                };
                let phase = if pending.opening.is_some() { "connecting" } else { entry.status() };
                lifecycle = Some((&entry.label, phase, progress));
                let connection = format!("{} · {progress}", entry.label);
                if !frame_status.is_empty() {
                    append_status(&mut frame_status, &connection);
                } else {
                    frame_status = connection;
                }
            } else if let Some(NavEntry::EndpointSpace { endpoint, space }) =
                navigate.as_ref().map(Navigate::selected_entry)
                && let Some(entry) = endpoints.get(endpoint)
                && let Some(workspace) = endpoint_workspace(entry)
                && let Some(space) = workspace.space(space)
            {
                append_status(
                    &mut frame_status,
                    &format!("{} / {}", entry.label, space.label),
                );
            }
            if config.ui.graphics == config::Graphics::Kitty && !kitty_enabled {
                append_status(&mut frame_status, KITTY_MISSING_PX);
            }
            if let Some(reason) = endpoints.get(&active_endpoint).and_then(|entry| entry.popup_error.as_deref()) {
                append_status(&mut frame_status, reason);
            }
            if let Some(overlay) = overlays.active_mut() {
                overlay.refresh_settings_theme(&config, host_facts.appearance());
                overlay.worktree_busy = worktree.busy;
            }
            let preview = overlays
                .active()
                .and_then(Overlay::settings_state)
                .and_then(|state| state.preview_theme())
                .map(|name| {
                    let mut preview = config.theme.clone();
                    preview.name = Some(name.to_owned());
                    preview.auto_switch = false;
                    hertc::render::theme::resolve_effective_theme(&preview, None, config.ui.accent).0
                });
            let (rects, drawn_hits) = draw(
                &mut terminal,
                app,
                &mut view,
                &host_facts.theme,
                preview.as_ref().unwrap_or(&theme),
                &tab_bar_status,
                &jobs.hostname,
                &mut sidebar,
                endpoint_error.as_deref(),
                &frame_status,
                &status,
                lifecycle,
                &endpoints.get(&active_endpoint).expect("活动 endpoint 已登记").agents,
                config.ui.git,
                &agents.records,
                &config.ui.sidebar,
                navigate.as_mut(),
                &mut tab_bar_state,
                reorder.as_ref(),
                &config.ui,
                overlays.menu(),
                overlays.active_mut(),
                &router,
                copy.as_ref(),
                gesture.as_ref().map(|gesture| &gesture.selection),
                &config.ui.toast,
                notifications.visible(),
                clipboard_feedback.is_some(),
                (&endpoints, &active_endpoint, online && !reader.is_closed()),
                peek.as_mut(),
                popup_slot,
                &mut cursor_memory,
            )?;
            if kitty_enabled {
                let mut pane_rects = drawn_hits.panes.clone();
                if let Some(popup) = &drawn_hits.popup {
                    pane_rects.push((popup.inner, popup.pane.clone()));
                }
                let occluders: Vec<Occluder> = drawn_hits
                    .occluders()
                    .map(|rect| Occluder { rect })
                    .collect();
                let mut failures = Vec::new();
                for (_, pane) in &pane_rects {
                    if let Err(reason) = view.refresh_kitty(pane) {
                        failures.push(reason);
                    }
                }
                if !failures.is_empty() {
                    set_status(&mut status, &mut status_until, failures.join(" "));
                }
                let view_ref: &View = &view;
                let mut images: Vec<
                    Box<
                        dyn Fn(u32) -> Result<hc_vt::kitty::ImageData, hc_vt::kitty::KittyError>
                            + '_,
                    >,
                > = Vec::new();
                let mut generations: Vec<
                    Box<dyn Fn(u32) -> Result<u64, hc_vt::kitty::KittyError> + '_>,
                > = Vec::new();
                for (_, pane) in &pane_rects {
                    let name = pane.clone();
                    images.push(Box::new(move |id| view_ref.image(&name, id)));
                    let name = pane.clone();
                    generations.push(Box::new(move |id| view_ref.image_generation(&name, id)));
                }
                let mut views = Vec::new();
                for (index, (rect, pane)) in pane_rects.iter().enumerate() {
                    if rect.w == 0 || rect.h == 0 {
                        continue;
                    }
                    let Some((generation, placements)) = view_ref.kitty(pane) else {
                        continue;
                    };
                    views.push(PaneView {
                        pane: pane.as_str(),
                        rect: *rect,
                        viewport_rows: view_ref.viewport_rows(pane),
                        scroll_offset: view_ref.offset_from_bottom(pane),
                        generation,
                        placements,
                        image: images[index].as_ref(),
                        image_generation: generations[index].as_ref(),
                    });
                }
                let popup_occluders: Vec<_> = drawn_hits.popup_occluders()
                    .map(|rect| Occluder { rect }).collect();
                let popup = drawn_hits.popup.as_ref()
                    .map(|hit| (hit.pane.as_str(), popup_occluders.as_slice()));
                let ops = graphics.frame_with_popup(&views, &occluders, popup);
                if !ops.is_empty() {
                    write_stdout(&graphics::encode(&ops))?;
                    // 放置图像前的 CUP 会把 IME 锚点带到图像左上角，
                    // 帧后写完了要立刻拉回最终光标。
                    terminal.backend_mut().reassert_frame_cursor()?;
                }
                if let Some(note) = graphics.take_note() {
                    set_status(&mut status, &mut status_until, note);
                }
            }
            if drawn_hits.overlay.is_some() || drawn_hits.mobile_switcher.is_some() {
                drag = None;
                scroll_drag = None;
                sidebar_drag = None;
                reorder = None;
                edge_scroll = None;
                edge_deadline = None;
                if gesture
                    .as_ref()
                    .is_some_and(|state| state.phase != mouse::SelectionPhase::Done)
                {
                    gesture = None;
                }
            }
            if pane_mouse_gesture.as_ref().is_some_and(|gesture| {
                drawn_hits.pane_content(&gesture.target.pane).is_none()
            }) && let Some(gesture) = pane_mouse_gesture.take()
            {
                gesture.release(&mut view);
            }
            let next_popup_rect = drawn_hits.popup.as_ref().map(|hit| (hit.pane.clone(), hit.inner));
            if online && (rects != applied_rects || next_popup_rect != applied_popup)
                && endpoints.get(&active_endpoint).and_then(|entry| entry.connection()).is_some()
            {
                sync_attachments(
                    &endpoint, &rects, drawn_hits.popup.as_ref(), popup_slot,
                    app, &agents.records, &mut attachments, &jobs.tx,
                );
                applied_rects = rects.clone();
                applied_popup = next_popup_rect;
            }
            if online
                && outer_focus != Focus::Unfocused
                && navigate.is_none()
                && peek.is_none()
                && let Some(entry) = endpoints.get_mut(&active_endpoint)
                && agents.acknowledge_presented(entry, app, &view, &drawn_hits, &attachments)
            {
                render.mark_dirty();
            }
            if let Some(id) = notification_focus {
                match notifications.visible().filter(|card| card.id == id) {
                    Some(card) if online
                        && app.focus().as_deref() == card.target.target.as_ref().map(EndpointFocusTarget::id)
                        && notification_target_presented(&card.target, &active_endpoint, app, &drawn_hits, &attachments) => {
                        notifications.focus_target(id, Instant::now());
                        notification_focus = None;
                        render.mark_dirty();
                    }
                    None => notification_focus = None,
                    _ => {}
                }
            }
            surface_hits = drawn_hits;
            let title = window_title.title(
                app.workspace(),
                active_space_index(app),
                active_tab_index(app),
                focused_terminal_title(app, &agents.records),
            );
            if let Some(bytes) = window_title.pending(title) {
                write_stdout(&bytes)?;
            }
            if let Some(state) = copy.as_ref()
                && rects
                    .iter()
                    .find(|(pane, _, _)| pane == &state.pane)
                    .is_none_or(|(_, _, rect)| (rect.w, rect.h) != state.content)
            {
                exit_copy(state, &mut view, &mut router);
                copy = None;
            }
            if let Some((direction, lines, col)) = edge_scroll
                && edge_deadline.is_none_or(|deadline| Instant::now() >= deadline)
                && let Some(state) = gesture.as_mut()
                && let Some(rect) = surface_hits.pane_content(&state.pane)
            {
                let step = isize::try_from(lines).unwrap_or(isize::MAX);
                view.scroll(&state.pane, if direction < 0 { step } else { -step });
                if let Some(scroll) = view.scrollback(&state.pane) {
                    let row = if direction < 0 {
                        geom::absolute_row(0, scroll)
                    } else {
                        geom::absolute_row(rect.h.saturating_sub(1), scroll)
                    };
                    state.drag(Point::new(row, col.min(rect.w - 1)));
                }
                edge_deadline = Some(Instant::now() + EDGE_SCROLL_REPEAT);
                render.mark_dirty();
            }
            if !clipboard_queue.is_empty() {
                match flush_clipboard(&mut clipboard_queue) {
                    Ok(()) => {
                        clipboard_feedback = Some(Instant::now() + CLIPBOARD_FEEDBACK_TTL);
                    }
                    Err(reason) => {
                        clipboard_feedback = None;
                        status = format!("复制失败：{reason}");
                        status_until = Some(Instant::now() + STATUS_TTL);
                    }
                }
                render.mark_dirty();
            }
        }

        // 卡片、完成证据与 tab bar 的到期时刻并进等待上限，不依赖帧节拍。
        let wait = notifications
            .next_deadline()
            .into_iter()
            .chain(clipboard_feedback)
            .chain(online.then(|| tab_bar_status.next_deadline()).flatten())
            .chain(activation.as_ref().map(|pending| pending.deadline))
            .chain(peek.as_ref().and_then(Peek::deadline))
            .chain(render.next_frame_at())
            .chain(view.sync_wake())
            .chain(app_due)
            .min()
            .map(|deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(WAIT_SLICE)
            })
            .unwrap_or(WAIT_SLICE);
        let entry = endpoints.get(&active_endpoint).expect("活动 endpoint 已登记");
        let popup = entry.popup.pane.as_ref().filter(|popup| popup.occupies(app.tab()));
        input_leases.retain_targets(|target| {
            online && !reader.is_closed() && target.is_current_with_popup(app, &agents.records, popup)
                && attachments.get(&target.terminal).is_some_and(|attach| {
                    Arc::ptr_eq(target, &attach.target) && !attach.command.is_closed()
                })
        });
        let popup_modal = popup.is_some() || popup_pending.as_deref() == Some(app.tab());
        let sidebar_interactive = config.ui.mouse_capture && outer_focus != Focus::Unfocused
            && overlays.active().is_none() && !popup_modal && surface_hits.mobile_switcher.is_none()
            && peek.is_none() && activation.is_none() && pane_mouse_gesture.is_none() && !link_pressed
            && drag.is_none() && scroll_drag.is_none() && sidebar_drag.is_none() && reorder.is_none()
            && gesture.as_ref().is_none_or(|g| g.phase == mouse::SelectionPhase::Done);
        if sidebar.extensions.sync(sidebar_interactive, &active_endpoint, app.space(), &surface_hits) {
            render.mark_dirty();
        }
        let input_attachment = if !online || entry.snapshot.is_none() || reader.is_closed()
            || peek.is_some() || startup_overlay(&overlays)
        {
            None
        } else if popup_modal {
            popup_attachment(app, &agents.records, &attachments, popup, &surface_hits)
        } else if matches!(router.stack().top(), Mode::Normal | Mode::Locked) {
            app.focus().and_then(|pane| app.terminal_of(&pane)).and_then(|terminal| {
                attachments.get(&terminal).filter(|attach| attach.target.is_current(app, &agents.records))
            })
        } else {
            None
        };
        sync_terminal_focus(&mut terminal_focus, input_attachment, outer_focus);
        let paste_attachment = (activation.is_none()
            && (popup_modal || router.stack().top() == Mode::Normal && !router.waiting_prefix()))
            .then_some(input_attachment).flatten();
        image_paste.update_target(Some(entry), paste_attachment, &agents.records);
        let replay = image_paste.replay.take();
        let replaying = replay.is_some();
        let image_read = image_paste.read.as_mut();
        let image_reading = image_read.is_some();
        let uploading = !image_paste.uploads.is_empty();
        let opening = activation.as_mut().and_then(|pending| pending.opening.as_mut());
        let observing = peek.as_mut();
        let received = match replay.or_else(|| pending_mouse.pop_front().map(InputEvent::Mouse)) {
            Some(event) => Ok(Some(UiEvent::Input(event))),
            None => {
                tokio::time::timeout(wait, async {
                    tokio::select! {
                        event = input.recv(), if !image_reading => event.map(UiEvent::Input),
                        Some(update) = endpoints.recv() => Some(UiEvent::Endpoint(update)),
                        Some(report) = sync_rx.recv(), if shared_sync.is_some() => Some(UiEvent::SharedSync(report)),
                        event = jobs.rx.recv(), if online && !reader.is_closed() => event,
                        Some(result) = agents.rx.recv() => Some(result),
                        Some(result) = git_rx.recv() => Some(result),
                        Some(error) = sidebar.extensions.failure() => Some(UiEvent::ExtensionFailed(error)),
                        Some(update) = integration.rx.recv() => Some(UiEvent::Integration(update)),
                        result = async {
                            (&mut image_read.expect("图片正在读取").task).await
                        }, if image_reading => Some(UiEvent::ImageRead(result)),
                        Some(result) = image_paste.uploads.join_next(), if uploading => Some(UiEvent::ImagePut(result)),
                        result = async {
                            opening.expect("有待接收的激活结果").prepared.as_mut().await
                        }, if opening.is_some() => Some(UiEvent::Activation(result)),
                        result = async {
                            observing.expect("Peek 正在观察").next().await
                        }, if observing.is_some() => Some(UiEvent::Peek(result)),
                    }
                })
                .await
            }
        };
        match received {
            Ok(Some(UiEvent::Input(InputEvent::Reply(reply)))) => {
                let old_appearance = host_facts.appearance();
                host::apply_reply(reply, &mut host_facts);
                let appearance = host_facts.appearance();
                if config.theme.auto_switch && old_appearance != appearance {
                    theme = hertc::render::theme::resolve_effective_theme(
                        &config.theme,
                        appearance,
                        config.ui.accent,
                    )
                    .0;
                    render.mark_dirty();
                }
                if matches!(reply, host::HostReply::Dark | host::HostReply::Light) {
                    input.expect_color_replies();
                    host::send_color_query()?;
                }
                if matches!(
                    reply,
                    host::HostReply::Foreground(_)
                        | host::HostReply::Background(_)
                        | host::HostReply::Palette(..)
                ) {
                    render.mark_dirty();
                }
            }
            Ok(Some(UiEvent::Input(InputEvent::Focus(focused)))) => {
                if !focused {
                    input_leases.release_all(&view, &attachments);
                }
                let next_focus = if focused {
                    Focus::Focused
                } else {
                    Focus::Unfocused
                };
                if outer_focus != next_focus {
                    outer_focus = next_focus;
                    if focused {
                        input.expect_appearance_reply();
                        host::send_appearance_query()?;
                        full_redraw |= config.ui.redraw_on_focus_gained;
                    }
                    render.mark_dirty();
                }
            }
            Ok(Some(UiEvent::Input(InputEvent::Resize))) => {
                sidebar.extensions.cancel();
                // 多次 resize 可能合并为一次事件，最终尺寸相同也要重建宿主网格。
                full_redraw = true;
                if let Some(state) = navigate.as_mut() {
                    state.reveal_mobile_workspace = true;
                }
                if let Some(cell_px) = host::ioctl_cell_px() {
                    host_facts.cell_px = Some(cell_px);
                } else {
                    input.expect_cell_size_reply();
                    host::send_cell_size_query()?;
                }
                render.mark_dirty();
            }
            Ok(Some(UiEvent::Input(InputEvent::InputRejected(reason)))) => {
                set_status(&mut status, &mut status_until, reason.to_owned());
                render.mark_dirty();
            }
            Ok(Some(UiEvent::Input(event))) => {
                // 初次同步前尚不知道 owner tab 是否有 popup。
                if online && !startup_overlay(&overlays)
                    && endpoints.get(&active_endpoint).is_some_and(|entry| entry.snapshot.is_none())
                {
                    continue;
                }
                if !replaying && image_paste.consume_release(&event) {
                    continue;
                }
                if let InputEvent::Key(key) = &event {
                    match key.input.action {
                        KeyAction::Press => input_leases.press(key, host_facts.keyboard_flags.is_some_and(|flags| flags & 2 != 0)),
                        KeyAction::Release => {
                            input_leases.release(key, &view, &attachments);
                            continue;
                        }
                        KeyAction::Repeat if input_leases.repeat(key, &view, &attachments, input_attachment) => continue,
                        KeyAction::Repeat => {}
                    }
                }
                if peek.is_some() {
                    let close = match &event {
                        InputEvent::Key(key) => {
                            let key = key.key_event();
                            key.kind == KeyEventKind::Press && key.code == KeyCode::Esc
                        }
                        InputEvent::Mouse(mouse) => {
                            mouse.kind == MouseEventKind::Down(MouseButton::Left)
                                && surface_hits.overlay.as_ref().is_some_and(|hits| {
                                    !hits.is_navigator() && hits.hit(mouse.column, mouse.row) == overlay_render::OverlayHit::Outside
                                })
                        }
                        _ => false,
                    };
                    if close {
                        peek = None;
                        render.mark_dirty();
                    }
                    continue;
                }
                if activation.is_some()
                    && let InputEvent::Key(key) = &event
                    && key.key_event().kind == KeyEventKind::Press
                    && key.key_event().code == KeyCode::Esc
                {
                    activation = None;
                    set_status(&mut status, &mut status_until, "已取消 endpoint 切换".into());
                    render.mark_dirty();
                    continue;
                }
                if !replaying && let Some(source) = image_paste.read_source(&event, router.map()) {
                    image_paste.start_read(event, source);
                    continue;
                }
                // 鼠标按命中帧处理：命中区域过期（终端网格与命中图不一致）时
                // 必须等一帧重新布局；点击与拖动还要等任何本地变化提交。滚动
                // 不改命中图，只在命中图过期或有本地变化待提交时等，所以连续
                // 输出时滚轮能直接处理。队列非空时一律排到队尾，保持顺序。
                let wheel = matches!(
                    &event,
                    InputEvent::Mouse(mouse) if matches!(
                        mouse.kind,
                        MouseEventKind::ScrollUp
                            | MouseEventKind::ScrollDown
                            | MouseEventKind::ScrollLeft
                            | MouseEventKind::ScrollRight
                    )
                );
                if let InputEvent::Mouse(mouse) = &event
                    && !matches!(mouse.kind, MouseEventKind::Moved | MouseEventKind::Drag(_))
                {
                    let size = terminal.size()?;
                    let expired = surface_hits
                        .area
                        .is_none_or(|rect| (rect.w, rect.h) != (size.width, size.height));
                    if expired {
                        render.mark_dirty();
                    }
                    // 滚动只要命中图不过期就不用等；点击与拖动等本地变化提交。
                    let pending_layout = if wheel {
                        render.local_is_dirty()
                    } else {
                        render.is_dirty()
                    };
                    let needs_frame = expired || pending_layout;
                    if needs_frame || !pending_mouse.is_empty() {
                        pending_mouse_wait |= needs_frame;
                        pending_mouse.push_back(*mouse);
                        continue;
                    }
                }
                if let InputEvent::Mouse(mouse) = &event
                    && let Some(changed) = sidebar.extensions.mouse(*mouse, &surface_hits, extensions::Facts {
                        app,
                        endpoint: endpoints.get(&active_endpoint).expect("活动 endpoint 已登记"),
                        online: online && !reader.is_closed(),
                        records: &agents.records,
                    })
                {
                    if view.clear_link_hover() || changed {
                        render.mark_dirty();
                    }
                    continue;
                }
                if !matches!(&event, InputEvent::Mouse(_))
                    && let Some(overlay) = overlays.active_mut()
                {
                    refresh_navigator(
                        overlay,
                        app,
                        &agents.records,
                        config.ui.git,
                        &endpoints,
                        &active_endpoint,
                    );
                }
                let mut navigation = EndpointNavigation {
                    endpoints: &endpoints,
                    active: &active_endpoint,
                    request: None,
                    peek: None,
                    diagnostic: None,
                    notification: None,
                    online: online && !reader.is_closed(),
                };
                handle_input(
                    event,
                    app,
                    &mut router,
                    &mut view,
                    &mut attachments,
                    &mut drag,
                    &mut terminal,
                    &config,
                    &mut status,
                    &mut status_until,
                    &mut quit,
                    &mut worktree,
                    &jobs.worktree,
                    &mut integration,
                    &agents.records,
                    &reader,
                    &mut overlays,
                    &surface_hits,
                    &mut overlay_grab,
                    &mut sidebar,
                    &mut reload_requested,
                    &mut scroll_drag,
                    &mut copy,
                    &mut gesture,
                    &mut pane_mouse_gesture,
                    &mut last_click,
                    &mut edge_scroll,
                    &mut edge_deadline,
                    &mut clipboard_queue,
                    &mut notifications,
                    &mut navigate,
                    &mut sidebar_drag,
                    &mut reorder,
                    &mut tab_bar_state,
                    &input,
                    &screen,
                    &mut link_pressed,
                    outer_focus,
                    &jobs.tx,
                    &mut navigation,
                    &mut popup_pending,
                    &mut input_leases,
                )
                .await;
                if let Some(target) = navigation.diagnostic {
                    if let Some(entry) = machine_endpoint(&endpoints, &target) {
                        if overlays.active().is_none_or(|overlay| overlay.kind() != OverlayKind::Navigator) {
                            overlays.open(Overlay::navigator(None), &mut router);
                        }
                        let state = overlays.active_mut().and_then(Overlay::navigator_state_mut)
                            .expect("machine 诊断使用 Navigator");
                        state.select(NavigatorTarget::Machine(target.clone()));
                        state.open_diagnostic(target);
                        entry.refresh_machines();
                    } else {
                        set_status(&mut status, &mut status_until, "machine 已变化".into());
                    }
                }
                let navigator_open = overlays.active().is_some_and(|overlay| overlay.kind() == OverlayKind::Navigator);
                if activation.as_ref().is_some_and(|pending| {
                    pending.navigator && !navigator_open || pending.switcher && navigate.is_none()
                }) {
                    activation = None;
                }
                if let Some(request) = navigation.peek {
                    activation = None;
                    notification_focus = None;
                    let entry = endpoints.get(&request.id).expect("Navigator 的 endpoint 已登记");
                    match Peek::open(request, entry) {
                        Ok(opened) => peek = Some(opened),
                        Err(error) => set_status(&mut status, &mut status_until, format!("Peek {}：{error}", entry.label)),
                    }
                }
                if let Some(request) = navigation.request {
                    activation = None;
                    notification_focus = None;
                    let retrying = request.target.is_none() && endpoints.retry(&request.id);
                    if retrying {
                        let entry = endpoints.get(&request.id).expect("重连的 endpoint 已登记");
                        set_status(&mut status, &mut status_until, format!("{}：连接中", entry.label));
                    }
                    if request.id == active_endpoint && navigation.online {
                        let result = async {
                            if let Some(target) = request.target {
                                app.reload().await?;
                                app.select_target(&target, false).await?;
                            }
                            Ok::<_, app::Error>(())
                        }.await;
                        if let Err(error) = result {
                            set_status(&mut status, &mut status_until, error.to_string());
                        } else {
                            if let Some(id) = navigation.notification {
                                notification_focus = Some(id);
                                close_navigate(&mut router, &mut navigate);
                            }
                            if navigator_open {
                                overlays.close(&mut router);
                            }
                        }
                    } else if request.id != active_endpoint {
                        let entry = endpoints.get(&request.id).expect("目标 endpoint 已登记");
                        if request.target.is_some() && entry.connection().is_none() {
                            let reason = entry.error.as_deref().unwrap_or("连接中");
                            set_status(&mut status, &mut status_until, format!("{}：{reason}", entry.label));
                        } else {
                            let switcher = navigate.is_some() && surface_hits.mobile_switcher.is_some();
                            let mut pending = Activation::new(request, navigator_open, switcher);
                            pending.notification = navigation.notification;
                            activation = Some(pending);
                        }
                    } else if !retrying {
                        let entry = endpoints.get(&request.id).expect("目标 endpoint 已登记");
                        let reason = entry.error.as_deref().unwrap_or("core 连接已断开");
                        set_status(&mut status, &mut status_until, format!("{}：{reason}", entry.label));
                    }
                }
                // 滚动只改滚动位置与发给 pane 的字节，不改命中图：别让滚动
                // 自己把下一帧变成「等命中」。浮层里的滚轮可能改条目行，仍按
                // 本地变化处理。
                if wheel && overlays.active().is_none() {
                    render.mark_output();
                } else {
                    render.mark_dirty();
                }
            }
            Ok(Some(UiEvent::Endpoint(update))) if update.id == active_endpoint => {
                let entry = endpoints.get(&update.id).expect("活动 endpoint 已登记");
                match update.change {
                    EndpointChange::Connecting => {
                        endpoint_error = Some(format!("{}：连接中", entry.label));
                        render.mark_dirty();
                    }
                    EndpointChange::Machines => {
                        attachments.retain(|_, attach| {
                            !attach.target.popup || !attach.command.is_closed()
                        });
                        applied_popup = None;
                        render.mark_dirty();
                    }
                    EndpointChange::Popup => render.mark_dirty(),
                    EndpointChange::Ready => {
                        let connection = entry.connection().expect("已同步的 endpoint 有连接");
                        let snapshot = entry.snapshot.as_ref().expect("已同步的 endpoint 有快照");
                        if !online {
                            let next_reader = connection.client().clone();
                            let reopened = app.reconnect(
                                Terminals::owned(next_reader.clone()),
                                Documents::owned(next_reader.clone()),
                            ).await;
                            if let Err(error) = reopened {
                                endpoint_error = Some(format!("{}：{error}", entry.label));
                                let _ = next_reader.close().await;
                                render.mark_dirty();
                                continue;
                            }
                            reader = next_reader;
                            endpoint = connection.endpoint().clone();
                            jobs = EndpointJobs::new(&reader);
                            jobs.configure_chrome(&config.ui, &mut tab_bar_status, &mut window_title);
                            if let Some(worker) = shared_sync.take() {
                                worker.stop();
                            }
                            let (worker, rx) = start_shared_sync(&endpoint);
                            shared_sync = Some(worker);
                            sync_rx = rx;
                            where_sent.clear();
                            let unavailable = Terminals::new(&reader).exec_unavailable();
                            if config.ui.git && let Some(reason) = unavailable.as_deref() {
                                set_status(&mut status, &mut status_until, format!("git：{reason}"));
                            }
                            worktree = WorktreeUi::new(unavailable);
                            overlays.integration_updates_available = false;
                            if let Err(error) = app.reconcile_command_panes().await {
                                report_app_error(&mut status, &mut status_until, error);
                            }
                        }
                        agents.set_records(snapshot.terminals.clone());
                        if let Err(error) = app.reload_snapshot(&snapshot.state_doc).await {
                            report_app_error(&mut status, &mut status_until, error);
                        }
                        app_due = Some(Instant::now());
                        online = true;
                        endpoint_error = None;
                        render.mark_dirty();
                    }
                    EndpointChange::Updated { inventory, state_doc, app_doc, ended } if online => {
                        let snapshot = entry.snapshot.as_ref().expect("已同步的 endpoint 有快照");
                        if inventory {
                            if sidebar_metadata_changed(&agents.records, &snapshot.terminals) {
                                render.mark_dirty();
                            }
                            agents.set_records(snapshot.terminals.clone());
                            let before = attachments.len();
                            attachments.retain(|_, attach| attach.target.is_current_with_popup(
                                app, &agents.records, entry.popup.pane.as_ref(),
                            ));
                            if attachments.len() != before {
                                applied_rects.clear();
                                applied_popup = None;
                                render.mark_dirty();
                            }
                        }
                        if state_doc {
                            if let Err(error) = app.reload_snapshot(&snapshot.state_doc).await {
                                report_app_error(&mut status, &mut status_until, error);
                            }
                            render.mark_dirty();
                        }
                        if (app_doc || ended.is_some()) && app_due.is_none() {
                            app_due = Some(Instant::now() + APP_DEBOUNCE);
                        }
                        if (app_doc || state_doc || ended.is_some())
                            && let Some(worker) = shared_sync.as_ref()
                        {
                            worker.wake(false);
                        }
                        if let Some(event) = ended
                            && let Some(terminal) = event.terminal.as_deref()
                        {
                            match app.close_ended_command_pane(terminal).await {
                                Ok(false) => {}
                                Ok(true) => {
                                    let end = if event.kind == event_kind::REMOVED {
                                        PaneEnd::Gone
                                    } else {
                                        PaneEnd::from_terminal_end(&event.data)
                                    };
                                    set_status(&mut status, &mut status_until, end.text());
                                    render.mark_dirty();
                                }
                                Err(error) => {
                                    report_app_error(&mut status, &mut status_until, error);
                                    render.mark_dirty();
                                }
                            }
                        }
                    }
                    EndpointChange::Disconnected(reason) => {
                        endpoint_error = Some(format!("{} 重连等待：{reason}", entry.label));
                        render.mark_dirty();
                        // 每次重试都更新诊断，只有丢失活动连接时才释放它的输入和任务。
                        if !online {
                            continue;
                        }
                        online = false;
                        tab_bar_status.disconnect();
                        input_leases = InputLeaseTable::default();
                        if let Some(gesture) = pane_mouse_gesture.take() {
                            gesture.release(&mut view);
                        }
                        jobs.rx.close();
                        if let Some(worker) = shared_sync.take() {
                            worker.stop();
                        }
                        worktree = WorktreeUi::new(Some(reason));
                        attachments.clear();
                        applied_rects.clear();
                        applied_popup = None;
                        popup_pending = None;
                        app_due = None;
                        osc.clear();
                        if overlays.active().is_none_or(|overlay| overlay.integration_confirming().is_none()) {
                            integration.close();
                            if overlays.active().is_some_and(|overlay| overlay.kind() != OverlayKind::Navigator) {
                                overlays.close(&mut router);
                                overlay_grab = None;
                            }
                        }
                        if let Some(state) = copy.take() {
                            exit_copy(&state, &mut view, &mut router);
                        }
                        notification_focus = None;
                        drag = None;
                        scroll_drag = None;
                        sidebar_drag = None;
                        reorder = None;
                        gesture = None;
                        edge_scroll = None;
                        edge_deadline = None;
                    }
                    EndpointChange::Updated { .. } => {}
                }
            }
            Ok(Some(UiEvent::Endpoint(update))) => {
                if let EndpointChange::Disconnected(reason) = update.change
                    && activation.as_ref().is_some_and(|pending| pending.request.id == update.id)
                {
                    let entry = endpoints.get(&update.id).expect("目标 endpoint 已登记");
                    set_status(&mut status, &mut status_until, format!("{}：{reason}", entry.label));
                    activation = None;
                }
                render.mark_dirty();
            }
            Ok(Some(UiEvent::Peek(result))) => {
                let current = peek.as_mut().expect("Peek 更新属于当前观察流");
                if let Err(error) = result.and_then(|update| current.update(update, &host_facts.theme)) {
                    let entry = endpoints.get(&current.request.id).expect("Peek 的 endpoint 已登记");
                    set_status(&mut status, &mut status_until, format!("Peek {}：{error}", entry.label));
                    peek = None;
                }
                render.mark_dirty();
            }
            Ok(Some(UiEvent::Activation(result))) => {
                let pending = activation.take().expect("激活结果属于当前请求");
                let opening = pending.opening.expect("激活结果属于已打开的请求");
                let entry = endpoints.get(&pending.request.id).expect("目标 endpoint 已登记");
                let ready = result.and_then(|prepared| {
                    verify_activation(entry, opening.generation, &prepared)?;
                    Ok(prepared)
                });
                let prepared = match ready {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        set_status(&mut status, &mut status_until, format!("{}：{error}", entry.label));
                        render.mark_dirty();
                        continue;
                    }
                };
                if opening.layout != ActivationLayout::new(terminal.size()?, &sidebar, &config.ui) {
                    activation = Some(Activation { opening: None, ..pending });
                    continue;
                }
                let connection = entry.connection().expect("目标 endpoint 已通过连接复核");
                let mut next_view = View::new(config.advanced.scrollback_limit_bytes, config.ui.pane_scrollbars);
                next_view.set_cell_px(cell_px);
                let rects: Vec<_> = prepared.panes.iter().map(|pane| (pane.target.pane.as_str(), pane.content)).collect();
                let visible: Vec<_> = rects.iter().map(|(pane, _)| (*pane).to_owned()).collect();
                next_view.sync_visible(&rects, &visible);
                if let Err(error) = prepared.panes.iter().try_for_each(|pane| {
                    next_view.repaint(&pane.target.pane, &pane.first_frame, &host_facts.theme)
                }) {
                    set_status(&mut status, &mut status_until, format!("{}：重建 pane 画面失败：{error}", entry.label));
                    render.mark_dirty();
                    continue;
                }
                if let Some(gesture) = pane_mouse_gesture.take() {
                    gesture.release(&mut view);
                }
                if let Some(state) = copy.take() {
                    exit_copy(&state, &mut view, &mut router);
                }
                if kitty_enabled {
                    clear_graphics(&mut graphics).map_err(std::io::Error::other)?;
                }
                jobs.rx.close();
                active_endpoint = pending.request.id;
                endpoint = connection.endpoint().clone();
                reader = connection.client().clone();
                *app = prepared.app;
                view = next_view;
                jobs = EndpointJobs::new(&reader);
                jobs.configure_chrome(&config.ui, &mut tab_bar_status, &mut window_title);
                if let Some(worker) = shared_sync.take() {
                    worker.stop();
                }
                let (worker, rx) = start_shared_sync(&endpoint);
                shared_sync = Some(worker);
                sync_rx = rx;
                shared_view = workspace_sync::SharedView::default();
                where_sent.clear();
                let unavailable = Terminals::new(&reader).exec_unavailable();
                worktree = WorktreeUi::new(unavailable);
                integration.close();
                overlays.integration_updates_available = false;
                agents.set_records(prepared.records);
                tab_bar_state = chrome::TabBarState::default();
                attachments.clear();
                for pane in prepared.panes {
                    if let Some(entry) = endpoints.get_mut(&active_endpoint) {
                        agents.observe_bytes(entry, &pane.target, &pane.first_frame, true);
                    }
                    let command = spawn_attach(endpoint.clone(), pane.target.clone(), pane.content.w, pane.content.h, &jobs.tx, Some(pane.attached));
                    attachments.insert(pane.target.terminal.clone(), PaneAttachment { target: pane.target, command, ready: true });
                }
                applied_rects.clear();
                applied_popup = None;
                popup_pending = None;
                popup_pane = None;
                input_leases = InputLeaseTable::default();
                surface_hits = hits::Hits::default();
                overlays.close(&mut router);
                close_navigate(&mut router, &mut navigate);
                overlay_grab = None;
                notification_focus = pending.notification;
                drag = None;
                scroll_drag = None;
                sidebar_drag = None;
                reorder = None;
                gesture = None;
                link_pressed = false;
                last_click = None;
                edge_scroll = None;
                edge_deadline = None;
                osc.clear();
                app_due = Some(Instant::now());
                online = true;
                endpoint_error = None;
                status.clear();
                status_until = None;
                render.mark_dirty();
            }
            Ok(Some(UiEvent::Attach { target, event })) => {
                let popup = endpoints.get(&active_endpoint)
                    .and_then(|entry| entry.popup.pane.as_ref());
                if attachments.get(&target.terminal).is_none_or(|attach| !Arc::ptr_eq(&attach.target, &target))
                    || !target.is_current_with_popup(app, &agents.records, popup)
                {
                    continue;
                }
                let pane = &target.pane;
                let repaint = matches!(&event, PaneEvent::Repaint(_));
                // 终端输出只改单元格，命中图不变；流结束会改 attach 与结构。
                let output_only = matches!(&event, PaneEvent::Output(_) | PaneEvent::Repaint(_));
                match event {
                    PaneEvent::Output(bytes) | PaneEvent::Repaint(bytes) => {
                        if !target.popup && let Some(entry) = endpoints.get_mut(&active_endpoint) {
                            agents.observe_bytes(entry, &target, &bytes, repaint);
                        }
                        observe_clipboard_bytes(
                            &mut osc, pane, &bytes, &mut clipboard_queue, &mut status, &mut status_until,
                        );
                        if !target.popup && config.ui.git && let Some(entry) = endpoints.get_mut(&active_endpoint) {
                            let now = Instant::now();
                            if repaint {
                                entry.git.request_now(pane, now);
                            } else {
                                entry.git.note_output(pane, now);
                            }
                        }
                        if repaint {
                            view.repaint(pane, &bytes, &host_facts.theme)
                                .map_err(|error| std::io::Error::other(format!("重建 pane 画面失败：{error}")))?;
                            attachments.get_mut(&target.terminal).expect("已复核 attach").ready = true;
                            if kitty_enabled {
                                clear_graphics(&mut graphics).map_err(std::io::Error::other)?;
                            }
                        } else {
                            view.feed(pane, &bytes);
                        }
                    }
                    PaneEvent::Closed(end) => {
                        attachments.get_mut(&target.terminal).expect("已复核 attach").ready = false;
                        if target.popup {
                            if matches!(end, PaneEnd::Kept(_)) {
                                set_status(&mut status, &mut status_until, format!("popup：{}", end.text()));
                            }
                        } else if matches!(end, PaneEnd::Kept(_)) {
                            set_status(&mut status, &mut status_until, format!("{pane}：{}，结构保留", end.text()));
                        } else {
                            match app.close_ended_pane(pane, &target.terminal).await {
                                Ok(false) => {}
                                Ok(true) => set_status(&mut status, &mut status_until, format!("{pane}：{}", end.text())),
                                Err(error) => report_app_error(&mut status, &mut status_until, error),
                            }
                        }
                    }
                }
                if output_only {
                    render.mark_output();
                } else {
                    render.mark_dirty();
                }
            }
            Ok(Some(UiEvent::GitFacts { endpoint, generation, request, result })) => {
                if let Some(entry) = endpoints.get_mut(&endpoint)
                    && entry.generation() == generation
                    && entry.connection().is_some_and(|connection| !connection.client().is_closed())
                    && let Some(Finished { changed, failure, requested }) = entry.git.finish(
                        &request,
                        result.clone(),
                    )
                {
                    if changed {
                        render.mark_dirty();
                    }
                    if let Some(reason) = failure
                        && result.as_ref().err().is_some_and(probe::ProbeError::reportable)
                    {
                        set_status(&mut status, &mut status_until, format!("{}：{reason}", entry.label));
                        render.mark_dirty();
                    }
                    if endpoint == active_endpoint && !requested.is_empty() {
                        worktree.probe_done(
                            &requested, result, app, &jobs.worktree, &mut overlays, &mut router,
                            &config, &mut status, &mut status_until,
                        ).await;
                        render.mark_dirty();
                    }
                }
            }
            Ok(Some(UiEvent::WorktreePlace { purpose, result })) => {
                match result {
                    Ok(place) => worktree.probe = Some((place, purpose)),
                    Err(reason) => {
                        worktree.busy = false;
                        worktree.set_error(&mut overlays, reason.clone());
                        worktree.report(reason, &mut status, &mut status_until);
                    }
                }
                render.mark_dirty();
            }
            Ok(Some(UiEvent::WorktreeList(result))) => {
                worktree.listed(result, app, &mut overlays, &mut router, &mut status, &mut status_until).await;
                render.mark_dirty();
            }
            Ok(Some(UiEvent::WorktreeDone { kind, result })) => {
                worktree
                    .done(
                        kind,
                        result,
                        &jobs.worktree,
                        &mut overlays,
                        &mut router,
                        &mut status,
                        &mut status_until,
                    );
                render.mark_dirty();
            }
            Ok(Some(UiEvent::WorktreeRemoved(result))) => {
                worktree.removed(result, &mut overlays, &mut router, &mut status, &mut status_until);
                render.mark_dirty();
            }
            Ok(Some(UiEvent::WorktreeRecovered(result))) => {
                jobs.worktree_recovery_due = Some(Instant::now() + WORKTREE_RECOVERY_INTERVAL);
                if let Err(reason) = result {
                    worktree.report(reason, &mut status, &mut status_until);
                    render.mark_dirty();
                }
            }
            Ok(Some(UiEvent::Integration(update))) => {
                let overlay = overlays.active_mut().filter(|overlay| overlay.kind() == OverlayKind::Settings);
                if let Some(message) = integration.update(update, overlay) {
                    set_status(&mut status, &mut status_until, message);
                }
                render.mark_dirty();
            }
            Ok(Some(UiEvent::ImageRead(result))) => {
                if let Some(message) = image_paste.finish_read(result) {
                    set_status(&mut status, &mut status_until, message);
                    render.mark_dirty();
                }
            }
            Ok(Some(UiEvent::ImagePut(result))) => {
                if let Some(message) = image_paste.finish_upload(result, &mut view, &attachments) {
                    set_status(&mut status, &mut status_until, message);
                }
                render.mark_dirty();
            }
            Ok(Some(UiEvent::IntegrationStatus { outdated })) => {
                if overlays.integration_updates_available != outdated {
                    overlays.integration_updates_available = outdated;
                    render.mark_dirty();
                }
            }
            Ok(Some(UiEvent::HiddenRead {
                endpoint,
                generation,
                target,
                result,
            })) => {
                let Some(entry) = endpoints.get(&endpoint) else { continue };
                let current = endpoint == active_endpoint;
                if !agents.accept_hidden(entry, current.then_some(&*app), &target, generation, &result) {
                    continue;
                }
                let Err((error, not_found)) = result else { continue };
                if !current || !target.is_current(app, &agents.records) {
                    continue;
                }
                let AttachTarget { pane, terminal, .. } = target;
                // core 里没有这个终端了：结构里的引用已经失效，与终端自己结束走同一条清理。
                if not_found {
                    match app.close_ended_pane(&pane, &terminal).await {
                        Ok(false) => {}
                        Ok(true) => {
                            status = format!("{pane}：{}", PaneEnd::Gone.text());
                            status_until = Some(Instant::now() + STATUS_TTL);
                        }
                        Err(error) => {
                            status = format!("{pane}：关闭 pane 失败 {error}");
                            status_until = Some(Instant::now() + STATUS_TTL);
                        }
                    }
                } else {
                    status = format!("{pane}：屏幕读取失败 {error}");
                    status_until = Some(Instant::now() + STATUS_TTL);
                }
                render.mark_dirty();
            }
            Ok(Some(UiEvent::Hostname { generation, result })) => {
                if generation == tab_bar_status.generation() {
                    match result {
                        Ok(name) => {
                            jobs.hostname = name;
                            window_title.configure(&config.ui.window_title, &jobs.hostname);
                        }
                        Err(reason) => set_status(&mut status, &mut status_until, format!("hostname：{reason}")),
                    }
                    render.mark_dirty();
                }
            }
            Ok(Some(UiEvent::TabBarDatetime { generation, result })) => {
                let outcome = tab_bar_status.datetime_finished(generation, result, Instant::now());
                if let Some(report) = outcome.report {
                    set_status(&mut status, &mut status_until, report);
                    render.mark_dirty();
                }
                if outcome.changed {
                    render.mark_dirty();
                }
            }
            Ok(Some(UiEvent::TabBarCommand {
                generation,
                index,
                result,
            })) => {
                let outcome = tab_bar_status.finished(generation, index, result);
                if let Some(report) = outcome.report {
                    append_status(&mut status, &report);
                    status_until = Some(Instant::now() + STATUS_TTL);
                }
                if outcome.changed {
                    render.mark_dirty();
                }
            }
            Ok(Some(UiEvent::ShellCommandDone(text))) => {
                set_status(&mut status, &mut status_until, text);
                render.mark_dirty();
            }
            Ok(Some(UiEvent::PopupCommandDone(result))) => {
                popup_pending = None;
                match result {
                    Ok(popup) => endpoints.get_mut(&active_endpoint)
                        .expect("活动 endpoint 已登记").observe_popup(popup),
                    Err(error) => set_status(&mut status, &mut status_until, error.to_string()),
                }
                render.mark_dirty();
            }
            Ok(Some(UiEvent::SharedSync(report))) => {
                if app.remove_resolved_shared(&report.resolved) {
                    render.mark_dirty();
                }
                if !report.messages.is_empty() {
                    app_due = Some(Instant::now() + APP_DEBOUNCE);
                }
                if let Some(message) = report.messages.first() {
                    set_status(&mut status, &mut status_until, message.clone());
                    render.mark_dirty();
                }
            }
            Ok(Some(UiEvent::ExtensionFailed(error))) => {
                set_status(&mut status, &mut status_until, error.message().to_owned());
                render.mark_dirty();
            }
            Ok(Some(UiEvent::OpenLinkFailed(error))) => {
                set_status(
                    &mut status,
                    &mut status_until,
                    format!("打开链接失败：{error}"),
                );
                render.mark_dirty();
            }
            Ok(None) => {
                if let Some(error) = input.take_failure() {
                    return Err(std::io::Error::other(format!("读取宿主终端失败：{error}")).into());
                }
                break;
            }
            Err(_) => {}
        }

        if app_due.is_some_and(|due| Instant::now() >= due) {
            app_due = None;
            if let Some(entry) = endpoints.get(&active_endpoint)
                && let Some(snapshot) = entry.snapshot.as_ref()
                && adopt_app(&reader, snapshot, app, &mut status, &mut status_until,
                    &mut shared_view, &entry.git, &agents.records, &mut where_sent).await {
                render.mark_dirty();
            }
        }

        // 焦点历史的唯一观察点：任何路径改变焦点都在这里记下变化前的目标。
        app.observe_focus();
        let sync_fingerprint = app.pending_sync_fingerprint();
        let flush_sync = app.take_sync_flush();
        if sync_fingerprint != last_sync_fingerprint || flush_sync {
            last_sync_fingerprint = sync_fingerprint;
            if let Some(worker) = shared_sync.as_ref() {
                worker.wake(flush_sync);
            }
        }

        if reload_requested {
            reload_requested = false;
            if apply_reload(
                watcher.reload_now(),
                &mut config,
                &mut sidebar,
                &mut router,
                host_facts.appearance(),
                &mut theme,
                &mut view,
                &mut status,
                &mut status_until,
                &mut notifications,
                &mut tab_bar_status,
                &mut window_title,
                &mut jobs,
                &input,
                &mut screen,
            ) {
                render.mark_dirty();
            }
        }

        let now = Instant::now();
        if online && !worktree.busy
            && jobs.worktree_recovery_due.is_some_and(|due| now >= due)
            && workspace_worktree::remove::needs_recovery(app.workspace())
            && jobs.worktree.send(WorktreeJob::Recover).is_ok()
        {
            jobs.worktree_recovery_due = None;
        }
        if let Some(current) = &peek {
            let entry = endpoints.get(&current.request.id).expect("Peek 的 endpoint 已登记");
            let workspace = if current.request.id == active_endpoint { Some(app.workspace()) } else { endpoint_workspace(entry) };
            let result = if current.deadline().is_some_and(|deadline| now >= deadline) {
                Err("等待观察画面超时".into())
            } else {
                workspace.ok_or_else(|| "目标结构已变化".into()).and_then(|workspace| current.validate(entry, workspace))
            };
            if let Err(error) = result {
                set_status(&mut status, &mut status_until, format!("Peek {}：{error}", entry.label));
                peek = None;
                render.mark_dirty();
            }
        }
        if let Some(pending) = activation.as_mut() {
            let entry = endpoints.get(&pending.request.id).expect("目标 endpoint 已登记");
            if now >= pending.deadline {
                let reason = entry.error.as_deref().unwrap_or("等待结构或 attach 首帧超时");
                set_status(&mut status, &mut status_until, format!("{}：{reason}", entry.label));
                activation = None;
                render.mark_dirty();
            } else if pending.opening.is_none()
                && let Some(connection) = entry.connection().filter(|connection| !connection.client().is_closed())
            {
                let geometry = ActivationLayout::new(terminal.size()?, &sidebar, &config.ui);
                pending.open(connection.clone(), entry.generation(), geometry);
                render.mark_dirty();
            }
        }
        let focus = (active_endpoint.clone(), app.space().to_owned(), app.tab().to_owned(), app.focus());
        let focus_changed = git_focus.as_ref() != Some(&focus);
        git_focus = Some(focus);
        let git_layout = chrome::layout(terminal.size()?.into(), sidebar.layout_options(app.tab_count()));
        let navigation_git = overlays.active().is_some_and(|overlay| overlay.kind() == OverlayKind::Navigator)
            || (!git_layout.mobile_header.is_empty() && navigate.is_some() && overlays.active().is_none());
        let sidebar_visible = git_layout.sidebar.is_some_and(|rect| !rect.is_empty());
        let sidebar_git = sidebar_visible && !git_layout.sidebar_collapsed;
        if sync_git(
            &mut endpoints, &active_endpoint, app, &agents.records, config.ui.git,
            navigation_git || sidebar_git, sidebar_visible, focus_changed,
            worktree.probe.as_ref().map(|(place, _)| place),
            &git_tx, now,
        ) {
            render.mark_dirty();
        }
        if let Some(entry) = endpoints.get(&active_endpoint) {
            let labels = derived_space_labels(app.workspace(), &entry.git, &agents.records);
            match app.apply_space_labels(&labels, &entry.git).await {
                Ok(true) => {
                    render.mark_dirty();
                    if let Err(error) = reconcile_where(
                        app,
                        &shared_view,
                        &entry.git,
                        &agents.records,
                        &mut where_sent,
                        &mut status,
                        &mut status_until,
                        shared_sync.as_ref(),
                    )
                    .await
                    {
                        report_app_error(&mut status, &mut status_until, error);
                    }
                }
                Ok(false) => {}
                Err(error) => report_app_error(&mut status, &mut status_until, error),
            }
        }
        if online {
            if let Some(generation) = tab_bar_status.due_datetime(now) {
                let client = reader.clone();
                let tx = jobs.tx.clone();
                tokio::spawn(async move {
                    let result = endpoint_datetime(&client).await;
                    let _ = tx.send(UiEvent::TabBarDatetime { generation, result });
                });
            }
            let (command_env, command_cwd, command_on) = tab_bar_command_context(&endpoint, &agents.records, app);
            for request in tab_bar_status.due_commands(now, command_env, command_cwd, command_on) {
                let _ = jobs.tab_bar.send(request);
            }
        }

        let (board_changed, errors, observations) =
            agents.tick(&mut endpoints, &active_endpoint, app, &view, &applied_rects, outer_focus);
        if board_changed {
            render.mark_dirty();
        }
        if let Some(error) = errors.into_iter().next() {
            status = error;
            status_until = Some(Instant::now() + STATUS_TTL);
            render.mark_dirty();
        }
        let displayed = |target: &ActivateEndpoint| {
            online && peek.is_none() && navigate.is_none()
                && notification_target_presented(target, &active_endpoint, app, &surface_hits, &attachments)
        };
        for mut observation in observations {
            observation.target_active = displayed(&observation.target);
            let effects = notifications.observe(observation);
            apply_notification_effects(
                effects,
                &config,
                &mut status,
                &mut status_until,
                &mut render,
            );
        }
        let lookup = |request: &ActivateEndpoint| {
            let entry = endpoints.get(&request.id)?;
            if entry.connection().is_none_or(|connection| connection.client().is_closed()) {
                return None;
            }
            let target @ EndpointFocusTarget::Pane { pane, terminal, created_ms, .. } = request.target.as_ref()? else {
                return None;
            };
            let record = if request.id == active_endpoint {
                target.validate(app.workspace()).ok()?;
                agents.records.get(terminal)?
            } else {
                let snapshot = entry.snapshot.as_ref()?;
                target.validate(snapshot.workspace.as_ref()?).ok()?;
                snapshot.terminals.iter().find(|record| record.address == *terminal)?
            };
            if record.state != "live" || Some(record.created_ms) != *created_ms {
                return None;
            }
            let agent = entry.agents.get(pane)?;
            Some(PaneState { state: agent.state, seen: agent.seen })
        };
        let effects = notifications.tick(&lookup, &|target| Some((displayed(target), outer_focus)), Instant::now());
        apply_notification_effects(
            effects,
            &config,
            &mut status,
            &mut status_until,
            &mut render,
        );

        if last_poll.elapsed() >= CONFIG_POLL {
            last_poll = Instant::now();
            if let Some((data, errors)) = release_files.poll() {
                if overlays.releases != data {
                    overlays.releases = data;
                    render.mark_dirty();
                }
                if !errors.is_empty() {
                    set_status(&mut status, &mut status_until, errors.join("。"));
                    render.mark_dirty();
                }
            }
            if apply_reload(
                watcher.poll(),
                &mut config,
                &mut sidebar,
                &mut router,
                host_facts.appearance(),
                &mut theme,
                &mut view,
                &mut status,
                &mut status_until,
                &mut notifications,
                &mut tab_bar_status,
                &mut window_title,
                &mut jobs,
                &input,
                &mut screen,
            ) {
                render.mark_dirty();
            }
        }

        if let Some(until) = status_until
            && Instant::now() >= until
        {
            status.clear();
            status_until = None;
            // 状态行消失也是一次画面变化，不标脏会一直停在上一帧。
            render.mark_dirty();
        }
    }

    input_leases.release_all(&view, &attachments);
    if let Some(gesture) = pane_mouse_gesture.take() {
        gesture.release(&mut view);
    }
    if kitty_active.get() && write_stdout(&graphics::encode(&graphics.clear())).is_ok() {
        kitty_active.set(false);
    }

    let mut preferences = sidebar.preferences.clone();
    preferences.session = Some(connection_session(app));
    let _ = prefs::save(&prefs::path(), &preferences);
    drop(input);
    drop(_kitty_cleanup);
    drop(screen);
    let (doc_ops, where_ops) = app.pending_sync_counts();
    let drained = if let Some(worker) = shared_sync.take() {
        let done = worker.drain(Duration::from_secs(2)).await;
        worker.stop();
        done
    } else {
        doc_ops + where_ops == 0
    };
    if !drained {
        let summary = app.pending_sync_summary();
        eprintln!(
            "共享结构同步未在退出前完成：待同步 {doc_ops} 项结构、{where_ops} 项 where{}",
            if summary.is_empty() { String::new() } else { format!("（{summary}）") }
        );
    }
    Ok(())
}

/// 读取 `herdr-app` 文档并采纳一次；返回是否需要重绘（结构变化或状态行更新）。
/// 文档为空时结构照旧；读取或写入失败保留本地结构，并把原因写进状态行。
async fn adopt_app(
    reader: &hc_proto::client::Client,
    snapshot: &hertc::endpoint::EndpointSnapshot,
    app: &mut App<'_>,
    status: &mut String,
    status_until: &mut Option<Instant>,
    shared_view: &mut workspace_sync::SharedView,
    board: &GitBoard,
    records: &BTreeMap<String, TerminalRecord>,
    where_sent: &mut BTreeMap<String, String>,
) -> bool {
    let doc = &snapshot.app_doc;
    if app.workspace().shared_version.is_some_and(|last| doc.version < last) {
        return false;
    }
    if let Err(reason) = workspace_sync::validate_doc(&doc.value) {
        set_status(status, status_until, format!("herdr-app 文档结构无效：{reason}"));
        return true;
    }
    if doc.value.is_null() && app.workspace().shared_initialized && doc.version == 0 {
        *shared_view = workspace_sync::SharedView::default();
        return false;
    }
    let mut inventory = adopt::Inventory::from_terminals(&snapshot.terminals);
    inventory.version = Some(doc.version);
    *shared_view = workspace_sync::SharedView::from_doc(&doc.value);
    let stale = stale_shared_terminals(reader, app, shared_view, &inventory).await;
    if !stale.is_empty()
        && let Err(error) = app.enqueue_shared_close(&stale).await
    {
        set_status(
            status,
            status_until,
            format!("共享成员清理入队失败：{error}"),
        );
        return true;
    }
    inventory.where_updates = where_updates(app, shared_view, board, records, where_sent);
    let structure = adopt::read(&doc.value, &inventory);
    let changed = match app.adopt(&structure).await {
        Ok(changed) => changed,
        Err(error) => {
            where_sent.clear();
            set_status(
                status,
                status_until,
                format!("herdr-app 采纳写入失败：{error}"),
            );
            return true;
        }
    };
    match adopt_diagnostic(&structure) {
        Some(line) => {
            set_status(status, status_until, line);
            true
        }
        None => changed,
    }
}

async fn stale_shared_terminals(
    reader: &hc_proto::client::Client,
    app: &App<'_>,
    view: &workspace_sync::SharedView,
    live: &adopt::Inventory,
) -> Vec<String> {
    let terminals = Terminals::new(reader);
    let mut seen = BTreeSet::new();
    let mut stale = Vec::new();
    for placement in view.placements() {
        let terminal = placement.terminal;
        if terminal.contains('/')
            || live.contains(terminal)
            || app.is_pending_close(terminal)
            || !seen.insert(terminal.to_string())
        {
            continue;
        }
        match terminals.get(terminal).await {
            Ok(record) if record.address == terminal => {
                if record.state == "finished" && !recoverable_terminal(&record)
                    && app.workspace().shared_created.get(terminal).is_none_or(|id| *id == record.created_ms) {
                    stale.push(terminal.to_string());
                }
            }
            Err(error) if error.is_not_found() => stale.push(terminal.to_string()),
            Ok(_) | Err(_) => {}
        }
    }
    stale
}

fn recoverable_terminal(record: &TerminalRecord) -> bool {
    record.keep
        && matches!(
            record.reason.as_deref(),
            Some("lost" | "holder_lost" | "stopped_by_restart" | "spawn_pending")
        )
}

fn auto_space_label(
    space: &hertc::workspace::model::Space,
    board: &GitBoard,
    records: &BTreeMap<String, TerminalRecord>,
) -> Option<String> {
    let (pane, terminal) = space.first_pane()?;
    match board.facts(pane) {
        Some(facts) => Some(naming::project_label(Some(&facts.repo_root), None)),
        None if board.no_repo(pane) => {
            let cwd = records
                .get(terminal)
                .and_then(terminal_cwd)
                .or(space.cwd.as_deref());
            Some(naming::fallback_label(cwd))
        }
        None if !space.custom_label => Some(space.label.clone()),
        None => {
            let cwd = records
                .get(terminal)
                .and_then(terminal_cwd)
                .or(space.cwd.as_deref());
            Some(naming::fallback_label(cwd))
        }
    }
}

fn where_updates(
    app: &App<'_>,
    view: &workspace_sync::SharedView,
    board: &GitBoard,
    records: &BTreeMap<String, TerminalRecord>,
    where_sent: &mut BTreeMap<String, String>,
) -> Vec<(String, String, Option<String>)> {
    let mut updates = Vec::new();
    for placement in view.placements() {
        let terminal = placement.terminal;
        if terminal.contains('/') {
            continue;
        }
        let Some(record) = records.get(terminal) else {
            continue;
        };
        if record.state != "live" {
            continue;
        }
        let space_name = if !placement.space.name.is_empty() {
            placement.space.name.clone()
        } else {
            app.workspace()
                .space(&placement.space.id)
                .and_then(|space| auto_space_label(space, board, records))
                .unwrap_or_else(|| {
                    naming::fallback_label(
                        (!placement.space.folder.is_empty())
                            .then_some(placement.space.folder.as_str()),
                    )
                })
        };
        let tab_name = if !placement.tab.name.is_empty() {
            placement.tab.name.clone()
        } else {
            placement.tab_number.to_string()
        };
        let desired = format!("{space_name} / {tab_name}");
        let current = record.labels.get("where").cloned();
        if current.as_deref() == Some(desired.as_str()) {
            where_sent.insert(terminal.to_string(), desired);
            continue;
        }
        if where_sent.get(terminal) == Some(&desired) {
            continue;
        }
        updates.push((terminal.to_string(), desired.clone(), current));
        where_sent.insert(terminal.to_string(), desired);
    }
    updates
}

#[allow(clippy::too_many_arguments)]
async fn reconcile_where(
    app: &mut App<'_>,
    view: &workspace_sync::SharedView,
    board: &GitBoard,
    records: &BTreeMap<String, TerminalRecord>,
    where_sent: &mut BTreeMap<String, String>,
    status: &mut String,
    status_until: &mut Option<Instant>,
    shared_sync: Option<&SharedSync>,
) -> Result<(), hertc::app::Error> {
    let updates = where_updates(app, view, board, records, where_sent);
    if updates.is_empty() {
        return Ok(());
    }
    if let Err(error) = app.enqueue_where(&updates).await {
        for (terminal, _, _) in &updates {
            where_sent.remove(terminal);
        }
        return Err(error);
    }
    if let Some(worker) = shared_sync {
        worker.wake(false);
    }
    let _ = (status, status_until);
    Ok(())
}

/// 把采纳的三类丢弃合成一条状态行；三类都为零时返回 `None`。
fn adopt_diagnostic(structure: &adopt::AppStructure) -> Option<String> {
    let mut parts = Vec::new();
    if structure.dropped_missing > 0 {
        parts.push(format!(
            "{} 个不在 inventory 的终端",
            structure.dropped_missing
        ));
    }
    if structure.dropped_unknown > 0 {
        parts.push(format!("{} 个未知节点", structure.dropped_unknown));
    }
    if structure.dropped_invalid_id > 0 {
        parts.push(format!("{} 个非法 id", structure.dropped_invalid_id));
    }
    if parts.is_empty() {
        return None;
    }
    let mut line = format!("herdr-app：丢弃 {}", parts.join("、"));
    if let Some(reason) = &structure.first_reason {
        line.push_str(&format!("（首个原因：{reason}）"));
    }
    Some(line)
}

/// 写状态行并按统一时长保留。
fn set_status(status: &mut String, status_until: &mut Option<Instant>, text: String) {
    *status = text;
    *status_until = Some(Instant::now() + STATUS_TTL);
}

/// 侧栏可见性：偏好是真相，宽度阈值决定是否真的显示。
struct Sidebar {
    preferences: prefs::Preferences,
    ui: config::Ui,
    scroll: sidebar::Scroll,
    extensions: extensions::State,
    last_divider_click: Option<Instant>,
    preferences_endpoint: String,
}

enum SidebarDrag {
    Width,
    Section,
    Scrollbar {
        region: sidebar::SidebarRegion,
        grab: u16,
    },
}

impl Sidebar {
    fn new(preferences: prefs::Preferences, ui: config::Ui, preferences_endpoint: String) -> Self {
        Self {
            preferences,
            ui,
            scroll: sidebar::Scroll::default(),
            extensions: extensions::State::default(),
            last_divider_click: None,
            preferences_endpoint,
        }
    }

    /// 单列布局的宽度阈值（列）。
    fn mobile_width_threshold(&self, app: &App<'_>) -> u16 {
        let _ = app;
        self.ui.mobile_width_threshold
    }

    /// 生效的展开宽度：偏好优先，否则取 `ui.sidebar_width`，两者都夹在上下限之间。
    fn width(&self) -> u16 {
        prefs::sidebar_width(&self.preferences, &self.ui)
    }

    /// 本帧的 chrome 布局参数。
    fn layout_options(&self, tab_count: usize) -> chrome::LayoutOptions {
        chrome::LayoutOptions {
            sidebar_expanded: prefs::sidebar_expanded(&self.preferences, &self.ui),
            sidebar_width: self.width(),
            sidebar_min_width: self.ui.sidebar_min_width,
            collapsed_mode: self.ui.sidebar_collapsed_mode,
            mobile_width_threshold: self.ui.mobile_width_threshold,
            tab_count,
            hide_tab_bar_when_single_tab: self.ui.hide_tab_bar_when_single_tab,
            tab_bar_position: self.ui.tab_bar_position,
        }
    }

    fn section_split(&self) -> f32 {
        self.preferences
            .sidebar_section_split
            .filter(|ratio| ratio.is_finite())
            .unwrap_or(sidebar::DEFAULT_SECTION_SPLIT)
    }

    fn agent_panel_sort(&self) -> config::AgentPanelSort {
        self.preferences.agent_panel_sort.get(&self.preferences_endpoint)
            .copied().unwrap_or(self.ui.agent_panel_sort)
    }

    fn toggle_agent_sort(&mut self, status: &mut String, status_until: &mut Option<Instant>) {
        let sort = match self.agent_panel_sort() {
            config::AgentPanelSort::Spaces => config::AgentPanelSort::Priority,
            config::AgentPanelSort::Priority => config::AgentPanelSort::Spaces,
        };
        self.preferences.agent_panel_sort.insert(self.preferences_endpoint.clone(), sort);
        *self.scroll.offset(sidebar::SidebarRegion::Agents) = 0;
        if let Err(error) = prefs::save_agent_panel_sort(&prefs::path(), &self.preferences_endpoint, sort) {
            set_status(status, status_until, format!("侧栏偏好写入失败：{error}"));
        }
    }

    /// 翻转可见性并立即写回偏好。
    fn toggle(&mut self, status: &mut String, status_until: &mut Option<Instant>) {
        let expanded = !prefs::sidebar_expanded(&self.preferences, &self.ui);
        self.preferences.sidebar_visible = Some(expanded);
        self.persist(status, status_until);
    }

    fn persist(&self, status: &mut String, status_until: &mut Option<Instant>) {
        if let Err(error) = prefs::save(&prefs::path(), &self.preferences) {
            set_status(status, status_until, format!("侧栏偏好写入失败：{error}"));
        }
    }
}

/// 当前要显示的模式条文本。
/// pane 单条 OSC 52 的载荷上限：base64 之后再解码，够放常见的大段复制。
const PANE_OSC52_LIMIT_BYTES: usize = 1 << 20;

/// 观察 pane 输出里的 OSC 52：解码成功后排队写剪贴板，非法载荷与超限丢弃都在
/// 状态行报出。序列本身不会画到 pane 上。
fn observe_clipboard_bytes(
    osc: &mut BTreeMap<String, OscScanner>,
    pane: &str,
    bytes: &[u8],
    queue: &mut Vec<String>,
    status: &mut String,
    status_until: &mut Option<Instant>,
) {
    let scanner = match osc.entry(pane.to_string()) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => match OscScanner::with_max_body_bytes(PANE_OSC52_LIMIT_BYTES) {
            Ok(scanner) => entry.insert(scanner),
            Err(error) => {
                *status = format!("无法解析 pane 的 OSC 52：{error}");
                *status_until = Some(Instant::now() + STATUS_TTL);
                return;
            }
        },
    };
    let dropped_before = scanner.dropped();
    let mut invalid = 0_usize;
    scanner.feed(bytes, |command| {
        match clipboard::pane_osc52(&command.command, &command.payload) {
            PaneClipboard::Copy(text) => queue.push(text),
            PaneClipboard::Invalid => invalid += 1,
            PaneClipboard::Ignore => {}
        }
    });
    if scanner.dropped() > dropped_before {
        *status = format!("pane 的 OSC 52 载荷超过 {PANE_OSC52_LIMIT_BYTES} 字节，已丢弃");
        *status_until = Some(Instant::now() + STATUS_TTL);
    } else if invalid > 0 {
        *status = "pane 的 OSC 52 载荷不是合法 base64 文本，已丢弃".to_string();
        *status_until = Some(Instant::now() + STATUS_TTL);
    }
}

/// 把排队的文本写进剪贴板：先按通道走，平台工具失败时回退 OSC 52。
fn flush_clipboard(queue: &mut Vec<String>) -> Result<(), String> {
    let texts = std::mem::take(queue);
    let env = clipboard::env_from_process();
    for text in texts {
        let plan = clipboard::plan(&text, env, tool_available);
        match &plan {
            WritePlan::Osc52(bytes) => write_stdout(bytes)?,
            WritePlan::Command(_) => match clipboard::execute(&plan, &text) {
                Ok(()) => {}
                Err(reason) => {
                    write_stdout(&clipboard::osc52_sequence(&text)).map_err(|_| reason)?;
                }
            },
        }
    }
    Ok(())
}

/// 命令是否在 `PATH` 上。
fn tool_available(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// 把一串字节写到本进程的标准输出；帧已 flush 过，这里只追加 OSC 序列。
fn write_stdout(bytes: &[u8]) -> Result<(), String> {
    let mut stdout = std::io::stdout();
    stdout
        .write_all(bytes)
        .and_then(|()| stdout.flush())
        .map_err(|error| error.to_string())
}

/// 退出 copy mode：把该 pane 的视图放回进入时的滚动位置，并弹出模式栈。
fn exit_copy(state: &CopyState, view: &mut View, router: &mut Router) {
    if let Some(scroll) = view.scrollback(&state.pane) {
        let row = scroll
            .max_offset_from_bottom
            .saturating_sub(state.entry_offset_from_bottom);
        view.scroll_to_row(&state.pane, row);
    }
    router.stack_mut().pop();
}

/// 取选区文本：行从该 pane 的 VT 里读，区间按选区的行跨度。
fn selection_text_of(view: &View, pane: &str, selection: &Selection) -> Result<String, String> {
    let (start_row, end_row) = selection.line_span();
    let rows = view.rows_range(pane, start_row, end_row.saturating_add(1))?;
    Ok(selection_text(&rows, start_row, selection))
}

/// 命中的屏幕位置换算成 pane 内容里的绝对行加列；指针在内容区外时按边缘行夹取。
fn pane_point(view: &View, pane: &str, rect: Rect, x: u16, y: u16) -> Option<(Point, isize)> {
    let scroll = view.scrollback(pane)?;
    let relative = isize::try_from(y).ok()? - isize::try_from(rect.y).ok()?;
    let distance = if relative < 0 {
        relative
    } else if relative >= isize::try_from(rect.h).ok()? {
        relative - isize::try_from(rect.h).ok()? + 1
    } else {
        0
    };
    let row = relative.clamp(0, isize::try_from(rect.h).ok()?.saturating_sub(1));
    let col = x.saturating_sub(rect.x).min(rect.w.saturating_sub(1));
    let row = u16::try_from(row).ok()?;
    Some((Point::new(geom::absolute_row(row, scroll), col), distance))
}

/// 拖拽到内容区边缘时决定自动滚动的方向、每次行数与列。
fn edge_scroll_for(
    rect: Rect,
    mouse: crossterm::event::MouseEvent,
    distance: isize,
) -> Option<(isize, usize, u16)> {
    let col = mouse
        .column
        .saturating_sub(rect.x)
        .min(rect.w.saturating_sub(1));
    if distance != 0 {
        let (direction, lines) = autoscroll(distance)?;
        return Some((direction, lines, col));
    }
    let local = mouse.row.checked_sub(rect.y)?;
    if local == 0 {
        return Some((-1, edge_scroll_lines(1), col));
    }
    if local + 1 >= rect.h {
        return Some((1, edge_scroll_lines(1), col));
    }
    None
}

/// tab bar 或 sidebar 按下时记录的重排来源。
enum ReorderDrag {
    Tab {
        space: String,
        tab: String,
        start: (u16, u16),
        pointer: Option<(u16, u16)>,
    },
    Space {
        space: String,
        start: (u16, u16),
        pointer: Option<(u16, u16)>,
    },
}

/// 正在拖动的分割线，位置随当前帧更新。
struct SplitterDrag {
    space: String,
    tab: String,
    path: Vec<bool>,
    dir: Dir,
}

/// 正在拖动的 pane 滚动条。
struct ScrollDrag {
    /// 被拖动的 pane。
    pane: String,
    /// 按下时抓取点相对滑块顶部的行偏移。
    grab: u16,
}

/// 写出全清并重置图形帧层状态。
fn clear_graphics(graphics: &mut Graphics) -> Result<(), String> {
    write_stdout(&graphics::encode(&graphics.clear()))
}

/// 在已有状态行文本后追加一段，非空时用一个空格分隔。
fn append_status(text: &mut String, extra: &str) {
    if !text.is_empty() {
        text.push(' ');
    }
    text.push_str(extra);
}

/// 应用一次配置重载，返回是否需要重绘。
#[allow(clippy::too_many_arguments)]
fn apply_reload(
    reload: Reload,
    config: &mut config::Config,
    sidebar: &mut Sidebar,
    router: &mut Router,
    appearance: Option<host::HostAppearance>,
    theme: &mut Palette,
    view: &mut View,
    status: &mut String,
    status_until: &mut Option<Instant>,
    notifications: &mut Policy,
    tab_bar_status: &mut tab_bar_status::TabBarStatus,
    window_title: &mut WindowTitle,
    jobs: &mut EndpointJobs,
    input: &InputReader,
    screen: &mut Screen,
) -> bool {
    match reload {
        Reload::Unchanged => false,
        Reload::Applied(next, diagnostics) => {
            hertc::i18n::set_language(next.ui.language);
            let (next_theme, theme_lines) = hertc::render::theme::resolve_effective_theme(
                &next.theme,
                appearance,
                next.ui.accent,
            );
            *theme = next_theme;
            router.set_map(KeyMap::with_commands(&next.keys, &next.commands));
            sidebar.ui = next.ui.clone();
            view.set_gutter(next.ui.pane_scrollbars);
            notifications.reconfigure(&next.ui.toast, &next.ui.sound);
            jobs.configure_chrome(&next.ui, tab_bar_status, window_title);
            let mut extras = config::ui_diagnostics(&next.ui);
            if let Err(error) = screen.set_mouse_capture(input, next.ui.mouse_capture) {
                extras.push(format!("切换鼠标捕获失败：{error}"));
            }
            *config = next;
            let mut text = diagnostics
                .iter()
                .chain(&theme_lines)
                .map(|diagnostic| diagnostic.to_string())
                .collect::<Vec<_>>()
                .join("；");
            for line in router.map().diagnostics() {
                append_status(&mut text, line);
            }
            for extra in extras {
                append_status(&mut text, &extra);
            }
            *status = if text.is_empty() {
                "配置已重载".to_string()
            } else {
                text
            };
            *status_until = Some(Instant::now() + STATUS_TTL);
            true
        }
        Reload::Failed(message) => {
            *status = message;
            *status_until = Some(Instant::now() + STATUS_TTL);
            true
        }
    }
}

fn connection_session(_app: &App<'_>) -> String {
    std::env::var("HC_SESSION").unwrap_or_default()
}

fn startup_overlay(overlays: &Overlays) -> bool {
    overlays.active().is_some_and(|overlay| matches!(overlay.kind(), OverlayKind::Onboarding | OverlayKind::ProductAnnouncement | OverlayKind::ReleaseNotes))
}

fn popup_attachment<'a>(
    app: &App<'_>,
    records: &BTreeMap<String, TerminalRecord>,
    attachments: &'a Attachments,
    popup: Option<&PopupPane>,
    hits: &hits::Hits,
) -> Option<&'a PaneAttachment> {
    let hit = hits.popup.as_ref()?;
    let terminal = popup?.active_terminal()?;
    attachments.get(&terminal.address).filter(|attach| {
        attach.ready && !attach.command.is_closed() && attach.target.pane == hit.pane
            && attach.target.is_current_with_popup(app, records, popup)
    })
}

fn sync_terminal_focus(
    previous: &mut Option<(mpsc::UnboundedSender<PaneCmd>, bool)>,
    attachment: Option<&PaneAttachment>,
    focus: Focus,
) {
    let current = attachment.filter(|attach| attach.ready && !attach.command.is_closed());
    let focused = focus == Focus::Focused;
    if focus == Focus::Unknown {
        return;
    }
    if let Some((old, was_focused)) = previous.take() {
        if current.is_some_and(|attach| old.same_channel(&attach.command)) && was_focused == focused {
            *previous = Some((old, was_focused));
            return;
        }
        if was_focused && current.is_none_or(|attach| !old.same_channel(&attach.command)) {
            let _ = old.send(PaneCmd::Focus(false));
        }
    }
    if let Some(attach) = current {
        let _ = attach.command.send(PaneCmd::Focus(focused));
        *previous = Some((attach.command.clone(), focused));
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_input(
    event: InputEvent,
    app: &mut App<'_>,
    router: &mut Router,
    view: &mut View,
    attachments: &mut Attachments,
    drag: &mut Option<SplitterDrag>,
    terminal: &mut HostTerminal,
    config: &config::Config,
    status: &mut String,
    status_until: &mut Option<Instant>,
    quit: &mut bool,
    worktree: &mut WorktreeUi,
    worktree_jobs: &mpsc::UnboundedSender<WorktreeJob>,
    integration: &mut IntegrationUi,
    records: &BTreeMap<String, TerminalRecord>,
    command_client: &hc_proto::client::Client,
    overlays: &mut Overlays,
    surface_hits: &hits::Hits,
    overlay_grab: &mut Option<u16>,
    sidebar: &mut Sidebar,
    reload: &mut bool,
    scroll_drag: &mut Option<ScrollDrag>,
    copy: &mut Option<CopyState>,
    gesture: &mut Option<SelectionGesture>,
    pane_mouse_gesture: &mut Option<PaneMouseGesture>,
    last_click: &mut Option<(String, Point, Instant)>,
    edge_scroll: &mut Option<(isize, usize, u16)>,
    edge_deadline: &mut Option<Instant>,
    clipboard_queue: &mut Vec<String>,
    notifications: &mut Policy,
    navigate: &mut Option<Navigate>,
    sidebar_drag: &mut Option<SidebarDrag>,
    reorder: &mut Option<ReorderDrag>,
    tab_bar_state: &mut chrome::TabBarState,
    input: &InputReader,
    screen: &Screen,
    link_pressed: &mut bool,
    outer_focus: Focus,
    events: &mpsc::UnboundedSender<UiEvent>,
    navigation: &mut EndpointNavigation<'_>,
    popup_pending: &mut Option<String>,
    input_leases: &mut InputLeaseTable,
) {
    let (event, terminal_key) = match event {
        InputEvent::Key(key) => (CEvent::Key(key.key_event()), Some(key)),
        InputEvent::Mouse(mouse) => (CEvent::Mouse(mouse), None),
        InputEvent::Paste(text) => (CEvent::Paste(text), None),
        _ => return,
    };
    if !matches!(&event, CEvent::Mouse(mouse) if mouse.kind == MouseEventKind::Moved) {
        view.clear_link_hover();
    }
    if let (CEvent::Mouse(mouse), Some(gesture)) = (&event, pane_mouse_gesture.as_mut()) {
        match mouse.kind {
            MouseEventKind::Drag(button) | MouseEventKind::Up(button) if button == gesture.button => {
                gesture.forward(view, *mouse, surface_hits.pane_content(&gesture.target.pane));
                if mouse.kind == MouseEventKind::Up(button) {
                    *pane_mouse_gesture = None;
                }
                return;
            }
            MouseEventKind::Down(_) | MouseEventKind::Drag(_) | MouseEventKind::Up(_) => return,
            _ => {}
        }
    }
    if *link_pressed
        && let CEvent::Mouse(mouse) = &event
    {
        match mouse.kind {
            MouseEventKind::Drag(MouseButton::Left) => return,
            MouseEventKind::Up(MouseButton::Left) => {
                *link_pressed = false;
                return;
            }
            MouseEventKind::Down(MouseButton::Left) => *link_pressed = false,
            _ => {}
        }
    }
    let popup = navigation.endpoints.get(navigation.active)
        .and_then(|entry| entry.popup.pane.as_ref())
        .filter(|popup| popup.occupies(app.tab()));
    if (popup.is_some() || popup_pending.as_deref() == Some(app.tab())) && !startup_overlay(overlays) {
        if navigation.online
            && let Some(attach) = popup_attachment(app, records, attachments, popup, surface_hits)
        {
            let pane = &attach.target.pane;
            let terminal = &attach.target.terminal;
            match event {
                CEvent::Key(key) if key.kind == KeyEventKind::Press => {
                    let key = terminal_key.expect("终端按键保留编码信息");
                    input_leases.forward_press(&key, view, attach);
                }
                CEvent::Paste(text) => {
                    send_paste(view, attachments, pane, terminal, text.as_bytes());
                }
                CEvent::Mouse(mouse) if config.ui.mouse_capture
                    && let Some(hit) = surface_hits.popup.as_ref()
                    && hit.contains(mouse.column, mouse.row) => {
                    match mouse.kind {
                        MouseEventKind::Down(_) => {
                            *pane_mouse_gesture = PaneMouseGesture::press_target(
                                attach, view, mouse, hit.inner, KeyModifiers::NONE,
                            );
                        }
                        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                            wheel_mouse(view, attachments, &mouse, pane, Some(terminal), Some(hit.inner), config.ui.mouse_scroll_lines);
                        }
                        MouseEventKind::Moved | MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight => {
                            if let Some(bytes) = encode_pane_mouse(view, &mouse, pane, hit.inner) {
                                send(attachments, terminal, bytes);
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        return;
    }
    let overlay_paste = overlays.active().is_some_and(|overlay| {
        overlay.paste_target_active()
            && !(worktree.busy && matches!(overlay.kind(), OverlayKind::WorktreeCreate | OverlayKind::WorktreeOpen))
    });
    let copy_search = overlays.active().is_none()
        && router.stack().top() == Mode::Copy
        && copy.as_ref().is_some_and(|state| state.prompt.is_some());
    let event = if (overlay_paste || copy_search)
        && terminal_key.as_ref().is_some_and(|key| key.modal_paste_shortcut())
    {
        match clipboard::read_text().await {
            Ok(text) => CEvent::Paste(text),
            Err(reason) => {
                set_status(status, status_until, format!("粘贴失败：{reason}"));
                return;
            }
        }
    } else {
        event
    };
    if let CEvent::Paste(text) = &event {
        if let Some(overlay) = overlays.active_mut() {
            if overlay_paste {
                overlay.paste(text);
            }
            return;
        }
        if copy_search && let Some(prompt) = copy.as_mut().and_then(|state| state.prompt.as_mut()) {
            prompt.input.insert(text);
            return;
        }
    }
    if let Some(overlay) = overlays.active_mut().filter(|overlay| overlay.kind() == OverlayKind::Navigator) {
        let outcome = match event {
            CEvent::Key(key) if key.kind == KeyEventKind::Press => overlay.handle_key(key),
            CEvent::Mouse(mouse) => {
                match (overlay.navigator_state_mut(), surface_hits.overlay.as_ref()) {
                    (Some(state), Some(hits)) => navigator_mouse(&mouse, state, hits, overlay_grab),
                    _ => OverlayOutcome::None,
                }
            }
            _ => OverlayOutcome::None,
        };
        let state = overlay.navigator_state_mut().expect("Navigator 浮层有状态");
        match outcome {
            OverlayOutcome::Navigate(target) => {
                if !state.contains(&target) {
                    set_status(status, status_until, "选中目标已变化".into());
                    state.clear_selection();
                    return;
                }
                match target {
                    NavigatorTarget::Focus(request) => navigation.request = Some(request),
                    NavigatorTarget::Machine(target) => navigation.select_machine(target, false),
                }
            }
            OverlayOutcome::MachineDiagnostics(target) => navigation.select_machine(target, true),
            OverlayOutcome::Peek(request) => {
                if state.contains(&NavigatorTarget::Focus(request.clone())) {
                    navigation.peek = Some(request);
                } else {
                    set_status(status, status_until, "选中目标已变化".into());
                    state.clear_selection();
                }
            }
            OverlayOutcome::Close => {
                overlays.close(router);
                *overlay_grab = None;
                return;
            }
            _ => {}
        }
        return;
    }
    if overlays.active().is_some() {
        view.clear_link_hover();
        let integration_endpoint = navigation.endpoints.get(navigation.active);
        let mut context = None;
        match event {
            CEvent::Key(key) if key.kind == KeyEventKind::Press => {
                overlay_key(
                    key,
                    &mut context,
                    app,
                    worktree,
                    worktree_jobs,
                    integration,
                    integration_endpoint,
                    overlays,
                    router,
                    config,
                    status,
                    status_until,
                    quit,
                    reload,
                )
                .await;
            }
            CEvent::Mouse(mouse) => {
                overlay_mouse(
                    &mouse,
                    &mut context,
                    app,
                    worktree,
                    worktree_jobs,
                    integration,
                    integration_endpoint,
                    overlays,
                    surface_hits.overlay.as_ref(),
                    overlay_grab,
                    router,
                    config,
                    status,
                    status_until,
                    quit,
                    reload,
                )
                .await;
            }
            _ => {}
        }
        if let Some(item) = context
            && let Some((target, source)) = overlays.close(router).and_then(Overlay::context_targets)
        {
            use hertc::overlay::context_menu::Item;
            let intent = match item {
                Item::NewWorktree => Some(WorktreeIntent::Create),
                Item::OpenWorktree => Some(WorktreeIntent::Open),
                Item::RemoveWorktree => Some(WorktreeIntent::Remove),
                _ => None,
            };
            if let Some(intent) = intent {
                let machines = integration_endpoint.filter(|entry| entry.machines_current())
                    .map_or(&[][..], |entry| entry.machines.as_slice());
                worktree.begin(intent, Some(target.space_id()), integration_endpoint.map(|entry| &entry.git),
                    app, records, machines,
                    worktree_jobs, overlays, router, status, status_until);
            } else if item == Item::ToggleGroup {
                if let Some(entry) = integration_endpoint
                    && let Some(space) = app.workspace().space(target.space_id())
                    && let Some(member) = sidebar::worktree_membership(space, &entry.git)
                {
                    sidebar.scroll.toggle_worktree(Some(entry.id.clone()), member.group());
                }
            } else if let Err(error) = apply_context_item(item, target, source, app, config, overlays, router).await {
                report_app_error(status, status_until, error);
            }
        }
        if overlays.active().is_none() {
            *overlay_grab = None;
        }
        return;
    }
    if router.stack().top() == Mode::Copy && !matches!(&event, CEvent::Mouse(_)) {
        if let CEvent::Key(key) = event
            && key.kind == KeyEventKind::Press
            && let Some(state) = copy.as_mut()
        {
            let pane = state.pane.clone();
            let failed = Cell::new(false);
            let rows = |start: usize, end: usize| match view.rows_range(&pane, start, end) {
                Ok(rows) => rows,
                Err(_) => {
                    failed.set(true);
                    Vec::new()
                }
            };
            let outcome = state.press(key, &rows);
            if failed.get() {
                *status = "读取 pane 的行失败，copy mode 的结果可能不完整".to_string();
                *status_until = Some(Instant::now() + STATUS_TTL);
            }
            let exiting = !matches!(outcome, CopyOutcome::Handled);
            if let CopyOutcome::Copy(text) = &outcome {
                clipboard_queue.push(text.clone());
            }
            if exiting {
                exit_copy(state, view, router);
                *copy = None;
            } else if let Some(scroll) = view.scrollback(&state.pane) {
                let row = scroll
                    .max_offset_from_bottom
                    .saturating_sub(state.offset_from_bottom);
                view.scroll_to_row(&state.pane, row);
            }
        }
        return;
    }
    let routed = match &event {
        CEvent::Key(key) if router.stack().top() == Mode::Navigate && key.kind != KeyEventKind::Release => {
            let clamped = mobile_layout_active(app, terminal, sidebar);
            handle_navigate_key(
                *key, app, router, navigate, clamped, sidebar.agent_panel_sort(), config, overlays,
                quit, reload, status, status_until, navigation,
            ).await
        }
        CEvent::Key(key) if key.kind == KeyEventKind::Press => router.press(*key),
        _ => Routed::Ignored,
    };
    if !navigation.online {
        match (&event, &routed) {
            (CEvent::Key(_), Routed::Action(Action::Detach | Action::OpenNavigator | Action::OpenNotificationTarget | Action::WorkspacePicker)) => {}
            (CEvent::Key(_), Routed::Ignored) if router.waiting_prefix() || router.stack().top() == Mode::Navigate => return,
            (CEvent::Mouse(_), _) if surface_hits.mobile_switcher.is_some() => {}
            (CEvent::Mouse(mouse), _)
                if matches!(
                    surface_hits.surface_at(mouse.column, mouse.row),
                    Surface::SidebarMachine { .. }
                        | Surface::SidebarEndpointSpace { .. }
                        | Surface::SidebarAgentGroup(_)
                        | Surface::SidebarEndpointAgent(_)
                        | Surface::AgentSortToggle
                        | Surface::SidebarScrollbar(_)
                        | Surface::SidebarToggle
                        | Surface::Notification
                        | Surface::MobileSwitch
                ) => {}
            _ => {
                set_status(status, status_until, "操作未送达".into());
                return;
            }
        }
    }
    match event {
        CEvent::Key(_) => match routed {
            Routed::Action(Action::Detach) => *quit = true,
            Routed::Command(index) => {
                let entry = router.map().commands().get(index).cloned();
                if let Some(binding) = entry {
                    let area = content_area(app, terminal, config, sidebar);
                    let outline = layout::zoomed_outline(
                        area,
                        config.ui.pane_borders,
                        config.ui.pane_outer_borders,
                        true,
                    );
                    let size = view.frame(hertc::render::border::content_rect(outline.rect, outline.edges)).content;
                    run_command(
                        &binding.entry,
                        app,
                        command_client,
                        events,
                        InitialSize { cols: size.w.max(1), rows: size.h.max(1) },
                        area,
                        popup_pending,
                        status,
                        status_until,
                    )
                    .await;
                }
            }
            Routed::Action(action) => {
                let area = content_area(app, terminal, config, sidebar);
                let result = match action {
                    Action::Detach => unreachable!(),
                    Action::FocusPaneLeft => app.navigate(Nav::Left, area).await.map(|_| ()),
                    Action::FocusPaneDown => app.navigate(Nav::Down, area).await.map(|_| ()),
                    Action::FocusPaneUp => app.navigate(Nav::Up, area).await.map(|_| ()),
                    Action::FocusPaneRight => app.navigate(Nav::Right, area).await.map(|_| ()),
                    Action::SwapPaneLeft => app.swap_pane(Nav::Left, area).await,
                    Action::SwapPaneDown => app.swap_pane(Nav::Down, area).await,
                    Action::SwapPaneUp => app.swap_pane(Nav::Up, area).await,
                    Action::SwapPaneRight => app.swap_pane(Nav::Right, area).await,
                    Action::PreviousTab => app.cycle_tab(false),
                    Action::NextTab => app.cycle_tab(true),
                    Action::MoveTabPrevious => app.move_tab(false).await,
                    Action::MoveTabNext => app.move_tab(true).await,
                    Action::SwitchTab(index) => app.select_tab_index(index),
                    Action::CyclePaneNext => app.cycle_pane(true).await,
                    Action::CyclePanePrevious => app.cycle_pane(false).await,
                    Action::PreviousWorkspace => app.cycle_space(false),
                    Action::NextWorkspace => app.cycle_space(true),
                    Action::SwitchWorkspace(index) => app.select_space_index(index),
                    Action::NewTab => request_new_tab(
                        StructureTarget::Space(app.space().to_string()),
                        app, config, overlays, router,
                    ).await,
                    Action::RenameTab => open_rename_prompt(
                        StructureTarget::Tab {
                            space: app.space().to_string(),
                            tab: app.tab().to_string(),
                        },
                        app, overlays, router,
                    ),
                    Action::CloseTab => request_close(
                        StructureTarget::Tab {
                            space: app.space().to_string(),
                            tab: app.tab().to_string(),
                        },
                        app,
                        config,
                        overlays,
                        router,
                    ).await,
                    Action::NewWorkspace => request_new_space(app, config, overlays, router).await,
                    Action::RenameWorkspace => open_rename_prompt(
                        StructureTarget::Space(app.space().to_string()),
                        app, overlays, router,
                    ),
                    Action::CloseWorkspace => request_close(
                        StructureTarget::Space(app.space().to_string()),
                        app,
                        config,
                        overlays,
                        router,
                    ).await,
                    Action::RenamePane => match app.focused_pane_target().await {
                        Ok(target) => open_rename_prompt(target, app, overlays, router),
                        Err(error) => Err(error),
                    },
                    Action::SplitVertical => app.split(Dir::H).await.map(|_| ()),
                    Action::SplitHorizontal => app.split(Dir::V).await.map(|_| ()),
                    Action::ClosePane => match app.focus() {
                        None => Err(hertc::app::Error::Empty),
                        Some(pane) => match StructureTarget::pane(app.workspace(), app.space(), app.tab(), &pane) {
                            Ok(target) => request_close(target, app, config, overlays, router).await,
                            Err(error) => Err(hertc::app::Error::Workspace(error)),
                        },
                    },
                    Action::Zoom => app.toggle_zoom().await.map(|_| ()),
                    Action::ResizePaneLeft => app.resize(Nav::Left, area).await,
                    Action::ResizePaneDown => app.resize(Nav::Down, area).await,
                    Action::ResizePaneUp => app.resize(Nav::Up, area).await,
                    Action::ResizePaneRight => app.resize(Nav::Right, area).await,
                    Action::EnterResizeMode => {
                        router.stack_mut().push(Mode::Resize);
                        Ok(())
                    }
                    Action::CopyMode => {
                        if let Some(pane) = app.focus()
                            && let Some(rect) = surface_hits.pane_content(&pane)
                            && let Some(scroll) = view.scrollback(&pane)
                        {
                            let cursor = surface_hits.pane_cursor.and_then(|(x, y)| {
                                Some((x.checked_sub(rect.x)?, y.checked_sub(rect.y)?))
                            });
                            *copy = Some(CopyState::enter(pane, scroll, (rect.w, rect.h), cursor));
                            router.stack_mut().push(Mode::Copy);
                        }
                        Ok(())
                    }
                    Action::LastPane => app.last_pane().await,
                    Action::OpenNotificationTarget => {
                        navigation.focus_notification(surface_hits, notifications);
                        Ok(())
                    }
                    Action::ToggleSidebar => {
                        sidebar.toggle(status, status_until);
                        Ok(())
                    }
                    Action::ReloadConfig => {
                        *reload = true;
                        Ok(())
                    }
                    Action::Help => {
                        overlays.open(Overlay::help(), router);
                        Ok(())
                    }
                    Action::NewWorktree | Action::OpenWorktree | Action::RemoveWorktree => {
                        let intent = match action {
                            Action::NewWorktree => WorktreeIntent::Create,
                            Action::OpenWorktree => WorktreeIntent::Open,
                            _ => WorktreeIntent::Remove,
                        };
                        let machines = navigation.endpoints.get(navigation.active)
                            .filter(|entry| entry.machines_current())
                            .map_or(&[][..], |entry| entry.machines.as_slice());
                        worktree.begin(
                            intent,
                            None,
                            navigation.endpoints.get(navigation.active).map(|entry| &entry.git),
                            app,
                            records,
                            machines,
                            worktree_jobs,
                            overlays,
                            router,
                            status,
                            status_until,
                        );
                        Ok(())
                    }
                    Action::PreviousAgent | Action::NextAgent | Action::FocusAgent(_) => {
                        navigation.focus_agent(app, sidebar.agent_panel_sort(), action);
                        Ok(())
                    }
                    Action::WorkspacePicker => open_navigate(app, router, navigate),
                    Action::EditScrollback => {
                        match app.focus() {
                            Some(pane) => {
                                if let Err(reason) =
                                    edit_scrollback_now(&pane, view, terminal, input, screen)
                                {
                                    *status = reason;
                                    *status_until = Some(Instant::now() + STATUS_TTL);
                                }
                            }
                            None => {
                                *status = hertc::app::Error::Empty.to_string();
                                *status_until = Some(Instant::now() + STATUS_TTL);
                            }
                        }
                        Ok(())
                    }
                    Action::Settings => {
                        apply_menu_action(action, config, overlays, router, quit, reload);
                        Ok(())
                    }
                    Action::OpenNavigator => {
                        let focus = app.focus().and_then(|pane| navigation.pane_target(app, &pane).ok())
                            .map(|target| ActivateEndpoint { id: navigation.active.clone(), target: Some(target) });
                        overlays.open(Overlay::navigator(focus), router);
                        Ok(())
                    }
                };
                if let Err(error) = result {
                    report_app_error(status, status_until, error);
                }
            }
            Routed::Key(key) => {
                if let Some(focus) = app.focus() {
                    if !page_key_scroll(key, view, &focus)
                        && let Some(key) = terminal_key
                        && let Some(terminal) = app.terminal_of(&focus)
                        && let Some(attach) = attachments.get(&terminal)
                        && attach.target.pane == focus && attach.target.is_current(app, records)
                    {
                        input_leases.forward_press(&key, view, attach);
                    }
                }
            }
            Routed::Ignored => {}
        },
        CEvent::Paste(text) if router.stack().top() != Mode::Navigate => {
            if let Some(focus) = app.focus()
                && let Some(terminal) = app.terminal_of(&focus)
            {
                send_paste(view, attachments, &focus, &terminal, text.as_bytes());
            }
        }
        CEvent::Mouse(mouse) => {
            let hit = surface_hits.surface_at(mouse.column, mouse.row);
            if hit == Surface::Notification {
                if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                    navigation.focus_notification(surface_hits, notifications);
                }
                return;
            }
            if let Some(state) = navigate.as_mut()
                && surface_hits.mobile_switcher.is_some()
            {
                match mouse.kind {
                    MouseEventKind::ScrollUp => {
                        state.mobile_scroll = state.mobile_scroll.saturating_sub(2);
                    }
                    MouseEventKind::ScrollDown => {
                        state.mobile_scroll = state
                            .mobile_scroll
                            .saturating_add(2)
                            .min(surface_hits.mobile_max_scroll);
                    }
                    MouseEventKind::Down(MouseButton::Left) => match hit {
                        Surface::MobileClose => close_navigate(router, navigate),
                        Surface::MobileTarget(target) => {
                            if matches!(target, NavEntry::Menu(GlobalMenuAction::WhatsNew)) && overlays.releases.notes.is_none() { return; }
                            if entry_valid(&target, app.workspace(), navigation.endpoints) {
                                let switching = matches!(target, NavEntry::EndpointSpace { .. })
                                    || matches!(&target, NavEntry::EndpointAgent(request) if &request.id != navigation.active)
                                    || matches!(&target, NavEntry::Machine(MachineTarget::Endpoint(id))
                                        if id != navigation.active || !navigation.online);
                                if !switching {
                                    close_navigate(router, navigate);
                                }
                                confirm_navigate_entry(
                                    app,
                                    target,
                                    overlays,
                                    router,
                                    quit,
                                    reload,
                                    config,
                                    status,
                                    status_until,
                                    navigation,
                                )
                                .await;
                            } else {
                                set_status(status, status_until, "选中目标已变化".to_string());
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
                return;
            }
            let content = match &hit {
                Surface::Pane { pane, .. } => surface_hits.pane_content(pane),
                _ => None,
            };
            if router.stack().top() == Mode::Normal
                && !router.waiting_prefix()
                && config.ui.mouse_capture
                && outer_focus != Focus::Unfocused
                && mouse.modifiers.contains(KeyModifiers::CONTROL)
                && matches!(
                    mouse.kind,
                    MouseEventKind::Moved | MouseEventKind::Down(MouseButton::Left)
                )
                && !*link_pressed
                && drag.is_none()
                && scroll_drag.is_none()
                && sidebar_drag.is_none()
                && reorder.is_none()
                && gesture
                    .as_ref()
                    .is_none_or(|gesture| gesture.phase == mouse::SelectionPhase::Done)
                && let (Surface::Pane { pane, .. }, Some(content)) = (&hit, content)
            {
                if mouse.kind == MouseEventKind::Moved {
                    if let Err(error) = view.hover_link(pane, content, mouse.column, mouse.row) {
                        set_status(status, status_until, format!("读取链接失败：{error}"));
                    }
                } else {
                    match view.link_at(pane, mouse.column - content.x, mouse.row - content.y) {
                        Ok(Some(link)) => {
                            *link_pressed = true;
                            *last_click = None;
                            let uri = link.uri;
                            let events = events.clone();
                            tokio::spawn(async move {
                                if let Err(error) = link::open_url(&uri).await {
                                    let _ = events.send(UiEvent::OpenLinkFailed(error));
                                }
                            });
                            return;
                        }
                        Ok(None) => {}
                        Err(error) => {
                            set_status(status, status_until, format!("读取链接失败：{error}"));
                        }
                    }
                }
            } else {
                view.clear_link_hover();
            }
            let hit_pane = match &hit {
                Surface::Pane { pane, .. }
                | Surface::Border { pane, .. }
                | Surface::Scrollbar { pane, .. } => Some(pane.as_str()),
                _ => None,
            };
            if matches!(
                mouse.kind,
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            ) {
                let up = mouse.kind == MouseEventKind::ScrollUp;
                if let Some(region) = surface_hits.sidebar_region_at(mouse.column, mouse.row)
                    && let Some(viewport) = surface_hits.sidebar_viewport(region)
                {
                    let step = if up { -1 } else { 1 };
                    let offset = sidebar.scroll.offset(region);
                    *offset = offset
                        .saturating_add_signed(step)
                        .min(viewport.metrics.max_offset);
                    return;
                }
                if matches!(hit, Surface::Tab(_) | Surface::TabScrollLeft | Surface::TabScrollRight | Surface::NewTab) {
                    let step = if up { -1 } else { 1 };
                    tab_bar_state.scroll = tab_bar_state.scroll.saturating_add_signed(step);
                    return;
                }
                let Some(pane) = hit_pane else {
                    return;
                };
                if app.focus().as_deref() != Some(pane)
                    && let Err(error) = app.focus_pane(pane).await
                {
                    report_app_error(status, status_until, error);
                }
                wheel_mouse(view, attachments, &mouse, pane, app.terminal_of(pane).as_deref(), content, config.ui.mouse_scroll_lines);
                return;
            }
            if mouse.kind == MouseEventKind::Down(MouseButton::Right) {
                if !config.ui.mouse_capture {
                    return;
                }
                let passthrough = hit_pane.zip(content).and_then(|(pane, content)| {
                    let leaf = app.workspace().tab(app.space(), app.tab())?.tree.leaf(pane)?;
                    mouse::right_click_passthrough(
                        view.mouse_tracking(pane),
                        leaf.right_click_passthrough,
                        config.ui.right_click_passthrough_modifier,
                        mouse.modifiers,
                    ).map(|strip| (pane, content, strip))
                });
                match mouse::right_click((&hit).into(), passthrough.is_some()) {
                    mouse::RightClickAction::Forward => {
                        if let Some((pane, content, strip)) = passthrough {
                            if let Err(error) = app.focus_pane(pane).await {
                                report_app_error(status, status_until, error);
                                return;
                            }
                            *pane_mouse_gesture = PaneMouseGesture::press(
                                app, view, attachments, mouse, pane, content, strip,
                            );
                        }
                    }
                    mouse::RightClickAction::OpenMenu(target) => {
                        if let Err(error) = open_context_menu(target, app, navigation.endpoints.get(navigation.active), &sidebar.scroll, overlays, router, &mouse).await {
                            report_app_error(status, status_until, error);
                        }
                    }
                    mouse::RightClickAction::Ignore => {}
                }
                return;
            }
            let forward = hit_pane
                .zip(content)
                .filter(|(pane, _)| view.mouse_tracking(pane));
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some((pane, content)) = forward {
                        *pane_mouse_gesture = PaneMouseGesture::press(
                            app, view, attachments, mouse, pane, content, KeyModifiers::NONE,
                        );
                        return;
                    }
                    match hit {
                        Surface::Scrollbar { pane, track } => {
                            if let Err(error) = app.focus_pane(&pane).await {
                                report_app_error(status, status_until, error);
                            }
                            let Some(scrollback) = view.scrollback(&pane) else {
                                return;
                            };
                            let metrics = scrollbar::metrics(scrollback);
                            match scrollbar::grab_offset(track, metrics, mouse.row) {
                                Some(grab) => {
                                    *scroll_drag = Some(ScrollDrag { pane, grab });
                                }
                                None => {
                                    let offset =
                                        scrollbar::offset_from_row(track, metrics, mouse.row);
                                    view.scroll_to_row(&pane, offset);
                                }
                            }
                        }
                        Surface::Pane { pane, .. } | Surface::Border { pane, .. } => {
                            if let Err(error) = app.focus_pane(&pane).await {
                                report_app_error(status, status_until, error);
                            }
                            if let Some(content) = content
                                && let Some((point, _)) =
                                    pane_point(view, &pane, content, mouse.column, mouse.row)
                            {
                                let now = Instant::now();
                                let double =
                                    last_click.as_ref().is_some_and(|(clicked, at, when)| {
                                    clicked == &pane
                                        && *at == point
                                        && now.duration_since(*when) <= DOUBLE_CLICK_WINDOW
                                });
                                let word = double
                                    .then(|| {
                                        view.rows_range(&pane, point.row, point.row + 1)
                                            .ok()
                                            .and_then(|mut rows| rows.pop())
                                            .and_then(|row| {
                                                SelectionGesture::word(
                                                    pane.clone(),
                                                    point.row,
                                                    &row.cells,
                                                    point.col,
                                                )
                                            })
                                    })
                                    .flatten();
                                *gesture = Some(word.unwrap_or_else(|| {
                                    SelectionGesture::press(pane.clone(), point)
                                }));
                                *last_click = Some((pane.clone(), point, now));
                                *edge_scroll = None;
                                *edge_deadline = None;
                            }
                        }
                        Surface::Splitter(hit) => {
                            *drag = Some(SplitterDrag {
                                space: app.space().to_string(),
                                tab: app.tab().to_string(),
                                path: hit.path,
                                dir: hit.dir,
                            });
                        }
                        Surface::SidebarSpace(space) => {
                            *reorder = Some(ReorderDrag::Space {
                                space,
                                start: (mouse.column, mouse.row),
                                pointer: None,
                            });
                        }
                        Surface::SidebarEndpointSpace { endpoint, space } => {
                            navigation.request = Some(ActivateEndpoint {
                                id: endpoint,
                                target: Some(EndpointFocusTarget::Space(space)),
                            });
                        }
                        Surface::SidebarWorktreeGroup { endpoint, group } => {
                            sidebar.scroll.toggle_worktree(endpoint, group);
                        }
                        Surface::SidebarMachine {
                            target,
                            toggle,
                            diagnostics,
                        } => {
                            if let Some(entry) = machine_endpoint(navigation.endpoints, &target) {
                                if toggle {
                                    sidebar.scroll.toggle_endpoint(entry.id.clone());
                                } else {
                                    navigation.select_machine(
                                        target,
                                        diagnostics || entry.connection().is_none(),
                                    );
                                }
                            } else {
                                set_status(status, status_until, "machine 已变化".into());
                            }
                        }
                        Surface::SidebarAgentGroup(key) => {
                            sidebar.scroll.toggle_agent_group(key);
                        }
                        Surface::SidebarAgent(pane) => match navigation.pane_target(app, &pane) {
                            Ok(target) => navigation.focus(target),
                            Err(error) => report_app_error(status, status_until, error),
                        },
                        Surface::SidebarEndpointAgent(request) => navigation.request = Some(request),
                        Surface::AgentSortToggle => sidebar.toggle_agent_sort(status, status_until),
                        Surface::SidebarDivider => {
                            let now = Instant::now();
                            let double_click =
                                sidebar.last_divider_click.replace(now).is_some_and(|last| {
                                    now.duration_since(last) <= Duration::from_millis(350)
                                });
                            if double_click {
                                sidebar.preferences.sidebar_width = None;
                                sidebar.persist(status, status_until);
                            } else {
                                *sidebar_drag = Some(SidebarDrag::Width);
                            }
                        }
                        Surface::SidebarSplitter => {
                            *sidebar_drag = Some(SidebarDrag::Section);
                        }
                        Surface::SidebarScrollbar(region) => {
                            if let Some(viewport) = surface_hits.sidebar_viewport(region)
                                && let Some(track) = viewport.scrollbar
                            {
                                if let Some(grab) =
                                    scrollbar::grab_offset(track, viewport.metrics, mouse.row)
                                {
                                    *sidebar_drag = Some(SidebarDrag::Scrollbar { region, grab });
                                } else {
                                    *sidebar.scroll.offset(region) = scrollbar::offset_from_row(
                                        track,
                                        viewport.metrics,
                                        mouse.row,
                                    );
                                }
                            }
                        }
                        Surface::SidebarToggle => {
                            sidebar.toggle(status, status_until);
                        }
                        Surface::SidebarNew => {
                            if let Err(error) = request_new_space(app, config, overlays, router).await {
                                report_app_error(status, status_until, error);
                            }
                        }
                        Surface::SidebarMenu => {
                            overlays.open(Overlay::global_menu(), router);
                        }
                        Surface::NewTab => {
                            if let Err(error) = request_new_tab(
                                StructureTarget::Space(app.space().to_string()),
                                app, config, overlays, router,
                            ).await {
                                report_app_error(status, status_until, error);
                            }
                        }
                        Surface::TabScrollLeft => {
                            tab_bar_state.scroll = tab_bar_state.scroll.saturating_sub(1);
                        }
                        Surface::TabScrollRight => {
                            tab_bar_state.scroll = tab_bar_state.scroll.saturating_add(1);
                        }
                        Surface::Tab(tab) => {
                            *reorder = Some(ReorderDrag::Tab {
                                space: app.space().to_string(),
                                tab,
                                start: (mouse.column, mouse.row),
                                pointer: None,
                            });
                        }
                        Surface::MobileSwitch => {
                            if let Err(error) = open_navigate(app, router, navigate) {
                                report_app_error(status, status_until, error);
                            }
                        }
                        Surface::SidebarIcon(_)
                        | Surface::MobileClose
                        | Surface::MobileTarget(_)
                        | Surface::Notification
                        | Surface::Overlay
                        | Surface::Empty => {}
                    }
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    if let Some(state) = scroll_drag.as_ref() {
                        if let Some(track) = surface_hits.scrollbar(&state.pane)
                            && let Some(scrollback) = view.scrollback(&state.pane)
                        {
                            let metrics = scrollbar::metrics(scrollback);
                            let offset = scrollbar::offset_from_drag_row(
                                track, metrics, mouse.row, state.grab,
                            );
                            view.scroll_to_row(&state.pane, offset);
                        }
                    } else if let Some(drag) = sidebar_drag {
                        match *drag {
                            SidebarDrag::Width => {
                                if let Some(area) = surface_hits
                                    .sidebar
                                    .filter(|_| surface_hits.sidebar_divider.is_some())
                                {
                                    let width = mouse::sidebar_drag_width(
                                        area,
                                        mouse.column,
                                        sidebar.ui.sidebar_min_width,
                                        sidebar.ui.sidebar_max_width,
                                    );
                                    sidebar.preferences.sidebar_width = Some(width);
                                }
                            }
                            SidebarDrag::Section => {
                                if let Some(area) = surface_hits
                                    .sidebar
                                    .filter(|_| surface_hits.sidebar_splitter.is_some())
                                {
                                    sidebar.preferences.sidebar_section_split =
                                        Some(mouse::drag_ratio(area, Dir::V, mouse.row));
                                }
                            }
                            SidebarDrag::Scrollbar { region, grab } => {
                                if let Some(viewport) = surface_hits.sidebar_viewport(region)
                                    && let Some(track) = viewport.scrollbar
                                {
                                    *sidebar.scroll.offset(region) =
                                        scrollbar::offset_from_drag_row(
                                            track,
                                            viewport.metrics,
                                            mouse.row,
                                            grab,
                                        );
                                }
                            }
                        }
                    } else if let Some(state) = drag.as_ref() {
                        if state.space == app.space()
                            && state.tab == app.tab()
                            && let Some((_, split)) = surface_hits
                                .splitters
                                .iter()
                                .find(|(_, split)| {
                                    split.path == state.path && split.dir == state.dir
                                })
                        {
                            let pointer = match split.dir {
                                Dir::H => mouse.column,
                                Dir::V => mouse.row,
                            };
                            let ratio = mouse::drag_ratio(split.area, split.dir, pointer);
                            if let Err(error) = app.set_ratio(&split.path, ratio).await {
                                report_app_error(status, status_until, error);
                            }
                        }
                    } else if let Some(ReorderDrag::Tab {
                        space,
                        start,
                        pointer,
                        ..
                    }) = reorder
                    {
                        let point = (mouse.column, mouse.row);
                        if space == app.space()
                            && (pointer.is_some()
                                || (point != *start
                                    && surface_hits.tab_drop_at(point.0, point.1).is_some()))
                        {
                            *pointer = Some(point);
                        }
                    } else if let Some(ReorderDrag::Space { start, pointer, .. }) = reorder {
                        let point = (mouse.column, mouse.row);
                        if pointer.is_some()
                            || (point != *start
                                && surface_hits
                                    .sidebar_space_drop_at(point.0, point.1, &app.workspace().spaces)
                                    .is_some())
                        {
                            *pointer = Some(point);
                        }
                    } else if let Some(state) = gesture
                        .as_mut()
                        .filter(|state| state.phase != mouse::SelectionPhase::Done)
                        && let Some(rect) = surface_hits.pane_content(&state.pane)
                        && let Some((point, distance)) =
                            pane_point(view, &state.pane, rect, mouse.column, mouse.row)
                    {
                        let point = if state.wordwise {
                            let word = view
                                .rows_range(&state.pane, point.row, point.row + 1)
                                .ok()
                                .and_then(|mut rows| rows.pop())
                                .and_then(|row| word_at(&row.cells, point.col));
                            match word {
                                Some((start, end)) => Point::new(
                                    point.row,
                                    if point.col <= state.selection.anchor.col {
                                        start
                                    } else {
                                        end
                                    },
                                ),
                                None => point,
                            }
                        } else {
                            point
                        };
                        state.drag(point);
                        *edge_deadline = None;
                        *edge_scroll = edge_scroll_for(rect, mouse, distance);
                    }
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    let finished_sidebar_drag = sidebar_drag.take();
                    let layout_drag = drag.is_some()
                        || scroll_drag.is_some()
                        || finished_sidebar_drag.is_some()
                        || reorder.is_some();
                    *drag = None;
                    *scroll_drag = None;
                    if matches!(
                        finished_sidebar_drag,
                        Some(SidebarDrag::Width | SidebarDrag::Section)
                    ) {
                        sidebar.persist(status, status_until);
                    }
                    if let Some(pending) = reorder.take() {
                        let outcome = match pending {
                            ReorderDrag::Tab {
                                space,
                                tab,
                                pointer,
                                ..
                            } if space == app.space() => {
                                if pointer.is_some() {
                                    if let Some((target, _)) =
                                        surface_hits.tab_drop_at(mouse.column, mouse.row)
                                    {
                                        app.move_tab_to(&space, &tab, &target).await
                                    } else {
                                        Ok(())
                                    }
                                } else {
                                    app.select_tab(&tab)
                                }
                            }
                            ReorderDrag::Tab { .. } => Ok(()),
                            ReorderDrag::Space { space, pointer, .. } => {
                                if pointer.is_some() {
                                    if let Some((moving, target, _)) = surface_hits.sidebar_space_drag_at(
                                        &space,
                                        mouse.column,
                                        mouse.row,
                                        &app.workspace().spaces,
                                    ) {
                                        app.move_spaces_to(moving, &target).await
                                    } else {
                                        Ok(())
                                    }
                                } else {
                                    navigation.focus(EndpointFocusTarget::Space(space));
                                    Ok(())
                                }
                            }
                        };
                        if let Err(error) = outcome {
                            report_app_error(status, status_until, error);
                        }
                    }
                    *edge_scroll = None;
                    *edge_deadline = None;
                    if layout_drag {
                        app.request_sync_flush();
                        return;
                    }
                    if let Some(state) = gesture.as_mut() {
                        if state.release() {
                            if config.ui.copy_on_select {
                                match selection_text_of(view, &state.pane, &state.selection) {
                                    Ok(text) if !text.is_empty() => clipboard_queue.push(text),
                                    Ok(_) => {}
                                    Err(reason) => {
                                        *status = format!("复制失败：{reason}");
                                        *status_until = Some(Instant::now() + STATUS_TTL);
                                    }
                                }
                            }
                        } else {
                            *gesture = None;
                        }
                    }
                }
                MouseEventKind::Down(MouseButton::Middle) => {
                    if let Some((pane, content)) = forward {
                        *pane_mouse_gesture = PaneMouseGesture::press(
                            app, view, attachments, mouse, pane, content, KeyModifiers::NONE,
                        );
                    }
                }
                MouseEventKind::Moved | MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight => {
                    if let Some((pane, content)) = forward {
                        forward_mouse(app, view, attachments, &mouse, pane, content);
                    }
                }
                _ => {}
            }
            // copy mode 打开时鼠标仍建立选区：手势的选区就是 copy 的选区。
            if let Some(state) = copy.as_mut()
                && let Some(gesture) = gesture.as_ref()
                && gesture.pane == state.pane
            {
                state.selection = Some(gesture.selection.clone());
                state.cursor = gesture.selection.head;
            }
        }
        // 尺寸变化只需重绘：调用方在事件处理后统一标记脏。
        CEvent::Resize(_, _) => {}
        _ => {}
    }
}

/// 将一个按键交给当前浮层，并按出口收尾。
#[allow(clippy::too_many_arguments)]
async fn overlay_key(
    key: crossterm::event::KeyEvent,
    context: &mut Option<hertc::overlay::context_menu::Item>,
    app: &mut App<'_>,
    worktree: &mut WorktreeUi,
    worktree_jobs: &mpsc::UnboundedSender<WorktreeJob>,
    integration: &mut IntegrationUi,
    integration_endpoint: Option<&EndpointState>,
    overlays: &mut Overlays,
    router: &mut Router,
    config: &config::Config,
    status: &mut String,
    status_until: &mut Option<Instant>,
    quit: &mut bool,
    reload: &mut bool,
) {
    let Some(kind) = overlays.active().map(|overlay| overlay.kind()) else {
        return;
    };
    match kind {
        OverlayKind::WorktreeCreate | OverlayKind::WorktreeOpen | OverlayKind::WorktreeRemove => {
            worktree
                .key(
                    key,
                    worktree_jobs,
                    overlays,
                    router,
                    status,
                    status_until,
                );
        }
        OverlayKind::Settings | OverlayKind::Onboarding => {
            let outcome = overlays
                .active_mut()
                .map(|overlay| overlay.handle_key(key))
                .unwrap_or(OverlayOutcome::None);
            apply_settings_outcome(
                outcome,
                app,
                integration,
                integration_endpoint,
                overlays,
                router,
                config,
                status,
                status_until,
                reload,
            );
        }
        OverlayKind::Rename
        | OverlayKind::Help
        | OverlayKind::ConfirmClose
        | OverlayKind::Navigator
        | OverlayKind::GlobalMenu
        | OverlayKind::ProductAnnouncement
        | OverlayKind::ReleaseNotes
        | OverlayKind::ContextMenu => {
            let outcome = overlays
                .active_mut()
                .map(|overlay| overlay.handle_key(key))
                .unwrap_or(OverlayOutcome::None);
            if let OverlayOutcome::Context(item) = outcome {
                *context = Some(item);
                return;
            }
            apply_overlay_outcome(
                outcome,
                app,
                overlays,
                router,
                config,
                status,
                status_until,
                quit,
                reload,
            )
            .await;
        }
    }
}

/// 应用 Settings 内的切节、保存和 Integrations 操作。
#[allow(clippy::too_many_arguments)]
fn apply_settings_outcome(
    outcome: OverlayOutcome,
    app: &App<'_>,
    integration: &mut IntegrationUi,
    endpoint: Option<&EndpointState>,
    overlays: &mut Overlays,
    router: &mut Router,
    config: &config::Config,
    status: &mut String,
    status_until: &mut Option<Instant>,
    reload: &mut bool,
) {
    use hertc::overlay::settings::SettingsSection;
    let endpoint = || endpoint.ok_or_else(|| "原 endpoint 的连接不可用".to_owned());
    match outcome {
        OverlayOutcome::Close => {
            if !integration.installing_integrations() {
                integration.close();
                overlays.close(router);
            }
        }
        OverlayOutcome::CompleteOnboarding => {
            let saved = config::write::write_edit(&config::config_path(), config::ConfigEdit::Onboarding);
            let mut overlay = Overlay::settings(config);
            overlay.select_settings_section(SettingsSection::Integrations);
            let loaded = endpoint().and_then(|entry| integration.load(entry, app, &mut overlay));
            let error = match (saved, loaded) {
                (Err(save), Err(load)) => Some(format!("{save}。{load}")),
                (Err(error), _) | (_, Err(error)) => Some(error),
                _ => None,
            };
            if let Some(error) = error {
                set_status(status, status_until, error.clone());
                overlay.set_error(Some(error));
            }
            overlays.open(overlay, router);
        }
        OverlayOutcome::SettingsSectionChanged => {
            if let Some(overlay) = overlays.active_mut()
                && overlay
                    .settings_state()
                    .is_some_and(|state| state.section() == SettingsSection::Integrations)
                && let Err(reason) = endpoint().and_then(|entry| integration.load(entry, app, overlay))
            {
                set_status(status, status_until, reason.clone());
                overlay.set_error(Some(reason));
            }
        }
        OverlayOutcome::SettingsEdit(edit) => {
            if let Some(overlay) = overlays.active_mut() {
                match config::write::write_edit(&config::config_path(), edit) {
                    Ok(()) => {
                        overlay.mark_settings_saved();
                        overlay.set_error(None);
                        *reload = true;
                        if let config::ConfigEdit::Language(language) = edit {
                            hertc::i18n::set_language(language);
                        }
                        if matches!(edit, config::ConfigEdit::Theme(_)) {
                            integration.close();
                            overlays.close(router);
                        }
                    }
                    Err(reason) => {
                        set_status(status, status_until, reason.clone());
                        overlay.set_error(Some(reason));
                    }
                }
            }
        }
        OverlayOutcome::Integration(action) => {
            if let Some(overlay) = overlays.active_mut()
                && let Err(reason) = endpoint().and_then(|entry| integration.start(entry, overlay, action))
            {
                set_status(status, status_until, reason.clone());
                overlay.set_error(Some(reason));
            }
        }
        _ => {}
    }
}

/// 按浮层的出口收尾：关闭、执行命名、派发菜单条目或交回编排层。
#[allow(clippy::too_many_arguments)]
async fn apply_overlay_outcome(
    outcome: OverlayOutcome,
    app: &mut App<'_>,
    overlays: &mut Overlays,
    router: &mut Router,
    config: &config::Config,
    status: &mut String,
    status_until: &mut Option<Instant>,
    quit: &mut bool,
    reload: &mut bool,
) {
    match outcome {
        OverlayOutcome::None => {}
        OverlayOutcome::Close => {
            overlays.close(router);
        }
        OverlayOutcome::OpenReleaseNotes => overlays.open_release_notes(router),
        OverlayOutcome::DismissRelease => {
            if let Err(error) = overlays.dismiss_release(router) {
                set_status(status, status_until, format!("保存已读状态失败（{error}）"));
            }
        }
        OverlayOutcome::Rename(request) => match apply_rename(request, app).await {
            Ok(()) => {
                overlays.close(router);
            }
            Err(error) => report_app_error(status, status_until, error),
        },
        OverlayOutcome::Confirm(request) => {
            if let Err(error) = app.execute_close(&request).await {
                report_app_error(status, status_until, error);
            }
            overlays.close(router);
        }
        OverlayOutcome::Action(action) => {
            overlays.close(router);
            apply_menu_action(action, config, overlays, router, quit, reload);
        }
        _ => {}
    }
}

/// 按配置确认关闭范围，或直接提交同一请求。
async fn request_close(
    target: StructureTarget,
    app: &mut App<'_>,
    config: &config::Config,
    overlays: &mut Overlays,
    router: &mut Router,
) -> Result<(), hertc::app::Error> {
    let request = app.prepare_close(target).await?;
    confirm_or_close(request, app, config, overlays, router).await
}

async fn confirm_or_close(
    request: hertc::workspace::close::CloseRequest,
    app: &mut App<'_>,
    config: &config::Config,
    overlays: &mut Overlays,
    router: &mut Router,
) -> Result<(), hertc::app::Error> {
    if config.ui.confirm_close && request.needs_confirmation() {
        let space = app.workspace().space(request.space_id()).ok_or(hertc::app::Error::Empty)?;
        overlays.open(Overlay::confirm_close(request, &space.label), router);
        return Ok(());
    }
    app.execute_close(&request).await
}

/// 浮层持有焦点时的鼠标：框外关闭、按钮等价对应键、滚动条与滚轮只滚动 help 正文。
#[allow(clippy::too_many_arguments)]
async fn overlay_mouse(
    mouse: &crossterm::event::MouseEvent,
    context: &mut Option<hertc::overlay::context_menu::Item>,
    app: &mut App<'_>,
    worktree: &mut WorktreeUi,
    worktree_jobs: &mpsc::UnboundedSender<WorktreeJob>,
    integration: &mut IntegrationUi,
    integration_endpoint: Option<&EndpointState>,
    overlays: &mut Overlays,
    hits: Option<&overlay_render::OverlayHits>,
    grab: &mut Option<u16>,
    router: &mut Router,
    config: &config::Config,
    status: &mut String,
    status_until: &mut Option<Instant>,
    quit: &mut bool,
    reload: &mut bool,
) {
    if worktree.busy {
        return;
    }
    let Some(hits) = hits else {
        return;
    };
    let kind = overlays.active().map(|overlay| overlay.kind());
    if matches!(kind, Some(OverlayKind::ContextMenu | OverlayKind::GlobalMenu)) {
        if let Some(overlay) = overlays.active_mut() {
            let global = kind == Some(OverlayKind::GlobalMenu);
            let row = if global {
                hits.menu_action(mouse.column, mouse.row).and_then(|action| overlay.menu().items().position(|item| item.action == action))
            } else {
                hits.context_row(mouse.column, mouse.row)
            };
            if let Some(index) = row {
                if global { overlay.select_menu_row(index); } else { overlay.select_context_row(index); }
            }
            let outcome = match (mouse.kind, row) {
                (MouseEventKind::Down(MouseButton::Left), Some(_)) => {
                    overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
                }
                (MouseEventKind::Down(MouseButton::Left), None) => OverlayOutcome::Close,
                _ => OverlayOutcome::None,
            };
            if let OverlayOutcome::Context(item) = outcome {
                *context = Some(item);
                return;
            }
            apply_overlay_outcome(
                outcome, app, overlays, router, config, status, status_until, quit, reload,
            ).await;
        }
        return;
    }
    if matches!(kind, Some(OverlayKind::Settings | OverlayKind::Onboarding)) {
        use overlay_render::OverlayHit;
        let Some(overlay) = overlays.active_mut() else {
            return;
        };
        let hit = hits.hit(mouse.column, mouse.row);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let outcome = match (mouse.kind, hit) {
            (MouseEventKind::Down(MouseButton::Left), OverlayHit::Confirm) => {
                overlay.handle_key(key(KeyCode::Enter))
            }
            _ if kind == Some(OverlayKind::Onboarding) => OverlayOutcome::None,
            (MouseEventKind::Down(MouseButton::Left), OverlayHit::Outside | OverlayHit::Cancel) => {
                overlay.handle_key(key(KeyCode::Esc))
            }
            _ if overlay.integration_confirming().is_some() => OverlayOutcome::None,
            (MouseEventKind::Down(MouseButton::Left), OverlayHit::Body) => {
                if let Some(section) = hits.settings_section(mouse.column, mouse.row) {
                    overlay.select_settings_section(section)
                } else if let Some(index) = hits.settings_row(mouse.column, mouse.row) {
                    overlay.select_settings_row(index)
                } else {
                    OverlayOutcome::None
                }
            }
            _ => OverlayOutcome::None,
        };
        apply_settings_outcome(
            outcome,
            app,
            integration,
            integration_endpoint,
            overlays,
            router,
            config,
            status,
            status_until,
            reload,
        );
        return;
    }
    if matches!(kind, Some(OverlayKind::WorktreeCreate | OverlayKind::WorktreeOpen | OverlayKind::WorktreeRemove)) {
        if let Some(overlay) = overlays.active_mut() {
            let outcome = hits.worktree_mouse(overlay, mouse);
            worktree.apply(outcome, worktree_jobs, overlays, router, status, status_until);
        }
        return;
    }
    let release = matches!(kind, Some(OverlayKind::ReleaseNotes | OverlayKind::ProductAnnouncement));
    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => match hits.hit(mouse.column, mouse.row) {
            overlay_render::OverlayHit::Outside => {
                if release { return; }
                overlays.close(router);
            }
            overlay_render::OverlayHit::Body if kind == Some(OverlayKind::Rename) => {
                overlays.close(router);
            }
            hit @ (overlay_render::OverlayHit::Confirm | overlay_render::OverlayHit::Cancel | overlay_render::OverlayHit::Clear) => {
                let key = match hit {
                    overlay_render::OverlayHit::Confirm => KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                    overlay_render::OverlayHit::Clear => KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
                    _ => KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                };
                let outcome = overlays
                    .active_mut()
                    .map(|overlay| overlay.handle_key(key))
                    .unwrap_or(OverlayOutcome::None);
                apply_overlay_outcome(
                    outcome,
                    app,
                    overlays,
                    router,
                    config,
                    status,
                    status_until,
                    quit,
                    reload,
                )
                .await;
            }
            overlay_render::OverlayHit::Scrollbar => {
                let Some((track, metrics)) = hits.scrollbar else {
                    return;
                };
                if let Some(offset) = scrollbar::grab_offset(track, metrics, mouse.row) {
                    *grab = Some(offset);
                } else if let Some(overlay) = overlays.active_mut() {
                    overlay.set_body_scroll(scrollbar::offset_from_row(track, metrics, mouse.row));
                }
            }
            overlay_render::OverlayHit::Body => {}
        },
        MouseEventKind::Drag(MouseButton::Left) => {
            if let (Some(grab_row), Some((track, metrics))) = (*grab, hits.scrollbar)
                && let Some(overlay) = overlays.active_mut()
            {
                overlay.set_body_scroll(scrollbar::offset_from_drag_row(
                    track, metrics, mouse.row, grab_row,
                ));
            }
        }
        MouseEventKind::Up(MouseButton::Left) => *grab = None,
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            if release || kind == Some(OverlayKind::Help)
                && hits.hit(mouse.column, mouse.row) != overlay_render::OverlayHit::Outside =>
        {
            let step = if mouse.kind == MouseEventKind::ScrollUp {
                -3
            } else {
                3
            };
            if let Some(overlay) = overlays.active_mut() {
                overlay.scroll_body(step);
            }
        }
        _ => {}
    }
}

fn navigator_mouse(
    mouse: &crossterm::event::MouseEvent,
    state: &mut Navigator,
    hits: &overlay_render::OverlayHits,
    grab: &mut Option<u16>,
) -> OverlayOutcome {
    use overlay_render::OverlayHit;
    if state.diagnostic().is_some() {
        if mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && hits.hit(mouse.column, mouse.row) == OverlayHit::Outside
        {
            state.close_diagnostic();
        }
        return OverlayOutcome::None;
    }
    if !hits.is_navigator() {
        return OverlayOutcome::None;
    }
    let target = || hits.navigator_target(mouse.column, mouse.row).cloned();
    match mouse.kind {
        MouseEventKind::Moved => {
            if let Some(target) = target().filter(|target| state.contains(target)) {
                state.select(target);
            }
        }
        MouseEventKind::Down(MouseButton::Left) => match hits.hit(mouse.column, mouse.row) {
            OverlayHit::Outside => return OverlayOutcome::Close,
            OverlayHit::Scrollbar => {
                if let Some((track, metrics)) = hits.scrollbar {
                    *grab = scrollbar::grab_offset(track, metrics, mouse.row);
                    if grab.is_none() {
                        state.scroll_to(
                            scrollbar::offset_from_row(track, metrics, mouse.row),
                            usize::from(metrics.viewport_rows),
                        );
                    }
                }
            }
            OverlayHit::Body if hits.navigator_search(mouse.column, mouse.row) => {
                state.focus_search();
            }
            OverlayHit::Body => {
                if let Some(target) = target() {
                    return OverlayOutcome::Navigate(target);
                }
            }
            _ => {}
        },
        MouseEventKind::Drag(MouseButton::Left) => {
            if let (Some(row), Some((track, metrics))) = (*grab, hits.scrollbar) {
                state.scroll_to(
                    scrollbar::offset_from_drag_row(track, metrics, mouse.row, row),
                    usize::from(metrics.viewport_rows),
                );
            }
        }
        MouseEventKind::Up(MouseButton::Left) => *grab = None,
        MouseEventKind::ScrollUp => state.move_selection(-3),
        MouseEventKind::ScrollDown => state.move_selection(3),
        _ => {}
    }
    OverlayOutcome::None
}

/// 执行一次命名请求。
async fn apply_rename(request: RenameRequest, app: &mut App<'_>) -> Result<(), hertc::app::Error> {
    match request.target {
        RenameTarget::NewWorkspace { source, cwd } => app
            .new_space_from(&source, cwd.as_deref(), Some(&request.label))
            .await,
        RenameTarget::Workspace(space) => app.rename_space_at(&space, &request.label).await,
        RenameTarget::NewTab(target) => app
            .new_tab_for(&target, Some(&request.label))
            .await
            .map(|_| ()),
        RenameTarget::Tab { space, tab } => app.rename_tab_at(&space, &tab, &request.label).await,
        RenameTarget::Pane(target) => app.rename_pane_target(&target, &request.label).await,
    }
}

/// 全局菜单条目的派发：四项都落到既有动作的同一实现上。
fn apply_menu_action(
    action: Action,
    config: &config::Config,
    overlays: &mut Overlays,
    router: &mut Router,
    quit: &mut bool,
    reload: &mut bool,
) {
    match action {
        Action::Settings => overlays.open(Overlay::settings(config), router),
        Action::Help => overlays.open(Overlay::help(), router),
        Action::ReloadConfig => *reload = true,
        Action::Detach => *quit = true,
        _ => {}
    }
}

/// 按菜单打开时捕获的结构派发操作。
async fn apply_context_item(
    item: hertc::overlay::context_menu::Item,
    target: StructureTarget,
    source: Option<StructureTarget>,
    app: &mut App<'_>,
    config: &config::Config,
    overlays: &mut Overlays,
    router: &mut Router,
) -> Result<(), hertc::app::Error> {
    use hertc::overlay::context_menu::Item;
    match item {
        Item::RenameSpace | Item::RenameTab | Item::RenamePane => {
            app.refresh_target(&target).await?;
            if let StructureTarget::Tab { tab, .. } = &target {
                app.select_tab(tab)?;
            }
            open_rename_prompt(target, app, overlays, router)
        }
        Item::NewTab => request_new_tab(target, app, config, overlays, router).await,
        Item::NewWorktree | Item::OpenWorktree | Item::RemoveWorktree | Item::ToggleGroup => unreachable!(),
        Item::CloseSpace | Item::CloseGroup => {
            app.refresh_target(&target).await?;
            let request = app.prepare_close(target).await?;
            if (request.worktree_group_len() > 0) != (item == Item::CloseGroup) {
                return Err(hertc::app::Error::Workspace(
                    hertc::workspace::ops::OpError::TargetChanged(request.space_id().to_owned())));
            }
            confirm_or_close(request, app, config, overlays, router).await
        }
        Item::CloseTab | Item::ClosePane => {
            app.refresh_target(&target).await?;
            if let StructureTarget::Tab { tab, .. } = &target {
                app.select_tab(tab)?;
            }
            request_close(target, app, config, overlays, router).await
        }
        Item::ClearPaneLabel => app.rename_pane_target(&target, "").await,
        Item::SwapWithFocusedPane => {
            let source = source.ok_or(hertc::app::Error::Empty)?;
            app.swap_with_focused_pane(source, target).await
        }
        Item::SplitRight | Item::SplitDown => {
            let dir = if item == Item::SplitRight { Dir::H } else { Dir::V };
            app.split_at(&target, dir).await.map(|_| ())
        }
        Item::Zoom => app.toggle_zoom_at(&target).await.map(|_| ()),
        Item::ToggleRightClickPassthrough { enabled } => {
            app.set_right_click_passthrough(&target, enabled).await
        }
    }
}

/// 按已捕获的对象取当前名称，打开命名输入框。
fn open_rename_prompt(
    target: StructureTarget,
    app: &App<'_>,
    overlays: &mut Overlays,
    router: &mut Router,
) -> Result<(), hertc::app::Error> {
    target.validate(app.workspace()).map_err(hertc::app::Error::Workspace)?;
    let (target, initial, select) = match &target {
        StructureTarget::Space(space) => {
            let label = app.workspace().space(space).expect("已复核 space").label.clone();
            (RenameTarget::Workspace(space.clone()), label, false)
        }
        StructureTarget::Tab { space, tab } => {
            let label = app.workspace().tab(space, tab).expect("已复核 tab 归属").label.clone();
            (RenameTarget::Tab { space: space.clone(), tab: tab.clone() }, label, false)
        }
        StructureTarget::Pane { space, tab, pane, .. } => {
            let label = app.workspace().tab(space, tab).expect("已复核 pane 归属")
                .tree.pane_label(pane).unwrap_or_default().to_string();
            let select = label.is_empty();
            (RenameTarget::Pane(target), label, select)
        }
    };
    overlays.open(Overlay::rename(target, &initial, select, ""), router);
    Ok(())
}

/// 在捕获的目标所指 space 内新建 tab，按配置决定是否先打开命名输入框。
async fn request_new_tab(
    target: StructureTarget,
    app: &mut App<'_>,
    config: &config::Config,
    overlays: &mut Overlays,
    router: &mut Router,
) -> Result<(), hertc::app::Error> {
    if config.ui.prompt_new_tab_name {
        app.refresh_target(&target).await?;
        let default = app.next_tab_label_in(target.space_id());
        overlays.open(Overlay::rename(RenameTarget::NewTab(target), &default, true, &default), router);
        Ok(())
    } else {
        app.new_tab_for(&target, None).await.map(|_| ())
    }
}

/// 使用发起时的 space 和 cwd，按配置直接创建或打开命名输入框。
async fn request_new_space(
    app: &mut App<'_>,
    config: &config::Config,
    overlays: &mut Overlays,
    router: &mut Router,
) -> Result<(), hertc::app::Error> {
    let source = app.space().to_string();
    app.refresh_target(&StructureTarget::Space(source.clone())).await?;
    let cwd = app.space_cwd();
    if config.ui.prompt_new_workspace_name {
        let default = app.derive_space_label(cwd.as_deref()).await;
        let target = RenameTarget::NewWorkspace { source, cwd };
        overlays.open(Overlay::rename(target, &default, true, &default), router);
        Ok(())
    } else {
        app.new_space_from(&source, cwd.as_deref(), None).await
    }
}

/// 按右键命中的结构对象打开 `ContextMenu`。
async fn open_context_menu(
    target: mouse::ContextTarget<'_>,
    app: &App<'_>,
    endpoint: Option<&EndpointState>,
    scroll: &sidebar::Scroll,
    overlays: &mut Overlays,
    router: &mut Router,
    mouse: &crossterm::event::MouseEvent,
) -> Result<(), hertc::app::Error> {
    use hertc::overlay::context_menu::Target;
    let anchor = (mouse.column, mouse.row);
    let (target, structure, source) = match target {
        mouse::ContextTarget::Space(space) => {
            // 是否 Git space 取侧栏显示分支用的同一份事实；worktree 归属另算，
            // 探针还没回包时也要给出 New worktree 与 Open worktree。
            let menu = endpoint.and_then(|entry| {
                let selected = app.workspace().space(space)?;
                let member = sidebar::worktree_membership(selected, &entry.git);
                let persisted = selected.worktree.as_ref();
                let repo = member.is_some() || persisted.is_some() || entry.git.space_facts(selected).is_some();
                if !repo { return None; }
                let linked = member.as_ref().is_some_and(|member| member.is_linked_worktree)
                    || persisted.is_some_and(|checkout| checkout.is_linked_worktree);
                let group = member.as_ref().map(|member| member.group());
                let mut parents = 0;
                let mut children = false;
                if let Some(group) = group.as_ref() {
                    for other in app.workspace().spaces.iter()
                        .filter_map(|space| sidebar::worktree_membership(space, &entry.git))
                        .filter(|other| other.group() == *group)
                    {
                        if other.is_linked_worktree { children = true; } else { parents += 1; }
                    }
                }
                Some(Target::GitSpace {
                    linked,
                    close_group: children && parents == 1,
                    collapsed: group.filter(|_| children)
                        .map(|group| scroll.worktree_collapsed(Some(entry.id.clone()), group)),
                })
            }).unwrap_or(Target::Space);
            (menu, StructureTarget::Space(space.to_string()), None)
        }
        mouse::ContextTarget::Tab(tab) => (Target::Tab, StructureTarget::Tab {
            space: app.space().to_string(),
            tab: tab.to_string(),
        }, None),
        mouse::ContextTarget::Pane(pane) => {
            let (space, tab) = pane_location(app, pane).ok_or_else(|| {
                hertc::app::Error::Workspace(hertc::workspace::ops::OpError::TargetChanged(pane.to_string()))
            })?;
            let structure = app.pane_target(&space, &tab, pane).await?;
            let leaf = app.workspace().tab(&space, &tab).and_then(|tab| tab.tree.leaf(pane))
                .expect("已捕获 pane");
            let source = match app.focus() {
                Some(focused) if focused != pane && app.space() == space && app.tab() == tab => {
                    Some(app.pane_target(&space, &tab, &focused).await?)
                }
                _ => None,
            };
            (Target::Pane {
                has_label: leaf.label.is_some(),
                can_swap: source.is_some(),
                right_click_passthrough: leaf.right_click_passthrough,
            }, structure, source)
        }
    };
    structure.validate(app.workspace()).map_err(hertc::app::Error::Workspace)?;
    overlays.open(Overlay::context_menu(target, structure, source, anchor), router);
    Ok(())
}

/// pane 所在的 `(space, tab)`。
fn pane_location(app: &App<'_>, pane: &str) -> Option<(String, String)> {
    app.workspace()
        .ordered_panes()
        .into_iter()
        .find(|entry| entry.pane == pane)
        .map(|entry| (entry.space.to_string(), entry.tab.to_string()))
}

/// reader 确认释放 stdin 后启动编辑器，恢复终端模式和绘制缓冲后继续路由输入。
fn edit_scrollback_now(
    pane: &str,
    view: &View,
    terminal: &mut HostTerminal,
    input: &InputReader,
    screen: &Screen,
) -> Result<(), String> {
    let Some(scroll) = view.scrollback(pane) else {
        return Err(format!("pane {pane} 没有视图"));
    };
    let total = scroll
        .max_offset_from_bottom
        .saturating_add(usize::from(scroll.viewport_rows));
    let rows = view.rows_range(pane, 0, total)?;
    let lines: Vec<String> = rows
        .iter()
        .map(|row| {
            row.cells
                .iter()
                .map(hertc::selection::text::cell_text)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect();
    if hertc::edit_scrollback::editor().is_none() {
        return Err("EDITOR 未设置，无法打开 scrollback".to_string());
    }
    let request = hertc::edit_scrollback::request(&lines);
    hertc::edit_scrollback::write(&request)?;
    let _paused = input.pause().map_err(|error| error.to_string())?;
    let handover = screen
        .release()
        .map_err(|error| error.to_string())
        .and_then(|()| {
            let status = hertc::edit_scrollback::launch(&request)?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("编辑器退出：{status}"))
            }
        });
    let restore = screen
        .activate()
        .and_then(|()| terminal.resize(terminal.size()?.into()));
    match (handover, restore) {
        (result, Ok(())) => result,
        (Ok(()), Err(error)) => Err(format!("恢复宿主终端失败：{error}")),
        (Err(reason), Err(error)) => Err(format!("{reason}。恢复宿主终端失败：{error}")),
    }
}

/// 在发起命令的 pane 所属机器及 cwd 执行自定义命令。
async fn run_command(
    entry: &config::CommandEntry,
    app: &mut App<'_>,
    client: &hc_proto::client::Client,
    events: &mpsc::UnboundedSender<UiEvent>,
    size: InitialSize,
    area: Rect,
    popup_pending: &mut Option<String>,
    status: &mut String,
    status_until: &mut Option<Instant>,
) {
    let kind = match hertc::command::support(entry) {
        Ok(kind) => kind,
        Err(error) => {
            set_status(status, status_until, error.to_string());
            return;
        }
    };
    let Some(pane) = app.focus() else {
        set_status(status, status_until, hertc::command::Error::NoPane.to_string());
        return;
    };
    let mut source = match StructureTarget::pane(app.workspace(), app.space(), app.tab(), &pane) {
        Ok(source) => source,
        Err(error) => {
            set_status(status, status_until, error.to_string());
            return;
        }
    };
    let StructureTarget::Pane { space, tab, pane, terminal, created_ms } = &mut source else {
        unreachable!("命令目标是 pane");
    };
    let terminals = Terminals::new(client);
    let record = match terminals.get(terminal).await {
        Ok(record) if record.address == *terminal => record,
        Ok(_) => {
            set_status(status, status_until, app::Error::Workspace(
                hertc::workspace::ops::OpError::TargetChanged(pane.clone()),
            ).to_string());
            return;
        }
        Err(error) => {
            set_status(status, status_until, error.to_string());
            return;
        }
    };
    *created_ms = Some(record.created_ms);
    let cwd = terminal_cwd(&record).map(str::to_owned);
    let mut env = BTreeMap::from([
        ("HERDR_ACTIVE_WORKSPACE_ID".to_string(), space.clone()),
        ("HERDR_ACTIVE_TAB_ID".to_string(), tab.clone()),
        ("HERDR_ACTIVE_PANE_ID".to_string(), pane.clone()),
    ]);
    if let Some(cwd) = &cwd {
        env.insert("HERDR_ACTIVE_PANE_CWD".to_string(), cwd.clone());
    }
    let target = hertc::command::Target {
        line: entry.command.clone(),
        machine: hertc::command::machine_of_terminal(terminal),
        cwd,
        env,
    };
    match kind {
        config::CommandKind::Shell => {
            let client = client.clone();
            let events = events.clone();
            let description = describe_command(entry);
            tokio::spawn(async move {
                let terminals = Terminals::new(&client);
                let result = hertc::command::run_shell(&terminals, target).await;
                let text = match result {
                    Ok(output) => match tab_bar_status::command_output_text(output.trim_end().as_bytes()) {
                        Some(last) => format!("{description}：{last}"),
                        None => format!("{description} 已执行"),
                    },
                    Err(error) => error.to_string(),
                };
                let _ = events.send(UiEvent::ShellCommandDone(text));
            });
        }
        config::CommandKind::Pane => {
            if let Err(error) = app.split_command_at(&source, target, size).await {
                report_app_error(status, status_until, error);
            }
        }
        config::CommandKind::Popup => {
            let dimensions = (|| {
                Ok::<_, String>(PopupGeometry {
                    width: entry.width.as_deref().map(PopupSize::parse).transpose()
                        .map_err(|error| format!("popup width：{error}"))?,
                    height: entry.height.as_deref().map(PopupSize::parse).transpose()
                        .map_err(|error| format!("popup height：{error}"))?,
                })
            })();
            let geometry = match dimensions {
                Ok(geometry) => geometry,
                Err(error) => {
                    set_status(status, status_until, error);
                    return;
                }
            };
            let Some(resolved) = popup::resolve_popup_geometry(geometry, ratatui_rect(area)) else {
                set_status(status, status_until, "terminal area too small for popup".into());
                return;
            };
            let owner_tab = tab.clone();
            *popup_pending = Some(owner_tab.clone());
            let client = client.clone();
            let events = events.clone();
            tokio::spawn(async move {
                let params = RunParams {
                    line: Some(target.line),
                    on: target.machine,
                    cwd: target.cwd,
                    env: target.env,
                    size: Some(InitialSize { cols: resolved.inner.width, rows: resolved.inner.height }),
                    ..RunParams::default()
                };
                let result = popup::open(
                    &Documents::new(&client), &Terminals::new(&client), &owner_tab, "popup", geometry, params,
                ).await;
                let _ = events.send(UiEvent::PopupCommandDone(result));
            });
        }
        config::CommandKind::PluginAction => unreachable!("已检查命令类型"),
    }
}

/// 命令在状态行里的名字：描述优先，其次命令本身。
fn describe_command(entry: &config::CommandEntry) -> String {
    entry
        .description
        .clone()
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| entry.command.clone())
}

fn report_app_error(
    status: &mut String,
    status_until: &mut Option<Instant>,
    error: hertc::app::Error,
) {
    *status = error.to_string();
    *status_until = Some(Instant::now() + STATUS_TTL);
}

fn content_area(
    app: &App<'_>,
    terminal: &HostTerminal,
    config: &config::Config,
    sidebar: &Sidebar,
) -> Rect {
    let size = terminal.size().unwrap_or(ratatui::layout::Size {
        width: 80,
        height: 24,
    });
    let screen = ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: size.width,
        height: size.height,
    };
    let _ = config;
    layout::from_ratatui(chrome::layout(screen, sidebar.layout_options(app.tab_count())).content)
}

fn open_navigate(
    app: &App<'_>,
    router: &mut Router,
    navigate: &mut Option<Navigate>,
) -> Result<(), app::Error> {
    let space = app.space();
    if !app.space_exists(space) {
        return Err(app::Error::Empty);
    }
    *navigate = Some(Navigate::enter(NavEntry::Space(space.to_owned())));
    router.stack_mut().push(Mode::Navigate);
    Ok(())
}

fn close_navigate(router: &mut Router, navigate: &mut Option<Navigate>) {
    *navigate = None;
    if router.stack().top() == Mode::Navigate {
        router.stack_mut().pop();
    }
}

/// 更新预览或将绑定交给普通动作的入口。
#[allow(clippy::too_many_arguments)]
async fn handle_navigate_key(
    key: KeyEvent,
    app: &mut App<'_>,
    router: &mut Router,
    navigate: &mut Option<Navigate>,
    clamped: bool,
    sort: config::AgentPanelSort,
    config: &config::Config,
    overlays: &mut Overlays,
    quit: &mut bool,
    reload: &mut bool,
    status: &mut String,
    status_until: &mut Option<Instant>,
    navigation: &mut EndpointNavigation<'_>,
) -> Routed {
    let Some(state) = navigate.as_mut() else {
        close_navigate(router, navigate);
        return Routed::Ignored;
    };
    let available = entry_valid(state.selected_entry(), app.workspace(), navigation.endpoints);
    let remote = matches!(state.selected_entry(), NavEntry::EndpointSpace { .. } | NavEntry::Machine(_))
        || matches!(state.selected_entry(), NavEntry::EndpointAgent(request) if &request.id != navigation.active);
    match router.navigate(key, available && navigation.online && !remote) {
        NavigateKey::Cancel => close_navigate(router, navigate),
        NavigateKey::Preview { forward } => state.move_entry(&navigation.entries(app), forward, clamped),
        NavigateKey::Confirm => {
            match state.confirm(|_| available) {
                Confirm::Accept(entry) => {
                    if matches!(entry, NavEntry::Menu(GlobalMenuAction::WhatsNew)) && overlays.releases.notes.is_none() { return Routed::Ignored; }
                    if !clamped || !remote {
                        close_navigate(router, navigate);
                    }
                    confirm_navigate_entry(
                        app,
                        entry,
                        overlays,
                        router,
                        quit,
                        reload,
                        config,
                        status,
                        status_until,
                        navigation,
                    )
                    .await;
                }
                Confirm::Stale => {
                    set_status(status, status_until, "选中目标已变化，请重新选择".to_string());
                }
            }
        }
        NavigateKey::FocusPane(action) => return Routed::Action(action),
        NavigateKey::Binding(binding) => {
            let target_exists = match binding {
                Routed::Action(Action::SwitchWorkspace(index)) => app.space_id_at(index).is_some(),
                Routed::Action(Action::SwitchTab(index)) => app.tab_id_at(index).is_some(),
                Routed::Action(Action::FocusAgent(index)) => index <= navigation.agent_targets(app, sort).len(),
                _ => true,
            };
            if target_exists {
                close_navigate(router, navigate);
                return binding;
            }
        }
        NavigateKey::Unavailable => {
            let message = if remote { "请先确认切换 endpoint" } else { "请先确认可用的 space" };
            set_status(status, status_until, message.into());
        }
        NavigateKey::Ignored => {}
    }
    Routed::Ignored
}

/// 条目是否仍然有效：新建与菜单项不依赖结构，其余要求对应对象仍在。
fn entry_valid(entry: &NavEntry, workspace: &Workspace, endpoints: &EndpointRegistry) -> bool {
    match entry {
        NavEntry::Machine(target) => machine_endpoint(endpoints, target).is_some(),
        NavEntry::NewWorkspace | NavEntry::NewTab | NavEntry::Menu(_) => true,
        NavEntry::Space(space) => workspace.space(space).is_some(),
        NavEntry::EndpointSpace { endpoint, space } => endpoints
            .get(endpoint)
            .and_then(endpoint_workspace)
            .is_some_and(|workspace| workspace.space(space).is_some()),
        NavEntry::EndpointAgent(request) => endpoints.get(&request.id).is_some(),
        NavEntry::Tab { space, tab } => workspace
            .space(space)
            .is_some_and(|space| space.tabs.iter().any(|item| item.id == *tab)),
        NavEntry::Agent { space, tab, pane } => workspace.tab(space, tab).is_some_and(|tab| {
            let mut panes = Vec::new();
            tab.tree.panes(&mut panes);
            panes.iter().any(|(id, _)| *id == pane)
        }),
    }
}

/// 确认一个导航条目：按变体切 space、切 tab、聚焦 pane 或执行菜单项。
async fn confirm_navigate_entry(
    app: &mut App<'_>,
    entry: NavEntry,
    overlays: &mut Overlays,
    router: &mut Router,
    quit: &mut bool,
    reload: &mut bool,
    config: &config::Config,
    status: &mut String,
    status_until: &mut Option<Instant>,
    navigation: &mut EndpointNavigation<'_>,
) {
    match entry {
        NavEntry::Machine(target) => navigation.select_machine(target, false),
        NavEntry::NewWorkspace | NavEntry::NewTab if !navigation.online => {
            set_status(status, status_until, "操作未送达".into());
        }
        NavEntry::NewWorkspace => {
            if let Err(error) = request_new_space(app, config, overlays, router).await {
                report_app_error(status, status_until, error);
            }
        }
        NavEntry::NewTab => {
            let target = StructureTarget::Space(app.space().to_string());
            if let Err(error) = request_new_tab(target, app, config, overlays, router).await {
                report_app_error(status, status_until, error);
            }
        }
        NavEntry::Space(space) => {
            navigation.focus(EndpointFocusTarget::Space(space));
        }
        NavEntry::EndpointSpace { endpoint, space } => {
            navigation.request = Some(ActivateEndpoint {
                id: endpoint,
                target: Some(EndpointFocusTarget::Space(space)),
            });
        }
        NavEntry::Tab { space, tab } => {
            navigation.focus(EndpointFocusTarget::Tab { space, tab });
        }
        NavEntry::Agent { pane, .. } => match navigation.pane_target(app, &pane) {
            Ok(target) => navigation.focus(target),
            Err(error) => report_app_error(status, status_until, error),
        },
        NavEntry::EndpointAgent(request) => navigation.request = Some(request),
        NavEntry::Menu(GlobalMenuAction::WhatsNew) => overlays.open_release_notes(router),
        NavEntry::Menu(GlobalMenuAction::Binding(action)) => apply_menu_action(action, config, overlays, router, quit, reload),
    }
}

/// 当前终端是否处于单列布局。
fn mobile_layout_active(
    app: &App<'_>,
    terminal: &HostTerminal,
    sidebar: &Sidebar,
) -> bool {
    let size = terminal.size().unwrap_or(ratatui::layout::Size {
        width: 80,
        height: 24,
    });
    size.width <= sidebar.mobile_width_threshold(app)
}

fn send(
    attachments: &Attachments,
    terminal: &str,
    bytes: Vec<u8>,
) {
    if let Some(cmd) = attachments.get(terminal) {
        let _ = cmd.command.send(PaneCmd::Bytes(bytes));
    }
}

fn send_paste(
    view: &mut View,
    attachments: &Attachments,
    pane: &str,
    terminal: &str,
    text: &[u8],
) -> bool {
    let Some(attach) = attachments.get(terminal) else { return false };
    view.scroll_to_bottom(pane);
    let Some(bytes) = view.encode_paste(pane, text) else { return false };
    paste::chunks(&bytes, paste::PASTE_CHUNK).into_iter().all(|chunk| {
        attach.command.send(PaneCmd::Bytes(chunk.to_vec())).is_ok()
    })
}

#[allow(clippy::too_many_arguments)]
fn draw(
    terminal: &mut HostTerminal,
    app: &App<'_>,
    view: &mut View,
    host_theme: &host::HostTheme,
    theme: &Palette,
    tab_bar_status: &tab_bar_status::TabBarStatus,
    hostname: &str,
    sidebar: &mut Sidebar,
    endpoint_error: Option<&str>,
    status: &str,
    operation_status: &str,
    lifecycle: Option<(&str, &str, &str)>,
    board: &AgentBoard,
    git_enabled: bool,
    records: &BTreeMap<String, TerminalRecord>,
    sidebar_config: &config::sidebar::SidebarConfig,
    navigate: Option<&mut Navigate>,
    tab_bar_state: &mut chrome::TabBarState,
    reorder: Option<&ReorderDrag>,
    ui: &config::Ui,
    menu: GlobalMenu,
    overlay: Option<&mut Overlay>,
    router: &Router,
    copy: Option<&CopyState>,
    selection: Option<&Selection>,
    toast_config: &config::Toast,
    notification: Option<&notification::Card>,
    clipboard_feedback: bool,
    (endpoints, active, online): (&EndpointRegistry, &ClientEndpointId, bool),
    peek: Option<&mut Peek>,
    popup: Option<&PopupPane>,
    cursor_memory: &mut HostCursorMemory,
) -> Result<(Vec<(String, String, Rect)>, hits::Hits), Box<dyn std::error::Error>> {
    let map = router.map();
    let mut out: Vec<(String, String, Rect)> = Vec::new();
    let navigate_selected = navigate.as_deref().and_then(Navigate::selected);
    terminal.autoresize()?;
    // 每次调度都重画所有可见 pane 和覆盖层。用 Skip 标记空缓冲区作为
    // diff 基准，让空格也重新输出，同时保留本帧 VT 的双宽标记。
    // 不向宿主发清屏指令，避免清掉已有的 kitty placement。
    for cell in &mut terminal.current_buffer_mut().content {
        cell.set_diff_option(ratatui::buffer::CellDiffOption::Skip);
    }
    terminal.swap_buffers();
    let (host_cursor, surface_hits) = {
        let mut frame = terminal.get_frame();
        let workspace = app.workspace();
        let active_space = workspace
            .spaces
            .iter()
            .position(|space| space.id == app.space())
            .unwrap_or(0);
        let active_tab = workspace
            .spaces
            .get(active_space)
            .and_then(|space| space.tabs.iter().position(|tab| tab.id == app.tab()))
            .unwrap_or(0);
        let mut live_panes: Vec<String> = {
            let mut panes = Vec::new();
            for space in &workspace.spaces {
                for tab in &space.tabs {
                    tab.tree.panes(&mut panes);
                }
            }
            panes
                .into_iter()
                .map(|(pane, _)| pane.to_string())
                .collect()
        };
        let chrome_layout = chrome::layout(frame.area(), sidebar.layout_options(app.tab_count()));
        let popup = popup.filter(|popup| popup.active_terminal().is_some());
        if let Some(popup) = popup {
            live_panes.push(popup.pane_id());
        }
        let popup_on_tab = popup.filter(|popup| popup.occupies(app.tab())).and_then(|popup| {
            let geometry = popup::resolve_popup_geometry(popup.geometry, chrome_layout.content)?;
            Some((popup, hits::PopupHit {
                pane: popup.pane_id(),
                inner: layout::from_ratatui(geometry.inner),
                outer: layout::from_ratatui(geometry.outer),
            }))
        });
        let endpoint = endpoints.get(active).expect("活动 endpoint 已登记");
        let git = &endpoint.git;
        let git_view = chrome::GitView {
            board: git,
            enabled: git_enabled,
            now: Instant::now(),
        };
        let tab_segments = tab_bar_status.segments(tab_bar_status::TabBarContext {
            zoomed: workspace
                .spaces
                .get(active_space)
                .and_then(|space| space.tabs.get(active_tab))
                .is_some_and(|tab| tab.zoomed),
            hostname,
        });
        let tab_bar_layout = workspace
            .spaces
            .get(active_space)
            .map(|space| {
                chrome::tab_bar_layout(
                    space,
                    active_tab,
                    chrome_layout.tabs,
                    ui.mouse_capture,
                    tab_bar_state,
                    theme,
                    &tab_segments,
                    tab_bar_status.separator(),
                )
            })
            .unwrap_or_default();
        let agent_panel_sort = sidebar.agent_panel_sort();
        let mut surfaces = chrome::draw(
            &mut frame,
            chrome_layout,
            &tab_bar_layout,
            workspace,
            active_space,
            active_tab,
            theme,
            board,
            git_view,
            records,
            sidebar_config,
            sidebar.section_split(),
            &mut sidebar.scroll,
            navigate_selected,
            ui.status_indicators,
            agent_panel_sort,
            Some((endpoints.entries(), active)),
            menu.update_available || menu.integration_updates_available,
        );
        sidebar.extensions.draw(
            &mut frame,
            &surfaces.sidebar_icons,
            theme,
            extensions::Facts { app, endpoint, online, records },
        );
        if let Some(ReorderDrag::Tab {
            space,
            pointer: Some((col, row)),
            ..
        }) = reorder
            && space == app.space()
            && let Some((_, marker)) = surfaces.tab_drop_at(*col, *row)
        {
            frame.buffer_mut().set_stringn(
                marker.x,
                marker.y,
                "│",
                1,
                Style::default().fg(theme.accent),
            );
        }
        if let Some(ReorderDrag::Space {
            space,
            pointer: Some((col, row)),
            ..
        }) = reorder
            && let Some((_, _, marker)) = surfaces.sidebar_space_drag_at(space, *col, *row, &workspace.spaces)
        {
            frame.buffer_mut().set_stringn(
                marker.x,
                marker.y,
                "─".repeat(usize::from(marker.w)),
                usize::from(marker.w),
                Style::default().fg(theme.accent),
            );
        }
        surfaces.area = Some(layout::from_ratatui(frame.area()));
        let area = layout::from_ratatui(chrome_layout.content);
        let caret = match workspace.tab(app.space(), app.tab()) {
            Some(tab) => {
                let geometry = layout::tab_geometry(
                    tab,
                    area,
                    ui.pane_borders,
                    ui.pane_gaps,
                    ui.pane_outer_borders,
                );
                surfaces.set_tab_geometry(&geometry, view.gutter());
                out = attach_rects(&surfaces, tab);
                let mut labels: Vec<Option<&str>> = Vec::new();
                for (_, pane) in &surfaces.panes {
                    let agent = board
                        .get(pane)
                        .and_then(|entry| entry.agent)
                        .map(hertc_agent::agent::agent_label);
                    labels.push(hertc::render::border::label(
                        tab.tree.pane_label(pane),
                        agent,
                        ui.show_agent_labels_on_pane_borders,
                    ));
                }
                hertc::render::border::draw_outlines(
                    frame.buffer_mut(),
                    &geometry
                        .outlines
                        .iter()
                        .map(|(_, outline)| *outline)
                        .collect::<Vec<_>>(),
                    ui.pane_gaps,
                    &labels,
                    theme,
                );
                let rects: Vec<(&str, Rect)> = out
                    .iter()
                    .map(|(pane, _, rect)| (pane.as_str(), *rect))
                    .collect();
                let mut visible = rects.clone();
                if let Some((_, popup)) = &popup_on_tab {
                    visible.push((popup.pane.as_str(), popup.inner));
                }
                view.sync_visible(&visible, &live_panes);
                view.set_host_theme(host_theme)
                    .map_err(|error| std::io::Error::other(format!("同步宿主颜色失败：{error}")))?;
                let overlay_state = match (copy, selection) {
                    (Some(state), _) => Some((
                        pane::Overlay {
                            selection: state.selection.as_ref(),
                            cursor: Some(state.cursor),
                            theme,
                        },
                        state.pane.as_str(),
                    )),
                    (None, Some(selection)) => Some((
                        pane::Overlay {
                            selection: Some(selection),
                            cursor: None,
                            theme,
                        },
                        selection.pane.as_str(),
                    )),
                    (None, None) => None,
                };
                let caret = view.draw_with_cursor(
                    frame.buffer_mut(),
                    &rects,
                    Some(tab.focus.as_str()),
                    overlay_state,
                );
                // copy mode 的落点取可见光标；隐藏光标的坐标不参与。
                surfaces.pane_cursor = caret.filter(|cursor| cursor.visible).map(|cursor| cursor.position);
                for &region in view.link_hover_regions() {
                    pane::underline_link(frame.buffer_mut(), region);
                    surfaces.link_hover.push(region);
                }
                for (track, pane) in &surfaces.scrollbars {
                    scrollbar::draw_track(
                        frame.buffer_mut(),
                        view,
                        theme,
                        pane,
                        *track,
                        tab.focus == *pane,
                    );
                }
                caret
            }
            None => None,
        };
        let mut lifecycle_area = chrome_layout.content;
        if !chrome_layout.mobile_header.is_empty() {
            let facts = mobile::MobileFacts {
                workspace,
                active_space,
                active_tab,
                board,
                git,
                git_enabled,
                theme,
                status_indicators: ui.status_indicators,
                agent_panel_sort,
            };
            if let Some(navigate) = navigate.filter(|_| overlay.is_none()) {
                let items = mobile::items(
                    &facts,
                    Some(navigate.selected_entry()),
                    frame.area().width.saturating_sub(1),
                    Some((endpoints.entries(), active)),
                    menu,
                );
                let screen = frame.area();
                let notice = u16::from(!operation_status.is_empty() && screen.height > 3);
                let switcher = mobile::switcher_layout(
                    ratatui::layout::Rect { height: screen.height - notice, ..screen },
                    &items,
                    navigate.mobile_scroll,
                    navigate.reveal_mobile_workspace,
                    Some(navigate.selected_entry()),
                );
                mobile::draw_switcher(frame.buffer_mut(), screen, &switcher, &items, theme);
                navigate.mobile_scroll = switcher.scroll;
                navigate.reveal_mobile_workspace = false;
                surfaces.clear_panes();
                surfaces.mobile_switcher = Some(layout::from_ratatui(screen));
                lifecycle_area = switcher.rule;
                surfaces.mobile_viewport = Some(layout::from_ratatui(switcher.viewport));
                surfaces.mobile_close = Some(layout::from_ratatui(switcher.close));
                surfaces.mobile_targets = switcher
                    .targets
                    .iter()
                    .map(|(rect, target)| (layout::from_ratatui(*rect), target.clone()))
                    .collect();
                surfaces.mobile_max_scroll = switcher.max_scroll;
            } else {
                let header = mobile::header_layout(chrome_layout.mobile_header);
                mobile::draw_header(frame.buffer_mut(), header, &facts);
                surfaces.mobile_header = Some(layout::from_ratatui(chrome_layout.mobile_header));
                surfaces.mobile_switch = Some(layout::from_ratatui(header.button));
            }
        }
        if surfaces.mobile_switcher.is_none() && overlay.is_none() && peek.is_none()
            && let Some(rect) = chrome_layout.mode_bar
            && chrome::render_mode_bar(&mut frame, rect, theme, router, copy, menu.update_available, endpoint_error)
        {
            surfaces.mode_bar = Some(layout::from_ratatui(rect));
        }
        if chrome_layout.mobile_header.is_empty() {
            surfaces.status_banner = chrome::draw_status_banner(&mut frame, chrome_layout.content, status, theme)
                .map(layout::from_ratatui);
        } else {
            if let Some((label, state, detail)) = lifecycle {
                surfaces.status_banner = mobile::draw_lifecycle_banner(frame.buffer_mut(), lifecycle_area, label, state, detail, theme)
                    .map(layout::from_ratatui);
            }
            let screen = frame.area();
            if screen.height > chrome_layout.mobile_header.height + u16::from(surfaces.mobile_switcher.is_some())
                && !operation_status.is_empty()
            {
                let row = ratatui::layout::Rect::new(screen.x, screen.bottom() - 1, screen.width, 1);
                mobile::draw_notice_banner(frame.buffer_mut(), row, operation_status, None, theme.red, theme);
                surfaces.endpoint_notice = Some(layout::from_ratatui(row));
            }
        }
        let mut card_rect = Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        if let Some(card) = notification {
            let dot = match card.kind {
                notification::Kind::NeedsAttention => theme.red,
                notification::Kind::Finished => theme.blue,
            };
            if chrome_layout.mobile_header.is_empty() {
                card_rect = toast::draw_card(
                    area,
                    frame.buffer_mut(),
                    &card.title,
                    card.body.as_deref(),
                    dot,
                    toast_config.herdr_position,
                    theme,
                );
            } else {
                let screen = frame.area();
                let offset = u16::from(surfaces.endpoint_notice.is_some() || lifecycle.is_some());
                if screen.width > 0 && screen.height > chrome_layout.mobile_header.height + offset {
                    let row = ratatui::layout::Rect::new(screen.x, screen.bottom() - 1 - offset, screen.width, 1);
                    let (suffix, label) = match card.kind {
                        notification::Kind::NeedsAttention => (" needs attention", "waiting"),
                        notification::Kind::Finished => (" finished", "done"),
                    };
                    let title = card.title.strip_suffix(suffix)
                        .map_or_else(|| card.title.clone(), |agent| format!("{agent} {label}"));
                    mobile::draw_notice_banner(frame.buffer_mut(), row, &title, card.body.as_deref(), dot, theme);
                    card_rect = layout::from_ratatui(row);
                }
            }
            if card_rect.w > 0 && card_rect.h > 0 {
                surfaces.notification_toast = Some(card_rect);
                surfaces.notification_id = Some(card.id);
            }
        }
        if clipboard_feedback && toast_config.clipboard_enabled {
            let feedback_area = if chrome_layout.mobile_header.is_empty() {
                area
            } else {
                layout::from_ratatui(frame.area())
            };
            let feedback = toast::draw_feedback(
                feedback_area,
                frame.buffer_mut(),
                clipboard::OK_MESSAGE,
                toast_config.clipboard_position,
                theme,
                card_rect,
            );
            if feedback.w > 0 && feedback.h > 0 {
                surfaces.copy_feedback = Some(feedback);
            }
        }
        let caret = if let Some((popup, hit)) = popup_on_tab.filter(|_| surfaces.mobile_switcher.is_none()) {
            use ratatui::widgets::{Block, Borders, Clear, Widget};
            let outer = ratatui_rect(hit.outer);
            let buffer = frame.buffer_mut();
            Clear.render(outer, buffer);
            Block::default().borders(Borders::ALL)
                .border_style(Style::default().fg(theme.accent))
                .style(Style::default().bg(theme.panel_bg))
                .title(popup.title.as_str())
                .render(outer, buffer);
            Clear.render(ratatui_rect(hit.inner), buffer);
            let caret = view.draw_with_cursor(buffer, &[(hit.pane.as_str(), hit.inner)], Some(&hit.pane), None);
            surfaces.popup = Some(hit);
            caret
        } else {
            caret
        };
        surfaces.overlay = if let Some(peek) = peek {
            Some(peek.draw(frame.buffer_mut(), area, theme, host_theme))
        } else { overlay.map(|overlay| {
            refresh_navigator(overlay, app, records, git_enabled, endpoints, active);
            if overlay.kind() == OverlayKind::GlobalMenu {
                overlay.menu_launcher = surfaces.sidebar_menu;
            }
            let overlay_area = if overlay.kind() == OverlayKind::ContextMenu { area } else { layout::from_ratatui(frame.area()) };
            overlay_render::draw(frame.buffer_mut(), overlay, overlay_area, map, theme)
        }) };
        let caret = caret.filter(|cursor| {
            let (x, y) = cursor.position;
            if surfaces.popup.is_some() {
                surfaces.popup_cursor_visible(x, y)
            } else {
                copy.is_none() && surfaces.cursor_visible(x, y)
            }
        });
        let caret = surfaces.overlay.as_ref().and_then(|hits| hits.editor_cursor).map(|position| pane::HostCursor {
            position, visible: true, shape: hc_vt::CursorShape::Default, blinking: false,
        }).or(caret);
        let mut host_cursor = cursor_memory.resolve(caret, frame.area());
        if ui.host_cursor.should_draw() {
            // 上游 frame_with_drawn_cursor：只反显原本可见的光标格；
            // 宿主光标仍定位在该格但隐藏。
            if host_cursor.visible
                && let Some(cell) = frame.buffer_mut().cell_mut((host_cursor.x, host_cursor.y))
            {
                cell.modifier.toggle(ratatui::style::Modifier::REVERSED);
            }
            host_cursor.visible = false;
        }
        (host_cursor, surfaces)
    };
    // 光标交给 backend 在同步块里最后提交，不走 ratatui 的 Show 再 MoveTo。
    terminal.backend_mut().set_frame_cursor(host_cursor);
    terminal.apply_buffer_with_cursor(None)?;
    Ok((out, surface_hits))
}

fn ratatui_rect(rect: Rect) -> ratatui::layout::Rect {
    ratatui::layout::Rect::new(rect.x, rect.y, rect.w, rect.h)
}

/// 按本帧可见的 pane 建流、改尺寸，并丢掉已不存在 pane 的流。
///
/// `rects` 只包含本帧可见的 pane，被 zoom 遮住的 pane 沿用原流与尺寸。
fn attach_rects(hits: &hits::Hits, tab: &hertc::workspace::model::Tab) -> Vec<(String, String, Rect)> {
    hits.panes.iter().filter(|(rect, _)| rect.w > 0 && rect.h > 0).filter_map(|(rect, pane)| {
        tab.tree.terminal(pane).map(|terminal| (pane.clone(), terminal.to_owned(), *rect))
    }).collect()
}

fn sync_attachments(
    endpoint: &Endpoint,
    rects: &[(String, String, Rect)],
    popup_hit: Option<&hits::PopupHit>,
    popup: Option<&PopupPane>,
    app: &App<'_>,
    records: &BTreeMap<String, TerminalRecord>,
    attachments: &mut Attachments,
    tx: &mpsc::UnboundedSender<UiEvent>,
) {
    attachments.retain(|_, attach| attach.target.is_current_with_popup(app, records, popup));
    for (pane, terminal, rect) in rects {
        if terminal.is_empty() {
            continue;
        }
        match attachments.get(terminal) {
            Some(cmd) => {
                let _ = cmd.command.send(PaneCmd::Resize(rect.w, rect.h));
            }
            None => {
                let target = Arc::new(AttachTarget {
                    space: app.space().to_owned(),
                    tab: app.tab().to_owned(),
                    pane: pane.clone(),
                    terminal: terminal.clone(),
                    created_ms: records.get(terminal).map(|record| record.created_ms),
                    popup: false,
                });
                let command = spawn_attach(endpoint.clone(), target.clone(), rect.w, rect.h, tx, None);
                attachments.insert(terminal.clone(), PaneAttachment { target, command, ready: false });
            }
        }
    }
    if let Some(hit) = popup_hit && let Some(terminal) = popup.and_then(PopupPane::active_terminal) {
        match attachments.entry(terminal.address.clone()) {
            Entry::Occupied(entry) => {
                let _ = entry.get().command.send(PaneCmd::Resize(hit.inner.w, hit.inner.h));
            }
            Entry::Vacant(entry) => {
                let target = Arc::new(AttachTarget {
                    space: app.space().to_owned(),
                    tab: app.tab().to_owned(),
                    pane: hit.pane.clone(),
                    terminal: terminal.address.clone(),
                    created_ms: Some(terminal.created_ms),
                    popup: true,
                });
                let command = spawn_attach(endpoint.clone(), target.clone(), hit.inner.w, hit.inner.h, tx, None);
                entry.insert(PaneAttachment { target, command, ready: false });
            }
        }
    }
}

fn spawn_attach(
    endpoint: Endpoint,
    target: Arc<AttachTarget>,
    cols: u16,
    rows: u16,
    tx: &mpsc::UnboundedSender<UiEvent>,
    prepared: Option<Attached>,
) -> mpsc::UnboundedSender<PaneCmd> {
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<PaneCmd>();
    let tx = tx.clone();
    tokio::spawn(async move {
        let opened = tokio::select! {
            biased;
            _ = tx.closed() => return,
            opened = async {
                match prepared {
                    Some(attached) => Ok(attached),
                    None => open_pane(&endpoint, &target, cols, rows).await,
                }
            } => opened,
        };
        let send = |event| tx.send(UiEvent::Attach { target: target.clone(), event });
        let mut attached = match opened {
            Ok(attached) => attached,
            Err(error) => {
                let _ = send(PaneEvent::Closed(error));
                return;
            }
        };
        while !cmd_rx.is_closed() {
            let event = tokio::select! {
                _ = tx.closed() => return,
                event = attached.next() => match event {
                    Ok(Some(StreamEvent::Repaint(bytes))) => PaneEvent::Repaint(bytes),
                    Ok(Some(StreamEvent::Output(bytes))) => PaneEvent::Output(bytes),
                    Ok(Some(StreamEvent::Closed(reason))) => PaneEvent::Closed(PaneEnd::from_close(&reason)),
                    Ok(Some(StreamEvent::Resize { .. }))
                    | Ok(Some(StreamEvent::Control { .. })) => continue,
                    Ok(None) => PaneEvent::Closed(PaneEnd::Kept("终端流已结束".into())),
                    Err(error) => PaneEvent::Closed(PaneEnd::Kept(error.to_string())),
                },
                cmd = cmd_rx.recv() => {
                    let Some(cmd) = cmd else { return };
                    let execute = async {
                        match cmd {
                            PaneCmd::Bytes(bytes) => attached.send_input(&bytes).await,
                            PaneCmd::Release(bytes) => attached.send_release(&bytes).await,
                            PaneCmd::Focus(focused) => attached.focus(focused).await,
                            PaneCmd::Resize(cols, rows) => attached.resize(cols, rows).await,
                        }
                    };
                    tokio::select! {
                        biased;
                        _ = tx.closed() => return,
                        result = execute => match result {
                            Ok(()) => continue,
                            Err(error) => PaneEvent::Closed(PaneEnd::from_attach_error(&error)),
                        },
                    }
                }
            };
            let ended = matches!(&event, PaneEvent::Closed(_));
            if send(event).is_err() || ended {
                return;
            }
        }
    });
    cmd_tx
}

async fn open_pane(endpoint: &Endpoint, target: &AttachTarget, cols: u16, rows: u16) -> Result<Attached, PaneEnd> {
    let params = AttachParams {
        terminal: target.terminal.clone(),
        caller: None,
        observe: false,
        resize_notifications: false,
        quiet_human_release: true,
        history: 2000,
        cols,
        rows,
        display: None,
        resumed: false,
    };
    let attached = Attached::open(endpoint, params).await.map_err(|error| PaneEnd::from_attach_error(&error))?;
    if attached.terminal().address != target.terminal
        || target.created_ms.is_some_and(|created| created != attached.terminal().created_ms)
    {
        return Err(PaneEnd::Kept("attach 的终端身份已变化".into()));
    }
    Ok(attached)
}

/// 在活动 endpoint 的 server 上读取系统信息。
async fn endpoint_command(client: &hc_proto::client::Client, line: &str) -> Result<ExecResult, String> {
    let terminals = Terminals::new(client);
    if let Some(reason) = terminals.exec_unavailable() {
        return Err(reason);
    }
    terminals.exec(line, None, Default::default(), None, Duration::from_secs(2))
        .await.map_err(|error| error.to_string())
}

async fn endpoint_hostname(client: &hc_proto::client::Client) -> Result<String, String> {
    let result = endpoint_command(client, "command -p uname -n || hostname.exe").await?;
    let name = std::str::from_utf8(command_stdout(&result)?)
        .map_err(|_| "目标机器返回的 hostname 不是 UTF-8")?
        .trim_end_matches(['\r', '\n']);
    if name.trim().is_empty() || name.chars().any(char::is_control) {
        return Err("目标机器返回的 hostname 为空或含控制字符".into());
    }
    Ok(name.to_owned())
}

/// 读取 server 所在机器的时间。Unix 和 Windows 各使用系统的日期命令。
async fn endpoint_datetime(client: &hc_proto::client::Client) -> Result<time::PrimitiveDateTime, String> {
    const LINE: &str = "command -p date +%Y-%m-%dT%H:%M:%S || powershell.exe -NoProfile -NonInteractive -Command \"Get-Date -Format s\"";
    let output = endpoint_command(client, LINE).await?;
    let text = command_output(&output)?.ok_or("目标机器返回的时间为空")?;
    time::PrimitiveDateTime::parse(&text, &time::format_description::well_known::Iso8601::DEFAULT)
        .map_err(|error| format!("目标机器返回的时间无效：{error}"))
}

/// tab bar 右侧命令的工作线程：一次只跑一条，结果回主循环。
fn spawn_tab_bar_command(
    client: hc_proto::client::Client,
    tx: mpsc::UnboundedSender<UiEvent>,
) -> mpsc::UnboundedSender<tab_bar_status::TabBarCommandRequest> {
    let (job_tx, mut job_rx) = mpsc::unbounded_channel::<tab_bar_status::TabBarCommandRequest>();
    tokio::spawn(async move {
        let terminals = Terminals::new(&client);
        while let Some(request) = job_rx.recv().await {
            let result = match terminals
                .exec(
                    &request.command,
                    request.cwd.as_deref(),
                    request.env,
                    request.on.as_deref(),
                    request.timeout,
                )
                .await
            {
                Ok(exec) => command_output(&exec),
                Err(error) => Err(error.to_string()),
            };
            if tx
                .send(UiEvent::TabBarCommand {
                    generation: request.generation,
                    index: request.index,
                    result,
                })
                .is_err()
            {
                return;
            }
        }
    });
    job_tx
}

/// 一条命令的显示文本：成功时取净化后的 stdout 末行，失败、超时与截断都报原因。
fn command_output(exec: &ExecResult) -> Result<Option<String>, String> {
    Ok(tab_bar_status::command_output_text(command_stdout(exec)?))
}

fn command_stdout(exec: &ExecResult) -> Result<&[u8], String> {
    if exec.timed_out {
        return Err(format!("超时（{} ms）", exec.ms));
    }
    if exec.truncated {
        return Err("输出超过 core 的保留上限".to_string());
    }
    match exec.code {
        Some(0) => Ok(&exec.stdout),
        Some(code) => Err(format!("退出码 {code}")),
        None => Err(match exec.signal {
            Some(signal) => format!("被信号 {signal} 结束"),
            None => "没有退出码".to_string(),
        }),
    }
}

/// 归约各 endpoint 的位置和可见需求，以连接代际投递探针结果。
#[allow(clippy::too_many_arguments)]
fn sync_git(
    endpoints: &mut EndpointRegistry,
    active: &ClientEndpointId,
    app: &App<'_>,
    records: &BTreeMap<String, TerminalRecord>,
    enabled: bool,
    all_spaces: bool,
    sidebar_visible: bool,
    focus_changed: bool,
    worktree: Option<&PanePlace>,
    tx: &mpsc::UnboundedSender<UiEvent>,
    now: Instant,
) -> bool {
    let mut changed = false;
    for entry in endpoints.entries_mut() {
        let Some(connection) = entry.connection().filter(|connection| !connection.client().is_closed()) else {
            continue;
        };
        let client = connection.client().clone();
        let current = entry.id == *active;
        let workspace = if current { Some(app.workspace()) } else {
            entry.snapshot.as_ref().and_then(|snapshot| snapshot.workspace.as_ref())
        };
        let terminal = |address: &str| {
            if current {
                records.get(address)
            } else {
                entry.snapshot.as_ref()?.terminals.iter().find(|record| record.address == address)
            }
        };
        let machines = if entry.machines_current() { entry.machines.as_slice() } else { &[] };
        let available = Terminals::new(&client).exec_unavailable().is_none();
        let worktree_places = workspace.filter(|workspace| sidebar_visible && available && !workspace.spaces.is_empty())
            .into_iter().flat_map(|workspace| &workspace.spaces)
            .filter(|space| space.worktree.is_none())
            .filter_map(|space| {
                // 独立核实旧 cwd，避免用 pane 的查询结果掩盖无效的 folder。
                let place = workspace_worktree::identity_place(space, terminal)?;
                Some((space.id.clone(), place.resolve_machine(machines)?))
            }).collect();
        changed |= entry.git.show_worktrees(worktree_places, now);
        if enabled && let Some(workspace) = workspace {
            let mut places_changed = false;
            let mut panes = BTreeSet::new();
            for (pane, terminal) in workspace.panes() {
                let record = if current {
                    records.get(terminal)
                } else {
                    entry.snapshot.as_ref().and_then(|snapshot| snapshot.terminals.iter().find(|record| record.address == terminal))
                };
                let place = record.and_then(pane_place).and_then(|place| place.resolve_machine(machines));
                places_changed |= entry.git.set_place(pane, place);
                panes.insert(pane.to_string());
            }
            places_changed |= entry.git.retain(&panes);
            let visible = if all_spaces { panes } else if current {
                focused_tab_panes(app).into_iter().collect()
            } else {
                BTreeSet::new()
            };
            if available {
                entry.git.show(visible, places_changed || (current && focus_changed), now);
            } else {
                entry.git.hide();
            }
            changed |= places_changed;
        } else {
            entry.git.hide();
        }
        if current && let Some(place) = worktree {
            entry.git.request_place(place.clone(), now);
        }
        if let Some(request) = entry.git.next(now) {
            let tx = tx.clone();
            let endpoint = entry.id.clone();
            let generation = entry.generation();
            tokio::spawn(async move {
                let place = &request.place;
                let result = probe::query(&Terminals::new(&client), &place.cwd, place.machine.as_deref()).await;
                let _ = tx.send(UiEvent::GitFacts { endpoint, generation, request, result });
            });
        }
    }
    changed
}

/// 未由用户命名的 space 名跟随其首个 pane 当前所在的项目：cwd 在仓库内取仓库根目录名，
/// 不在仓库内取目录名（home 为 `~`）。规则同 herdr app 的 `display_name_from`。
/// 取不到仓库事实、又没确认不在仓库内时保留已保存的名字；只返回真的会变的名字。
fn derived_space_labels(
    workspace: &Workspace,
    board: &GitBoard,
    records: &BTreeMap<String, TerminalRecord>,
) -> BTreeMap<String, String> {
    let mut labels = BTreeMap::new();
    for space in &workspace.spaces {
        if space.custom_label {
            continue;
        }
        let Some((pane, terminal)) = space.first_pane() else {
            continue;
        };
        let label = match board.facts(pane) {
            Some(facts) => naming::project_label(Some(&facts.repo_root), None),
            None if board.no_repo(pane) => {
                let cwd = records
                    .get(terminal)
                    .and_then(terminal_cwd)
                    .or(space.cwd.as_deref());
                naming::fallback_label(cwd)
            }
            None => continue,
        };
        if label != space.label {
            labels.insert(space.id.clone(), label);
        }
    }
    labels
}

/// `MOUSE_ALTERNATE_SCROLL` 的 DEC 模式号：alternate screen 上的滚轮转方向键。
const MOUSE_ALTERNATE_SCROLL: u16 = 1007;

/// 一次终端鼠标手势从按下到释放占用同一个 attach 流。
struct PaneMouseGesture {
    target: Arc<AttachTarget>,
    attachment: mpsc::UnboundedSender<PaneCmd>,
    button: MouseButton,
    stripped_modifiers: KeyModifiers,
    content: Rect,
    last_event: MouseEvent,
}

impl PaneMouseGesture {
    fn press(
        app: &App<'_>,
        view: &mut View,
        attachments: &Attachments,
        mouse: MouseEvent,
        pane: &str,
        content: Rect,
        stripped_modifiers: KeyModifiers,
    ) -> Option<Self> {
        let terminal = app.terminal_of(pane)?;
        Self::press_target(attachments.get(&terminal)?, view, mouse, content, stripped_modifiers)
    }

    fn press_target(
        attach: &PaneAttachment,
        view: &mut View,
        mouse: MouseEvent,
        content: Rect,
        stripped_modifiers: KeyModifiers,
    ) -> Option<Self> {
        let MouseEventKind::Down(button) = mouse.kind else {
            return None;
        };
        let press = MouseEvent { modifiers: mouse.modifiers.difference(stripped_modifiers), ..mouse };
        let bytes = encode_pane_mouse(view, &press, &attach.target.pane, content)?;
        if bytes.is_empty() {
            return None;
        }
        attach.command.send(PaneCmd::Bytes(bytes)).ok()?;
        Some(Self {
            target: attach.target.clone(),
            attachment: attach.command.clone(),
            button,
            stripped_modifiers,
            content,
            last_event: mouse,
        })
    }

    fn is_current(
        &self,
        app: &App<'_>,
        records: &BTreeMap<String, TerminalRecord>,
        attachments: &Attachments,
        popup: Option<&PopupPane>,
    ) -> bool {
        !self.attachment.is_closed()
            && attachments.get(&self.target.terminal).is_some_and(|attach| Arc::ptr_eq(&attach.target, &self.target))
            && app.space() == self.target.space
            && app.tab() == self.target.tab
            && self.target.is_current_with_popup(app, records, popup)
    }

    fn forward(&mut self, view: &mut View, mut mouse: MouseEvent, content: Option<Rect>) {
        if let Some(content) = content.filter(|rect| rect.w > 0 && rect.h > 0) {
            self.content = content;
        }
        self.last_event = mouse;
        mouse.column = mouse.column.clamp(self.content.x, self.content.x.saturating_add(self.content.w - 1));
        mouse.row = mouse.row.clamp(self.content.y, self.content.y.saturating_add(self.content.h - 1));
        mouse.modifiers = mouse.modifiers.difference(self.stripped_modifiers);
        if let Some(bytes) = encode_pane_mouse(view, &mouse, &self.target.pane, self.content) {
            let _ = self.attachment.send(PaneCmd::Bytes(bytes));
        }
    }

    fn release(mut self, view: &mut View) {
        let mouse = MouseEvent { kind: MouseEventKind::Up(self.button), ..self.last_event };
        self.forward(view, mouse, None);
    }
}

/// 把一次鼠标事件按该 pane 的终端协议编码后发过去；发送前回到贴底。
fn forward_mouse(
    app: &App<'_>,
    view: &mut View,
    attachments: &Attachments,
    mouse: &MouseEvent,
    pane: &str,
    content: Rect,
) {
    let Some(terminal_id) = app.terminal_of(pane) else {
        return;
    };
    if let Some(bytes) = encode_pane_mouse(view, mouse, pane, content) {
        send(attachments, &terminal_id, bytes);
    }
}

fn wheel_mouse(
    view: &mut View,
    attachments: &Attachments,
    mouse: &MouseEvent,
    pane: &str,
    terminal: Option<&str>,
    content: Option<Rect>,
    lines: usize,
) {
    let up = mouse.kind == MouseEventKind::ScrollUp;
    let route = if content.is_some() {
        scroll::wheel_route(
            view.mouse_tracking(pane),
            view.alt_screen(pane).unwrap_or(false),
            view.mode(pane, MOUSE_ALTERNATE_SCROLL).unwrap_or(false),
        )
    } else {
        scroll::WheelRoute::HostScroll
    };
    match route {
        scroll::WheelRoute::HostScroll => {
            let lines = isize::try_from(lines).unwrap_or(isize::MAX);
            view.scroll(pane, if up { lines } else { -lines });
        }
        scroll::WheelRoute::MouseReport => {
            if let (Some(terminal), Some(content)) = (terminal, content)
                && let Some(bytes) = encode_pane_mouse(view, mouse, pane, content)
            {
                send(attachments, terminal, bytes);
            }
        }
        scroll::WheelRoute::AlternateScroll => {
            view.scroll_to_bottom(pane);
            if let (Some(terminal), Some(bytes)) = (terminal, alternate_scroll_bytes(view, pane, up)) {
                send(attachments, terminal, bytes);
            }
        }
    }
}

fn encode_pane_mouse(view: &mut View, mouse: &MouseEvent, pane: &str, content: Rect) -> Option<Vec<u8>> {
    let input = to_mouse_input(mouse, content)?;
    view.scroll_to_bottom(pane);
    view.encode_mouse(pane, input)
}

/// alternate screen 上的滚轮转成方向键，编码方式由终端自己的键模式决定。
fn alternate_scroll_bytes(view: &View, pane: &str, up: bool) -> Option<Vec<u8>> {
    let spec = VtKeyEvent {
        action: KeyAction::Press,
        key: if up { Key::ArrowUp } else { Key::ArrowDown },
        ..VtKeyEvent::default()
    };
    view.encode_key_event(pane, &spec)
}

/// `pageup`/`pagedown` 在纯 shell 里翻页滚本地视图；返回该按键是否已被本地消费。
fn page_key_scroll(key: crossterm::event::KeyEvent, view: &mut View, pane: &str) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    if key.modifiers != KeyModifiers::NONE {
        return false;
    }
    let up = match key.code {
        KeyCode::PageUp => true,
        KeyCode::PageDown => false,
        _ => return false,
    };
    let (Some(alt_screen), Some(app_cursor), Some(bracketed_paste)) = (
        view.alt_screen(pane),
        view.mode(pane, 1),
        view.mode(pane, 2004),
    ) else {
        return false;
    };
    if !scroll::plain_page_keys_scroll(
        view.mouse_tracking(pane),
        alt_screen,
        app_cursor,
        bracketed_paste,
    ) {
        return false;
    }
    let rows = view.viewport_rows(pane) as isize;
    view.scroll(pane, if up { rows } else { -rows });
    true
}

fn to_mouse_input(mouse: &MouseEvent, area: Rect) -> Option<MouseInput> {
    let kind = mouse.kind;
    let button = match kind {
        MouseEventKind::Down(button)
        | MouseEventKind::Up(button)
        | MouseEventKind::Drag(button) => match button {
                MouseButton::Left => Some(VtButton::Left),
                MouseButton::Right => Some(VtButton::Right),
                MouseButton::Middle => Some(VtButton::Middle),
        },
        MouseEventKind::ScrollUp => Some(VtButton::WheelUp),
        MouseEventKind::ScrollDown => Some(VtButton::WheelDown),
        MouseEventKind::ScrollLeft => Some(VtButton::WheelLeft),
        MouseEventKind::ScrollRight => Some(VtButton::WheelRight),
        MouseEventKind::Moved => None,
    };
    let action = match kind {
        MouseEventKind::Down(_)
        | MouseEventKind::ScrollUp
        | MouseEventKind::ScrollDown
        | MouseEventKind::ScrollLeft
        | MouseEventKind::ScrollRight => MouseAction::Press,
        MouseEventKind::Up(_) => MouseAction::Release,
        MouseEventKind::Drag(_) | MouseEventKind::Moved => MouseAction::Motion,
    };
    let column = mouse.column.checked_sub(area.x)?;
    let row = mouse.row.checked_sub(area.y)?;
    if column >= area.w || row >= area.h {
        return None;
    }
    let mut mods = Mods::NONE;
    for (source, target) in [
        (KeyModifiers::SHIFT, Mods::SHIFT),
        (KeyModifiers::ALT, Mods::ALT),
        (KeyModifiers::CONTROL, Mods::CTRL),
        (KeyModifiers::SUPER, Mods::SUPER),
        (KeyModifiers::HYPER, Mods::HYPER),
        (KeyModifiers::META, Mods::META),
    ] {
        if mouse.modifiers.contains(source) {
            mods = mods.union(target);
        }
    }
    Some(MouseInput {
        action,
        button,
        mods,
        position: MousePosition::Cell { column, row },
    })
}

