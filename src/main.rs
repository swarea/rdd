mod agent;
mod configure;
mod dice;
mod entropy;
mod galton;
mod hook;
mod integrate;
mod interaction;
mod interrupt;
mod journal;
mod motion;
mod sample;
mod terminal;
mod wheel;

use serde::Deserialize;
use serde_json::json;
use std::env;
use std::ffi::OsString;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

use agent::{Delegation, Launch, Request, invalid};
use interrupt::Interrupts;
use sample::{Catalog, Dimension, Draw, Harness};
use terminal::{Layout, Outcome, Presentation};

const HELP: &str = "RDD — Roulette-Driven Development

Usage: rdd [spin] [OPTIONS]
       rdd run <codex|claude|opencode>[,...] [OPTIONS] [-- NATIVE_OPTIONS]
       rdd codex-live --model ID [--capsules N] [--model ID ...] [--model-deck]
                      [--effort ID] [--every N]
                      [--min-interval SECONDS] [--once] [--effort-policy POLICY]
                      [--effort-every N | --effort-draws with_model|every_request]
                      [--redraw-chance PERCENT] [--resume UUID] [-- NATIVE_OPTIONS]
       rdd codex-live --profile NAME [--config-dir PATH] [--resume UUID]
                      [-- NATIVE_OPTIONS]
       rdd codex-live control [--thread UUID] [--json] [status|on|off|once|default]
       rdd catalog codex [--json] [-- NATIVE_OPTIONS]
       rdd wheel [--sectors FILE] [OPTIONS]
       rdd dice [NdM] [--seed N] [--json] [--no-animation]
       rdd galton [ROWS] [--labels A,B,...] [--seed N] [--json] [--no-animation]
       rdd capsules A:3,B:2,C [--draws N] [--seed N] [--json] [--no-animation]
       rdd agents [--json]
       rdd presentation [--preview [--tour | --example NAME]]
       rdd configure <codex|claude|pi|opencode> [--profile NAME] [--from NAME] [--show]
                     [--set FIELD=JSON] [--unset FIELD] [--list]
                     [--settings|--agent-dir|--config-dir PATH]
       rdd watch [--focus] [--host NAME] [--no-animation|--json]
       rdd hook claude --state-dir PATH [--chance 0..100]
       rdd hook claude-delegate --candidate MODEL[/EFFORT] ...
       rdd integrate claude [status|install|enable|disable] [--settings PATH]
       rdd integrate pi [status|install [--manual]|enable|disable] [--agent-dir PATH]
       rdd integrate opencode [status|install [--manual]|enable|disable] [--config-dir PATH]

  --manual         Review and accept a proposal
  --attempts <N>   Allow 1 to 20 manual draws (default: 3)
  --layout <NAME>  Arrange reels automatically, stacked, or focused
  --strategy-wheel Present startup strategy separately on a wheel
  --effort-policy <uniform|galton|walk>
                   Choose efforts evenly (default), on a Galton board,
                   which favors the middle of a model's ordered efforts,
                   or by a walk one level up or down from the effort last
                   drawn for the same model in a session
  --replay <FILE>  Reproduce an earlier JSON preview
  --no-animation   Use immediate presentation
  --json           Write one result to stdout (spin, wheel, or run --dry-run),
                   or stream decision records from rdd watch
  --seed <u64>     Use a fixed seed, reproducible against the same catalog
  -h, --help       Print help
  -V, --version    Print version

Run options:
  --prompt <TASK>  Set the initial task (optional for interactive Claude Code)
  --model <ID>     Restrict a fixed agent to this model (repeatable)
  --effort <ID>    Fix the effort for a supported model
  --strategy <NAME> Fix a built-in strategy by name
  --headless       Use the agent's noninteractive command
  --resume <UUID>  Submit a new Codex or Claude Code request in a saved session
  --delegation <P> Use native delegation or inherit selected Claude Code settings
  --dry-run        Resolve and sample without starting an agent
  --animate        Show the instrument before starting the agent

Enter or Space skips motion. In manual review use A to accept, R to redraw,
P to replay the motion, number keys to hold, or B to bypass. Esc cancels.

In the presentation preview, use Left and Right to browse and Enter to settle
or replay. Use --tour to play every example once, or --example deck to open
the gallery at a specific example.
";

#[derive(Default)]
struct Options {
    manual: bool,
    no_animation: bool,
    json: bool,
    seed: Option<u64>,
    replay: Option<PathBuf>,
    attempts: Option<u8>,
    layout: Layout,
    strategy_wheel: bool,
    effort_policy: sample::EffortPolicy,
}

struct RunOptions {
    request: Request,
    strategy: Option<sample::Strategy>,
    dry_run: bool,
    animate: bool,
}

struct LiveOptions {
    models: Vec<String>,
    /// Capsules of each model, in the order of `models`.
    capsules: Vec<u32>,
    effort: Option<String>,
    policy: agent::LivePolicy,
    resume: Option<String>,
    native: Vec<OsString>,
}

enum Command {
    Spin(Options),
    Run(Options, RunOptions),
    CodexLive(LiveOptions),
    LiveControl(Option<String>, String, bool),
    CodexCatalog(bool, Vec<OsString>),
    Wheel(Options, Option<PathBuf>),
    Dice(Options, dice::Dice),
    Galton(Options, galton::Board, Vec<String>),
    Capsules(Options, Vec<sample::Strategy>, usize),
    Agents(bool),
    Presentation,
    PresentationPreview(bool, Option<String>),
    Configure(configure::Options),
    Hook(hook::Options),
    HookProfile(PathBuf, bool),
    Delegate(io::Result<hook::delegation::Pool>),
    Integrate(integrate::Host, integrate::Action, Option<PathBuf>),
    Draw(integrate::Host, PathBuf, bool),
    IntegrateClaude(integrate::Action, Option<PathBuf>),
    ClaudeDraw(PathBuf, bool, bool),
    Watch(bool, terminal::Watch),
    Record,
    Help,
    Version,
}

