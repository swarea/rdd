use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Harness {
    Codex,
    Claude,
    #[serde(rename = "opencode")]
    OpenCode,
}

impl Harness {
    pub fn command(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::OpenCode => "opencode",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::OpenCode => "OpenCode",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Codex, Self::Claude, Self::OpenCode]
            .into_iter()
            .find(|agent| agent.command() == value)
    }
}

#[derive(Debug, Serialize)]
pub struct Catalog {
    pub source: &'static str,
    pub agents: Vec<Agent>,
    /// Strategy cards in presentation order. Fingerprinted separately.
    #[serde(skip)]
    pub strategies: Vec<Strategy>,
    /// How an effort is chosen among a model's candidates.
    #[serde(skip)]
    pub effort_policy: EffortPolicy,
}

/// How an effort is chosen among the candidates a model supports.
///
/// The model's candidates are in its own order, from least to most effort,
/// after every restriction has been applied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EffortPolicy {
    /// Each candidate equally.
    #[default]
    Uniform,
    /// A ball falls through one row of pegs fewer than there are
    /// candidates and lands on candidate k, the number of rightward
    /// bounces, with probability C(n - 1, k) / 2^(n - 1). The middle is
    /// favored and the ends are rare; two candidates stay even.
    Galton,
    /// A random walk: from the effort last drawn for the same model, a fair
    /// coin steps one candidate down or up, and a step past either end stays
    /// put. The transition matrix is symmetric, so in the long run every
    /// candidate is equally likely, as with `Uniform`, but consecutive
    /// requests move at most one level. Without a previous effort for the
    /// model, the walk starts from a uniform draw, its stationary
    /// distribution.
    Walk,
}

impl EffortPolicy {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "uniform" => Some(Self::Uniform),
            "galton" => Some(Self::Galton),
            "walk" => Some(Self::Walk),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Uniform => "uniform",
            Self::Galton => "galton",
            Self::Walk => "walk",
        }
    }

    /// Whether the policy reads meaning into the candidates' order.
    pub fn ordered(self) -> bool {
        self != Self::Uniform
    }

    /// Choose among `count` ordered candidates. A Galton draw also returns
    /// the ball's path, and a walk from `from` the single step it took,
    /// `true` upward; either is what decides the outcome.
    fn choose(
        self,
        rng: &mut ChaCha8Rng,
        count: usize,
        from: Option<usize>,
    ) -> (Option<usize>, Vec<bool>) {
        match (self, count, from) {
            (Self::Galton, 2.., _) => {
                let path: Vec<bool> = (1..count).map(|_| rng.random::<bool>()).collect();
                (Some(crate::galton::bin(&path)), path)
            }
            (Self::Walk, 2.., Some(from)) if from < count => {
                let up = rng.random::<bool>();
                (Some(step(from, up, count)), vec![up])
            }
            _ => (pick(rng, count), Vec::new()),
        }
    }
}

/// Where a walk step from `from` among `count` candidates lands: one up or
/// down, or `from` itself when that would leave the range.
pub fn step(from: usize, up: bool, count: usize) -> usize {
    if up {
        (from + 1).min(count - 1)
    } else {
        from.saturating_sub(1)
    }
}

/// The settings a walk continues from: a model, by its pool key, and the
/// effort last drawn for it.
#[derive(Clone, Copy, Debug)]
pub struct Prior<'a> {
    pub model: &'a str,
    pub effort: &'a str,
}

impl Prior<'_> {
    /// The previous effort's position among `model`'s efforts, when the walk
    /// continues on that model and the effort is still a candidate.
    pub fn position(&self, model: &Model) -> Option<usize> {
        (model.key() == self.model)
            .then(|| model.efforts.iter().position(|e| e.id == self.effort))
            .flatten()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Strategy {
    pub name: String,
    pub guidance: String,
    /// How many capsules of this strategy the pool holds. With a deck they
    /// are dealt without replacement; otherwise they weight each draw.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub capsules: u32,
}

fn one() -> u32 {
    1
}

fn is_one(count: &u32) -> bool {
    *count == 1
}

pub fn builtin_strategies() -> Vec<Strategy> {
    STRATEGIES
        .iter()
        .map(|&(name, guidance)| Strategy {
            name: name.to_owned(),
            guidance: guidance.to_owned(),
            capsules: 1,
        })
        .collect()
}

#[derive(Debug, Serialize)]
pub struct Agent {
    pub harness: Option<Harness>,
    pub source: &'static str,
    pub models: Vec<Model>,
}

#[derive(Debug, Serialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
}

