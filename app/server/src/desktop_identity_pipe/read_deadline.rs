//! Bound and validate the one-use desktop launch record.
use std::io::{self, Read};
use std::time::{Duration, Instant};

pub(super) fn read_payload<R: Read + ChannelHandle>(pipe: &mut R) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut bytes = [0_u8; 64];
    let mut filled = 0;
    while filled < bytes.len() {
        let count = read_ready(pipe, &mut bytes[filled..], deadline).ok()?;
        if count == 0 {
            return None;
        }
        filled += count;
    }
    // The launch record has one exact length. An open writer also fails at
    // the deadline; no prefix is trusted until the channel reaches EOF.
    if read_ready(pipe, &mut [0_u8; 1], deadline).ok()? != 0 {
        return None;
    }
    if !bytes.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    String::from_utf8(bytes.to_vec()).ok()
}

#[cfg(unix)]
pub(super) trait ChannelHandle: std::os::fd::AsRawFd {}
#[cfg(unix)]
impl<T: std::os::fd::AsRawFd> ChannelHandle for T {}
#[cfg(windows)]
pub(super) trait ChannelHandle: std::os::windows::io::AsRawHandle {}
#[cfg(windows)]
impl<T: std::os::windows::io::AsRawHandle> ChannelHandle for T {}

#[cfg(unix)]
fn read_ready<R: Read + ChannelHandle>(
    pipe: &mut R,
    bytes: &mut [u8],
    deadline: Instant,
) -> io::Result<usize> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let mut item = libc::pollfd {
            fd: pipe.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let timeout = remaining.as_millis().min(i32::MAX as u128).max(1) as i32;
        let result = unsafe { libc::poll(&mut item, 1, timeout) };
        if result > 0 {
            return pipe.read(bytes);
        }
        if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Err(io::Error::last_os_error());
        }
    }
}

#[cfg(windows)]
fn read_ready<R: Read + ChannelHandle>(
    pipe: &mut R,
    bytes: &mut [u8],
    deadline: Instant,
) -> io::Result<usize> {
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;
    loop {
        let mut available = 0;
        let result = unsafe {
            PeekNamedPipe(
                pipe.as_raw_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut available,
                std::ptr::null_mut(),
            )
        };
        if result == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(109) {
                return Ok(0); // ERROR_BROKEN_PIPE: writer closed.
            }
            return Err(error);
        }
        if available > 0 {
            let count = bytes.len().min(available as usize);
            return pipe.read(&mut bytes[..count]);
        }
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn exact_record_is_accepted_after_writer_closes() {
        let (mut reader, mut writer) = io::pipe().unwrap();
        writer.write_all(&[b'a'; 64]).unwrap();
        drop(writer);
        assert_eq!(read_payload(&mut reader), Some("a".repeat(64)));
    }

    #[test]
    fn extra_byte_refuses_the_whole_record() {
        let (mut reader, mut writer) = io::pipe().unwrap();
        writer.write_all(&[b'a'; 65]).unwrap();
        drop(writer);
        assert_eq!(read_payload(&mut reader), None);
    }

    #[test]
    fn short_record_is_refused() {
        let (mut reader, mut writer) = io::pipe().unwrap();
        writer.write_all(&[b'a'; 63]).unwrap();
        drop(writer);
        assert_eq!(read_payload(&mut reader), None);
    }

    #[test]
    fn idle_writer_cannot_stall_startup() {
        let (mut reader, _writer) = io::pipe().unwrap();
        let started = Instant::now();
        assert_eq!(read_payload(&mut reader), None);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn full_record_with_open_writer_is_refused_at_deadline() {
        let (mut reader, mut writer) = io::pipe().unwrap();
        writer.write_all(&[b'a'; 64]).unwrap();
        let started = Instant::now();
        assert_eq!(read_payload(&mut reader), None);
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