fn parse(args: impl IntoIterator<Item = OsString>) -> io::Result<Command> {
    let mut args = args.into_iter().peekable();
    let mut run = None;
    let mut wheel = false;
    let mut sectors = None;
    match args.peek().and_then(|arg| arg.to_str()) {
        Some("catalog") => {
            args.next();
            if args.next().as_deref() != Some(std::ffi::OsStr::new("codex")) {
                return Err(invalid("use rdd catalog codex"));
            }
            let json = args.next_if(|arg| arg == "--json").is_some();
            return match args.next() {
                None => Ok(Command::CodexCatalog(json, Vec::new())),
                Some(arg) if arg == "--" => Ok(Command::CodexCatalog(json, args.collect())),
                Some(arg) if arg == "-h" || arg == "--help" => Ok(Command::Help),
                _ => Err(invalid(
                    "use rdd catalog codex [--json] [-- NATIVE_OPTIONS]",
                )),
            };
        }
        Some("codex-live") => {
            args.next();
            if args.next_if(|arg| arg == "control").is_some() {
                return parse_live_control(args);
            }
            return parse_codex_live(args);
        }
        Some("configure") => {
            args.next();
            return parse_configure(args);
        }
        Some("presentation") => {
            args.next();
            return match args.next() {
                None => Ok(Command::Presentation),
                Some(arg) if arg == "--preview" => {
                    let (tour, example) = match args.next() {
                        None => (false, None),
                        Some(arg) if arg == "--tour" => (true, None),
                        Some(arg) if arg == "--example" => (
                            false,
                            Some(utf8(next(&mut args, "--example")?, "example name")?),
                        ),
                        _ => return Err(invalid("use --preview with --tour or --example NAME")),
                    };
                    if args.peek().is_some() {
                        return Err(invalid("use --preview with --tour or --example NAME"));
                    }
                    Ok(Command::PresentationPreview(tour, example))
                }
                Some(arg) if arg == "-h" || arg == "--help" => Ok(Command::Help),
                Some(arg) => Err(invalid(format!("unknown presentation argument {arg:?}"))),
            };
        }
        Some("integrate") => {
            args.next();
            return parse_integration(args);
        }
        Some("__claude-draw") => {
            args.next();
            let path = PathBuf::from(next(&mut args, "profile path")?);
            let session_policy = args.next_if(|arg| arg == "--session-policy").is_some();
            let (path, named) = selected_profile(path, &mut args)?;
            return Ok(Command::ClaudeDraw(path, session_policy, named));
        }
        Some(command @ ("__pi-draw" | "__opencode-draw")) => {
            let host = if command == "__pi-draw" {
                integrate::Host::Pi
            } else {
                integrate::Host::OpenCode
            };
            args.next();
            let path = PathBuf::from(next(&mut args, "profile path")?);
            let (path, named) = selected_profile(path, &mut args)?;
            return Ok(Command::Draw(host, path, named));
        }
        Some("hook") => {
            args.next();
            return parse_hook(args);
        }
        Some("__record") => {
            args.next();
            return match args.next() {
                None => Ok(Command::Record),
                Some(_) => Err(invalid("__record reads one decision from stdin")),
            };
        }
        Some("watch") => {
            args.next();
            let mut machine = false;
            let mut view = terminal::Watch::default();
            while let Some(arg) = args.next() {
                match arg.to_str() {
                    Some("--json") => machine = true,
                    Some("--focus") => view.focus = true,
                    Some("--no-animation") => view.no_animation = true,
                    Some("--host") => view.host = Some(utf8(next(&mut args, "--host")?, "host")?),
                    Some("--help" | "-h") => return Ok(Command::Help),
                    _ => {
                        return Err(invalid(
                            "use rdd watch [--focus] [--host NAME] [--no-animation|--json]",
                        ));
                    }
                }
            }
            if machine && (view.focus || view.no_animation) {
                return Err(invalid(
                    "--focus and --no-animation apply to the terminal view",
                ));
            }
            return Ok(Command::Watch(machine, view));
        }
        Some("agents") => {
            args.next();
            return match (args.next(), args.next()) {
                (None, None) => Ok(Command::Agents(false)),
                (Some(flag), None) if flag == "--json" => Ok(Command::Agents(true)),
                (Some(flag), None) if flag == "--help" || flag == "-h" => Ok(Command::Help),
                _ => Err(invalid("use rdd agents or rdd agents --json")),
            };
        }
        Some("wheel") => {
            args.next();
            wheel = true;
        }
        Some("dice") => {
            args.next();
            return parse_dice(args);
        }
        Some("galton") => {
            args.next();
            return parse_galton(args);
        }
        Some("capsules") => {
            args.next();
            return parse_capsules(args);
        }
        Some("spin") => {
            args.next();
        }
        Some("run") => {
            args.next();
            let agents = args.next().ok_or_else(|| {
                invalid("run requires an agent or an explicit comma-separated pool")
            })?;
            if agents == "--help" || agents == "-h" {
                return Ok(Command::Help);
            }
            let agents = utf8(agents, "agent pool")?
                .split(',')
                .map(|id| {
                    Harness::parse(id).ok_or_else(|| invalid(format!("unknown agent {id:?}")))
                })
                .collect::<io::Result<Vec<_>>>()?;
            run = Some(RunOptions {
                request: Request {
                    agents,
                    models: Vec::new(),
                    effort: None,
                    prompt: None,
                    headless: false,
                    resume: None,
                    delegation: Delegation::Native,
                    forwarded: Vec::new(),
                },
                strategy: None,
                dry_run: false,
                animate: false,
            });
        }
        _ => {}
    }

    let mut options = Options::default();
    while let Some(arg) = args.next() {
        let arg = utf8(arg, "RDD option")?;
        match arg.as_str() {
            "--manual" => options.manual = true,
            "--attempts" => {
                options.attempts = Some(number(next(&mut args, "--attempts")?, "attempts", 1, 20)?);
            }
            "--layout" => {
                let name = utf8(next(&mut args, "--layout")?, "layout")?;
                options.layout = Layout::parse(&name)
                    .ok_or_else(|| invalid("layout must be auto, stacked, or focused"))?;
            }
            "--strategy-wheel" => options.strategy_wheel = true,
            "--effort-policy" => {
                options.effort_policy = sample::EffortPolicy::parse(&utf8(
                    next(&mut args, "--effort-policy")?,
                    "policy",
                )?)
                .ok_or_else(|| invalid("--effort-policy takes uniform, galton, or walk"))?;
            }
            "--replay" => options.replay = Some(next(&mut args, "--replay")?.into()),
            "--sectors" if wheel => sectors = Some(PathBuf::from(next(&mut args, "--sectors")?)),
            "--no-animation" => options.no_animation = true,
            "--json" => options.json = true,
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "--seed" => {
                options.seed = Some(parse_seed(&utf8(next(&mut args, "--seed")?, "seed")?)?)
            }
            arg if arg.starts_with("--seed=") => options.seed = Some(parse_seed(&arg[7..])?),
            arg => {
                let run = run
                    .as_mut()
                    .ok_or_else(|| invalid(format!("unknown argument {arg:?}")))?;
                match arg {
                    "--" => {
                        run.request.forwarded.extend(args);
                        break;
                    }
                    "--prompt" => run.request.prompt = Some(next(&mut args, arg)?),
                    "--model" => run
                        .request
                        .models
                        .push(utf8(next(&mut args, arg)?, "model ID")?),
                    "--effort" => {
                        run.request.effort = Some(utf8(next(&mut args, arg)?, "effort ID")?)
                    }
                    "--strategy" => {
                        let name = utf8(next(&mut args, arg)?, "strategy name")?;
                        let choice = sample::builtin_strategies()
                            .into_iter()
                            .find(|strategy| strategy.name.eq_ignore_ascii_case(&name))
                            .ok_or_else(|| {
                                invalid(format!("unknown built-in strategy {name:?}"))
                            })?;
                        if run.strategy.replace(choice).is_some() {
                            return Err(invalid("supply --strategy once"));
                        }
                    }
                    "--headless" => run.request.headless = true,
                    "--resume" => {
                        let id = utf8(next(&mut args, arg)?, "session UUID")?;
                        if run.request.resume.replace(id).is_some() {
                            return Err(invalid("supply --resume once"));
                        }
                        run.request.headless = true;
                    }
                    "--delegation" => {
                        run.request.delegation = match next(&mut args, arg)?.to_str() {
                            Some("native") => Delegation::Native,
                            Some("inherit") => Delegation::Inherit,
                            _ => return Err(invalid("delegation must be native or inherit")),
                        };
                    }
                    "--dry-run" => run.dry_run = true,
                    "--animate" => run.animate = true,
                    _ => return Err(invalid(format!("unknown argument {arg:?}"))),
                }
            }
        }
    }

    if options.attempts.is_some() && !options.manual {
        return Err(invalid("--attempts requires --manual"));
    }
    if options.replay.is_some() && (options.manual || options.seed.is_some()) {
        return Err(invalid(
            "--replay uses the saved seed and acceptance history",
        ));
    }
    if wheel {
        if options.layout != Layout::Auto || options.strategy_wheel {
            return Err(invalid(
                "reel layouts and --strategy-wheel apply to startup or spin",
            ));
        }
        return Ok(Command::Wheel(options, sectors));
    }
    if let Some(run) = run {
        if options.replay.is_some() && !run.dry_run {
            return Err(invalid("use run --dry-run to replay a saved proposal"));
        }
        if options.json && !run.dry_run {
            return Err(invalid(
                "use --json with run --dry-run or pass the agent's output options after --",
            ));
        }
        if run.animate && options.no_animation {
            return Err(invalid("choose --animate or --no-animation"));
        }
        Ok(Command::Run(options, run))
    } else {
        Ok(Command::Spin(options))
    }
}

