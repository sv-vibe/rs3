//! Child processes. All of them end with the app, except what they start elsewhere.
use std::{ffi::OsStr, process::Stdio, time::Duration};

use tokio::{io::{AsyncRead, AsyncReadExt, AsyncWriteExt}, process::{Child, Command}};

/// A console program, which on Windows would open a window of its own.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command.kill_on_drop(true);
    command
}

#[derive(Debug, Default)]
pub struct Output {
    /// `None` after a signal.
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug)]
pub enum RunError {
    Start(String),
    /// What it had said by then.
    Late(Output),
}

/// Runs a command to its end and collects what it says. Dropping the future kills it.
pub async fn run(command: Command, input: Option<Vec<u8>>, limit: Duration) -> Result<Output, RunError> {
    run_with(command, input.map(std::io::Cursor::new), limit).await
}

/// Like [`run`], for input that is too large to hold in memory.
pub async fn run_with(mut command: Command, input: Option<impl AsyncRead + Unpin>, limit: Duration) -> Result<Output, RunError> {
    command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| RunError::Start(error.to_string()))?;
    let (mut stdin, mut stdout, mut stderr) = (child.stdin.take(), child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let mut output = Output::default();
    let work = async {
        let feed = async {
            if let (Some(mut stdin), Some(mut input)) = (stdin.take(), input) {
                // It may end without reading everything.
                let _ = tokio::io::copy(&mut input, &mut stdin).await;
                let _ = stdin.shutdown().await;
            }
        };
        let (_, _, _, status) = tokio::join!(feed, stdout.read_to_end(&mut output.stdout), stderr.read_to_end(&mut output.stderr), child.wait());
        status.ok().and_then(|status| status.code())
    };
    match tokio::time::timeout(limit, work).await {
        Ok(code) => Ok(Output { code, ..output }),
        Err(_) => Err(RunError::Late(output)),
    }
}

/// Asks a process to end and makes it after `grace`. Returns once it is gone.
pub async fn end(child: &mut Child, grace: Duration) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: `child` has not been waited for, so its number is still its own.
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        if tokio::time::timeout(grace, child.wait()).await.is_ok() {
            return;
        }
    }
    // Windows has no signal a program without a window could handle.
    #[cfg(not(unix))]
    let _ = grace;
    let _ = child.kill().await;
}

/// Kills what is in it when the app ends in any way, crashes included.
#[cfg(windows)]
pub struct Job(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl Job {
    pub fn holding(child: &Child) -> Option<Self> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::JobObjects::*;
        // SAFETY: plain calls with valid handles; `limits` outlives the call that reads it.
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return None;
            }
            let job = Self(OwnedHandle::from_raw_handle(handle));
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = std::mem::size_of_val(&limits) as u32;
            SetInformationJobObject(job.0.as_raw_handle(), JobObjectExtendedLimitInformation, (&raw const limits).cast(), size);
            AssignProcessToJobObject(job.0.as_raw_handle(), child.raw_handle()?);
            Some(job)
        }
    }
}

/// Keeps the end of what a process says, without a broken first character.
pub struct Tail {
    text: Vec<u8>,
    limit: usize,
}

impl Tail {
    pub fn new(limit: usize) -> Self {
        Self { text: Vec::new(), limit }
    }

    pub fn push(&mut self, more: &[u8]) {
        self.text.extend_from_slice(more);
        let surplus = self.text.len().saturating_sub(self.limit);
        let start = (surplus..self.text.len()).find(|&at| self.text[at] & 0xc0 != 0x80).unwrap_or(self.text.len());
        self.text.drain(..if surplus == 0 { 0 } else { start });
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.text).into_owned()
    }
}
