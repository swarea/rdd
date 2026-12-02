//! Opt-in relay for the native Codex 0.172.0 TUI and a private App Server.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::{Error as WsError, Message, WebSocket};
use tungstenite::{client::client_with_config, protocol::WebSocketConfig};

use crate::interrupt::Interrupts;
use crate::journal::{self, Event, Instrument, Record, State};
use crate::sample::{Agent, Catalog, Harness, Model, builtin_strategies};

use super::{Forwarded, LivePolicy as Policy, codex::Page, invalid};

const VERSION: &str = "codex-cli 0.172.0";
const SETUP: Duration = Duration::from_secs(8);
/// A first App Server start can migrate its state before it listens.
const STARTUP: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(12);
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

pub fn run(
    models: Vec<String>,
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
    let version = Command::new(&program).arg("--version").output()?;
    if !version.status.success() || String::from_utf8_lossy(&version.stdout).trim() != VERSION {
        return Err(invalid(format!("codex-live requires {VERSION}")));
    }
    let directory = tempfile::Builder::new().prefix("rdd-").tempdir()?;
    let server_path = directory.path().join("server.sock");
    let client_path = directory.path().join("client.sock");
    let listener = UnixListener::bind(&client_path)?;
    listener.set_nonblocking(true)?;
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
    let mut server = Process(start.process_group(0).spawn()?, true);
    let upstream = wait_socket(&mut server.0, &interrupts, Some(STARTUP), || {
        UnixStream::connect(&server_path)
    })?;
    upstream.set_read_timeout(Some(SETUP))?;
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
    let mut tui = Process(start.spawn()?, false);
    // The TUI may first ask about onboarding or trust, so wait while it runs.
    let downstream = wait_socket(&mut tui.0, &interrupts, None, || {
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
    let again = again(&models, effort.as_deref(), policy, &native);
    let mut state = Relay::new(models, effort, policy, records);
    let relayed = relay(
        &mut upstream,
        &mut downstream,
        &mut state,
        &mut tui.0,
        &interrupts,
    );
    let _ = downstream.close(None);
    drop(downstream);
    let _ = upstream.close(None);
    drop(upstream);
    // Closing the connection lets the native TUI unwind its terminal.
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Some(status) = tui.0.try_wait()? {
            // Codex suggests reconnecting to this bridge's socket, which is
            // gone once it closes. Name the command that resumes through RDD.
            if let Some(thread) = &state.last {
                let _ = writeln!(
                    io::stderr(),
                    "To continue with RDD, run: {again} --resume {thread}"
                );
            }
            return relayed.map(|()| {
                interrupts.status().map_or_else(
                    || {
                        status
                            .code()
                            .unwrap_or_else(|| 128 + status.signal().unwrap_or(1))
                    },
                    i32::from,
                )
            });
        }
        std::thread::sleep(POLL);
    }
    relayed.and(Err(io::Error::other(
        "Codex TUI did not exit after disconnecting",
    )))
}

fn wait_socket(
    child: &mut Child,
    interrupts: &Interrupts,
    limit: Option<Duration>,
    mut connect: impl FnMut() -> io::Result<UnixStream>,
) -> io::Result<UnixStream> {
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
    server: &mut WebSocket<UnixStream>,
    tui: &mut WebSocket<UnixStream>,
    state: &mut Relay,
    child: &mut Child,
    interrupts: &Interrupts,
) -> io::Result<()> {
    while interrupts.status().is_none() && child.try_wait()?.is_none() {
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
            Read::Idle if idle => {
                let mut fds = [
                    poll_fd(tui.get_ref(), libc::POLLIN),
                    poll_fd(server.get_ref(), libc::POLLIN),
                ];
                poll(&mut fds, 40)?;
            }
            Read::Idle => {}
        }
    }
    Ok(())
}

enum Read {
    Text(tungstenite::Utf8Bytes),
    Binary(Message),
    Idle,
    Closed,
}

