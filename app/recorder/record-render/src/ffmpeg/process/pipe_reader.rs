//! Bounded readers for the recording video tool's output pipes.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};

pub(in crate::ffmpeg) const OUTPUT_CAP_BYTES: usize = 512 * 1024;
pub(in crate::ffmpeg) const STDERR_TAIL_BYTES: usize = 8 * 1024;

pub(in crate::ffmpeg) struct Reader {
    pub(super) done: Receiver<io::Result<Vec<u8>>>,
    pub(super) handle: Option<JoinHandle<()>>,
}

pub(in crate::ffmpeg) fn read_capped<R: Read + Send + 'static>(mut input: R) -> Reader {
    let (tx, done) = mpsc::sync_channel(1);
    let handle = thread::spawn(move || {
        let mut kept = Vec::with_capacity(OUTPUT_CAP_BYTES);
        let mut buffer = [0_u8; 8192];
        let result = loop {
            match input.read(&mut buffer) {
                Ok(0) => break Ok(kept),
                Ok(count) => {
                    let room = OUTPUT_CAP_BYTES.saturating_sub(kept.len());
                    kept.extend_from_slice(&buffer[..count.min(room)]);
                }
                Err(error) => break Err(error),
            }
        };
        let _ = tx.send(result);
    });
    Reader {
        done,
        handle: Some(handle),
    }
}

/// Drain stderr even after the retention limit, keeping the final diagnostics.
pub(in crate::ffmpeg) fn read_stderr_tail(mut input: impl Read + Send + 'static) -> Reader {
    let (tx, done) = mpsc::sync_channel(1);
    let handle = thread::spawn(move || {
        let mut tail = VecDeque::with_capacity(STDERR_TAIL_BYTES);
        let mut buffer = [0_u8; STDERR_TAIL_BYTES];
        let result = loop {
            match input.read(&mut buffer) {
                Ok(0) => break Ok(Vec::from(tail)),
                Ok(count) => {
                    let overflow = (tail.len() + count).saturating_sub(STDERR_TAIL_BYTES);
                    tail.drain(..overflow);
                    tail.extend(&buffer[..count]);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => break Err(error),
            }
        };
        let _ = tx.send(result);
    });
    Reader {
        done,
        handle: Some(handle),
    }
}