fn parse_dice(args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let mut options = Options::default();
    let mut notation = None;
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        let arg = utf8(arg, "dice option")?;
        match arg.as_str() {
            "--json" => options.json = true,
            "--no-animation" => options.no_animation = true,
            "--seed" => {
                options.seed = Some(parse_seed(&utf8(next(&mut args, "--seed")?, "seed")?)?)
            }
            "-h" | "--help" => return Ok(Command::Help),
            text if !text.starts_with('-') && notation.is_none() => {
                notation = Some(dice::Dice::parse(text)?)
            }
            _ => return Err(invalid(format!("unknown dice argument {arg:?}"))),
        }
    }
    let dice = notation.unwrap_or(dice::Dice { count: 1, faces: 6 });
    Ok(Command::Dice(options, dice))
}

fn parse_capsules(args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let mut options = Options::default();
    let mut pool = None;
    let mut draws = 1;
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        let arg = utf8(arg, "capsule option")?;
        match arg.as_str() {
            "--json" => options.json = true,
            "--no-animation" => options.no_animation = true,
            "--seed" => {
                options.seed = Some(parse_seed(&utf8(next(&mut args, "--seed")?, "seed")?)?)
            }
            "--draws" => {
                draws = utf8(next(&mut args, "--draws")?, "draws")?
                    .parse()
                    .ok()
                    .filter(|draws| (1..=24).contains(draws))
                    .ok_or_else(|| invalid("--draws takes 1 to 24"))?;
            }
            "-h" | "--help" => return Ok(Command::Help),
            text if !text.starts_with('-') && pool.is_none() => {
                let mut outcomes = Vec::new();
                for item in text.split(',') {
                    let (name, count) = item.split_once(':').unwrap_or((item, "1"));
                    let name = name.trim();
                    let capsules = count
                        .trim()
                        .parse()
                        .ok()
                        .filter(|count| (1..=12).contains(count));
                    let (Some(capsules), false) =
                        (capsules, name.is_empty() || name.chars().count() > 24)
                    else {
                        return Err(invalid(
                            "name each outcome with up to 24 characters and 1 to 12 capsules, such as A:3,B:2,C",
                        ));
                    };
                    if outcomes
                        .iter()
                        .any(|outcome: &sample::Strategy| outcome.name == name)
                    {
                        return Err(invalid(format!("{name} appears twice")));
                    }
                    outcomes.push(sample::Strategy {
                        name: name.to_owned(),
                        guidance: String::new(),
                        capsules,
                    });
                }
                if outcomes.len() > 12 {
                    return Err(invalid("a pool holds 1 to 12 outcomes"));
                }
                pool = Some(outcomes);
            }
            _ => return Err(invalid(format!("unknown capsules argument {arg:?}"))),
        }
    }
    let pool = pool.ok_or_else(|| invalid("describe the pool, such as rdd capsules A:3,B:2,C"))?;
    Ok(Command::Capsules(options, pool, draws))
}

fn parse_galton(args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let mut options = Options::default();
    let mut rows = None;
    let mut labels = Vec::new();
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        let arg = utf8(arg, "board option")?;
        match arg.as_str() {
            "--json" => options.json = true,
            "--no-animation" => options.no_animation = true,
            "--seed" => {
                options.seed = Some(parse_seed(&utf8(next(&mut args, "--seed")?, "seed")?)?)
            }
            "--labels" if labels.is_empty() => {
                labels = utf8(next(&mut args, "--labels")?, "labels")?
                    .split(',')
                    .map(|label| label.trim().to_owned())
                    .collect();
                if labels.len() < 2
                    || labels.iter().any(|label| {
                        label.is_empty()
                            || label.chars().count() > 32
                            || label.chars().any(char::is_control)
                    })
                {
                    return Err(invalid(
                        "--labels takes 2 or more comma-separated labels of up to 32 characters",
                    ));
                }
            }
            "-h" | "--help" => return Ok(Command::Help),
            text if !text.starts_with('-') && rows.is_none() => {
                rows = Some(text.parse().map_err(|_| {
                    invalid(format!(
                        "{text:?} is not a row count. Use 1 to {}",
                        galton::MAX_ROWS
                    ))
                })?)
            }
            _ => return Err(invalid(format!("unknown galton argument {arg:?}"))),
        }
    }
    // Labels name the bins, and a board of n rows has n + 1 of them.
    let rows = match (rows, labels.len()) {
        (Some(rows), 0) => rows,
        (None, 0) => 6,
        (rows, count) => {
            let implied = u8::try_from(count - 1).unwrap_or(u8::MAX);
            if rows.is_some_and(|rows| rows != implied) {
                return Err(invalid(format!(
                    "{count} labels name the bins of a {implied}-row board"
                )));
            }
            implied
        }
    };
    Ok(Command::Galton(options, galton::Board::new(rows)?, labels))
}

/// A host extension's default profile path, then optionally
/// `--profile NAME` for a profile chosen for one conversation.
fn selected_profile(
    default: PathBuf,
    args: &mut impl Iterator<Item = OsString>,
) -> io::Result<(PathBuf, bool)> {
    if !default.is_absolute() {
        return Err(invalid("expected one absolute profile path"));
    }
    let selected = match args.next() {
        None => None,
        Some(flag) if flag == "--profile" => Some(utf8(next(args, "--profile")?, "profile name")?),
        Some(_) => return Err(invalid("expected one absolute profile path")),
    };
    if args.next().is_some() {
        return Err(invalid("expected one absolute profile path"));
    }
    match selected {
        Some(name) if name != "default" => Ok((integrate::named_profile(&default, &name)?, true)),
        _ => Ok((default, false)),
    }
}

fn parse_configure(mut args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let target = utf8(next(&mut args, "configure")?, "host")?;
    if target == "-h" || target == "--help" {
        return Ok(Command::Help);
    }
    let target = configure::Target::parse(&target)
        .ok_or_else(|| invalid("use rdd configure codex, claude, pi, or opencode"))?;
    let mut options = configure::Options {
        target,
        location: None,
        show: false,
        list: false,
        profile: None,
        from: None,
        set: Vec::new(),
        unset: Vec::new(),
    };
    while let Some(arg) = args.next() {
        let arg = utf8(arg, "configure option")?;
        match arg.as_str() {
            "--show" => options.show = true,
            "--list" => options.list = true,
            "--profile" if options.profile.is_none() => {
                options.profile = Some(utf8(next(&mut args, "--profile")?, "profile name")?);
            }
            "--from" if options.from.is_none() => {
                options.from = Some(utf8(next(&mut args, "--from")?, "profile name")?);
            }
            "--set" => {
                let pair = utf8(next(&mut args, "--set")?, "field")?;
                let (name, value) = pair.split_once('=').ok_or_else(|| {
                    invalid("--set takes FIELD=JSON, such as effort_policy=\"galton\"")
                })?;
                let value = serde_json::from_str(value)
                    .map_err(|_| invalid(format!("{name}: the value must be JSON")))?;
                options.set.push((name.to_owned(), value));
            }
            "--unset" => options
                .unset
                .push(utf8(next(&mut args, "--unset")?, "field")?),
            flag if flag == target.location_flag() && options.location.is_none() => {
                options.location = Some(PathBuf::from(next(&mut args, flag)?));
            }
            "-h" | "--help" => return Ok(Command::Help),
            _ => return Err(invalid(format!("unknown configure option {arg:?}"))),
        }
    }
    Ok(Command::Configure(options))
}