impl Choice {
    pub fn named(value: &str) -> Self {
        Self {
            id: value.to_owned(),
            label: value.to_owned(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Model {
    pub choice: Option<Choice>,
    pub provider: Option<String>,
    pub efforts: Vec<Choice>,
    pub default_effort: Option<String>,
    /// The model's capsules in its agent's pool: its weight in an
    /// independent draw, or its share of a finite pool.
    #[serde(skip_serializing_if = "is_one")]
    pub capsules: u32,
}

impl Model {
    pub fn inherited() -> Self {
        Self {
            choice: None,
            provider: None,
            efforts: Vec::new(),
            default_effort: None,
            capsules: 1,
        }
    }

    /// How a pool names this model: `provider/id`, or the bare ID.
    pub fn key(&self) -> String {
        match (&self.provider, &self.choice) {
            (Some(provider), Some(choice)) => format!("{provider}/{}", choice.id),
            (None, Some(choice)) => choice.id.clone(),
            (_, None) => "inherited".to_owned(),
        }
    }
}

/// The capsules of each outcome still in a finite pool after `used` were
/// drawn. A name no longer in the pool takes nothing, so a changed pool
/// keeps the draws that still apply, and a pool with nothing left is
/// refilled whole.
pub fn capsules_left(names: &[&str], full: &[u32], used: &[String]) -> Vec<u32> {
    let left: Vec<u32> = names
        .iter()
        .zip(full)
        .map(|(name, &count)| {
            let taken = used.iter().filter(|other| other == name).count();
            count.saturating_sub(u32::try_from(taken).unwrap_or(u32::MAX))
        })
        .collect();
    if left.iter().all(|&count| count == 0) {
        full.to_vec()
    } else {
        left
    }
}

/// One capsule among those `left`: outcome i with probability left[i] / sum.
pub fn draw_capsule(rng: &mut ChaCha8Rng, left: &[u32]) -> usize {
    capsule_at(rng.random_range(0..left.iter().sum::<u32>()), left)
}

/// The outcome holding ticket `ticket` when the capsules left are laid out
/// in order: each outcome owns exactly as many tickets as it has capsules.
fn capsule_at(mut ticket: u32, left: &[u32]) -> usize {
    for (index, &count) in left.iter().enumerate() {
        if ticket < count {
            return index;
        }
        ticket -= count;
    }
    unreachable!("the ticket falls within the capsules left")
}

/// The capsules used once outcome `drawn` is taken from `left`: one name per
/// capsule out of the pool, in pool order, and none once the pool is empty
/// and refills. Its length never exceeds the pool's size.
pub fn capsules_used(names: &[&str], full: &[u32], left: &[u32], drawn: usize) -> Vec<String> {
    let mut after = left.to_vec();
    after[drawn] -= 1;
    if after.iter().all(|&count| count == 0) {
        return Vec::new();
    }
    names
        .iter()
        .zip(full.iter().zip(&after))
        .flat_map(|(name, (&count, &rest))| {
            std::iter::repeat_n((*name).to_owned(), (count - rest) as usize)
        })
        .collect()
}

const STRATEGIES: [(&str, &str); 6] = [
    (
        "Direct",
        "Use the most straightforward implementation path.",
    ),
    (
        "Explore",
        "Trace the surrounding code and conventions before choosing an approach.",
    ),
    (
        "Minimal",
        "Make the smallest change that satisfies the task.",
    ),
    (
        "Rethink",
        "Compare two approaches before committing to one.",
    ),
    ("Creative", "Try an unconventional approach and verify it."),
    (
        "Careful",
        "Check edge cases and failure paths before finishing.",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Dimension {
    Agent,
    Model,
    Effort,
    Strategy,
}

impl Dimension {
    pub fn title(self) -> &'static str {
        match self {
            Self::Agent => "AGENT",
            Self::Model => "MODEL",
            Self::Effort => "EFFORT",
            Self::Strategy => "STRATEGY",
        }
    }

    pub fn key(self) -> u8 {
        self as u8
    }

    pub fn depends_on(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Model, Self::Agent) | (Self::Effort, Self::Agent | Self::Model)
        )
    }
}

pub struct Selection<'a> {
    pub dimension: Dimension,
    pub labels: Vec<&'a str>,
    pub selected: usize,
    /// The Galton path that selected this candidate, if any.
    pub fall: Vec<bool>,
    /// For a walk step: the candidate it started from.
    pub from: Option<usize>,
}

#[derive(Clone)]
pub struct Draw<'a> {
    catalog: &'a Catalog,
    seed: u64,
    agent: usize,
    model: usize,
    effort: Option<usize>,
    /// The ball's path when a Galton board chose the effort, or the step a
    /// walk took.
    fall: Vec<bool>,
    /// The effort a walk stepped from.
    from: Option<usize>,
    /// The effort a redraw excluded when it was the only dimension free to
    /// change, so the chance of this effort is conditional on avoiding it.
    excluded: Option<usize>,
    strategy: usize,
    rerolls: Vec<Vec<Dimension>>,
}

impl Catalog {
    pub fn demo() -> Self {
        let models = [
            ("Lark", &["Low", "Medium"][..]),
            ("Kestrel", &["Low", "Medium", "High"][..]),
            ("Merlin", &["Medium", "High", "Extra high"][..]),
            ("Osprey", &["Low", "Medium", "High"][..]),
        ]
        .into_iter()
        .map(|(name, efforts)| Model {
            choice: Some(Choice::named(name)),
            provider: None,
            efforts: efforts.iter().map(|name| Choice::named(name)).collect(),
            default_effort: None,
            capsules: 1,
        })
        .collect();
        Self {
            source: "demo",
            agents: vec![Agent {
                harness: None,
                source: "demo",
                models,
            }],
            strategies: builtin_strategies(),
            effort_policy: EffortPolicy::Uniform,
        }
    }

    pub fn sample(&self, seed: u64) -> Option<Draw<'_>> {
        self.deal(seed, &[])
    }

