//! `rdd configure`: show, edit, or build a host's profile step by step.
//!
//! The profile stays the ordinary `rdd.json` beside the host's own
//! configuration. Edits change only the fields they name, are validated as
//! the host would read them, and replace the file atomically.

use std::fs;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::agent::{codex_live::profile as codex_profile, invalid};
use crate::integrate::Host;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Pi,
    OpenCode,
    Claude,
    Codex,
}

pub struct Options {
    pub target: Target,
    pub location: Option<PathBuf>,
    pub show: bool,
    /// List the named profiles beside the default one.
    pub list: bool,
    /// Work on `rdd.<name>.json` instead of the default `rdd.json`.
    pub profile: Option<String>,
    /// Start from this profile's contents (`default` for `rdd.json`).
    pub from: Option<String>,
    pub set: Vec<(String, Value)>,
    pub unset: Vec<String>,
}

impl Target {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "pi" => Some(Self::Pi),
            "opencode" => Some(Self::OpenCode),
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    pub fn location_flag(self) -> &'static str {
        match self {
            Self::Pi => "--agent-dir",
            Self::OpenCode | Self::Codex => "--config-dir",
            Self::Claude => "--settings",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::OpenCode => "opencode",
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Pi => "Pi",
            Self::OpenCode => "OpenCode",
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    fn host(self) -> Option<Host> {
        match self {
            Self::Pi => Some(Host::Pi),
            Self::OpenCode => Some(Host::OpenCode),
            Self::Claude | Self::Codex => None,
        }
    }

    fn path(self, location: Option<PathBuf>) -> io::Result<PathBuf> {
        if self == Self::Codex {
            return codex_profile::path(location);
        }
        match self.host() {
            Some(host) => crate::integrate::profile_path(host, location),
            None => crate::hook::settings::profile_path(location),
        }
    }

    fn review(self, profile: &Value) -> io::Result<String> {
        if self == Self::Codex {
            return codex_profile::review(profile);
        }
        match self.host() {
            Some(host) => crate::integrate::review(host, profile),
            None => crate::hook::settings::review(profile),
        }
    }
}

pub(crate) fn user_directory() -> Option<PathBuf> {
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let base = if cfg!(windows) {
        absolute("APPDATA")?
    } else if cfg!(target_os = "macos") {
        std::env::home_dir()?
            .join("Library")
            .join("Application Support")
    } else {
        absolute("XDG_CONFIG_HOME").or_else(|| Some(std::env::home_dir()?.join(".config")))?
    };
    Some(base.join("rdd"))
}

pub fn run(options: Options) -> io::Result<i32> {
    let target = options.target;
    let catalog_directory = options.location.clone();
    let default = target.path(options.location)?;
    let mut output = io::stdout().lock();
    if options.list {
        return list(target, &default, &mut output).map(|()| 0);
    }
    let named = |name: &str| -> io::Result<PathBuf> {
        if name == "default" {
            Ok(default.clone())
        } else {
            crate::integrate::named_profile(&default, name)
        }
    };
    let path = match &options.profile {
        Some(name) => named(name)?,
        None => default.clone(),
    };
    let before = fs::read(&path).ok();
    let current = read(&path)?;
    if options.show {
        if (path != default || target == Target::Codex) && before.is_none() {
            return Err(invalid(format!(
                "no profile {}; create it with rdd configure {} --profile {}",
                path.display(),
                target.name(),
                options.profile.as_deref().unwrap_or_default()
            )));
        }
        show(target, &path, &current, &mut output)?;
        return Ok(0);
    }
    let mut next = current.clone();
    if let Some(source) = &options.from {
        let source = named(source)?;
        if source != default && !source.exists() {
            return Err(invalid(format!("no profile at {}", source.display())));
        }
        next = read(&source)?;
    }
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();
    // A copy without questions must not replace an existing profile.
    if options.from.is_some() && !interactive && before.is_some() {
        return Err(invalid(format!(
            "{} exists; edit it, or remove it before copying another profile over it",
            path.display()
        )));
    }
    if options.from.is_some() && !interactive && options.set.is_empty() && options.unset.is_empty()
    {
        let summary = target.review(&next)?;
        write(&path, &next)?;
        writeln!(output, "{}\n{summary}", path.display())?;
        return Ok(0);
    }
    if !options.set.is_empty() || !options.unset.is_empty() {
        let fields = next.as_object_mut().expect("profiles are objects");
        for (name, value) in options.set {
            fields.insert(name, value);
        }
        for name in options.unset {
            fields.remove(&name);
        }
        let summary = target.review(&next)?;
        write(&path, &next)?;
        writeln!(output, "{}\n{summary}", path.display())?;
        return Ok(0);
    }
    if !interactive {
        return Err(invalid(
            "rdd configure asks questions in a terminal; use --show, --set, --unset, or --from otherwise",
        ));
    }
    let mut ask = Ask {
        input: io::stdin().lock(),
    };
    eprintln!(
        "{} profile: {}{}",
        target.label(),
        path.display(),
        if path.exists() { "" } else { " (new)" }
    );
    if path.exists() {
        eprintln!("Now: {}", target.review(&current)?);
    }
    eprintln!(
        "Press Enter to keep the value in brackets, or type - to clear it. \
         Ctrl-C leaves the profile as it is.\n"
    );
    let Some(()) = interview(target, &mut ask, &mut next, &|| {
        opencode_models(catalog_directory.as_deref())
    })?
    else {
        eprintln!("No changes.");
        return Ok(0);
    };
    let summary = match target.review(&next) {
        Ok(summary) => summary,
        Err(error) => {
            eprintln!("This profile would not be valid: {error}. Nothing was written.");
            return Ok(2);
        }
    };
    let changes = differences(&current, &next);
    if changes.is_empty() {
        eprintln!("No changes.");
        return Ok(0);
    }
    eprintln!("\nChanges to {}:", path.display());
    for change in &changes {
        eprintln!("  {change}");
    }
    eprintln!("\n{summary}");
    if !ask.yes("Write the profile", true)? {
        eprintln!("Nothing was written.");
        return Ok(0);
    }
    // Another editor may have saved the profile during the questions.
    if fs::read(&path).ok() != before {
        eprintln!(
            "{} changed while you answered; nothing was written. Run again.",
            path.display()
        );
        return Ok(2);
    }
    write(&path, &next)?;
    if target == Target::Codex {
        eprintln!("Written. Select it when starting a bridge with rdd codex-live --profile NAME.");
    } else {
        eprintln!("Written. Integrations read it at the next request.");
    }
    Ok(0)
}

/// The default profile and the named ones beside it, each in one line.
fn list(target: Target, default: &Path, output: &mut impl Write) -> io::Result<()> {
    let describe = |path: &Path| {
        if !path.exists() {
            return if target == Target::Codex {
                "not created"
            } else {
                "not created; defaults apply"
            }
            .to_owned();
        }
        match read(path).and_then(|profile| target.review(&profile)) {
            Ok(summary) => summary,
            Err(error) => format!("invalid: {error}"),
        }
    };
    let names = crate::integrate::profile_names(default);
    let width = names.iter().map(String::len).max().unwrap_or(0).max(7) + 2;
    writeln!(output, "{:<width$}{}", "default", describe(default))?;
    for name in names {
        let path = crate::integrate::named_profile(default, &name)?;
        writeln!(output, "{name:<width$}{}", describe(&path))?;
    }
    if target == Target::Codex {
        return writeln!(
            output,
            "\nChoose one when starting rdd codex-live --profile NAME."
        );
    }
    let selection = match target {
        Target::Pi => "/rdd profile NAME",
        Target::OpenCode => "/rdd-profile-NAME",
        Target::Claude => "/rdd profile NAME",
        Target::Codex => unreachable!(),
    };
    writeln!(
        output,
        "\nA conversation chooses one with {selection}; RDD_PROFILE=NAME sets it for every conversation a host process starts."
    )?;
    Ok(())
}

/// What the profile says, what it changes, and what happens next.
fn show(target: Target, path: &Path, profile: &Value, output: &mut impl Write) -> io::Result<()> {
    writeln!(
        output,
        "{:<10}{}{}",
        "profile",
        path.display(),
        if path.exists() {
            ""
        } else {
            " (not created; defaults apply)"
        }
    )?;
    writeln!(output, "{:<10}{}", "summary", target.review(profile)?)?;
    let fields = profile.as_object().expect("profiles are objects");
    let get = |name: &str| fields.get(name);
    let models = get("models")
        .and_then(Value::as_array)
        .map(|models| {
            models
                .iter()
                .map(|model| {
                    let name = match (model["provider"].as_str(), model["model"].as_str()) {
                        (Some(provider), Some(id)) => format!("{provider}/{id}"),
                        (None, Some(id)) => id.to_owned(),
                        _ => "?".to_owned(),
                    };
                    let name = match model["capsules"].as_u64() {
                        Some(count) if count != 1 => format!("{name} ×{count}"),
                        _ => name,
                    };
                    match model["efforts"].as_array() {
                        Some(efforts) => format!(
                            "{name} ({})",
                            efforts
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        None => name,
                    }
                })
                .collect::<Vec<_>>()
                .join("; ")
        })
        .filter(|text| !text.is_empty());
    let candidates = models.unwrap_or_else(|| match target {
        Target::Claude | Target::Codex => "none listed".to_owned(),
        _ => "the session's current model".to_owned(),
    });
    writeln!(output, "{:<10}{candidates}", "models")?;
    if target == Target::Claude {
        writeln!(
            output,
            "{:<10}configured; Claude Code resolves each model and its access when it runs",
            ""
        )?;
    }
    let every = get("draw_every_requests").and_then(Value::as_u64);
    let interval = get("min_interval_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let renewal = get("redraw_chance").and_then(Value::as_u64);
    let lifetime = if let Some(chance) = renewal {
        let requests = every.unwrap_or(1).max(1);
        let unit = if requests == 1 { "request" } else { "requests" };
        let time = if interval == 0 {
            String::new()
        } else {
            format!(" and at least {interval} s")
        };
        format!(
            "holds for {requests} {unit}{time}, then a {chance}% chance of redrawing on each request"
        )
    } else {
        match (every, interval) {
            (Some(0), _) => "one draw per session".to_owned(),
            (Some(n), 0) if n > 1 => format!("a new draw every {n} requests"),
            (Some(n), seconds) if n > 1 => {
                format!("a new draw every {n} requests, held at least {seconds} s")
            }
            (_, 0) => "a new draw at every request".to_owned(),
            (_, seconds) => format!("held at least {seconds} s"),
        }
    };
    let held = every.is_some_and(|n| n != 1) || interval > 0 || renewal.is_some();
    let each = |name: &str| get(name).and_then(Value::as_str) == Some("every_request");
    let mut parts = vec![lifetime];
    if held && each("effort_draws") {
        parts.push("effort drawn again at every request".to_owned());
    }
    if let Some(every) = get("effort_every_requests").and_then(Value::as_u64) {
        parts.push(format!(
            "effort drawn again after {every} requests while the model is held"
        ));
    }
    let strategies = target != Target::Codex
        && (target != Target::Claude || get("request_strategies") == Some(&json!(true)));
    if strategies && held && each("strategy_draws") {
        parts.push("strategy drawn again at every request".to_owned());
    }
    if strategies
        && held
        && let Some(every) = get("strategy_every_requests").and_then(Value::as_u64)
    {
        parts.push(format!(
            "strategy drawn again after {every} requests while the model is held"
        ));
    }
    writeln!(output, "{:<10}{}", "commits", parts.join("; "))?;
    let next = match target {
        Target::Codex => "select the profile with rdd codex-live --profile NAME",
        Target::Claude => {
            if get("requests").and_then(Value::as_str) == Some("sample") {
                "the next prompt you submit is sampled; /rdd off or /rdd pause stops it per conversation"
            } else {
                "requests stay native unless a conversation turns sampling on with /rdd on or /rdd once"
            }
        }
        Target::Pi => {
            "the next request is sampled where the extension is enabled; /rdd off pauses a session"
        }
        Target::OpenCode => {
            "the next request is sampled where the plugin is enabled; /rdd-off pauses a session"
        }
    };
    writeln!(output, "{:<10}{next}", "next")?;
    writeln!(output)?;
    output.flush()?;
    crate::terminal::presentation()?;
    Ok(())
}

/// Ask through the profile's main choices, changing `profile` in place.
/// `None` when the person leaves without finishing.
fn interview(
    target: Target,
    ask: &mut Ask<impl BufRead>,
    profile: &mut Value,
    // The models the host lists for this configuration, when it can say.
    discover: &dyn Fn() -> Vec<String>,
) -> io::Result<Option<()>> {
    let fields = profile.as_object_mut().expect("profiles are objects");

    // Candidates.
    let current: Vec<String> = fields
        .get("models")
        .and_then(Value::as_array)
        .map(|models| {
            models
                .iter()
                .filter_map(
                    |model| match (model["provider"].as_str(), model["model"].as_str()) {
                        (Some(provider), Some(id)) => Some(format!("{provider}/{id}")),
                        (None, Some(id)) => Some(id.to_owned()),
                        _ => None,
                    },
                )
                .collect()
        })
        .unwrap_or_default();
    // Each listed model's earlier entry, so fields the questions do not
    // cover stay with it.
    let mut entries_before = std::collections::HashMap::new();
    let mut efforts_before = std::collections::HashMap::new();
    for model in fields
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = match (model["provider"].as_str(), model["model"].as_str()) {
            (Some(provider), Some(id)) => format!("{provider}/{id}"),
            (_, id) => id.unwrap_or_default().to_owned(),
        };
        entries_before.insert(name.clone(), model.clone());
        if let Some(efforts) = model["efforts"].as_array() {
            efforts_before.insert(
                name,
                efforts
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
    }
    let mut listed_models = Vec::new();
    let prompt = match target {
        Target::Codex => {
            eprintln!(
                "Use model IDs from rdd catalog codex with the same native options as codex-live."
            );
            "Models"
        }
        Target::Claude => {
            eprintln!(
                "Models: aliases such as haiku, sonnet, opus, or exact model IDs. Claude Code \
                 resolves them, and your access, when it runs."
            );
            "Models"
        }
        Target::Pi => {
            eprintln!(
                "Models as provider/model, as Pi lists them in its model picker. Leave empty \
                 to keep each session's current model."
            );
            "Models"
        }
        Target::OpenCode => {
            let listed = discover();
            if listed.is_empty() {
                eprintln!(
                    "Models as provider/model. Leave empty to keep each session's current model."
                );
            } else {
                eprintln!("OpenCode offers {} models here, for example:", listed.len());
                for model in listed.iter().take(12) {
                    eprintln!("  {model}");
                }
                // A long list is searched rather than scrolled.
                while listed.len() > 12 {
                    let text = ask.line("Search the models (empty to go on)", "")?;
                    if text.is_empty() {
                        break;
                    }
                    let found: Vec<&String> = listed
                        .iter()
                        .filter(|model| model.to_lowercase().contains(&text.to_lowercase()))
                        .collect();
                    for model in found.iter().take(30) {
                        eprintln!("  {model}");
                    }
                    match found.len() {
                        0 => eprintln!("  none match"),
                        count if count > 30 => eprintln!("  … and {} more", count - 30),
                        _ => {}
                    }
                }
            }
            listed_models = listed;
            "Models (provider/model)"
        }
    };
    let models: Vec<String> = ask
        .line(prompt, &current.join(","))?
        .split(',')
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect();
    for model in &models {
        if !listed_models.is_empty() && !listed_models.contains(model) {
            eprintln!(
                "{model} is not among the models OpenCode lists here; RDD will refuse it until it is."
            );
        }
    }
    let scale = match target {
        Target::Claude => Some("low, medium, high, xhigh, max; empty keeps the native effort"),
        Target::Pi => {
            Some("off, minimal, low, medium, high, xhigh, max; empty allows each it supports")
        }
        Target::OpenCode | Target::Codex => None,
    };
    let mut entries = Vec::new();
    for model in &models {
        let hint = scale.unwrap_or("variant IDs in order; empty allows each it offers");
        let default = efforts_before.get(model).cloned().unwrap_or_default();
        let efforts: Vec<String> = if target == Target::Codex {
            Vec::new()
        } else {
            ask.line(&format!("Efforts for {model} ({hint})"), &default)?
                .split(',')
                .map(|item| item.trim().to_owned())
                .filter(|item| !item.is_empty())
                .collect()
        };
        let mut entry = entries_before
            .get(model)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        entry.remove("efforts");
        match (target, model.split_once('/')) {
            (Target::Claude | Target::Codex, _) => {
                entry.insert("model".into(), json!(model));
            }
            (_, Some((provider, id))) => {
                entry.insert("provider".into(), json!(provider));
                entry.insert("model".into(), json!(id));
            }
            (_, None) => {
                eprintln!("{model} needs the form provider/model.");
                return Ok(None);
            }
        }
        if !efforts.is_empty() {
            entry.insert("efforts".into(), json!(efforts));
        }
        entries.push(Value::Object(entry));
    }
    // Weights, and whether they form a finite pool.
    if entries.len() > 1 {
        let before: Vec<String> = entries
            .iter()
            .map(|entry| entry["capsules"].as_u64().unwrap_or(1).to_string())
            .collect();
        let even = before.iter().all(|count| count == "1");
        eprintln!(
            "Capsules weight each model, 1 to 12 in the order above, such as 3,2,1. \
             Empty or all 1 draws them evenly."
        );
        let shown = if even {
            String::new()
        } else {
            before.join(",")
        };
        let answer = ask.line("Model capsules", &shown)?;
        let counts: Vec<u64> = if answer.is_empty() {
            vec![1; entries.len()]
        } else {
            match answer
                .split(',')
                .map(|item| item.trim().parse::<u64>())
                .collect::<Result<Vec<_>, _>>()
            {
                Ok(counts)
                    if counts.len() == entries.len()
                        && counts.iter().all(|c| (1..=12).contains(c)) =>
                {
                    counts
                }
                _ => {
                    eprintln!(
                        "Give one count from 1 to 12 for each of the {} models.",
                        entries.len()
                    );
                    return Ok(None);
                }
            }
        };
        for (entry, count) in entries.iter_mut().zip(&counts) {
            let entry = entry.as_object_mut().expect("entries are objects");
            if *count == 1 {
                entry.remove("capsules");
            } else {
                entry.insert("capsules".into(), json!(count));
            }
        }
        let deck = fields.get("model_deck") == Some(&json!(true));
        let total: u64 = counts.iter().sum();
        let pool = ask.choose(
            "Draw models",
            &[
                "independently, with chances in proportion to the capsules at every draw",
                &format!(
                    "from a finite pool: every {total} new draws use each model's capsules exactly once"
                ),
            ],
            usize::from(deck),
        )?;
        set(fields, "model_deck", (pool == 1).then(|| json!(true)));
    } else {
        fields.remove("model_deck");
        for entry in &mut entries {
            entry
                .as_object_mut()
                .expect("entries are objects")
                .remove("capsules");
        }
    }
    if entries.is_empty() {
        fields.remove("models");
    } else {
        fields.insert("models".into(), Value::Array(entries));
    }

    if target == Target::Codex {
        let fixed = fields
            .get("effort")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let effort = ask.line(
            "Fixed reasoning effort (empty uses the policy below)",
            fixed,
        )?;
        set(
            fields,
            "effort",
            (!effort.is_empty()).then(|| json!(effort)),
        );
    }

    // How efforts are drawn.
    const POLICIES: [&str; 3] = ["uniform", "galton", "walk"];
    let current = fields
        .get("effort_policy")
        .and_then(Value::as_str)
        .and_then(|name| POLICIES.iter().position(|policy| *policy == name))
        .unwrap_or(0);
    let policy = ask.choose(
        "Choose efforts",
        &[
            "evenly",
            "on a Galton board, favoring the middle of each model's ordered efforts",
            "by a walk, one level up or down from the model's last effort",
        ],
        current,
    )?;
    set(
        fields,
        "effort_policy",
        (policy > 0).then(|| json!(POLICIES[policy])),
    );

    // How long a draw lasts.
    let every = fields.get("draw_every_requests").and_then(Value::as_u64);
    let interval = fields
        .get("min_interval_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let now = match (every, interval) {
        (Some(0), _) => 2,
        (Some(n), _) if n > 1 => 1,
        (_, seconds) if seconds > 0 => 3,
        _ => 0,
    };
    let lifetime = ask.choose(
        "Draw a new configuration",
        &[
            "at every request",
            "every N requests",
            "once per session",
            "at most every N seconds",
        ],
        now,
    )?;
    set(fields, "draw_every_requests", None);
    set(fields, "min_interval_seconds", None);
    match lifetime {
        1 => {
            let n = ask.number(
                "Requests per draw",
                every.filter(|n| *n > 1).unwrap_or(3),
                2,
                10_000,
            )?;
            set(fields, "draw_every_requests", Some(json!(n)));
        }
        2 => set(fields, "draw_every_requests", Some(json!(0))),
        3 => {
            let seconds = ask.number("Seconds", interval.max(300), 1, 86_400)?;
            set(fields, "min_interval_seconds", Some(json!(seconds)));
        }
        _ => {}
    }
    // A random length: after the fixed hold, or after each request when there
    // is none, a gate redraws with a chance. A whole-session draw has no end.
    let chance = fields.get("redraw_chance").and_then(Value::as_u64);
    let random = lifetime != 2
        && ask.yes(
            "After that, keep the draw for a random number of requests",
            chance.is_some(),
        )?;
    if random {
        let chance = ask.number(
            "Chance in percent that each later request redraws",
            chance.unwrap_or(25),
            1,
            99,
        )?;
        set(fields, "redraw_chance", Some(json!(chance)));
    } else {
        set(fields, "redraw_chance", None);
    }
    let held = lifetime != 0 || random;
    if target == Target::Codex {
        let default = fields
            .get("effort_every_requests")
            .and_then(Value::as_u64)
            .or_else(|| {
                (fields.get("effort_draws").and_then(Value::as_str) == Some("every_request"))
                    .then_some(1)
            });
        let interval = if held
            && ask.yes(
                "Draw reasoning effort separately while the model is held",
                default.is_some(),
            )? {
            Some(ask.number("Requests per effort draw", default.unwrap_or(1), 1, 10_000)?)
        } else {
            None
        };
        fields.remove("effort_draws");
        set(
            fields,
            "effort_every_requests",
            interval.map(|count| json!(count)),
        );
        let once = ask.yes(
            "Sample only the first managed request of the bridge and restore afterward",
            fields.get("once") == Some(&json!(true)),
        )?;
        set(fields, "once", once.then(|| json!(true)));
        return Ok(Some(()));
    }

    let effort = match target {
        Target::Pi => "thinking level",
        Target::OpenCode => "variant",
        _ => "effort",
    };
    let effort_every = if held {
        let current = fields
            .get("effort_every_requests")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| {
                u64::from(fields.get("effort_draws") == Some(&json!("every_request")))
            });
        ask.number(
            &format!("Requests per {effort} while the model is held (0 keeps it with the model)"),
            current,
            0,
            10_000,
        )?
    } else {
        0
    };
    set(
        fields,
        "effort_draws",
        (effort_every == 1).then(|| json!("every_request")),
    );
    set(
        fields,
        "effort_every_requests",
        (effort_every > 1).then(|| json!(effort_every)),
    );

    // Strategies.
    let strategies = if target == Target::Claude {
        let on = ask.yes(
            "Send a strategy with each request you submit",
            fields.get("request_strategies") == Some(&json!(true)),
        )?;
        set(fields, "request_strategies", on.then(|| json!(true)));
        on
    } else {
        true
    };
    if strategies {
        if let Some(cards) = fields.get("strategies").and_then(Value::as_array) {
            eprintln!("Keeping your {} custom strategies.", cards.len());
        }
        let deck = ask.choose(
            "Strategies",
            &["drawn independently", "dealt from a deck without repeats"],
            usize::from(fields.get("strategy_deck") == Some(&json!(true))),
        )?;
        set(fields, "strategy_deck", (deck == 1).then(|| json!(true)));
        let interval = fields
            .get("strategy_every_requests")
            .and_then(Value::as_u64);
        let lifetime = match interval {
            Some(n) => n,
            None if fields.get("strategy_draws") == Some(&json!("every_request")) => 1,
            None => 0,
        };
        let every = if held {
            ask.number(
                "Requests per strategy while the model is held (0 keeps it with the model)",
                lifetime,
                0,
                10_000,
            )?
        } else {
            0
        };
        set(
            fields,
            "strategy_draws",
            (every == 1).then(|| json!("every_request")),
        );
        set(
            fields,
            "strategy_every_requests",
            (every > 1).then(|| json!(every)),
        );
    } else {
        set(fields, "strategy_deck", None);
        set(fields, "strategy_draws", None);
        set(fields, "strategy_every_requests", None);
    }

    // Claude Code's own switches.
    if target == Target::Claude {
        let sample = ask.yes(
            "Sample requests by default (otherwise only after /rdd on or /rdd once)",
            fields.get("requests").and_then(Value::as_str) == Some("sample"),
        )?;
        set(fields, "requests", sample.then(|| json!("sample")));
        let recursive = ask.yes(
            "Draw a model for each new subagent",
            fields.get("delegation").and_then(Value::as_str) == Some("recursive"),
        )?;
        set(fields, "delegation", recursive.then(|| json!("recursive")));
        let chance = ask.number(
            "Recovery chance after a failure, in percent (0 is off)",
            fields
                .get("recovery_chance")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            0,
            100,
        )?;
        set(
            fields,
            "recovery_chance",
            (chance > 0).then(|| json!(chance)),
        );
    }
    Ok(Some(()))
}

/// Set a field, or remove it to fall back to its default.
fn set(fields: &mut Map<String, Value>, name: &str, value: Option<Value>) {
    match value {
        Some(value) => {
            fields.insert(name.to_owned(), value);
        }
        None => {
            fields.remove(name);
        }
    }
}

struct Ask<R: BufRead> {
    input: R,
}

impl<R: BufRead> Ask<R> {
    fn line(&mut self, prompt: &str, default: &str) -> io::Result<String> {
        if default.is_empty() {
            eprint!("{prompt}: ");
        } else {
            eprint!("{prompt} [{default}]: ");
        }
        io::stderr().flush()?;
        let mut answer = String::new();
        if self.input.read_line(&mut answer)? == 0 {
            // The input ended: leave without writing.
            return Err(io::ErrorKind::Interrupted.into());
        }
        let answer = answer.trim();
        Ok(match answer {
            "" => default.to_owned(),
            // A lone dash clears a value that has one.
            "-" => String::new(),
            answer => answer.to_owned(),
        })
    }

    fn choose(&mut self, prompt: &str, options: &[&str], default: usize) -> io::Result<usize> {
        eprintln!("{prompt}:");
        for (index, option) in options.iter().enumerate() {
            eprintln!("  {} {option}", index + 1);
        }
        loop {
            let answer = self.line("Choice", &(default + 1).to_string())?;
            match answer.parse::<usize>() {
                Ok(choice) if (1..=options.len()).contains(&choice) => return Ok(choice - 1),
                _ => eprintln!("Enter a number from 1 to {}.", options.len()),
            }
        }
    }

    fn yes(&mut self, prompt: &str, default: bool) -> io::Result<bool> {
        loop {
            let answer = self.line(&format!("{prompt}? y/n"), if default { "y" } else { "n" })?;
            match answer.to_ascii_lowercase().as_str() {
                "y" | "yes" => return Ok(true),
                "n" | "no" => return Ok(false),
                _ => eprintln!("Answer y or n."),
            }
        }
    }

    fn number(&mut self, prompt: &str, default: u64, low: u64, high: u64) -> io::Result<u64> {
        loop {
            let answer = self.line(prompt, &default.to_string())?;
            match answer.parse::<u64>() {
                Ok(value) if (low..=high).contains(&value) => return Ok(value),
                _ => eprintln!("Enter a number from {low} to {high}."),
            }
        }
    }
}

/// The models OpenCode lists for this environment, without a model request.
/// Empty when OpenCode cannot be asked.
fn opencode_models(directory: Option<&Path>) -> Vec<String> {
    let Ok(program) = which::which("opencode") else {
        return Vec::new();
    };
    let mut command = Command::new(program);
    command
        .args(["models", "--standalone"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // List what the configuration being edited would see.
    if let Some(directory) = directory {
        command.env("OPENCODE_CONFIG_DIR", directory);
    }
    let Ok(mut child) = command.spawn() else {
        return Vec::new();
    };
    // Read while OpenCode writes, so a long listing cannot fill the pipe.
    let reader = child.stdout.take().map(|stdout| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stdout.take(1 << 20).read_to_string(&mut text);
            text
        })
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    let finished = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Err(_) => break false,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let text = reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    if !finished {
        return Vec::new();
    }
    text.lines()
        .map(str::trim)
        .filter(|line| line.contains('/') && !line.contains(' '))
        .map(str::to_owned)
        .collect()
}

/// Field-by-field changes, as they will be written.
fn differences(before: &Value, after: &Value) -> Vec<String> {
    let empty = Map::new();
    let before = before.as_object().unwrap_or(&empty);
    let after = after.as_object().unwrap_or(&empty);
    let mut names: Vec<&String> = before.keys().chain(after.keys()).collect();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .filter_map(|name| match (before.get(name), after.get(name)) {
            (Some(old), Some(new)) if old != new => Some(format!("{name}: {old} -> {new}")),
            (None, Some(new)) => Some(format!("{name}: {new}")),
            (Some(_), None) => Some(format!("{name}: removed (default)")),
            _ => None,
        })
        .collect()
}

fn read(path: &Path) -> io::Result<Value> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(json!({})),
        Err(error) => return Err(error),
    };
    if bytes.len() > 64 * 1024 {
        return Err(invalid(format!("{} is larger than 64 KiB", path.display())));
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(value @ Value::Object(_)) => Ok(value),
        Ok(_) => Err(invalid(format!("{} is not a JSON object", path.display()))),
        Err(error) => Err(invalid(format!("{}: {error}", path.display()))),
    }
}

/// Replace the profile in one step, keeping its permissions.
fn write(path: &Path, profile: &Value) -> io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| invalid("the profile path has no directory"))?;
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer_pretty(&mut file, profile)?;
    writeln!(file)?;
    file.flush()?;
    if let Ok(metadata) = fs::metadata(path) {
        file.as_file().set_permissions(metadata.permissions())?;
    }
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interview_changes_only_its_fields_and_keeps_custom_strategies() {
        let mut profile = json!({
            "strategies": [{"name": "Mine", "guidance": "Keep me."}],
            "redraw_after_seconds": 90,
            "models": [{"provider": "a", "model": "one", "efforts": ["low", "high"]}],
        });
        // Models kept, their efforts kept, Galton, once per session,
        // effort per request, deck, strategy per request.
        let answers = "\n\n2\n3\n1\n2\n1\n";
        let mut ask = Ask {
            input: io::Cursor::new(answers),
        };
        interview(Target::OpenCode, &mut ask, &mut profile, &Vec::new)
            .unwrap()
            .unwrap();
        assert_eq!(profile["strategies"][0]["name"], "Mine");
        assert_eq!(profile["redraw_after_seconds"], 90);
        assert_eq!(profile["models"][0]["efforts"], json!(["low", "high"]));
        assert_eq!(profile["effort_policy"], "galton");
        assert_eq!(profile["draw_every_requests"], 0);
        assert_eq!(profile["effort_draws"], "every_request");
        assert_eq!(profile["strategy_deck"], true);
        assert_eq!(profile["strategy_draws"], "every_request");
        assert!(crate::integrate::review(Host::OpenCode, &profile).is_ok());
        // Choosing the defaults removes the fields again.
        let mut ask = Ask {
            input: io::Cursor::new("\n\n1\n1\nn\n1\n"),
        };
        interview(Target::OpenCode, &mut ask, &mut profile, &Vec::new)
            .unwrap()
            .unwrap();
        for name in [
            "effort_policy",
            "draw_every_requests",
            "effort_draws",
            "strategy_deck",
        ] {
            assert!(profile.get(name).is_none(), "{name}");
        }
        assert_eq!(profile["strategies"][0]["name"], "Mine");
    }

