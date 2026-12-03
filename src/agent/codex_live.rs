//! Opt-in relay for the native Codex TUI and a private App Server, for the
//! Codex versions it was verified against.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::{Error as WsError, Message, WebSocket};
use tungstenite::{client::client_with_config, protocol::WebSocketConfig};

use crate::interrupt::Interrupts;
use crate::journal::{self, Event, Instrument, Record, State};
use crate::sample::{Agent, Catalog, Harness, Model, builtin_strategies};

use super::{Forwarded, LivePolicy as Policy, codex::Page, invalid};

mod process;
pub(crate) mod profile;
mod socket;
use process::{Process, Terminal};
use socket::{Listener, Stream};

/// Codex versions whose App Server protocol and remote TUI the relay was
/// verified against. Others are refused rather than relayed on trust.
const VERSIONS: &[&str] = &["0.172.0", "0.173.0"];
const SETUP: Duration = Duration::from_secs(8);
/// A first App Server start can migrate its state before it listens.
const STARTUP: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(12);
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

pub fn run(
    models: Vec<String>,
    capsules: Vec<u32>,
    effort: Option<String>,
    policy: Policy,
    resume: Option<String>,
    native: Vec<OsString>,
) -> io::Result<i32> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(invalid("codex-live requires a native terminal"));
    }
    let forwarded = Forwarded::parse(Harness::Codex, false, resume.is_some(), &native)?;
    let program = which::which("codex").map_err(|_| invalid("codex is unavailable on PATH"))?;
    let reported = version(&program)?;
    let supported = reported
        .trim()
        .strip_prefix("codex-cli ")
        .is_some_and(|number| VERSIONS.contains(&number));
    if !supported {
        return Err(invalid(format!(
            "codex-live supports Codex {}",
            VERSIONS.join(" and ")
        )));
    }
    let directory = socket::directory()?;
    let server_path = directory.path().join("server.sock");
    let client_path = directory.path().join("client.sock");
    let listener = Listener::bind(&client_path)?;
    listener.set_nonblocking(true)?;
    // The private directory admits only this user, and so does its control
    // socket. A registration in the state directory lets the control
    // command find it.
    let control_path = directory.path().join("control.sock");
    let control = Listener::bind(&control_path)?;
    control.set_nonblocking(true)?;
    let _registration = Registration::new(&control_path);
    let interrupts = Interrupts::new()?;

    let mut start = Command::new(&program);
    start
        .args(&forwarded.discovery)
        .args(["app-server", "--listen"])
        .arg(endpoint(&server_path)?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(cwd) = &forwarded.directory {
        start.current_dir(cwd);
    }
    let mut server = Process::server(start)?;
    let upstream = wait_socket(&mut server, &interrupts, Some(STARTUP), || {
        Stream::connect(&server_path)
    })?;
    // A cold App Server can be slow to answer its first handshake as well.
    upstream.set_read_timeout(Some(STARTUP))?;
    upstream.set_write_timeout(Some(SETUP))?;
    let (mut upstream, _) = client_with_config("ws://localhost/", upstream, Some(ws_config()))
        .map_err(|_| io::Error::other("could not open the native App Server connection"))?;

    let mut start = Command::new(&program);
    if resume.is_some() {
        start.arg("resume");
    }
    start
        .args(&forwarded.launch)
        .arg("--remote")
        .arg(endpoint(&client_path)?);
    if let Some(id) = resume {
        start.arg(id);
    }
    let _terminal = Terminal::capture();
    let mut tui = Process::tui(start)?;
    // The TUI may first ask about onboarding or trust, so wait while it runs.
    let downstream = wait_socket(&mut tui, &interrupts, None, || {
        listener.accept().map(|(socket, _)| socket)
    })?;
    drop(listener);
    downstream.set_read_timeout(Some(SETUP))?;
    downstream.set_write_timeout(Some(SETUP))?;
    let mut downstream = tungstenite::accept_with_config(downstream, Some(ws_config()))
        .map_err(|_| io::Error::other("could not upgrade the native Codex TUI connection"))?;
    for socket in [upstream.get_ref(), downstream.get_ref()] {
        socket.set_nonblocking(true)?;
    }

    let (records, receive) = mpsc::sync_channel(16);
    std::thread::Builder::new()
        .name("codex-live-record".into())
        .spawn(move || {
            for record in receive {
                journal::append(&record);
            }
        })?;
    let mut state = Relay::new(models.clone(), effort.clone(), policy, records).with_capsules(
        models
            .iter()
            .cloned()
            .zip(capsules.iter().copied())
            .collect(),
    );
    let relayed = relay(
        &mut upstream,
        &mut downstream,
        &mut state,
        &control,
        &mut tui,
        &interrupts,
    );
    let _ = downstream.close(None);
    drop(downstream);
    let _ = upstream.close(None);
    drop(upstream);
    // Closing the connection lets the native TUI unwind its terminal.
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Some(status) = tui.try_wait()? {
            // Codex suggests reconnecting to this bridge's socket, which is
            // gone once it closes. Name the command that resumes through RDD.
            if let Some(thread) = &state.last {
                let resume = resume_command(
                    thread,
                    &models,
                    &capsules,
                    effort.as_deref(),
                    policy,
                    &native,
                );
                let _ = writeln!(io::stderr(), "To continue with RDD, run: {resume}");
            }
            return relayed.map(|()| {
                interrupts
                    .status()
                    .map_or_else(|| process::exit_code(status), i32::from)
            });
        }
        std::thread::sleep(POLL);
    }
    relayed.and(Err(io::Error::other(
        "Codex TUI did not exit after disconnecting",
    )))
}

/// `codex --version`, refusing to wait past the start-up allowance.
fn version(program: &Path) -> io::Result<String> {
    let mut child = Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + STARTUP;
    loop {
        if let Some(status) = child.try_wait()? {
            let mut text = String::new();
            if let Some(mut stdout) = child.stdout.take() {
                std::io::Read::read_to_string(&mut stdout, &mut text)?;
            }
            return Ok(if status.success() {
                text
            } else {
                String::new()
            });
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("codex --version did not answer"));
        }
        std::thread::sleep(POLL);
    }
}

fn wait_socket(
    child: &mut Process,
    interrupts: &Interrupts,
    limit: Option<Duration>,
    mut connect: impl FnMut() -> io::Result<Stream>,
) -> io::Result<Stream> {
    let deadline = limit.map(|limit| Instant::now() + limit);
    loop {
        match connect() {
            Ok(socket) => return Ok(socket),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::WouldBlock
                ) =>
            {
                if interrupts.status().is_some() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                if child.try_wait()?.is_some()
                    || deadline.is_some_and(|deadline| Instant::now() >= deadline)
                {
                    return Err(io::Error::other(
                        "could not establish the private Codex connection",
                    ));
                }
                std::thread::sleep(POLL);
            }
            Err(error) => return Err(error),
        }
    }
}

fn endpoint(path: &Path) -> io::Result<String> {
    let path = path
        .to_str()
        .ok_or_else(|| invalid("codex-live needs a Unicode temporary directory"))?;
    Ok(format!("unix://{path}"))
}

fn ws_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .write_buffer_size(0)
        .max_write_buffer_size(MAX_MESSAGE + 1024)
        .max_frame_size(Some(MAX_MESSAGE))
        .max_message_size(Some(MAX_MESSAGE))
}

fn relay(
    server: &mut WebSocket<Stream>,
    tui: &mut WebSocket<Stream>,
    state: &mut Relay,
    control: &Listener,
    child: &mut Process,
    interrupts: &Interrupts,
) -> io::Result<()> {
    while interrupts.status().is_none() && child.try_wait()?.is_none() {
        if let Ok((stream, _)) = control.accept() {
            answer(stream, state);
        }
        let from_tui = read(tui)?;
        let idle = matches!(from_tui, Read::Idle);
        match from_tui {
            Read::Text(raw) => {
                let updated = state.client(&raw);
                send(
                    server,
                    updated.map_or(Message::Text(raw), |value| Message::text(value.to_string())),
                )?;
            }
            Read::Binary(data) => send(server, data)?,
            Read::Closed => return Ok(()),
            Read::Idle => {}
        }
        match read(server)? {
            Read::Text(raw) => {
                let mut outbound = Vec::new();
                if !state.server(&raw, &mut outbound) {
                    send(tui, Message::Text(raw))?;
                }
                for request in outbound {
                    send(server, Message::text(request.to_string()))?;
                }
            }
            Read::Binary(data) => send(tui, data)?,
            Read::Closed => return Ok(()),
            Read::Idle if idle => socket::wait_for_read(tui.get_ref(), server.get_ref(), control)?,
            Read::Idle => {}
        }
    }
    Ok(())
}

/// Answer one control request between relayed messages.
fn answer(stream: Stream, state: &mut Relay) {
    use std::io::BufRead;
    let limit = Some(Duration::from_millis(250));
    if stream.set_nonblocking(false).is_err()
        || stream.set_read_timeout(limit).is_err()
        || stream.set_write_timeout(limit).is_err()
    {
        return;
    }
    let mut line = String::new();
    if io::BufReader::new(std::io::Read::take(&stream, 4096))
        .read_line(&mut line)
        .is_err()
    {
        return;
    }
    let reply = match serde_json::from_str::<Value>(&line) {
        Ok(request) => state.control(&request),
        Err(_) => json!({"error": "send one JSON request"}),
    };
    let _ = writeln!(&stream, "{reply}");
}

/// A live bridge's entry in the state directory, removed when it closes.
struct Registration(Option<std::path::PathBuf>);

