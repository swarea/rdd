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

use super::{Forwarded, codex::Page, invalid};

const VERSION: &str = "codex-cli 0.172.0";
const SETUP: Duration = Duration::from_secs(8);
const POLL: Duration = Duration::from_millis(12);
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

pub fn run(
    models: Vec<String>,
    effort: Option<String>,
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
    let upstream = wait_socket(&mut server.0, &interrupts, || {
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
    let downstream = wait_socket(&mut tui.0, &interrupts, || {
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
    let mut state = Relay::new(models, effort, records);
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
    mut connect: impl FnMut() -> io::Result<UnixStream>,
) -> io::Result<UnixStream> {
    let deadline = Instant::now() + SETUP;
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
                if child.try_wait()?.is_some() || Instant::now() >= deadline {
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

struct Thread {
    provider: String,
    idle: bool,
    pending: bool,
    native: Option<(String, Option<String>)>,
    selected: Option<(String, Option<String>)>,
}

struct Query {
    id: String,
    provider: String,
    models: Vec<Model>,
    cursors: HashSet<String>,
}

struct Relay {
    allowed: HashSet<String>,
    effort: Option<String>,
    records: SyncSender<Record>,
    threads: HashMap<String, Thread>,
    openings: HashSet<String>,
    pending: HashMap<String, (String, Option<Record>)>,
    inventories: HashMap<String, (Instant, Option<Catalog>)>,
    queries: Vec<Query>,
    next_query: u64,
}

impl Relay {
    fn new(allowed: Vec<String>, effort: Option<String>, records: SyncSender<Record>) -> Self {
        Self {
            allowed: allowed.into_iter().collect(),
            effort,
            records,
            threads: HashMap::new(),
            openings: HashSet::new(),
            pending: HashMap::new(),
            inventories: HashMap::new(),
            queries: Vec::new(),
            next_query: 0,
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
        self.pending.insert(id.clone(), (session.clone(), None));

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
        thread.native = Some(current);
        let mut record = Record::new("codex", Event::Request, State::Unmanaged, Instrument::Reels);
        record.session = Some(session);
        if native_override {
            record.state = State::Overridden;
            let _ = self.records.try_send(record);
            return None;
        }
        let catalog = self
            .inventories
            .get(&thread.provider)
            .filter(|(expires, _)| *expires >= Instant::now())
            .and_then(|(_, value)| value.as_ref());
        let Some(draw) =
            catalog.and_then(|catalog| catalog.sample(crate::entropy::random_seed().ok()?))
        else {
            let _ = self.records.try_send(record);
            return None;
        };
        let model = draw.model_id()?;
        let effort = draw.effort_id();
        thread.selected = Some((model.to_owned(), effort.map(str::to_owned)));
        params.insert("model".into(), json!(model));
        params.insert("effort".into(), json!(effort));
        if let Some(settings) = params
            .get_mut("collaborationMode")
            .and_then(|mode| mode.get_mut("settings"))
        {
            settings["model"] = json!(model);
            settings["reasoning_effort"] = json!(effort);
        }
        record.state = State::Requested;
        record = record.with_draw(&draw);
        record.selection.strategy = None;
        record
            .dimensions
            .retain(|dimension| dimension.name != "strategy");
        self.pending.get_mut(&id)?.1 = Some(record);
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
        if let Some((session, record)) = self.pending.remove(id) {
            if let Some(thread) = self.threads.get_mut(&session) {
                thread.pending = false;
                if rejected {
                    thread.selected = None;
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
        if self.threads.len() < 128 {
            self.threads.entry(id.to_owned()).or_insert_with(|| Thread {
                provider: provider.to_owned(),
                idle: value["status"]["type"] == "idle",
                pending: false,
                native: None,
                selected: None,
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
            .retain(|provider, (expires, _)| providers.contains(provider) && *expires >= now);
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
                if let Ok(mut model) = entry.into_model()
                    && model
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
                self.catalog(query.models)
            }
        } else {
            None
        };
        let seconds = if catalog.is_some() { 300 } else { 5 };
        self.inventories.insert(
            query.provider,
            (Instant::now() + Duration::from_secs(seconds), catalog),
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
        })
    }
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
        let mut bridge = Relay::new(vec!["allowed".into()], Some("low".into()), records);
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
}