    #[test]
    fn model_capsules_and_pools_are_asked_and_other_model_fields_kept() {
        let mut profile = json!({
            "models": [
                {"provider": "a", "model": "one", "capsules": 2},
                {"provider": "b", "model": "two", "efforts": ["x"]},
            ],
        });
        let listed: Vec<String> = (0..40).map(|i| format!("p/m{i}")).collect();
        // Search once, keep both models and their efforts, capsules 3,1,
        // a finite pool, then the defaults for the rest.
        let answers = "m3\n\n\n\n\n3,1\n2\n1\n1\nn\n1\n";
        let mut ask = Ask {
            input: io::Cursor::new(answers),
        };
        interview(Target::OpenCode, &mut ask, &mut profile, &|| listed.clone())
            .unwrap()
            .unwrap();
        assert_eq!(profile["models"][0]["capsules"], 3);
        assert!(profile["models"][1].get("capsules").is_none());
        assert_eq!(profile["models"][1]["efforts"], json!(["x"]));
        assert_eq!(profile["model_deck"], true);
        // Back to one model: no pool, no capsules.
        let mut ask = Ask {
            input: io::Cursor::new("\na/one\n\n1\n1\nn\n1\n"),
        };
        interview(Target::OpenCode, &mut ask, &mut profile, &|| listed.clone())
            .unwrap()
            .unwrap();
        assert!(profile.get("model_deck").is_none());
        assert!(profile["models"][0].get("capsules").is_none());
    }

