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
and can show it on a terminal instrument: reels, a weighted wheel, or a
deck of strategy cards.

The randomness is the point. RDD does not look for the best model or the
cheapest run; it treats the configuration as an experimental variable.
It draws only from the candidates you authorize, applies the result
faithfully, and shows you what it decided. [Research notes](docs/research.md)
cover the sampling semantics, what building it has revealed about agent
lifecycles, and the open questions.

**Let entropy decide.**

> **Status: pre-release (0.6.0). Private, untagged, and not published to
> any registry.** Each integration was exercised with its native agent:
> Codex and Claude Code with real providers; Pi and OpenCode against a
> local OpenAI-compatible fixture provider. RDD requests or configures
> settings through each agent's own mechanisms. It does not see the final
> provider request, and it is not a sandbox: an agent keeps every
> permission and execution path it already had.

## Spin

The instruments work without an agent or credentials. Build from a
checkout with Rust 1.88 or later.

```sh
cargo install --locked --path .
rdd                    # reels: model, effort, strategy from a sample catalog
rdd spin --manual      # hold, redraw, and accept
rdd wheel              # a weighted recovery wheel
rdd --json --seed 42   # the same draw as JSON, reproducibly
```

## Use it with an agent

`rdd agents` shows which agents are on your PATH and which integrations
are installed. Agents differ in where RDD can act:

| | Codex | Claude Code | OpenCode | Pi |
| --- | --- | --- | --- | --- |
| Start a session (`rdd run`) | yes | yes | yes | — |
| A request in a saved session (`rdd run --resume`) | yes | yes | — | — |
| Every request in an open session | — | — | plugin | extension |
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
rdd integrate pi enable        # then open pi as usual
rdd integrate opencode enable  # then open opencode as usual
rdd integrate claude enable    # subagent and recovery hooks
```

Pi and OpenCode draw from your current model by default, and the Claude
Code hooks stay native until a profile enables them. A small `rdd.json`
profile authorizes a model pool, custom strategy cards, decks, subagent
draws, and timing. [Getting started](docs/getting-started.md) walks
through each step.

## Watch

```sh
rdd watch
```

Keep a spare pane open and every draw from your integrated agents appears
on its instrument: reels for model and effort, a dealt card for the
strategy, the wheel for recovery. Agent sessions get their own lanes. The pane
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

- Claude Code and Codex sample in an open session only through
  `rdd run --resume` for an explicit request. Their open interactive
  sessions are not sampled per prompt.
- Codex has no subagent or recovery integration.
- Claude Code forks, agent teams, and resumed subagents are outside the
  subagent hook.
- The OpenCode plugin uses a young plugin API, parts of which are marked
  experimental.
- Release archives build for Linux, macOS, and Windows. CI smoke-tests
  `--version` and a JSON draw on three targets and does not run the Intel
  macOS build or any interactive session. No release has been published.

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
