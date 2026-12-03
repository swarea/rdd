//! Install RDD's Claude Code hooks and read their user profile.
//!
//! The installer owns only handlers whose command reads an RDD profile. The
//! hooks read that profile at each event, so preferences change without a
//! reinstall, and an absent profile keeps Claude Code's native behavior.

use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::delegation::Pool;
use crate::agent::invalid;
use crate::integrate::Action;
use crate::integrate::Lifetime;
use crate::sample::{Agent, Catalog, Model, Strategy, builtin_strategies};

const DELEGATE: &str = " hook claude-delegate --profile ";
const RECOVER: &str = " hook claude --profile ";

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Delegation {
    #[default]
    Native,
    Recursive,
}

/// Whether the request module draws for each new main-loop request.
#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Requests {
    #[default]
    Native,
    Sample,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preference {
    model: String,
    efforts: Option<Vec<String>>,
    #[serde(default = "one")]
    capsules: u32,
}

fn one() -> u32 {
    1
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    models: Vec<Preference>,
    requests: Requests,
    delegation: Delegation,
    recovery_chance: u8,
    draw_every_requests: Option<u32>,
    min_interval_seconds: u32,
    /// Draw a strategy for each sampled main-loop request.
    request_strategies: bool,
    strategies: Option<Vec<Strategy>>,
    strategy_deck: bool,
    /// Deal request models from a finite pool of their capsules.
    model_deck: bool,
    /// `galton` favors the middle of each model's efforts, low to max.
    effort_policy: crate::sample::EffortPolicy,
    /// Whether a held model and effort also keep their strategy.
    strategy_draws: Lifetime,
    strategy_every_requests: Option<u32>,
    /// Whether a held model also keeps its effort.
    effort_draws: Lifetime,
    effort_every_requests: Option<u32>,
    /// Once a draw's fixed hold has lapsed, the chance in percent that each
    /// later request redraws it rather than keeping it.
    redraw_chance: Option<u8>,
}

impl Profile {
    pub fn load(path: &Path) -> io::Result<Self> {
        Self::load_selected(path, false)
    }

    /// Load a profile; a named one that was chosen must exist, rather than
    /// quietly falling back to defaults.
    pub fn load_selected(path: &Path, named: bool) -> io::Result<Self> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound && !named => {
                return Ok(Self::default());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(invalid(format!("no profile at {}", path.display())));
            }
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(64 * 1024 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > 64 * 1024 {
            return Err(invalid("Claude Code profile is too large"));
        }
        let profile: Self = serde_json::from_slice(&bytes)
            .map_err(|error| invalid(format!("invalid Claude Code profile: {error}")))?;
        profile.checked()
    }

    fn checked(self) -> io::Result<Self> {
        let profile = self;
        crate::integrate::check_renewal(profile.redraw_chance, profile.draw_every_requests)?;
        if profile.recovery_chance > 100 {
            return Err(invalid("recovery_chance must be from 0 to 100"));
        }
        crate::integrate::check_capsules(
            profile
                .models
                .iter()
                .map(|model| (&model.model, model.capsules)),
        )?;
        if profile.model_deck && profile.models.len() < 2 {
            return Err(invalid("model_deck needs at least two models"));
        }
        if profile.delegation == Delegation::Recursive {
            profile.pool()?;
        }
        if profile.requests == Requests::Sample {
            profile.request_pool()?;
        }
        if let Some(strategies) = &profile.strategies {
            crate::integrate::check_strategies(strategies)?;
        }
        crate::integrate::check_cadence(
            "strategy",
            profile.strategy_draws,
            profile.strategy_every_requests,
        )?;
        crate::integrate::check_cadence(
            "effort",
            profile.effort_draws,
            profile.effort_every_requests,
        )?;
        if !profile.request_strategies
            && (profile.strategies.is_some()
                || profile.strategy_deck
                || profile.strategy_draws != Lifetime::WithModel
                || profile.strategy_every_requests.is_some())
        {
            return Err(invalid(
                "set request_strategies to true to draw strategies for requests",
            ));
        }
        Ok(profile)
    }