    /// Sample like `sample`, drawing the strategy without replacement from
    /// the cards not yet `dealt`. An exhausted deck is reshuffled whole.
    /// With nothing dealt, the draw equals `sample` for the same seed.
    pub fn deal(&self, seed: u64, dealt: &[String]) -> Option<Draw<'_>> {
        self.deal_models(seed, dealt, &[])
    }

    /// Sample like `deal`, taking the model from its agent's finite pool
    /// after the models already `used`. Without capsules or used models,
    /// the draw equals `deal` for the same seed. The agent is chosen first
    /// and evenly, whatever its models' capsules.
    pub fn deal_models(&self, seed: u64, dealt: &[String], used: &[String]) -> Option<Draw<'_>> {
        self.deal_after(seed, dealt, used, None)
    }

    /// Sample like `deal_models`. A walk steps from `prior` when the drawn
    /// model is the one it names; otherwise the draw equals `deal_models`.
    pub fn deal_after(
        &self,
        seed: u64,
        dealt: &[String],
        used: &[String],
        prior: Option<Prior<'_>>,
    ) -> Option<Draw<'_>> {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        let agent = pick(&mut rng, self.agents.len())?;
        let models = &self.agents[agent].models;
        let model = if used.is_empty() && models.iter().all(|model| model.capsules == 1) {
            pick(&mut rng, models.len())?
        } else if models.is_empty() {
            return None;
        } else {
            draw_capsule(&mut rng, &self.models_left(agent, used))
        };
        let from = prior.and_then(|prior| prior.position(&models[model]));
        let (effort, fall) = self
            .effort_policy
            .choose(&mut rng, models[model].efforts.len(), from);
        let from = from.filter(|_| !fall.is_empty() && self.effort_policy == EffortPolicy::Walk);
        let strategy = self.pick_strategy(&mut rng, dealt);
        Some(Draw {
            catalog: self,
            seed,
            agent,
            model,
            effort,
            fall,
            from,
            excluded: None,
            strategy,
            rerolls: Vec::new(),
        })
    }

    /// Draw an effort for `model` alone, by this catalog's effort policy. A
    /// walk steps from the effort at `from`.
    pub fn draw_effort(
        &self,
        model: &Model,
        seed: u64,
        from: Option<usize>,
    ) -> (Option<usize>, Vec<bool>) {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        self.effort_policy
            .choose(&mut rng, model.efforts.len(), from)
    }

    /// The capsules of each of an agent's models left after `used`; without
    /// used models, the models' weights.
    pub fn models_left(&self, agent: usize, used: &[String]) -> Vec<u32> {
        let models = &self.agents[agent].models;
        let keys: Vec<String> = models.iter().map(Model::key).collect();
        let names: Vec<&str> = keys.iter().map(String::as_str).collect();
        let full: Vec<u32> = models.iter().map(|model| model.capsules).collect();
        capsules_left(&names, &full, used)
    }

    /// Whether some strategy holds more than one capsule.
    pub fn pooled(&self) -> bool {
        self.strategies
            .iter()
            .any(|strategy| strategy.capsules != 1)
    }

    /// The capsules of each strategy left after `dealt`, in strategy order.
    /// An empty pool is refilled whole. Without a deck nothing is dealt, so
    /// these are the strategies' weights.
    pub fn capsules_left(&self, dealt: &[String]) -> Vec<u32> {
        let names: Vec<&str> = self
            .strategies
            .iter()
            .map(|card| card.name.as_str())
            .collect();
        let full: Vec<u32> = self.strategies.iter().map(|card| card.capsules).collect();
        capsules_left(&names, &full, dealt)
    }

    /// Draw a strategy: one capsule among those left.
    fn pick_strategy(&self, rng: &mut ChaCha8Rng, dealt: &[String]) -> usize {
        if !self.pooled() {
            // One capsule each: a uniform card among those not yet dealt,
            // which keeps the seeded outcomes of plain decks.
            let remaining = self.remaining(dealt);
            return remaining[rng.random_range(0..remaining.len())];
        }
        draw_capsule(rng, &self.capsules_left(dealt))
    }

    /// Indices of the strategy cards still in the deck.
    pub fn remaining(&self, dealt: &[String]) -> Vec<usize> {
        let remaining = (0..self.strategies.len())
            .filter(|&index| !dealt.contains(&self.strategies[index].name))
            .collect::<Vec<_>>();
        if remaining.is_empty() {
            (0..self.strategies.len()).collect()
        } else {
            remaining
        }
    }

    pub fn fingerprint(&self) -> String {
        let serialized = serde_json::to_vec(self).expect("catalog contains only serializable data");
        // Include the sampling semantics so a future algorithm can change its domain.
        let mut digest = Sha256::new();
        digest.update(b"rdd/uniform-hierarchy/v2\0");
        // Uniform catalogs keep their earlier fingerprints.
        match self.effort_policy {
            EffortPolicy::Uniform => {}
            EffortPolicy::Galton => digest.update(b"effort:galton/v1\0"),
            EffortPolicy::Walk => digest.update(b"effort:walk/v1\0"),
        }
        digest.update(serialized);
        // Built-in cards serialize exactly as the former constant did.
        let strategies = self
            .strategies
            .iter()
            .map(|strategy| (&strategy.name, &strategy.guidance))
            .collect::<Vec<_>>();
        digest.update(serde_json::to_vec(&strategies).expect("strategies are serializable"));
        // Capsule counts change the distribution; single capsules add nothing.
        if self.pooled() {
            let counts: Vec<u32> = self.strategies.iter().map(|s| s.capsules).collect();
            digest.update(b"capsules/v1\0");
            digest.update(serde_json::to_vec(&counts).expect("counts are serializable"));
        }
        format!("sha256:{:x}", digest.finalize())
    }
}

