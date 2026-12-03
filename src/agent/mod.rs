mod codex;
pub mod codex_live;

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::PathBuf;
use std::process::Command;

use crate::interrupt::Interrupts;
use crate::sample::{Agent, Catalog, Choice, Draw, Harness, Model};

/// When `codex-live` draws again, and whether it stops after one sampled
/// request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LivePolicy {
    /// Draw at every Nth independent request of a thread; 0 draws once.
    pub every: Option<u32>,
    /// Keep a draw for at least this many seconds.
    pub interval: u32,
    /// Sample only the first request the bridge manages.
    pub once: bool,
    /// How an effort is chosen among a model's advertised efforts.
    pub effort_policy: crate::sample::EffortPolicy,
    /// Draw the effort again after this many accepted requests while the model is held.
    pub effort_every: Option<u32>,
    /// Once the fixed hold lapses, the chance in percent that each request
    /// redraws the held draw.
    pub redraw_chance: Option<u8>,
    /// Deal models from a finite pool of their capsules, per conversation.
    pub model_deck: bool,
}

pub struct Request {
    pub agents: Vec<Harness>,
    pub models: Vec<String>,
    pub effort: Option<String>,
    pub prompt: Option<OsString>,
    pub headless: bool,
    pub resume: Option<String>,
    pub delegation: Delegation,
    pub forwarded: Vec<OsString>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Delegation {
    #[default]
    Native,
    Inherit,
}

pub struct Launch {
    programs: Vec<(Harness, PathBuf)>,
    request: Request,
    forwarded: Forwarded,
}

#[derive(Default)]
struct Forwarded {
    launch: Vec<OsString>,
    discovery: Vec<OsString>,
    directory: Option<PathBuf>,
    instructions: Option<OsString>,
    provider: Option<String>,
}

impl Launch {
    pub fn resolve(mut request: Request) -> io::Result<Self> {
        request.agents.sort_unstable_by_key(|agent| agent.command());
        request.agents.dedup();
        request.models.sort_unstable();
        request.models.dedup();

        if request.agents.len() > 1
            && (!request.models.is_empty()
                || request.effort.is_some()
                || !request.forwarded.is_empty())
        {
            return Err(invalid(
                "model, effort, and native arguments require one fixed agent",
            ));
        }
        if request
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.is_empty())
            || request.prompt.is_none()
                && (request.headless
                    || request.agents.iter().any(|&agent| agent != Harness::Claude))
        {
            return Err(invalid("this launch requires a nonempty --prompt"));
        }
        let fixed = request.agents[0];
        if let Some(id) = &request.resume {
            if request.agents.len() != 1 || fixed == Harness::OpenCode {
                return Err(invalid(
                    "--resume requires one fixed agent, codex or claude",
                ));
            }
            if !session_id(id) {
                return Err(invalid("--resume requires the native session UUID"));
            }
        }
        if request.delegation == Delegation::Inherit
            && (request.agents.len() != 1 || fixed != Harness::Claude || request.models.is_empty())
        {
            return Err(invalid(
                "--delegation inherit requires Claude Code and an explicit --model",
            ));
        }
        if fixed == Harness::OpenCode && request.effort.is_some() {
            return Err(invalid("OpenCode inherits effort in this launcher"));
        }
        if fixed == Harness::Claude && request.effort.is_some() && request.models.len() != 1 {
            return Err(invalid(
                "an explicit Claude Code effort requires one --model identifier",
            ));
        }
        for model in &request.models {
            if !valid_id(model) || fixed == Harness::OpenCode && !opencode_model(model) {
                return Err(invalid(format!("invalid model identifier {model:?}")));
            }
        }
        if let Some(effort) = &request.effort
            && !valid_id(effort)
        {
            return Err(invalid(format!("invalid effort identifier {effort:?}")));
        }

        let forwarded = Forwarded::parse(
            fixed,
            request.headless,
            request.resume.is_some(),
            &request.forwarded,
        )?;
        let programs = request
            .agents
            .iter()
            .map(|&agent| {
                which::which(agent.command())
                    .map(|path| (agent, path))
                    .map_err(|_| {
                        io::Error::new(
                            io::ErrorKind::NotFound,
                            format!("{} executable not found on PATH", agent.command()),
                        )
                    })
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            programs,
            request,
            forwarded,
        })
    }