impl Registration {
    fn new(control: &Path) -> Self {
        let file = journal::directory().and_then(|directory| {
            let live = directory.join("live");
            let mut builder = std::fs::DirBuilder::new();
            let mut options = std::fs::OpenOptions::new();
            // Windows state directories are already private to the user.
            #[cfg(unix)]
            {
                use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
                builder.mode(0o700);
                options.mode(0o600);
            }
            builder.recursive(true).create(&live).ok()?;
            let path = live.join(format!("{}.json", std::process::id()));
            let mut file = options
                .write(true)
                .create(true)
                .truncate(true)
                .open(&path)
                .ok()?;
            let entry = json!({"pid": std::process::id(), "control": control});
            writeln!(file, "{entry}").ok()?;
            Some(path)
        });
        Self(file)
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// `rdd codex-live control`: show or change sampling in a running bridge.
pub fn control(thread: Option<String>, action: &str, machine: bool) -> io::Result<i32> {
    use std::io::BufRead;
    let live = journal::directory()
        .ok_or_else(|| invalid("no RDD state directory; set RDD_STATE_DIR"))?
        .join("live");
    let ask = |socket: &Path, request: &Value| -> io::Result<Value> {
        let stream = Stream::connect(socket)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        writeln!(&stream, "{request}")?;
        let mut line = String::new();
        io::BufReader::new(std::io::Read::take(&stream, 1 << 20)).read_line(&mut line)?;
        serde_json::from_str(&line).map_err(|_| io::Error::other("unreadable bridge reply"))
    };
    let mut bridges = Vec::new();
    let mut silent = Vec::new();
    for entry in std::fs::read_dir(&live).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(registration) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let (Some(pid), Some(socket)) = (
            registration["pid"].as_i64(),
            registration["control"].as_str(),
        ) else {
            continue;
        };
        // A bridge that ended without cleaning up leaves a stale entry.
        if !u32::try_from(pid).is_ok_and(process::alive) {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        match ask(Path::new(socket), &json!({"action": "status"})) {
            Ok(status) => bridges.push((socket.to_owned(), status)),
            // Nothing listens: the bridge is gone, though its process ID is
            // still taken.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                let _ = std::fs::remove_file(&path);
            }
            // Alive but not answering: it may still own a conversation.
            Err(_) => silent.push(pid),
        }
    }
    if bridges.is_empty() && silent.is_empty() {
        return Err(invalid("no codex-live bridge is running"));
    }
    if !silent.is_empty() {
        let pids = silent.iter().map(i64::to_string).collect::<Vec<_>>();
        eprintln!("rdd: no answer from codex-live bridge {}", pids.join(", "));
    }
    let replies = if action == "status" && thread.is_none() {
        bridges.into_iter().map(|(_, status)| status).collect()
    } else {
        let socket = target(&bridges, silent.len(), thread.as_deref()).map_err(invalid)?;
        vec![ask(
            Path::new(socket),
            &json!({"action": action, "thread": thread}),
        )?]
    };
    let mut output = io::stdout().lock();
    for reply in &replies {
        if let Some(error) = reply["error"].as_str() {
            let open = reply["threads"]
                .as_array()
                .map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            return Err(invalid(if open.is_empty() {
                error.to_owned()
            } else {
                format!("{error}; open: {open}")
            }));
        }
        if machine {
            writeln!(output, "{reply}")?;
            continue;
        }
        for thread in reply["threads"].as_array().into_iter().flatten() {
            let held = thread["held"].as_object().map_or_else(String::new, |held| {
                format!(
                    ", holding {}{} for {} request(s)",
                    held["model"].as_str().unwrap_or_default(),
                    held["effort"]
                        .as_str()
                        .map(|effort| format!(" {effort}"))
                        .unwrap_or_default(),
                    held["requests"]
                )
            });
            writeln!(
                output,
                "{}  {}  {}: next request {}{}{}",
                thread["id"].as_str().unwrap_or_default(),
                thread["provider"].as_str().unwrap_or_default(),
                thread["activation"].as_str().unwrap_or_default(),
                thread["next"].as_str().unwrap_or_default(),
                held,
                if thread["running"] == true {
                    " (a request is running)"
                } else {
                    ""
                },
            )?;
        }
    }
    Ok(0)
}

/// The one bridge a control change addresses. A change never goes to a
/// bridge only because another one did not answer.
fn target<'a>(
    bridges: &'a [(String, Value)],
    silent: usize,
    thread: Option<&str>,
) -> Result<&'a str, String> {
    let ids = |status: &Value| -> Vec<String> {
        status["threads"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|thread| thread["id"].as_str().map(str::to_owned))
            .collect()
    };
    let open = bridges
        .iter()
        .flat_map(|(_, status)| ids(status))
        .collect::<Vec<_>>()
        .join(", ");
    let unanswered = if silent > 0 {
        format!("; {silent} bridge(s) did not answer")
    } else {
        String::new()
    };
    match thread {
        Some(id) => {
            let owners: Vec<&str> = bridges
                .iter()
                .filter(|(_, status)| ids(status).iter().any(|known| known == id))
                .map(|(socket, _)| socket.as_str())
                .collect();
            match owners.as_slice() {
                [socket] => Ok(socket),
                [] => Err(format!(
                    "no responding bridge has that conversation{unanswered}; open: {open}"
                )),
                many => Err(format!(
                    "that conversation is open in {} bridges; close all but one first",
                    many.len()
                )),
            }
        }
        None => match bridges {
            [(socket, _)] if silent == 0 => Ok(socket),
            _ => Err(format!(
                "several bridges are running; name one with --thread{unanswered}; open: {open}"
            )),
        },
    }
}

enum Read {
    Text(tungstenite::Utf8Bytes),
    Binary(Message),
    Idle,
    Closed,
}

fn read(socket: &mut WebSocket<Stream>) -> io::Result<Read> {
    use tungstenite::error::ProtocolError;
    let message = match socket.read() {
        Ok(Message::Text(text)) => Read::Text(text),
        Ok(message @ Message::Binary(_)) => Read::Binary(message),
        Ok(Message::Close(_))
        | Err(
            WsError::ConnectionClosed
            | WsError::AlreadyClosed
            | WsError::Protocol(ProtocolError::ResetWithoutClosingHandshake),
        ) => Read::Closed,
        Err(WsError::Io(error)) => match error.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted => {
                Read::Idle
            }
            io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset => Read::Closed,
            _ => return Err(io::Error::other("private Codex connection failed")),
        },
        Ok(_) => Read::Idle, // WebSocket ping and pong are handled by each connection.
        Err(_) => return Err(io::Error::other("private Codex connection failed")),
    };
    Ok(message)
}

fn send(socket: &mut WebSocket<Stream>, message: Message) -> io::Result<()> {
    let mut written = socket.send(message);
    let deadline = Instant::now() + Duration::from_secs(2);
    while matches!(&written, Err(WsError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock)
        && Instant::now() < deadline
    {
        // Tungstenite retains the partially sent frame until flush succeeds.
        socket::wait_for_write(socket.get_ref())?;
        written = socket.flush();
    }
    written.map_err(|_| io::Error::other("Codex connection stopped accepting messages"))
}

type Settings = (String, Option<String>);

struct Thread {
    provider: String,
    idle: bool,
    pending: bool,
    native: Option<Settings>,
    /// The settings RDD last wrote into a request of this thread, or the
    /// earlier settings it restored: what the TUI is expected to send next.
    /// A request carrying anything else was changed natively.
    selected: Option<Settings>,
    /// The settings of the last draw Codex accepted. A walk continues from
    /// them; a rejected proposal, a native change, or a restoration does not
    /// move them.
    drawn: Option<Settings>,
    /// The accepted draw that later requests of this thread may keep.
    held: Option<Held>,
    /// The thread has been told that its requests are native again.
    released: bool,
    /// Native settings before a one-request draw, restored afterwards.
    baseline: Option<Settings>,
    /// What `rdd codex-live control` set for this conversation.
    activation: Activation,
    /// A request armed with `once` was accepted.
    once_used: bool,
    /// A temporary thread, such as the TUI's title request.
    ephemeral: bool,
    /// A restoration was sent and App Server has not reported it applied.
    restoring: bool,
    /// Model capsules this conversation's pool has dealt and applied.
    models_used: Vec<String>,
}

/// A conversation's activation, changed from outside the TUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Activation {
    /// The launch options decide.
    Default,
    On,
    Off,
    /// Sample the next request, then return to native settings.
    Once,
}

impl Activation {
    fn parse(action: &str) -> Option<Self> {
        match action {
            "default" => Some(Self::Default),
            "on" => Some(Self::On),
            "off" => Some(Self::Off),
            "once" => Some(Self::Once),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::On => "on",
            Self::Off => "off",
            Self::Once => "once",
        }
    }
}

/// Whether a conversation's next independent request samples, and if so,
/// whether it is a one-request draw that is restored afterwards.
fn plan(launch_once: bool, spent: bool, thread: &Thread) -> Option<bool> {
    match thread.activation {
        Activation::Off => None,
        Activation::On => Some(false),
        Activation::Once => (!thread.once_used).then_some(true),
        Activation::Default if launch_once => (!spent).then_some(true),
        Activation::Default => Some(false),
    }
}

/// One provider's model list, as far as the relay uses it.
struct Inventory {
    expires: Instant,
    /// The authorized models, when every one of them is advertised.
    catalog: Option<Catalog>,
    /// Every picker-visible model and effort pair.
    visible: HashSet<Settings>,
}

struct Held {
    settings: Settings,
    time: Instant,
    /// Accepted requests that ran on this draw, the drawing request included.
    requests: u32,
    /// Accepted request on which the current effort was drawn.
    effort_at: u32,
    /// A native model or effort choice replaced the draw; it stays until
    /// the hold ends.
    overridden: bool,
}

/// A rewritten `turn/start` awaiting Codex's answer.
struct Pending {
    session: String,
    record: Option<Record>,
    /// A fresh draw to commit, or `None` when the request kept the held one.
    fresh: Option<Settings>,
    /// The request was sampled, fresh or held, rather than restored.
    sampled: bool,
    /// The settings a draw wrote into this request, which become the
    /// thread's last draw once Codex accepts it.
    drawn: Option<Settings>,
    /// The pool's dealt capsules once this request's model draw applies.
    pool: Option<Vec<String>>,
}

