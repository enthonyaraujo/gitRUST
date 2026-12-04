//! Native desktop helpers and bounded child-process supervision.

use std::{
    ffi::{OsStr, OsString},
    io::{self, Read as _, Seek as _, Write as _},
    path::PathBuf,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Condvar, Mutex, OnceLock},
    thread,
    time::Duration,
};

use crossbeam_channel::{Receiver, RecvTimeoutError};

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const MAX_PATH_BYTES: u64 = 128 * 1024;
const MAX_CHILDREN: usize = 32;

#[derive(Default)]
struct Reaper {
    children: Mutex<Vec<Child>>,
    changed: Condvar,
}

impl Reaper {
    fn run(&self) {
        let Ok(mut children) = self.children.lock() else {
            return;
        };
        loop {
            children.retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_))));
            if children.is_empty() {
                let Ok(next) = self
                    .changed
                    .wait_while(children, |children| children.is_empty())
                else {
                    return;
                };
                children = next;
            } else {
                let Ok((next, _)) = self.changed.wait_timeout(children, POLL_INTERVAL) else {
                    return;
                };
                children = next;
            }
        }
    }
}

pub(crate) fn launch(command: &mut Command) -> io::Result<()> {
    static REAPER: OnceLock<Option<Arc<Reaper>>> = OnceLock::new();
    let reaper = REAPER
        .get_or_init(|| {
            let reaper = Arc::new(Reaper::default());
            let worker = Arc::clone(&reaper);
            thread::Builder::new()
                .name("gitrust-desktop-reaper".into())
                .spawn(move || worker.run())
                .ok()?;
            Some(reaper)
        })
        .as_ref()
        .ok_or_else(|| io::Error::other("desktop process reaper unavailable"))?;
    let mut children = reaper
        .children
        .lock()
        .map_err(|_| io::Error::other("desktop process reaper unavailable"))?;
    if children.len() >= MAX_CHILDREN {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    children.push(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    reaper.changed.notify_one();
    Ok(())
}

pub(crate) fn write_selected_folder() -> io::Result<()> {
    if let Some(path) = rfd::FileDialog::new().pick_folder() {
        io::stdout()
            .lock()
            .write_all(&encode_path(path.as_os_str()))?;
    }
    Ok(())
}

pub(crate) fn select_folder(cancel: &Receiver<()>) -> io::Result<Option<PathBuf>> {
    let mut output = tempfile::tempfile()?;
    let child = Command::new(std::env::current_exe()?)
        .arg("--internal-folder-dialog")
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(Stdio::null())
        .spawn()?;
    let Some(status) = wait_child(child, cancel)? else {
        return Ok(None);
    };
    if !status.success() {
        return Err(io::Error::other("native folder dialog failed"));
    }
    output.rewind()?;
    let mut bytes = Vec::new();
    output.take(MAX_PATH_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PATH_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if bytes.is_empty() {
        return Ok(None);
    }
    decode_path(bytes).map(PathBuf::from).map(Some)
}

pub(crate) fn wait_child(
    mut child: Child,
    cancel: &Receiver<()>,
) -> io::Result<Option<ExitStatus>> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) if cancel.recv_timeout(POLL_INTERVAL) == Err(RecvTimeoutError::Timeout) => {}
            outcome => {
                let _ = child.kill();
                let _ = child.wait();
                return outcome;
            }
        }
    }
}

#[cfg(not(windows))]
fn encode_path(path: &OsStr) -> Vec<u8> {
    path.as_encoded_bytes().to_vec()
}

#[cfg(windows)]
fn encode_path(path: &OsStr) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt as _;
    path.encode_wide().flat_map(u16::to_le_bytes).collect()
}

#[cfg(unix)]
#[allow(clippy::unnecessary_wraps)]
fn decode_path(bytes: Vec<u8>) -> io::Result<OsString> {
    use std::os::unix::ffi::OsStringExt as _;
    Ok(OsString::from_vec(bytes))
}

#[cfg(windows)]
fn decode_path(bytes: Vec<u8>) -> io::Result<OsString> {
    use std::os::windows::ffi::OsStringExt as _;
    let (units, remainder) = bytes.as_chunks::<2>();
    if remainder.is_empty() {
        Ok(OsString::from_wide(
            &units
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect::<Vec<_>>(),
        ))
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

#[cfg(not(any(unix, windows)))]
fn decode_path(bytes: Vec<u8>) -> io::Result<OsString> {
    String::from_utf8(bytes)
        .map(OsString::from)
        .map_err(|_| io::ErrorKind::InvalidData.into())
}
