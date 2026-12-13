//! attach 流：首帧重绘、增量输出与信用确认。

use hc_proto::client::{Attach, AttachError, CloseReason, Ended, Output};
use hc_proto::endpoint::Endpoint;
use hc_proto::terminal::{AttachParams, Terminal};

/// attach 流上的一次事件。
#[derive(Debug)]
pub enum StreamEvent {
    /// attach 后的首帧：完整重绘字节。
    Repaint(Vec<u8>),
    /// 之后的增量字节。
    Output(Vec<u8>),
    /// core 通知观察者网格已变。
    Resize { cols: u16, rows: u16 },
    /// 流结束。
    Closed(CloseReason),
    /// 未知控制帧，原样保留。
    Control { channel: u32, kind: u8, payload: Vec<u8> },
}

pub struct Attached {
    attach: Attach,
    painted: bool,
}

impl Attached {
    /// 打开一条独占连接并完成 `terminal.attach`。
    pub async fn open(endpoint: &Endpoint, params: AttachParams) -> Result<Attached, AttachError> {
        let attach = Attach::connect(endpoint, None, &params).await?;
        Ok(Attached {
            attach,
            painted: false,
        })
    }

    /// 附着终端的记录。
    pub fn terminal(&self) -> &Terminal {
        self.attach.terminal()
    }

    /// 协商得到的流通道。
    pub fn channel(&self) -> u32 {
        self.attach.channel()
    }

    /// core 确认在替换画面前通知观察者终端尺寸。
    pub fn resize_notifications(&self) -> bool {
        self.attach.resize_notifications()
    }

    /// 下一事件；DATA 字节返回前已用 consume 向 core 确认信用。
    /// 流结束时返回 `Ok(None)`。
    pub async fn next(&mut self) -> Result<Option<StreamEvent>, AttachError> {
        let output = match self.attach.recv().await {
            Some(output) => output,
            None => return Ok(None),
        };
        match output {
            Output::Data(bytes) => {
                self.attach.consume(bytes.len())?;
                if self.painted {
                    Ok(Some(StreamEvent::Output(bytes)))
                } else {
                    self.painted = true;
                    Ok(Some(StreamEvent::Repaint(bytes)))
                }
            }
            Output::Resize { cols, rows } => Ok(Some(StreamEvent::Resize { cols, rows })),
            Output::Closed(reason) => Ok(Some(StreamEvent::Closed(reason))),
            Output::Control {
                channel,
                kind,
                payload,
            } => Ok(Some(StreamEvent::Control {
                channel,
                kind,
                payload,
            })),
            Output::Failed(reason) => Err(AttachError::Protocol(reason)),
        }
    }

    /// 发送人类输入字节。
    pub async fn send_input(&self, bytes: &[u8]) -> Result<(), AttachError> {
        self.attach.send_input(bytes).await
    }

    /// 按 attach 协商的能力发送宿主按键释放。
    pub async fn send_release(&self, bytes: &[u8]) -> Result<(), AttachError> {
        self.attach.send_release(bytes).await
    }

    /// 由 core 按终端的焦点上报模式处理宿主焦点变化。
    pub async fn focus(&self, focused: bool) -> Result<(), AttachError> {
        // FOCUS 走控制队列，先让此前排队的按下和释放写到同一条连接。
        self.attach.drain_data().await?;
        self.attach.focus(focused).await
    }

    /// 上报观察者的网格大小。
    pub async fn resize(&self, cols: u16, rows: u16) -> Result<(), AttachError> {
        self.attach.resize(cols, rows).await
    }

    /// 有序结束流并返回结束原因。
    pub async fn detach(self) -> Result<Ended, AttachError> {
        self.attach.detach().await
    }
}
