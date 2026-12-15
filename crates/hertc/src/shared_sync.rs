//! 每个 core 的独立共享结构同步任务：串行读取待同步操作，在原始文档上 CAS 提交，
//! 再用 CAS 从本地状态移除已确认的操作。主循环只发送唤醒与收尾信号。

use std::time::Duration;

use hc_proto::client::Client;
use hc_proto::endpoint::Endpoint;
use hc_proto::jsonrpc::error_kind;
use hertc_engine::document::Documents;
use hertc_engine::session;
use hertc_engine::terminal::Terminals;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::workspace::state;
use crate::workspace::sync::{self, ApplyResult, SharedOp, SharedOpKind};

const MAX_ATTEMPTS: u32 = 8;
const RPC_TIMEOUT: Duration = Duration::from_secs(8);
const DOC_LIMIT: usize = 1024 * 1024;
const RESIZE_INTERVAL: Duration = Duration::from_millis(100);
const BACKOFF_START: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(8);

/// 同步任务回报给主循环的结果。
#[derive(Debug, Default)]
pub struct SyncReport {
    /// 已从持久状态移除的操作（已写入、已满足或已判定终止）。
    pub resolved: Vec<SharedOp>,
    /// 需要显示在状态行的原因。
    pub messages: Vec<String>,
    /// 当前是否仍有待同步操作。
    pub pending: bool,
}

enum Command {
    Wake { flush: bool },
    Drain { reply: oneshot::Sender<bool> },
    Shutdown,
}

/// 一个 core 的共享同步任务句柄。
pub struct SharedSync {
    tx: mpsc::UnboundedSender<Command>,
    handle: JoinHandle<()>,
}

impl SharedSync {
    pub fn start(endpoint: Endpoint, reports: mpsc::UnboundedSender<SyncReport>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let handle = tokio::spawn(run(endpoint, reports, rx));
        Self { tx, handle }
    }

    pub fn wake(&self, flush: bool) {
        let _ = self.tx.send(Command::Wake { flush });
    }

    /// 等待待同步列表清空；超时返回 false。
    pub async fn drain(&self, timeout: Duration) -> bool {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(Command::Drain { reply }).is_err() {
            return false;
        }
        tokio::time::timeout(timeout, rx)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(false)
    }

    pub fn stop(self) {
        let _ = self.tx.send(Command::Shutdown);
        self.handle.abort();
    }
}

struct PendingDrain(Option<oneshot::Sender<bool>>);

impl PendingDrain {
    fn reply(&mut self, idle: bool) {
        if let Some(reply) = self.0.take() {
            let _ = reply.send(idle);
        }
    }
}

