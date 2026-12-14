//! Private bounded subprocess transport shared by reviewed local model adapters.
use crate::{inference::InferenceError, local_worker::WorkerLaunch};
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
};
struct Worker {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        // The child owns a separate process group. A dropped generation must not
        // leave work (including a worker helper) consuming the accelerator.
        if let Some(pid) = self.child.id() {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}
pub(crate) struct JsonWorker {
    launch: WorkerLaunch,
    worker: Mutex<Option<Worker>>,
}
impl JsonWorker {
    pub(crate) fn new(launch: WorkerLaunch) -> Self {
        Self {
            launch,
            worker: Mutex::new(None),
        }
    }
    fn spawn(&self) -> Result<Worker, InferenceError> {
        use std::os::unix::process::CommandExt;
        let mut command = Command::new(&self.launch.executable);
        command
            .args(&self.launch.arguments)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command.as_std_mut().process_group(0);
        let mut child = command.spawn().map_err(|_| InferenceError::Unavailable)?;
        let input = child.stdin.take().ok_or(InferenceError::Unavailable)?;
        let output = BufReader::new(child.stdout.take().ok_or(InferenceError::Unavailable)?);
        Ok(Worker {
            child,
            input,
            output,
        })
    }
    pub(crate) async fn exchange<T>(
        &self,
        bytes: Vec<u8>,
        max_response_bytes: usize,
        validate: impl FnOnce(&[u8]) -> Result<T, InferenceError>,
    ) -> Result<T, InferenceError> {
        let mut slot = self.worker.lock().await;
        // Taking ownership makes cancellation/drop kill the in-flight worker. Only
        // a completely validated response returns it to the reusable idle slot.
        let mut worker = match slot.take() {
            Some(worker) => worker,
            None => self.spawn()?,
        };
        worker
            .input
            .write_all(&bytes)
            .await
            .map_err(|_| InferenceError::Unavailable)?;
        worker
            .input
            .flush()
            .await
            .map_err(|_| InferenceError::Unavailable)?;
        let mut result = Vec::new();
        loop {
            let buffer = worker
                .output
                .fill_buf()
                .await
                .map_err(|_| InferenceError::Unavailable)?;
            if buffer.is_empty() {
                return Err(InferenceError::Unavailable);
            }
            let newline = buffer.iter().position(|b| *b == b'\n');
            let count = newline.map_or(buffer.len(), |at| at + 1);
            if result.len() + count > max_response_bytes {
                return Err(InferenceError::InvalidDecision);
            }
            result.extend_from_slice(&buffer[..count]);
            worker.output.consume(count);
            if newline.is_some() {
                break;
            }
        }
        let result = validate(&result)?;
        *slot = Some(worker);
        Ok(result)
    }
    /// Called on orderly shutdown. Dropped provider/generation also kills workers.
    pub async fn shutdown(&self) {
        if let Some(mut worker) = self.worker.lock().await.take() {
            if let Some(pid) = worker.child.id() {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
            }
            let _ = worker.child.wait().await;
        }
    }
}
