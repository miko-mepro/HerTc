//! Windows Terminal sends VT input as UTF-16 console records. Keep the same
//! byte framer as Unix so replies, mouse sequences and paste share one parser.
use super::control::Control;
use std::io::{self, Read};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::*,
    System::{Console::*, Threading::WaitForSingleObject},
};

pub(super) struct Console {
    input: OwnedHandle,
    mode: u32,
    bytes: Vec<u8>,
    high: Option<u16>,
}

impl Console {
    pub(super) fn open() -> io::Result<Self> {
        use std::os::windows::io::AsHandle;
        let input = io::stdin().as_handle().try_clone_to_owned()?;
        let mut mode = 0;
        // SAFETY: input owns the console handle and mode is writable.
        if unsafe { GetConsoleMode(input.as_raw_handle(), &mut mode) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let console = Self {
            input,
            mode,
            bytes: Vec::new(),
            high: None,
        };
        console.enable()?;
        Ok(console)
    }

    fn enable(&self) -> io::Result<()> {
        let flags = (self.mode
            | ENABLE_VIRTUAL_TERMINAL_INPUT
            | ENABLE_WINDOW_INPUT
            | ENABLE_EXTENDED_FLAGS)
            & !(ENABLE_QUICK_EDIT_MODE | ENABLE_MOUSE_INPUT);
        // SAFETY: the handle stays open while the console is borrowed.
        if unsafe { SetConsoleMode(self.input.as_raw_handle(), flags) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn wait(&mut self, timeout: i32, control: &Control) -> io::Result<Option<i32>> {
        if !self.bytes.is_empty() {
            return Ok(Some(1));
        }
        // Bound the wait so pause/stop and query changes interrupt an idle console.
        let ms = (timeout as u32).min(16);
        let handle = self.input.as_raw_handle();
        // SAFETY: the handle remains valid for the wait and following read.
        match unsafe { WaitForSingleObject(handle, ms) } {
            WAIT_TIMEOUT => return Ok((timeout >= 0 && timeout <= 16).then_some(0)),
            WAIT_OBJECT_0 => (),
            _ => return Err(io::Error::last_os_error()),
        }
        let mut record = INPUT_RECORD::default();
        let mut n = 0;
        // SAFETY: one writable record, and the reader owns stdin until paused.
        if unsafe { ReadConsoleInputW(handle, &mut record, 1, &mut n) } == 0 {
            return Err(io::Error::last_os_error());
        }
        match record.EventType as u32 {
            WINDOW_BUFFER_SIZE_EVENT => control.resize(),
            KEY_EVENT => {
                // SAFETY: EventType identifies the active union member.
                let key = unsafe { record.Event.KeyEvent };
                let unit = unsafe { key.uChar.UnicodeChar };
                if key.bKeyDown == 0
                    || (unit == 0 && key.wVirtualKeyCode != 0x20 && key.wVirtualKeyCode != 0x32)
                {
                    return Ok(None);
                }
                for _ in 0..key.wRepeatCount.max(1) {
                    if (0xd800..=0xdbff).contains(&unit) {
                        self.high = Some(unit);
                        continue;
                    }
                    for c in char::decode_utf16(self.high.take().into_iter().chain([unit])) {
                        self.bytes.extend_from_slice(
                            c.unwrap_or(char::REPLACEMENT_CHARACTER)
                                .encode_utf8(&mut [0; 4])
                                .as_bytes(),
                        );
                    }
                }
            }
            _ => (),
        }
        Ok((!self.bytes.is_empty()).then_some(1))
    }
}

impl Read for Console {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.bytes.len());
        buf[..n].copy_from_slice(&self.bytes[..n]);
        self.bytes.drain(..n);
        Ok(n)
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: input is closed only after drop returns.
        unsafe {
            SetConsoleMode(self.input.as_raw_handle(), self.mode);
        }
    }
}
