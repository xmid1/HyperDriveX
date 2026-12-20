//! Cross-platform positional file I/O helpers.
//!
//! The block store uses positional reads and writes so that no shared file
//! cursor state can race between recovery, journal replay, and checkpointing.
//! Unix exposes `pread`/`pwrite` through `std::os::unix::fs::FileExt`, while
//! Windows exposes `seek_read`/`seek_write` through
//! `std::os::windows::fs::FileExt`. Both helpers below loop over short
//! transfers so callers always get exact-length reads and complete writes.
//!
//! Durability barriers go through [`sync_data`] and [`sync_all`] so unit tests
//! can inject ordered write/sync failures and torn writes on the test thread.

use std::fs::File;
use std::io;

#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::FileExt;

/// Reads exactly `buf.len()` bytes starting at `offset`.
pub fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !buf.is_empty() {
        let read = read_at(file, buf, offset)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "positional read reached end of file",
            ));
        }
        let (_, remaining) = buf.split_at_mut(read);
        buf = remaining;
        offset = offset
            .checked_add(u64::try_from(read).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "positional read overflow")
            })?)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "file offset overflow"))?;
    }
    Ok(())
}

/// Writes all of `buf` starting at `offset`.
pub fn write_all_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    #[cfg(test)]
    if let Some(action) = fault::check_write(offset) {
        return match action {
            fault::WriteFaultAction::Fail(kind) => {
                Err(io::Error::new(kind, "injected positional write failure"))
            }
            fault::WriteFaultAction::TornSuccess(prefix) => {
                let prefix = prefix.min(buf.len());
                write_raw_at(file, &buf[..prefix], offset)
            }
            fault::WriteFaultAction::TornError(prefix) => {
                let prefix = prefix.min(buf.len());
                write_raw_at(file, &buf[..prefix], offset)?;
                Err(io::Error::other("injected torn positional write failure"))
            }
        };
    }
    write_raw_at(file, buf, offset)
}

fn write_raw_at(file: &File, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
    while !buf.is_empty() {
        let written = write_at(file, buf, offset)?;
        if written == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "positional write made no progress",
            ));
        }
        buf = &buf[written..];
        offset = offset
            .checked_add(u64::try_from(written).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "positional write overflow")
            })?)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "file offset overflow"))?;
    }
    Ok(())
}

/// Flushes file data and metadata needed to retrieve that data, with a
/// test-only fault-injection hook.
pub(crate) fn sync_data(file: &File) -> io::Result<()> {
    #[cfg(test)]
    if fault::check_sync(fault::SyncKind::Data) {
        return Err(io::Error::other("injected sync_data failure"));
    }
    file.sync_data()
}

/// Flushes all file data and metadata, with a test-only fault-injection hook.
pub(crate) fn sync_all(file: &File) -> io::Result<()> {
    #[cfg(test)]
    if fault::check_sync(fault::SyncKind::All) {
        return Err(io::Error::other("injected sync_all failure"));
    }
    file.sync_all()
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    file.read_at(buf, offset)
}

#[cfg(windows)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    file.seek_read(buf, offset)
}

#[cfg(unix)]
fn write_at(file: &File, buf: &[u8], offset: u64) -> io::Result<usize> {
    file.write_at(buf, offset)
}

#[cfg(windows)]
fn write_at(file: &File, buf: &[u8], offset: u64) -> io::Result<usize> {
    file.seek_write(buf, offset)
}

#[cfg(not(any(unix, windows)))]
compile_error!("HyperDrive storage requires a Unix or Windows host");

#[cfg(test)]
pub(crate) mod fault {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::io;

    #[derive(Clone, Copy, Debug)]
    pub(crate) enum WriteFaultAction {
        Fail(io::ErrorKind),
        TornSuccess(usize),
        TornError(usize),
    }

    #[derive(Clone, Copy, Debug)]
    pub(crate) struct WriteFault {
        pub offset: Option<u64>,
        pub action: WriteFaultAction,
    }

    #[derive(Clone, Copy, Debug)]
    pub(crate) enum SyncKind {
        Data,
        All,
    }

    #[derive(Default)]
    struct FaultState {
        writes: VecDeque<WriteFault>,
        fail_sync_data_in: Option<usize>,
        fail_sync_all_in: Option<usize>,
    }

    thread_local! {
        static STATE: RefCell<FaultState> = RefCell::new(FaultState::default());
    }

    /// Per-test guard that clears thread-local fault configuration on drop.
    pub(crate) struct FaultScope;

    impl Drop for FaultScope {
        fn drop(&mut self) {
            clear();
        }
    }

    pub(crate) fn scope() -> FaultScope {
        clear();
        FaultScope
    }

    pub(crate) fn clear() {
        STATE.with(|state| *state.borrow_mut() = FaultState::default());
    }

    /// Queues one one-shot write fault. When multiple faults are queued, the
    /// first one matching the write offset is consumed.
    pub(crate) fn push_write(offset: Option<u64>, action: WriteFaultAction) {
        STATE.with(|state| {
            state
                .borrow_mut()
                .writes
                .push_back(WriteFault { offset, action });
        });
    }

    /// Fails the `(skip + 1)`-th `sync_data` call on this thread once.
    pub(crate) fn fail_sync_data_after(skip: usize) {
        STATE.with(|state| {
            state.borrow_mut().fail_sync_data_in = Some(skip);
        });
    }

    /// Fails the `(skip + 1)`-th `sync_all` call on this thread once.
    pub(crate) fn fail_sync_all_after(skip: usize) {
        STATE.with(|state| {
            state.borrow_mut().fail_sync_all_in = Some(skip);
        });
    }

    pub(crate) fn check_write(offset: u64) -> Option<WriteFaultAction> {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            let index = state
                .writes
                .iter()
                .position(|fault| fault.offset.is_none_or(|target| target == offset))?;
            let fault = state.writes.remove(index)?;
            Some(fault.action)
        })
    }

    pub(crate) fn check_sync(kind: SyncKind) -> bool {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            let slot = match kind {
                SyncKind::Data => &mut state.fail_sync_data_in,
                SyncKind::All => &mut state.fail_sync_all_in,
            };
            let Some(remaining) = slot else {
                return false;
            };
            if *remaining == 0 {
                *slot = None;
                true
            } else {
                *remaining -= 1;
                false
            }
        })
    }
}
