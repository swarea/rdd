use std::collections::BTreeMap;
use std::env;
use std::io::{self, Read};

use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::journal::{Dimension, Event as Moment, Instrument, Record, State};
use crate::sample::EffortPolicy;
use crate::{
    agent::{invalid, valid_id},
    entropy,
};

/// The values Claude Code's Agent tool accepts for `model` and `effort`, as
/// declared in its input schema in Claude Code 2.1.333. Claude Code does not
/// publish a listing to discover them from, so they are maintained here.
/// Claude Code still resolves each alias and enforces the efforts a model
/// supports; RDD only refuses values the tool would never accept.
pub const MODEL_ALIASES: &[&str] = &["haiku", "sonnet", "opus", "fable"];
pub const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

pub struct Pool {
    models: BTreeMap<String, Vec<Option<String>>>,
    /// Each model's capsules; a model not listed holds one.
    capsules: BTreeMap<String, u32>,
    policy: EffortPolicy,
}

/// One selection: a model, and an effort among that model's efforts in the
/// order they are presented.
struct Picked {
    model: usize,
    effort: usize,
    efforts: Vec<Option<String>>,
    fall: Vec<bool>,
    /// The effort a walk stepped from.
    from: Option<usize>,
}

/// Choose among a model's `efforts` by `policy`. An ordered policy takes
/// them in Claude Code's order, from low to max; a walk steps from the
/// `previous` effort when the model still offers it. Returns the chosen
/// position, the path that decided it, and where a walk started.
fn choose_effort(
    policy: EffortPolicy,
    rng: &mut ChaCha8Rng,
    efforts: &mut [Option<String>],
    previous: Option<&Option<String>>,
) -> (usize, Vec<bool>, Option<usize>) {
    if policy.ordered() && efforts.len() > 1 {
        efforts.sort_by_key(|effort| {
            EFFORTS
                .iter()
                .position(|level| Some(*level) == effort.as_deref())
        });
    }
    let from = previous.and_then(|previous| efforts.iter().position(|effort| effort == previous));
    match (policy, efforts.len(), from) {
        (EffortPolicy::Galton, 2.., _) => {
            let fall: Vec<bool> = (1..efforts.len()).map(|_| rng.random::<bool>()).collect();
            (crate::galton::bin(&fall), fall, None)
        }
        (EffortPolicy::Walk, 2.., Some(from)) => {
            let up = rng.random::<bool>();
            (
                crate::sample::step(from, up, efforts.len()),
                vec![up],
                Some(from),
            )
        }
        _ => (rng.random_range(0..efforts.len()), Vec::new(), None),
    }
}

impl Pool {
    pub fn new(candidates: Vec<String>) -> io::Result<Self> {
        let mut models = BTreeMap::<String, Vec<Option<String>>>::new();
        for candidate in candidates {
            let (model, effort) = match candidate.split_once('/') {
                Some((model, effort)) => (model, Some(effort)),
                None => (candidate.as_str(), None),
            };
            if !MODEL_ALIASES.contains(&model)
                || effort.is_some_and(|effort| !EFFORTS.contains(&effort))
            {
                return Err(invalid(format!(
                    "{candidate:?} is not a Claude Code Agent model alias ({}) with an optional /effort ({})",
                    MODEL_ALIASES.join(", "),
                    EFFORTS.join(", ")
                )));
            }
            models
                .entry(model.to_owned())
                .or_default()
                .push(effort.map(str::to_owned));
        }
        Self::checked(models, "the delegation hook needs at least one --candidate")
    }

    pub fn root(candidates: impl Iterator<Item = (String, Option<String>)>) -> io::Result<Self> {
        let mut models = BTreeMap::<String, Vec<Option<String>>>::new();
        for (model, effort) in candidates {
            if !valid_id(&model)
                || effort
                    .as_deref()
                    .is_some_and(|level| !EFFORTS.contains(&level))
            {
                return Err(invalid(format!(
                    "invalid Claude Code request candidate {model:?}"
                )));
            }
            models.entry(model).or_default().push(effort);
        }
        Self::checked(models, "list at least one model in the profile's models")
    }

    fn checked(mut models: BTreeMap<String, Vec<Option<String>>>, empty: &str) -> io::Result<Self> {
        if models.is_empty() {
            return Err(invalid(empty));
        }
        for efforts in models.values_mut() {
            efforts.sort_unstable();
            efforts.dedup();
            if efforts.len() > 1 && efforts[0].is_none() {
                return Err(invalid("choose native or explicit effort per model"));
            }
        }
        Ok(Self {
            models,
            capsules: BTreeMap::new(),
            policy: EffortPolicy::Uniform,
        })
    }

    pub fn with_capsules(mut self, capsules: BTreeMap<String, u32>) -> Self {
        self.capsules = capsules;
        self
    }