    pub fn recovery_chance(&self) -> u8 {
        self.recovery_chance
    }

    /// The candidate pool for new subagents, or `None` to stay native.
    pub fn delegation(&self) -> io::Result<Option<Pool>> {
        if self.delegation == Delegation::Native {
            return Ok(None);
        }
        self.pool().map(Some)
    }

    fn pool(&self) -> io::Result<Pool> {
        if self.models.is_empty() {
            return Err(invalid("list at least one model in the profile's models"));
        }
        let mut candidates = Vec::new();
        for preference in &self.models {
            match &preference.efforts {
                None => candidates.push(preference.model.clone()),
                Some(efforts) if efforts.is_empty() => {
                    return Err(invalid(format!("{} lists no efforts", preference.model)));
                }
                Some(efforts) => candidates.extend(
                    efforts
                        .iter()
                        .map(|effort| format!("{}/{effort}", preference.model)),
                ),
            }
        }
        Pool::new(candidates).map(|pool| {
            pool.with_policy(self.effort_policy)
                .with_capsules(self.capsules())
        })
    }

    fn capsules(&self) -> std::collections::BTreeMap<String, u32> {
        self.models
            .iter()
            .map(|model| (model.model.clone(), model.capsules))
            .collect()
    }

    fn request_pool(&self) -> io::Result<Pool> {
        let mut candidates = Vec::new();
        for preference in &self.models {
            match &preference.efforts {
                None => candidates.push((preference.model.clone(), None)),
                Some(efforts) if efforts.is_empty() => {
                    return Err(invalid(format!("{} lists no efforts", preference.model)));
                }
                Some(efforts) => candidates.extend(
                    efforts
                        .iter()
                        .map(|level| (preference.model.clone(), Some(level.clone()))),
                ),
            }
        }
        Pool::root(candidates.into_iter()).map(|pool| {
            pool.with_policy(self.effort_policy)
                .with_capsules(self.capsules())
        })
    }

    fn summary(&self) -> String {
        let delegation = match self.delegation {
            Delegation::Native => "Subagents stay native".to_owned(),
            Delegation::Recursive => format!(
                "New subagents draw among {} model{}",
                self.models.len(),
                if self.models.len() == 1 { "" } else { "s" }
            ),
        };
        let requests = match self.requests {
            Requests::Native => "Request sampling is off by default. ",
            Requests::Sample => "Request sampling is on by default. ",
        };
        let recovery = match self.recovery_chance {
            0 => "recovery is off".to_owned(),
            chance => format!("recovery activates on {chance}% of eligible failures"),
        };
        let strategies = if self.request_strategies {
            let count = self.strategies.as_ref().map_or(6, Vec::len);
            let deck = if self.strategy_deck {
                " dealt from a deck"
            } else {
                ""
            };
            let cards = if count == 1 {
                "its one strategy".to_owned()
            } else {
                format!("one of {count} strategies")
            };
            format!("Requests draw {cards}{deck}. ")
        } else {
            String::new()
        };
        let mut holds = match (self.draw_every_requests, self.min_interval_seconds) {
            (Some(0), _) => "A draw holds for the conversation. ".to_owned(),
            (Some(every), _) if every > 1 => format!("A draw holds for {every} requests. "),
            (_, seconds) if seconds > 0 => format!("A draw holds for at least {seconds} s. "),
            _ => String::new(),
        };
        if let Some(chance) = self.redraw_chance {
            let text = crate::integrate::renewal_summary(
                chance,
                self.draw_every_requests,
                self.min_interval_seconds,
            );
            holds.push_str(&format!("{}. ", text.trim_start_matches(". ")));
        }
        if !holds.is_empty() && self.effort_draws == Lifetime::EveryRequest {
            holds.push_str("Its effort is drawn again for every request. ");
        }
        if !holds.is_empty()
            && let Some(interval) = self.effort_every_requests
        {
            holds.push_str(&format!(
                "Its effort is drawn again after {interval} requests. "
            ));
        }
        if !holds.is_empty()
            && self.request_strategies
            && self.strategy_draws == Lifetime::EveryRequest
        {
            holds.push_str("Its strategy is drawn again for every request. ");
        }
        let efforts = match self.effort_policy {
            crate::sample::EffortPolicy::Uniform => "",
            crate::sample::EffortPolicy::Galton => "Efforts fall on a Galton board. ",
            crate::sample::EffortPolicy::Walk => {
                "A model's effort walks one level up or down from its last. "
            }
        };
        let models = crate::integrate::model_capsules(
            self.models.iter().map(|model| model.capsules),
            self.model_deck,
        );
        // Subagent hooks keep no state between launches, so they draw by weight.
        let models = match models.strip_prefix(". ") {
            Some(text) if self.model_deck => format!("{text}. Subagents draw by weight. "),
            Some(text) => format!("{text}. "),
            None => String::new(),
        };
        format!("{requests}{models}{strategies}{holds}{efforts}{delegation}, and {recovery}")
    }
}