    pub fn catalog(&self, interrupts: &Interrupts) -> io::Result<Catalog> {
        let agents = self
            .programs
            .iter()
            .map(|(harness, path)| {
                let (mut models, source) = if *harness == Harness::Codex {
                    (
                        codex_models(path, &self.forwarded, interrupts)?,
                        "advertised",
                    )
                } else if self.request.models.is_empty() {
                    (vec![Model::inherited()], "inherited")
                } else {
                    (
                        self.request
                            .models
                            .iter()
                            .map(|id| Model {
                                provider: (*harness == Harness::OpenCode)
                                    .then(|| id.split_once('/').unwrap().0.to_owned()),
                                choice: Some(Choice::named(id)),
                                default_effort: None,
                                capsules: 1,
                                efforts: self
                                    .request
                                    .effort
                                    .iter()
                                    .map(|effort| Choice::named(effort))
                                    .collect(),
                            })
                            .collect(),
                        "configured",
                    )
                };

                for requested in &self.request.models {
                    if !models.iter().any(|model| {
                        model
                            .choice
                            .as_ref()
                            .is_some_and(|choice| &choice.id == requested)
                    }) {
                        return Err(invalid(format!(
                            "{} did not advertise model {requested:?}",
                            harness.label()
                        )));
                    }
                }
                if !self.request.models.is_empty() {
                    models.retain(|model| {
                        model
                            .choice
                            .as_ref()
                            .is_some_and(|choice| self.request.models.contains(&choice.id))
                    });
                }
                if let Some(effort) = &self.request.effort {
                    for model in &mut models {
                        model.efforts.retain(|choice| &choice.id == effort);
                    }
                    models.retain(|model| !model.efforts.is_empty());
                }
                if models.is_empty() {
                    return Err(invalid(format!(
                        "{} has no model compatible with the requested effort",
                        harness.label()
                    )));
                }
                Ok(Agent {
                    harness: Some(*harness),
                    source,
                    models,
                })
            })
            .collect::<io::Result<_>>()?;
        Ok(Catalog {
            source: "live",
            agents,
            strategies: crate::sample::builtin_strategies(),
            effort_policy: crate::sample::EffortPolicy::Uniform,
        })
    }

    pub fn command(&self, draw: &Draw<'_>) -> Command {
        let harness = draw.harness().expect("a native draw has an agent");
        let (_, program) = self
            .programs
            .iter()
            .find(|(agent, _)| *agent == harness)
            .unwrap();
        let mut command = Command::new(program);
        let scope = if self.is_resume() { "request" } else { "task" };
        let mut guidance = format!(
            "RDD approach for this {scope}. {} Apply this guidance within the user's task, requested output format, repository instructions, and existing permissions.",
            draw.strategy().1,
        );
        if self.is_resume() {
            guidance
                .push_str(" For this request, this guidance supersedes earlier RDD approaches.");
        }
        match harness {
            Harness::Codex => {
                if self.request.headless {
                    command.arg("exec");
                }
                command.args(&self.forwarded.launch);
                if let Some(model) = draw.model_id() {
                    command.args(["--model", model]);
                }
                if let Some(effort) = draw.effort_id() {
                    command.args(["--config", &format!("model_reasoning_effort={effort:?}")]);
                }
                if let Some(id) = &self.request.resume {
                    command.args(["resume", "--", id]);
                } else {
                    command.arg("--");
                }
                command.arg(task_prompt(
                    self.request.prompt.as_deref().unwrap(),
                    &guidance,
                ));
            }
            Harness::Claude => {
                if self.request.headless {
                    command.arg("--print");
                }
                if self.request.prompt.is_some() {
                    command.env("RDD_CLAUDE_INITIAL_DRAW", "1");
                }
                command.args(&self.forwarded.launch);
                if let Some(id) = &self.request.resume {
                    command.args(["--resume", id]);
                }
                if let Some(model) = draw.model_id() {
                    command.args(["--model", model]);
                }
                if let Some(effort) = draw.effort_id() {
                    command.args(["--effort", effort]);
                }
                if self.inherits_delegation() {
                    command
                        .env("CLAUDE_CODE_SUBAGENT_MODEL", draw.model_id().unwrap())
                        .env("CLAUDE_CODE_SUBAGENT_MODEL_FORCE", "1");
                    if let Some(effort) = draw.effort_id() {
                        command.env("CLAUDE_CODE_EFFORT_LEVEL", effort);
                    }
                }
                let instructions = self.forwarded.instructions.as_deref().map_or_else(
                    || OsString::from(&guidance),
                    |user| task_prompt(user, &guidance),
                );
                command.arg("--append-system-prompt").arg(instructions);
                if let Some(prompt) = &self.request.prompt {
                    command.arg("--").arg(prompt);
                }
            }
            Harness::OpenCode => {
                command.arg(if self.request.headless { "run" } else { "mini" });
                command.args(&self.forwarded.launch);
                if let Some(model) = draw.model_id() {
                    command.args(["--model", model]);
                }
                let prompt = task_prompt(self.request.prompt.as_deref().unwrap(), &guidance);
                if self.request.headless {
                    command.arg("--").arg(prompt);
                } else {
                    let mut argument = OsString::from("--prompt=");
                    argument.push(prompt);
                    command.arg(argument);
                }
            }
        }
        command
    }

