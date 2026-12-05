use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStderr, ChildStdout, Command},
    sync::{Mutex, broadcast, oneshot},
    time::timeout,
};

type PendingSender = oneshot::Sender<std::result::Result<Value, String>>;

#[derive(Clone)]
pub struct StepRpc {
    inner: Arc<Inner>,
}

struct Inner {
    child: Mutex<Child>,
    stdin: Mutex<tokio::process::ChildStdin>,
    pending: Mutex<HashMap<String, PendingSender>>,
    events: broadcast::Sender<Value>,
    counter: AtomicU64,
}

impl StepRpc {
    pub async fn spawn(step_bin: &str, cwd: &Path, extra_args: &[String]) -> Result<Self> {
        let mut command = Command::new(step_bin);
        command
            .arg("--mode")
            .arg("rpc")
            .arg("--cwd")
            .arg(cwd)
            .arg("--approval-mode")
            .arg("confirm")
            .arg("--non-interactive-approval")
            .arg("deny")
            .arg("--include-live-events")
            .args(extra_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(windows)]
        {
            // CREATE_NO_WINDOW
            command.creation_flags(0x0800_0000);
        }

        let mut child = command
            .spawn()
            .with_context(|| format!("failed to spawn Step Code RPC: {step_bin}"))?;
        let stdin = child.stdin.take().context("missing child stdin")?;
        let stdout = child.stdout.take().context("missing child stdout")?;
        let stderr = child.stderr.take().context("missing child stderr")?;
        let (events, _) = broadcast::channel(1024);

        let inner = Arc::new(Inner {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            pending: Mutex::new(HashMap::new()),
            events,
            counter: AtomicU64::new(1),
        });

        let reader = Self {
            inner: inner.clone(),
        };
        tokio::spawn(async move { reader.read_loop(stdout).await });
        let errors = Self {
            inner: inner.clone(),
        };
        tokio::spawn(async move { errors.stderr_loop(stderr).await });

        Ok(Self { inner })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.inner.events.subscribe()
    }

    pub async fn send(&self, mut command: Value) -> Result<Value> {
        let id = format!(
            "bridge-{}",
            self.inner.counter.fetch_add(1, Ordering::Relaxed)
        );
        let object = command
            .as_object_mut()
            .context("Step RPC command must be an object")?;
        object.insert("id".to_string(), Value::String(id.clone()));

        let (sender, receiver) = oneshot::channel();
        self.inner.pending.lock().await.insert(id, sender);
        self.write(command).await?;

        let response = timeout(Duration::from_secs(30), receiver)
            .await
            .context("Step RPC command timed out")?
            .context("Step RPC command waiter dropped")?;
        response.map_err(anyhow::Error::msg)
    }

    pub async fn post(&self, command: Value) -> Result<()> {
        self.write(command).await
    }

    async fn write(&self, command: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&command)?;
        bytes.push(b'\n');
        let mut stdin = self.inner.stdin.lock().await;
        stdin.write_all(&bytes).await?;
        stdin.flush().await?;
        Ok(())
    }

    async fn read_loop(&self, stdout: ChildStdout) {
        let mut lines = BufReader::new(stdout).lines();
        loop {
            match lines.next_line().await {
                Ok(Some(line)) => {
                    let value = match serde_json::from_str::<Value>(&line) {
                        Ok(value) => value,
                        Err(_) => {
                            tracing::warn!(bytes = line.len(), "non-JSON stdout from Step RPC");
                            continue;
                        }
                    };

                    if value.get("type").and_then(Value::as_str) == Some("response") {
                        let id = value.get("id").and_then(Value::as_str).unwrap_or_default();
                        let sender = self.inner.pending.lock().await.remove(id);
                        if let Some(sender) = sender {
                            let result =
                                if value.get("success").and_then(Value::as_bool) == Some(true) {
                                    Ok(value.get("data").cloned().unwrap_or(Value::Null))
                                } else {
                                    Err(value
                                        .get("error")
                                        .and_then(Value::as_str)
                                        .unwrap_or("Step RPC command failed")
                                        .to_string())
                                };
                            let _ = sender.send(result);
                        }
                    } else {
                        let _ = self.inner.events.send(value);
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    tracing::warn!(%error, "failed to read Step RPC stdout");
                    break;
                }
            }
        }

        self.fail_pending("Step RPC stdout closed").await;
    }

    async fn stderr_loop(&self, stderr: ChildStderr) {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            // Avoid logging arbitrary CLI diagnostics, which may contain user data.
            tracing::debug!(bytes = line.len(), "Step RPC stderr activity");
        }
    }

    async fn fail_pending(&self, message: &str) {
        let senders = self
            .inner
            .pending
            .lock()
            .await
            .drain()
            .map(|(_, sender)| sender)
            .collect::<Vec<_>>();
        for sender in senders {
            let _ = sender.send(Err(message.to_string()));
        }
    }

    pub async fn stop(&self) {
        let _ = self.post(json!({ "type": "abort" })).await;
        let mut child = self.inner.child.lock().await;
        let _ = child.start_kill();
    }
}
