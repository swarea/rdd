//! A bounded local record of committed decisions for optional observers.
//!
//! Producers append one JSON line per decision. Lock waits are bounded
//! and a recording failure never fails the agent request.
//! Records carry identifiers and the presented candidates, not prompts.

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fs4::fs_std::FileExt;
use serde::{Deserialize, Serialize};

use crate::agent::{invalid, valid_id};
use crate::sample::{self, Draw};

const FILE: &str = "decisions.jsonl";
const PREVIOUS: &str = "decisions.1.jsonl";
const LOCK: &str = "decisions.lock";
const LOCK_WAIT: Duration = Duration::from_millis(750);
const MAX_JOURNAL: u64 = 256 * 1024;
pub const MAX_RECORD: u64 = 32 * 1024;
const MAX_DIMENSIONS: usize = 8;
const MAX_LABELS: usize = 256;
const MAX_LABEL: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Startup,
    Request,
    Delegation,
    Recovery,
    /// A timed redraw applied at a boundary inside a running request.
    Interval,
}

impl Event {
    pub fn label(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::Request => "request",
            Self::Delegation => "delegation",
            Self::Recovery => "recovery",
            Self::Interval => "interval",
        }
    }
}

/// How far the decision reached. RDD records only what it knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Passed to the host as launch options or tool input.
    Requested,
    /// The host reported the selected settings as configured.
    Configured,
    /// An earlier draw stays in effect.
    Held,
    /// A native selection replaced the drawn settings.
    Overridden,
    /// The session explicitly returned to native settings.
    Native,
    /// Guidance was sent to the agent.
    Advised,
    /// The draw landed on an outcome that needs no action.
    Declined,
    /// The settings could not be applied. The host ran without RDD.
    Unmanaged,
    /// An activating roll met the session's cooldown or limit.
    Limited,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::Configured => "configured",
            Self::Held => "held",
            Self::Overridden => "override",
            Self::Native => "native",
            Self::Advised => "advised",
            Self::Declined => "no action",
            Self::Unmanaged => "unmanaged",
            Self::Limited => "limited",
        }
    }

    /// A fresh stochastic outcome that an instrument can present.
    pub fn drawn(self) -> bool {
        matches!(
            self,
            Self::Requested | Self::Configured | Self::Advised | Self::Declined | Self::Limited
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Instrument {
    Reels,
    Wheel,
    Dice,
}

/// A roll of identical dice, and the threshold an activation roll meets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roll {
    pub faces: u16,
    pub values: Vec<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<u32>,
}

/// One presented dimension: its candidates in instrument order and the
/// index that the draw selected.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dimension {
    pub name: String,
    pub labels: Vec<String>,
    pub selected: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weights: Option<Vec<u32>>,
    /// For a deck: the number of cards in the full deck.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<usize>,
    /// For a Galton board: each bounce, `L` or `R`. The labels are its bins
    /// in order, and the number of `R` is the selected bin. For a walk: its
    /// one step, down (`L`) or up (`R`) from `from`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// For a walk: the candidate it stepped from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<usize>,
    /// For a capsule pool: each outcome's capsules in a full pool. `weights`
    /// then holds the capsules left before the draw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capsules: Option<Vec<u32>>,
    /// For a renewal gate: the percentile die's face, from 1 to 100. The
    /// labels are `keep` and `redraw`, `weights` their chances in percent,
    /// and the gate redraws when the face is at most the redraw chance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roll: Option<u16>,
}