/// Where the Claude Code profile lives, beside the settings file.
pub(crate) fn profile_path(explicit: Option<PathBuf>) -> io::Result<PathBuf> {
    Ok(settings_path(explicit)?.with_file_name("rdd.json"))
}

/// Validate a profile as the hooks and request module would read it, and
/// describe it.
pub(crate) fn review(value: &Value) -> io::Result<String> {
    let profile: Profile = serde_json::from_value(value.clone())
        .map_err(|error| invalid(format!("invalid Claude Code profile: {error}")))?;
    Ok(profile.checked()?.summary())
}

fn settings_path(explicit: Option<PathBuf>) -> io::Result<PathBuf> {
    let path = match explicit {
        Some(path) => path,
        None => match env::var_os("CLAUDE_CONFIG_DIR").filter(|value| !value.is_empty()) {
            Some(directory) => PathBuf::from(directory).join("settings.json"),
            None => env::home_dir()
                .ok_or_else(|| invalid("cannot find the home directory"))?
                .join(".claude")
                .join("settings.json"),
        },
    };
    if !path.is_absolute() {
        return Err(invalid("use an absolute Claude Code settings path"));
    }
    Ok(path)
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn owned(handler: &Value) -> bool {
    handler
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains(DELEGATE) || command.contains(RECOVER))
}

/// Handler groups that RDD installs, keyed by hook event.
fn handlers(program: &str, profile: &str) -> [(&'static str, Value); 2] {
    let handler = |matcher: &str, operation: &str| {
        json!({
            "matcher": matcher,
            "hooks": [{
                "type": "command",
                "command": format!("{}{operation}{}", quote(program), quote(profile)),
                "timeout": 5
            }]
        })
    };
    [
        ("PreToolUse", handler("Agent", DELEGATE)),
        ("PostToolUseFailure", handler("Bash", RECOVER)),
    ]
}

/// Remove RDD-owned handlers and return how many were present.
fn strip(hooks: &mut Map<String, Value>) -> io::Result<Vec<Value>> {
    let mut removed = Vec::new();
    for event in ["PreToolUse", "PostToolUseFailure"] {
        let Some(groups) = hooks.get_mut(event) else {
            continue;
        };
        let groups = groups
            .as_array_mut()
            .ok_or_else(|| invalid(format!("hooks.{event} is not a list")))?;
        for group in groups.iter_mut() {
            if let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                for handler in list.extract_if(.., |handler| owned(handler)) {
                    removed.push(handler);
                }
            }
        }
        groups.retain(|group| {
            group
                .get("hooks")
                .and_then(Value::as_array)
                .is_none_or(|list| !list.is_empty())
        });
        if groups.is_empty() {
            hooks.shift_remove(event);
        }
    }
    Ok(removed)
}

