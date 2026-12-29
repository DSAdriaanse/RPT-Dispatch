// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Open the RC-28 and exchange reports, taking sole use of it where the system
//! allows that.

pub use system::{open, Port};

/// An opened RC-28.
pub struct Opened {
    pub port: Port,
    /// No other program can use it while we do.
    pub sole: bool,
}

#[cfg(target_os = "linux")]
mod system {
    //! `hidraw` directly. Linux has no way to shut other readers out.

    use std::fs::{File, OpenOptions};
    use std::io::{self, Read, Write};
    use std::os::unix::fs::OpenOptionsExt;
    use std::time::Duration;

    use super::super::rc28::{PRODUCT, VENDOR};
    use super::Opened;

    const O_NONBLOCK: i32 = 0o4000;

    pub struct Port(File);

    /// `None` if no RC-28 is plugged in.
    pub fn open(_sole: bool) -> Option<io::Result<Opened>> {
        let wanted = format!(":{:08X}:{:08X}", VENDOR, PRODUCT);
        let found = std::fs::read_dir("/sys/class/hidraw").ok()?.flatten().find(|entry| {
            std::fs::read_to_string(entry.path().join("device/uevent"))
                .is_ok_and(|text| text.lines().any(|line| line.starts_with("HID_ID=") && line.ends_with(&wanted)))
        })?;
        let path = std::path::Path::new("/dev").join(found.file_name());
        let file = OpenOptions::new().read(true).write(true).custom_flags(O_NONBLOCK).open(path);
        Some(file.map(|file| Opened { port: Port(file), sole: false }))
    }

    impl Port {
        /// The next report, or 0 after `wait` with nothing.
        pub fn read(&mut self, buffer: &mut [u8], wait: Duration) -> io::Result<usize> {
            match self.0.read(buffer) {
                Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(wait);
                    Ok(0)
                }
                other => other,
            }
        }

        pub fn write(&mut self, report: &[u8]) -> io::Result<()> {
            self.0.write_all(report)
        }
    }
}

