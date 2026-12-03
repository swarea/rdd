//! Continuous request sampling inside native agent sessions.
//!
//! A small host extension asks the sampler for each independent request.
//! The sampler validates the user's profile against the host's catalog and
//! keeps all stochastic choices here.

use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::agent::{invalid, valid_id};
use crate::sample::{Agent, Catalog, Choice, Model, Strategy, builtin_strategies};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Host {
    Pi,
    OpenCode,
}

impl Host {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "pi" => Some(Self::Pi),
            "opencode" => Some(Self::OpenCode),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::OpenCode => "opencode",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Pi => "Pi",
            Self::OpenCode => "OpenCode",
        }
    }

    pub fn directory_flag(self) -> &'static str {
        match self {
            Self::Pi => "--agent-dir",
            Self::OpenCode => "--config-dir",
        }
    }

    fn marker(self) -> &'static str {
        match self {
            Self::Pi => "// Managed by rdd integrate pi\n",
            Self::OpenCode => "// Managed by rdd integrate opencode\n",
        }
    }

    fn source(self) -> &'static str {
        match self {
            Self::Pi => include_str!("../integrations/pi.ts"),
            Self::OpenCode => include_str!("../integrations/opencode.ts"),
        }
    }

    fn extension(self, directory: &Path) -> PathBuf {
        match self {
            Self::Pi => directory.join("extensions").join("rdd.ts"),
            Self::OpenCode => directory.join("plugins").join("rdd.ts"),
        }
    }

    fn directory(self, explicit: Option<PathBuf>) -> io::Result<PathBuf> {
        let home = || env::home_dir().ok_or_else(|| invalid("cannot find the home directory"));
        let configured = |name| {
            env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let directory = match explicit.or_else(|| match self {
            Self::Pi => configured("PI_CODING_AGENT_DIR"),
            Self::OpenCode => configured("OPENCODE_CONFIG_DIR").or_else(|| {
                configured("XDG_CONFIG_HOME")
                    .filter(|path| path.is_absolute())
                    .map(|path| path.join("opencode"))
            }),
        }) {
            Some(path) => match path.strip_prefix("~") {
                Ok(relative) => home()?.join(relative),
                Err(_) => path,
            },
            None => match self {
                Self::Pi => home()?.join(".pi").join("agent"),
                Self::OpenCode => home()?.join(".config").join("opencode"),
            },
        };
        if !directory.is_absolute() {
            return Err(invalid(format!(
                "use an absolute {} directory",
                self.label()
            )));
        }
        Ok(directory)
    }
}

pub enum Action {
    Install { manual: bool },
    Enable,
    Status,
    Disable,
}

/// Whether an integration is in place, as `rdd agents` reports it.
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Installed {
    Absent,
    Current,
    /// Installed by another RDD build or for another path. Re-run enable.
    Outdated,
    /// A file at RDD's path that RDD does not own.
    Foreign,
}

impl Installed {
    pub fn label(self) -> &'static str {
        match self {
            Self::Absent => "not installed",
            Self::Current => "installed",
            Self::Outdated => "outdated",
            Self::Foreign => "path in use",
        }
    }
}

/// The extension that `enable` writes for this host and directory.
const MANUAL: &str = "// Session activation required\n";

fn contents(host: Host, directory: &Path, automatic: bool) -> io::Result<String> {
    let program = env::current_exe()?;
    let profile = directory.join("rdd.json");
    let config = serde_json::json!({
        "program": program.to_str().ok_or_else(|| invalid("RDD executable path must be Unicode"))?,
        "profile": profile.to_str().ok_or_else(|| invalid("profile path must be Unicode"))?,
        "automatic": automatic,
    });
    let extension = host.source().replacen(
        "const installation = { program: \"\", profile: \"\", automatic: true };",
        &format!("const installation = {config};"),
        1,
    );
    let mode = if automatic { "" } else { MANUAL };
    Ok(format!("{}{mode}{extension}", host.marker()))
}

pub fn installed(host: Host) -> Installed {
    let Ok(directory) = host.directory(None) else {
        return Installed::Absent;
    };
    let Ok(bytes) = fs::read(host.extension(&directory)) else {
        return Installed::Absent;
    };
    if !bytes.starts_with(host.marker().as_bytes()) {
        Installed::Foreign
    } else if contents(host, &directory, automatic(host, &bytes))
        .is_ok_and(|expected| expected.as_bytes() == bytes)
    {
        Installed::Current
    } else {
        Installed::Outdated
    }
}

fn automatic(host: Host, bytes: &[u8]) -> bool {
    !bytes[host.marker().len()..].starts_with(MANUAL.as_bytes())
}

