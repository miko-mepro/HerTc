// 改编自 hc-tui 的 reader/control.rs（Apache-2.0）。
//! 唤醒 poll 和等待 channel 容量的 worker，协调 stdin 交接。

use std::io;
#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
type Signals = signal_hook::iterator::Handle;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Condvar, Mutex};

use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc};

pub(super) const COLORS: u8 = 1;
pub(super) const APPEARANCE: u8 = 2;
pub(super) const CELL_SIZE: u8 = 4;

#[derive(Default)]
struct State {
    paused: bool,
    acknowledged: bool,
    stopped: bool,
    failure: Option<io::Error>,
}

pub(super) struct Control {
    state: Mutex<State>,
    pause_changed: Condvar,
    queries: AtomicU8,
    mouse_capture: AtomicBool,
    resize: AtomicBool,
    #[cfg(unix)]
    wake: UnixStream,
    #[cfg(unix)]
    signals: Signals,
    changed: Notify,
}

impl Control {
    pub(super) fn new(
        #[cfg(unix)] wake: UnixStream,
        #[cfg(unix)] signals: Signals,
        mouse_capture: bool,
    ) -> Self {
        Self {
            state: Mutex::new(State::default()),
            pause_changed: Condvar::new(),
            queries: AtomicU8::new(0),
            mouse_capture: AtomicBool::new(mouse_capture),
            resize: AtomicBool::new(false),
            #[cfg(unix)]
            wake,
            #[cfg(unix)]
            signals,
            changed: Notify::new(),
        }
    }

    fn wake(&self) {
        // socket 写满时已有唤醒字节，待处理状态由字段保存。
        #[cfg(unix)]
        let _ = (&self.wake).write(&[1]);
        self.changed.notify_one();
    }

    pub(super) fn stop(&self) {
        self.state.lock().unwrap().stopped = true;
        self.pause_changed.notify_all();
        #[cfg(unix)]
        self.signals.close();
        self.wake();
    }

    pub(super) fn pause(&self) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.paused {
            return Err(io::Error::other("stdin 已经交给编辑器"));
        }
        state.paused = true;
        self.wake();
        state = self
            .pause_changed
            .wait_while(state, |state| !state.acknowledged && !state.stopped)
            .unwrap();
        if state.stopped {
            return Err(io::Error::other("宿主终端读取已结束"));
        }
        Ok(())
    }

    pub(super) fn resume(&self) {
        let mut state = self.state.lock().unwrap();
        state.paused = false;
        state.acknowledged = false;
        self.pause_changed.notify_all();
    }

    pub(super) fn wait_until_resumed(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        while state.paused && !state.stopped {
            state.acknowledged = true;
            self.pause_changed.notify_all();
            state = self.pause_changed.wait(state).unwrap();
        }
        !state.stopped
    }

    pub(super) fn expect_theme_replies(&self, cell_size: bool) {
        let flags = COLORS | APPEARANCE | if cell_size { CELL_SIZE } else { 0 };
        self.queries.fetch_or(flags, Ordering::AcqRel);
        self.wake();
    }

    pub(super) fn expect_appearance_reply(&self) {
        self.queries.fetch_or(APPEARANCE, Ordering::AcqRel);
        self.wake();
    }

    pub(super) fn expect_cell_size_reply(&self) {
        self.queries.fetch_or(CELL_SIZE, Ordering::AcqRel);
        self.wake();
    }

    pub(super) fn expect_color_replies(&self) {
        self.queries.fetch_or(COLORS, Ordering::AcqRel);
        self.wake();
    }

    pub(super) fn set_mouse_capture(&self, enabled: bool) {
        self.mouse_capture.store(enabled, Ordering::Release);
        self.wake();
    }

    pub(super) fn mouse_capture(&self) -> bool {
        self.mouse_capture.load(Ordering::Acquire)
    }

    pub(super) fn take_queries(&self) -> u8 {
        self.queries.swap(0, Ordering::AcqRel)
    }

    pub(super) fn resize(&self) {
        self.resize.store(true, Ordering::Release);
        self.wake();
    }

    pub(super) fn take_resize(&self) -> bool {
        self.resize.swap(false, Ordering::AcqRel)
    }

    pub(super) fn fail(&self, error: io::Error) {
        self.state.lock().unwrap().failure = Some(error);
    }

    pub(super) fn take_failure(&self) -> Option<io::Error> {
        self.state.lock().unwrap().failure.take()
    }

    /// 控制消息中断容量等待时，把该事件留给 worker。
    pub(super) fn send<T>(
        &self,
        runtime: &Handle,
        sender: &mpsc::Sender<T>,
        value: T,
    ) -> Delivery<T> {
        match sender.try_send(value) {
            Ok(()) => Delivery::Sent,
            Err(mpsc::error::TrySendError::Closed(_)) => Delivery::Closed,
            Err(mpsc::error::TrySendError::Full(value)) => {
                let permit = runtime.block_on(async {
                    tokio::select! {
                        biased;
                        _ = self.changed.notified() => None,
                        permit = sender.reserve() => Some(permit),
                    }
                });
                match permit {
                    Some(Ok(permit)) => {
                        permit.send(value);
                        Delivery::Sent
                    }
                    Some(Err(_)) => Delivery::Closed,
                    None => Delivery::Interrupted(value),
                }
            }
        }
    }
}

pub(super) enum Delivery<T> {
    Sent,
    Closed,
    Interrupted(T),
}
