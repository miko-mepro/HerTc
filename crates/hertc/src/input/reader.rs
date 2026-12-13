// 改编自 hc-tui 的 reader.rs（Apache-2.0）。
//! 宿主 stdin 的读取者。交接给编辑器前等待 worker 确认释放读取权。

mod control;
#[cfg(windows)]
mod windows;
mod worker;

#[cfg(unix)]
use std::fs::File;
use std::io;
#[cfg(unix)]
use std::os::fd::AsFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::thread::{Builder, JoinHandle};

#[cfg(unix)]
use signal_hook::consts::SIGWINCH;
#[cfg(unix)]
use signal_hook::iterator::Signals;
use tokio::sync::mpsc;

pub use super::raw_events::Decoded as Event;
pub use super::terminal_key::TerminalKey;
use control::Control;

const INPUT_CAPACITY: usize = 256;

pub struct Reader {
    events: mpsc::Receiver<Event>,
    control: Arc<Control>,
    input: Option<JoinHandle<()>>,
    signals: Option<JoinHandle<()>>,
}

impl Reader {
    pub fn spawn(mouse_capture: bool) -> io::Result<Self> {
        #[cfg(windows)]
        let input = windows::Console::open()?;
        #[cfg(unix)]
        let input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let (tx, events) = mpsc::channel(INPUT_CAPACITY);
        #[cfg(unix)]
        let (wake_read, wake_write) = UnixStream::pair()?;
        #[cfg(unix)]
        wake_read.set_nonblocking(true)?;
        #[cfg(unix)]
        wake_write.set_nonblocking(true)?;
        #[cfg(unix)]
        let mut signals = Signals::new([SIGWINCH])?;
        let mut reader = Self {
            events,
            control: Arc::new(Control::new(
                #[cfg(unix)]
                wake_write,
                #[cfg(unix)]
                signals.handle(),
                mouse_capture,
            )),
            input: None,
            signals: None,
        };

        let control = reader.control.clone();
        let runtime = tokio::runtime::Handle::current();
        reader.input = Some(Builder::new().name("hertc-input".into()).spawn(move || {
            if let Err(error) = worker::run(
                input,
                #[cfg(unix)]
                wake_read,
                &control,
                &tx,
                &runtime,
            ) {
                control.fail(error);
            }
            control.stop();
        })?);

        #[cfg(unix)]
        let control = reader.control.clone();
        #[cfg(unix)]
        {
            reader.signals = Some(Builder::new().name("hertc-sigwinch".into()).spawn(
                move || {
                    for _ in signals.forever() {
                        control.resize();
                    }
                },
            )?);
        }
        Ok(reader)
    }

    pub async fn recv(&mut self) -> Option<Event> {
        self.events.recv().await
    }

    /// 在写出探测序列前打开对应的答复窗口。
    pub fn expect_theme_replies(&self, cell_size: bool) {
        self.control.expect_theme_replies(cell_size);
    }

    pub fn expect_appearance_reply(&self) {
        self.control.expect_appearance_reply();
    }

    pub fn expect_cell_size_reply(&self) {
        self.control.expect_cell_size_reply();
    }

    pub fn expect_color_replies(&self) {
        self.control.expect_color_replies();
    }

    pub fn set_mouse_capture(&self, enabled: bool) {
        self.control.set_mouse_capture(enabled);
    }

    pub fn pause(&self) -> io::Result<Paused<'_>> {
        self.control.pause()?;
        Ok(Paused(&self.control))
    }

    pub fn take_failure(&self) -> Option<io::Error> {
        self.control.take_failure()
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.control.stop();
        for task in [&mut self.input, &mut self.signals] {
            if let Some(task) = task.take() {
                let _ = task.join();
            }
        }
    }
}

/// 借用期间保留已读取的输入。释放后按原顺序继续派发。
pub struct Paused<'a>(&'a Control);

impl Drop for Paused<'_> {
    fn drop(&mut self) {
        self.0.resume();
    }
}