fn pick(rng: &mut ChaCha8Rng, count: usize) -> Option<usize> {
    match count {
        0 => None,
        1 => Some(0),
        count => Some(rng.random_range(0..count)),
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ResultRecord<'a> {
    pub catalog: &'static str,
    pub seed: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<Harness>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<&'a str>,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<&'a str>,
    pub strategy: &'a str,
    pub guidance: &'a str,
    /// How the effort was chosen, when not uniformly.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort_policy: Option<EffortPolicy>,
    /// The ball's path when a Galton board chose the effort.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort_path: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rerolls: Vec<Vec<Dimension>>,
    pub applied: bool,
}

impl<'a> Draw<'a> {
    fn agent(&self) -> &'a Agent {
        &self.catalog.agents[self.agent]
    }

    pub fn harness(&self) -> Option<Harness> {
        self.agent().harness
    }

    /// The drawn model's position among its agent's models.
    pub fn model_index(&self) -> usize {
        self.model
    }

    fn model(&self) -> &'a Model {
        &self.agent().models[self.model]
    }

    pub fn model_id(&self) -> Option<&'a str> {
        self.model().choice.as_ref().map(|model| model.id.as_str())
    }

    /// How a redraw conditions the effort's chance: `None` for a first draw,
    /// `Some(Some(index))` when only that effort was excluded, and
    /// `Some(None)` when the excluded proposal also involved other dimensions.
    pub fn effort_condition(&self) -> Option<Option<usize>> {
        (!self.rerolls.is_empty()).then_some(self.excluded)
    }

    /// The ball's path when a Galton board chose the effort.
    #[cfg(test)]
    pub fn fall(&self) -> &[bool] {
        &self.fall
    }

    pub fn effort_id(&self) -> Option<&'a str> {
        self.effort
            .map(|effort| self.model().efforts[effort].id.as_str())
    }

    pub fn strategy(&self) -> (&'a str, &'a str) {
        let strategy = &self.catalog.strategies[self.strategy];
        (&strategy.name, &strategy.guidance)
    }

    pub fn record(&self) -> ResultRecord<'a> {
        let harness = self.harness();
        let (strategy, guidance) = self.strategy();
        ResultRecord {
            catalog: self.catalog.source,
            seed: self.seed.to_string(),
            fingerprint: Some(self.catalog.fingerprint()),
            agent: harness,
            source: harness.map(|_| self.agent().source),
            provider: self.model().provider.as_deref(),
            model: self.model_id(),
            effort: self.effort_id(),
            default_effort: self.model().default_effort.as_deref(),
            strategy,
            guidance,
            effort_policy: (self.catalog.effort_policy != EffortPolicy::Uniform)
                .then_some(self.catalog.effort_policy),
            effort_path: crate::journal::path(&self.fall),
            rerolls: self.rerolls.clone(),
            applied: false,
        }
    }

    pub fn redraw(&self, retained: &[Dimension]) -> Option<Self> {
        let hold = |dimension| {
            retained
                .iter()
                .any(|&keep| keep == dimension || keep.depends_on(dimension))
        };
        let keep_agent = hold(Dimension::Agent);
        let keep_model = hold(Dimension::Model);
        let keep_effort = hold(Dimension::Effort);
        let keep_strategy = hold(Dimension::Strategy);

        // A dimension offers an alternative only with a second choice; a
        // single strategy, like a single model, cannot be redrawn.
        let alternative_exists = !keep_strategy && self.catalog.strategies.len() > 1
            || !keep_agent && self.catalog.agents.len() > 1
            || !keep_model && self.agent().models.len() > 1
            || !keep_effort && self.model().efforts.len() > 1;
        if !alternative_exists {
            return None;
        }

        let attempt = (self.rerolls.len() as u64 + 1).to_le_bytes();
        let seed = crate::entropy::seed(b"redraw-v1", &[&self.seed.to_le_bytes(), &attempt]);
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        loop {
            let agent = if keep_agent {
                self.agent
            } else {
                pick(&mut rng, self.catalog.agents.len())?
            };
            let models = &self.catalog.agents[agent].models;
            let model = if keep_model {
                self.model
            } else {
                pick(&mut rng, models.len())?
            };
            // A walk steps again from where it started, on the same model.
            let from = self
                .from
                .filter(|_| agent == self.agent && model == self.model);
            let (effort, fall, from) = if keep_effort {
                (self.effort, self.fall.clone(), self.from)
            } else {
                let (effort, fall) =
                    self.catalog
                        .effort_policy
                        .choose(&mut rng, models[model].efforts.len(), from);
                (effort, fall, from)
            };
            let strategy = if keep_strategy {
                self.strategy
            } else {
                self.catalog.pick_strategy(&mut rng, &[])
            };
            // Condition on a different proposal. Whenever an alternative exists,
            // a uniform branch with at least two choices bounds repeat odds by 1/2.
            if (agent, model, effort, strategy)
                != (self.agent, self.model, self.effort, self.strategy)
            {
                let mut rerolls = self.rerolls.clone();
                rerolls.push(retained.to_vec());
                return Some(Self {
                    agent,
                    model,
                    effort,
                    fall,
                    from,
                    // With everything else held, the redraw avoided only the
                    // previous effort.
                    excluded: (keep_agent && keep_model && keep_strategy && !keep_effort)
                        .then_some(self.effort)
                        .flatten(),
                    strategy,
                    rerolls,
                    ..self.clone()
                });
            }
        }
    }

    pub fn selections(&self) -> Vec<Selection<'a>> {
        let mut dimensions = Vec::new();
        if self.catalog.agents.len() > 1 {
            dimensions.push(Selection {
                dimension: Dimension::Agent,
                labels: self
                    .catalog
                    .agents
                    .iter()
                    .map(|agent| agent.harness.unwrap().label())
                    .collect(),
                selected: self.agent,
                fall: Vec::new(),
                from: None,
            });
        }
        if self.agent().models.len() > 1 {
            dimensions.push(Selection {
                dimension: Dimension::Model,
                labels: self
                    .agent()
                    .models
                    .iter()
                    .map(|model| {
                        model
                            .choice
                            .as_ref()
                            .map_or("Inherited", |choice| choice.label.as_str())
                    })
                    .collect(),
                selected: self.model,
                fall: Vec::new(),
                from: None,
            });
        }
        if let Some(effort) = self.effort
            && self.model().efforts.len() > 1
        {
            dimensions.push(Selection {
                dimension: Dimension::Effort,
                labels: self
                    .model()
                    .efforts
                    .iter()
                    .map(|choice| choice.label.as_str())
                    .collect(),
                selected: effort,
                fall: self.fall.clone(),
                from: self.from,
            });
        }
        dimensions.push(Selection {
            dimension: Dimension::Strategy,
            labels: self
                .catalog
                .strategies
                .iter()
                .map(|strategy| strategy.name.as_str())
                .collect(),
            selected: self.strategy,
            fall: Vec::new(),
            from: None,
        });
        dimensions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ladder(efforts: usize) -> Catalog {
        let mut catalog = Catalog::demo();
        catalog.agents[0].models = vec![Model {
            choice: Some(Choice::named("m")),
            provider: None,
            efforts: (0..efforts)
                .map(|index| Choice::named(&format!("e{index}")))
                .collect(),
            default_effort: None,
            capsules: 1,
        }];
        catalog.effort_policy = EffortPolicy::Galton;
        catalog
    }

    #[test]
    fn galton_efforts_follow_the_ball_and_the_binomial_distribution() {
        for efforts in 1..=6 {
            let catalog = ladder(efforts);
            let mut counts = vec![0u32; efforts];
            let draws = 64_000;
            for seed in 0..draws {
                let draw = catalog.sample(seed).unwrap();
                let effort = draw.effort.unwrap();
                // The path decides the effort; one candidate needs no board.
                assert_eq!(draw.fall().len(), efforts.saturating_sub(1));
                if efforts > 1 {
                    assert_eq!(effort, crate::galton::bin(draw.fall()));
                }
                counts[effort] += 1;
            }
            let board = crate::galton::Board {
                rows: efforts as u8 - 1,
            };
            for (k, &count) in counts.iter().enumerate() {
                let (ways, total) = if efforts == 1 {
                    (1, 1)
                } else {
                    board.counts(k)
                };
                let expected = f64::from(draws as u32) * ways as f64 / total as f64;
                // Within five standard deviations of the binomial count.
                let p = ways as f64 / total as f64;
                let spread = 5.0 * (f64::from(draws as u32) * p * (1.0 - p)).sqrt() + 1.0;
                assert!(
                    (f64::from(count) - expected).abs() <= spread,
                    "{efforts} candidates, bin {k}: {count} vs {expected}"
                );
            }
        }
    }

    #[test]
    fn walk_transitions_are_exact_and_leave_the_uniform_distribution_stationary() {
        for count in 2..=7 {
            // Each step is one fair coin, so a transition's chance is the
            // number of coin faces leading to it, out of two.
            let mut matrix = vec![vec![0u32; count]; count];
            for (from, row) in matrix.iter_mut().enumerate() {
                for up in [false, true] {
                    let to = step(from, up, count);
                    assert!(to.abs_diff(from) <= 1);
                    row[to] += 1;
                }
            }
            for row in 0..count {
                // A row sums to the two faces; a column does too, so the matrix
                // is doubly stochastic and the uniform distribution stationary.
                assert_eq!(matrix[row].iter().sum::<u32>(), 2);
                assert_eq!((0..count).map(|from| matrix[from][row]).sum::<u32>(), 2);
                // Only the ends can stay, with chance 1/2.
                let stays = matrix[row][row];
                assert_eq!(stays, u32::from(row == 0 || row == count - 1));
            }
            // An effort repeats with chance 1/n under the stationary
            // distribution, as with independent uniform draws.
            let repeats: u32 = (0..count).map(|state| matrix[state][state]).sum();
            assert_eq!(
                f64::from(repeats) / (2.0 * count as f64),
                1.0 / count as f64
            );
        }
    }

    #[test]
    fn a_walk_steps_from_the_previous_effort_of_the_same_model_only() {
        let mut catalog = ladder(4);
        catalog.effort_policy = EffortPolicy::Walk;
        let model = &catalog.agents[0].models[0];
        for from in 0..4 {
            let mut landed = [0u32; 4];
            for seed in 0..400 {
                let (effort, path) = catalog.draw_effort(model, seed, Some(from));
                let effort = effort.unwrap();
                assert_eq!(path.len(), 1);
                assert_eq!(effort, step(from, path[0], 4));
                landed[effort] += 1;
            }
            // Both directions occur, and nothing further than one level.
            for (to, &count) in landed.iter().enumerate() {
                let reachable = to == step(from, false, 4) || to == step(from, true, 4);
                assert_eq!(count > 0, reachable, "from {from} to {to}: {landed:?}");
            }
        }
        let prior = Prior {
            model: "m",
            effort: "e2",
        };
        for seed in 0..200 {
            let draw = catalog.deal_after(seed, &[], &[], Some(prior)).unwrap();
            assert_eq!(draw.from, Some(2));
            assert_eq!(draw.effort, Some(step(2, draw.fall[0], 4)));
            let dimension = crate::journal::dimensions(&draw)
                .into_iter()
                .find(|dimension| dimension.name == "effort")
                .unwrap();
            assert_eq!(dimension.walk(), Some((2, draw.fall[0])));
            // A walk step is never mistaken for a one-row board.
            assert!(dimension.fall().is_none());
        }
        // Another model, or an effort no longer offered, starts the walk
        // from its stationary distribution: the uniform draw, seed for seed.
        let mut uniform = ladder(4);
        uniform.effort_policy = EffortPolicy::Uniform;
        for prior in [
            Prior {
                model: "other",
                effort: "e2",
            },
            Prior {
                model: "m",
                effort: "gone",
            },
        ] {
            for seed in 0..200 {
                let walk = catalog.deal_after(seed, &[], &[], Some(prior)).unwrap();
                let even = uniform.sample(seed).unwrap();
                assert_eq!((walk.effort, walk.from), (even.effort, None));
                assert!(walk.fall.is_empty());
            }
        }
        assert_ne!(catalog.fingerprint(), uniform.fingerprint());
        assert_ne!(catalog.fingerprint(), ladder(4).fingerprint());
    }

    #[test]
    fn a_walk_redraw_steps_again_from_where_it_started() {
        let mut catalog = ladder(5);
        catalog.effort_policy = EffortPolicy::Walk;
        let prior = Prior {
            model: "m",
            effort: "e2",
        };
        for seed in 0..200 {
            let draw = catalog.deal_after(seed, &[], &[], Some(prior)).unwrap();
            let redraw = draw
                .redraw(&[Dimension::Model, Dimension::Strategy])
                .unwrap();
            // From the middle, the only other proposal is the other neighbor.
            assert_eq!(redraw.from, Some(2));
            assert_eq!(redraw.effort.unwrap().abs_diff(2), 1);
            assert_ne!(redraw.effort, draw.effort);
        }
    }

    #[test]
    fn a_galton_redraw_conditions_only_on_the_excluded_effort() {
        let catalog = ladder(3);
        let others = [Dimension::Agent, Dimension::Model, Dimension::Strategy];
        let mut ends = [0u32; 3];
        let mut redraws = 0;
        for seed in 0..20_000 {
            let draw = catalog.sample(seed).unwrap();
            assert_eq!(draw.effort_condition(), None);
            if draw.effort != Some(1) {
                continue;
            }
            let redraw = draw.redraw(&others).unwrap();
            assert_eq!(redraw.effort_condition(), Some(Some(1)));
            assert_eq!(redraw.effort.unwrap(), crate::galton::bin(redraw.fall()));
            ends[redraw.effort.unwrap()] += 1;
            redraws += 1;
        }
        // 1/4 and 1/4 out of the 1/2 left once the middle is excluded.
        assert_eq!(ends[1], 0);
        let half = f64::from(redraws) / 2.0;
        assert!(
            (f64::from(ends[0]) - half).abs() < 5.0 * half.sqrt(),
            "{ends:?}"
        );
        // When the strategy may change too, only the base chance is known.
        let draw = catalog.sample(1).unwrap();
        let free = draw.redraw(&[Dimension::Model]).unwrap();
        assert_eq!(free.effort_condition(), Some(None));
    }

    #[test]
    fn long_effort_ladders_record_paths_the_observer_accepts() {
        let catalog = ladder(20);
        let draw = catalog.sample(7).unwrap();
        let dimension = crate::journal::dimensions(&draw)
            .into_iter()
            .find(|dimension| dimension.name == "effort")
            .unwrap();
        assert_eq!(dimension.path.as_ref().unwrap().len(), 19);
        assert_eq!(dimension.fall().unwrap(), draw.fall());
    }

    #[test]
    fn the_effort_policy_never_changes_agent_or_model_selection() {
        let uniform = Catalog::demo();
        let mut galton = Catalog::demo();
        galton.effort_policy = EffortPolicy::Galton;
        assert_ne!(uniform.fingerprint(), galton.fingerprint());
        for seed in 0..2_000 {
            let (a, b) = (uniform.sample(seed).unwrap(), galton.sample(seed).unwrap());
            assert_eq!((a.agent, a.model), (b.agent, b.model));
            assert!(a.fall().is_empty());
            let redraw = b.redraw(&[Dimension::Model]).unwrap();
            assert_eq!(redraw.model, b.model);
            if let Some(effort) = redraw.effort
                && redraw.model().efforts.len() > 1
            {
                assert_eq!(effort, crate::galton::bin(redraw.fall()));
            }
        }
    }

    fn pool() -> Catalog {
        let mut catalog = Catalog::demo();
        catalog.strategies = [("A", 3), ("B", 2), ("C", 1)]
            .map(|(name, capsules)| Strategy {
                name: name.into(),
                guidance: format!("Card {name}."),
                capsules,
            })
            .into();
        catalog
    }

    #[test]
    fn each_capsule_owns_exactly_one_ticket() {
        // Exhaustive over every ticket: outcome i owns left[i] tickets, so a
        // uniform ticket gives it probability left[i] / sum exactly.
        for left in [vec![3, 2, 1], vec![0, 2, 0, 1], vec![1], vec![5, 0, 7]] {
            let total: u32 = left.iter().sum();
            let mut owned = vec![0; left.len()];
            for ticket in 0..total {
                owned[capsule_at(ticket, &left)] += 1;
            }
            assert_eq!(owned, left);
        }
    }

    fn pooled_models(capsules: &[u32]) -> Catalog {
        let mut catalog = Catalog::demo();
        catalog.agents[0].models.truncate(capsules.len());
        for (model, &count) in catalog.agents[0].models.iter_mut().zip(capsules) {
            model.capsules = count;
        }
        catalog
    }

    #[test]
    fn a_finite_model_pool_deals_its_exact_composition_each_cycle() {
        let catalog = pooled_models(&[3, 2, 1]);
        let names: Vec<String> = catalog.agents[0].models.iter().map(Model::key).collect();
        let keys: Vec<&str> = names.iter().map(String::as_str).collect();
        let full = [3, 2, 1];
        for start in 0..200u64 {
            let mut used = Vec::new();
            let mut counts = [0u32; 3];
            for step in 0..6 {
                let left = catalog.models_left(0, &used);
                let draw = catalog.deal_models(start * 31 + step, &[], &used).unwrap();
                assert!(
                    left[draw.model] > 0,
                    "a model with no capsule left was drawn"
                );
                counts[draw.model] += 1;
                used = capsules_used(&keys, &full, &left, draw.model);
                assert!(used.len() <= 6);
            }
            // Six draws empty the pool exactly once, and it refills.
            assert_eq!(counts, full);
            assert!(used.is_empty());
        }
    }

    #[test]
    fn independent_model_weights_keep_their_ratio_and_plain_catalogs_their_seeds() {
        let weighted = pooled_models(&[3, 2, 1]);
        let mut counts = [0u32; 3];
        for seed in 0..6000 {
            counts[weighted.deal(seed, &[]).unwrap().model] += 1;
        }
        for (count, weight) in counts.iter().zip([3.0, 2.0, 1.0]) {
            let expected = 6000.0 * weight / 6.0;
            assert!(
                (f64::from(*count) - expected).abs()
                    < 5.0 * (expected * (1.0 - weight / 6.0)).sqrt()
            );
        }
        // One capsule each and nothing used: the earlier uniform draw, seed for seed.
        let plain = Catalog::demo();
        for seed in 0..200 {
            let before = plain.sample(seed).unwrap();
            let after = plain.deal_models(seed, &[], &[]).unwrap();
            assert_eq!(
                (before.agent, before.model, before.effort, before.strategy),
                (after.agent, after.model, after.effort, after.strategy)
            );
        }
    }

    #[test]
    fn a_changed_pool_keeps_only_the_draws_that_still_apply() {
        let names = ["A", "B", "C"];
        let used = ["A", "A", "Gone"].map(String::from);
        // A model that left the pool takes nothing; counts never go negative.
        assert_eq!(capsules_left(&names, &[3, 2, 1], &used), [1, 2, 1]);
        assert_eq!(capsules_left(&names, &[1, 2, 1], &used), [0, 2, 1]);
        // The used list is rebuilt from the pool, bounded by its size.
        assert_eq!(capsules_used(&names, &[1, 2, 1], &[0, 2, 1], 1), ["A", "B"]);
        // Taking the last capsule refills.
        assert!(capsules_used(&names, &[1, 1, 1], &[0, 0, 1], 2).is_empty());
    }

    #[test]
    fn capsules_deplete_and_refill_exactly() {
        let catalog = pool();
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        assert_eq!(catalog.capsules_left(&[]), [3, 2, 1]);
        assert_eq!(catalog.capsules_left(&names(&["A", "C"])), [2, 2, 0]);
        // An empty pool refills whole.
        assert_eq!(
            catalog.capsules_left(&names(&["A", "A", "A", "B", "B", "C"])),
            [3, 2, 1]
        );
        assert_ne!(catalog.fingerprint(), Catalog::demo().fingerprint());

        // First draws follow 3:2:1; after one A is dealt, 2:2:1.
        for (dealt, expected) in [(vec![], [3.0, 2.0, 1.0]), (names(&["A"]), [2.0, 2.0, 1.0])] {
            let mut counts = [0u32; 3];
            let draws = 30_000;
            for seed in 0..draws {
                counts[catalog.deal(seed, &dealt).unwrap().strategy] += 1;
            }
            let sum: f64 = expected.iter().sum();
            for (index, &count) in counts.iter().enumerate() {
                let p = expected[index] / sum;
                let mean = draws as f64 * p;
                let spread = 5.0 * (mean * (1.0 - p)).sqrt();
                assert!(
                    (f64::from(count) - mean).abs() < spread,
                    "{dealt:?} {counts:?}"
                );
            }
        }
    }

    #[test]
    fn a_redraw_without_any_alternative_returns_none() {
        // One model, one effort, and one strategy, as with `rdd run
        // --model M --effort E --strategy direct --manual`.
        let mut catalog = ladder(1);
        catalog.effort_policy = EffortPolicy::Uniform;
        catalog.strategies.truncate(1);
        let draw = catalog.sample(3).unwrap();
        assert!(draw.redraw(&[]).is_none());
        // A second strategy is a real alternative again.
        let mut two = ladder(1);
        two.strategies.truncate(2);
        let draw = two.sample(3).unwrap();
        assert_ne!(draw.redraw(&[]).unwrap().strategy, draw.strategy);
    }

    #[test]
    fn seeded_demo_remains_compatible() {
        let catalog = Catalog::demo();
        let record = catalog.sample(42).unwrap().record();
        assert_eq!(
            (record.model, record.effort, record.strategy),
            (Some("Lark"), Some("Medium"), "Direct")
        );
        assert_eq!(record, catalog.sample(42).unwrap().record());
        let mut pairs = std::collections::HashSet::new();
        for seed in 0..4096 {
            let draw = catalog.sample(seed).unwrap();
            assert_eq!(
                draw.selections()[1].labels[draw.selections()[1].selected],
                draw.effort_id().unwrap()
            );
            pairs.insert((draw.model_id(), draw.effort_id()));
        }
        assert_eq!(pairs.len(), 11);
    }

    #[test]
    fn independently_picks_the_agent_before_a_model() {
        let demo = Catalog::demo();
        let mut catalog = Catalog {
            strategies: builtin_strategies(),
            effort_policy: EffortPolicy::Uniform,
            source: "live",
            agents: vec![
                Agent {
                    harness: Some(Harness::Claude),
                    source: "inherited",
                    models: vec![Model::inherited()],
                },
                Agent {
                    harness: Some(Harness::Codex),
                    source: "fixture",
                    models: demo.agents.into_iter().next().unwrap().models,
                },
            ],
        };
        let ids = (0..64)
            .map(|seed| catalog.sample(seed).unwrap().harness())
            .collect::<Vec<_>>();
        let original = catalog.fingerprint();
        catalog.agents[1].models.pop();
        assert_ne!(original, catalog.fingerprint());
        for (seed, id) in ids.into_iter().enumerate() {
            let draw = catalog.sample(seed as u64).unwrap();
            assert_eq!(draw.harness(), id);
            if id == Some(Harness::Claude) {
                assert_eq!(draw.model_id(), None);
                assert_eq!(draw.effort_id(), None);
                assert_eq!(draw.selections().len(), 2);
            }
        }
    }

    #[test]
    fn redraw_preserves_exact_held_dependencies_and_only_advances_on_change() {
        let mut catalog = Catalog::demo();
        catalog.agents[0].harness = Some(Harness::Codex);
        catalog.agents.push(Agent {
            harness: Some(Harness::Claude),
            source: "fixture",
            models: vec![Model::inherited()],
        });
        let draw = (0..100)
            .map(|seed| catalog.sample(seed).unwrap())
            .find(|draw| draw.harness() == Some(Harness::Codex))
            .unwrap();
        assert!(
            draw.redraw(&[Dimension::Effort, Dimension::Strategy])
                .is_none()
        );
        let next = draw.redraw(&[Dimension::Effort]).unwrap();
        assert_eq!(next.harness(), draw.harness());
        assert_eq!(next.model_id(), draw.model_id());
        assert_eq!(next.effort_id(), draw.effort_id());
        assert_ne!(next.strategy(), draw.strategy());
        assert_eq!(
            next.record(),
            draw.redraw(&[Dimension::Effort]).unwrap().record()
        );
        assert_eq!(next.record().rerolls, vec![vec![Dimension::Effort]]);
    }

    /// The documented distribution: an agent is uniform regardless of its
    /// catalog size, then a model within it, then an effort of that model.
    #[test]
    fn hierarchical_draws_match_the_documented_marginals() {
        let mut catalog = Catalog::demo();
        catalog.agents[0].harness = Some(Harness::Codex);
        catalog.agents[0].models.truncate(4);
        for model in &mut catalog.agents[0].models {
            model.efforts.truncate(3);
        }
        catalog.agents.push(Agent {
            harness: Some(Harness::Claude),
            source: "inherited",
            models: vec![Model::inherited()],
        });
        let trials = 20_000;
        let mut claude = 0;
        let mut kestrel_high = 0;
        for seed in 0..trials {
            let draw = catalog.sample(seed).unwrap();
            if draw.harness() == Some(Harness::Claude) {
                claude += 1;
            }
            if (draw.model_id(), draw.effort_id()) == (Some("Kestrel"), Some("High")) {
                kestrel_high += 1;
            }
        }
        // Expected 1/2 and 1/2 · 1/4 · 1/3 = 1/24; bounds are over 5 sigma.
        let share = |count: u64| count as f64 / trials as f64;
        assert!((share(claude) - 0.5).abs() < 0.02, "{}", share(claude));
        assert!(
            (share(kestrel_high) - 1.0 / 24.0).abs() < 0.008,
            "{}",
            share(kestrel_high)
        );
    }

    #[test]
    fn decks_deal_permutations_and_redraws_exclude_the_proposal() {
        let mut catalog = Catalog::demo();
        catalog.strategies.truncate(3);
        let mut first = [0u32; 3];
        for seed in 0..3_000u64 {
            let mut dealt = Vec::new();
            for step in 0..3u64 {
                let draw = catalog.deal(seed * 7 + step, &dealt).unwrap();
                let name = draw.strategy().0.to_owned();
                assert!(!dealt.contains(&name));
                if step == 0 {
                    first[draw.strategy] += 1;
                }
                dealt.push(name);
            }
            let redraw = catalog.sample(seed).unwrap();
            let next = redraw.redraw(&[]).unwrap();
            assert_ne!(
                (next.model, next.effort, next.strategy),
                (redraw.model, redraw.effort, redraw.strategy)
            );
        }
        // Each card opens a pass with probability 1/3 (1000 expected).
        assert!(
            first.iter().all(|&count| (850..1150).contains(&count)),
            "{first:?}"
        );
    }
}