fn read(socket: &mut WebSocket<UnixStream>) -> io::Result<Read> {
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

fn send(socket: &mut WebSocket<UnixStream>, message: Message) -> io::Result<()> {
    let mut written = socket.send(message);
    let deadline = Instant::now() + Duration::from_secs(2);
    while matches!(&written, Err(WsError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock)
        && Instant::now() < deadline
    {
        // Tungstenite retains the partially sent frame until flush succeeds.
        poll(&mut [poll_fd(socket.get_ref(), libc::POLLOUT)], 40)?;
        written = socket.flush();
    }
    written.map_err(|_| io::Error::other("Codex connection stopped accepting messages"))
}

fn poll_fd(stream: &UnixStream, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd: stream.as_raw_fd(),
        events,
        revents: 0,
    }
}

fn poll(fds: &mut [libc::pollfd], timeout_ms: libc::c_int) -> io::Result<()> {
    // The slice contains live descriptors and remains valid for the call.
    if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}

struct Process(Child, bool);

impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_some() {
            return;
        }
        if self.1 {
            // The App Server is the leader of a group created by this invocation.
            unsafe { libc::kill(-(self.0.id() as libc::pid_t), libc::SIGTERM) };
            for _ in 0..20 {
                if self.0.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(POLL);
            }
            unsafe { libc::kill(-(self.0.id() as libc::pid_t), libc::SIGKILL) };
        } else {
            let _ = self.0.kill();
            let _ = io::stderr().write_all(b"\x1b[?2026l\x1b[?2004l\x1b[?1049l\x1b[?25h");
        }
        let _ = self.0.wait();
    }
}

struct Terminal(Option<libc::termios>);

impl Terminal {
    fn capture() -> Self {
        let mut state = std::mem::MaybeUninit::uninit();
        // stdin belongs to the same terminal as the native TUI.
        Self(unsafe {
            (libc::tcgetattr(libc::STDIN_FILENO, state.as_mut_ptr()) == 0)
                .then(|| state.assume_init())
        })
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Some(state) = &self.0 {
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, state) };
        }
    }
}

type Settings = (String, Option<String>);

struct Thread {
    provider: String,
    idle: bool,
    pending: bool,
    native: Option<Settings>,
    selected: Option<Settings>,
    /// The accepted draw that later requests of this thread may keep.
    held: Option<Held>,
    /// The thread has been told that its requests are native again.
    released: bool,
    /// Native settings before a one-request draw, restored afterwards.
    baseline: Option<Settings>,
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
}

/// A rewritten `turn/start` awaiting Codex's answer.
struct Pending {
    session: String,
    record: Option<Record>,
    /// A fresh draw to commit, or `None` when the request kept the held one.
    fresh: Option<Settings>,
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
}