async fn run(
    endpoint: Endpoint,
    reports: mpsc::UnboundedSender<SyncReport>,
    mut rx: mpsc::UnboundedReceiver<Command>,
) {
    let mut client: Option<Client> = None;
    let mut recover = true;
    let mut backoff = BACKOFF_START;
    let mut retry_at: Option<tokio::time::Instant> = None;
    let mut last_doc_write: Option<tokio::time::Instant> = None;
    let mut flush_now = false;
    let mut drain = PendingDrain(None);
    let mut reported_connection = false;
    let mut reported_retry: Option<String> = None;

    loop {
        if client.is_none() {
            match session::connect_endpoint(endpoint.clone()).await {
                Ok(connection) => {
                    client = Some(connection.client().clone());
                    backoff = BACKOFF_START;
                    retry_at = None;
                    reported_connection = false;
                }
                Err(error) => {
                    if !reported_connection {
                        reported_connection = true;
                        let _ = reports.send(SyncReport {
                            resolved: Vec::new(),
                            messages: vec![format!("共享结构同步连接失败：{error}")],
                            pending: true,
                        });
                    }
                    let deadline = tokio::time::Instant::now() + backoff;
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                    if !wait_until(
                        &mut rx,
                        Some(deadline),
                        &mut flush_now,
                        &mut drain,
                        &mut retry_at,
                    )
                    .await
                    {
                        return;
                    }
                    continue;
                }
            }
        }
        if let Some(deadline) = retry_at
            && tokio::time::Instant::now() < deadline
        {
            if !wait_until(
                &mut rx,
                Some(deadline),
                &mut flush_now,
                &mut drain,
                &mut retry_at,
            )
            .await
            {
                return;
            }
            continue;
        }
        retry_at = None;
        let Some(current) = client.as_ref().cloned() else {
            continue;
        };
        let outcome = process(&current, flush_now, &mut last_doc_write, &mut recover).await;
        flush_now = false;
        if current.is_closed() {
            client = None;
        }
        match outcome {
            ProcessOutcome::Idle => {
                drain.reply(true);
                if !wait_until(&mut rx, None, &mut flush_now, &mut drain, &mut retry_at).await {
                    return;
                }
            }
            ProcessOutcome::Done(report) => {
                let pending = report.pending;
                let report_has_messages = !report.messages.is_empty();
                if !report.messages.is_empty() {
                    reported_retry = report.messages.first().cloned();
                    let _ = reports.send(report);
                } else if !report.resolved.is_empty() || pending {
                    let _ = reports.send(report);
                }
                if !pending {
                    drain.reply(true);
                    backoff = BACKOFF_START;
                    if !wait_until(&mut rx, None, &mut flush_now, &mut drain, &mut retry_at).await {
                        return;
                    }
                } else if !report_has_messages {
                    retry_at = Some(tokio::time::Instant::now() + Duration::from_millis(20));
                } else {
                    retry_at = Some(tokio::time::Instant::now() + backoff);
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                }
            }
            ProcessOutcome::WaitUntil(deadline) => {
                if !wait_until(
                    &mut rx,
                    Some(deadline),
                    &mut flush_now,
                    &mut drain,
                    &mut retry_at,
                )
                .await
                {
                    return;
                }
            }
            ProcessOutcome::Retry(message) => {
                if reported_retry.as_deref() != Some(message.as_str()) {
                    reported_retry = Some(message.clone());
                    let _ = reports.send(SyncReport {
                        resolved: Vec::new(),
                        messages: vec![message],
                        pending: true,
                    });
                }
                let deadline = tokio::time::Instant::now() + backoff;
                backoff = (backoff * 2).min(BACKOFF_MAX);
                retry_at = Some(deadline);
            }
        }
    }
}

async fn wait_until(
    rx: &mut mpsc::UnboundedReceiver<Command>,
    deadline: Option<tokio::time::Instant>,
    flush_now: &mut bool,
    drain: &mut PendingDrain,
    retry_at: &mut Option<tokio::time::Instant>,
) -> bool {
    let sleep = async {
        match deadline {
            Some(deadline) => tokio::time::sleep_until(deadline).await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => return true,
            command = rx.recv() => {
                match command {
                    Some(Command::Wake { flush }) => {
                        *flush_now |= flush;
                        *retry_at = None;
                        return true;
                    }
                    Some(Command::Drain { reply }) => {
                        drain.0 = Some(reply);
                        *flush_now = true;
                        *retry_at = None;
                        return true;
                    }
                    Some(Command::Shutdown) | None => {
                        drain.reply(false);
                        return false;
                    }
                }
            }
        }
    }
}

enum ProcessOutcome {
    Idle,
    Done(SyncReport),
    WaitUntil(tokio::time::Instant),
    Retry(String),
}

