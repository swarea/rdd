use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::interrupt::Interrupts;
use crate::sample::{Choice, Model};

use super::{invalid, valid_id};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_LINE: u64 = 2 * 1024 * 1024;

#[cfg(unix)]
type DiscoveryChild = std::process::Child;
#[cfg(windows)]
type DiscoveryChild = Box<dyn process_wrap::std::ChildWrapper>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Page {
    pub(super) data: Vec<Entry>,
    pub(super) next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Entry {
    model: String,
    display_name: String,
    pub(super) hidden: bool,
    supported_reasoning_efforts: Vec<Effort>,
    default_reasoning_effort: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Effort {
    reasoning_effort: String,
}

pub fn models(
    mut command: Command,
    provider: Option<&str>,
    interrupts: &Interrupts,
) -> io::Result<Vec<Model>> {
    command.args(["app-server", "--listen", "stdio://"]);
    let server = Server::start(command)?;
    let deadline = Instant::now() + TIMEOUT;
    server.request(
        1,
        "initialize",
        json!({"clientInfo": {"name": "rdd", "version": env!("CARGO_PKG_VERSION")}}),
        deadline,
        interrupts,
    )?;
    server.send(json!({"method": "initialized"}))?;

    let mut entries = BTreeMap::new();
    let mut cursor: Option<String> = None;
    let mut seen = std::collections::HashSet::new();
    for id in 2..=65 {
        let mut params = json!({"limit": 50, "includeHidden": false, "cursor": cursor});
        if let Some(provider) = provider {
            params["modelProvider"] = json!(provider);
        }
        let page: Page = serde_json::from_value(server.request(
            id,
            "model/list",
            params,
            deadline,
            interrupts,
        )?)
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Codex model/list response",
            )
        })?;
        for entry in page.data.into_iter().filter(|entry| !entry.hidden) {
            let model = entry.into_model()?;
            // Presets can share a model slug. `--model` takes the slug, so the
            // first preset for a slug stands for it.
            let id = model.choice.as_ref().unwrap().id.clone();
            entries.entry(id).or_insert(model);
        }
        cursor = page.next_cursor;
        if let Some(cursor) = &cursor {
            if cursor.is_empty() || cursor.len() > 1024 || !seen.insert(cursor.clone()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid Codex model/list cursor",
                ));
            }
        } else if entries.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Codex advertised no visible models",
            ));
        } else {
            return Ok(entries.into_values().collect());
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "too many Codex model/list pages",
    ))
}

impl Entry {
    pub(super) fn into_model(self) -> io::Result<Model> {
        let safe_effort = |effort: &str| {
            valid_id(effort)
                && effort
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        };
        if !valid_id(&self.model)
            || self
                .supported_reasoning_efforts
                .iter()
                .any(|option| !safe_effort(&option.reasoning_effort))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Codex advertised an invalid model or effort identifier",
            ));
        }
        // Keep Codex's own order, which runs from the least to the most effort.
        let mut efforts = Vec::<Choice>::new();
        for option in self.supported_reasoning_efforts {
            if efforts
                .iter()
                .all(|effort| effort.id != option.reasoning_effort)
            {
                efforts.push(Choice::named(&option.reasoning_effort));
            }
        }
        let label = if self.display_name.trim().is_empty() {
            self.model.clone()
        } else {
            self.display_name
        };
        Ok(Model {
            choice: Some(Choice {
                id: self.model,
                label,
            }),
            provider: None,
            efforts,
            capsules: 1,
            default_effort: self
                .default_reasoning_effort
                .filter(|effort| safe_effort(effort)),
        })
    }
}

struct Server {
    child: DiscoveryChild,
    requests: SyncSender<Value>,
    output: Receiver<io::Result<Value>>,
}

impl Server {
    fn start(mut command: Command) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }

        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(unix)]
        let (child, input, output) = {
            let mut child = command.spawn()?;
            let input = child.stdin.take();
            let output = child.stdout.take();
            (child, input, output)
        };
        #[cfg(windows)]
        let (child, input, output) = {
            use process_wrap::std::{CommandWrap, JobObject};

            let mut child = CommandWrap::from(command).wrap(JobObject).spawn()?;
            let input = child.stdin().take();
            let output = child.stdout().take();
            (child, input, output)
        };
        let mut input = input.expect("piped stdin");
        let output = output.expect("piped stdout");
        let (requests, request_rx) = mpsc::sync_channel(2);
        let (tx, output_rx) = mpsc::sync_channel(8);
        let server = Self {
            child,
            requests,
            output: output_rx,
        };
        // Keep both pipe directions off the thread that enforces the deadline.
        let write_errors = tx.clone();
        std::thread::Builder::new()
            .name("codex-catalog-input".to_owned())
            .spawn(move || {
                for request in request_rx {
                    if let Err(error) = serde_json::to_writer(&mut input, &request)
                        .map_err(io::Error::from)
                        .and_then(|()| input.write_all(b"\n"))
                    {
                        let _ = write_errors.send(Err(error));
                        return;
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("codex-catalog".to_owned())
            .spawn(move || {
                let mut reader = BufReader::new(output);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    let result = match (&mut reader)
                        .take(MAX_LINE + 1)
                        .read_until(b'\n', &mut line)
                    {
                        Ok(0) => Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "Codex app-server closed stdout",
                        )),
                        Ok(n) if n as u64 <= MAX_LINE => {
                            serde_json::from_slice(&line).map_err(|_| {
                                io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "invalid JSON from Codex app-server",
                                )
                            })
                        }
                        Ok(_) => Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "oversized Codex app-server message",
                        )),
                        Err(error) => Err(error),
                    };
                    let failed = result.is_err();
                    if tx.send(result).is_err() || failed {
                        return;
                    }
                }
            })?;
        Ok(server)
    }

    fn send(&self, payload: Value) -> io::Result<()> {
        self.requests
            .try_send(payload)
            .map_err(|error| match error {
                TrySendError::Full(_) => io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Codex app-server is not reading catalog requests",
                ),
                TrySendError::Disconnected(_) => {
                    io::Error::new(io::ErrorKind::BrokenPipe, "Codex app-server closed stdin")
                }
            })
    }

    fn request(
        &self,
        id: u64,
        method: &str,
        params: Value,
        deadline: Instant,
        interrupts: &Interrupts,
    ) -> io::Result<Value> {
        self.send(json!({"id": id, "method": method, "params": params}))?;
        loop {
            if interrupts.status().is_some() {
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("Codex {method} timed out"),
                ));
            }
            match self
                .output
                .recv_timeout(remaining.min(Duration::from_millis(50)))
            {
                Ok(message) => {
                    let mut message = message?;
                    if message["id"].as_u64() == Some(id) && message.get("method").is_none() {
                        if let Some(error) = message.get("error") {
                            // Keep provider payloads and their contents out of diagnostics.
                            let code = error["code"].as_i64().unwrap_or(0);
                            return Err(io::Error::other(format!(
                                "Codex {method} failed (code {code})"
                            )));
                        }
                        return message
                            .get_mut("result")
                            .map(Value::take)
                            .ok_or_else(|| invalid(format!("Codex {method} returned no result")));
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!("Codex app-server closed during {method}"),
                    ));
                }
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            // This discovery process owns its private group and has not been reaped.
            // Close any inherited stdout pipe held open by its children.
            unsafe { libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL) };
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        // The wrapper kills the whole job, including any child of a .cmd launcher.
        #[cfg(windows)]
        let _ = self.child.kill();
    }
}
