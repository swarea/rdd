<div align="center">

<!-- Repository mark. docs/assets/mark.png does not exist yet. Add it, then uncomment:
<img src="docs/assets/mark.png" alt="" width="96" height="96">
-->

# Roulette-Driven Development

**A stochastic execution layer for coding agents.**

[Get started](docs/getting-started.md) ·
[Agents](docs/agents.md) ·
[Architecture](docs/architecture.md) ·
[Changelog](CHANGELOG.md)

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
or a deck of strategy cards.

The randomness is the point. RDD does not look for the best model or the
cheapest run; it treats the configuration as an experimental variable.
It draws only from the candidates you authorize, applies the result
faithfully, and shows you what it decided. [Research notes](docs/research.md)
cover the sampling semantics, what building it has revealed about agent
lifecycles, and the open questions.

**Let entropy decide.**

> **Status: pre-release (0.6.0), not yet published.** Each integration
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
Use `rdd.json` for a model pool, custom strategy cards, decks, or timing.
[Getting started](docs/getting-started.md) walks through each step.

## Watch

```sh
rdd watch
```

Keep a spare pane open and every draw from your integrated agents appears
on its instrument: reels for model and effort, a dealt card for the
strategy, a percentile die and then the wheel for recovery. Agent sessions get their own lanes. The pane
replays committed decisions and never draws, so closing it affects
nothing. [Observer](docs/observe.md)

## How a draw works

RDD picks an agent uniformly, then a model within it, then an effort
that model supports. The strategy is drawn independently, or dealt from
a deck without repeats. An agent with more models is not more likely to
be picked. A draw stays binding until the next boundary: tool calls,
retries, and queued input inside a request keep it, and a model you pick
yourself is kept as an override. [Architecture](docs/architecture.md)

## Limitations

- Codex continuous sampling requires an explicitly launched
  `rdd codex-live` session on Linux or macOS with the supported Codex
  version. [Experimental Codex sessions](docs/agents.md#experimental-codex-sessions)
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
