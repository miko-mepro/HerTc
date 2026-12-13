// 改编自 hc-tui 的 app/image_paste.rs 与 operations/rpc_actions.rs（Apache-2.0）。
//! 将图片读取、上传与结果输入绑定到发起时的终端。

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossterm::event::KeyEventKind;
use hc_proto::endpoint::Endpoint;
use hc_proto::hello::feature::PUT_CHUNKS;
use hc_vt::Key;
use hertc::clipboard::{
    self,
    image::{Image, ReadError, Source},
};
use hertc::endpoint::{ClientEndpointId, EndpointState};
use hertc::input::keys::KeyMap;
use hertc::input::reader::Event as InputEvent;
use hertc_engine::{session::Connection, terminal::Terminals};
use serde_json::json;
use tokio::task::{JoinError, JoinHandle, JoinSet};

use super::{AttachTarget, Attachments, PaneAttachment, TerminalRecord, View, send_paste};

pub(super) type ImageRead = Result<Option<Image>, ReadError>;
pub(super) type ImagePut = (Arc<Target>, Result<Uploaded, String>);

pub(super) struct ImagePaste {
    target: Option<Arc<Target>>,
    pub(super) read: Option<PendingRead>,
    pub(super) replay: Option<InputEvent>,
    pub(super) uploads: JoinSet<ImagePut>,
    consumed_key: Option<Key>,
    over_ssh: bool,
}

pub(super) struct PendingRead {
    target: Arc<Target>,
    trigger: InputEvent,
    pub(super) task: JoinHandle<ImageRead>,
}

pub(super) struct Target {
    endpoint: ClientEndpointId,
    generation: u64,
    connection: Connection,
    attach: Arc<AttachTarget>,
    machine_id: Option<String>,
    chunked: bool,
    focused: AtomicBool,
}

pub(super) struct Uploaded {
    path: String,
    target_error: Option<String>,
}

impl ImagePaste {
    pub(super) fn new() -> Self {
        let env = clipboard::env_from_process();
        Self {
            target: None,
            read: None,
            replay: None,
            uploads: JoinSet::new(),
            consumed_key: None,
            over_ssh: env.ssh_connection || env.ssh_tty,
        }
    }

    pub(super) fn update_target(
        &mut self,
        endpoint: Option<&EndpointState>,
        attach: Option<&PaneAttachment>,
        records: &BTreeMap<String, TerminalRecord>,
    ) {
        let target = (|| {
            let endpoint = endpoint?;
            let connection = endpoint
                .connection()
                .filter(|conn| !conn.client().is_closed())?;
            let attach = attach?;
            let terminal = attach.target.terminal.as_str();
            let directly_remote =
                self.over_ssh || matches!(connection.endpoint(), Endpoint::Remote(_));
            let namespaced = terminal.contains('/');
            if !directly_remote && !namespaced {
                return None;
            }
            // 生命周期身份以 terminal record 为准：attach 早于 record 建立时
            // `created_ms` 还未知，按收敛规则不判为换代（见
            // `AttachTarget::lifetime_matches`）；record 不存在时只有 popup 放行。
            if !attach.ready
                || attach.command.is_closed()
                || !records.get(terminal).map_or(attach.target.popup, |record| {
                    record.state == "live"
                        && attach.target.lifetime_matches(Some(record.created_ms))
                })
            {
                return None;
            }
            let machine_id = endpoint
                .machines_current()
                .then(|| endpoint.machine_for_terminal(terminal))
                .flatten()
                .filter(|machine| machine.state == "connected")
                .map(|machine| machine.id.as_str());
            let chunked = directly_remote
                && !namespaced
                && connection.supports_feature(PUT_CHUNKS)
                && [
                    "terminal.put_begin",
                    "terminal.put_chunk",
                    "terminal.put_finish",
                    "terminal.put_abort",
                ]
                .into_iter()
                .all(|method| connection.client().explain_unavailable(method).is_none());
            Some((endpoint, connection, &attach.target, machine_id, chunked))
        })();
        if let Some((endpoint, _, attach, machine_id, _)) = target
            && self.target.as_ref().is_some_and(|current| {
                current.endpoint == endpoint.id
                    && current.generation == endpoint.generation()
                    && Arc::ptr_eq(&current.attach, attach)
                    && current.machine_id.as_deref() == machine_id
            })
        {
            return;
        }
        if let Some(old) = self.target.take() {
            old.focused.store(false, Ordering::Release);
        }
        self.target = target.map(|(endpoint, connection, attach, machine_id, chunked)| {
            Arc::new(Target {
                endpoint: endpoint.id.clone(),
                generation: endpoint.generation(),
                connection: connection.clone(),
                attach: attach.clone(),
                machine_id: machine_id.map(str::to_owned),
                chunked,
                focused: AtomicBool::new(true),
            })
        });
    }

