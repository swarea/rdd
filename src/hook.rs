use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fs4::fs_std::FileExt;
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::journal::{self, Dimension, Event as Moment, Instrument, Record, Roll, State};
use crate::{entropy, wheel::Wheel};

pub mod delegation;
pub mod settings;

const MAX_EVENT: u64 = 256 * 1024;
const COOLDOWN_SECONDS: u64 = 60;
const SESSION_LIMIT: usize = 3;
const RECORD_SIZE: usize = 40;

pub struct Options {
    pub state_dir: PathBuf,
    pub chance: u8,
}

#[derive(Deserialize)]
struct Event {
    hook_event_name: String,
    tool_name: String,
    session_id: String,
    tool_use_id: String,
    tool_input: ToolInput,
    error: String,
    #[serde(default)]
    is_interrupt: bool,
}

#[derive(Deserialize)]
struct ToolInput {
    command: String,
}

/// Run a hook installed by `rdd integrate claude`, configured by its profile.
pub fn run_profile(profile: &std::path::Path, delegate: bool) -> i32 {
    // The event names the conversation, which may have chosen its own profile.
    let mut event = Vec::new();
    if let Err(error) = io::stdin().lock().take(1 << 20).read_to_end(&mut event) {
        return respond(Err(error));
    }
    let session = serde_json::from_slice::<Value>(&event)
        .ok()
        .and_then(|value| value["session_id"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let path = match session_profile(profile, &session) {
        Ok(path) => path,
        Err(error) => return respond(Err(error)),
    };
    let profile = match settings::Profile::load_selected(&path, path != profile) {
        Ok(profile) => profile,
        Err(error) => {
            // A subagent launched under a profile that cannot be read runs
            // natively; the journal says so, as the request module does.
            if delegate && delegation::spawns_subagent(&event) {
                let mut record = Record::new(
                    "claude",
                    Moment::Delegation,
                    State::Unmanaged,
                    Instrument::Reels,
                );
                record.session = Some(session.clone()).filter(|id| !id.is_empty());
                journal::append(&record);
            }
            return respond(Err(error));
        }
    };
    if delegate {
        return match profile.delegation() {
            Ok(Some(pool)) => delegation::run_with(Ok(pool), event.as_slice()),
            Ok(None) => 0,
            Err(error) => respond(Err(error)),
        };
    }
    if profile.recovery_chance() == 0 {
        return 0;
    }
    match journal::directory() {
        Some(state) => respond(observe(receive(
            event.as_slice(),
            &Options {
                state_dir: state.join("recovery"),
                chance: profile.recovery_chance(),
            },
            unix_seconds(),
        ))),
        None => respond(Err(crate::agent::invalid(
            "recovery needs a state directory. Set RDD_STATE_DIR to an absolute path",
        ))),
    }
}

/// The profile a Claude Code conversation uses: the one it chose with
/// `/rdd profile`, else the one its process was launched with through
/// `RDD_PROFILE`, else the default beside the settings.
pub(crate) fn session_profile(
    default: &std::path::Path,
    session: &str,
) -> io::Result<std::path::PathBuf> {
    let chosen = std::env::var("RDD_CLAUDE_PROFILE").ok().and_then(|value| {
        let (owner, name) = value.split_once('=')?;
        (!session.is_empty() && owner == session).then(|| name.to_owned())
    });
    match chosen.or_else(|| {
        std::env::var("RDD_PROFILE")
            .ok()
            .filter(|name| !name.is_empty())
    }) {
        Some(name) if name == "default" => Ok(default.to_path_buf()),
        Some(name) => crate::integrate::named_profile(default, &name),
        None => Ok(default.to_path_buf()),
    }
}

/// The native module sets this for the host process that owns the paused
/// conversation. Other native sessions may still inherit the environment.
fn session_paused(session: &str) -> bool {
    !session.is_empty()
        && std::env::var("RDD_CLAUDE_PAUSED_SESSION").is_ok_and(|paused| paused == session)
}

pub fn run(options: Options) -> i32 {
    respond(observe(receive(
        io::stdin().lock(),
        &options,
        unix_seconds(),
    )))
}

/// Record a committed decision for observers and keep the host response.
fn observe(result: io::Result<(Option<Value>, Option<Record>)>) -> io::Result<Option<Value>> {
    result.map(|(response, record)| {
        if let Some(record) = record {
            journal::append(&record);
        }
        response
    })
}

fn respond(result: io::Result<Option<Value>>) -> i32 {
    match result {
        Ok(Some(response)) => {
            let mut output = io::stdout().lock();
            let _ = serde_json::to_writer(&mut output, &response)
                .map_err(io::Error::from)
                .and_then(|()| writeln!(output));
        }
        Ok(None) => {}
        Err(error) => eprintln!("rdd hook: {error}"),
    }
    // Without a response the host continues with its native behavior.
    0
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn read_event<T: serde::de::DeserializeOwned>(input: impl Read) -> io::Result<Option<T>> {
    let mut bytes = Vec::new();
    input.take(MAX_EVENT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_EVENT {
        return Ok(None);
    }
    Ok(serde_json::from_slice(&bytes).ok())
}

fn receive(
    input: impl Read,
    options: &Options,
    now: u64,
) -> io::Result<(Option<Value>, Option<Record>)> {
    let Some(event) = read_event::<Event>(input)? else {
        return Ok((None, None));
    };
    if session_paused(&event.session_id) || !event.eligible() || options.chance == 0 {
        return Ok((None, None));
    }
    let session_id = event.session_id.clone();

    let source = b"claude";
    let session = event.session_id.as_bytes();
    let event_id = event.tool_use_id.as_bytes();
    let activation = entropy::seed(b"recovery-activation-v1", &[source, session, event_id]);
    let mut trigger = ChaCha8Rng::seed_from_u64(activation);
    // A percentile roll: intervene when it is at most the chance. This is
    // the same event as a value in 0..100 falling below the chance.
    let roll = trigger.random_range(0..100) + 1;
    let percentile = Roll {
        faces: 100,
        values: vec![roll as u16],
        threshold: Some(u32::from(options.chance)),
    };
    if roll > u32::from(options.chance) {
        let mut record = Record::new(
            "claude",
            Moment::Recovery,
            State::Declined,
            Instrument::Dice,
        );
        record.session = Some(session_id);
        record.roll = Some(percentile);
        return Ok((None, Some(record)));
    }

    let session = entropy::digest(b"recovery-session-v1", &[source, session]);
    let event = entropy::digest(b"recovery-event-v1", &[&session, event_id]);
    match claim(&options.state_dir, &session, &event, now)? {
        Claim::Granted => {}
        // A repeated delivery was decided when it was first claimed.
        Claim::Repeated => return Ok((None, None)),
        Claim::Limited => {
            let mut record =
                Record::new("claude", Moment::Recovery, State::Limited, Instrument::Dice);
            record.session = Some(session_id);
            record.roll = Some(percentile);
            return Ok((None, Some(record)));
        }
    }

    let wheel = Wheel::recovery();
    let draw = wheel.sample(entropy::seed(b"recovery-outcome-v1", &[&event]));
    let declined = draw.sector().id == "continue";
    let mut record = Record::new(
        "claude",
        Moment::Recovery,
        if declined {
            State::Declined
        } else {
            State::Advised
        },
        Instrument::Wheel,
    );
    record.session = Some(session_id);
    record.roll = Some(percentile);
    record.dimensions.push(Dimension {
        roll: None,
        name: "recovery".into(),
        labels: wheel
            .sectors()
            .iter()
            .map(|sector| sector.label.clone())
            .collect(),
        selected: draw.selected,
        weights: Some(wheel.sectors().iter().map(|sector| sector.weight).collect()),
        total: None,
        path: None,
        from: None,
        capsules: None,
    });
    record.selection.outcome = Some(draw.sector().id.clone());
    record.seed = Some(draw.seed.to_string());
    record.fingerprint = Some(wheel.fingerprint());
    if declined {
        return Ok((None, Some(record)));
    }
    let context = format!(
        "RDD recovery / {}. {} Use this as optional diagnostic guidance within the original task and existing permissions.",
        draw.sector().label,
        draw.guidance().unwrap()
    );
    let response = json!({
        "hookSpecificOutput": {
            "hookEventName": "PostToolUseFailure",
            "additionalContext": context
        }
    });
    Ok((Some(response), Some(record)))
}

impl Event {
    fn eligible(&self) -> bool {
        if self.hook_event_name != "PostToolUseFailure"
            || self.tool_name != "Bash"
            || self.is_interrupt
            || self.session_id.is_empty()
            || self.tool_use_id.is_empty()
        {
            return false;
        }
        let Some(code) = self
            .error
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("Exit code "))
            .and_then(|code| code.parse::<u8>().ok())
        else {
            return false;
        };
        if code == 0 || code >= 124 {
            return false;
        }

        // Match a small set of simple, foreground build/test commands.
        // Shell substitutions, compound commands and redirects are ambiguous.
        let command = &self.tool_input.command;
        if !command
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b" _-./:=".contains(&byte))
        {
            return false;
        }
        let args = command.split_ascii_whitespace().collect::<Vec<_>>();
        let build_or_test = matches!(
            args.as_slice(),
            ["cargo", "test" | "check" | "build", ..]
                | ["go", "test" | "build", ..]
                | ["npm", "test", ..]
                | ["npm", "run", "test" | "build", ..]
                | ["pytest", ..]
                | ["python" | "python3", "-m", "pytest", ..]
        );
        let error = self.error.to_ascii_lowercase();
        build_or_test
            && ![
                "permission denied",
                "operation not permitted",
                "access denied",
                "not authorized",
                "unauthorized",
                "authentication",
                "rate limit",
                "too many requests",
                "http 401",
                "http 403",
                "http 429",
                "timed out",
                "cancelled",
                "canceled",
                "interrupted",
            ]
            .iter()
            .any(|pattern| error.contains(pattern))
    }
}

/// Whether a session may receive recovery for an event.
#[derive(Debug, PartialEq, Eq)]
enum Claim {
    Granted,
    /// The same event was already claimed, or is being claimed now.
    Repeated,
    /// The session is within its cooldown or has reached its limit.
    Limited,
}

fn claim(directory: &Path, session: &[u8; 32], event: &[u8; 32], now: u64) -> io::Result<Claim> {
    fs::create_dir_all(directory)?;
    let mut options = OpenOptions::new();
    options.create(true).append(true).read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(directory.join(format!("{}.log", entropy::hex(session))))?;
    if !FileExt::try_lock_exclusive(&file)? {
        return Ok(Claim::Repeated);
    }
    file.rewind()?;
    let mut records = Vec::new();
    (&mut file)
        .take((SESSION_LIMIT * RECORD_SIZE + 1) as u64)
        .read_to_end(&mut records)?;
    let (records, remainder) = records.as_chunks::<RECORD_SIZE>();
    if records.iter().any(|record| &record[8..] == event) {
        return Ok(Claim::Repeated);
    }
    let cooling = records.iter().any(|record| {
        let timestamp = u64::from_le_bytes(record[..8].try_into().unwrap());
        now.saturating_sub(timestamp) < COOLDOWN_SECONDS
    });
    if records.len() >= SESSION_LIMIT || !remainder.is_empty() || cooling {
        return Ok(Claim::Limited);
    }
    let mut record = [0; RECORD_SIZE];
    record[..8].copy_from_slice(&now.to_le_bytes());
    record[8..].copy_from_slice(event);
    file.write_all(&record)?;
    Ok(Claim::Granted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> Event {
        serde_json::from_value(json!({
            "hook_event_name": "PostToolUseFailure", "tool_name":"Bash",
            "session_id": "session", "tool_use_id": "call",
            "tool_input": { "command": "cargo test --manifest-path temp/Cargo.toml" },
            "error": "Exit code 101\nerror: test failed"
        }))
        .unwrap()
    }

    #[test]
    fn eligibility_rejects_non_builds_no_execution_and_mixed_commands() {
        assert!(payload().eligible());
        for cmd in [
            "rg pattern",
            "cargo test || true",
            "cargo test &",
            "cargo test; echo done",
            "echo cargo test",
        ] {
            let mut event = payload();
            event.tool_input.command = cmd.into();
            assert!(!event.eligible(), "{cmd}");
        }
        for error in [
            "Exit code 126",
            "Exit code 101\nauthentication required",
            "Cannot start shell",
            "Exit code 130",
        ] {
            let mut event = payload();
            event.error = error.into();
            assert!(!event.eligible(), "{error}");
        }
        let mut event = payload();
        event.is_interrupt = true;
        assert!(!event.eligible());
    }

    #[test]
    fn activation_rolls_keep_their_outcomes() {
        // The percentile roll an event receives must not change between
        // builds, or recorded decisions would no longer match.
        let roll = |tool: &[u8]| {
            let seed = entropy::seed(b"recovery-activation-v1", &[b"claude", b"session", tool]);
            ChaCha8Rng::seed_from_u64(seed).random_range(0..100) + 1
        };
        assert_eq!(
            [roll(b"call-1"), roll(b"call-2"), roll(b"call-3")],
            [70u32, 91, 11]
        );
    }

    #[test]
    fn session_limit_cooldown_and_duplicate_ids_are_independent() {
        let dir = std::env::temp_dir().join(format!("rdd-hook-test-{}", std::process::id()));
        assert!(!dir.exists());
        let first = [1; 32];
        let second = [2; 32];
        let a = [11; 32];
        assert_eq!(claim(&dir, &first, &a, 100).unwrap(), Claim::Granted);
        assert_eq!(claim(&dir, &first, &[12; 32], 120).unwrap(), Claim::Limited);
        assert_eq!(claim(&dir, &second, &a, 120).unwrap(), Claim::Granted);
        assert_eq!(claim(&dir, &first, &a, 180).unwrap(), Claim::Repeated);
        assert_eq!(claim(&dir, &first, &[13; 32], 180).unwrap(), Claim::Granted);
        assert_eq!(claim(&dir, &first, &[14; 32], 240).unwrap(), Claim::Granted);
        assert_eq!(claim(&dir, &first, &[15; 32], 310).unwrap(), Claim::Limited);
        assert_eq!(claim(&dir, &first, &a, 400).unwrap(), Claim::Repeated);
        fs::remove_dir_all(dir).unwrap();
    }
}
