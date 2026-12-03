//! Authorization and sampling policy for one Codex bridge.

use std::collections::HashSet;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::agent::{LivePolicy, invalid, valid_id};
use crate::sample::EffortPolicy;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    model: String,
    #[serde(default = "one")]
    capsules: u32,
}

fn one() -> u32 {
    1
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum EffortDraws {
    WithModel,
    EveryRequest,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    models: Vec<Model>,
    effort: Option<String>,
    effort_policy: Option<String>,
    effort_draws: Option<EffortDraws>,
    effort_every_requests: Option<u32>,
    draw_every_requests: Option<u32>,
    min_interval_seconds: Option<u32>,
    redraw_chance: Option<u8>,
    #[serde(default)]
    model_deck: bool,
    #[serde(default)]
    once: bool,
}

pub struct Sampling {
    pub models: Vec<String>,
    pub capsules: Vec<u32>,
    pub effort: Option<String>,
    pub policy: LivePolicy,
}

pub fn path(directory: Option<PathBuf>) -> io::Result<PathBuf> {
    let directory = match directory {
        Some(directory) => directory,
        None => crate::configure::user_directory()
            .ok_or_else(|| invalid("cannot find the RDD configuration directory"))?
            .join("codex"),
    };
    if !directory.is_absolute() {
        return Err(invalid("the Codex profile directory must be absolute"));
    }
    Ok(directory.join("rdd.json"))
}

pub fn read(default: &Path, name: &str) -> io::Result<Sampling> {
    let path = if name == "default" {
        default.to_owned()
    } else {
        crate::integrate::named_profile(default, name)?
    };
    let load = || {
        let file = File::open(&path)?;
        let profile: Profile = crate::integrate::decode(file, 64 * 1024, "Codex profile")?;
        profile.sampling()
    };
    load().map_err(|error| invalid(format!("{}: {error}", path.display())))
}

pub fn review(value: &serde_json::Value) -> io::Result<String> {
    let profile: Profile = serde_json::from_value(value.clone())
        .map_err(|error| invalid(format!("invalid Codex profile: {error}")))?;
    let sampling = profile.sampling()?;
    let models = sampling.models.len();
    let method = if sampling.policy.model_deck {
        format!(
            "finite pool of {} capsules",
            sampling.capsules.iter().sum::<u32>()
        )
    } else {
        "independent model draws".to_owned()
    };
    let mut summary = format!(
        "{models} authorized models, {method}, {} reasoning effort",
        sampling
            .effort
            .as_deref()
            .unwrap_or(sampling.policy.effort_policy.name()),
    );
    if let Some(chance) = sampling.policy.redraw_chance {
        summary.push_str(&format!(", {chance}% redraw after the fixed hold"));
    }
    if sampling.policy.once {
        summary.push_str(", one sampled request per bridge");
    }
    Ok(summary)
}

impl Profile {
    fn sampling(self) -> io::Result<Sampling> {
        let effort_policy = match self.effort_policy.as_deref() {
            Some(value) => EffortPolicy::parse(value)
                .ok_or_else(|| invalid("effort_policy takes uniform, galton, or walk"))?,
            None => EffortPolicy::Uniform,
        };
        let effort_every = match (self.effort_every_requests, self.effort_draws) {
            (Some(_), Some(_)) => {
                return Err(invalid("choose effort_every_requests or effort_draws"));
            }
            (interval, None) => interval,
            (None, Some(EffortDraws::EveryRequest)) => Some(1),
            (None, Some(EffortDraws::WithModel)) => None,
        };
        let (models, capsules) = self
            .models
            .into_iter()
            .map(|model| (model.model, model.capsules))
            .unzip();
        let sampling = Sampling {
            models,
            capsules,
            effort: self.effort,
            policy: LivePolicy {
                every: self.draw_every_requests,
                interval: self.min_interval_seconds.unwrap_or(0),
                once: self.once,
                effort_policy,
                effort_every,
                redraw_chance: self.redraw_chance,
                model_deck: self.model_deck,
            },
        };
        validate(
            &sampling.models,
            &sampling.capsules,
            sampling.effort.as_deref(),
            sampling.policy,
        )?;
        Ok(sampling)
    }
}

pub fn validate(
    models: &[String],
    capsules: &[u32],
    effort: Option<&str>,
    policy: LivePolicy,
) -> io::Result<()> {
    if !(1..=32).contains(&models.len()) {
        return Err(invalid("codex-live requires 1 to 32 authorized models"));
    }
    let mut unique = HashSet::new();
    if models
        .iter()
        .any(|model| !valid_id(model) || !unique.insert(model))
    {
        return Err(invalid("use distinct Codex model identifiers"));
    }
    crate::integrate::check_capsules(models.iter().zip(capsules.iter().copied()))?;
    if effort.is_some_and(|value| !valid_id(value)) {
        return Err(invalid("invalid Codex reasoning effort"));
    }
    if policy.model_deck && models.len() < 2 {
        return Err(invalid("a Codex model pool needs at least two models"));
    }
    if policy.every.is_some_and(|n| n > 10_000) || policy.interval > 86_400 {
        return Err(invalid(
            "keep a draw for up to 10000 requests or 86400 seconds",
        ));
    }
    if policy
        .effort_every
        .is_some_and(|n| !(1..=10_000).contains(&n))
    {
        return Err(invalid("effort lifetime takes 1 to 10000 requests"));
    }
    if let Some(chance) = policy.redraw_chance {
        if !(1..=99).contains(&chance) {
            return Err(invalid("redraw chance takes 1 to 99 percent"));
        }
        if policy.every == Some(0) {
            return Err(invalid(
                "redraw chance cannot end a draw held for the whole session",
            ));
        }
    }
    Ok(())
}