struct Query {
    id: String,
    provider: String,
    models: Vec<Model>,
    visible: HashSet<Settings>,
    cursors: HashSet<String>,
}

struct Relay {
    allowed: HashSet<String>,
    /// Each authorized model's capsules; a model not listed holds one.
    capsules: HashMap<String, u32>,
    effort: Option<String>,
    policy: Policy,
    /// The single request allowed by `Policy::once` was accepted.
    spent: bool,
    records: SyncSender<Record>,
    threads: HashMap<String, Thread>,
    openings: HashSet<String>,
    pending: HashMap<String, Pending>,
    inventories: HashMap<String, Inventory>,
    queries: Vec<Query>,
    next_query: u64,
    /// The root thread opened most recently, to resume after the bridge closes.
    last: Option<String>,
    /// Settings restorations sent to App Server: request ID to thread.
    restorations: HashMap<String, String>,
}

impl Relay {
    fn new(
        allowed: Vec<String>,
        effort: Option<String>,
        policy: Policy,
        records: SyncSender<Record>,
    ) -> Self {
        Self {
            capsules: HashMap::new(),
            allowed: allowed.into_iter().collect(),
            effort,
            policy,
            spent: false,
            records,
            threads: HashMap::new(),
            openings: HashSet::new(),
            pending: HashMap::new(),
            inventories: HashMap::new(),
            queries: Vec::new(),
            next_query: 0,
            last: None,
            restorations: HashMap::new(),
        }
    }

    fn with_capsules(mut self, capsules: HashMap<String, u32>) -> Self {
        self.capsules = capsules;
        self
    }

    fn client(&mut self, raw: &str) -> Option<Value> {
        let mut message: Value = serde_json::from_str(raw).ok()?;
        let method = message["method"].as_str()?;
        let id = rpc_id(&message["id"])?;
        if matches!(method, "thread/start" | "thread/resume" | "thread/fork") {
            if self.openings.len() < 128 {
                self.openings.insert(id);
            }
            return None;
        }
        if method == "thread/settings/update"
            && let Some(thread) = message["params"]["threadId"]
                .as_str()
                .and_then(|id| self.threads.get_mut(id))
            && (message["params"]
                .get("model")
                .is_some_and(|value| !value.is_null())
                || message["params"]
                    .get("effort")
                    .is_some_and(|value| !value.is_null()))
        {
            // A native choice made during the request wins over restoration.
            thread.baseline = None;
        }
        if matches!(
            method,
            "modelProvider/default/set"
                | "modelProvider/config/write"
                | "config/value/write"
                | "config/batchWrite"
        ) {
            self.invalidate();
        }
        if method != "turn/start" {
            return None;
        }

        let params = message.get_mut("params")?.as_object_mut()?;
        let session = params.get("threadId")?.as_str()?.to_owned();
        let thread = self.threads.get_mut(&session)?;
        if !thread.idle || thread.pending || self.pending.len() >= 128 {
            return None;
        }
        thread.pending = true;
        self.pending.insert(
            id.clone(),
            Pending {
                session: session.clone(),
                record: None,
                fresh: None,
                sampled: false,
                drawn: None,
                pool: None,
            },
        );

        let collaboration = params.get("collaborationMode");
        if !collaboration.is_none_or(|value| {
            value.is_null() || value["mode"] == "default" && value["settings"].is_object()
        }) || params.get("turnTrigger")?.as_str()? != "user"
            || params.get("clientUserMessageId")?.as_str()?.is_empty()
        {
            return None;
        }
        let current = (
            params.get("model")?.as_str()?.to_owned(),
            params
                .get("effort")
                .and_then(Value::as_str)
                .map(str::to_owned),
        );
        let native_override = thread
            .native
            .as_ref()
            .is_some_and(|previous| previous != &current)
            && thread.selected.as_ref() != Some(&current);
        thread.native = Some(current.clone());
        let mut record = Record::new("codex", Event::Request, State::Unmanaged, Instrument::Reels);
        record.session = Some(session);
        let inventory = self
            .inventories
            .get(&thread.provider)
            .filter(|inventory| inventory.expires >= Instant::now());
        let planned = plan(self.policy.once, self.spent, thread);
        if planned.is_none() {
            // Codex keeps a turn's settings for the thread, so the draw would
            // otherwise outlive its one request. Restore the earlier settings
            // unless they were changed natively or are no longer offered.
            let untouched = thread.selected.take().as_ref() == Some(&current);
            let restore = thread.baseline.take().filter(|baseline| {
                untouched && inventory.is_some_and(|inventory| inventory.visible.contains(baseline))
            });
            thread.held = None;
            thread.restoring = false;
            if std::mem::replace(&mut thread.released, true) {
                return None;
            }
            // Tell the observer, so it stops presenting the draw as current.
            record.state = State::Native;
            let Some((model, effort)) = restore else {
                let _ = self.records.try_send(record);
                return None;
            };
            apply(params, &model, effort.as_deref());
            // The TUI adopts the restored pair too; that is not a native change.
            thread.selected = Some((model.clone(), effort.clone()));
            record.selection.model = Some(model);
            record.selection.effort = effort;
            self.pending.get_mut(&id)?.record = Some(record);
            return Some(message);
        }
        let keeping = planned != Some(true);
        let holding = keeping
            && thread.held.as_ref().is_some_and(|held| {
                crate::integrate::holds(
                    self.policy.every,
                    self.policy.interval,
                    Some(held.requests),
                    Some(held.time.elapsed().as_secs_f64()),
                )
            });
        if native_override || holding && thread.held.as_ref().is_some_and(|held| held.overridden) {
            // A native choice stays for as long as the draw it replaced
            // would have, and counts against the same hold.
            record.state = State::Overridden;
            match &mut thread.held {
                Some(held) if holding => {
                    held.overridden = true;
                    thread.selected = None;
                    let pending = self.pending.get_mut(&id)?;
                    pending.record = Some(record);
                    pending.sampled = true;
                }
                _ => {
                    thread.held = None;
                    let _ = self.records.try_send(record);
                }
            }
            return None;
        }
        let catalog = inventory.and_then(|inventory| inventory.catalog.as_ref());
        // A held draw stays while the policy holds it and the current
        // catalog still authorizes it. Past its fixed hold, the renewal gate,
        // if any, decides; an unauthorized draw is replaced without one.
        let mut gate = None;
        let separate_effort = self.policy.effort_every.is_some();
        if keeping
            && let (Some(held), Some(catalog)) = (&thread.held, catalog)
            && authorizes_model(catalog, &held.settings.0, separate_effort)
            && (separate_effort || authorizes(catalog, &held.settings))
            && (holding
                || self
                    .policy
                    .redraw_chance
                    .and_then(|chance| crate::integrate::renewal(chance).ok())
                    .is_some_and(|(redraw, dimension)| {
                        gate = Some(dimension);
                        !redraw
                    }))
        {
            let (model, mut effort) = held.settings.clone();
            record.state = State::Held;
            let refresh = self.policy.effort_every.is_some_and(|interval| {
                held.requests.saturating_add(1) - held.effort_at >= interval
                    || !authorizes(catalog, &held.settings)
            });
            if refresh {
                let candidate = catalog.agents[0].models.iter().find(|candidate| {
                    candidate
                        .choice
                        .as_ref()
                        .is_some_and(|choice| choice.id == model)
                })?;
                let from = effort
                    .as_deref()
                    .and_then(|last| candidate.efforts.iter().position(|entry| entry.id == last));
                let (index, path) = crate::entropy::random_seed()
                    .ok()
                    .map_or((None, Vec::new()), |seed| {
                        catalog.draw_effort(candidate, seed, from)
                    });
                let Some(index) = index else {
                    let _ = self.records.try_send(record);
                    return None;
                };
                let walked = !path.is_empty()
                    && self.policy.effort_policy == crate::sample::EffortPolicy::Walk;
                effort = Some(candidate.efforts[index].id.clone());
                if candidate.efforts.len() > 1 {
                    record.state = State::Requested;
                    record.dimensions.push(journal::Dimension {
                        roll: None,
                        name: "effort".into(),
                        labels: candidate
                            .efforts
                            .iter()
                            .map(|choice| choice.label.clone())
                            .collect(),
                        selected: index,
                        weights: None,
                        total: None,
                        path: journal::path(&path),
                        from: from.filter(|_| walked),
                        capsules: None,
                    });
                }
            }
            if let Some(gate) = gate {
                // The gate kept the draw: show that decision. With nothing
                // else drawn, the request keeps its held settings.
                if record.dimensions.is_empty() {
                    record.state = State::Held;
                }
                record.dimensions.insert(0, gate);
            }
            apply(params, &model, effort.as_deref());
            record.selection.model = Some(model.clone());
            record.selection.effort = effort.clone();
            thread.selected = Some((model, effort));
            let pending = self.pending.get_mut(&id)?;
            pending.record = Some(record);
            pending.sampled = true;
            if refresh {
                pending.drawn = thread.selected.clone();
            }
            return Some(message);
        }
        // A walk continues from the settings last drawn in this thread when
        // the same model comes up again.
        let previous = thread.drawn.clone();
        let used = if self.policy.model_deck {
            thread.models_used.clone()
        } else {
            Vec::new()
        };
        let Some(draw) = catalog.and_then(|catalog| {
            let prior = previous.as_ref().and_then(|(model, effort)| {
                let key = catalog
                    .agents
                    .iter()
                    .flat_map(|agent| &agent.models)
                    .find(|candidate| candidate.choice.as_ref().is_some_and(|c| &c.id == model))?
                    .key();
                Some((key, effort.clone()?))
            });
            catalog.deal_after(
                crate::entropy::random_seed().ok()?,
                &[],
                &used,
                prior
                    .as_ref()
                    .map(|(model, effort)| crate::sample::Prior { model, effort }),
            )
        }) else {
            let _ = self.records.try_send(record);
            return None;
        };
        let model = draw.model_id()?;
        let effort = draw.effort_id();
        let settings = (model.to_owned(), effort.map(str::to_owned));
        if planned == Some(true) {
            thread.baseline = Some(current);
        }
        thread.selected = Some(settings.clone());
        apply(params, model, effort);
        record.state = State::Requested;
        record = record.with_draw(&draw);
        record.selection.strategy = None;
        record
            .dimensions
            .retain(|dimension| dimension.name != "strategy");
        // A weighted or pooled model is presented with its capsules.
        let catalog = catalog.expect("a draw needs a catalog");
        let models = &catalog.agents[0].models;
        let full: Vec<u32> = models.iter().map(|model| model.capsules).collect();
        let left = catalog.models_left(0, &used);
        let drawn = draw.model_index();
        if let Some(pool) = crate::integrate::model_dimension(
            models
                .iter()
                .map(|model| {
                    model
                        .choice
                        .as_ref()
                        .map_or_else(String::new, |c| c.label.clone())
                })
                .collect(),
            full.clone(),
            left.clone(),
            drawn,
            self.policy.model_deck,
        ) {
            match record
                .dimensions
                .iter_mut()
                .find(|item| item.name == "model")
            {
                Some(slot) => *slot = pool,
                None => record.dimensions.insert(0, pool),
            }
        }
        // The gate that ended the previous draw leads the new one.
        if let Some(gate) = gate {
            record.dimensions.insert(0, gate);
        }
        let pool = self.policy.model_deck.then(|| {
            let keys: Vec<String> = models.iter().map(crate::sample::Model::key).collect();
            let names: Vec<&str> = keys.iter().map(String::as_str).collect();
            crate::sample::capsules_used(&names, &full, &left, drawn)
        });
        let pending = self.pending.get_mut(&id)?;
        pending.record = Some(record);
        pending.fresh = Some(settings.clone());
        pending.sampled = true;
        pending.drawn = Some(settings);
        pending.pool = pool;
        Some(message)
    }

