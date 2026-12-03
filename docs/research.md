# Research notes

Roulette-Driven Development explores stochastic decision-making in
agent-assisted software development. Rather than trying to find the best
configuration for each task, it treats the choice of agent, model,
reasoning setting, and approach as something to draw, commit to, and
observe. This page records what the implementation actually does, what
has been learned while building it, and what remains open. It describes
a working tool, not a validated method: RDD has not been evaluated for
its effect on development outcomes.

## Why randomness

Model routers choose a configuration to optimize something: quality,
cost, latency, or a learned preference. RouteLLM learns to route between
a stronger and a weaker model from preference data
([Ong et al., 2024](https://arxiv.org/abs/2406.18665)), and RouterBench
is a benchmark for evaluating such routers
([Hu et al., 2024](https://arxiv.org/abs/2403.12031)). RDD
deliberately does not optimize. It draws from candidates the user
authorizes, so the configuration is a varied input rather than a tuned
output. Several of the questions below are about doing that correctly:
staying inside real capabilities, keeping a decision meaningful while an
agent works, and showing the decision without letting the display take
part in it.

Earlier projects put chance next to coding agents in other ways.
[SlopSlot](https://github.com/gajus/slopslot) spins alongside prompts,
[ttyslot](https://github.com/trashdeveloper/ttyslot) presents a game
cabinet, [agent-dice](https://github.com/pro-vi/agent-dice) rolls on
configured hooks, [Pi model roulette](https://github.com/terkelg/pi-model-roulette)
changes the model before a provider snapshot, and mini-SWE-agent's
[roulette model](https://github.com/SWE-agent/mini-swe-agent/blob/main/src/minisweagent/models/extra/roulette.py)
samples inside its query path. RDD's implementation and media are its
own.

## Sampling semantics

### Configurations

For a startup draw over agents $A$, models $M_a$ of agent $a$, and the
efforts $E_{a,m}$ that model supports, the default policy is hierarchical:

```math
P(a, m, e) = \frac{1}{|A|} \cdot \frac{1}{|M_a|} \cdot \frac{1}{|E_{a,m}|}
```

The strategy $s$ is drawn independently, $P(s) = 1/|S|$. Inside Pi and
OpenCode, A has one element, and the effort is the host's thinking level
or variant.

This is **not** uniform over complete configurations. With Codex
offering 4 models with 3 efforts each and Claude Code inheriting its
settings, each Codex configuration has probability 1/2 · 1/4 · 1/3 =
1/24 and the single Claude Code configuration 1/2, rather than 1/13
each. The hierarchy is intentional: an agent with a larger catalog is
not more likely to be drawn. Effort candidates come from the selected
model, so an incompatible pair is never drawn rather than drawn and
discarded.

### Redraws

A manual redraw keeps the held dimensions and the dimensions they depend
on, samples the rest from the same hierarchy, and rejects a result equal
to the current proposal. With $P_h$ the hierarchy restricted by the holds
and $x_0$ the current proposal:

```math
P(x) = \frac{P_h(x)}{1 - P_h(x_0)} \qquad \text{for } x \neq x_0
```

Only the immediately preceding proposal is excluded, so a sequence of
redraws can return to an earlier one, and the attempts are not
independent draws from $P_h$. A redraw with no alternative does not consume
an attempt.

### Strategy decks

Without a deck, strategies are independent across requests. With
`strategy_deck`, a session deals $n$ cards without replacement and
reshuffles when all have been dealt. Within one pass, the sequence of
cards is a uniformly random permutation, so for $k$ distinct cards

```math
P(s_1, \ldots, s_k) = \frac{(n - k)!}{n!}
```

and no card repeats. Taken from the start of a session without
conditioning on earlier cards, each draw is still uniform, $P(s_t) = 1/n$.
The first card after a reshuffle equals the last card before it with
probability $1/n$. A held draw deals no card, so the deck advances only
with fresh draws.

The marginals match, but the sequences do not. Over $m$ requests with
$n$ independent cards, a card's exposure count is binomial with variance
$m \cdot \tfrac{1}{n}(1 - \tfrac{1}{n})$, the expected number of distinct
cards is $n(1 - (1 - 1/n)^m)$, and every card appears with probability
$n!\,S(m, n)/n^m$, where $S$ is a Stirling number of the second kind. A
deck shows every card once per pass, so over whole passes the exposure
variance is zero and immediate repeats occur only at reshuffles. With
the six built-in cards over twelve requests:

| | Independent | Deck |
| --- | --- | --- |
| Expected distinct cards | 5.33 | 6 |
| All six seen | 0.438 | 1 |
| Expected immediate repeats | 1.83 | 0.17 |
| Variance of one card's count | 1.67 | 0 |

`scripts/strategy-sequences.py` computes these exactly and, given an
`rdd` executable, measures them from the Claude Code sampler as its
module calls it. Over 300 simulated conversations each, the measured
values agreed within sampling error. An outcome study that compares the
two policies therefore compares exposure balance and repetition, not the
chance of any single card, and one that attributes outcomes to
individual cards must account for the unequal exposure that independent
draws produce.

### Model pools

A model with $c_i$ of $N$ capsules is drawn with probability $c_i/N$ at
every new draw when drawn independently by weight. A finite pool
(`model_deck`) takes one capsule per new draw without replacement and
refills when empty, so within a cycle the sequence is a uniformly random
arrangement of the multiset, with probability

```math
P(m_1, \ldots, m_N) = \frac{\prod_i c_i!}{N!}
```

for each complete cycle, and the probability of a partial sequence is
the product of the capsules left for each model at its draw. The first
draw has the same distribution in both. Within a cycle the next model
equals the previous one with probability $\sum_i c_i(c_i - 1)/(N(N-1))$
instead of $\sum_i c_i^2/N^2$; over $m$ draws from a fresh pool, a
model's count is a whole number of cycles plus a hypergeometric part with
variance $r \frac{c_i}{N}\frac{N - c_i}{N}\frac{N - r}{N - 1}$ for the
$r = m \bmod N$ draws of the unfinished cycle, against the binomial
$m \frac{c_i}{N}(1 - \frac{c_i}{N})$ of independent draws. With
capsules 3:2:1:

| | 12 independent | 12 pooled | 8 independent | 8 pooled |
| --- | --- | --- | --- | --- |
| Expected distinct models | 2.880 | 3 | 2.725 | 3 |
| All models seen | 0.880 | 1 | 0.729 | 1 |
| Expected immediate repeats | 4.278 | 3.056 | 2.722 | 1.989 |
| Variance of the 3-capsule model's count | 3 | 0 | 2 | 0.4 |

`scripts/pool-sequences.py` computes these exactly by enumerating every
reachable pool state with rational arithmetic, and, given an `rdd`
executable, measures them from the Pi sampler as its extension calls it.
Over 300 simulated sessions the pool's measurements equaled the exact
values; for independent draws, 1500 sessions gave 4.274 repeats and a
variance of 2.88 against 4.278 and 3.

These are distributions over new draws. The share of requests that run
on each model also depends on how long each draw holds. When a model $i$
is drawn with probability $p_i$ and then holds for $L_i$ requests, the
long-run share of requests on it is $p_i \mathbb{E}[L_i] / \sum_j p_j
\mathbb{E}[L_j]$. A fixed `draw_every_requests` gives every model the same
hold, so the request shares equal the draw shares. A hold measured in
seconds (`min_interval_seconds`) holds more requests for a model that
answers faster, and a native override ends or replaces holds unevenly,
so their request shares differ from the draw distribution. Pool state
advances only when a drawn model is applied, so draws that fail to apply
are not part of either distribution; manual review (`rdd run --manual`)
does not use model pools.

### Weighted wheel and recovery

The wheel draws sector i with probability w_i / Σw. The recovery hook
first decides whether to act at all, with the configured
`recovery_chance` c, then claims the event against the session's
cooldown (60 s) and limit (3 per session), then draws the wheel. With the
built-in weights (Isolate 4, Trace 3, Reconsider 2, Continue 1), an
eligible, claimable failure receives guidance with probability c · 9/10.
A Continue outcome still uses one of the session's claims. The activation
draw is presented as a percentile die: a roll r in 1 to 100 activates
when r ≤ 100c, the same event as the uniform draw falling below c, so the
die adds no draw of its own. The wheel turns only after an activating
roll, which makes recovery a conditional composition of two instruments.
For a claimable event with chance $c$ in percent and sector weights $w_i$
summing to $W$, the outcome is the mixture

```math
P(\text{no action}) = 1 - \frac{c}{100}, \qquad
P(\text{sector } i) = \frac{c}{100} \cdot \frac{w_i}{W}
```

so with the built-in wheel, Isolate, Trace, Reconsider, and Continue
receive $4c$, $3c$, $2c$, and $c$ in a thousand. Tests check the wheel
over every ticket rather than by sampling.

## Commitment and boundaries

A decision remains binding until the next boundary at which RDD is
authorized to draw. What counts as a boundary depends on the host, and
finding it reliably has been most of the integration work:

| Concept | Meaning in RDD |
| --- | --- |
| Session | A native agent conversation, kept by the host |
| Request | Input a person submits while the agent is idle |
| Model call | One provider request inside a request; tool continuations and retries are model calls of the same request |
| Proposal | A draw shown for review; it has no effect until accepted |
| Commitment | The accepted draw, held until the next boundary |
| Requested | Settings passed to the host's launch options or tool input |
| Configured | Settings the host reports as set after RDD changed them |
| Observed | Settings recorded on a response (Pi) or seen in a provider request (fixture experiments) |
| Minimum interval | A lower bound on the time between draws at request boundaries |
| Request count | A draw serves N independent requests, or the whole session with N = 0, before the next |
| Timed redraw | Eligibility after elapsed time, applied at the next tool boundary inside a request |

Elapsed time only makes a redraw eligible. The redraw is drawn and
applied together at the next tool completion, so no queue of pending
draws can form, and nothing running is interrupted.

## Reproducibility

A startup draw is reproducible from its seed, the fingerprint of the
candidate catalog and strategies (which also names the sampling
version), and the recorded holds of any redraws. When an agent's catalog
changes, the fingerprint changes and RDD refuses to replay rather than
reinterpret the seed. Hooks derive their seeds from host event
identities, so a duplicate delivery yields the same decision.
Extensions draw a fresh seed per request, and a deck draw also depends on
the cards already dealt, which the journal does not record.

The observer reproduces presentation, not selection: it rebuilds the
instrument from the recorded candidates and index. Neither it nor a
replay starts an execution, and replaying an old decision does not
authorize running a configuration that is no longer available.

## Findings

These came from experiments with native agents. Each pull request holds
the full procedure and evidence.

- **Documentation and installed versions can disagree.** OpenCode 2.4.1
  loads only its V2 plugin interface, while the public plugin
  documentation and a bundled package still described the V1 hooks. The
  integration was built from the tagged source and runtime probes
  ([#16](https://github.com/swarea/rdd/pull/16)).
- **A model switch lands at the next step.** OpenCode's runner reloads
  the session's model for every step and retry, so a switch after a tool
  completes takes effect on the next model call. Against a fixture
  provider, the call after the tool carried the new settings, and a retry
  without a tool kept the old ones
  ([#20](https://github.com/swarea/rdd/pull/20)).
- **A held draw can go stale.** In RDD 0.5.0, the Pi integration held a
  draw within its interval without checking Pi's settings. A runtime reproduction showed requests running
  on a model the profile no longer authorized while RDD still reported
  its earlier draw. Pi's selection events do not say who made a change,
  so every native selection after a draw is now treated as an override
  ([#12](https://github.com/swarea/rdd/pull/12)).
- **The boundary depends on the mechanism, not just the agent.** Claude
  Code's settings hooks can add context to a prompt but cannot set its
  model or effort, and editing the settings mid-session is not reloaded
  ([#8](https://github.com/swarea/rdd/pull/8), [#10](https://github.com/swarea/rdd/pull/10)).
  Its plugin modules can: in Claude Code 2.1.333 the `turn.step` event
  carries each model call, and a session started on Sonnet ran every
  step of a request, before and after a tool call, on the drawn Haiku
  setting. In Codex 0.172, hooks and `config.toml` cannot change a turn's
  model or effort. A client that owns the app-server can, either by
  setting the next turn's settings or by rewriting `turn/start` behind
  `codex --remote`, both of which are experimental interfaces and change
  how the TUI is launched.
- **The display must stay off the execution path.** Decisions are
  committed and recorded first; the observer replays them and collapses
  a session's backlog to its newest draw
  ([#14](https://github.com/swarea/rdd/pull/14), [#20](https://github.com/swarea/rdd/pull/20)).

These establish protocol and lifecycle behavior. None measures whether
stochastic configuration helps or hurts development work.

## Native capability evidence

- **Codex.** App Server has separate account, configuration, model, and
  thread interfaces. `account/updated` includes workspace-routing
  changes, while `model/list` can target a configured provider and applies
  managed provider requirements. RDD opens a fresh discovery process in the
  launch environment for each invocation, so it keeps no account cache.
  On the installed version, the App Server CLI rejects named profiles.
  The native TUI's `--remote` connects to an App Server endpoint chosen at
  launch. `turn/start` and thread settings are client requests. An
  auxiliary client has no hook to rewrite turns submitted by an already
  running TUI. The experimental launcher owns both local sockets. It
  refreshes the relevant model list through that App Server and changes
  only new user turns in default collaboration mode. The loopback
  provider saw the drawn pair through a shell continuation and resume.
  A cancellation and a declined approval were handled by the native TUI.
  Native auxiliary calls, such as title generation, can use other settings.
  A turn's model and effort persist as thread settings: App Server
  reports them in `thread/settings/updated`, and the TUI adopts them. With
  a loopback provider, the TUI's next `turn/start` carried the drawn pair
  and its footer showed it. A draw therefore outlives its request unless
  something restores the earlier pair. `--once` rewrites the following
  request back to it, after which the TUI sent the original pair itself.
  The TUI's title request runs in an ephemeral thread on the adopted model.
  `thread/settings/update` sets a thread's model and effort for later
  turns without a model request, and a natively resumed conversation
  starts from those saved settings. In one of nine loopback runs under
  heavy memory pressure, App Server accepted such an update without ever
  reporting it applied, and the next turn kept the drawn pair. RDD
  therefore records a restoration only when App Server reports the
  restored settings, and otherwise restores at the next request.
  [App Server protocol](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/app-server/README.md)
  · [Native TUI client](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/tui/src/app_server_session.rs)
- **Codex transports and context.** In 0.172.0 and 0.173.0, App Server
  listens on stdio, a Unix socket, or loopback WebSocket, and the TUI
  connects to a Unix socket or WebSocket. Unix sockets also work on
  Windows 10 1803 and later, where Codex creates the socket's directory
  with an owner-only access list; a loopback WebSocket listener accepts
  any local user unless a capability token is configured. A Windows
  bridge therefore keeps the same design with AF_UNIX sockets on both
  legs. App Server and the remote TUI accept an existing socket directory
  only when it is owned by the current user and carries exactly one
  protected, inheritable full-access entry for that user, so RDD creates
  its directory with that descriptor; a directory that inherits the
  temporary folder's entries (which on one machine included Codex's
  sandbox groups) is refused. Windows has no process group to signal,
  and App Server stops gracefully only on a console Ctrl-C, so each
  native process starts suspended in a kill-on-close job, which ends the
  npm launcher's whole tree. `turn/start` accepts `additionalContext`, injected as
  a developer message, but it stays in the conversation: later turns,
  the saved session, and compaction keep it, and in 0.172.0 resending it
  records it again. It cannot carry guidance for one request, so live
  Codex sessions draw model and effort only.
- **Claude Code.** The Agent SDK exposes `supportedModels()` and
  `accountInfo()` for sessions it owns. Stream initialization with a
  fixture gateway returned picker aliases and effort metadata without
  inference. The in-session mod API exposes a native effort cap via
  the effective settings, and `turn.step` accepts aliases and exact IDs.
  The picker list is distinct from gateway inventory and successful
  execution. `turn.start` carries a turn ID and text, while prompt
  submission carries origin metadata. The request module uses distinct
  nonempty root turns as its boundary. A host automation that reaches
  that boundary with text can also receive a draw. In 2.1.331,
  `prompt.submit` also accepts context that the transcript does not
  show. With a loopback provider, guidance attached there reached each
  root request and none of a subagent's requests, which receive their
  prompts through the Agent tool. A background agent's completion
  notice returns as a new root turn through the same hook, so the module
  limits guidance to prompts a person submits. The host loads a module
  only when `$` is passed to functions declared at the top of its file.
  The sampler process itself answered in about 2 ms (median, debug and
  release builds, load average 8); when a draw exceeded the module's
  1.5 s limit under heavier load, the time therefore went to starting and
  scheduling the process rather than to sampling. The request ran
  unmanaged, as designed. The mod interface shares no identifier between
  a submission and the turn it starts, but `prompt.submit` resolves its
  `next` only after that turn's `turn.start`, which traces confirmed for
  user and notification turns. The module therefore pairs a turn with the
  submission still entering, then by text, then the only pending one.
  Identical repeated prompts each received their own card, and a
  background notice that arrived during a draw was held by the host
  until the user's turn completed.
  [Claude Code mod declarations](https://github.com/anthropics/claude-code/blob/v2.1.331/mods/types/claude-code.d.ts)
  · [Agent SDK reference](https://platform.claude.com/docs/en/agent-sdk/typescript)
- **OpenCode and Pi.** OpenCode's effective model list is built from
  available providers and filters out disabled chat models. Its
  provider registry separately has source definitions and connections,
  including inventory tied to the connection that discovered it. Pi's
  available model registry and session scope are read at the request
  boundary. Both hosts can change what they advertise over time, and the
  presence of a candidate does not guarantee its next request succeeds.
  [OpenCode provider registry](https://github.com/anomalyco/opencode/blob/v2.4.1/packages/core/src/provider.ts)
  · [Pi model configuration](https://docs.pi.dev/latest/models)

## Effort walks

`effort_policy: walk` implements a bounded random walk over a model's
ordered efforts. From effort $i$ of $n$, a fair coin steps to $i - 1$ or
$i + 1$, and a step that would leave the range stays at $i$. The
transition matrix is symmetric, hence doubly stochastic, so the uniform
distribution is stationary; the end states hold with probability 1/2,
which makes the chain aperiodic. The walk starts from a uniform draw,
so every request's effort is exactly uniform, not only in the limit,
and an effort repeats the previous one with probability $1/n$, as with
independent uniform draws. Galton efforts change the mixture; the walk
keeps it and changes the temporal structure.

Exact values for four efforts over eight requests on one model, from
`scripts/effort-sequences.py`:

| Property | Uniform | Galton | Walk |
| --- | --- | --- | --- |
| Share of the lowest effort | 0.250 | 0.125 | 0.250 |
| Immediate repeats | 1.750 | 2.188 | 1.750 |
| Mean levels moved per request | 1.250 | 0.938 | 0.750 |
| Moves of two or more levels | 2.625 | 1.531 | 0 |
| Distinct efforts | 3.600 | 3.266 | 3.121 |
| Both ends reached | 0.804 | 0.413 | 0.344 |
| Lag-1 correlation | 0 | 0 | 0.700 |
| Lag-3 correlation | 0 | 0 | 0.350 |

Consecutive efforts have correlation 1/2, 7/10, and 4/5 for $n$ = 3, 4,
and 5; at longer lags it decays roughly as $\cos(\pi/n)^k$, the chain's
second-largest eigenvalue. Over 800 sessions of eight requests, RDD's Pi
sampler, called with each request's previous effort as the extension
sends it, measured every row within sampling error of these values and
never moved two levels.

The walk's state is the effort last drawn for the same model, which each
host already keeps for held draws: Pi and OpenCode send the retained
decision, the Claude Code request module its conversation's draw, and
Codex live its thread's selection. Applied at real request boundaries,
three things depart from the chain above. A different model ends the
walk, because its efforts are another ordered set, so with several
models the effort sequence is a walk only between consecutive draws of
the same model. A native effort change is not a step: the walk continues
from the effort RDD last drew, so after an override the realized
sequence can contain a jump the chain never makes. A previous effort the
model no longer offers, for example under a lower native effort cap,
restarts the walk from a uniform draw. Claude Code's subagent hook has no
state, so subagents always start fresh.

Codex live first kept the walk's state in the same field as the settings
it last wrote into a request, which also tracks restorations and detects
native changes. A rejected proposal cleared that field and a restoration
replaced it with native settings, so the walk could restart or continue
from a native effort. The walk now reads the last draw Codex accepted,
which only an accepted draw moves and a provider change resets. Native
runs with Pi 1.7.0, OpenCode 2.4.1, Claude Code 2.1.331, and Codex 0.173.0
against loopback providers each started uniformly, stepped from the
previous effort, stayed at the ends, and sent the journaled effort;
separate OpenCode sessions kept separate walks, and a Codex request
paused with `control off` left the walk where it was.

## Random lifetimes

`redraw_chance` implements a Bernoulli renewal gate. After a draw's fixed
hold of $N$ requests (one without fixed rules), each eligible request
redraws with probability $q$, so a draw serves $N - 1 + G$ requests with
$G$ geometric on $1, 2, \ldots$: mean $N - 1 + 1/q$ and variance
$(1 - q)/q^2$, against zero variance for `draw_every_requests` with the
same mean. A bounded random count drawn once per draw would also vary the
length, but it needs a distribution to choose and gives no memoryless
gate; the renewal gate is one parameter and decides only what the
evidence at each boundary allows.

Four events are distinct. A **gate evaluation** happens at every request
past the fixed hold. A **renewal** is a gate that redraws; it is a new
draw. A **switch** is a renewal that lands on a different model: among
$k$ equally weighted models a renewal keeps the model with probability
$1/k$, so with three models only two thirds of renewals switch. A
**forced redraw** replaces a draw the agent no longer offers, without a
gate. Exact values over a 20-request session with three models and
$q = 25\%$, from `scripts/renewal-lengths.py`, against a fixed hold of 4:

| Per session | Random, $q$ = 25% | Fixed, 4 |
| --- | --- | --- |
| Draws, the first included | 5.75 | 5.00 |
| Gate evaluations | 19 | 0 |
| Renewals | 4.75 | — |
| Model switches | 3.17 | 2.67 |
| Requests per draw | 3.48 | 4.00 |
| Length of the last, censored draw | 3.99 | 4.00 |

A finite session censors the last draw, so the realized requests per draw
(3.48) fall short of the mean length (4). Over 300 sessions, RDD's Pi
sampler, called as the extension calls it, measured 5.58 draws, 4.58
renewals, and 3.11 switches, within sampling error. Because the gate does
not depend on the model, the expected share of requests each model serves
is still its draw probability; what changes is the variance of each
model's exposure and the run lengths, which are what a user notices.

At real boundaries, a rejected request is not a boundary that ends a
draw: the gate runs when the sampler is asked, and a draw it kept is
counted only once the host applies it. A native change keeps its
existing priority, and a profile switch starts a new draw without a
gate. Native Pi 1.7.0 and Codex 0.173.0 runs against loopback providers
recorded a gate at every request after the first, kept the model on
every keep, and applied the journaled model on every request; one
renewal in each run landed on the model already in use.

## Compositions

The mechanisms compose by their dependencies, and the composition can
change what each one does in practice. A walk continues only when a draw
keeps the previous draw's model, so the model mechanism decides how often
the walk steps rather than restarts. With two models weighted 2:1, an
independent draw repeats the previous model with probability 5/9; a 2:1
model deck repeats it with probability 11/27, because dealing without
replacement separates equal models. The deck therefore restarts the walk
from a uniform draw more often, and its effort sequence is closer to
independent draws. A held model with `effort_draws: every_request`
always continues its walk. A renewal gate that keeps a draw keeps its
model, so it lengthens walks; one that redraws can land on the same model
and continue them. None of these changes the marginals the walk and the
pools keep separately: each effort stays uniform given the model, and
each pool cycle keeps its composition.

### Request exposure under a model pool

The pool balances model draws over complete cycles. Request exposure
weights each draw by the length of its commitment. Condition on the
schedule of draws and call those lengths $l_j$, including the censored
last draw. For a model with share $p$ of a pool of $C$ capsules, the
indicators of any two distinct draws in the same cycle have covariance
$-p(1-p)/(C-1)$. Distinct cycles are independent. The variance of the
number of requests that use the model is therefore

$$
p(1-p)\left[\sum_j l_j^2-
\frac{2}{C-1}\sum_{j<k\;\text{in the same cycle}}l_jl_k
ight].
$$

Independent draws have only the first term. In either case the
conditional mean is the same ($p$ times the total requests), so taking
the expectation over schedules gives the unconditional variance.
Adjacent draws switch more often within a pool cycle than across a
refill. The probability of switching is $1-\sum_i p_i^2$ across a
refill, multiplied by $C/(C-1)$ within a cycle.

For 24 requests, capsule counts 3:2:1, and a 25% redraw chance after
the first request of a draw, compare with a fixed hold of four:

| Model sampling | Lifetime | Expected switches | Variance of requests served by the first model |
| --- | --- | ---: | ---: |
| Independent | Fixed | 3.056 | 24.000 |
| Independent | Random | 3.514 | 36.006 |
| Finite pool | Fixed | 3.667 | 0.000 |
| Finite pool | Random | 4.151 | 19.595 |

With fixed lengths the 24 requests complete exactly one pool cycle,
so the first model serves exactly 12. With random lengths the pool
still balances capsules over complete cycles and the expected exposure
is still 12 requests. The first model's exposure varies because its
capsules can carry different commitment lengths and the conversation may
end partway through a cycle.

```sh
python3 scripts/renewal-lengths.py --capsules 3,2,1 --requests 24 --model-deck
python3 scripts/renewal-lengths.py --capsules 3,2,1 --requests 24 --model-deck \
  --rdd target/release/rdd --trials 500
```

Over 500 sampler sessions per lifetime, the measured random pool had
4.136 switches on average and a first-model exposure variance of 19.002.
Every fixed pool session gave that model 12 requests. These are local
sampler measurements. The calculation assumes every proposed draw is
accepted and the same authorized models remain available.

### Strategy cadence within a model hold

A model renewal starts a fresh strategy commitment. A deck continues
its cycle across that boundary. With a model hold of five requests
and a strategy hold of two, ten requests have strategy commitment
lengths of $2, 2, 1, 2, 2, 1$. The shorter commitments at the ends of
model holds are part of the request exposure. Four adjacent repeats
are fixed by the holds. At the remaining five boundaries, independent
draws from two cards repeat with probability $1/2$. In a deck, only
the two boundaries between cycles can repeat.

Using the same within-cycle covariance as for model pools, the deck
has a variance of $0.5$ requests squared for one card's count, compared
with $4.5$ for independent draws. Both have an expected count of five.
The deck still serves unequal numbers of requests in some sessions
because its cards can occupy commitments of different lengths.

```sh
python3 scripts/strategy-sequences.py --cards 2 --requests 10 \
  --model-every 5 --strategy-every 2 --rdd target/release/rdd --trials 350
```

The Claude Code sampler measured 5.0 immediate repeats for the deck and
6.6 for independent draws, against exact expectations of 5.0 and 6.5.
The empirical variances were 0.497 and 4.609. The calculation assumes a
fixed catalog and accepted draws throughout.

### Effort and strategy draw together

The two cadences can use independent draws and still align in time. At
age `a` requests into a model commitment, counting its first request
as zero, a cadence of length `k` draws when `a mod k = 0`. Both
cadences draw when `a` is a multiple of their least common multiple.
A replacement model commitment resets both ages to zero, including
when the model draw lands on the same model.

For a finite session, probability mass on age `a` stays with
the model with probability `1 - q(a)`, then serves a request of age
`a + 1`. The remaining mass goes to age zero. Here `q(a)` is zero
during the fixed hold and the renewal chance thereafter. Summing the
draw indicators over these transitions gives the exact expected counts,
including the first and any censored final commitment.

For 24 requests, effort every 2 and strategy every 3, a fixed model
hold of 8 gives 12 effort draws, 9 strategy draws, and 6 joint draws.
Holding the model for at least 5 requests and then renewing at 25%
also gives a mean lifetime of 8. The exact expected counts become
13.006, 9.127, and 5.319. At a request sampled uniformly from the
session, the covariance of the two draw indicators falls from 0.0625
to about 0.016. These count draw events, including repeated outcomes.

```sh
python3 scripts/renewal-lengths.py --every 5 --chance 25 --requests 24 \
  --effort-every 2 --strategy-every 3 --rdd target/release/rdd --trials 250
```

Across 250 sessions of the Pi sampler, the random-lifetime averages
were 13.012, 9.132, and 5.344. The calculation and sampler measurement
both assume an authorized, applied decision at every independent
request. Native overrides, rejected settings, and missing observations
can change measured request-level exposure.

## Policies considered

Further policies were analyzed before deciding whether to add them.

**Reinforced urns.** A Pólya urn starts with one ball per model and adds
a ball of the drawn model after each draw. Its shares converge to a
random point of the simplex, uniformly distributed with one ball each, so
a session settles on a mixture chosen early: the expected largest share
is 3/4, 11/18, and 25/48 for two, three, and four models, against 1/k
for independent draws, and the first few draws decide most of it. That
concentrates a session on whichever model happened to come up first,
which reads as a preference RDD does not have; the opposite rule, adding
balls to the models not drawn, balances a session the way a model deck
already does. Neither is implemented.

**Repeated decision points.** Each sampled request is a decision point
at which RDD randomizes with probabilities it records: the candidates,
weights or remaining capsules, and the seed. That is the property
micro-randomized trials rely on to estimate the effect of an
intervention at repeated decision points within a person
([Klasnja et al., 2015](https://pmc.ncbi.nlm.nih.gov/articles/PMC4732571/)).
The analogy is conceptual: RDD's decision points share one conversation
and its accumulated context, so an analysis would have to treat later
requests as dependent on earlier configurations, and no RDD study has
used that design.

## Open questions

- **Outcomes.** How do fixed, request-sampled, and session-sampled
  configurations differ in task completion and variability on the same
  tasks? The executable pilot below exercises the measurement procedure.
  A real-provider study could estimate the effect of switching between
  requests relative to a session-scoped mixture, including prompt-cache
  costs.
- **Strategy sequences.** Does dealing strategies without replacement
  change task outcomes compared with independent draws, holding the
  model, effort, cards, and tasks fixed? A bounded study would give each
  trial a sequence of at least one full pass of dependent requests on a
  fixed task series, randomize the arm per trial, and record per-request
  cards, test results, duration, and native usage. The fixture provider
  only validates such a procedure.
- **Delegation identity.** Which host events mark a genuinely new
  delegated execution, as opposed to a continuation, a retry, or a
  resumed child, for hosts beyond Claude Code and OpenCode?
- **In-request boundaries.** Which hosts expose a safe boundary inside a
  request, as OpenCode's step reload does, and what should a timed
  policy do on hosts that only offer request boundaries?
- **Composition.** When several instruments contribute to one decision,
  how should their joint distribution and acceptance work, and how
  should conflicting settings be prevented?
- **Interaction.** How do automatic acceptance, bounded redraws, holds,
  and overrides change how people engage with a stochastic decision?

## Run the fixture pilot

```sh
cargo build --locked
python3 scripts/outcome-pilot.py --rdd target/debug/rdd --seed 42 --output pilot.jsonl
```

This runs native Claude Code against a deterministic local HTTP provider
and exercises two coding tasks. Each trial starts with a clean copy of
the task, two fixed requests in the same native session, and scoring
tests outside the agent's workspace. The four arms use fixed Haiku,
fixed Sonnet, a draw held for the session, or a draw at each request.
All four arms use the same strategy guidance through `--strategy direct`.
Arm order is randomized within each task and replicate. The JSONL file
records task revision, request seeds, requested and provider-observed
settings, elapsed time, native usage, and test outcomes. Use
`--inject-failure` to retain a native error as a distinct outcome.
`--replicates` repeats the block.

The fixture implements the same edits for every arm. Successful trials
establish session continuity, fixture behavior, scoring, and recording.
The effects on real development outcomes remain an open question.

### Strategy sequences

```sh
python3 scripts/outcome-pilot.py --rdd target/debug/rdd --study strategies --plan
python3 scripts/outcome-pilot.py --rdd target/debug/rdd --study strategies \
  --replicates 5 --seed 7 --output strategies.jsonl
```

The strategies study holds one model and compares independent strategy
draws with a dealt deck. Each trial installs the Claude Code request
module in a scratch configuration and sends both of a task's requests to
one native conversation, so the deck carries from the first request to
the second. With the two cards Direct and Careful, a deck shows both in
every trial and independent draws repeat one with probability 1/2. Each
request records the card the journal reports, the card whose guidance
reached the provider in the newest message, test results, duration, and
native usage; each trial records its sequence and the number of distinct
cards. In fixture runs with Claude Code 2.1.331, every provider-observed
card matched the journal, every deck trial showed both cards, and
independent trials sometimes repeated one.

The profile fixes the model (`--model`, an alias or an exact ID) and the
effort (`--effort`), so only the strategy is drawn. Each request records
the journal record written after its submission, the strategy draw's
seed, and the models Claude Code reports in its stream; the order seed
only randomizes trial order. An alias such as `sonnet` lets Claude Code
choose the version, so a study that claims a version passes its exact
ID, such as `--model claude-sonnet-5-5`: each request then records
whether every response reported that ID, and the run counts those that
did not. With two cards over two requests,
independent draws repeat a card with probability 1/2, so a few fixture
trials can show any proportion of repeats.

`--plan` prints the trial and user-request counts and the fixture's
model-call count, which a real model need not match. `--provider
anthropic` runs the same procedure against the Anthropic API with only
the `ANTHROPIC_API_KEY` you export, and starts only when
`--confirm-requests` matches the planned user requests; that confirms
requests, not model calls, tokens, or cost. `--max-budget-usd` passes
Claude Code's spending stop to each trial: it stops a conversation once
Claude Code's own estimate passes the amount, and work already under way
can exceed it, so the total is a target rather than a cap. A trial that
stalls past `--timeout` is stopped and recorded as such. Five replicates
send 40 user requests; such a run tests the procedure with a real model
and can show large differences only. Fixture outcomes say nothing about
development quality.
