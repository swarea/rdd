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
rdd wheel
rdd --json --seed 42
```

Try the standalone instruments without agent credentials. The startup
recording uses a sample catalog. [Recovery wheel recording](docs/wheel.gif)

## Run

```sh
rdd run codex --prompt 'Review this change'
rdd run claude
rdd run codex,claude --manual --prompt 'Explain the build'
rdd run codex --resume "$session_id" --prompt 'Review the next change'
rdd run codex --dry-run --json --seed 42 --prompt 'Review this change'
```

Run `rdd agents` to check PATH, then choose an agent or nominate a pool.
Automatic startup makes one draw and hands off to the native CLI. Use
`--animate` to see the draw or `--manual` to hold, redraw, and accept it.
With Codex or Claude Code, `--resume` makes a fresh draw for an explicit
request in a saved conversation. Claude Code can also draw for newly
delegated subagents when its optional hook is enabled.
Set `NO_COLOR=1` for monochrome presentation.

[Agent options](docs/agents.md) · [Manual review, custom wheels, and recovery](docs/interaction.md)

## Use Pi

```sh
rdd integrate pi enable
pi
```

RDD draws inside the native Pi session before each independently submitted
request. Tool calls and queued continuations keep the current draw. Use
`/rdd off` to pause sampling or `rdd integrate pi disable` to remove the
extension. [Pi setup and profile](docs/pi.md)

## Use OpenCode

```sh
rdd integrate opencode enable
opencode
```

The OpenCode plugin draws a model, variant, and strategy before each
independent request in the same session, and can draw separately for new
subagents. Tool continuations, retries, and queued input keep the current
draw. An opt-in timed redraw lets a long request change its settings at
the next tool boundary. [OpenCode setup and profile](docs/opencode.md)

## Watch

```sh
rdd watch
```

Keep a pane open to see real draws from integrated agents as they happen.
Each Pi or OpenCode request, subagent draw, recovery, and `rdd run` replays
its committed outcome on the reels or the wheel, while the agent carries
on. [Observer and decision records](docs/observe.md)

## Recover

```sh
rdd integrate claude enable
```

Claude Code hooks can draw settings for each new subagent and a recovery
approach after a failed build or test. A small profile chooses the
subagent pool and the recovery chance. Without it, both stay native. The
hooks leave the terminal with the agent, and each session has its own
recovery cooldown and limit. [Claude Code profile](docs/agents.md#claude-code-delegation)

## The draw

RDD picks an agent uniformly, then a model within that agent and an effort
supported for that model. Strategy is drawn independently. Fixed and inherited
settings stay off the reels. A dependent reel reveals its candidates once
its parent settles.

Pi and OpenCode profiles can bring their own strategy cards and deal them
from a deck, so a session sees every card before any repeats.
[Strategy cards and decks](docs/interaction.md#strategy-cards-and-decks)

The seed is a decimal string in JSON. Previews also include a fingerprint
of the candidate snapshot and sampling version. Replay requires the same snapshot and sampling
version, since an agent’s catalog can change. Previews report
`"applied": false`. Launch summaries go to stderr, leaving stdout to the agent.

[MIT License](LICENSE)
