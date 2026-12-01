# Getting started

This page goes from a first spin, which needs nothing but RDD, to draws
inside a running agent session.

## 1. Install

RDD has not been released yet. Build it from a checkout with Rust 1.88 or
later:

```sh
cargo install --locked --path .
rdd --version
```

This installs `rdd` into Cargo's bin directory. Integrations record that
path, so after moving or rebuilding RDD, re-run each `rdd integrate … enable`
you use.

## 2. Spin without an agent

```sh
rdd
```

Reels draw a model, an effort, and a strategy from a sample catalog. Enter
or Space skips the motion. Esc cancels. The draw itself is made before
the reels move, so motion never changes the outcome.

```sh
rdd spin --manual            # A accept, R redraw, P replay the motion, 1-4 hold, B bypass
rdd spin --layout focused    # also: auto, stacked
rdd wheel                    # a weighted recovery wheel
rdd dice 3d6                 # three dice and the exact chance of their total
rdd --json --seed 42         # a reproducible draw as JSON
NO_COLOR=1 rdd               # monochrome
```

Manual review allows three draws by default (`--attempts 1..20`). Holding a
reel keeps it and the reels it depends on. [Recordings of the
reels](reel.gif) and [the wheel](wheel.gif) use sample catalogs.

## 3. See what your agents support

```sh
rdd agents
```

The table lists Codex, Claude Code, OpenCode, and Pi, whether each is on
your PATH, the boundaries RDD supports for it, and whether its integration
is installed. Finding an agent on PATH does not authorize RDD to use it.
You name the agents or install their integrations yourself.

## 4. Start a session with a draw

```sh
rdd run codex --prompt 'Review this change'
rdd run claude
rdd run codex,claude --manual --prompt 'Explain the build'
```

RDD draws once, prints the draw to stderr, and hands the terminal to the
agent. With a pool such as `codex,claude`, the agent itself is drawn
first. `--model` and `--effort` restrict a single agent, and `--dry-run
--json` shows the draw without starting anything. For Codex and Claude
Code, `--resume SESSION_ID --prompt …` draws again for one request in a
saved conversation. [Agents](agents.md)

## 5. Draw inside an open session

Pi and OpenCode can draw before every request you submit, without
leaving the agent:

```sh
rdd integrate pi enable
rdd integrate opencode enable
```

Then open the agent as usual. By default RDD keeps the current model and
draws its effort (Pi's thinking level or OpenCode's variant) and a
strategy. Tool calls, retries, and input queued while the agent works
keep the current draw. In Pi, `/rdd off` and `/rdd on` pause and resume
sampling. [Pi](pi.md) · [OpenCode](opencode.md)

## 6. Claude Code subagents and recovery

```sh
rdd integrate claude enable
```

This adds a request module and two hooks to your Claude Code user
settings. They stay native until a profile turns them on: a draw before
each request you submit, a pool for new subagents, a chance of recovery
guidance after a failed build or test, or any of these. Open a new
Claude Code session afterwards.
[Claude Code profile](agents.md#claude-code-delegation)

## 7. Watch the draws

```sh
rdd watch
```

Run it in a spare pane next to your agents. It replays each committed
draw on its instrument and lists recent decisions with their state.
[Observer](observe.md)

## 8. Profiles

Each integration reads `rdd.json` beside the agent's own configuration at
every draw, so edits apply without reinstalling. Without one, RDD keeps
the current model and leaves subagents and recovery native.

| Field | Pi | OpenCode | Claude Code | Meaning |
| --- | --- | --- | --- | --- |
| `models` | yes | yes | yes | Authorized models and optional efforts (Claude Code: aliases, no `provider`) |
| `min_interval_seconds` | yes | yes | — | Hold a draw across requests for this long |
| `draw_every_requests` | yes | yes | — | Draw at every Nth request; `0` draws once per session |
| `strategies` | yes | yes | — | Your own strategy cards, drawn independently |
| `strategy_deck` | yes | yes | — | Deal the strategy cards without repeats |
| `requests` | — | — | yes | `sample` draws before each request you submit |
| `delegation` | — | yes | yes | `recursive` draws for each new subagent |
| `redraw_after_seconds` | — | yes | — | Redraw a long request at the next tool boundary |
| `recovery_chance` | — | — | yes | Share of eligible failures that draw recovery guidance |

| Agent | Profile path |
| --- | --- |
| Pi | `~/.pi/agent/rdd.json` (or `$PI_CODING_AGENT_DIR`) |
| OpenCode | `~/.config/opencode/rdd.json` (or `$OPENCODE_CONFIG_DIR`, `$XDG_CONFIG_HOME/opencode`) |
| Claude Code | `~/.claude/rdd.json` (or `$CLAUDE_CONFIG_DIR`) |

Keep profiles in your user configuration. `rdd integrate claude
--settings PATH` reads the profile beside that settings file, so install
into your user settings rather than a project's.

## 9. Troubleshooting

- **`rdd integrate <agent> status`** reports whether the integration is
  installed, whether it comes from another RDD build, and whether the
  profile is valid.
- **A draw cannot be applied.** The request runs with the agent's own
  settings. Pi and OpenCode record it as `unmanaged`, and Pi shows the
  reason in its footer. The Claude Code hooks stay native and print the
  error to the hook's stderr.
- **Nothing appears in `rdd watch`.** The pane needs the same state
  directory as the agents: `RDD_STATE_DIR` (an absolute path), or the
  [platform default](observe.md#records). `RDD_JOURNAL=off` disables
  recording. Recovery claims live in its `recovery/` subdirectory.
- **`--manual` refuses to start.** It needs an interactive terminal on
  stdin and stderr.

## 10. Pause, disable, and remove

| | Pause | Remove |
| --- | --- | --- |
| Pi | `/rdd off` in the session | `rdd integrate pi disable` |
| OpenCode | — | `rdd integrate opencode disable` |
| Claude Code | delete or rename `rdd.json` | `rdd integrate claude disable` |

Removal deletes only RDD's own extension, plugin, or hooks. Your settings
and profiles stay. Restart an open Pi or OpenCode session afterwards. To
remove RDD itself, disable its integrations first, then run `cargo
uninstall roulette-driven-development` and delete its state directory.