/// Whether RDD's hooks are in the default user settings.
pub fn installed() -> crate::integrate::Installed {
    use crate::integrate::Installed;
    let present = (|| -> io::Result<(Vec<Value>, Vec<Value>)> {
        let path = settings_path(None)?;
        let mut settings: Value = serde_json::from_slice(&fs::read(&path)?)?;
        let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) else {
            return Ok((Vec::new(), Vec::new()));
        };
        let present = strip(hooks)?;
        let program = env::current_exe()?;
        let profile = path.with_file_name("rdd.json");
        let expected = handlers(
            program.to_str().unwrap_or_default(),
            profile.to_str().unwrap_or_default(),
        )
        .into_iter()
        .map(|(_, group)| group["hooks"][0].clone())
        .collect();
        Ok((present, expected))
    })();
    match present {
        Ok((present, _)) if present.is_empty() => Installed::Absent,
        Ok((present, expected)) if present == expected => Installed::Current,
        Ok(_) => Installed::Outdated,
        Err(_) => Installed::Absent,
    }
}

pub fn integrate(action: Action, explicit: Option<PathBuf>) -> io::Result<i32> {
    let path = settings_path(explicit)?;
    let profile = path.with_file_name("rdd.json");
    let original = match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut settings = match &original {
        Some(bytes) => serde_json::from_slice::<Value>(bytes)
            .map_err(|error| invalid(format!("cannot read {}: {error}", path.display())))?,
        None => json!({}),
    };
    let root = settings
        .as_object_mut()
        .ok_or_else(|| invalid(format!("{} is not a JSON object", path.display())))?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| invalid("the settings hooks entry is not an object"))?;

    let program = env::current_exe()?;
    let program = program
        .to_str()
        .ok_or_else(|| invalid("RDD executable path must be Unicode"))?;
    let profile_text = profile
        .to_str()
        .ok_or_else(|| invalid("profile path must be Unicode"))?;
    let expected = handlers(program, profile_text);
    let folder = plugin(&path);
    let source = module(program, profile_text);
    let module_now = module_state(&folder, &source)?;
    let present = strip(hooks)?;
    // Hand-written RDD handlers would patch the same Agent input or advise twice.
    let manual = hooks
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .any(|group| {
            group
                .get("hooks")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|handler| handler.get("command").and_then(Value::as_str))
                .any(|command| {
                    command.contains(" hook claude-delegate ") || command.contains(" hook claude ")
                })
        });
    let installed = match action {
        Action::Status => {
            let current = expected
                .iter()
                .map(|(_, group)| group["hooks"][0].clone())
                .collect::<Vec<_>>();
            if !present.is_empty() && present != current || module_now == Some(false) {
                println!(
                    "The hooks or the request module come from another RDD build or profile path. Run rdd integrate claude enable to update them."
                );
            }
            !present.is_empty()
        }
        Action::Install { .. } | Action::Enable | Action::Disable => {
            let enable = !matches!(action, Action::Disable);
            if enable {
                for (event, group) in expected {
                    hooks
                        .entry(event)
                        .or_insert_with(|| json!([]))
                        .as_array_mut()
                        .unwrap()
                        .push(group);
                }
            }
            if hooks.is_empty() {
                root.shift_remove("hooks");
            }
            // The request module is a plugin folder the settings list.
            let listed = list_plugin(root, &folder, enable)?;
            if enable {
                write_module(&folder, &source)?;
            } else if module_now.is_some() {
                fs::remove_dir_all(&folder)?;
            }
            if enable || !present.is_empty() || listed {
                write(&path, &settings, original.is_some())?;
            }
            enable
        }
    };
    println!(
        "Claude Code request module {} at {}",
        if installed {
            "installed"
        } else {
            "not installed"
        },
        folder.display()
    );
    println!(
        "Claude Code subagent and recovery hooks {} in {}",
        if installed {
            "installed"
        } else {
            "not installed"
        },
        path.display()
    );
    if manual && !matches!(action, Action::Disable) {
        println!(
            "These settings also contain RDD hooks configured by hand. Remove them so each event has one RDD handler."
        );
    }
    if !matches!(action, Action::Disable) {
        let summary = match Profile::load(&profile) {
            Ok(value) if !profile.exists() => format!("absent. {}", value.summary()),
            Ok(value) => value.summary(),
            Err(error) => error.to_string(),
        };
        println!("Profile {} {summary}", profile.display());
    }
    Ok(0)
}

