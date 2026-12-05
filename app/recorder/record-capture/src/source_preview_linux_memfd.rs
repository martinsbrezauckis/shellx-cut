//! Some portal producers deliver a valid MemFd without a mapped pointer.

use pipewire::spa::buffer::{Data, DataType};
use std::fs::File;
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;

// The preview format bounds both dimensions to 8192. Include up to four bytes
// per pixel, and reject oversized padding before allocating the read buffer.
const MAX_FRAME_BYTES: usize = 8192 * 8192 * 4;

pub(super) fn read_frame<'a>(
    data: &Data,
    (width, height): (u32, u32),
    bytes_per_pixel: usize,
    stride: usize,
    offset: usize,
    size: usize,
    scratch: &'a mut Vec<u8>,
) -> Option<&'a [u8]> {
    if data.type_() != DataType::MemFd {
        return None;
    }
    let raw = data.as_raw();
    let fd = i32::try_from(raw.fd).ok().filter(|fd| *fd >= 0)?;
    let row = (width as usize).checked_mul(bytes_per_pixel)?;
    let stride = if stride == 0 { row } else { stride };
    let bytes = (height as usize)
        .checked_sub(1)?
        .checked_mul(stride)?
        .checked_add(row)?;
    if row == 0
        || stride < row
        || bytes > size
        || bytes > MAX_FRAME_BYTES
        || offset.checked_add(size)? > raw.maxsize as usize
    {
        return None;
    }
    let start = u64::from(raw.mapoffset).checked_add(u64::try_from(offset).ok()?)?;

    // Copy only initialized pixels from the dequeued plane. A short read
    // refuses the frame, including when the file is truncated during capture.
    // SAFETY: PipeWire retains ownership of fd until this buffer is returned.
    let duplicate = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if duplicate < 0 {
        return None;
    }
    // SAFETY: fcntl returned a new descriptor owned by this callback.
    let file = unsafe { File::from_raw_fd(duplicate) };
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    scratch
        .try_reserve_exact(bytes.saturating_sub(scratch.len()))
        .ok()?;
    scratch.resize(bytes, 0);
    file.read_exact_at(scratch, start).ok()?;
    Some(scratch)
}