#[cfg(windows)]
mod system {
    //! `hidapi` finds the device; we open it ourselves so that we can refuse to
    //! share it, which needs overlapped reads.

    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile, FILE_FLAG_OVERLAPPED};
    use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

    use super::super::rc28::{PRODUCT, VENDOR};
    use super::Opened;

    /// A report and its number, as Windows hands it over.
    const REPORT: usize = 33;
    const SHARE_READ_WRITE: u32 = 3;

    /// One operation's state. Boxed, as Windows holds on to its address.
    struct Operation {
        overlapped: OVERLAPPED,
        buffer: [u8; REPORT],
    }

    impl Operation {
        fn new() -> io::Result<Box<Operation>> {
            // SAFETY: an OVERLAPPED of zeros is its empty state.
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            // SAFETY: a manual-reset event with no name or attributes.
            overlapped.hEvent = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if overlapped.hEvent.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Box::new(Operation { overlapped, buffer: [0; REPORT] }))
        }
    }

    impl Drop for Operation {
        fn drop(&mut self) {
            // SAFETY: we made the event and nothing is using it any more.
            unsafe { CloseHandle(self.overlapped.hEvent) };
        }
    }

    pub struct Port {
        file: File,
        reading: Box<Operation>,
        writing: Box<Operation>,
        pending: bool,
    }

    // SAFETY: the handles belong to this value alone and may move with it.
    unsafe impl Send for Port {}

    /// Treat an overlapped Windows call that is still under way as success.
    fn pending_or_done(ok: i32) -> io::Result<()> {
        let error = io::Error::last_os_error();
        if ok != 0 || error.raw_os_error() == Some(ERROR_IO_PENDING as i32) {
            Ok(())
        } else {
            Err(error)
        }
    }

    /// `None` if no RC-28 is plugged in.
    pub fn open(sole: bool) -> Option<io::Result<Opened>> {
        let api = hidapi::HidApi::new().ok()?;
        let found = api.device_list().find(|d| d.vendor_id() == VENDOR && d.product_id() == PRODUCT)?;
        let path = found.path().to_string_lossy().into_owned();
        let open = |share: u32| {
            OpenOptions::new().read(true).write(true).share_mode(share).custom_flags(FILE_FLAG_OVERLAPPED).open(&path)
        };
        // Refused if another program has it open: then share, and say so.
        let file = if sole { open(0).map(|f| (f, true)) } else { Err(io::ErrorKind::Other.into()) };
        let file = file.or_else(|_: io::Error| open(SHARE_READ_WRITE).map(|f| (f, false)));
        Some(file.and_then(|(file, sole)| {
            let port = Port { file, reading: Operation::new()?, writing: Operation::new()?, pending: false };
            Ok(Opened { port, sole })
        }))
    }

    impl Port {
        fn handle(&self) -> HANDLE {
            self.file.as_raw_handle() as HANDLE
        }

        /// The next report, or 0 after `wait` with nothing.
        pub fn read(&mut self, buffer: &mut [u8], wait: Duration) -> io::Result<usize> {
            let handle = self.handle();
            if !self.pending {
                // SAFETY: the buffer and OVERLAPPED are boxed and stay put until
                // the read completes or is cancelled in `drop`.
                let ok = unsafe {
                    ResetEvent(self.reading.overlapped.hEvent);
                    ReadFile(
                        handle,
                        self.reading.buffer.as_mut_ptr(),
                        REPORT as u32,
                        std::ptr::null_mut(),
                        &mut self.reading.overlapped,
                    )
                };
                pending_or_done(ok)?;
                self.pending = true;
            }
            // SAFETY: waits on our own event.
            match unsafe { WaitForSingleObject(self.reading.overlapped.hEvent, wait.as_millis() as u32) } {
                WAIT_TIMEOUT => return Ok(0),
                WAIT_OBJECT_0 => {}
                _ => return Err(io::Error::last_os_error()),
            }
            let mut count = 0;
            // SAFETY: the read above has signalled that it is complete.
            let ok = unsafe { GetOverlappedResult(handle, &self.reading.overlapped, &mut count, 0) };
            self.pending = false;
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            // Drop the leading report number, which the RC-28 does not use.
            let data = &self.reading.buffer[..(count as usize).min(REPORT)];
            let data = data.strip_prefix(&[0]).unwrap_or(data);
            let length = data.len().min(buffer.len());
            buffer[..length].copy_from_slice(&data[..length]);
            Ok(length)
        }

        pub fn write(&mut self, report: &[u8]) -> io::Result<()> {
            let handle = self.handle();
            let length = report.len().min(REPORT);
            self.writing.buffer[..length].copy_from_slice(&report[..length]);
            // SAFETY: as for reading; we wait for completion before returning.
            unsafe {
                ResetEvent(self.writing.overlapped.hEvent);
                let ok = WriteFile(
                    handle,
                    self.writing.buffer.as_ptr(),
                    length as u32,
                    std::ptr::null_mut(),
                    &mut self.writing.overlapped,
                );
                pending_or_done(ok)?;
                if WaitForSingleObject(self.writing.overlapped.hEvent, 200) != WAIT_OBJECT_0 {
                    CancelIoEx(handle, &self.writing.overlapped);
                }
                let mut count = 0;
                if GetOverlappedResult(handle, &self.writing.overlapped, &mut count, 1) == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        }
    }

    impl Drop for Port {
        fn drop(&mut self) {
            if self.pending {
                let mut count = 0;
                // SAFETY: cancel the read and wait, so Windows is done with our
                // buffer before it is freed.
                unsafe {
                    CancelIoEx(self.handle(), &self.reading.overlapped);
                    GetOverlappedResult(self.handle(), &self.reading.overlapped, &mut count, 1);
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::io;
    use std::time::Duration;

    use super::super::rc28::{PRODUCT, VENDOR};
    use super::Opened;

    pub struct Port(hidapi::HidDevice);

    /// `None` if no RC-28 is plugged in.
    pub fn open(sole: bool) -> Option<io::Result<Opened>> {
        let api = hidapi::HidApi::new().ok()?;
        api.device_list().find(|d| d.vendor_id() == VENDOR && d.product_id() == PRODUCT)?;
        api.set_open_exclusive(sole);
        let mut opened = api.open(VENDOR, PRODUCT).map(|d| (d, sole));
        if opened.is_err() && sole {
            api.set_open_exclusive(false);
            opened = api.open(VENDOR, PRODUCT).map(|d| (d, false));
        }
        Some(opened.map(|(d, sole)| Opened { port: Port(d), sole }).map_err(io::Error::other))
    }

    impl Port {
        /// The next report, or 0 after `wait` with nothing.
        pub fn read(&mut self, buffer: &mut [u8], wait: Duration) -> io::Result<usize> {
            self.0.read_timeout(buffer, wait.as_millis() as i32).map_err(io::Error::other)
        }

        pub fn write(&mut self, report: &[u8]) -> io::Result<()> {
            self.0.write(report).map(drop).map_err(io::Error::other)
        }
    }
}