    fn server(&mut self, raw: &str, outbound: &mut Vec<Value>) -> bool {
        let Ok(message) = serde_json::from_str::<Value>(raw) else {
            return false;
        };
        let params = &message["params"];
        let thread = params["threadId"].as_str();
        match message["method"].as_str() {
            Some("thread/started") => {
                self.thread(&params["thread"]);
                self.refresh(outbound);
            }
            Some("thread/closed") => {
                if let Some(id) = thread {
                    self.threads.remove(id);
                }
            }
            Some("thread/settings/updated") => {
                let settings = &params["threadSettings"];
                if let Some(id) = thread
                    && let Some(state) = self.threads.get_mut(id)
                    && state.restoring
                    && state.baseline.as_ref().is_some_and(|(model, effort)| {
                        settings["model"].as_str() == Some(model.as_str())
                            && settings["effort"].as_str() == effort.as_deref()
                    })
                {
                    Self::confirm(state, id, &self.records);
                }
                if let Some(thread) = thread.and_then(|id| self.threads.get_mut(id))
                    && let Some(provider) = params["threadSettings"]["modelProvider"].as_str()
                    && provider != thread.provider
                {
                    thread.provider = provider.to_owned();
                    thread.native = None;
                    thread.selected = None;
                    thread.drawn = None;
                    thread.held = None;
                    // Earlier settings belong to the previous provider.
                    thread.baseline = None;
                    thread.restoring = false;
                    self.refresh(outbound);
                }
            }
            Some("turn/started" | "turn/completed" | "thread/status/changed") => {
                if let Some(thread) = thread.and_then(|id| self.threads.get_mut(id)) {
                    thread.idle =
                        message["method"] == "turn/completed" || params["status"]["type"] == "idle";
                }
                if message["method"] == "turn/completed"
                    && let Some(id) = thread
                {
                    self.restore(id, outbound);
                }
                self.refresh(outbound);
            }
            Some("account/updated") => {
                self.invalidate();
                self.refresh(outbound);
            }
            Some(_) => {}
            None => {
                // The native TUI uses integers and namespaced picker IDs.
                // The relay consumes only replies in its own namespace.
                if let Some(id) = message["id"]
                    .as_str()
                    .filter(|id| id.starts_with("rdd-live-restore-"))
                {
                    self.restored(id, message.get("error").is_none());
                    return true;
                }
                if let Some(id) = message["id"]
                    .as_str()
                    .filter(|id| id.starts_with("rdd-live-inventory-"))
                {
                    if let Some(index) = self.queries.iter().position(|query| query.id == id) {
                        let query = self.queries.swap_remove(index);
                        self.page(query, message["result"].clone(), outbound);
                    }
                    return true;
                }
                if let Some(id) = rpc_id(&message["id"]) {
                    if self.openings.remove(&id) {
                        self.thread(&message["result"]["thread"]);
                        self.refresh(outbound);
                    }
                    self.complete(&id, message.get("error").is_some());
                }
            }
        }
        false
    }

    fn complete(&mut self, id: &str, rejected: bool) {
        if let Some(Pending {
            session,
            record,
            fresh,
            sampled,
            drawn,
            pool,
        }) = self.pending.remove(id)
        {
            if let Some(thread) = self.threads.get_mut(&session) {
                thread.pending = false;
                if rejected {
                    thread.selected = None;
                } else if record.is_some() {
                    // A capsule is spent only by a model draw Codex accepted.
                    if let Some(pool) = pool {
                        thread.models_used = pool;
                    }
                    // Only an accepted request commits or extends a draw.
                    match fresh {
                        Some(settings) => {
                            thread.held = Some(Held {
                                settings,
                                time: Instant::now(),
                                requests: 1,
                                effort_at: 1,
                                overridden: false,
                            });
                        }
                        None => {
                            if let Some(held) = &mut thread.held {
                                held.requests = held.requests.saturating_add(1);
                                if let Some(settings) = &drawn {
                                    held.settings.clone_from(settings);
                                    held.effort_at = held.requests;
                                }
                            }
                        }
                    }
                    if drawn.is_some() {
                        thread.drawn = drawn;
                    }
                    if sampled {
                        match thread.activation {
                            Activation::Once => thread.once_used = true,
                            Activation::Default => self.spent |= self.policy.once,
                            _ => {}
                        }
                    }
                }
            }
            if let Some(mut record) = record {
                if rejected {
                    record.state = State::Unmanaged;
                    record.dimensions.clear();
                    record.selection = journal::Selection::default();
                }
                let _ = self.records.try_send(record);
            }
        }
    }

    fn thread(&mut self, value: &Value) {
        let (Some(id), Some(provider)) = (value["id"].as_str(), value["modelProvider"].as_str())
        else {
            return;
        };
        if !super::valid_id(id)
            || !super::valid_id(provider)
            || value.get("parentThreadId").is_some_and(|id| !id.is_null())
        {
            return;
        }
        // Ephemeral threads, such as the TUI's title request, cannot resume.
        if super::session_id(id) && value["ephemeral"] != true {
            self.last = Some(id.to_owned());
        }
        if self.threads.len() < 128 {
            self.threads.entry(id.to_owned()).or_insert_with(|| Thread {
                provider: provider.to_owned(),
                idle: value["status"]["type"] == "idle",
                pending: false,
                native: None,
                selected: None,
                drawn: None,
                held: None,
                released: false,
                baseline: None,
                activation: Activation::Default,
                once_used: false,
                ephemeral: value["ephemeral"] == true,
                restoring: false,
                models_used: Vec::new(),
            });
        }
    }

    fn invalidate(&mut self) {
        self.inventories.clear();
        self.queries.clear();
    }

    fn refresh(&mut self, outbound: &mut Vec<Value>) {
        let providers: HashSet<_> = self
            .threads
            .values()
            .map(|thread| thread.provider.clone())
            .collect();
        let now = Instant::now();
        self.inventories
            .retain(|provider, inventory| providers.contains(provider) && inventory.expires >= now);
        for provider in providers {
            if self.queries.len() == 16 {
                break;
            }
            if !self.inventories.contains_key(&provider)
                && !self.queries.iter().any(|query| query.provider == provider)
            {
                self.query(
                    Query {
                        id: String::new(),
                        provider,
                        models: Vec::new(),
                        visible: HashSet::new(),
                        cursors: HashSet::new(),
                    },
                    None,
                    outbound,
                );
            }
        }
    }

    fn query(&mut self, mut query: Query, cursor: Option<String>, outbound: &mut Vec<Value>) {
        query.id = format!("rdd-live-inventory-{}", self.next_query);
        self.next_query += 1;
        outbound.push(json!({"id":query.id, "method":"model/list", "params":{
            "modelProvider":query.provider,"includeHidden":false,"limit":100,"cursor":cursor,
        }}));
        self.queries.push(query);
    }

    fn page(&mut self, mut query: Query, value: Value, outbound: &mut Vec<Value>) {
        let catalog = if let Ok(page) = serde_json::from_value::<Page>(value) {
            for entry in page.data.into_iter().filter(|entry| !entry.hidden) {
                let Ok(mut model) = entry.into_model() else {
                    continue;
                };
                if let Some(choice) = &model.choice
                    && query.visible.len() < 4096
                {
                    if model.efforts.is_empty() {
                        query.visible.insert((choice.id.clone(), None));
                    }
                    for effort in &model.efforts {
                        query
                            .visible
                            .insert((choice.id.clone(), Some(effort.id.clone())));
                    }
                }
                if model
                    .choice
                    .as_ref()
                    .is_some_and(|choice| self.allowed.contains(&choice.id))
                    && !query.models.iter().any(|old| {
                        old.choice.as_ref().map(|choice| &choice.id)
                            == model.choice.as_ref().map(|choice| &choice.id)
                    })
                {
                    model.provider = Some(query.provider.clone());
                    query.models.push(model);
                }
            }
            if let Some(cursor) = page.next_cursor {
                if !cursor.is_empty()
                    && cursor.len() <= 1024
                    && query.cursors.len() < 15
                    && query.cursors.insert(cursor.clone())
                {
                    self.query(query, Some(cursor), outbound);
                    return;
                }
                None
            } else {
                self.catalog(std::mem::take(&mut query.models))
            }
        } else {
            None
        };
        let seconds = if catalog.is_some() { 300 } else { 5 };
        self.inventories.insert(
            query.provider,
            Inventory {
                expires: Instant::now() + Duration::from_secs(seconds),
                catalog,
                visible: query.visible,
            },
        );
    }