async fn process(
    client: &Client,
    flush_now: bool,
    last_doc_write: &mut Option<tokio::time::Instant>,
    recover: &mut bool,
) -> ProcessOutcome {
    let docs = Documents::new(client);
    let doc = match timeout(docs.read(state::DOC)).await {
        Ok(Ok(doc)) => doc,
        Ok(Err(error)) => return ProcessOutcome::Retry(format!("读取本地结构失败：{error}")),
        Err(()) => return ProcessOutcome::Retry("读取本地结构超时".to_string()),
    };
    let workspace = match state::workspace_from_doc(&doc) {
        Ok(Some(workspace)) => workspace,
        Ok(None) => return ProcessOutcome::Idle,
        Err(error) => return ProcessOutcome::Retry(format!("本地结构无法解析：{error}")),
    };
    let terminals = Terminals::new(client);
    if *recover {
        if !workspace.pending_close.is_empty() {
            let mut checked = workspace.clone();
            let mut closed = Vec::new();
            for member in &workspace.pending_close {
                match timeout(terminals.get(&member.terminal)).await {
                    Ok(Err(e)) if e.is_not_found() => closed.push(member.terminal.clone()),
                    Ok(Ok(t))
                        if member.created_ms == Some(t.created_ms)
                            && t.address == member.terminal =>
                    {
                        if t.state == "finished" && !recoverable(&t) {
                            closed.push(member.terminal.clone());
                        }
                    }
                    _ => {
                        return ProcessOutcome::Retry(format!(
                            "{} 关闭结果待核实",
                            member.terminal
                        ));
                    }
                }
            }
            crate::workspace::close::finalize_close(
                &mut checked,
                &workspace.pending_close,
                &closed,
            );
            let Ok(value) = serde_json::to_value(checked) else {
                return ProcessOutcome::Retry("关闭结果无法保存".into());
            };
            if !matches!(
                timeout(docs.write(state::DOC, value, doc.version)).await,
                Ok(Ok(_))
            ) {
                return ProcessOutcome::Retry("关闭结果待重新核实".into());
            }
            *recover = false;
            return ProcessOutcome::Done(SyncReport {
                messages: vec![format!(
                    "已核实中断的关闭，{} 个 terminal 仍保留",
                    workspace.pending_close.len() - closed.len()
                )],
                pending: true,
                ..Default::default()
            });
        }
        *recover = false;
    }
    if workspace.pending_shared.is_empty() {
        return ProcessOutcome::Idle;
    }
    let doc_ops: Vec<SharedOp> = workspace
        .pending_shared
        .iter()
        .filter(|op| !op.kind.is_where())
        .cloned()
        .collect();
    let where_ops: Vec<SharedOp> = workspace
        .pending_shared
        .iter()
        .filter(|op| op.kind.is_where())
        .cloned()
        .collect();

    if !doc_ops.is_empty()
        && !flush_now
        && doc_ops
            .iter()
            .all(|op| matches!(op.kind, SharedOpKind::Resize { .. }))
        && let Some(last) = *last_doc_write
    {
        let due = last + RESIZE_INTERVAL;
        if tokio::time::Instant::now() < due {
            return ProcessOutcome::WaitUntil(due);
        }
    }

    let mut resolved = Vec::new();
    let mut messages = Vec::new();
    let mut version = None;

    // where 只更新该 terminal 的 where 键。
    if !where_ops.is_empty() {
        let view = match timeout(docs.read(state::APP_DOC)).await {
            Ok(Ok(doc)) if sync::validate_doc(&doc.value).is_ok() => {
                Some(sync::SharedView::from_doc(&doc.value))
            }
            _ => None,
        };
        for op in &where_ops {
            let SharedOpKind::Where {
                terminal, value, ..
            } = &op.kind
            else {
                continue;
            };
            let Some(view) = &view else {
                messages.push("where 等待有效共享结构".into());
                break;
            };
            let current = match timeout(terminals.get(terminal)).await {
                Ok(Ok(t)) => t,
                Ok(Err(e)) if e.is_not_found() => {
                    resolved.push(op.clone());
                    continue;
                }
                _ => {
                    messages.push(format!("{terminal} where 身份待核实"));
                    break;
                }
            };
            let owned = view.placements().iter().any(|p| {
                p.terminal == terminal
                    && workspace.ordered_panes().iter().any(|e| {
                        e.terminal == terminal && e.space == p.space.id && e.tab == p.tab.id
                    })
            });
            if !owned
                || current.state != "live"
                || current.address != *terminal
                || workspace.shared_created.get(terminal) != Some(&current.created_ms)
                || current.labels.get("where") == Some(value)
            {
                resolved.push(op.clone());
                continue;
            }
            let mut labels = std::collections::BTreeMap::new();
            labels.insert("where".to_string(), value.clone());
            match timeout(terminals.label(terminal, labels)).await {
                Ok(Ok(())) => resolved.push(op.clone()),
                Ok(Err(error)) if error.is_not_found() => resolved.push(op.clone()),
                Ok(Err(error)) => {
                    messages.push(format!("{}：{error}", op.kind.summary()));
                    break;
                }
                Err(()) => {
                    messages.push(format!("{}：更新超时", op.kind.summary()));
                    break;
                }
            }
        }
    }

    if !doc_ops.is_empty() {
        match apply_doc_ops(&docs, &terminals, &doc_ops).await {
            Ok(batch) => {
                version = batch.version;
                resolved.extend(batch.resolved);
                messages.extend(batch.messages);
                if batch.wait_capacity {
                    if !resolved.is_empty() {
                        let _ = confirm_ops(&docs, &resolved, None).await;
                    }
                    return ProcessOutcome::Retry(
                        "共享文档超过 1 MiB 容量上限，待同步操作保留".to_string(),
                    );
                }
                if batch.wrote {
                    *last_doc_write = Some(tokio::time::Instant::now());
                }
            }
            Err(message) => {
                // 文档格式或连接问题：保留操作，等待相关内容变化或退避重试。
                if !resolved.is_empty() {
                    let _ = confirm_ops(&docs, &resolved, None).await;
                }
                return ProcessOutcome::Retry(message);
            }
        }
    }

    if !resolved.is_empty() {
        if let Err(error) = confirm_ops(&docs, &resolved, version).await {
            return ProcessOutcome::Retry(error);
        }
    }
    let pending = doc_ops.len() + where_ops.len() > resolved.len();
    let report = SyncReport {
        resolved,
        messages,
        pending,
    };
    ProcessOutcome::Done(report)
}