    pub fn session(&self) -> Option<&str> {
        self.request.resume.as_deref()
    }

    pub fn is_resume(&self) -> bool {
        self.request.resume.is_some()
    }

    pub fn inherits_delegation(&self) -> bool {
        self.request.delegation == Delegation::Inherit
    }
}

pub fn codex_catalog(native: &[OsString], interrupts: &Interrupts) -> io::Result<Vec<Model>> {
    let config = Forwarded::parse(Harness::Codex, false, false, native)?;
    let program = which::which("codex").map_err(|_| invalid("codex is unavailable on PATH"))?;
    codex_models(&program, &config, interrupts)
}

fn codex_models(
    program: &std::path::Path,
    config: &Forwarded,
    interrupts: &Interrupts,
) -> io::Result<Vec<Model>> {
    let mut command = Command::new(program);
    command.args(&config.discovery);
    if let Some(directory) = &config.directory {
        command.current_dir(directory);
    }
    let mut models = codex::models(command, config.provider.as_deref(), interrupts)?;
    for model in &mut models {
        model.provider.clone_from(&config.provider);
    }
    Ok(models)
}

fn task_prompt(task: &OsStr, guidance: &str) -> OsString {
    let mut prompt = task.to_os_string();
    prompt.push("\n\n");
    prompt.push(guidance);
    prompt
}

fn opencode_model(id: &str) -> bool {
    id.split_once('/')
        .is_some_and(|(provider, model)| !provider.is_empty() && !model.is_empty())
        && !id.contains('#')
}

pub fn execute(mut command: Command) -> io::Result<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec())
    }
    #[cfg(windows)]
    {
        Ok(command.status()?.code().unwrap_or(1))
    }
}

pub fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 512
        && !id.starts_with('-')
        && !id.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

pub(crate) fn session_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

#[derive(PartialEq, Eq)]
enum Forward {
    LaunchFlag,
    LaunchValue,
    DiscoveryFlag,
    DiscoveryValue,
    Config,
    Directory,
    Instructions,
}

impl Forwarded {
    fn parse(
        harness: Harness,
        headless: bool,
        resuming: bool,
        args: &[OsString],
    ) -> io::Result<Self> {
        let mut forwarded = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let (name, attached) = native_option(arg)?;
            if resuming && matches!(name, "--ephemeral" | "--no-session-persistence") {
                return Err(invalid(format!(
                    "native option {name} conflicts with --resume"
                )));
            }
            let kind = policy(harness, headless, name)?;
            if matches!(kind, Forward::LaunchFlag | Forward::DiscoveryFlag) {
                if attached.is_some() {
                    return Err(invalid(format!("native option {name} takes no value")));
                }
                forwarded.launch.push(arg.clone());
                if kind == Forward::DiscoveryFlag {
                    forwarded.discovery.push(arg.clone());
                }
                continue;
            }

            let value = match attached {
                Some(value) => value,
                None => args
                    .next()
                    .map(OsString::as_os_str)
                    .ok_or_else(|| invalid(format!("native option {name} needs a value")))?,
            };
            // Keep native path bytes and reject option-like values before
            // normalizing both spellings to a separate argument.
            if value.as_encoded_bytes().starts_with(b"-") {
                return Err(invalid(format!(
                    "native option {name} needs a value without a leading dash"
                )));
            }
            match kind {
                Forward::Instructions => {
                    if forwarded
                        .instructions
                        .replace(value.to_os_string())
                        .is_some()
                    {
                        return Err(invalid("supply --append-system-prompt once"));
                    }
                }
                _ => {
                    push(&mut forwarded.launch, name, value);
                    match kind {
                        Forward::Config => {
                            let (key, value_text) = value
                                .to_str()
                                .and_then(|config| config.split_once('='))
                                .ok_or_else(|| invalid("Codex --config expects key=value"))?;
                            let key = key.trim();
                            if key.is_empty()
                                || !key
                                    .bytes()
                                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
                            {
                                return Err(invalid("Codex --config expects a simple dotted key"));
                            }
                            if key == "model" || key == "model_reasoning_effort" {
                                return Err(invalid("use RDD --model or --effort before --"));
                            }
                            if key == "model_provider" {
                                let provider = value_text.trim();
                                let bare = provider
                                    .strip_prefix('"')
                                    .and_then(|value| value.strip_suffix('"'))
                                    .or_else(|| {
                                        provider
                                            .strip_prefix('\'')
                                            .and_then(|value| value.strip_suffix('\''))
                                    })
                                    .unwrap_or(provider);
                                // Leave complex TOML values to Codex's config parser.
                                forwarded.provider = (!bare.is_empty()
                                    && bare
                                        .bytes()
                                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)))
                                .then(|| bare.to_owned());
                            }
                            push(&mut forwarded.discovery, name, value);
                        }
                        Forward::Directory => forwarded.directory = Some(PathBuf::from(value)),
                        Forward::DiscoveryValue => push(&mut forwarded.discovery, name, value),
                        _ => {}
                    }
                }
            }
        }
        Ok(forwarded)
    }
}

