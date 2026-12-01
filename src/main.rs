mod agent;
mod interrupt;
mod motion;
mod sample;
mod terminal;

use std::env;
use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};

use agent::{Launch, Request, invalid};
use interrupt::Interrupts;
use sample::{Catalog, Draw, Harness};

const HELP: &str = "RDD — Roulette-Driven Development

Usage: rdd [spin] [OPTIONS]
       rdd run <codex|claude|opencode>[,...] [OPTIONS] [-- NATIVE_OPTIONS]

  --manual         Wait for Enter or Space before spinning
  --no-animation   Use immediate presentation
  --json           Write one result to stdout (spin or run --dry-run)
  --seed <u64>     Replay against the same candidate catalog
  -h, --help       Print help
  -V, --version    Print version

Run options:
  --prompt <TASK>  Set the initial task (optional for interactive Claude Code)
  --model <ID>     Restrict a fixed agent to this model (repeatable)
  --effort <ID>    Fix the effort for a supported model
  --headless       Use the agent's noninteractive command
  --dry-run        Resolve and sample without starting an agent
  --animate        Show the instrument before starting the agent

Enter or Space skips the motion. Esc, q, or Ctrl+C cancels the draw.
";

#[derive(Default)]
struct Options {
    manual: bool,
    no_animation: bool,
    json: bool,
    seed: Option<u64>,
}

struct RunOptions {
    request: Request,
    dry_run: bool,
    animate: bool,
}

enum Command {
    Spin(Options),
    Run(Options, RunOptions),
    Help,
    Version,
}

fn parse(args: impl IntoIterator<Item = OsString>) -> io::Result<Command> {
    let mut args = args.into_iter().peekable();
    let mut run = None;
    match args.peek().and_then(|arg| arg.to_str()) {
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
                    forwarded: Vec::new(),
                },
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
                    "--headless" => run.request.headless = true,
                    "--dry-run" => run.dry_run = true,
                    "--animate" => run.animate = true,
                    _ => return Err(invalid(format!("unknown argument {arg:?}"))),
                }
            }
        }
    }

    if let Some(run) = run {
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
    options.seed.map_or_else(
        || getrandom::u64().map_err(|error| io::Error::other(error.to_string())),
        Ok,
    )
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

fn spin(options: Options) -> io::Result<i32> {
    let catalog = Catalog::demo();
    let draw = catalog.sample(seed(&options)?).unwrap();
    let mut stdout = io::stdout().lock();
    let animated = !options.no_animation;
    if presentation(&options, animated, stdout.is_terminal())? {
        let interrupts = Interrupts::new()?;
        if let Some(status) = terminal::show(
            &draw.selections(),
            "DEMO CATALOG",
            options.manual,
            animated,
            &interrupts,
        )? {
            return Ok(i32::from(status));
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
    let seed = seed(&options)?;
    let interrupts = Interrupts::new()?;
    let catalog = launch.catalog(&interrupts);
    if let Some(status) = interrupts.status() {
        return Ok(i32::from(status));
    }
    let catalog = catalog?;
    let draw = catalog
        .sample(seed)
        .ok_or_else(|| invalid("no eligible agent configurations"))?;
    if show
        && let Some(status) = terminal::show(
            &draw.selections(),
            "AGENT STARTUP",
            options.manual,
            animated,
            &interrupts,
        )?
    {
        return Ok(i32::from(status));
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
        write_launch_summary(&draw, "RDD / Launch request", &mut stderr)?;
        stderr.flush()?;
    }
    if let Some(status) = interrupts.status() {
        return Ok(i32::from(status));
    }
    let harness = draw.harness().unwrap();
    agent::execute(command).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("could not start {}: {error}", harness.label()),
        )
    })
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
        Command::Help => write!(io::stdout().lock(), "{HELP}").map(|()| 0),
        Command::Version => {
            writeln!(io::stdout().lock(), "rdd {}", env!("CARGO_PKG_VERSION")).map(|()| 0)
        }
    };
    let status = match result {
        Ok(status) => status,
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