fn parse_live_control(mut args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let mut thread = None;
    let mut action = None;
    let mut machine = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--thread") if thread.is_none() => {
                let id = utf8(next(&mut args, "--thread")?, "thread ID")?;
                if !agent::session_id(&id) {
                    return Err(invalid("use a native Codex conversation UUID"));
                }
                thread = Some(id);
            }
            Some("--json") => machine = true,
            Some("-h" | "--help") => return Ok(Command::Help),
            Some(word @ ("status" | "on" | "off" | "once" | "default")) if action.is_none() => {
                action = Some(word.to_owned());
            }
            _ => {
                return Err(invalid(
                    "use rdd codex-live control [--thread UUID] [--json] [status|on|off|once|default]",
                ));
            }
        }
    }
    Ok(Command::LiveControl(
        thread,
        action.unwrap_or_else(|| "status".into()),
        machine,
    ))
}

fn live_control(thread: Option<String>, action: &str, machine: bool) -> io::Result<i32> {
    agent::codex_live::control(thread, action, machine)
}

fn parse_codex_live(mut args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let mut options = LiveOptions {
        models: Vec::new(),
        capsules: Vec::new(),
        effort: None,
        policy: agent::LivePolicy::default(),
        resume: None,
        native: Vec::new(),
    };
    let mut profile = None;
    let mut directory = None;
    let mut inline = false;
    let mut effort_lifetime = false;
    while let Some(arg) = args.next() {
        inline |= matches!(
            arg.to_str(),
            Some(
                "--model"
                    | "--capsules"
                    | "--model-deck"
                    | "--effort"
                    | "--every"
                    | "--min-interval"
                    | "--once"
                    | "--redraw-chance"
                    | "--effort-draws"
                    | "--effort-every"
                    | "--effort-policy"
            )
        );
        match arg.to_str() {
            Some("--profile") if profile.is_none() => {
                profile = Some(utf8(next(&mut args, "--profile")?, "profile name")?);
            }
            Some("--config-dir") if directory.is_none() => {
                directory = Some(PathBuf::from(next(&mut args, "--config-dir")?));
            }
            Some("--model") => {
                let model = utf8(next(&mut args, "--model")?, "model")?;
                if !agent::valid_id(&model) {
                    return Err(invalid("invalid Codex model identifier"));
                }
                options.models.push(model);
                options.capsules.push(1);
            }
            Some("--capsules") => {
                let count = utf8(next(&mut args, "--capsules")?, "capsules")?;
                let slot = options
                    .capsules
                    .last_mut()
                    .ok_or_else(|| invalid("--capsules follows the --model it weights"))?;
                *slot = count
                    .parse()
                    .ok()
                    .filter(|count| (1..=12).contains(count))
                    .ok_or_else(|| invalid("--capsules takes 1 to 12"))?;
            }
            Some("--model-deck") => options.policy.model_deck = true,
            Some("--effort") if options.effort.is_none() => {
                let effort = utf8(next(&mut args, "--effort")?, "effort")?;
                if !agent::valid_id(&effort) {
                    return Err(invalid("invalid reasoning effort"));
                }
                options.effort = Some(effort);
            }
            Some("--every") if options.policy.every.is_none() => {
                let every = utf8(next(&mut args, "--every")?, "request count")?;
                options.policy.every = Some(
                    every
                        .parse()
                        .ok()
                        .filter(|every| *every <= 10_000)
                        .ok_or_else(|| invalid("--every takes 0 to 10000 requests"))?,
                );
            }
            Some("--min-interval") => {
                let seconds = utf8(next(&mut args, "--min-interval")?, "interval")?;
                options.policy.interval = seconds
                    .parse()
                    .ok()
                    .filter(|seconds| *seconds <= 86_400)
                    .ok_or_else(|| invalid("--min-interval takes 0 to 86400 seconds"))?;
            }
            Some("--once") => options.policy.once = true,
            Some("--redraw-chance") => {
                let chance = utf8(next(&mut args, "--redraw-chance")?, "chance")?;
                options.policy.redraw_chance = Some(
                    chance
                        .parse()
                        .ok()
                        .filter(|chance| (1..=99).contains(chance))
                        .ok_or_else(|| invalid("--redraw-chance takes 1 to 99 percent"))?,
                );
            }
            Some("--effort-every") if !effort_lifetime => {
                effort_lifetime = true;
                let count = utf8(next(&mut args, "--effort-every")?, "effort request count")?;
                options.policy.effort_every = Some(
                    count
                        .parse()
                        .ok()
                        .filter(|n| (1..=10_000).contains(n))
                        .ok_or_else(|| invalid("--effort-every takes 1 to 10000 requests"))?,
                );
            }
            Some("--effort-draws") if !effort_lifetime => {
                effort_lifetime = true;
                options.policy.effort_every =
                    match utf8(next(&mut args, "--effort-draws")?, "lifetime")?.as_str() {
                        "every_request" => Some(1),
                        "with_model" => None,
                        _ => {
                            return Err(invalid(
                                "--effort-draws takes with_model or every_request",
                            ));
                        }
                    };
            }
            Some("--effort-every" | "--effort-draws") => {
                return Err(invalid("choose one Codex effort lifetime"));
            }
            Some("--effort-policy") => {
                options.policy.effort_policy = sample::EffortPolicy::parse(&utf8(
                    next(&mut args, "--effort-policy")?,
                    "policy",
                )?)
                .ok_or_else(|| invalid("--effort-policy takes uniform, galton, or walk"))?;
            }
            Some("--resume") if options.resume.is_none() => {
                let resume = utf8(next(&mut args, "--resume")?, "session ID")?;
                if !agent::session_id(&resume) {
                    return Err(invalid("use a native Codex session UUID"));
                }
                options.resume = Some(resume);
            }
            Some("--") => {
                options.native.extend(args);
                break;
            }
            Some("-h" | "--help") => return Ok(Command::Help),
            _ => return Err(invalid(format!("unknown codex-live option {arg:?}"))),
        }
    }
    use agent::codex_live::profile as profiles;

    if let Some(name) = profile {
        if inline {
            return Err(invalid("choose --profile or explicit sampling options"));
        }
        let sampling = profiles::read(&profiles::path(directory)?, &name)?;
        options.models = sampling.models;
        options.capsules = sampling.capsules;
        options.effort = sampling.effort;
        options.policy = sampling.policy;
    } else {
        if directory.is_some() {
            return Err(invalid("--config-dir requires --profile"));
        }
        profiles::validate(
            &options.models,
            &options.capsules,
            options.effort.as_deref(),
            options.policy,
        )?;
    }
    Ok(Command::CodexLive(options))
}