impl Dimension {
    /// The recorded fall, only when it is consistent with the selection, so a
    /// presentation never shows a path that did not decide this outcome.
    pub fn fall(&self) -> Option<Vec<bool>> {
        if self.from.is_some() {
            return None;
        }
        let path = self.path.as_deref()?;
        let fall = path
            .chars()
            .map(|bounce| match bounce {
                'L' => Some(false),
                'R' => Some(true),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        (fall.len() + 1 == self.labels.len()
            && crate::galton::bin(&fall) == self.selected
            && fall.len() <= MAX_FALL)
            .then_some(fall)
    }
}

impl Dimension {
    /// The recorded renewal gate as (face, redraw chance), only when the
    /// face decides the recorded outcome.
    pub fn gate(&self) -> Option<(u16, u8)> {
        let face = self.roll?;
        let chance = *self.weights.as_ref()?.get(1)?;
        let consistent = self.name == "renewal"
            && self.labels == ["keep", "redraw"]
            && self.weights.as_deref() == Some(&[100 - chance, chance][..])
            && (1..=99).contains(&chance)
            && (1..=100).contains(&face)
            && self.selected == usize::from(u32::from(face) <= chance);
        consistent.then_some((face, chance as u8))
    }

    /// The recorded walk step, `true` upward, only when it leads from `from`
    /// to the selection, so a presentation never shows a move that did not
    /// decide this outcome.
    pub fn walk(&self) -> Option<(usize, bool)> {
        let from = self.from?;
        let up = match self.path.as_deref()? {
            "L" => false,
            "R" => true,
            _ => return None,
        };
        let count = self.labels.len();
        (count >= 2 && from < count && crate::sample::step(from, up, count) == self.selected)
            .then_some((from, up))
    }
}

/// The longest recorded Galton path, as long as exact counts stay in range.
pub const MAX_FALL: usize = 64;

/// A ball's path as recorded.
pub fn path(fall: &[bool]) -> Option<String> {
    (!fall.is_empty()).then(|| {
        fall.iter()
            .map(|&right| if right { 'R' } else { 'L' })
            .collect()
    })
}

/// Exact identifiers of the selection, kept apart from display labels.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Selection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub v: u8,
    pub time_ms: u64,
    pub host: String,
    pub event: Event,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub state: State,
    pub instrument: Instrument,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dimensions: Vec<Dimension>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roll: Option<Roll>,
    #[serde(default)]
    pub selection: Selection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

impl Record {
    pub fn new(host: &str, event: Event, state: State, instrument: Instrument) -> Self {
        Self {
            v: 1,
            time_ms: now_ms(),
            host: host.to_owned(),
            event,
            session: None,
            parent: None,
            state,
            instrument,
            dimensions: Vec::new(),
            roll: None,
            selection: Selection::default(),
            seed: None,
            fingerprint: None,
        }
    }

    /// Record the reels and identifiers of a hierarchical draw.
    pub fn with_draw(mut self, draw: &Draw<'_>) -> Self {
        self.dimensions = dimensions(draw);
        let record = draw.record();
        self.selection = Selection {
            agent: record.agent.map(|agent| agent.command().to_owned()),
            provider: record.provider.map(str::to_owned),
            model: record.model.map(str::to_owned),
            effort: record.effort.map(str::to_owned),
            strategy: Some(record.strategy.to_owned()),
            outcome: None,
        };
        self.seed = Some(record.seed);
        self.fingerprint = record.fingerprint;
        self
    }

    pub fn validate(&self) -> io::Result<()> {
        let id = |value: &Option<String>| value.as_deref().is_none_or(valid_id);
        let selection = &self.selection;
        if self.v != 1
            || !valid_id(&self.host)
            || self.host.len() > 32
            || !id(&self.session)
            || !id(&self.parent)
            || ![
                &selection.agent,
                &selection.provider,
                &selection.model,
                &selection.effort,
                &selection.strategy,
                &selection.outcome,
            ]
            .into_iter()
            .all(|value| value.as_deref().is_none_or(|text| text.len() <= MAX_LABEL))
            || self.dimensions.len() > MAX_DIMENSIONS
        {
            return Err(invalid("invalid decision record"));
        }
        if let Some(roll) = &self.roll
            && (!(2..=crate::dice::MAX_FACES).contains(&roll.faces)
                || roll.values.is_empty()
                || roll.values.len() > usize::from(crate::dice::MAX_COUNT)
                || roll
                    .values
                    .iter()
                    .any(|&value| value == 0 || value > roll.faces))
        {
            return Err(invalid("invalid decision roll"));
        }
        for dimension in &self.dimensions {
            if dimension.name.is_empty()
                || dimension.name.len() > 32
                || dimension.labels.is_empty()
                || dimension.labels.len() > MAX_LABELS
                || dimension.selected >= dimension.labels.len()
                || dimension.labels.iter().any(|label| label.len() > MAX_LABEL)
                || dimension.weights.as_ref().is_some_and(|weights| {
                    weights.len() != dimension.labels.len() || weights.iter().all(|&w| w == 0)
                })
                || dimension
                    .total
                    .is_some_and(|total| total < dimension.labels.len() || total > MAX_LABELS)
            {
                return Err(invalid("invalid decision dimension"));
            }
        }
        Ok(())
    }
}

/// The reels that a draw presents, in instrument order.
pub fn dimensions(draw: &Draw<'_>) -> Vec<Dimension> {
    draw.selections()
        .into_iter()
        .map(|selection| Dimension {
            roll: None,
            name: name(selection.dimension).to_owned(),
            labels: selection
                .labels
                .into_iter()
                .take(MAX_LABELS)
                .map(|label| label.chars().take(MAX_LABEL / 4).collect())
                .collect(),
            selected: selection.selected.min(MAX_LABELS - 1),
            weights: None,
            total: None,
            path: path(&selection.fall),
            from: selection.from,
            capsules: None,
        })
        .collect()
}

fn name(dimension: sample::Dimension) -> &'static str {
    match dimension {
        sample::Dimension::Agent => "agent",
        sample::Dimension::Model => "model",
        sample::Dimension::Effort => "effort",
        sample::Dimension::Strategy => "strategy",
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn directory() -> Option<PathBuf> {
    if let Some(path) = env::var_os("RDD_STATE_DIR").map(PathBuf::from) {
        return path.is_absolute().then_some(path);
    }
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let base = if cfg!(windows) {
        absolute("LOCALAPPDATA")?
    } else if cfg!(target_os = "macos") {
        env::home_dir()?.join("Library").join("Application Support")
    } else {
        absolute("XDG_STATE_HOME")
            .or_else(|| Some(env::home_dir()?.join(".local").join("state")))?
    };
    Some(base.join("rdd"))
}

fn enabled() -> bool {
    env::var("RDD_JOURNAL").map_or(true, |value| value != "off")
}

/// Append a record. Observation is optional, so failures stay silent.
pub fn append(record: &Record) {
    let _ = record_if_enabled(record);
}

fn record_if_enabled(record: &Record) -> io::Result<()> {
    if !enabled() {
        return Ok(());
    }
    let directory = directory().ok_or_else(|| {
        io::Error::other("no journal directory available; RDD_STATE_DIR must be absolute")
    })?;
    write(&directory, record)
}

fn private(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

fn write(directory: &Path, record: &Record) -> io::Result<()> {
    record.validate()?;
    let mut line = serde_json::to_vec(record)?;
    line.push(b'\n');
    if line.len() as u64 > MAX_RECORD {
        return Err(invalid("decision record is too large"));
    }
    fs::create_dir_all(directory)
        .map_err(|error| journal_error("create journal directory", error))?;
    // A separate lock file lets the journal rotate under writers.
    let lock = private(OpenOptions::new().create(true).truncate(false).write(true))
        .open(directory.join(LOCK))
        .map_err(|error| journal_error("open journal lock", error))?;
    lock_for_append(&lock)?;
    let result = append_line(directory, line);
    // Release the OS lock promptly even on an append error. Closing the
    // handle still releases it if explicit unlock fails after a commit.
    let _ = FileExt::unlock(&lock);
    result
}

fn journal_error(operation: &str, error: io::Error) -> io::Error {
    io::Error::other(format!("could not {operation}: {error}"))
}

fn lock_for_append(lock: &File) -> io::Result<()> {
    let start = Instant::now();
    let mut pause = Duration::from_millis(1);
    while start.elapsed() < LOCK_WAIT {
        if FileExt::try_lock_exclusive(lock)
            .map_err(|error| journal_error("acquire journal lock", error))?
        {
            return Ok(());
        }
        let remaining = LOCK_WAIT.saturating_sub(start.elapsed());
        std::thread::sleep(pause.min(remaining));
        pause = (pause * 2).min(Duration::from_millis(8));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        format!(
            "journal lock remained busy for {} ms",
            LOCK_WAIT.as_millis()
        ),
    ))
}

fn append_line(directory: &Path, mut line: Vec<u8>) -> io::Result<()> {
    let path = directory.join(FILE);
    if fs::metadata(&path).is_ok_and(|metadata| metadata.len() > MAX_JOURNAL) {
        fs::rename(&path, directory.join(PREVIOUS))
            .map_err(|error| journal_error("rotate journal", error))?;
    }
    let mut file = private(OpenOptions::new().create(true).read(true).append(true))
        .open(&path)
        .map_err(|error| journal_error("open journal for append", error))?;
    // An interrupted write may leave an unfinished line. Delimit it without
    // truncating bytes a follower may already have read.
    let length = file
        .metadata()
        .map_err(|error| journal_error("inspect journal tail", error))?
        .len();
    if length > 0 {
        let mut last = [0];
        file.seek(SeekFrom::Start(length - 1))
            .and_then(|_| file.read_exact(&mut last))
            .map_err(|error| journal_error("inspect journal tail", error))?;
        if last[0] != b'\n' {
            line.insert(0, b'\n');
        }
    }
    file.write_all(&line)
        .map_err(|error| journal_error("append decision record", error))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileId(u64, u64);

#[cfg(unix)]
fn file_id(file: &File) -> io::Result<FileId> {
    use std::os::unix::fs::MetadataExt;
    file.metadata()
        .map(|metadata| FileId(metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn file_id(file: &File) -> io::Result<FileId> {
    use std::mem::MaybeUninit;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandle;

    let mut info = MaybeUninit::uninit();
    // The live File supplies the handle and the API initializes info on success.
    let info = unsafe {
        if GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) == 0 {
            return Err(io::Error::last_os_error());
        }
        info.assume_init()
    };
    Ok(FileId(
        info.dwVolumeSerialNumber.into(),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

/// Read new complete records across the current and previous journal files.
pub struct Follower {
    path: Option<PathBuf>,
    file: Option<FileId>,
    offset: u64,
    partial: Vec<u8>,
}

impl Follower {
    /// Start at the end of the journal and return its most recent records.
    pub fn open(recent: usize) -> (Self, Vec<Record>) {
        Self::at(directory().map(|directory| directory.join(FILE)), recent)
    }

    fn at(path: Option<PathBuf>, recent: usize) -> (Self, Vec<Record>) {
        let mut follower = Self {
            path,
            file: None,
            offset: 0,
            partial: Vec::new(),
        };
        let mut records = follower.poll();
        let skip = records.len().saturating_sub(recent);
        records.drain(..skip);
        (follower, records)
    }

    pub fn poll(&mut self) -> Vec<Record> {
        let Some(path) = &self.path else {
            return Vec::new();
        };
        let Ok(mut file) = File::open(path) else {
            return Vec::new();
        };
        let Ok(id) = file_id(&file) else {
            return Vec::new();
        };
        let mut records = Vec::new();
        if let Some(previous) = self.file
            && previous != id
        {
            // Drain the unread part of the old file if one rotation still
            // separates it from the current file.
            if let Ok(mut old) = File::open(path.with_file_name(PREVIOUS))
                && file_id(&old).is_ok_and(|id| id == previous)
            {
                records.extend(self.read(&mut old));
            }
            self.offset = 0;
            self.partial.clear();
        }
        self.file = Some(id);
        records.extend(self.read(&mut file));
        records
    }

    fn read(&mut self, file: &mut File) -> Vec<Record> {
        let Ok(length) = file.metadata().map(|metadata| metadata.len()) else {
            return Vec::new();
        };
        if length < self.offset {
            self.offset = 0;
            self.partial.clear();
        }
        let mut bytes = Vec::new();
        if file.seek(SeekFrom::Start(self.offset)).is_err()
            || file.take(MAX_JOURNAL * 2).read_to_end(&mut bytes).is_err()
        {
            return Vec::new();
        }
        self.offset += bytes.len() as u64;
        self.partial.extend_from_slice(&bytes);
        let Some(end) = self.partial.iter().rposition(|&byte| byte == b'\n') else {
            if self.partial.len() as u64 > MAX_RECORD {
                self.partial.clear();
            }
            return Vec::new();
        };
        let complete = self.partial.drain(..=end).collect::<Vec<_>>();
        complete
            .split(|&byte| byte == b'\n')
            .filter_map(|line| serde_json::from_slice::<Record>(line).ok())
            .filter(|record| record.validate().is_ok())
            .collect()
    }
}

/// Validate a record from a host integration and append it.
pub fn submit() -> io::Result<i32> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_RECORD + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RECORD {
        return Err(invalid("decision record is too large"));
    }
    let mut record: Record = serde_json::from_slice(&bytes)
        .map_err(|error| invalid(format!("invalid decision record: {error}")))?;
    record.validate()?;
    let now = now_ms();
    record.time_ms = if record.time_ms == 0 {
        now
    } else {
        record.time_ms.min(now)
    };
    record_if_enabled(&record)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writers_rotate_and_followers_resume_from_the_new_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE);
        let (mut follower, recent) = Follower::at(Some(path.clone()), 10);
        assert!(recent.is_empty());
        let catalog = sample::Catalog::demo();
        let record = Record::new("pi", Event::Request, State::Configured, Instrument::Reels)
            .with_draw(&catalog.sample(7).unwrap());
        write(directory.path(), &record).unwrap();
        assert_eq!(follower.poll(), vec![record.clone()]);
        assert!(follower.poll().is_empty());

        // A partial line waits for its newline.
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        let line = serde_json::to_vec(&record).unwrap();
        file.write_all(&line[..10]).unwrap();
        assert!(follower.poll().is_empty());
        file.write_all(&line[10..]).unwrap();
        file.write_all(b"\nnot json\n").unwrap();
        assert_eq!(follower.poll(), vec![record.clone()]);

        let filler = vec![b' '; MAX_JOURNAL as usize];
        file.write_all(&filler).unwrap();
        file.write_all(b"\n").unwrap();
        follower.poll();
        write(directory.path(), &record).unwrap();
        assert!(directory.path().join(PREVIOUS).exists());
        assert_eq!(follower.poll(), vec![record.clone()]);
        let (_, recent) = Follower::at(Some(path), 10);
        assert_eq!(recent, vec![record]);
    }

    #[test]
    fn follower_drains_unread_records_when_rotation_reuses_the_same_offset() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE);
        let record = |session: &str| {
            let mut record = Record::new("pi", Event::Request, State::Held, Instrument::Reels);
            record.session = Some(session.into());
            record
        };
        write(directory.path(), &record("first")).unwrap();
        let (mut follower, _) = Follower::at(Some(path.clone()), 0);
        write(directory.path(), &record("last-in-old-file")).unwrap();
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&vec![b' '; MAX_JOURNAL as usize]).unwrap();
        file.write_all(b"\n").unwrap();
        drop(file);
        let new = record("first-in-new-file");
        write(directory.path(), &new).unwrap();
        assert_eq!(
            follower
                .poll()
                .iter()
                .map(|r| r.session.as_deref().unwrap())
                .collect::<Vec<_>>(),
            ["last-in-old-file", "first-in-new-file"]
        );
        assert!(follower.poll().is_empty());
    }

    #[test]
    fn interrupted_line_cannot_consume_the_next_record() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE);
        fs::write(&path, b"{\"v\":1,\"host\":").unwrap();
        let (mut follower, recent) = Follower::at(Some(path), 10);
        assert!(recent.is_empty());
        let record = Record::new("pi", Event::Request, State::Held, Instrument::Reels);
        write(directory.path(), &record).unwrap();
        assert_eq!(follower.poll(), vec![record]);
    }

    #[test]
    fn validation_rejects_out_of_range_presentations() {
        let mut record = Record::new("pi", Event::Request, State::Configured, Instrument::Wheel);
        record.dimensions.push(Dimension {
            roll: None,
            name: "recovery".into(),
            labels: vec!["a".into(), "b".into()],
            selected: 1,
            weights: Some(vec![1, 2]),
            total: None,
            path: None,
            from: None,
            capsules: None,
        });
        assert!(record.validate().is_ok());
        record.dimensions[0].selected = 2;
        assert!(record.validate().is_err());
        record.dimensions[0].selected = 0;
        record.dimensions[0].weights = Some(vec![1]);
        assert!(record.validate().is_err());
        record.dimensions[0].weights = None;
        record.session = Some("has space".into());
        assert!(record.validate().is_err());
    }
}