    fn catalog(&self, mut models: Vec<Model>) -> Option<Catalog> {
        if models.len() != self.allowed.len() {
            return None;
        }
        if let Some(effort) = &self.effort {
            for model in &mut models {
                model.efforts.retain(|choice| &choice.id == effort);
            }
            models.retain(|model| !model.efforts.is_empty());
        }
        for model in &mut models {
            let id = model.choice.as_ref().map(|choice| choice.id.as_str());
            model.capsules = id
                .and_then(|id| self.capsules.get(id))
                .copied()
                .unwrap_or(1);
        }
        if models.is_empty() {
            return None;
        }
        models.sort_by(|a, b| {
            a.choice
                .as_ref()
                .unwrap()
                .id
                .cmp(&b.choice.as_ref().unwrap().id)
        });
        Some(Catalog {
            source: "advertised",
            agents: vec![Agent {
                harness: Some(Harness::Codex),
                source: "advertised",
                models,
            }],
            strategies: builtin_strategies(),
            // Codex lists a model's efforts from least to most.
            effort_policy: self.policy.effort_policy,
        })
    }
}

impl Relay {
    /// After a one-request draw completes, finished or interrupted, set the
    /// thread back to its earlier settings without another model request.
    fn restore(&mut self, id: &str, outbound: &mut Vec<Value>) {
        let (launch_once, spent) = (self.policy.once, self.spent);
        let Some(thread) = self.threads.get_mut(id) else {
            return;
        };
        // App Server cannot unset an effort, so a pair without one waits for
        // the next request.
        if plan(launch_once, spent, thread).is_some()
            || thread.released
            || thread.restoring
            || thread
                .baseline
                .as_ref()
                .is_none_or(|baseline| baseline.1.is_none())
            || thread.selected.is_none()
            || self.restorations.len() >= 16
        {
            return;
        }
        if thread.selected == thread.baseline {
            // The draw landed on the earlier settings; nothing to change.
            Self::confirm(thread, id, &self.records);
            return;
        }
        let baseline = thread.baseline.clone().unwrap_or_default();
        let request = format!("rdd-live-restore-{}", self.next_query);
        self.next_query += 1;
        outbound.push(
            json!({"id": request, "method": "thread/settings/update", "params": {
                "threadId": id, "model": baseline.0, "effort": baseline.1,
            }}),
        );
        thread.restoring = true;
        self.restorations.insert(request, id.to_owned());
    }

    fn restored(&mut self, request: &str, accepted: bool) {
        let Some(id) = self.restorations.remove(request) else {
            return;
        };
        // An accepted update is confirmed only when App Server reports the
        // restored settings. Until then, the next request restores them.
        if !accepted && let Some(thread) = self.threads.get_mut(&id) {
            thread.restoring = false;
        }
    }

    /// The conversation is back on its earlier settings.
    fn confirm(thread: &mut Thread, id: &str, records: &SyncSender<Record>) {
        let Some(baseline) = thread.baseline.take() else {
            return;
        };
        thread.restoring = false;
        thread.released = true;
        // The TUI adopts the restored pair; that is not a native change.
        thread.selected = Some(baseline.clone());
        let mut record = Record::new("codex", Event::Request, State::Native, Instrument::Reels);
        record.session = Some(id.to_owned());
        record.selection.model = Some(baseline.0);
        record.selection.effort = baseline.1;
        let _ = records.try_send(record);
    }

    /// Answer `rdd codex-live control`. A change applies from the next new
    /// user request of the conversation; a running request is left alone.
    fn control(&mut self, request: &Value) -> Value {
        let conversations = |relay: &Self| {
            let mut ids: Vec<String> = relay
                .threads
                .iter()
                .filter(|(_, thread)| !thread.ephemeral)
                .map(|(id, _)| id.clone())
                .collect();
            ids.sort();
            ids
        };
        let action = request["action"].as_str().unwrap_or("status");
        let ids = conversations(self);
        let chosen: Vec<String> = match request["thread"].as_str() {
            Some(id) if ids.iter().any(|known| known == id) => vec![id.to_owned()],
            Some(_) => {
                return json!({"error": "this bridge has no such conversation", "threads": ids});
            }
            None if action == "status" => ids.clone(),
            None if ids.len() == 1 => ids.clone(),
            None => {
                return json!({
                    "error": "name the conversation with --thread",
                    "threads": ids,
                });
            }
        };
        if action != "status" {
            let Some(activation) = Activation::parse(action) else {
                return json!({"error": "use status, on, off, once, or default"});
            };
            for id in &chosen {
                if let Some(thread) = self.threads.get_mut(id) {
                    thread.activation = activation;
                    thread.once_used = false;
                    thread.released = false;
                }
            }
        }
        let threads: Vec<Value> = chosen
            .iter()
            .filter_map(|id| {
                let thread = self.threads.get(id)?;
                let sampling = match plan(self.policy.once, self.spent, thread) {
                    None => "native",
                    Some(true) => "one request",
                    Some(false) => "every request",
                };
                Some(json!({
                    "id": id,
                    "provider": thread.provider,
                    "activation": thread.activation.label(),
                    "next": sampling,
                    "running": !thread.idle,
                    "held": thread.held.as_ref().map(|held| json!({
                        "model": held.settings.0,
                        "effort": held.settings.1,
                        "requests": held.requests,
                    })),
                }))
            })
            .collect();
        json!({
            "pid": std::process::id(),
            "launch": {
                "once": self.policy.once,
                "spent": self.spent,
                "every": self.policy.every,
                "min_interval": self.policy.interval,
                "effort_policy": self.policy.effort_policy,
                "effort_every": self.policy.effort_every,
            },
            "threads": threads,
        })
    }
}

/// Resume a saved conversation with the original bridge options.
fn resume_command(
    thread: &str,
    models: &[String],
    capsules: &[u32],
    effort: Option<&str>,
    policy: Policy,
    native: &[OsString],
) -> String {
    let mut words = vec![
        "rdd".to_owned(),
        "codex-live".to_owned(),
        "--resume".to_owned(),
        quote(thread),
    ];
    for (index, model) in models.iter().enumerate() {
        words.extend(["--model".to_owned(), quote(model)]);
        if let Some(&count) = capsules.get(index).filter(|&&count| count != 1) {
            words.extend(["--capsules".to_owned(), count.to_string()]);
        }
    }
    if policy.model_deck {
        words.push("--model-deck".to_owned());
    }
    if let Some(effort) = effort {
        words.extend(["--effort".to_owned(), quote(effort)]);
    }
    if let Some(every) = policy.every {
        words.extend(["--every".to_owned(), every.to_string()]);
    }
    if policy.interval > 0 {
        words.extend(["--min-interval".to_owned(), policy.interval.to_string()]);
    }
    if policy.once {
        words.push("--once".to_owned());
    }
    if policy.effort_policy != crate::sample::EffortPolicy::Uniform {
        words.extend([
            "--effort-policy".to_owned(),
            policy.effort_policy.name().to_owned(),
        ]);
    }
    if let Some(chance) = policy.redraw_chance {
        words.extend(["--redraw-chance".to_owned(), chance.to_string()]);
    }
    match policy.effort_every {
        Some(1) => words.extend(["--effort-draws".to_owned(), "every_request".to_owned()]),
        Some(every) => words.extend(["--effort-every".to_owned(), every.to_string()]),
        None => {}
    }
    if !native.is_empty() {
        words.push("--".to_owned());
        words.extend(native.iter().map(|arg| quote(&arg.to_string_lossy())));
    }
    words.join(" ")
}

/// Quote a word for a POSIX shell when it needs it.
/// Quote a word for the user's shell: POSIX shells on Unix and PowerShell,
/// which Codex uses by default, on Windows.
fn quote(word: &str) -> String {
    #[cfg(unix)]
    let safe: &[u8] = b"-_./=:,@%+";
    #[cfg(windows)]
    let safe: &[u8] = b"-_./=:,\\";
    if !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || safe.contains(&b))
    {
        word.to_owned()
    } else if cfg!(windows) {
        // PowerShell treats typographic single quotes as quotes too.
        let mut quoted = String::from("'");
        for c in word.chars() {
            if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
                quoted.push(c);
            }
            quoted.push(c);
        }
        quoted.push('\'');
        quoted
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// Write the selected settings into a `turn/start`, including the copy in
/// its default collaboration-mode payload.
fn apply(params: &mut serde_json::Map<String, Value>, model: &str, effort: Option<&str>) {
    params.insert("model".into(), json!(model));
    params.insert("effort".into(), json!(effort));
    if let Some(settings) = params
        .get_mut("collaborationMode")
        .and_then(|mode| mode.get_mut("settings"))
    {
        settings["model"] = json!(model);
        settings["reasoning_effort"] = json!(effort);
    }
}

/// Whether the catalog still offers the held model at all.
fn authorizes_model(catalog: &Catalog, model: &str, required: bool) -> bool {
    !required
        || catalog
            .agents
            .iter()
            .flat_map(|agent| &agent.models)
            .any(|candidate| {
                candidate
                    .choice
                    .as_ref()
                    .is_some_and(|choice| choice.id == model)
            })
}

fn authorizes(catalog: &Catalog, (model, effort): &Settings) -> bool {
    catalog
        .agents
        .iter()
        .flat_map(|agent| &agent.models)
        .any(|candidate| {
            candidate
                .choice
                .as_ref()
                .is_some_and(|choice| &choice.id == model)
                && match effort {
                    Some(effort) => candidate.efforts.iter().any(|choice| &choice.id == effort),
                    None => candidate.efforts.is_empty(),
                }
        })
}