    pub(super) fn consume_release(&mut self, event: &InputEvent) -> bool {
        let InputEvent::Key(key) = event else {
            return false;
        };
        if self.consumed_key != Some(key.input.key) {
            return false;
        }
        match key.key_event().kind {
            KeyEventKind::Repeat => true,
            kind => {
                self.consumed_key = None;
                kind == KeyEventKind::Release
            }
        }
    }

    pub(super) fn read_source(&self, event: &InputEvent, keys: &KeyMap) -> Option<Source> {
        self.target.as_ref()?;
        match event {
            InputEvent::Key(key) => {
                let key = key.key_event();
                (key.kind == KeyEventKind::Press && keys.remote_image_paste()?.matches(key))
                    .then_some(Source::Clipboard)
            }
            InputEvent::Paste(text) => Source::from_paste(text),
            _ => None,
        }
    }

    pub(super) fn start_read(&mut self, trigger: InputEvent, source: Source) {
        let Some(target) = self.target.clone() else {
            return;
        };
        let task = tokio::spawn(async move {
            tokio::time::timeout(Duration::from_secs(6), source.read())
                .await
                .map_err(|_| ReadError::Unavailable("读取图片超时".into()))?
        });
        self.read = Some(PendingRead {
            target,
            trigger,
            task,
        });
    }

    pub(super) fn finish_read(&mut self, result: Result<ImageRead, JoinError>) -> Option<String> {
        let PendingRead {
            target, trigger, ..
        } = self.read.take()?;
        if !target.focused.load(Ordering::Acquire) {
            self.mark_consumed(&trigger);
            return Some("粘贴图片失败：原输入目标已变化".into());
        }
        match result {
            Ok(Ok(Some(image))) => {
                self.mark_consumed(&trigger);
                self.uploads.spawn(async move {
                    let result = upload(&target, image).await;
                    (target, result)
                });
                None
            }
            Ok(Err(ReadError::TooLarge)) => {
                self.mark_consumed(&trigger);
                Some("粘贴图片失败：图片超过 8 MiB".into())
            }
            result => {
                self.replay = Some(trigger);
                let reason = match result {
                    Ok(Ok(None)) => "没有可读取的图片".into(),
                    Ok(Err(ReadError::Unavailable(reason))) => reason,
                    Err(error) => error.to_string(),
                    _ => unreachable!("图片及大小上限已处理"),
                };
                Some(format!("粘贴图片失败：{reason}"))
            }
        }
    }

    pub(super) fn finish_upload(
        &self,
        result: Result<ImagePut, JoinError>,
        view: &mut View,
        attachments: &Attachments,
    ) -> Option<String> {
        match result {
            Ok((_, Err(reason))) => Some(format!("粘贴图片失败：{reason}")),
            Err(error) => Some(format!("粘贴图片失败：{error}")),
            Ok((target, Ok(uploaded))) => {
                let Uploaded { path, target_error } = uploaded;
                let valid = self
                    .target
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &target));
                if valid
                    && target_error.is_none()
                    && send_paste(
                        view,
                        attachments,
                        &target.attach.pane,
                        &target.attach.terminal,
                        path.as_bytes(),
                    )
                {
                    return None;
                }
                let reason = target_error
                    .as_deref()
                    .unwrap_or("原输入目标已变化或无法接收输入");
                Some(format!("图片已上传至 {path}，粘贴失败：{reason}"))
            }
        }
    }

    fn mark_consumed(&mut self, trigger: &InputEvent) {
        if let InputEvent::Key(key) = trigger {
            self.consumed_key = Some(key.input.key);
        }
    }
}