fn codex_live(options: LiveOptions) -> io::Result<i32> {
    let LiveOptions {
        models,
        capsules,
        effort,
        policy,
        resume,
        native,
    } = options;
    agent::codex_live::run(models, capsules, effort, policy, resume, native)
}

fn codex_catalog(machine: bool, native: &[OsString]) -> io::Result<i32> {
    let interrupts = Interrupts::new()?;
    let models = agent::codex_catalog(native, &interrupts);
    if let Some(status) = interrupts.status() {
        return Ok(i32::from(status));
    }
    let models = models?;
    let mut output = io::stdout().lock();
    if machine {
        serde_json::to_writer(&mut output, &models)?;
        writeln!(output)?;
    } else {
        for model in models {
            let Some(choice) = model.choice else {
                continue;
            };
            let efforts = model
                .efforts
                .iter()
                .map(|effort| effort.id.as_str())
                .collect::<Vec<_>>();
            let efforts = if efforts.is_empty() {
                "native effort".to_owned()
            } else {
                efforts.join(", ")
            };
            writeln!(output, "{}  {}", choice.id, efforts)?;
        }
    }
    output.flush().map(|()| 0)
}

fn parse_integration(mut args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let target = next(&mut args, "integrate")?;
    if target == "--help" || target == "-h" {
        return Ok(Command::Help);
    }
    let claude = target == "claude";
    let host = target.to_str().and_then(integrate::Host::parse);
    if host.is_none() && !claude {
        return Err(invalid("use rdd integrate pi, opencode, or claude"));
    }
    let mut args = args.peekable();
    let action = match args.peek().and_then(|arg| arg.to_str()) {
        Some("install") => {
            args.next();
            let manual = host.is_some() && args.next_if(|arg| arg == "--manual").is_some();
            integrate::Action::Install { manual }
        }
        Some("enable") => {
            args.next();
            integrate::Action::Enable
        }
        Some("disable") => {
            args.next();
            integrate::Action::Disable
        }
        Some("status") => {
            args.next();
            integrate::Action::Status
        }
        _ => integrate::Action::Status,
    };
    let flag = host.map_or("--settings", integrate::Host::directory_flag);
    let directory = match args.next() {
        Some(arg) if arg == flag => Some(PathBuf::from(next(&mut args, flag)?)),
        Some(arg) if arg == "--help" || arg == "-h" => return Ok(Command::Help),
        Some(_) => {
            return Err(invalid(format!(
                "use rdd integrate {} [status|install|enable|disable] [{flag} PATH]",
                target.to_string_lossy()
            )));
        }
        None => None,
    };
    if args.next().is_some() {
        return Err(invalid("unexpected integration argument"));
    }
    Ok(match host {
        Some(host) => Command::Integrate(host, action, directory),
        None => Command::IntegrateClaude(action, directory),
    })
}

fn parse_hook(mut args: impl Iterator<Item = OsString>) -> io::Result<Command> {
    let host = next(&mut args, "hook")?;
    if host == "--help" || host == "-h" {
        return Ok(Command::Help);
    }
    if host == "claude-delegate" {
        let mut args = args.peekable();
        if args
            .peek()
            .is_some_and(|arg| arg == "--help" || arg == "-h")
        {
            return Ok(Command::Help);
        }
        if args.peek().is_some_and(|arg| arg == "--profile") {
            args.next();
            return profile_hook(args, true);
        }
        return Ok(Command::Delegate(delegation_pool(args)));
    }
    if host != "claude" {
        return Err(invalid(
            "use hook claude for recovery or hook claude-delegate for delegation",
        ));
    }
    let mut args = args.peekable();
    if args.peek().is_some_and(|arg| arg == "--profile") {
        args.next();
        return profile_hook(args, false);
    }
    let mut state_dir = None;
    let mut chance = 50;
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--state-dir") => state_dir = Some(PathBuf::from(next(&mut args, "--state-dir")?)),
            Some("--chance") => chance = number(next(&mut args, "--chance")?, "chance", 0, 100)?,
            Some("--help" | "-h") => return Ok(Command::Help),
            _ => return Err(invalid("unknown hook option")),
        }
    }
    let state_dir = state_dir.filter(|path| path.is_absolute()).ok_or_else(|| {
        invalid("the hook needs an absolute --state-dir in a private local directory")
    })?;
    Ok(Command::Hook(hook::Options { state_dir, chance }))
}

fn profile_hook(mut args: impl Iterator<Item = OsString>, delegate: bool) -> io::Result<Command> {
    let path = PathBuf::from(next(&mut args, "--profile")?);
    if args.next().is_some() || !path.is_absolute() {
        return Err(invalid("--profile takes one absolute path"));
    }
    Ok(Command::HookProfile(path, delegate))
}

fn delegation_pool(mut args: impl Iterator<Item = OsString>) -> io::Result<hook::delegation::Pool> {
    let mut candidates = Vec::new();
    while let Some(flag) = args.next() {
        if flag != "--candidate" {
            return Err(invalid("unknown delegation hook option"));
        }
        candidates.push(utf8(next(&mut args, "--candidate")?, "candidate")?);
    }
    hook::delegation::Pool::new(candidates)
}

fn number(value: OsString, name: &str, min: u8, max: u8) -> io::Result<u8> {
    utf8(value, name)?
        .parse()
        .ok()
        .filter(|value| (min..=max).contains(value))
        .ok_or_else(|| invalid(format!("{name} must be an integer from {min} to {max}")))
}

fn utf8(value: OsString, description: &str) -> io::Result<String> {
    value
        .into_string()
        .map_err(|_| invalid(format!("{description} must be valid UTF-8")))
}

fn next(args: &mut impl Iterator<Item = OsString>, flag: &str) -> io::Result<OsString> {
    args.next()
        .ok_or_else(|| invalid(format!("{flag} requires a value")))
}

fn parse_seed(value: &str) -> io::Result<u64> {
    value.parse().map_err(|_| {
        invalid(format!(
            "invalid seed {value:?} (expected an unsigned 64-bit integer)"
        ))
    })
}

fn seed(options: &Options) -> io::Result<u64> {
    options.seed.map_or_else(entropy::random_seed, Ok)
}

fn presentation(options: &Options, animated: bool, output_is_terminal: bool) -> io::Result<bool> {
    let interactive = terminal::available();
    if options.manual && !interactive {
        return Err(invalid(
            "--manual requires a supported terminal on stdin and stderr",
        ));
    }
    Ok(options.manual || (animated && !options.json && output_is_terminal && interactive))
}

fn settings(title: &'static str, options: &Options, animated: bool) -> Presentation {
    Presentation {
        title,
        animated,
        manual: options.manual,
        layout: options.layout,
        attempts: options.attempts.unwrap_or(3),
    }
}

#[derive(Deserialize)]
struct StartupReplay {
    seed: String,
    fingerprint: String,
    agent: Option<Harness>,
    model: Option<String>,
    effort: Option<String>,
    strategy: String,
    #[serde(default)]
    effort_policy: Option<sample::EffortPolicy>,
    #[serde(default)]
    rerolls: Vec<Vec<Dimension>>,
}

#[derive(Deserialize)]
struct WheelReplay {
    seed: String,
    fingerprint: String,
    attempt: u8,
    id: String,
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    let mut bytes = Vec::new();
    const MAX_FILE: u64 = 64 * 1024;
    std::fs::File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(invalid("selection file exceeds 64 KiB"));
    }
    serde_json::from_slice(&bytes)
        .map_err(|error| invalid(format!("invalid selection file at line {}", error.line())))
}