struct DocBatch {
    resolved: Vec<SharedOp>,
    messages: Vec<String>,
    wrote: bool,
    wait_capacity: bool,
    version: Option<u64>,
}

async fn apply_doc_ops(
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    ops: &[SharedOp],
) -> Result<DocBatch, String> {
    for _ in 0..MAX_ATTEMPTS {
        let doc = match timeout(docs.read(state::APP_DOC)).await {
            Ok(Ok(doc)) => doc,
            Ok(Err(error)) => return Err(format!("读取 herdr-app 文档失败：{error}")),
            Err(()) => return Err("读取 herdr-app 文档超时".to_string()),
        };
        if let Err(reason) = sync::validate_doc(&doc.value) {
            return Err(format!("herdr-app 文档结构无效：{reason}"));
        }
        let latest = timeout(docs.read(state::DOC))
            .await
            .map_err(|_| "核实待同步操作超时")?
            .map_err(|e| e.to_string())?;
        let workspace = state::workspace_from_doc(&latest)
            .map_err(|e| e.to_string())?
            .ok_or("本地结构已移除")?;
        if !ops.iter().all(|op| workspace.pending_shared.contains(op)) {
            return Ok(DocBatch {
                resolved: vec![],
                messages: vec![],
                wrote: false,
                wait_capacity: false,
                version: None,
            });
        }
        if doc.value.is_null() && workspace.shared_version.is_some_and(|v| v > 0) {
            return Err("herdr-app 已删除，待同步操作保留，请核对共享结构".into());
        }
        let mut value = doc.value.clone();
        let mut resolved = Vec::new();
        let mut messages = Vec::new();
        let mut changed = false;
        for op in ops {
            let removed = match &op.kind {
                SharedOpKind::CreateSpace { space, .. } => {
                    workspace.shared_names.contains_key(space)
                        && !value["spaces"]
                            .as_array()
                            .is_some_and(|entries| entries.iter().any(|s| s["id"] == *space))
                }
                SharedOpKind::CreateTab { tab, .. } => {
                    workspace.shared_names.contains_key(tab)
                        && !sync::SharedView::from_doc(&value)
                            .spaces
                            .iter()
                            .any(|s| s.tabs.iter().any(|t| t.id == *tab))
                }
                _ => false,
            };
            if removed {
                resolved.push(op.clone());
                messages.push(format!("{}：已采纳对象被移除", op.kind.summary()));
                continue;
            }
            if let Some(reason) = verify_op(terminals, &workspace, &op.kind).await? {
                resolved.push(op.clone());
                messages.push(reason);
                continue;
            }
            match sync::apply_op(&mut value, &op.kind) {
                ApplyResult::Applied => {
                    changed = true;
                    resolved.push(op.clone());
                }
                ApplyResult::Satisfied => resolved.push(op.clone()),
                ApplyResult::Conflict(reason) | ApplyResult::Unmappable(reason) => {
                    resolved.push(op.clone());
                    messages.push(format!("{}：{reason}", op.kind.summary()));
                }
            }
        }
        if !changed || value == doc.value {
            return Ok(DocBatch {
                version: Some(doc.version),
                resolved,
                messages,
                wrote: false,
                wait_capacity: false,
            });
        }
        sync::validate_doc(&value)?;
        let bytes = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
        if bytes.len() > DOC_LIMIT {
            return Ok(DocBatch {
                resolved: Vec::new(),
                messages: Vec::new(),
                wrote: false,
                wait_capacity: true,
                version: None,
            });
        }
        match timeout(docs.write(state::APP_DOC, value, doc.version)).await {
            Ok(Ok(written)) => {
                return Ok(DocBatch {
                    version: Some(written.version),
                    resolved,
                    messages,
                    wrote: true,
                    wait_capacity: false,
                });
            }
            Ok(Err(error)) if error.is_kind(error_kind::CONFLICT) => continue,
            Ok(Err(error)) => return Err(format!("写入 herdr-app 文档失败：{error}")),
            Err(()) => return Err("写入 herdr-app 文档超时".to_string()),
        }
    }
    Err("herdr-app 文档冲突重试超限，待同步操作保留".to_string())
}