fn write(path: &Path, settings: &Value, existed: bool) -> io::Result<()> {
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent)?;
    let mut file = tempfile::Builder::new()
        .prefix(".rdd-settings-")
        .tempfile_in(parent)?;
    serde_json::to_writer_pretty(&mut file, settings)?;
    file.write_all(b"\n")?;
    if existed {
        file.as_file()
            .set_permissions(fs::metadata(path)?.permissions())?;
    }
    file.persist(path)?;
    Ok(())
}

#[derive(Default, Deserialize)]
struct Request {
    force: bool,
    max_effort: Option<String>,
    requests_since: Option<u32>,
    strategy_requests_since: Option<u32>,
    effort_requests_since: Option<u32>,
    elapsed_seconds: Option<f64>,
    retained: Option<Retained>,
    /// The module can send guidance with this request.
    #[serde(default)]
    strategy: bool,
    /// Strategy cards already dealt in this conversation's deck.
    #[serde(default)]
    dealt: Vec<String>,
    /// Model capsules already taken from this conversation's pool.
    #[serde(default)]
    models_used: Vec<String>,
}

#[derive(Deserialize)]
struct Retained {
    model: String,
    effort: Option<String>,
    #[serde(default)]
    strategy: Option<String>,
}

/// Answer the request module: `"native"`, `null` to hold, or a fresh draw.
pub fn draw_request(profile: &Path, session_policy: bool, named: bool) -> io::Result<i32> {
    let profile = Profile::load_selected(profile, named)?;
    let request: Request = if session_policy {
        // A 64 KiB profile can list long model IDs with up to 12 capsules
        // each. The request carries one ID for each capsule already used.
        crate::integrate::decode(io::stdin().lock(), 1024 * 1024, "Claude Code request state")?
    } else {
        Request::default()
    };
    let mut output = io::stdout().lock();
    if !request.force && profile.requests == Requests::Native {
        writeln!(output, "\"native\"")?;
        return output.flush().map(|()| 0);
    }
    let mut pool = profile.request_pool()?;
    if let Some(limit) = &request.max_effort {
        pool = pool.cap(limit)?;
    }
    let wants_strategy = request.strategy && profile.request_strategies;
    let effort_due = crate::integrate::draw_due(
        profile.effort_draws,
        profile.effort_every_requests,
        request.effort_requests_since,
    );
    let independent_effort =
        profile.effort_draws == Lifetime::EveryRequest || profile.effort_every_requests.is_some();
    // An independent effort can be replaced early if the host no longer
    // authorizes it for the held model.
    let authorized = request.retained.as_ref().is_some_and(|held| {
        if independent_effort {
            pool.offers(&held.model)
        } else {
            pool.authorizes(&held.model, &held.effort)
        }
    });
    let fixed = crate::integrate::holds(
        profile.draw_every_requests,
        profile.min_interval_seconds,
        request.requests_since,
        request.elapsed_seconds,
    );
    // Past its fixed hold, an authorized draw meets the renewal gate, if any.
    let mut gate = None;
    let keep = authorized
        && (fixed
            || match profile.redraw_chance {
                Some(chance) if request.requests_since.is_some() => {
                    let (redraw, dimension) = crate::integrate::renewal(chance)?;
                    gate = Some(dimension);
                    !redraw
                }
                _ => false,
            });
    if keep {
        let held = request.retained.as_ref().expect("checked above");
        let mut answer = json!({ "held": true });
        let mut dimensions: Vec<crate::journal::Dimension> = gate.take().into_iter().collect();
        // The model stays; its effort is drawn again among those it offers.
        if (effort_due || independent_effort && !pool.authorizes(&held.model, &held.effort))
            && let Some((effort, dimension)) = pool.draw_effort(
                &held.model,
                crate::entropy::random_seed()?,
                Some(&held.effort),
            )
        {
            answer["effort"] = json!(effort);
            dimensions.extend(dimension);
        }
        if wants_strategy {
            // The strategy keeps the held card, with its current guidance,
            // unless the profile deals one per request or the card is gone,
            // as after a turn that carried none.
            let cards = profile.strategies();
            let kept = held
                .strategy
                .as_ref()
                .filter(|_| {
                    !crate::integrate::draw_due(
                        profile.strategy_draws,
                        profile.strategy_every_requests,
                        request.strategy_requests_since,
                    )
                })
                .and_then(|name| cards.iter().find(|card| &card.name == name));
            match kept {
                Some(card) => {
                    answer["strategy"] = json!({ "name": card.name, "guidance": card.guidance });
                }
                None => {
                    let seed = crate::entropy::random_seed()?;
                    deal_strategy(&profile, seed, request.dealt, &mut answer, &mut dimensions)?;
                    answer["seed"] = json!(seed.to_string());
                }
            }
        }
        if !dimensions.is_empty() {
            answer["dimensions"] = json!(dimensions);
        }
        if answer.as_object().is_some_and(|fields| fields.len() == 1) {
            writeln!(output, "null")?;
        } else {
            serde_json::to_writer(&mut output, &answer)?;
            writeln!(output)?;
        }
        return output.flush().map(|()| 0);
    }
    let seed = crate::entropy::random_seed()?;
    // A walk continues from the effort last drawn for the same model.
    let prior = request
        .retained
        .as_ref()
        .map(|held| (held.model.as_str(), &held.effort));
    let (model, effort, mut dimensions, used) = pool.deal_after(
        seed,
        profile.model_deck.then_some(&request.models_used[..]),
        prior,
    );
    // The gate that ended the previous draw leads the new one.
    if let Some(gate) = gate {
        dimensions.insert(0, gate);
    }
    let mut answer = json!({
        "model": model, "effort": effort, "seed": seed.to_string(),
    });
    if let Some(used) = used {
        // The module keeps these once a model request uses the drawn model.
        answer["models_used"] = json!(used);
    }
    if wants_strategy {
        deal_strategy(&profile, seed, request.dealt, &mut answer, &mut dimensions)?;
    }
    answer["dimensions"] = json!(dimensions);
    serde_json::to_writer(&mut output, &answer)?;
    writeln!(output)?;
    output.flush().map(|()| 0)
}

