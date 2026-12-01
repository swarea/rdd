use std::collections::BTreeMap;
use std::env;
use std::io::{self, Read};

use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{agent::invalid, entropy};

pub struct Pool(BTreeMap<String, Vec<Option<String>>>);

impl Pool {
    pub fn new(candidates: Vec<String>) -> io::Result<Self> {
        let mut models = BTreeMap::<String, Vec<Option<String>>>::new();
        for candidate in candidates {
            let (model, effort) = match candidate.split_once('/') {
                Some((model, effort)) => (model, Some(effort)),
                None => (candidate.as_str(), None),
            };
            if !matches!(model, "haiku" | "sonnet" | "opus")
                || effort.is_some_and(|effort| {
                    !matches!(effort, "low" | "medium" | "high" | "xhigh" | "max")
                })
            {
                return Err(invalid(
                    "use --candidate with a Claude Code alias (haiku, sonnet, opus) and optional /EFFORT",
                ));
            }
            models
                .entry(model.to_owned())
                .or_default()
                .push(effort.map(str::to_owned));
        }
        if models.is_empty() {
            return Err(invalid(
                "the delegation hook needs at least one --candidate",
            ));
        }
        for efforts in models.values_mut() {
            efforts.sort_unstable();
            efforts.dedup();
            if efforts.len() > 1 && efforts[0].is_none() {
                return Err(invalid(
                    "choose native or explicit effort per delegation model",
                ));
            }
        }
        Ok(Self(models))
    }

    fn select(&self, seed: u64) -> (&str, Option<&str>) {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        let (model, efforts) = self
            .0
            .iter()
            .nth(rng.random_range(0..self.0.len()))
            .unwrap();
        (
            model,
            efforts[rng.random_range(0..efforts.len())].as_deref(),
        )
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

pub fn run(pool: io::Result<Pool>) -> i32 {
    super::respond(pool.and_then(|pool| {
        // Invocation-scoped inheritance and native force settings have precedence.
        if env::var("CLAUDE_CODE_SUBAGENT_MODEL_FORCE").is_ok_and(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        }) {
            return Ok(None);
        }
        receive(io::stdin().lock(), &pool)
    }))
}

fn receive(input: impl Read, pool: &Pool) -> io::Result<Option<Value>> {
    let Some(mut event) = super::read_event::<Event>(input)? else {
        return Ok(None);
    };
    if !event.eligible() {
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
    let (model, effort) = pool.select(seed);
    event.tool_input.insert("model".into(), model.into());
    if let Some(effort) = effort {
        event.tool_input.insert("effort".into(), effort.into());
    }
    // Patch settings only. Claude Code still decides the tool's permissions.
    Ok(Some(json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": event.tool_input
        }
    })))
}