async fn verify_terminal(target: &Target) -> Result<(), String> {
    let terminals = Terminals::new(target.connection.client());
    let address = target.attach.terminal.as_str();
    if let Some((name, _)) = address.split_once('/') {
        let id = target
            .machine_id
            .as_deref()
            .ok_or_else(|| format!("缺少原 machine {name} 的连接身份"))?;
        let machines = terminals
            .machines()
            .await
            .map_err(|error| error.to_string())?;
        if !machines
            .iter()
            .any(|machine| machine.name == name && machine.id == id && machine.state == "connected")
        {
            return Err(format!("原 machine {name} 的连接身份已变化"));
        }
    }
    let terminal = terminals
        .get(address)
        .await
        .map_err(|error| error.to_string())?;
    if terminal.address != address
        || terminal.state != "live"
        || !target.attach.lifetime_matches(Some(terminal.created_ms))
    {
        return Err(format!("原终端 {address} 的创建身份已变化"));
    }
    Ok(())
}

async fn upload(target: &Target, image: Image) -> Result<Uploaded, String> {
    verify_terminal(target).await?;
    if !target.focused.load(Ordering::Acquire) {
        return Err("原输入目标已变化".into());
    }
    let transfer = transfer_id();
    let name = format!("clipboard-{transfer}.{}", image.extension);
    let client = target.connection.client();
    let terminal = &target.attach.terminal;
    let result = if target.chunked {
        put_chunks(client, terminal, &name, &transfer, &image.bytes).await?
    } else {
        client.call("terminal.put", Some(json!({"terminal": terminal, "name": name, "data": STANDARD.encode(&image.bytes)})))
            .await.map_err(|error| error.to_string())?
    };
    let path = result["path"]
        .as_str()
        .filter(|path| Path::new(path).is_absolute() && !path.chars().any(char::is_control))
        .ok_or("上传响应缺少可粘贴的绝对路径，图片可能已写入")?
        .to_owned();
    let target_error = if target.focused.load(Ordering::Acquire) {
        verify_terminal(target).await.err()
    } else {
        None
    };
    Ok(Uploaded { path, target_error })
}

async fn put_chunks(
    client: &hc_proto::client::Client,
    terminal: &str,
    name: &str,
    transfer: &str,
    bytes: &[u8],
) -> Result<serde_json::Value, String> {
    const CHUNK_BYTES: usize = 64 * 1024;
    client.call("terminal.put_begin", Some(json!({"terminal": terminal, "name": name, "transfer": transfer, "bytes": bytes.len()})))
        .await.map_err(|error| error.to_string())?;
    for (index, chunk) in bytes.chunks(CHUNK_BYTES).enumerate() {
        let offset = index * CHUNK_BYTES;
        let response = client
            .call(
                "terminal.put_chunk",
                Some(
                    json!({"transfer": transfer, "offset": offset, "data": STANDARD.encode(chunk)}),
                ),
            )
            .await;
        let error = match response {
            Ok(value) if value["bytes"].as_u64() == Some((offset + chunk.len()) as u64) => continue,
            Ok(_) => "core 确认的分片字节数不匹配".into(),
            Err(error) => error.to_string(),
        };
        let abort = client
            .call("terminal.put_abort", Some(json!({"transfer": transfer})))
            .await;
        return Err(match abort {
            Ok(_) => error,
            Err(abort) => format!("{error}，清理上传失败：{abort}"),
        });
    }
    client
        .call("terminal.put_finish", Some(json!({"transfer": transfer})))
        .await
        .map_err(|error| format!("{error}，图片可能已写入"))
}

fn transfer_id() -> String {
    use std::io::Read;

    let mut bytes = [0u8; 16];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok()
    {
        return format!("{:032x}", u128::from_be_bytes(bytes));
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{:08x}{:016x}{:08x}",
        std::process::id(),
        nanos as u64,
        NEXT.fetch_add(1, Ordering::Relaxed) as u32
    )
}