fn startup_draw<'a>(catalog: &'a Catalog, options: &Options) -> io::Result<Draw<'a>> {
    let replay = options
        .replay
        .as_deref()
        .map(read_json::<StartupReplay>)
        .transpose()?;
    if let Some(replay) = &replay
        && replay.effort_policy.unwrap_or_default() != catalog.effort_policy
    {
        return Err(invalid(format!(
            "the saved draw used --effort-policy {}",
            replay.effort_policy.unwrap_or_default().name()
        )));
    }
    let seed = match &replay {
        Some(replay) if replay.fingerprint == catalog.fingerprint() => parse_seed(&replay.seed)?,
        Some(_) => {
            return Err(invalid(
                "saved draw uses a different catalog or sampling version",
            ));
        }
        None => seed(options)?,
    };
    let mut draw = catalog
        .sample(seed)
        .ok_or_else(|| invalid("no eligible agent configurations"))?;
    if let Some(replay) = replay {
        if replay.rerolls.len() >= 20 {
            return Err(invalid("saved draw exceeds the manual attempt limit"));
        }
        for holds in replay.rerolls {
            if holds.iter().any(|dimension| {
                !draw
                    .selections()
                    .iter()
                    .any(|item| item.dimension == *dimension)
            }) {
                return Err(invalid("saved draw has an unavailable hold"));
            }
            draw = draw
                .redraw(&holds)
                .ok_or_else(|| invalid("saved draw has no eligible redraw"))?;
        }
        if draw.harness() != replay.agent
            || draw.model_id() != replay.model.as_deref()
            || draw.effort_id() != replay.effort.as_deref()
            || draw.strategy().0 != replay.strategy
        {
            return Err(invalid("saved identifiers differ from the reproduced draw"));
        }
    }
    Ok(draw)
}

fn present_startup<'a>(
    draw: Draw<'a>,
    options: &Options,
    animated: bool,
    title: &'static str,
    interrupts: &Interrupts,
) -> io::Result<Outcome<Draw<'a>>> {
    terminal::show(
        draw,
        settings(title, options, animated),
        interrupts,
        |draw, held| interaction::startup(draw, held, options.strategy_wheel),
        |draw, held| draw.redraw(&interaction::retained(held)),
    )
}

fn accepted<T>(outcome: Outcome<T>) -> Result<T, i32> {
    match outcome {
        Outcome::Accepted(value) => Ok(value),
        Outcome::Bypassed => Err(0),
        Outcome::Cancelled(status) => Err(i32::from(status)),
    }
}

/// The boundaries RDD supports for one agent, and the state of the
/// integration that provides the in-session ones.
struct Support {
    id: &'static str,
    label: &'static str,
    startup: bool,
    resume: bool,
    session: Option<integrate::Installed>,
    subagents: Option<integrate::Installed>,
    recovery: Option<integrate::Installed>,
}

fn agents(machine: bool) -> io::Result<i32> {
    use integrate::{Host, Installed};
    let claude = hook::settings::installed();
    let opencode = integrate::installed(Host::OpenCode);
    let rows = [
        Support {
            id: "codex",
            label: "Codex",
            startup: true,
            resume: true,
            session: None,
            subagents: None,
            recovery: None,
        },
        Support {
            id: "claude",
            label: "Claude Code",
            startup: true,
            resume: true,
            session: Some(claude),
            subagents: Some(claude),
            recovery: Some(claude),
        },
        Support {
            id: "opencode",
            label: "OpenCode",
            startup: true,
            resume: false,
            session: Some(opencode),
            subagents: Some(opencode),
            recovery: None,
        },
        Support {
            id: "pi",
            label: "Pi",
            startup: false,
            resume: false,
            session: Some(integrate::installed(Host::Pi)),
            subagents: None,
            recovery: None,
        },
    ];
    let found = |row: &Support| which::which(row.id).is_ok();
    let mut output = io::stdout().lock();
    if machine {
        let records = rows
            .iter()
            .map(|row| {
                json!({
                    "agent": row.id, "on_path": found(row), "startup": row.startup,
                    "saved_requests": row.resume, "in_session": row.session,
                    "subagents": row.subagents, "recovery": row.recovery,
                    "experimental_live": row.id == "codex",
                })
            })
            .collect::<Vec<_>>();
        serde_json::to_writer(&mut output, &records)?;
        writeln!(output)?;
    } else {
        let cell = |state: Option<Installed>| state.map_or("-", Installed::label);
        let mark = |yes: bool| if yes { "yes" } else { "-" };
        writeln!(
            output,
            "{:12} {:10} {:8} {:7} {:15} {:15} Recovery",
            "", "PATH", "Startup", "Saved", "In session", "Subagents"
        )?;
        for row in &rows {
            writeln!(
                output,
                "{:12} {:10} {:8} {:7} {:15} {:15} {}",
                row.label,
                if found(row) { "found" } else { "not found" },
                mark(row.startup),
                mark(row.resume),
                if row.id == "codex" {
                    "codex-live"
                } else {
                    cell(row.session)
                },
                cell(row.subagents),
                cell(row.recovery),
            )?;
        }
        writeln!(
            output,
            "\nStartup and saved requests use rdd run. Install a native integration with\nrdd integrate <pi|opencode|claude> install."
        )?;
    }
    output.flush()?;
    Ok(0)
}

fn recovery(options: Options, sectors: Option<PathBuf>) -> io::Result<i32> {
    let catalog = match sectors {
        Some(path) => wheel::Wheel::new(read_json(&path)?)?,
        None => wheel::Wheel::recovery(),
    };
    let mut draw = if let Some(path) = &options.replay {
        let replay = read_json::<WheelReplay>(path)?;
        if replay.fingerprint != catalog.fingerprint() || !(1..=20).contains(&replay.attempt) {
            return Err(invalid(
                "saved draw uses a different wheel or sampling version",
            ));
        }
        let mut draw = catalog.sample(parse_seed(&replay.seed)?);
        for _ in 1..replay.attempt {
            draw = draw.redraw();
        }
        if draw.sector().id != replay.id {
            return Err(invalid("saved sector differs from the reproduced draw"));
        }
        draw
    } else {
        catalog.sample(seed(&options)?)
    };
    let mut output = io::stdout().lock();
    let animated = !options.no_animation;
    if presentation(&options, animated, output.is_terminal())? {
        let interrupts = Interrupts::new()?;
        let outcome = terminal::show(
            draw,
            settings("WHEEL", &options, animated),
            &interrupts,
            |draw, _| interaction::recovery(draw),
            |draw, _| Some(draw.redraw()),
        )?;
        match accepted(outcome) {
            Ok(result) => draw = result,
            Err(status) => return Ok(status),
        }
    }
    let choice = draw.sector();
    if options.json {
        serde_json::to_writer(
            &mut output,
            &json!({
                "instrument":"wheel", "id":choice.id, "label":choice.label, "guidance":draw.guidance(),
                "seed":draw.seed.to_string(), "fingerprint":catalog.fingerprint(), "attempt":draw.attempt,
                "applied":false,
            }),
        )?;
        writeln!(output)?;
    } else {
        writeln!(
            output,
            "RDD / Wheel draw
{}",
            choice.label
        )?;
        if let Some(guidance) = draw.guidance() {
            writeln!(output, "{guidance}")?;
        }
    }
    output.flush()?;
    Ok(0)
}