/// Draw a strategy, from the deck when the profile keeps one, into an answer
/// and its presenting dimensions.
fn deal_strategy(
    profile: &Profile,
    seed: u64,
    dealt: Vec<String>,
    answer: &mut Value,
    dimensions: &mut Vec<crate::journal::Dimension>,
) -> io::Result<()> {
    // Strategy is an independent factor with its own stream, so adding it
    // leaves the model and effort a seed selects unchanged.
    let catalog = Catalog {
        source: "configured",
        agents: vec![Agent {
            harness: None,
            source: "configured",
            models: vec![Model::inherited()],
        }],
        strategies: profile.strategies(),
        effort_policy: crate::sample::EffortPolicy::Uniform,
    };
    let dealt = if profile.strategy_deck {
        dealt
    } else {
        Vec::new()
    };
    let draw = catalog
        .deal(strategy_seed(seed), &dealt)
        .ok_or_else(|| invalid("no strategy to draw"))?;
    let (name, guidance) = draw.strategy();
    answer["strategy"] = json!({ "name": name, "guidance": guidance });
    if profile.strategy_deck {
        let (dimension, after) = crate::integrate::deck(&catalog, &dealt, name);
        dimensions.push(dimension);
        answer["dealt"] = json!(after);
    } else {
        let start = dimensions.len();
        dimensions.extend(
            crate::journal::dimensions(&draw)
                .into_iter()
                .filter(|dimension| dimension.name == "strategy"),
        );
        crate::integrate::weigh_strategies(&catalog, &mut dimensions[start..]);
    }
    Ok(())
}