fn push(args: &mut Vec<OsString>, name: &str, value: &OsStr) {
    args.extend([OsString::from(name), value.to_os_string()]);
}

fn native_option(arg: &OsStr) -> io::Result<(&str, Option<&OsStr>)> {
    let encoded = arg.as_encoded_bytes();
    let (name, value) = match encoded.iter().position(|&byte| byte == b'=') {
        Some(at) => {
            // ASCII '=' is a self-synchronizing boundary in OsStr's encoding.
            let value = unsafe { OsStr::from_encoded_bytes_unchecked(&encoded[at + 1..]) };
            (&encoded[..at], Some(value))
        }
        None => (encoded, None),
    };
    let name =
        std::str::from_utf8(name).map_err(|_| invalid("native option names must be UTF-8"))?;
    Ok((name, value))
}

fn policy(harness: Harness, headless: bool, name: &str) -> io::Result<Forward> {
    use Forward::*;
    if matches!(name, "--model" | "-m" | "--effort") {
        return Err(invalid("put --model or --effort before --"));
    }
    let kind = match (harness, name) {
        (Harness::Codex, "--config" | "-c") => Config,
        (Harness::Codex, "--cd" | "-C") => Directory,
        (Harness::Codex, "--enable" | "--disable") => DiscoveryValue,
        (Harness::Codex, "--strict-config") => DiscoveryFlag,
        (Harness::Codex, "--ask-for-approval" | "-a") if headless => {
            return Err(invalid(
                "Codex --ask-for-approval requires interactive launch. Use its --config option in headless mode",
            ));
        }
        (
            Harness::Codex,
            "--ask-for-approval" | "-a" | "--sandbox" | "-s" | "--add-dir" | "--image" | "-i",
        ) => LaunchValue,
        (Harness::Codex, "--output-last-message" | "-o" | "--color") if headless => LaunchValue,
        (Harness::Codex, "--json" | "--ephemeral") if headless => LaunchFlag,
        (Harness::Codex, "--no-alt-screen" | "--no-daemon") if !headless => LaunchFlag,
        (Harness::Claude, "--append-system-prompt") => Instructions,
        (
            Harness::Claude,
            "--permission-mode" | "--settings" | "--setting-sources" | "--allowedTools"
            | "--allowed-tools" | "--disallowedTools" | "--disallowed-tools" | "--max-turns"
            | "--tools" | "--add-dir" | "--agent" | "--name" | "-n",
        ) => LaunchValue,
        (Harness::Claude, "--output-format" | "--input-format") if headless => LaunchValue,
        (Harness::Claude, "--no-session-persistence") if headless => LaunchFlag,
        (Harness::Claude, "--verbose") => LaunchFlag,
        (Harness::OpenCode, "--agent") => LaunchValue,
        (Harness::OpenCode, "--format" | "--file" | "-f" | "--title") if headless => LaunchValue,
        (Harness::OpenCode, "--thinking" | "--archived") if headless => LaunchFlag,
        (Harness::OpenCode, "--standalone") => LaunchFlag,
        _ => {
            return Err(invalid(format!(
                "unsupported {} startup argument {name:?}",
                harness.label()
            )));
        }
    };
    Ok(kind)
}
