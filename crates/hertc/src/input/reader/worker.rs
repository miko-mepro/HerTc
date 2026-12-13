// 改编自 hc-tui 的 reader/worker.rs 与 herdr 的 raw_input.rs（Apache-2.0）。
//! 按 poll 就绪读取 stdin。消费者接收当前批次后再继续读。

#[cfg(windows)]
use super::windows::Console as File;
use std::collections::VecDeque;
#[cfg(unix)]
use std::fs::File;
use std::io::{self, Read};
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use tokio::runtime::Handle;
use tokio::sync::mpsc;

use super::Event;
use super::control::{APPEARANCE, CELL_SIZE, COLORS, Control, Delivery};
use crate::host::HostReply;
use crate::input::raw_events::events_from_framed_chunks;
use crate::input::raw_input::RawInputByteFramer;

pub(super) fn run(
    mut input: File,
    #[cfg(unix)] mut wake: UnixStream,
    control: &Control,
    events: &mpsc::Sender<Event>,
    runtime: &Handle,
) -> io::Result<()> {
    let mut framer = RawInputByteFramer::for_host_input();
    let mut probed_flags = None;
    let mut primary_attributes = false;
    let mut pending = VecDeque::new();
    let mut resize = false;
    let mut deadline = None;
    let mut chunk = [0u8; 8192];
    let mut eof = false;
    while control.wait_until_resumed() {
        let flags = control.take_queries();
        if flags & COLORS != 0 {
            framer.host_color_query_sent();
        }
        if flags & APPEARANCE != 0 {
            framer.host_appearance_query_sent();
        }
        if flags & CELL_SIZE != 0 {
            framer.host_cell_size_query_sent();
        }
        resize |= control.take_resize();

        if resize {
            match control.send(runtime, events, Event::Resize) {
                Delivery::Sent => resize = false,
                Delivery::Closed => return Ok(()),
                Delivery::Interrupted(_) => continue,
            }
        }
        if let Some(event) = pending.pop_front() {
            match control.send(runtime, events, event) {
                Delivery::Sent => {}
                Delivery::Closed => return Ok(()),
                Delivery::Interrupted(event) => pending.push_front(event),
            }
            continue;
        }

        if eof {
            break;
        }
        let timeout = deadline.map_or(-1, |at: Instant| {
            let remaining = at.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                0
            } else {
                remaining.as_millis().max(1) as i32
            }
        });
        #[cfg(unix)]
        let ready = {
            let mut fds = [
                libc::pollfd {
                    fd: input.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: wake.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: 两个 fd 在调用期间保持有效，poll 只写对应的 revents。
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if fds[1].revents != 0 {
                let _ = wake.read(&mut chunk);
                // 查询与交接先于同一轮就绪的 stdin。
                continue;
            }
            ready
        };
        #[cfg(windows)]
        let ready = match input.wait(timeout, control)? {
            Some(ready) => ready,
            None => continue,
        };
        if ready == 0 {
            pending.extend(events_from_framed_chunks(framer.flush_timeout()));
            deadline = framer.needs_timeout().then(|| {
                Instant::now() + Duration::from_millis(framer.held_input_flush_timeout_ms() as u64)
            });
        } else {
            match input.read(&mut chunk) {
                Ok(0) => {
                    pending.extend(events_from_framed_chunks(framer.finish()));
                    eof = true;
                }
                Ok(count) => {
                    let chunks = framer.push(&chunk[..count]);
                    if let Some(reason) = framer.take_rejection() {
                        pending.push_back(Event::InputRejected(reason));
                    }
                    let decoded = events_from_framed_chunks(chunks);
                    for event in &decoded {
                        match event {
                            Event::Reply(HostReply::KeyboardFlags(flags))
                                if !primary_attributes =>
                            {
                                probed_flags = Some(*flags);
                            }
                            Event::Reply(HostReply::PrimaryDeviceAttributes) => {
                                primary_attributes = true;
                            }
                            _ => {}
                        }
                    }
                    framer.set_host_escape_disambiguation_active(
                        primary_attributes && probed_flags.is_some_and(|flags| flags & 1 != 0),
                    );
                    pending.extend(decoded);
                    deadline = framer.needs_timeout().then(|| {
                        Instant::now()
                            + Duration::from_millis(
                                framer.idle_flush_timeout_ms(control.mouse_capture()) as u64,
                            )
                    });
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}