/// The seed of a request's strategy, derived from the request seed.
fn strategy_seed(seed: u64) -> u64 {
    seed ^ 0x5354_5241_5445_4759
}

impl Profile {
    fn strategies(&self) -> Vec<Strategy> {
        self.strategies.clone().unwrap_or_else(builtin_strategies)
    }
}

const MARKER: &str = "// Managed by rdd integrate claude\n";
const PLUGIN_DIRS: &str = "CLAUDE_CODE_PLUGIN_DIRS";

/// The request module's plugin folder, beside the settings file.
fn plugin(settings: &Path) -> PathBuf {
    settings.with_file_name("rdd-plugin")
}

fn module(program: &str, profile: &str) -> String {
    let config = json!({ "program": program, "profile": profile });
    let source = include_str!("../../integrations/claude.ts").replacen(
        "const installation = { program: \"\", profile: \"\" };",
        &format!("const installation = {config};"),
        1,
    );
    format!("{MARKER}{source}")
}

/// Whether the folder holds RDD's module, and whether it matches this build.
fn module_state(folder: &Path, expected: &str) -> io::Result<Option<bool>> {
    match fs::read_to_string(folder.join("hooks").join("register.ts")) {
        Ok(text) if text.starts_with(MARKER) => Ok(Some(text == expected)),
        Ok(_) => Err(invalid(format!(
            "{} is owned outside RDD",
            folder.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if folder.exists() {
                Err(invalid(format!(
                    "{} is owned outside RDD",
                    folder.display()
                )))
            } else {
                Ok(None)
            }
        }
        Err(error) => Err(error),
    }
}

fn write_module(folder: &Path, source: &str) -> io::Result<()> {
    fs::create_dir_all(folder.join(".claude-plugin"))?;
    fs::create_dir_all(folder.join("hooks"))?;
    fs::write(
        folder.join(".claude-plugin").join("plugin.json"),
        serde_json::to_vec_pretty(&json!({
            "name": "rdd",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Roulette-Driven Development: draw a model and effort for each new request",
        }))?,
    )?;
    fs::write(
        folder.join("hooks").join("hooks.json"),
        b"{ \"modules\": [\"./register.ts\"] }\n",
    )?;
    fs::write(folder.join("hooks").join("register.ts"), source)
}

/// Add or remove the plugin folder in the settings' plugin folder list,
/// keeping every other folder. Returns whether it was listed before.
fn list_plugin(root: &mut Map<String, Value>, folder: &Path, add: bool) -> io::Result<bool> {
    let env = root
        .entry("env")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| invalid("the settings env entry is not an object"))?;
    let current = env.get(PLUGIN_DIRS).and_then(Value::as_str).unwrap_or("");
    let mut folders = std::env::split_paths(current)
        .filter(|path| !path.as_os_str().is_empty())
        .collect::<Vec<_>>();
    let listed = folders.iter().any(|path| path == folder);
    folders.retain(|path| path != folder);
    if add {
        folders.push(folder.to_owned());
    }
    if folders.is_empty() {
        env.shift_remove(PLUGIN_DIRS);
    } else {
        let joined = std::env::join_paths(&folders)
            .map_err(|_| invalid("a plugin folder path contains the path separator"))?;
        let joined = joined
            .into_string()
            .map_err(|_| invalid("plugin folder paths must be Unicode"))?;
        env.insert(PLUGIN_DIRS.into(), joined.into());
    }
    if env.is_empty() {
        root.shift_remove("env");
    }
    Ok(listed)
}