    #[test]
    fn a_random_lifetime_is_offered_after_any_ending_hold() {
        let mut profile = json!({"models": [{"provider": "a", "model": "one"}]});
        // Keep the model, even efforts, every 4 requests, then a random
        // length at 30%, efforts held, independent strategies.
        let mut ask = Ask {
            input: io::Cursor::new("\n\n1\n2\n4\ny\n30\n3\n1\n2\n"),
        };
        interview(Target::Pi, &mut ask, &mut profile, &Vec::new)
            .unwrap()
            .unwrap();
        assert_eq!(profile["draw_every_requests"], 4);
        assert_eq!(profile["redraw_chance"], 30);
        assert_eq!(profile["effort_every_requests"], 3);
        assert_eq!(profile["strategy_every_requests"], 2);
        let summary = crate::integrate::review(Host::Pi, &profile).unwrap();
        assert!(
            summary.contains("serves 6.3 requests on average"),
            "{summary}"
        );
    }

    #[test]
    fn a_dash_clears_a_listed_value() {
        let mut profile = json!({"models": [{"provider": "a", "model": "one"}]});
        let mut ask = Ask {
            input: io::Cursor::new("-\n1\n1\nn\n1\n"),
        };
        interview(Target::Pi, &mut ask, &mut profile, &Vec::new)
            .unwrap()
            .unwrap();
        assert!(profile.get("models").is_none(), "{profile}");
    }

    #[test]
    fn an_ended_input_leaves_without_an_answer() {
        let mut profile = json!({});
        let mut ask = Ask {
            input: io::Cursor::new("sonnet\n"),
        };
        let error = interview(Target::Claude, &mut ask, &mut profile, &Vec::new).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn writes_replace_the_file_and_report_changes() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("rdd.json");
        write(&path, &json!({"requests": "sample"})).unwrap();
        assert_eq!(read(&path).unwrap(), json!({"requests": "sample"}));
        assert_eq!(
            differences(&json!({"a": 1, "b": 2}), &json!({"a": 1, "b": 3, "c": 4})),
            ["b: 2 -> 3", "c: 4"]
        );
        fs::write(&path, "[1]").unwrap();
        assert!(read(&path).is_err());
    }
}
