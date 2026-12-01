mod motion;
mod sample;
mod terminal;

use std::env;
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use sample::Draw;

const HELP: &str = "RDD — Roulette-Driven Development

Usage: rdd [spin] [OPTIONS]

  --manual        Wait for Enter or Space before spinning
  --no-animation  Show the result without reel motion
  --json          Write one JSON result to stdout
  --seed <u64>    Reproduce a draw from the demo catalog
  -h, --help      Print help
  -V, --version   Print version

Enter or Space skips the motion. Esc, q, or Ctrl+C cancels the draw.
Automatic spins use no animation when redirected or when using --json.
";

#[derive(Default)]
struct Options {
    manual: bool,
    no_animation: bool,
    json: bool,
    seed: Option<u64>,
}

enum Command {
    Spin(Options),
    Help,
    Version,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut args = args.into_iter().peekable();
    if args.peek().is_some_and(|arg| arg == "spin") {
        args.next();
    }
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--manual" => options.manual = true,
            "--no-animation" => options.no_animation = true,
            "--json" => options.json = true,
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "--seed" => {
                let value = args.next().ok_or("--seed requires a number")?;
                options.seed = Some(parse_seed(&value)?);
            }
            _ => match arg.strip_prefix("--seed=") {
                Some(value) => options.seed = Some(parse_seed(value)?),
                None => return Err(format!("unknown argument {arg:?}")),
            },
        }
    }
    Ok(Command::Spin(options))
}

fn parse_seed(value: &str) -> Result<u64, String> {
    value
        .parse()
        .map_err(|_| format!("invalid seed {value:?} (expected an unsigned 64-bit integer)"))
}

fn run(command: Command) -> io::Result<u8> {
    let mut stdout = io::stdout().lock();
    let options = match command {
        Command::Help => {
            write!(stdout, "{HELP}")?;
            return Ok(0);
        }
        Command::Version => {
            writeln!(stdout, "rdd {}", env!("CARGO_PKG_VERSION"))?;
            return Ok(0);
        }
        Command::Spin(options) => options,
    };

    let animated = !options.no_animation;
    let interactive = terminal::available();
    let present =
        options.manual || (animated && !options.json && stdout.is_terminal() && interactive);
    if options.manual && !interactive {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--manual requires a supported terminal on stdin and stderr",
        ));
    }

    let seed = match options.seed {
        Some(seed) => seed,
        None => getrandom::u64().map_err(|error| io::Error::other(error.to_string()))?,
    };
    let draw = Draw::sample(seed);
    if present && let Some(status) = terminal::show(draw, options.manual, animated)? {
        return Ok(status);
    }

    let result = draw.record();
    if options.json {
        serde_json::to_writer(&mut stdout, &result)?;
        writeln!(stdout)?;
    } else {
        let show_guidance = !stdout.is_terminal() || terminal::guidance_fits(result.guidance);
        writeln!(
            stdout,
            "RDD / Demo draw\nModel     {}\nEffort    {}\nStrategy  {}",
            result.model, result.effort, result.strategy
        )?;
        if show_guidance {
            writeln!(stdout, "\n{}", result.guidance)?;
        }
    }
    stdout.flush()?;
    Ok(0)
}

fn main() -> ExitCode {
    let command = match env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "arguments must be valid UTF-8".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()
        .and_then(parse)
    {
        Ok(command) => command,
        Err(error) => {
            eprintln!("rdd: {error}. See rdd --help.");
            return ExitCode::from(2);
        }
    };
    match run(command) {
        Ok(status) => ExitCode::from(status),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rdd: {error}");
            ExitCode::from(if error.kind() == io::ErrorKind::InvalidInput {
                2
            } else {
                1
            })
        }
    }
}