    fn full(&self) -> Vec<u32> {
        self.models
            .keys()
            .map(|model| self.capsules.get(model).copied().unwrap_or(1))
            .collect()
    }

    /// The capsules each model has left after `used`, in pool order.
    fn left(&self, used: &[String]) -> Vec<u32> {
        let names: Vec<&str> = self.models.keys().map(String::as_str).collect();
        crate::sample::capsules_left(&names, &self.full(), used)
    }

    pub fn offers(&self, model: &str) -> bool {
        self.models.contains_key(model)
    }

    pub fn authorizes(&self, model: &str, effort: &Option<String>) -> bool {
        self.models
            .get(model)
            .is_some_and(|efforts| efforts.contains(effort))
    }

    pub fn cap(mut self, maximum: &str) -> io::Result<Self> {
        let Some(limit) = EFFORTS.iter().position(|level| *level == maximum) else {
            return Ok(self);
        };
        self.models.retain(|_, levels| {
            levels.retain(|effort| {
                effort
                    .as_deref()
                    .is_none_or(|level| EFFORTS[..=limit].contains(&level))
            });
            !levels.is_empty()
        });
        if self.models.is_empty() {
            return Err(invalid(
                "no Claude Code request candidate fits the native effort limit",
            ));
        }
        Ok(self)
    }