pub fn integrate(host: Host, action: Action, directory: Option<PathBuf>) -> io::Result<i32> {
    let directory = host.directory(directory)?;
    let path = host.extension(&directory);
    let marker = host.marker();
    let installed = match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {
            let mut prefix = vec![0; marker.len()];
            let owned =
                File::open(&path)?.read_exact(&mut prefix).is_ok() && prefix == marker.as_bytes();
            if !owned {
                return Err(invalid(format!("{} is owned outside RDD", path.display())));
            }
            true
        }
        Ok(_) => return Err(invalid(format!("{} is not a regular file", path.display()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let profile = directory.join("rdd.json");
    let automatic = match action {
        Action::Enable => true,
        Action::Install { manual: true } | Action::Disable => false,
        _ => installed && automatic(host, &fs::read(&path)?),
    };
    let expected = || contents(host, &directory, automatic);
    let mut outdated = false;
    let state = match action {
        Action::Install { .. } | Action::Enable => {
            let contents = expected()?;
            let parent = path.parent().unwrap();
            fs::create_dir_all(parent)?;
            let mut file = tempfile::Builder::new()
                .prefix(".rdd-")
                .tempfile_in(parent)?;
            file.write_all(contents.as_bytes())?;
            if installed {
                file.persist(&path)?;
            } else {
                file.persist_noclobber(&path)?;
            }
            "installed"
        }
        Action::Status if installed => {
            outdated = fs::read(&path)? != expected()?.as_bytes();
            "installed"
        }
        Action::Status => "not installed",
        Action::Disable => {
            if installed {
                fs::remove_file(&path)?;
            }
            "not installed"
        }
    };
    println!(
        "{} request sampling {state} at {}",
        host.label(),
        path.display()
    );
    if outdated {
        println!(
            "The extension comes from another RDD build. Run rdd integrate {} install to update it.",
            host.name()
        );
    }
    if state == "installed" {
        println!(
            "Session default: {}",
            if automatic {
                "sampling on"
            } else {
                "native until enabled in the session"
            }
        );
    }
    if !matches!(action, Action::Disable) {
        let summary = match File::open(&profile) {
            Ok(file) => {
                match decode::<Profile>(file, 64 * 1024, &format!("{} profile", host.label()))
                    .and_then(|value| value.check(host).map(|()| value))
                {
                    Ok(value) => value.summary(),
                    Err(error) => error.to_string(),
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                "absent. Draws keep the current model".to_owned()
            }
            Err(error) => error.to_string(),
        };
        println!("Profile {} {summary}", profile.display());
    }
    Ok(0)
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Delegation {
    #[default]
    Native,
    Recursive,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Profile {
    models: Vec<Preference>,
    min_interval_seconds: u32,
    /// Draw at every Nth independent request; 0 draws once per session.
    draw_every_requests: Option<u32>,
    delegation: Delegation,
    strategies: Option<Vec<Strategy>>,
    strategy_deck: bool,
    /// Deal models from a finite pool of their capsules instead of drawing
    /// each one independently by weight.
    model_deck: bool,
    redraw_after_seconds: u32,
    /// Once a draw's fixed hold has lapsed, the chance in percent that each
    /// later request redraws it rather than keeping it.
    redraw_chance: Option<u8>,
    /// `galton` favors the middle of each model's ordered efforts.
    effort_policy: crate::sample::EffortPolicy,
    /// Whether a held model and effort also keep their strategy.
    strategy_draws: Lifetime,
    strategy_every_requests: Option<u32>,
    /// Whether a held model also keeps its effort.
    effort_draws: Lifetime,
    effort_every_requests: Option<u32>,
}

/// How long a dimension drawn beside the model lasts.
#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Lifetime {
    /// As long as the model it was drawn with.
    #[default]
    WithModel,
    /// A new draw for every request, even while the model is held.
    EveryRequest,
}

pub(crate) fn check_cadence(
    dimension: &str,
    mode: Lifetime,
    interval: Option<u32>,
) -> io::Result<()> {
    if let Some(interval) = interval {
        if mode != Lifetime::WithModel {
            return Err(invalid(format!(
                "choose {dimension}_every_requests or {dimension}_draws"
            )));
        }
        if !(1..=10_000).contains(&interval) {
            return Err(invalid(format!(
                "{dimension}_every_requests takes 1 to 10000 requests"
            )));
        }
    }
    Ok(())
}

pub(crate) fn draw_due(mode: Lifetime, interval: Option<u32>, requests: Option<u32>) -> bool {
    mode == Lifetime::EveryRequest
        || interval
            .zip(requests)
            .is_some_and(|(interval, requests)| requests >= interval)
}

impl Profile {
    fn check(&self, host: Host) -> io::Result<()> {
        check_renewal(self.redraw_chance, self.draw_every_requests)?;
        check_cadence(
            "strategy",
            self.strategy_draws,
            self.strategy_every_requests,
        )?;
        check_cadence("effort", self.effort_draws, self.effort_every_requests)?;
        if host == Host::Pi && self.delegation != Delegation::Native {
            return Err(invalid("Pi profiles do not support delegation"));
        }
        if host == Host::Pi && self.redraw_after_seconds > 0 {
            return Err(invalid("Pi profiles do not support redraw_after_seconds"));
        }
        if let Some(strategies) = &self.strategies {
            check_strategies(strategies)?;
        }
        check_capsules(
            self.models
                .iter()
                .map(|model| (&model.model, model.capsules)),
        )?;
        if self.model_deck && self.models.len() < 2 {
            return Err(invalid("model_deck needs at least two models"));
        }
        // OpenCode variants are provider-defined names with no common order,
        // so the profile supplies the order a Galton board or walk uses.
        if host == Host::OpenCode
            && self.effort_policy.ordered()
            && (self.models.is_empty() || self.models.iter().any(|model| model.efforts.is_none()))
        {
            return Err(invalid(format!(
                "with effort_policy {}, list each OpenCode model's efforts in the order to use",
                self.effort_policy.name()
            )));
        }
        Ok(())
    }

    fn strategies(&self) -> Vec<Strategy> {
        self.strategies.clone().unwrap_or_else(builtin_strategies)
    }

    fn summary(&self) -> String {
        let mut summary = if self.models.is_empty() {
            "keeps the current model".to_owned()
        } else {
            format!(
                "authorizes {} model{}",
                self.models.len(),
                if self.models.len() == 1 { "" } else { "s" }
            )
        };
        if self.delegation == Delegation::Recursive {
            summary.push_str(" and draws for new subagents");
        }
        summary.push_str(&model_capsules(
            self.models.iter().map(|model| model.capsules),
            self.model_deck,
        ));
        if let Some(strategies) = &self.strategies {
            summary.push_str(&format!(". {} custom strategies", strategies.len()));
        }
        if self.strategy_deck {
            summary.push_str(". Strategies are dealt from a deck");
        }
        if self.strategy_draws == Lifetime::EveryRequest {
            summary.push_str(". A held draw takes a new strategy for every request");
        }
        if let Some(interval) = self.strategy_every_requests {
            summary.push_str(&format!(
                ". Strategies last {interval} requests while the model holds"
            ));
        }
        if self.effort_draws == Lifetime::EveryRequest {
            summary.push_str(". A held model takes a new effort for every request");
        }
        if let Some(interval) = self.effort_every_requests {
            summary.push_str(&format!(
                ". Efforts last {interval} requests while the model holds"
            ));
        }
        match self.effort_policy {
            crate::sample::EffortPolicy::Uniform => {}
            crate::sample::EffortPolicy::Galton => {
                summary.push_str(". Efforts fall on a Galton board")
            }
            crate::sample::EffortPolicy::Walk => {
                summary.push_str(". A model's effort walks one level up or down from its last")
            }
        }
        match self.draw_every_requests {
            Some(0) => summary.push_str(". Draws once per session"),
            Some(every) if every > 1 => {
                summary.push_str(&format!(". Draws every {every} requests"))
            }
            _ => {}
        }
        if let Some(chance) = self.redraw_chance {
            summary.push_str(&renewal_summary(
                chance,
                self.draw_every_requests,
                self.min_interval_seconds,
            ));
        }
        if self.redraw_after_seconds > 0 {
            summary.push_str(&format!(
                ". Long requests may redraw after {} s at a tool boundary",
                self.redraw_after_seconds
            ));
        }
        summary
    }
}

/// A named profile: `rdd.<name>.json` beside the default `rdd.json`.
/// Names are short and plain, so they never reach another path.
pub(crate) fn named_profile(default: &Path, name: &str) -> io::Result<PathBuf> {
    let valid = (1..=32).contains(&name.len())
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    if !valid {
        return Err(invalid(
            "a profile name has 1 to 32 lowercase letters, digits, - or _",
        ));
    }
    Ok(default.with_file_name(format!("rdd.{name}.json")))
}

/// The profiles beside a default `rdd.json`, by name.
pub(crate) fn profile_names(default: &Path) -> Vec<String> {
    let mut names: Vec<String> = default
        .parent()
        .and_then(|directory| fs::read_dir(directory).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name().into_string().ok()?;
            let name = file.strip_prefix("rdd.")?.strip_suffix(".json")?.to_owned();
            named_profile(default, &name).ok().map(|_| name)
        })
        .collect();
    names.sort();
    names
}

/// Where a host's profile lives, beside its own configuration.
pub(crate) fn profile_path(host: Host, explicit: Option<PathBuf>) -> io::Result<PathBuf> {
    Ok(host.directory(explicit)?.join("rdd.json"))
}

/// Validate a profile as its host would read it, and describe it.
pub(crate) fn review(host: Host, value: &serde_json::Value) -> io::Result<String> {
    let profile: Profile = serde_json::from_value(value.clone())
        .map_err(|error| invalid(format!("invalid {} profile: {error}", host.label())))?;
    profile.check(host)?;
    Ok(profile.summary())
}

/// Each model holds 1 to 12 capsules.
pub(crate) fn check_capsules<'a>(
    models: impl Iterator<Item = (&'a String, u32)>,
) -> io::Result<()> {
    for (model, capsules) in models {
        if !(1..=12).contains(&capsules) {
            return Err(invalid(format!("{model} needs 1 to 12 capsules")));
        }
    }
    Ok(())
}

/// How a profile's model capsules shape its draws, for a summary.
pub(crate) fn model_capsules(capsules: impl Iterator<Item = u32>, deck: bool) -> String {
    let counts: Vec<String> = capsules.map(|count| count.to_string()).collect();
    if deck {
        format!(
            ". Models are dealt from a pool of {} capsules ({}), refilled when empty",
            counts
                .iter()
                .map(|count| count.parse::<u32>().unwrap_or(1))
                .sum::<u32>(),
            counts.join(":")
        )
    } else if counts.iter().any(|count| count != "1") {
        format!(
            ". Models are drawn independently by weight {}",
            counts.join(":")
        )
    } else {
        String::new()
    }
}

/// A model draw's dimension: a finite pool with the capsules each model had
/// left, or the weights of an independent draw. `None` for an even draw.
pub(crate) fn model_dimension(
    labels: Vec<String>,
    full: Vec<u32>,
    left: Vec<u32>,
    selected: usize,
    deck: bool,
) -> Option<crate::journal::Dimension> {
    let total = full.iter().sum::<u32>() as usize;
    if deck {
        Some(crate::journal::Dimension {
            roll: None,
            name: "model".into(),
            labels,
            selected,
            weights: Some(left),
            total: Some(total),
            path: None,
            from: None,
            capsules: Some(full),
        })
    } else if full.iter().any(|&count| count != 1) {
        Some(crate::journal::Dimension {
            roll: None,
            name: "model".into(),
            labels,
            selected,
            weights: Some(full),
            total: Some(total),
            path: None,
            from: None,
            capsules: None,
        })
    } else {
        None
    }
}

/// A strategy drawn independently by capsule weight records those weights,
/// so the observer turns it on a wheel in proportion.
pub(crate) fn weigh_strategies(catalog: &Catalog, dimensions: &mut [crate::journal::Dimension]) {
    if !catalog.pooled() {
        return;
    }
    if let Some(item) = dimensions.iter_mut().find(|item| item.name == "strategy") {
        let weights: Vec<u32> = catalog
            .strategies
            .iter()
            .map(|card| card.capsules)
            .collect();
        item.total = Some(weights.iter().sum::<u32>() as usize);
        item.weights = Some(weights);
    }
}

/// Validate a profile's custom strategy cards.
pub(crate) fn check_strategies(strategies: &[Strategy]) -> io::Result<()> {
    if strategies.is_empty() || strategies.len() > 24 {
        return Err(invalid("list 1 to 24 strategies"));
    }
    for (index, strategy) in strategies.iter().enumerate() {
        let text = |value: &str, limit: usize| {
            !value.trim().is_empty()
                && value.chars().count() <= limit
                && !value.chars().any(char::is_control)
        };
        if !text(&strategy.name, 24) || !text(&strategy.guidance, 400) {
            return Err(invalid(
                "each strategy needs a name of up to 24 characters and guidance of up to 400",
            ));
        }
        if !(1..=12).contains(&strategy.capsules) {
            return Err(invalid(format!("{} needs 1 to 12 capsules", strategy.name)));
        }
        if strategies[..index]
            .iter()
            .any(|other| other.name == strategy.name)
        {
            return Err(invalid(format!("duplicate strategy {}", strategy.name)));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preference {
    provider: String,
    model: String,
    efforts: Option<Vec<String>>,
    #[serde(default = "one")]
    capsules: u32,
}

fn one() -> u32 {
    1
}

#[derive(Deserialize)]
struct Snapshot {
    current: Option<Candidate>,
    models: Vec<Candidate>,
    elapsed_seconds: Option<f64>,
    /// Independent requests since the held draw, this one included.
    #[serde(default)]
    requests_since: Option<u32>,
    strategy_requests_since: Option<u32>,
    effort_requests_since: Option<u32>,
    retained: Option<Retained>,
    #[serde(default)]
    child: bool,
    #[serde(default)]
    interval: bool,
    /// Strategy cards already dealt in this session's deck.
    #[serde(default)]
    dealt: Vec<String>,
    /// Model capsules already taken from this session's finite pool.
    #[serde(default)]
    models_used: Vec<String>,
}

/// The settings of the draw that the extension currently holds.
#[derive(Deserialize)]
struct Retained {
    provider: String,
    model: String,
    effort: Option<String>,
    /// The held strategy card, from extensions that report it.
    #[serde(default)]
    strategy: Option<String>,
}

#[derive(Deserialize)]
struct Candidate {
    provider: String,
    model: String,
    efforts: Vec<String>,
}

impl Candidate {
    fn model(
        mut self,
        host: Host,
        efforts: Option<&[String]>,
        profile_order: bool,
    ) -> io::Result<Model> {
        if !valid_id(&self.provider)
            || !valid_id(&self.model)
            || self.efforts.iter().any(|effort| !valid_id(effort))
        {
            return Err(invalid("the host sent an invalid catalog identifier"));
        }
        if let Some(efforts) = efforts {
            if efforts.is_empty() || efforts.iter().any(|effort| !self.efforts.contains(effort)) {
                return Err(invalid(format!(
                    "unavailable effort for {}/{}",
                    self.provider, self.model
                )));
            }
            self.efforts.retain(|effort| efforts.contains(effort));
            if profile_order {
                self.efforts = efforts.to_vec();
            }
        }
        // Keep the host's own identifiers and order: Pi's thinking levels for
        // this model, or OpenCode's provider-specific variants. A value RDD
        // has not seen before is still the host's to define.
        let mut levels = Vec::<Choice>::new();
        for effort in &self.efforts {
            if levels.iter().all(|choice| &choice.id != effort) {
                levels.push(Choice::named(effort));
            }
        }
        // An OpenCode model without variants runs at its provider default.
        if levels.is_empty() && host == Host::Pi {
            return Err(invalid(format!(
                "no supported effort for {}/{}",
                self.provider, self.model
            )));
        }
        Ok(Model {
            provider: Some(self.provider),
            choice: Some(Choice::named(&self.model)),
            default_effort: None,
            capsules: 1,
            efforts: levels,
        })
    }
}

impl Snapshot {
    fn catalog(self, host: Host, profile: &Profile) -> io::Result<Catalog> {
        let models = if profile.models.is_empty() {
            vec![
                self.current
                    .ok_or_else(|| {
                        invalid(format!(
                            "the current model is outside {}'s available catalog",
                            host.label()
                        ))
                    })?
                    .model(host, None, false)?,
            ]
        } else {
            let mut models = Vec::new();
            let mut available = self.models;
            for candidate in &profile.models {
                let index = available
                    .iter()
                    .position(|model| {
                        model.provider == candidate.provider && model.model == candidate.model
                    })
                    .ok_or_else(|| {
                        invalid(format!(
                            "unavailable or duplicate {} model {}/{}",
                            host.label(),
                            candidate.provider,
                            candidate.model
                        ))
                    })?;
                let mut model = available.swap_remove(index).model(
                    host,
                    candidate.efforts.as_deref(),
                    host == Host::OpenCode && profile.effort_policy.ordered(),
                )?;
                model.capsules = candidate.capsules;
                models.push(model);
            }
            models.sort_unstable_by(|left, right| {
                (&left.provider, &left.choice.as_ref().unwrap().id)
                    .cmp(&(&right.provider, &right.choice.as_ref().unwrap().id))
            });
            models
        };
        Ok(Catalog {
            source: host.name(),
            agents: vec![Agent {
                harness: None,
                source: host.name(),
                models,
            }],
            strategies: profile.strategies(),
            effort_policy: profile.effort_policy,
        })
    }
}

/// Answer one request from a host extension on stdout: `"native"` leaves the
/// request to the host, `null` keeps the held draw, and a record is a fresh
/// draw with the reels that present it.
pub fn draw(host: Host, path: &Path, named: bool) -> io::Result<i32> {
    let profile: Profile = match File::open(path) {
        Ok(file) => decode(file, 64 * 1024, &format!("{} profile", host.label()))?,
        // A chosen profile must exist rather than quietly become the defaults.
        Err(error) if error.kind() == io::ErrorKind::NotFound && named => {
            return Err(invalid(format!("no profile at {}", path.display())));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Profile::default(),
        Err(error) => return Err(error),
    };
    profile.check(host)?;
    let mut snapshot: Snapshot = decode(
        io::stdin().lock(),
        1024 * 1024,
        &format!("{} catalog", host.label()),
    )?;
    let mut output = io::stdout().lock();
    let timed_outside_policy = snapshot.interval
        && (profile.redraw_after_seconds == 0
            || snapshot
                .elapsed_seconds
                .is_none_or(|elapsed| elapsed < f64::from(profile.redraw_after_seconds)));
    if timed_outside_policy || snapshot.child && profile.delegation != Delegation::Recursive {
        writeln!(output, "\"native\"")?;
        return output.flush().map(|()| 0);
    }
    let elapsed = snapshot.elapsed_seconds;
    let snapshot_requests = snapshot.requests_since;
    let strategy_requests = snapshot.strategy_requests_since;
    let effort_due = draw_due(
        profile.effort_draws,
        profile.effort_every_requests,
        snapshot.effort_requests_since,
    );
    let independent_effort =
        profile.effort_draws == Lifetime::EveryRequest || profile.effort_every_requests.is_some();
    let retained = snapshot.retained.take();
    // A walk continues from the effort last drawn for the same model, whether
    // or not the draw is still held.
    let prior = retained.as_ref().and_then(|held| {
        held.effort
            .clone()
            .map(|effort| (format!("{}/{}", held.provider, held.model), effort))
    });
    let prior = prior
        .as_ref()
        .map(|(model, effort)| crate::sample::Prior { model, effort });
    let dealt = std::mem::take(&mut snapshot.dealt);
    let models_used = std::mem::take(&mut snapshot.models_used);
    // Validate the profile and scope before honoring the interval. A held
    // draw survives only while the current catalog still authorizes it.
    let catalog = snapshot.catalog(host, &profile)?;
    // A held draw stays while either rule still holds it, and only while
    // the current catalog authorizes it.
    let authorized = |held: &Retained| {
        if independent_effort {
            offers_model(&catalog, held)
        } else {
            authorizes(&catalog, held)
        }
    };
    let fixed = holds(
        profile.draw_every_requests,
        profile.min_interval_seconds,
        snapshot_requests,
        elapsed,
    );
    // Past its fixed hold, a held draw meets the renewal gate, if any. A
    // draw the catalog no longer authorizes is replaced without one.
    let mut gate = None;
    let held = match retained {
        Some(held) if authorized(&held) && fixed => Some(held),
        Some(held) if authorized(&held) && snapshot_requests.is_some() => {
            match profile.redraw_chance {
                Some(chance) => {
                    let (redraw, dimension) = renewal(chance)?;
                    gate = Some(dimension);
                    (!redraw).then_some(held)
                }
                None => None,
            }
        }
        _ => None,
    };
    if let Some(held) = held {
        // The model stays. Each other dimension has its own cadence, and a
        // choice that left the catalog is replaced at this request.
        let mut answer = serde_json::json!({ "held": true });
        let mut dimensions: Vec<crate::journal::Dimension> = gate.into_iter().collect();
        if (effort_due || independent_effort && !authorizes(&catalog, &held))
            && let Some(model) = catalog.agents[0].models.iter().find(|model| {
                model.provider.as_deref() == Some(held.provider.as_str())
                    && model
                        .choice
                        .as_ref()
                        .is_some_and(|choice| choice.id == held.model)
            })
        {
            let seed = crate::entropy::random_seed()?;
            let from = prior.and_then(|prior| prior.position(model));
            let (effort, fall) = catalog.draw_effort(model, seed, from);
            let from = from.filter(|_| {
                !fall.is_empty() && profile.effort_policy == crate::sample::EffortPolicy::Walk
            });
            if let Some(effort) = effort {
                answer["effort"] = serde_json::json!(model.efforts[effort].id);
                answer["effort_seed"] = serde_json::json!(seed.to_string());
                if model.efforts.len() > 1 {
                    dimensions.push(crate::journal::Dimension {
                        roll: None,
                        name: "effort".into(),
                        labels: model
                            .efforts
                            .iter()
                            .map(|choice| choice.label.clone())
                            .collect(),
                        selected: effort,
                        weights: None,
                        total: None,
                        path: crate::journal::path(&fall),
                        from,
                        capsules: None,
                    });
                }
            } else if held.effort.is_some() {
                answer["effort"] = serde_json::Value::Null;
            }
        }
        let strategy_due = draw_due(
            profile.strategy_draws,
            profile.strategy_every_requests,
            strategy_requests,
        );
        let kept = held
            .strategy
            .as_ref()
            .filter(|_| !strategy_due)
            .map(|name| catalog.strategies.iter().find(|card| &card.name == name));
        match kept {
            // An extension that does not report its card keeps it.
            None if held.strategy.is_none()
                && !strategy_due
                && profile.strategy_every_requests.is_none() => {}
            Some(Some(card)) => {
                answer["strategy"] = serde_json::json!(card.name);
                answer["guidance"] = serde_json::json!(card.guidance);
            }
            _ => {
                let dealt = if profile.strategy_deck {
                    dealt
                } else {
                    Vec::new()
                };
                let seed = crate::entropy::random_seed()?;
                let draw = catalog
                    .deal(seed, &dealt)
                    .ok_or_else(|| invalid(format!("no eligible {} strategy", host.label())))?;
                let (name, guidance) = draw.strategy();
                answer["strategy"] = serde_json::json!(name);
                answer["guidance"] = serde_json::json!(guidance);
                answer["seed"] = serde_json::json!(seed.to_string());
                if profile.strategy_deck {
                    let (dimension, after) = deck(&catalog, &dealt, name);
                    dimensions.push(dimension);
                    answer["dealt"] = serde_json::to_value(after)?;
                } else {
                    dimensions.extend(
                        crate::journal::dimensions(&draw)
                            .into_iter()
                            .filter(|dimension| dimension.name == "strategy"),
                    );
                    weigh_strategies(&catalog, &mut dimensions);
                }
            }
        }
        if !dimensions.is_empty() {
            answer["dimensions"] = serde_json::to_value(dimensions)?;
        }
        // Nothing new: the extension keeps its whole draw.
        if answer.as_object().is_some_and(|fields| fields.len() == 1) {
            answer = serde_json::Value::Null;
        }
        serde_json::to_writer(&mut output, &answer)?;
        writeln!(output)?;
    } else {
        let dealt = if profile.strategy_deck {
            dealt
        } else {
            Vec::new()
        };
        let used: &[String] = if profile.model_deck {
            &models_used
        } else {
            &[]
        };
        let left = catalog.models_left(0, used);
        let draw = catalog
            .deal_after(crate::entropy::random_seed()?, &dealt, used, prior)
            .ok_or_else(|| invalid(format!("no eligible {} configurations", host.label())))?;
        // The extension reports the applied state with these reels.
        let mut dimensions = crate::journal::dimensions(&draw);
        // The gate that ended the previous draw leads the new one.
        if let Some(gate) = gate {
            dimensions.insert(0, gate);
        }
        let mut record = serde_json::to_value(draw.record())?;
        let models = &catalog.agents[0].models;
        let keys: Vec<String> = models.iter().map(crate::sample::Model::key).collect();
        let full: Vec<u32> = models.iter().map(|model| model.capsules).collect();
        let drawn = draw.model_index();
        if let Some(pool) = model_dimension(
            models
                .iter()
                .map(|model| {
                    model
                        .choice
                        .as_ref()
                        .map_or_else(String::new, |choice| choice.label.clone())
                })
                .collect(),
            full.clone(),
            left.clone(),
            drawn,
            profile.model_deck,
        ) {
            match dimensions.iter_mut().find(|item| item.name == "model") {
                Some(slot) => *slot = pool,
                None => dimensions.insert(0, pool),
            }
        }
        if profile.model_deck {
            // The extension keeps these once the drawn model is in effect.
            let names: Vec<&str> = keys.iter().map(String::as_str).collect();
            record["models_used"] =
                serde_json::to_value(crate::sample::capsules_used(&names, &full, &left, drawn))?;
        }
        if !profile.strategy_deck {
            weigh_strategies(&catalog, &mut dimensions);
        }
        if profile.strategy_deck {
            let deck = deck(&catalog, &dealt, draw.strategy().0);
            record["dealt"] = serde_json::to_value(&deck.1)?;
            if let Some(slot) = dimensions.iter_mut().find(|item| item.name == "strategy") {
                *slot = deck.0;
            }
        }
        record["dimensions"] = serde_json::to_value(dimensions)?;
        if profile.redraw_after_seconds > 0 {
            // The plugin needs the policy to know when a tool boundary qualifies.
            record["redraw_after_seconds"] = profile.redraw_after_seconds.into();
        }
        serde_json::to_writer(&mut output, &record)?;
        writeln!(output)?;
    }
    output.flush()?;
    Ok(0)
}

/// The cards that were in the deck for this draw, and the session's dealt
/// cards after it. Dealing the last card reshuffles for the next draw.
pub(crate) fn deck(
    catalog: &Catalog,
    dealt: &[String],
    drawn: &str,
) -> (crate::journal::Dimension, Vec<String>) {
    if catalog.pooled() {
        return pool(catalog, dealt, drawn);
    }
    let remaining = catalog.remaining(dealt);
    let labels = remaining
        .iter()
        .map(|&index| catalog.strategies[index].name.clone())
        .collect::<Vec<_>>();
    let selected = labels.iter().position(|name| name == drawn).unwrap_or(0);
    let total = catalog.strategies.len();
    let mut after = if remaining.len() == total {
        Vec::new()
    } else {
        catalog
            .strategies
            .iter()
            .filter(|card| dealt.contains(&card.name))
            .map(|card| card.name.clone())
            .collect()
    };
    after.push(drawn.to_owned());
    if after.len() >= total {
        after.clear();
    }
    (
        crate::journal::Dimension {
            roll: None,
            name: "deck".into(),
            labels,
            selected,
            weights: None,
            total: Some(total),
            path: None,
            from: None,
            capsules: None,
        },
        after,
    )
}

/// A capsule pool's state for one draw: every strategy with the capsules it
/// had left before the draw, and the dealt capsules after it.
fn pool(
    catalog: &Catalog,
    dealt: &[String],
    drawn: &str,
) -> (crate::journal::Dimension, Vec<String>) {
    let left = catalog.capsules_left(dealt);
    let total: u32 = catalog.strategies.iter().map(|card| card.capsules).sum();
    // A refilled pool starts its count again.
    let mut after: Vec<String> = if left.iter().sum::<u32>() == total {
        Vec::new()
    } else {
        dealt.to_vec()
    };
    after.push(drawn.to_owned());
    if after.len() >= total as usize {
        after.clear();
    }
    let labels: Vec<String> = catalog
        .strategies
        .iter()
        .map(|card| card.name.clone())
        .collect();
    (
        crate::journal::Dimension {
            roll: None,
            name: "pool".into(),
            selected: labels.iter().position(|name| name == drawn).unwrap_or(0),
            labels,
            weights: Some(left),
            total: Some(total as usize),
            path: None,
            from: None,
            capsules: Some(
                catalog
                    .strategies
                    .iter()
                    .map(|card| card.capsules)
                    .collect(),
            ),
        },
        after,
    )
}

fn offers_model(catalog: &Catalog, held: &Retained) -> bool {
    catalog.agents[0].models.iter().any(|model| {
        model.provider.as_deref() == Some(held.provider.as_str())
            && model
                .choice
                .as_ref()
                .is_some_and(|choice| choice.id == held.model)
    })
}

fn authorizes(catalog: &Catalog, held: &Retained) -> bool {
    catalog.agents[0].models.iter().any(|model| {
        model.provider.as_deref() == Some(held.provider.as_str())
            && model
                .choice
                .as_ref()
                .is_some_and(|choice| choice.id == held.model)
            && match &held.effort {
                Some(effort) => model.efforts.iter().any(|choice| &choice.id == effort),
                None => model.efforts.is_empty(),
            }
    })
}

/// Evaluate a renewal gate for a held draw whose fixed hold has lapsed: a
/// percentile die redraws when its face is at most `chance` percent, and
/// otherwise keeps the draw. Returns whether to redraw and the dimension
/// that records the face.
pub(crate) fn renewal(chance: u8) -> io::Result<(bool, crate::journal::Dimension)> {
    use rand::{Rng, SeedableRng};
    let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(crate::entropy::random_seed()?);
    let face: u16 = rng.random_range(1..=100);
    let redraw = face <= u16::from(chance);
    Ok((
        redraw,
        crate::journal::Dimension {
            name: "renewal".into(),
            labels: vec!["keep".into(), "redraw".into()],
            selected: usize::from(redraw),
            weights: Some(vec![100 - u32::from(chance), u32::from(chance)]),
            roll: Some(face),
            ..Default::default()
        },
    ))
}

/// Describe a renewal gate: when it applies, its chance, and the mean
/// number of requests a draw serves, which is exact only without a time
/// rule: N - 1 + 100 / chance after a fixed hold of N requests.
pub(crate) fn renewal_summary(chance: u8, every: Option<u32>, interval: u32) -> String {
    let after = every.unwrap_or(1).max(1);
    let plural = if after == 1 { "" } else { "s" };
    let mean = (interval == 0).then(|| f64::from(after - 1) + 100.0 / f64::from(chance));
    match mean {
        Some(mean) => format!(
            ". After {after} request{plural}, each request redraws with chance {chance}%, so a draw serves {mean:.1} requests on average"
        ),
        None => format!(". Once the hold lapses, each request redraws with chance {chance}%"),
    }
}

/// Check a profile's renewal chance against its fixed hold.
pub(crate) fn check_renewal(chance: Option<u8>, every: Option<u32>) -> io::Result<()> {
    match chance {
        None => Ok(()),
        Some(chance) if !(1..=99).contains(&chance) => {
            Err(invalid("redraw_chance must be from 1 to 99 percent"))
        }
        Some(_) if every == Some(0) => Err(invalid(
            "redraw_chance cannot end a draw held for the whole session; drop draw_every_requests 0",
        )),
        Some(_) => Ok(()),
    }
}

pub(crate) fn holds(
    every: Option<u32>,
    interval: u32,
    requests: Option<u32>,
    elapsed: Option<f64>,
) -> bool {
    let every = every.unwrap_or(1);
    requests.is_some_and(|count| every == 0 || count < every)
        || elapsed.is_some_and(|seconds| seconds < f64::from(interval))
}

pub(crate) fn decode<T: serde::de::DeserializeOwned>(
    input: impl Read,
    limit: u64,
    name: &str,
) -> io::Result<T> {
    let mut bytes = Vec::new();
    input.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid(format!("{name} is too large")));
    }
    serde_json::from_slice(&bytes).map_err(|error| invalid(format!("invalid {name}: {error}")))
}