/// Draw capsules one at a time without replacement, refilling an empty pool.
fn capsules(options: Options, pool: Vec<sample::Strategy>, count: usize) -> io::Result<i32> {
    let seed = seed(&options)?;
    let catalog = Catalog {
        source: "capsules",
        agents: vec![sample::Agent {
            harness: None,
            source: "capsules",
            models: vec![sample::Model::inherited()],
        }],
        strategies: pool,
        effort_policy: sample::EffortPolicy::Uniform,
    };
    let full: Vec<u32> = catalog
        .strategies
        .iter()
        .map(|outcome| outcome.capsules)
        .collect();
    let mut dealt: Vec<String> = Vec::new();
    let mut draws = Vec::new();
    let (mut ways, mut total) = (1u128, 1u128);
    for step in 0..count {
        let left = catalog.capsules_left(&dealt);
        if left == full {
            dealt.clear();
        }
        let step_seed = entropy::seed(
            b"capsules-v1",
            &[&seed.to_le_bytes(), &(step as u64).to_le_bytes()],
        );
        // The same dealing as a strategy pool; one capsule each is a deck.
        let index = catalog
            .deal(step_seed, &dealt)
            .map(|draw| draw.strategy().0.to_owned())
            .and_then(|name| {
                catalog
                    .strategies
                    .iter()
                    .position(|outcome| outcome.name == name)
            })
            .ok_or_else(|| invalid("the pool is empty"))?;
        ways *= u128::from(left[index]);
        total *= u128::from(left.iter().sum::<u32>());
        dealt.push(catalog.strategies[index].name.clone());
        draws.push(index);
    }
    let (ways, total) = dice::reduce((ways, total));
    let labels: Vec<String> = catalog
        .strategies
        .iter()
        .map(|outcome| outcome.name.clone())
        .collect();
    let mut output = io::stdout().lock();
    let animated = !options.no_animation;
    if presentation(&options, animated, output.is_terminal())? {
        let interrupts = Interrupts::new()?;
        let exhibit = || terminal::Exhibit {
            pool: Some(terminal::Pool {
                labels: labels.clone(),
                capsules: full.clone(),
                left: full.clone(),
                draws: draws.clone(),
                context: None,
            }),
            ..Default::default()
        };
        let outcome = terminal::show(
            (),
            settings("CAPSULES", &options, animated),
            &interrupts,
            |_, _| exhibit(),
            |_, _| None,
        )?;
        if let Err(status) = accepted(outcome) {
            return Ok(status);
        }
    }
    let names: Vec<&str> = draws.iter().map(|&index| labels[index].as_str()).collect();
    let result = if options.json {
        let pool: serde_json::Map<String, serde_json::Value> = labels
            .iter()
            .zip(&full)
            .map(|(name, count)| (name.clone(), json!(count)))
            .collect();
        serde_json::to_writer(
            &mut output,
            &json!({
                "instrument": "capsules", "pool": pool, "draws": names,
                "probability": ways as f64 / total as f64, "fraction": format!("{ways}/{total}"),
                "seed": seed.to_string(), "applied": false,
            }),
        )
        .map_err(io::Error::from)
        .and_then(|()| writeln!(output))
    } else {
        writeln!(
            output,
            "RDD / Capsules\n{}\nThis order: {ways}/{total} ({:.2}%)",
            names.join(", "),
            ways as f64 / total as f64 * 100.0
        )
    };
    result.and_then(|()| output.flush()).map(|()| 0)
}

fn fall(options: Options, board: galton::Board, labels: Vec<String>) -> io::Result<i32> {
    let seed = seed(&options)?;
    let path = board.drop(seed);
    let bin = galton::bin(&path);
    let counts: Vec<_> = (0..board.bins()).map(|bin| board.counts(bin)).collect();
    let (ways, total) = counts[bin];
    let probability = ways as f64 / total as f64;
    let (reduced_ways, reduced_total) = dice::reduce((ways, total));
    let label = labels.get(bin).cloned();
    let mut output = io::stdout().lock();
    let animated = !options.no_animation;
    if presentation(&options, animated, output.is_terminal())? {
        let interrupts = Interrupts::new()?;
        let exhibit = || terminal::Exhibit {
            board: Some(terminal::Fall {
                title: None,
                key: None,
                held: false,
                path: path.clone(),
                labels: labels.clone(),
                counts: counts.clone(),
                condition: None,
                context: None,
            }),
            ..Default::default()
        };
        let outcome = terminal::show(
            (),
            settings("BOARD", &options, animated),
            &interrupts,
            |_, _| exhibit(),
            |_, _| None,
        )?;
        if let Err(status) = accepted(outcome) {
            return Ok(status);
        }
    }
    let result = if options.json {
        serde_json::to_writer(
            &mut output,
            &json!({
                "instrument": "galton", "rows": board.rows,
                "path": path.iter().map(|&right| if right { "right" } else { "left" }).collect::<Vec<_>>(),
                "bin": bin, "label": label, "probability": probability,
                "fraction": format!("{reduced_ways}/{reduced_total}"),
                "seed": seed.to_string(), "applied": false,
            }),
        )
        .map_err(io::Error::from)
        .and_then(|()| writeln!(output))
    } else {
        let path = path
            .iter()
            .map(|&right| if right { "R" } else { "L" })
            .collect::<String>();
        let name = label.map_or_else(
            || format!("Bin {bin}"),
            |label| format!("{label} (bin {bin})"),
        );
        writeln!(
            output,
            "RDD / Galton board, {} rows\n{path}\n{name}: {ways} of {total} paths ({:.2}%)",
            board.rows,
            probability * 100.0
        )
    };
    result.and_then(|()| output.flush()).map(|()| 0)
}

fn roll(options: Options, dice: dice::Dice) -> io::Result<i32> {
    let seed = seed(&options)?;
    let values = dice.roll(seed);
    let sum = values.iter().map(|&value| u32::from(value)).sum::<u32>();
    let counts = dice.counts(sum);
    let probability = counts.0 as f64 / counts.1 as f64;
    let (ways, total) = dice::reduce(counts);
    let mut output = io::stdout().lock();
    let animated = !options.no_animation;
    if presentation(&options, animated, output.is_terminal())? {
        let interrupts = Interrupts::new()?;
        let exhibit = || terminal::Exhibit {
            dice: Some(terminal::Roll {
                context: None,
                verbs: None,
                title: "",
                faces: dice.faces,
                values: values.clone(),
                threshold: None,
                probability: (values.len() > 1).then_some((ways, total)),
                next: None,
            }),
            ..Default::default()
        };
        let outcome = terminal::show(
            (),
            settings("DICE", &options, animated),
            &interrupts,
            |_, _| exhibit(),
            |_, _| None,
        )?;
        if let Err(status) = accepted(outcome) {
            return Ok(status);
        }
    }
    let result = if options.json {
        serde_json::to_writer(
            &mut output,
            &json!({
                "instrument": "dice", "dice": dice.to_string(), "values": values, "sum": sum,
                "probability": probability, "fraction": format!("{ways}/{total}"),
                "seed": seed.to_string(), "applied": false,
            }),
        )
        .map_err(io::Error::from)
        .and_then(|()| writeln!(output))
    } else {
        let faces = values
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(" · ");
        if values.len() > 1 {
            writeln!(
                output,
                "RDD / Dice {dice}\n{faces}\nSum {sum}: {ways}/{total} ({:.2}%)",
                probability * 100.0
            )
        } else {
            writeln!(output, "RDD / Dice {dice}\n{faces}")
        }
    };
    result.and_then(|()| output.flush()).map(|()| 0)
}