    pub fn with_policy(mut self, policy: EffortPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Select a model uniformly, then an effort within that model. A Galton
    /// board takes the efforts in Claude Code's order, from low to max.
    fn select(&self, seed: u64, used: &[String], prior: Option<(&str, &Option<String>)>) -> Picked {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        // Without capsules or a pool in use, the even draw of earlier
        // versions, seed for seed.
        let model = if used.is_empty() && self.capsules.values().all(|&count| count == 1) {
            rng.random_range(0..self.models.len())
        } else {
            crate::sample::draw_capsule(&mut rng, &self.left(used))
        };
        let (name, efforts) = self.models.iter().nth(model).unwrap();
        let mut efforts = efforts.clone();
        let previous = prior
            .filter(|(model, _)| model == name)
            .map(|(_, effort)| effort);
        let (effort, fall, from) = choose_effort(self.policy, &mut rng, &mut efforts, previous);
        Picked {
            model,
            effort,
            efforts,
            fall,
            from,
        }
    }

    /// Draw an effort for a held model among the efforts it still has here,
    /// with the reel or board that presents it when there was a choice.
    /// `None` when this pool no longer offers the model.
    pub fn draw_effort(
        &self,
        model: &str,
        seed: u64,
        previous: Option<&Option<String>>,
    ) -> Option<(Option<String>, Option<Dimension>)> {
        let mut efforts = self.models.get(model)?.clone();
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        let (effort, fall, from) = choose_effort(self.policy, &mut rng, &mut efforts, previous);
        let dimension = (efforts.len() > 1).then(|| Dimension {
            roll: None,
            name: "effort".into(),
            labels: efforts
                .iter()
                .map(|effort| effort.clone().unwrap_or_else(|| "native".into()))
                .collect(),
            selected: effort,
            weights: None,
            total: None,
            path: crate::journal::path(&fall),
            from,
            capsules: None,
        });
        Some((efforts[effort].clone(), dimension))
    }

    /// Draw a model alias and an optional effort, with the reels that
    /// present the draw.
    pub fn draw(&self, seed: u64) -> (String, Option<String>, Vec<Dimension>) {
        let (model, effort, dimensions, _) = self.deal(seed, None);
        (model, effort, dimensions)
    }

    /// Draw like `draw`, taking the model from a finite pool after the
    /// models already `used` when there is one. Also returns the models
    /// used once this draw is in effect.
    pub fn deal(
        &self,
        seed: u64,
        used: Option<&[String]>,
    ) -> (String, Option<String>, Vec<Dimension>, Option<Vec<String>>) {
        self.deal_after(seed, used, None)
    }

    /// Draw like `deal`; a walk steps from `prior`'s effort when the same
    /// model is drawn again.
    pub fn deal_after(
        &self,
        seed: u64,
        used: Option<&[String]>,
        prior: Option<(&str, &Option<String>)>,
    ) -> (String, Option<String>, Vec<Dimension>, Option<Vec<String>>) {
        let left = self.left(used.unwrap_or_default());
        let picked = self.select(seed, used.unwrap_or_default(), prior);
        let model = self.models.keys().nth(picked.model).unwrap();
        let mut dimensions = self.dimensions(&picked);
        let full = self.full();
        if let Some(pool) = crate::integrate::model_dimension(
            self.models.keys().cloned().collect(),
            full.clone(),
            left.clone(),
            picked.model,
            used.is_some(),
        ) {
            match dimensions.iter_mut().find(|item| item.name == "model") {
                Some(slot) => *slot = pool,
                None => dimensions.insert(0, pool),
            }
        }
        let after = used.map(|_| {
            let names: Vec<&str> = self.models.keys().map(String::as_str).collect();
            crate::sample::capsules_used(&names, &full, &left, picked.model)
        });
        (
            model.clone(),
            picked.efforts[picked.effort].clone(),
            dimensions,
            after,
        )
    }

    /// The reels that present a delegation draw.
    fn dimensions(&self, picked: &Picked) -> Vec<Dimension> {
        let (model, effort) = (picked.model, picked.effort);
        let mut dimensions = Vec::new();
        if self.models.len() > 1 {
            dimensions.push(Dimension {
                roll: None,
                name: "model".into(),
                labels: self.models.keys().cloned().collect(),
                selected: model,
                weights: None,
                total: None,
                path: None,
                from: None,
                capsules: None,
            });
        }
        let efforts = &picked.efforts;
        if efforts.len() > 1 {
            dimensions.push(Dimension {
                roll: None,
                name: "effort".into(),
                labels: efforts
                    .iter()
                    .map(|effort| effort.clone().unwrap_or_else(|| "native".into()))
                    .collect(),
                selected: effort,
                weights: None,
                total: None,
                path: crate::journal::path(&picked.fall),
                from: picked.from,
                capsules: None,
            });
        }
        dimensions
    }
}

#[derive(Deserialize)]
struct Event {
    hook_event_name: String,
    tool_name: String,
    session_id: String,
    tool_use_id: String,
    agent_id: Option<String>,
    tool_input: Map<String, Value>,
}

impl Event {
    fn eligible(&self) -> bool {
        self.hook_event_name == "PreToolUse"
            && self.tool_name == "Agent"
            && !self.session_id.is_empty()
            && !self.tool_use_id.is_empty()
            && self.tool_input.get("subagent_type").and_then(Value::as_str).is_some_and(|role| !role.is_empty())
            && self.tool_input.get("prompt").and_then(Value::as_str).is_some_and(|prompt| !prompt.is_empty())
            // A role and prompt describe a new named subagent. Leave unfamiliar
            // shapes, resumes, forks, and team launches to the host.
            && self.tool_input.keys().all(|key| matches!(
                key.as_str(),
                "description" | "prompt" | "subagent_type" | "name" | "run_in_background"
                    | "isolation" | "model" | "effort"
            ))
    }
}

/// Whether a hook event launches a new subagent RDD would draw for.
pub fn spawns_subagent(event: &[u8]) -> bool {
    serde_json::from_slice::<Event>(event).is_ok_and(|event| event.eligible())
}

pub fn run(pool: io::Result<Pool>) -> i32 {
    run_with(pool, io::stdin().lock())
}

pub fn run_with(pool: io::Result<Pool>, input: impl Read) -> i32 {
    super::respond(
        pool.and_then(|pool| {
            // Invocation-scoped inheritance and native force settings have precedence.
            if env::var("CLAUDE_CODE_SUBAGENT_MODEL_FORCE").is_ok_and(|value| {
                matches!(
                    value.to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            }) {
                return Ok(None);
            }
            receive(input, &pool)
        })
        .map(|decision| {
            decision.map(|(response, record)| {
                crate::journal::append(&record);
                response
            })
        }),
    )
}

fn receive(input: impl Read, pool: &Pool) -> io::Result<Option<(Value, Record)>> {
    let Some(mut event) = super::read_event::<Event>(input)? else {
        return Ok(None);
    };
    if super::session_paused(&event.session_id) || !event.eligible() {
        return Ok(None);
    }
    let seed = entropy::seed(
        b"claude-delegation-v1",
        &[
            event.session_id.as_bytes(),
            event.agent_id.as_deref().unwrap_or_default().as_bytes(),
            event.tool_use_id.as_bytes(),
        ],
    );
    let (model, effort, dimensions) = pool.draw(seed);
    let effort = effort.as_deref();
    event
        .tool_input
        .insert("model".into(), model.as_str().into());
    if let Some(effort) = effort {
        event.tool_input.insert("effort".into(), effort.into());
    }
    let mut record = Record::new(
        "claude",
        Moment::Delegation,
        State::Requested,
        Instrument::Reels,
    );
    record.session = Some(event.session_id.clone());
    record.parent = Some(
        event
            .agent_id
            .clone()
            .unwrap_or_else(|| event.session_id.clone()),
    );
    record.dimensions = dimensions;
    record.selection.model = Some(model.clone());
    record.selection.effort = Some(effort.unwrap_or("native").to_owned());
    record.seed = Some(seed.to_string());
    // Patch settings only. Claude Code still decides the tool's permissions.
    let response = json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": event.tool_input
        }
    });
    Ok(Some((response, record)))
}