fn recoverable(record: &hc_proto::terminal::Terminal) -> bool {
    record.keep
        && matches!(
            record.reason.as_deref(),
            Some("lost" | "holder_lost" | "stopped_by_restart" | "spawn_pending")
        )
}

async fn verify_op(
    terminals: &Terminals<'_>,
    workspace: &crate::workspace::model::Workspace,
    kind: &SharedOpKind,
) -> Result<Option<String>, String> {
    let mut targets = Vec::new();
    match kind {
        SharedOpKind::CreateSpace { terminal, .. } | SharedOpKind::CreateTab { terminal, .. } => {
            targets.push(terminal)
        }
        SharedOpKind::Split {
            target_terminal,
            terminal,
            ..
        } => targets.extend([target_terminal, terminal]),
        SharedOpKind::Swap {
            terminal_a,
            terminal_b,
            ..
        } => targets.extend([terminal_a, terminal_b]),
        SharedOpKind::Resize { a, b, .. } => targets.extend(a.iter().chain(b)),
        SharedOpKind::Close { members } => {
            for member in members {
                let addr = &member.terminal;
                match timeout(terminals.get(addr)).await {
                    Ok(Err(e)) if e.is_not_found() => (),
                    Ok(Ok(t))
                        if t.address == *addr
                            && t.state == "finished"
                            && !recoverable(&t)
                            && member
                                .created_ms
                                .or_else(|| workspace.shared_created.get(addr).copied())
                                .is_none_or(|id| t.created_ms == id) =>
                    {
                        ()
                    }
                    Ok(Ok(_)) => return Ok(Some(format!("{addr} 身份或状态已变化，保留共享引用"))),
                    _ => return Err(format!("{addr} 关闭结果待核实")),
                }
            }
        }
        _ => (),
    }
    for addr in targets {
        match timeout(terminals.get(addr)).await {
            Ok(Ok(t))
                if t.address == *addr
                    && workspace.shared_created.get(addr) == Some(&t.created_ms)
                    && t.state == "live" =>
            {
                ()
            }
            Ok(Ok(t)) if recoverable(&t) => return Err(format!("{addr} 等待恢复")),
            Ok(Ok(_)) => return Ok(Some(format!("{addr} 身份或状态已变化"))),
            Ok(Err(e)) if e.is_not_found() => return Ok(Some(format!("{addr} 已移除"))),
            _ => return Err(format!("{addr} 身份待核实")),
        }
    }
    Ok(None)
}

async fn confirm_ops(
    docs: &Documents<'_>,
    resolved: &[SharedOp],
    version: Option<u64>,
) -> Result<(), String> {
    for _ in 0..MAX_ATTEMPTS {
        let doc = match timeout(docs.read(state::DOC)).await {
            Ok(Ok(doc)) => doc,
            Ok(Err(error)) => return Err(format!("确认同步结果时读取本地结构失败：{error}")),
            Err(()) => return Err("确认同步结果时读取本地结构超时".to_string()),
        };
        let Some(mut workspace) = state::workspace_from_doc(&doc)
            .map_err(|error| format!("本地结构无法解析：{error}"))?
        else {
            return Ok(());
        };
        let before = workspace.pending_shared.clone();
        workspace.remove_resolved_ops(resolved);
        if workspace.pending_shared == before {
            return Ok(());
        }
        workspace.shared_version = workspace.shared_version.max(version);
        let value = serde_json::to_value(&workspace).map_err(|error| error.to_string())?;
        match timeout(docs.write(state::DOC, value, doc.version)).await {
            Ok(Ok(_)) => return Ok(()),
            Ok(Err(error)) if error.is_kind(error_kind::CONFLICT) => continue,
            Ok(Err(error)) => return Err(format!("确认同步结果写入失败：{error}")),
            Err(()) => return Err("确认同步结果写入超时".to_string()),
        }
    }
    Err("确认同步结果冲突重试超限，待同步操作保留".to_string())
}

async fn timeout<F, T>(future: F) -> Result<T, ()>
where
    F: std::future::Future<Output = T>,
{
    tokio::time::timeout(RPC_TIMEOUT, future)
        .await
        .map_err(|_| ())
}