fn rpc_id(value: &Value) -> Option<String> {
    if let Some(number) = value.as_i64() {
        Some(format!("i{number}"))
    } else {
        value
            .as_str()
            .filter(|id| id.len() <= 512)
            .map(|id| format!("s{id}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(id: u64) -> Value {
        json!({"id":id,"method":"turn/start","params":{
            "threadId":"thread-a","turnTrigger":"user","clientUserMessageId":"submission",
            "model":"native","effort":"high","input":[{"type":"text","text":"fixture"}],
            "permissionProfile":{"name":"fixture"},"approvalPolicy":"on-request",
            "collaborationMode":{"mode":"default","settings":{
                "model":"native","reasoning_effort":"high","developer_instructions":"keep"
            }},"futureField":{"keep":true}
        }})
    }

    #[test]
    fn relay_scopes_inventory_and_changes_only_an_independent_user_turn() {
        let (records, receive) = mpsc::sync_channel(8);
        let mut bridge = Relay::new(
            vec!["allowed".into()],
            Some("low".into()),
            Policy::default(),
            records,
        );
        let mut outbound = Vec::new();
        let resume =
            json!({"id":"picker-2-1","method":"thread/resume","params":{"threadId":"thread-a"}});
        assert!(bridge.client(&resume.to_string()).is_none());
        assert!(
            !bridge.server(
                &json!({"id":"picker-2-1","result":{"thread":{
                    "id":"thread-a","modelProvider":"vendor","status":{"type":"idle"}
                }}})
                .to_string(),
                &mut outbound
            )
        );
        let query = outbound.pop().unwrap();
        assert_eq!(query["params"]["modelProvider"], "vendor");
        assert!(
            bridge.server(
                &json!({"id":query["id"],"result":{"data":[
            {"model":"allowed","displayName":"Allowed","hidden":false,
             "supportedReasoningEfforts":[{"reasoningEffort":"low"}],"defaultReasoningEffort":"low"}
        ],"nextCursor":null}})
                .to_string(),
                &mut outbound
            )
        );

        let first = turn(3);
        let mut expected = first.clone();
        expected["params"]["model"] = json!("allowed");
        expected["params"]["effort"] = json!("low");
        expected["params"]["collaborationMode"]["settings"]["model"] = json!("allowed");
        expected["params"]["collaborationMode"]["settings"]["reasoning_effort"] = json!("low");
        assert_eq!(bridge.client(&first.to_string()), Some(expected));
        for message in [
            turn(4),
            json!({"method":"turn/steer","id":5,"params":{"threadId":"thread-a"}}),
            json!({"method":"turn/interrupt","id":6,"params":{"threadId":"thread-a"}}),
            json!({"id":7,"result":{"decision":"decline"}}),
        ] {
            assert!(bridge.client(&message.to_string()).is_none());
        }
        assert!(receive.try_recv().is_err());
        let approval = r#"{"id":7,"method":"item/commandExecution/requestApproval","params":{}}"#;
        assert!(!bridge.server(approval, &mut outbound));
        assert!(!bridge.server(
            r#"{"id":3,"result":{"turn":{"id":"turn-a"}}}"#,
            &mut outbound
        ));
        assert_eq!(
            receive.try_recv().unwrap().selection.model.as_deref(),
            Some("allowed")
        );

        assert!(!bridge.server(r#"{"method":"account/updated","params":{}}"#, &mut outbound));
        let missing_catalog = turn(8);
        assert!(bridge.client(&missing_catalog.to_string()).is_none());
        assert_eq!(receive.try_recv().unwrap().state, State::Unmanaged);
    }

    /// A bridge with one idle thread whose provider offers two allowed models.
    fn ready(policy: Policy) -> (Relay, mpsc::Receiver<Record>) {
        ready_with(policy, HashMap::new())
    }

    fn ready_with(
        policy: Policy,
        capsules: HashMap<String, u32>,
    ) -> (Relay, mpsc::Receiver<Record>) {
        let (records, receive) = mpsc::sync_channel(32);
        let mut bridge =
            Relay::new(vec!["a".into(), "b".into()], None, policy, records).with_capsules(capsules);
        let mut outbound = Vec::new();
        bridge.client(&json!({"id":1,"method":"thread/start","params":{}}).to_string());
        bridge.server(
            &json!({"id":1,"result":{"thread":{
                "id":"thread-a","modelProvider":"vendor","status":{"type":"idle"}
            }}})
            .to_string(),
            &mut outbound,
        );
        let query = outbound.pop().unwrap();
        let entry = |id: &str| {
            json!({"model":id,"displayName":id,"hidden":false,
            "supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"high"}],
            "defaultReasoningEffort":"low"})
        };
        bridge.server(
            &json!({"id":query["id"],"result":{"data":[entry("a"),entry("b")],"nextCursor":null}})
                .to_string(),
            &mut outbound,
        );
        (bridge, receive)
    }

    /// Submit one user turn and let Codex accept or reject it. Returns the
    /// settings that reached the server.
    fn submit(bridge: &mut Relay, id: u64, native: (&str, &str), accept: bool) -> (String, String) {
        let mut message = turn(id);
        message["params"]["model"] = json!(native.0);
        message["params"]["effort"] = json!(native.1);
        let sent = bridge.client(&message.to_string()).unwrap_or(message);
        let reply = if accept {
            json!({"id":id,"result":{"turn":{"id":format!("turn-{id}")}}})
        } else {
            json!({"id":id,"error":{"code":-32600,"message":"rejected"}})
        };
        bridge.server(&reply.to_string(), &mut Vec::new());
        (
            sent["params"]["model"].as_str().unwrap().to_owned(),
            sent["params"]["effort"].as_str().unwrap().to_owned(),
        )
    }

    #[test]
    fn the_resume_hint_names_the_conversation_and_repeats_the_options() {
        let (records, _receive) = mpsc::sync_channel(8);
        let mut bridge = Relay::new(vec!["a".into()], None, Policy::default(), records);
        let mut outbound = Vec::new();
        let main = "01a2341e-53e5-7cf3-b16d-e5aec9ea4ad7";
        for (id, ephemeral) in [
            (main, false),
            ("01a2341e-5f80-7fe1-8711-72649101a771", true),
        ] {
            bridge.server(
                &json!({"method":"thread/started","params":{"thread":{
                    "id":id,"modelProvider":"vendor","ephemeral":ephemeral,
                    "parentThreadId":null,"status":{"type":"idle"}
                }}})
                .to_string(),
                &mut outbound,
            );
        }
        assert_eq!(bridge.last.as_deref(), Some(main));
        let policy = Policy {
            every: Some(2),
            interval: 60,
            model_deck: true,
            ..Policy::default()
        };
        assert_eq!(
            resume_command(
                main,
                &["a".into(), "b c".into()],
                &[1, 3],
                Some("high"),
                policy,
                &["--config".into(), "model_provider=\"it's\"".into()]
            ),
            if cfg!(windows) {
                format!(
                    "rdd codex-live --resume {main} --model a --model 'b c' --capsules 3 --model-deck --effort high --every 2 --min-interval 60 -- --config 'model_provider=\"it''s\"'"
                )
            } else {
                format!(
                    "rdd codex-live --resume {main} --model a --model 'b c' --capsules 3 --model-deck --effort high --every 2 --min-interval 60 -- --config 'model_provider=\"it'\\''s\"'"
                )
            }
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_resume_hints_quote_for_powershell() {
        assert_eq!(quote(r"C:\work\rdd"), r"C:\work\rdd");
        assert_eq!(
            quote(r"C:\work\Native 작업 tree"),
            r"'C:\work\Native 작업 tree'"
        );
        assert_eq!(quote("it\u{2019}s $HOME"), "'it\u{2019}\u{2019}s $HOME'");
    }

    #[test]
    fn control_pauses_arms_and_restores_a_conversation_at_its_next_request() {
        let (mut bridge, receive) = ready(Policy::default());
        let status = bridge.control(&json!({"action":"status"}));
        assert_eq!(status["threads"][0]["next"], "every request");

        // Paused: the request keeps its native settings, said once.
        let paused = bridge.control(&json!({"action":"off"}));
        assert_eq!(paused["threads"][0]["activation"], "off");
        assert_eq!(
            submit(&mut bridge, 10, ("a", "high"), true),
            ("a".into(), "high".into())
        );
        assert_eq!(receive.try_recv().unwrap().state, State::Native);
        submit(&mut bridge, 11, ("a", "high"), true);
        assert!(receive.try_recv().is_err());

        // Armed for one request, then restored as with --once.
        bridge.control(&json!({"action":"once"}));
        let drawn = submit(&mut bridge, 12, ("a", "high"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
        let native = (drawn.0.as_str(), drawn.1.as_str());
        assert_eq!(
            submit(&mut bridge, 13, native, true),
            ("a".into(), "high".into())
        );
        assert_eq!(receive.try_recv().unwrap().state, State::Native);

        // Back to the launch options: every request samples again.
        bridge.control(&json!({"action":"default"}));
        submit(&mut bridge, 14, ("a", "high"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
        assert!(bridge.control(&json!({"action":"spin"}))["error"].is_string());
    }

    #[test]
    fn control_names_a_conversation_when_several_are_open() {
        let (mut bridge, _receive) = ready(Policy::default());
        let mut outbound = Vec::new();
        for (id, ephemeral) in [
            ("01a2341e-53e5-7cf3-b16d-e5aec9ea4ad7", false),
            ("01a2341e-5f80-7fe1-8711-72649101a771", true),
        ] {
            bridge.server(
                &json!({"method":"thread/started","params":{"thread":{
                    "id":id,"modelProvider":"vendor","ephemeral":ephemeral,"status":{"type":"idle"}
                }}})
                .to_string(),
                &mut outbound,
            );
        }
        // The title thread is not a conversation.
        assert_eq!(
            bridge.control(&json!({}))["threads"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let ambiguous = bridge.control(&json!({"action":"off"}));
        assert!(ambiguous["error"].is_string());
        let chosen = bridge
            .control(&json!({"action":"off","thread":"01a2341e-53e5-7cf3-b16d-e5aec9ea4ad7"}));
        assert_eq!(chosen["threads"][0]["activation"], "off");
        assert_eq!(bridge.threads["thread-a"].activation, Activation::Default);
        assert!(bridge.control(&json!({"action":"on","thread":"missing"}))["error"].is_string());
    }

    #[test]
    fn a_one_request_draw_is_restored_when_its_turn_completes() {
        // A draw that lands on the earlier pair needs no restoration.
        let (mut bridge, mut receive, mut drawn);
        loop {
            (bridge, receive) = ready(Policy {
                once: true,
                ..Policy::default()
            });
            drawn = submit(&mut bridge, 10, ("a", "high"), true);
            assert_eq!(receive.try_recv().unwrap().state, State::Requested);
            if drawn != ("a".to_owned(), "high".to_owned()) {
                break;
            }
        }
        let mut outbound = Vec::new();
        let completed = json!({"method":"turn/completed","params":{"threadId":"thread-a"}});
        bridge.server(&completed.to_string(), &mut outbound);
        let update = outbound
            .iter()
            .find(|message| message["method"] == "thread/settings/update")
            .unwrap()
            .clone();
        assert_eq!(update["params"]["model"], "a");
        assert_eq!(update["params"]["effort"], "high");
        // Nothing is recorded until App Server reports the restored settings.
        let reply = json!({"id": update["id"], "result": {}});
        assert!(bridge.server(&reply.to_string(), &mut Vec::new()));
        assert!(receive.try_recv().is_err());
        let updated = json!({"method":"thread/settings/updated","params":{"threadId":"thread-a",
            "threadSettings":{"model":"a","effort":"high","modelProvider":"vendor"}}});
        bridge.server(&updated.to_string(), &mut Vec::new());
        let record = receive.try_recv().unwrap();
        assert_eq!(record.state, State::Native);
        assert_eq!(record.selection.model.as_deref(), Some("a"));
        // The TUI then sends the restored pair itself.
        assert_eq!(
            submit(&mut bridge, 11, ("a", "high"), true),
            ("a".into(), "high".into())
        );
        assert!(receive.try_recv().is_err());

        // Accepted but never applied: the next request restores instead.
        let (mut bridge, mut receive) = ready(Policy {
            once: true,
            ..Policy::default()
        });
        let drawn = loop {
            let drawn = submit(&mut bridge, 20, ("a", "high"), true);
            receive.try_recv().unwrap();
            if drawn != ("a".to_owned(), "high".to_owned()) {
                break drawn;
            }
            // The draw matched the earlier pair; nothing to restore. Try again.
            let (fresh, again) = ready(Policy {
                once: true,
                ..Policy::default()
            });
            (bridge, receive) = (fresh, again);
        };
        let mut outbound = Vec::new();
        bridge.server(&completed.to_string(), &mut outbound);
        let update = outbound
            .iter()
            .find(|m| m["method"] == "thread/settings/update")
            .unwrap();
        bridge.server(
            &json!({"id": update["id"], "result": {}}).to_string(),
            &mut Vec::new(),
        );
        let native = (drawn.0.as_str(), drawn.1.as_str());
        assert_eq!(
            submit(&mut bridge, 21, native, true),
            ("a".into(), "high".into())
        );
        assert_eq!(receive.try_recv().unwrap().state, State::Native);
        let _ = drawn;

        // A native change during the request cancels the restoration.
        let (mut bridge, receive) = ready(Policy {
            once: true,
            ..Policy::default()
        });
        submit(&mut bridge, 10, ("a", "high"), true);
        receive.try_recv().unwrap();
        bridge.client(
            &json!({"id":12,"method":"thread/settings/update",
                "params":{"threadId":"thread-a","model":"b"}})
            .to_string(),
        );
        let mut outbound = Vec::new();
        bridge.server(&completed.to_string(), &mut outbound);
        assert!(
            outbound
                .iter()
                .all(|message| message["method"] != "thread/settings/update")
        );
    }

    #[test]
    fn control_never_retargets_because_a_bridge_is_silent() {
        let bridge = |socket: &str, ids: &[&str]| {
            let threads: Vec<Value> = ids.iter().map(|id| json!({"id": id})).collect();
            (socket.to_owned(), json!({"threads": threads}))
        };
        let one = [bridge("a.sock", &["t1", "t2"])];
        assert_eq!(target(&one, 0, None), Ok("a.sock"));
        assert_eq!(target(&one, 0, Some("t2")), Ok("a.sock"));
        // Another bridge is alive but silent: an unnamed change is refused,
        // a named one goes only to the bridge that reports it.
        assert!(target(&one, 1, None).is_err());
        assert_eq!(target(&one, 1, Some("t1")), Ok("a.sock"));
        let missing = target(&one, 1, Some("t9")).unwrap_err();
        assert!(missing.contains("did not answer"), "{missing}");
        // One conversation resumed in two bridges is ambiguous.
        let two = [bridge("a.sock", &["t1"]), bridge("b.sock", &["t1", "t3"])];
        assert!(
            target(&two, 0, Some("t1"))
                .unwrap_err()
                .contains("2 bridges")
        );
        assert_eq!(target(&two, 0, Some("t3")), Ok("b.sock"));
        assert!(target(&two, 0, None).is_err());
    }

    #[test]
    fn a_held_codex_model_draws_its_effort_at_every_turn() {
        let policy = Policy {
            every: Some(0),
            effort_every: Some(1),
            ..Policy::default()
        };
        let (mut bridge, receive) = ready(policy);
        let (model, _) = submit(&mut bridge, 10, ("native", "high"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
        let mut efforts = std::collections::BTreeSet::new();
        for id in 11..40 {
            let (kept, effort) = submit(&mut bridge, id, ("native", "high"), true);
            assert_eq!(kept, model);
            let record = receive.try_recv().unwrap();
            // A fresh effort for the held model: only the effort is drawn.
            assert_eq!(record.state, State::Requested);
            assert_eq!(record.dimensions.len(), 1);
            assert_eq!(record.dimensions[0].name, "effort");
            assert_eq!(record.selection.effort.as_deref(), Some(effort.as_str()));
            efforts.insert(effort);
        }
        assert_eq!(efforts.len(), 2);
    }

    #[test]
    fn arming_once_starts_a_new_draw_even_during_a_commitment() {
        let (mut bridge, receive) = ready(Policy {
            every: Some(0),
            ..Policy::default()
        });
        let first = submit(&mut bridge, 10, ("native", "high"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
        bridge.control(&json!({"action":"once", "thread":"thread-a"}));
        submit(&mut bridge, 11, (&first.0, &first.1), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
        assert_eq!(
            bridge.threads["thread-a"].baseline.as_ref(),
            Some(&(first.0, Some(first.1)))
        );
    }

    #[test]
    fn an_effort_hold_counts_accepted_requests_and_keeps_the_new_effort() {
        let (mut bridge, receive) = ready(Policy {
            every: Some(0),
            effort_every: Some(2),
            effort_policy: crate::sample::EffortPolicy::Walk,
            ..Policy::default()
        });
        let first = submit(&mut bridge, 10, ("native", "high"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
        let second = submit(&mut bridge, 11, (&first.0, &first.1), true);
        assert_eq!(second, first);
        assert_eq!(receive.try_recv().unwrap().state, State::Held);

        submit(&mut bridge, 12, (&first.0, &first.1), false);
        assert_eq!(receive.try_recv().unwrap().state, State::Unmanaged);
        assert_eq!(
            bridge.threads["thread-a"].held.as_ref().unwrap().effort_at,
            1
        );

        let third = submit(&mut bridge, 13, (&first.0, &first.1), true);
        let decision = receive.try_recv().unwrap();
        assert_eq!(third.0, first.0);
        assert_eq!(decision.dimensions.len(), 1);
        assert_eq!(decision.dimensions[0].name, "effort");
        assert!(decision.dimensions[0].walk().is_some());
        let fourth = submit(&mut bridge, 14, (&third.0, &third.1), true);
        assert_eq!(fourth, third);
        assert_eq!(receive.try_recv().unwrap().state, State::Held);

        submit(&mut bridge, 15, (&fourth.0, &fourth.1), true);
        let fifth = receive.try_recv().unwrap();
        assert_eq!(
            fifth.dimensions[0].from,
            ["low", "high"].iter().position(|e| *e == fourth.1)
        );
    }

    #[test]
    fn a_codex_walk_steps_from_the_thread_previous_effort() {
        for every in [Some(0), None] {
            let policy = Policy {
                every,
                effort_every: every.map(|_| 1),
                effort_policy: crate::sample::EffortPolicy::Walk,
                ..Policy::default()
            };
            let (mut bridge, receive) = ready(policy);
            let mut previous = submit(&mut bridge, 10, ("native", "high"), true);
            let _ = receive.try_recv();
            let mut walked = 0;
            for id in 11..60 {
                let now = submit(&mut bridge, id, ("native", "high"), true);
                let record = receive.try_recv().unwrap();
                let effort = record
                    .dimensions
                    .iter()
                    .find(|dimension| dimension.name == "effort")
                    .unwrap();
                if now.0 == previous.0 {
                    // The same model: one coin step from where it stood.
                    let from = ["low", "high"].iter().position(|e| *e == previous.1);
                    assert_eq!(effort.from, from, "{every:?}");
                    assert!(effort.walk().is_some(), "{effort:?}");
                    walked += 1;
                } else {
                    // Another model starts from an even draw.
                    assert!(effort.from.is_none() && effort.path.is_none());
                }
                previous = now;
            }
            assert!(walked > 10, "{every:?}");
        }
    }

    #[test]
    fn a_walk_continues_from_the_last_committed_draw_only() {
        let walk = Policy {
            effort_policy: crate::sample::EffortPolicy::Walk,
            ..Policy::default()
        };
        let effort_of = |record: &Record| {
            record
                .dimensions
                .iter()
                .find(|dimension| dimension.name == "effort")
                .cloned()
        };
        let index = |effort: &str| ["low", "high"].iter().position(|e| *e == effort);
        for _ in 0..40 {
            let (mut bridge, receive) = ready(walk);
            // A committed draw, then a proposal Codex rejects.
            let committed = submit(&mut bridge, 10, ("native", "high"), true);
            let _ = receive.try_recv();
            let _ = submit(&mut bridge, 11, (&committed.0, &committed.1), false);
            assert_eq!(receive.try_recv().unwrap().state, State::Unmanaged);
            // The rejected proposal neither advanced nor erased the walk.
            let next = submit(&mut bridge, 12, (&committed.0, &committed.1), true);
            let record = receive.try_recv().unwrap();
            let effort = effort_of(&record).unwrap();
            if next.0 == committed.0 {
                assert_eq!(effort.from, index(&committed.1), "{record:?}");
            }

            // A native effort change between requests is not a step either.
            let (mut bridge, receive) = ready(walk);
            let committed = submit(&mut bridge, 10, ("native", "high"), true);
            let _ = receive.try_recv();
            let other = if committed.1 == "low" { "high" } else { "low" };
            // Codex keeps a native change for at least the next request.
            let _ = submit(&mut bridge, 11, (&committed.0, other), true);
            assert_eq!(receive.try_recv().unwrap().state, State::Overridden);
            let next = submit(&mut bridge, 12, (&committed.0, other), true);
            let record = receive.try_recv().unwrap();
            if next.0 == committed.0 {
                assert_eq!(
                    effort_of(&record).unwrap().from,
                    index(&committed.1),
                    "{record:?}"
                );
            }
        }
    }

    #[test]
    fn a_renewal_gate_decides_each_request_after_the_first() {
        let policy = Policy {
            redraw_chance: Some(50),
            ..Policy::default()
        };
        let (mut bridge, receive) = ready(policy);
        let first = submit(&mut bridge, 10, ("native", "high"), true);
        let record = receive.try_recv().unwrap();
        assert!(
            record
                .dimensions
                .iter()
                .all(|dimension| dimension.name != "renewal")
        );
        let (mut kept, mut redrawn) = (0, 0);
        let mut held = first;
        for id in 11..70 {
            let sent = submit(&mut bridge, id, (&held.0, &held.1), true);
            let record = receive.try_recv().unwrap();
            let gate = record.dimensions[0].clone();
            let (face, chance) = gate.gate().expect("a consistent gate");
            assert_eq!(chance, 50);
            if face <= 50 {
                redrawn += 1;
            } else {
                // Kept: the same settings, recorded as the gate's decision.
                assert_eq!(sent, held);
                assert_eq!(record.dimensions.len(), 1);
                kept += 1;
            }
            held = sent;
        }
        assert!(kept > 10 && redrawn > 10, "kept {kept}, redrawn {redrawn}");
    }

    #[test]
    fn a_codex_model_deck_deals_each_cycle_and_spends_only_accepted_draws() {
        let policy = Policy {
            model_deck: true,
            ..Policy::default()
        };
        let capsules = HashMap::from([("a".to_owned(), 2), ("b".to_owned(), 1)]);
        let (mut bridge, receive) = ready_with(policy, capsules);
        let mut dealt = Vec::new();
        let mut id = 10;
        while dealt.len() < 9 {
            // A rejected proposal leaves the pool as it was.
            let before = bridge.threads["thread-a"].models_used.clone();
            let _ = submit(&mut bridge, id, ("native", "high"), false);
            let _ = receive.try_recv();
            assert_eq!(bridge.threads["thread-a"].models_used, before);
            id += 1;
            let (model, _) = submit(&mut bridge, id, ("native", "high"), true);
            let record = receive.try_recv().unwrap();
            let pool = record
                .dimensions
                .iter()
                .find(|dimension| dimension.name == "model")
                .unwrap();
            assert_eq!(pool.capsules.as_deref(), Some(&[2, 1][..]), "{record:?}");
            dealt.push(model);
            id += 1;
        }
        for cycle in dealt.chunks(3) {
            let mut cycle = cycle.to_vec();
            cycle.sort();
            assert_eq!(cycle, ["a", "a", "b"], "{dealt:?}");
        }
    }

    #[test]
    fn a_draw_is_held_for_the_configured_number_of_requests() {
        let policy = Policy {
            every: Some(3),
            ..Policy::default()
        };
        let (mut bridge, receive) = ready(policy);
        let first = submit(&mut bridge, 10, ("native", "high"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
        for id in [11, 12] {
            assert_eq!(submit(&mut bridge, id, ("native", "high"), true), first);
            let record = receive.try_recv().unwrap();
            assert_eq!(record.state, State::Held);
            assert_eq!(record.selection.model.as_deref(), Some(first.0.as_str()));
            assert!(record.dimensions.is_empty());
        }
        submit(&mut bridge, 13, ("native", "high"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
    }

    #[test]
    fn only_an_accepted_request_commits_a_draw() {
        let policy = Policy {
            every: Some(0),
            ..Policy::default()
        };
        let (mut bridge, receive) = ready(policy);
        submit(&mut bridge, 10, ("native", "high"), false);
        assert_eq!(receive.try_recv().unwrap().state, State::Unmanaged);
        submit(&mut bridge, 11, ("native", "high"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
        submit(&mut bridge, 12, ("native", "high"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Held);
    }

    #[test]
    fn a_native_change_stays_for_the_rest_of_the_hold() {
        // Held for the session: the native choice stays.
        let policy = Policy {
            every: Some(0),
            ..Policy::default()
        };
        let (mut bridge, receive) = ready(policy);
        submit(&mut bridge, 10, ("native", "high"), true);
        receive.try_recv().unwrap();
        for id in 11..14 {
            assert_eq!(
                submit(&mut bridge, id, ("picked", "low"), true),
                ("picked".into(), "low".into())
            );
            assert_eq!(receive.try_recv().unwrap().state, State::Overridden);
        }
        // Held for two requests: the next draw comes when the hold ends.
        let policy = Policy {
            every: Some(2),
            ..Policy::default()
        };
        let (mut bridge, receive) = ready(policy);
        submit(&mut bridge, 10, ("native", "high"), true);
        receive.try_recv().unwrap();
        submit(&mut bridge, 11, ("picked", "low"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Overridden);
        submit(&mut bridge, 12, ("picked", "low"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
        // Without a hold, the native choice lasts one request.
        let (mut bridge, receive) = ready(Policy::default());
        submit(&mut bridge, 10, ("native", "high"), true);
        receive.try_recv().unwrap();
        submit(&mut bridge, 11, ("picked", "low"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Overridden);
        submit(&mut bridge, 12, ("picked", "low"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
    }

    #[test]
    fn a_held_draw_lapses_when_the_catalog_no_longer_offers_it() {
        let policy = Policy {
            every: Some(0),
            ..Policy::default()
        };
        let (mut bridge, receive) = ready(policy);
        let (model, _) = submit(&mut bridge, 10, ("native", "high"), true);
        receive.try_recv().unwrap();
        // The provider stops offering the held model.
        let thread = bridge.threads.get_mut("thread-a").unwrap();
        thread.held.as_mut().unwrap().settings.0 = format!("{model}-retired");
        let (redrawn, _) = submit(&mut bridge, 11, ("native", "high"), true);
        assert!(redrawn == "a" || redrawn == "b");
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
    }

    #[test]
    fn one_request_activation_restores_the_earlier_settings() {
        let policy = Policy {
            once: true,
            ..Policy::default()
        };
        let (mut bridge, receive) = ready(policy);
        submit(&mut bridge, 10, ("a", "high"), false);
        assert_eq!(receive.try_recv().unwrap().state, State::Unmanaged);
        let drawn = submit(&mut bridge, 11, ("a", "high"), true);
        assert_eq!(receive.try_recv().unwrap().state, State::Requested);
        // The TUI adopts the drawn settings, which RDD then restores once.
        let native = (drawn.0.as_str(), drawn.1.as_str());
        assert_eq!(
            submit(&mut bridge, 12, native, true),
            ("a".into(), "high".into())
        );
        let record = receive.try_recv().unwrap();
        assert_eq!(record.state, State::Native);
        assert_eq!(record.selection.model.as_deref(), Some("a"));
        assert_eq!(
            submit(&mut bridge, 13, ("a", "high"), true),
            ("a".into(), "high".into())
        );
        assert!(receive.try_recv().is_err());
    }

    #[test]
    fn one_request_activation_keeps_a_later_native_choice() {
        let policy = Policy {
            once: true,
            ..Policy::default()
        };
        let (mut bridge, receive) = ready(policy);
        let (drawn, _) = submit(&mut bridge, 10, ("a", "high"), true);
        receive.try_recv().unwrap();
        let picked = if drawn == "a" { "b" } else { "a" };
        assert_eq!(
            submit(&mut bridge, 11, (picked, "low"), true),
            (picked.into(), "low".into())
        );
        let record = receive.try_recv().unwrap();
        assert_eq!(record.state, State::Native);
        assert!(record.selection.model.is_none());
    }

    #[test]
    fn one_request_activation_does_not_restore_an_unlisted_model() {
        let policy = Policy {
            once: true,
            ..Policy::default()
        };
        let (mut bridge, receive) = ready(policy);
        let drawn = submit(&mut bridge, 10, ("retired", "high"), true);
        receive.try_recv().unwrap();
        let native = (drawn.0.as_str(), drawn.1.as_str());
        assert_eq!(submit(&mut bridge, 11, native, true), drawn);
        assert_eq!(receive.try_recv().unwrap().state, State::Native);
    }
}
