# RDD

Roulette-Driven Development.

A stochastic execution layer for coding agents.

Choose a model, a reasoning effort, and an approach to the task. Or pull
the reels and take what lands.

**Let entropy decide.**

![Agent, model, effort, and strategy reels settle in sequence](docs/reel.gif)

## Spin

Install from a checkout with Rust 1.88 or later.

```sh
cargo install --locked --path .
rdd
rdd --json --seed 42
```

The standalone instrument draws from a fictional catalog and runs without
agent credentials. The recording shows the startup instrument with a sample
catalog.

## Run

```sh
rdd run codex --prompt 'Review this change'
rdd run claude
rdd run codex,claude --animate --prompt 'Explain the build'
rdd run codex --dry-run --json --seed 42 --prompt 'Review this change'
```

Choose one agent or nominate a comma-separated pool. RDD draws once and
starts one native CLI with its existing configuration and permissions.
Launches are immediate by default. Use `--animate` for the instrument or
`--manual` to wait for Enter or Space. During motion either key reveals
the same draw immediately. Escape, `q`, or Ctrl+C cancels before launch.
Set `NO_COLOR=1` for monochrome presentation.

[Agent options and launch examples](docs/agents.md)

## The draw

RDD picks an agent uniformly, then a model within that agent and an effort
supported for that model. Strategy is drawn independently. Fixed and inherited
settings stay off the reels. A dependent reel reveals its candidates once
its parent settles.

The seed is a decimal string in JSON. Live previews also include a fingerprint
of the candidate snapshot. Replay requires the same snapshot and sampling
version, since an agent’s catalog can change. Previews report
`"applied": false`. Launch summaries go to stderr, leaving stdout to the agent.

[MIT License](LICENSE)