impl Relay {
    fn new(
        allowed: Vec<String>,
        effort: Option<String>,
        policy: Policy,
        records: SyncSender<Record>,
    ) -> Self {
        Self {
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
        }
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
        if self.spent {
            // Codex keeps a turn's settings for the thread, so the draw would
            // otherwise outlive its one request. Restore the earlier settings
            // unless they were changed natively or are no longer offered.
            let untouched = thread.selected.take().as_ref() == Some(&current);
            let restore = thread.baseline.take().filter(|baseline| {
                untouched && inventory.is_some_and(|inventory| inventory.visible.contains(baseline))
            });
            thread.held = None;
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
            record.selection.model = Some(model);
            record.selection.effort = effort;
            self.pending.get_mut(&id)?.record = Some(record);
            return Some(message);
        }
        if native_override {
            // A native choice also ends the held draw.
            thread.held = None;
            record.state = State::Overridden;
            let _ = self.records.try_send(record);
            return None;
        }
        let catalog = inventory.and_then(|inventory| inventory.catalog.as_ref());
        // A held draw stays while the policy holds it and the current
        // catalog still authorizes it.
        if let (Some(held), Some(catalog)) = (&thread.held, catalog)
            && crate::integrate::holds(
                self.policy.every,
                self.policy.interval,
                Some(held.requests),
                Some(held.time.elapsed().as_secs_f64()),
            )
            && authorizes(catalog, &held.settings)
        {
            let (model, effort) = held.settings.clone();
            apply(params, &model, effort.as_deref());
            record.state = State::Held;
            record.selection.model = Some(model.clone());
            record.selection.effort = effort.clone();
            thread.selected = Some((model, effort));
            self.pending.get_mut(&id)?.record = Some(record);
            return Some(message);
        }
        let Some(draw) =
            catalog.and_then(|catalog| catalog.sample(crate::entropy::random_seed().ok()?))
        else {
            let _ = self.records.try_send(record);
            return None;
        };
        let model = draw.model_id()?;
        let effort = draw.effort_id();
        let settings = (model.to_owned(), effort.map(str::to_owned));
        if self.policy.once {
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
        let pending = self.pending.get_mut(&id)?;
        pending.record = Some(record);
        pending.fresh = Some(settings);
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
                if let Some(thread) = thread.and_then(|id| self.threads.get_mut(id))
                    && let Some(provider) = params["threadSettings"]["modelProvider"].as_str()
                    && provider != thread.provider
                {
                    thread.provider = provider.to_owned();
                    thread.native = None;
                    thread.selected = None;
                    thread.held = None;
                    self.refresh(outbound);
                }
            }
            Some("turn/started" | "turn/completed" | "thread/status/changed") => {
                if let Some(thread) = thread.and_then(|id| self.threads.get_mut(id)) {
                    thread.idle =
                        message["method"] == "turn/completed" || params["status"]["type"] == "idle";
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
        }) = self.pending.remove(id)
        {
            if let Some(thread) = self.threads.get_mut(&session) {
                thread.pending = false;
                if rejected {
                    thread.selected = None;
                } else if record.is_some() {
                    // Only an accepted request commits or extends a draw.
                    match fresh {
                        Some(settings) => {
                            thread.held = Some(Held {
                                settings,
                                time: Instant::now(),
                                requests: 1,
                            });
                        }
                        None => {
                            if let Some(held) = &mut thread.held {
                                held.requests = held.requests.saturating_add(1);
                            }
                        }
                    }
                    self.spent |= self.policy.once;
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
                held: None,
                released: false,
                baseline: None,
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

/// The `codex-live` invocation that repeats this one.
fn again(models: &[String], effort: Option<&str>, policy: Policy, native: &[OsString]) -> String {
    let mut words = vec!["rdd".to_owned(), "codex-live".to_owned()];
    for model in models {
        words.extend(["--model".to_owned(), quote(model)]);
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
    if policy.effort_policy == crate::sample::EffortPolicy::Galton {
        words.extend(["--effort-policy".to_owned(), "galton".to_owned()]);
    }
    if !native.is_empty() {
        words.push("--".to_owned());
        words.extend(native.iter().map(|arg| quote(&arg.to_string_lossy())));
    }
    words.join(" ")
}

/// Quote a word for a POSIX shell when it needs it.
fn quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=:,@%+".contains(&b))
    {
        word.to_owned()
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
        let (records, receive) = mpsc::sync_channel(32);
        let mut bridge = Relay::new(vec!["a".into(), "b".into()], None, policy, records);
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
            ..Policy::default()
        };
        assert_eq!(
            again(
                &["a".into(), "b c".into()],
                Some("high"),
                policy,
                &["--config".into(), "model_provider=\"it's\"".into()]
            ),
            "rdd codex-live --model a --model 'b c' --effort high --every 2 --min-interval 60 -- --config 'model_provider=\"it'\\''s\"'"
        );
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
    fn a_native_change_ends_the_held_draw() {
        let policy = Policy {
            every: Some(0),
            ..Policy::default()
        };
        let (mut bridge, receive) = ready(policy);
        submit(&mut bridge, 10, ("native", "high"), true);
        receive.try_recv().unwrap();
        assert_eq!(
            submit(&mut bridge, 11, ("picked", "low"), true),
            ("picked".into(), "low".into())
        );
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