fn spin(options: Options) -> io::Result<i32> {
    let mut catalog = Catalog::demo();
    catalog.effort_policy = options.effort_policy;
    let mut draw = startup_draw(&catalog, &options)?;
    let mut stdout = io::stdout().lock();
    let animated = !options.no_animation;
    if presentation(&options, animated, stdout.is_terminal())? {
        let interrupts = Interrupts::new()?;
        match accepted(present_startup(
            draw,
            &options,
            animated,
            "DEMO CATALOG",
            &interrupts,
        )?) {
            Ok(result) => draw = result,
            Err(status) => return Ok(status),
        }
    }

    let output = if options.json {
        write_record(&draw, &mut stdout)
    } else {
        let record = draw.record();
        let show_guidance = !stdout.is_terminal() || terminal::guidance_fits(record.guidance);
        writeln!(
            stdout,
            "RDD / Demo draw\nModel     {}\nEffort    {}\nStrategy  {}",
            record.model.unwrap(),
            record.effort.unwrap(),
            record.strategy
        )
        .and_then(|_| {
            if show_guidance {
                writeln!(stdout, "\n{}", record.guidance)
            } else {
                Ok(())
            }
        })
    };
    match output.and_then(|_| stdout.flush()) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(0),
        result => result.map(|()| 0),
    }
}

fn launch(options: Options, run: RunOptions) -> io::Result<i32> {
    let animated = !options.no_animation && (run.animate || options.manual);
    let show = presentation(&options, animated, io::stderr().is_terminal())?;
    let launch = Launch::resolve(run.request)?;
    let (title, heading) = if launch.is_resume() {
        ("AGENT REQUEST", "RDD / Resume request")
    } else {
        ("AGENT STARTUP", "RDD / Launch request")
    };
    let interrupts = Interrupts::new()?;
    let catalog = launch.catalog(&interrupts);
    if let Some(status) = interrupts.status() {
        return Ok(i32::from(status));
    }
    let mut catalog = catalog?;
    if let Some(strategy) = run.strategy {
        catalog.strategies = vec![strategy];
    }
    catalog.effort_policy = options.effort_policy;
    let mut draw = startup_draw(&catalog, &options)?;
    if show {
        match accepted(present_startup(
            draw,
            &options,
            animated,
            title,
            &interrupts,
        )?) {
            Ok(result) => draw = result,
            Err(status) => return Ok(status),
        }
    }

    if run.dry_run {
        let mut stdout = io::stdout().lock();
        if options.json {
            write_record(&draw, &mut stdout)?;
        } else {
            write_launch_summary(&draw, "RDD / Draw", &mut stdout)?;
        }
        stdout.flush()?;
        return Ok(0);
    }

    let command = launch.command(&draw);
    {
        let mut stderr = io::stderr().lock();
        write_launch_summary(&draw, heading, &mut stderr)?;
        if launch.inherits_delegation() {
            writeln!(
                stderr,
                "Delegation  Inheritance requested (model{})",
                if draw.effort_id().is_some() {
                    " and effort"
                } else {
                    ""
                },
            )?;
        }
        stderr.flush()?;
    }
    if let Some(status) = interrupts.status() {
        return Ok(i32::from(status));
    }
    let harness = draw.harness().unwrap();
    let mut record = journal::Record::new(
        harness.command(),
        if launch.is_resume() {
            journal::Event::Request
        } else {
            journal::Event::Startup
        },
        journal::State::Requested,
        journal::Instrument::Reels,
    )
    .with_draw(&draw);
    record.session = launch.session().map(str::to_owned);
    journal::append(&record);
    agent::execute(command).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("could not start {}: {error}", harness.label()),
        )
    })
}

fn watch(machine: bool, view: terminal::Watch) -> io::Result<i32> {
    let interrupts = Interrupts::new()?;
    if !machine {
        if !terminal::available() {
            return Err(invalid(
                "rdd watch needs a terminal. Use rdd watch --json for a stream",
            ));
        }
        return terminal::watch(&interrupts, &view);
    }
    // Stream decisions committed after the observer starts.
    let (mut follower, _) = journal::Follower::open(0);
    let mut output = io::stdout().lock();
    while interrupts.status().is_none() {
        for record in follower
            .poll()
            .into_iter()
            .filter(|record| view.shows(record))
        {
            serde_json::to_writer(&mut output, &record)?;
            writeln!(output)?;
        }
        match output.flush() {
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Ok(0),
            result => result?,
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(0)
}

fn write_record(draw: &Draw<'_>, output: &mut impl Write) -> io::Result<()> {
    serde_json::to_writer(&mut *output, &draw.record())?;
    writeln!(output)
}

fn write_launch_summary(draw: &Draw<'_>, heading: &str, output: &mut impl Write) -> io::Result<()> {
    writeln!(
        output,
        "{heading}\nAgent     {}\nModel     {}\nEffort    {}\nStrategy  {}",
        draw.harness().unwrap().label(),
        draw.model_id().unwrap_or("Inherited"),
        draw.effort_id().unwrap_or("Inherited"),
        draw.strategy().0,
    )
}

fn main() {
    let command = match parse(env::args_os().skip(1)) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("rdd: {error}. See rdd --help.");
            std::process::exit(2);
        }
    };
    let result = match command {
        Command::Spin(options) => spin(options),
        Command::Run(options, run) => launch(options, run),
        Command::CodexLive(options) => codex_live(options),
        Command::LiveControl(thread, action, machine) => live_control(thread, &action, machine),
        Command::CodexCatalog(machine, native) => codex_catalog(machine, &native),
        Command::Wheel(options, sectors) => recovery(options, sectors),
        Command::Dice(options, dice) => roll(options, dice),
        Command::Galton(options, board, labels) => fall(options, board, labels),
        Command::Capsules(options, pool, draws) => capsules(options, pool, draws),
        Command::Agents(machine) => agents(machine),
        Command::Presentation => terminal::presentation(),
        Command::PresentationPreview(tour, example) => terminal::preview(tour, example.as_deref()),
        Command::Configure(options) => configure::run(options),
        Command::Hook(options) => Ok(hook::run(options)),
        Command::Delegate(pool) => Ok(hook::delegation::run(pool)),
        Command::Integrate(host, action, directory) => {
            integrate::integrate(host, action, directory)
        }
        Command::Draw(host, path, named) => integrate::draw(host, &path, named),
        Command::IntegrateClaude(action, settings) => hook::settings::integrate(action, settings),
        Command::HookProfile(path, delegate) => Ok(hook::run_profile(&path, delegate)),
        Command::ClaudeDraw(path, session_policy, named) => {
            hook::settings::draw_request(&path, session_policy, named)
        }
        Command::Watch(machine, view) => watch(machine, view),
        Command::Record => journal::submit(),
        Command::Help => write!(io::stdout().lock(), "{HELP}").map(|()| 0),
        Command::Version => {
            writeln!(io::stdout().lock(), "rdd {}", env!("CARGO_PKG_VERSION")).map(|()| 0)
        }
    };
    let status = match result {
        Ok(status) => status,
        // A reader that stops early, such as `rdd agents | head`, is not an error.
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => 0,
        Err(error) => {
            eprintln!("rdd: {error}");
            if error.kind() == io::ErrorKind::InvalidInput {
                2
            } else {
                1
            }
        }
    };
    std::process::exit(status);
}
