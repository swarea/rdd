<div align="center">

<img src="docs/assets/mark.png" alt="" width="96" height="96">

# Roulette-Driven Development

**A stochastic execution layer for coding agents.**

[Get started](docs/getting-started.md) ·
[Agents](docs/agents.md) ·
[Architecture](docs/architecture.md) ·
[Changelog](CHANGELOG.md)

[![check](https://github.com/swarea/rdd/actions/workflows/check.yml/badge.svg?branch=main)](https://github.com/swarea/rdd/actions/workflows/check.yml?query=branch%3Amain)
![status: pre-release](https://img.shields.io/badge/status-pre--release-0e7c86)
[![license: MIT](https://img.shields.io/badge/license-MIT-1c1e22)](LICENSE)

<img src="docs/assets/watch.gif" alt="Pi in the top pane receives two requests. Below, rdd watch spins model and effort reels to the drawn settings, then deals a strategy card." width="820">

*Pi in the top pane, `rdd watch` below. Each request draws a model, an
effort, and a strategy card, and the observer replays the decision Pi
applied. Recorded against a local fixture provider.*

</div>

Working with a coding agent involves many decisions: which agent, which
model, how much reasoning effort, which approach. RDD (Roulette-Driven Development) lets
chance make the ones you hand to it, at the boundaries where they matter:
when a session starts, before each request you submit, when an agent
starts a subagent, or after a build fails. RDD makes each draw, applies
it through the agent's own settings, keeps it until the next boundary,
and can show it on a terminal instrument: reels, a weighted wheel, dice,
a Galton board, a deck of strategy cards, or a pool of capsules.

The randomness is the point. RDD does not look for the best model or the
cheapest run; it treats the configuration as an experimental variable.
It draws only from the candidates you authorize, applies the result
faithfully, and shows you what it decided. [Research notes](docs/research.md)
cover the sampling semantics, what building it has revealed about agent
lifecycles, and the open questions.

**Let entropy decide.**

> **Status: pre-release (0.6.0). There is no release or tag yet.** Each integration
> runs through its agent's own settings and permissions; the agent versions
> it was exercised with are listed under
> [compatibility](docs/agents.md#compatibility). RDD is not a sandbox.

## Spin

The instruments work without an agent or credentials. Build from a
checkout with Rust 1.88 or later.

```sh
cargo install --locked --path .
rdd                    # reels: model, effort, strategy from a sample catalog
rdd spin --manual      # hold, redraw, and accept
rdd wheel              # a weighted recovery wheel
rdd dice 2d6           # dice, with the exact chance of the total
rdd galton --labels low,medium,high   # a Galton board over an ordered choice
rdd capsules A:3,B:2,C --draws 3      # a finite pool, drawn without replacement
rdd spin --effort-policy galton       # efforts that favor the middle
rdd presentation --preview            # every instrument, walks and renewal gates included
rdd --json --seed 42   # the same draw as JSON, reproducibly
```

## Use it with an agent

`rdd agents` shows which agents are on your PATH and which integrations
are installed. Agents differ in where RDD can act:

| | Codex | Claude Code | OpenCode | Pi |
| --- | --- | --- | --- | --- |
| Start a session (`rdd run`) | yes | yes | yes | — |
| A request in a saved session (`rdd run --resume`) | yes | yes | — | — |
| Independent requests in an open session | experimental launch | plugin | plugin | extension |
| New subagents | — | hook | plugin | — |
| Recovery after a failed build or test | — | hook | — | — |
| Timed redraw during a long request | — | — | plugin | — |
| What RDD knows about the result | requested | requested | configured | configured, checked per response |

*Requested* means RDD passed the settings to the agent's launch options or
tool input. *Configured* means the agent reported the settings as set
after RDD changed them. Pi also records the settings each response used,
and RDD shows a mismatch.

```sh
rdd run codex --prompt 'Review this change'
rdd integrate pi install        # open Pi and use /rdd on or /rdd once
rdd integrate opencode install  # use /rdd-on or /rdd-once in OpenCode
rdd integrate claude install    # add model candidates to rdd.json, then use /rdd on
```

Fresh installs leave request sampling off. Once enabled, Pi and OpenCode
draw from the current model by default. Claude Code uses an explicit
pool and offers separate profile switches for subagents and recovery.
`rdd configure <claude|pi|opencode>` sets up the profile, `rdd.json`,
through a few questions: the model pool, how efforts are chosen, how
long a draw holds, whether effort and strategy are drawn again while the
model is held, and strategy decks or capsule pools. Named profiles sit
beside it, and a conversation can switch to one with `/rdd profile NAME`
without affecting others. `rdd codex-live
control` changes sampling in a running Codex session.
[Getting started](docs/getting-started.md) walks through each step.

## Watch

```sh
rdd watch
```

Keep a spare pane open and every draw from your integrated agents appears
on its instrument: reels, a wheel, or a capsule pool for the model; a
reel, a Galton board, or a walk's coin and track for the effort; a dealt
card or a capsule pool for the strategy; a percentile die for a renewal
gate, and a die then a wheel for recovery. A setting that was held rather
than drawn again is named, not spun. Agent sessions get their own lanes. The
pane replays committed decisions and never draws, so closing it affects
nothing. [Observer](docs/observe.md)

<img src="docs/assets/watch-walk.gif" alt="rdd watch: the first request spins model, effort, and strategy reels. Each later request rolls a percentile die that keeps the draw above 35 or redraws at 35 or less, then a coin moves the effort one level along a track, staying at an end." width="736">

*`rdd watch` beside a Pi 1.7.0 session against a local fixture provider,
with walk efforts, a new effort for each request, and a 35% redraw chance.
After the first draw, each request rolls the renewal die; the coin then
steps the effort one level from the last.*

## How a draw works

RDD picks an agent uniformly, then a model within it, then an effort
that model supports: evenly, on a Galton board that favors the middle of
the agent's own effort order, or by a walk that moves one level up or
down from the model's last effort. The strategy is drawn independently,
dealt from a deck without repeats, or drawn from a finite pool of
capsules. Models can be weighted or dealt from a finite pool the same
way. An agent with more models is not more likely to be picked.
A draw can hold the model for a fixed number of requests, for a random
number with a renewal gate that redraws with a chosen chance, or for the
whole session, while the effort and the strategy are drawn again at every
request. A draw stays binding until the next boundary: tool calls,
retries, and queued input inside a request keep it, and a model you pick
yourself is kept as an override. [Architecture](docs/architecture.md)

## Limitations

- Codex continuous sampling requires an explicitly launched
  `rdd codex-live` session with Codex 0.172.0 or 0.173.0, and draws
  model and effort only: Codex offers no way to send
  guidance for a single request.
  [Experimental Codex sessions](docs/agents.md#experimental-codex-sessions)
- The Claude Code subagent hook covers new `Agent` tool calls; forks,
  agent teams, and resumed subagents keep their native settings.
- Release archives are built for Linux, macOS, and Windows, but none has
  been published yet. Build from a checkout for now.

## Documentation

| | |
| --- | --- |
| [Getting started](docs/getting-started.md) | Install, first draws, integrations, troubleshooting, removal |
| [Agents](docs/agents.md) | `rdd run`, saved sessions, Claude Code delegation and profile |
| [Interaction](docs/interaction.md) | Manual review, wheels, strategy cards and decks, recovery |
| [Pi](docs/pi.md) · [OpenCode](docs/opencode.md) | In-session integrations and their profiles |
| [Observer](docs/observe.md) | `rdd watch` and the decision record |
| [Architecture](docs/architecture.md) | How candidates become committed, applied, and observed decisions |
| [Research notes](docs/research.md) | Sampling semantics, findings from native agents, open questions |
| [Distribution](docs/distribution.md) | Release archives and their contents |
| [Changelog](CHANGELOG.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) | |

## License

MIT. See [LICENSE](LICENSE). Release archives include the license texts
of every linked crate and runtime library. Codex, Claude Code, OpenCode,
and Pi are named only to describe compatibility; RDD is not affiliated
with their makers.
