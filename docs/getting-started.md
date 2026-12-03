# Getting started

This page goes from a first spin, which needs nothing but RDD, to draws
inside a running agent session.

## 1. Install

Build RDD with Rust 1.88 or later:

```sh
git clone https://github.com/swarea/rdd.git
cd rdd
cargo install --locked --path .
rdd --version
```

This installs `rdd` into Cargo's bin directory. The binary contains the
integration scripts. After upgrading or moving it, re-run
`rdd integrate … install` for each integration you use.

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
rdd presentation --preview   # browse all the instruments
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
rdd integrate pi install
rdd integrate opencode install
```

Open the agent as usual. Use `/rdd on` in Pi or `/rdd-on` in OpenCode.
For one independent request, use `/rdd once` or `/rdd-once`. Once active,
RDD keeps the current model by default and draws its thinking level
or variant and a strategy. Tool calls, retries, and queued input in the
same request keep the draw. OpenCode also offers `/rdd-restore` to sample
one request and restore its earlier settings when idle.
`rdd integrate <pi|opencode> enable` opts in
to sampling by default. [Pi](pi.md) · [OpenCode](opencode.md)

Codex has an [experimental bridge](agents.md#experimental-codex-sessions)
for its native terminal. Use `rdd configure codex --profile NAME` to save
the authorized models and sampling policy for `rdd codex-live --profile NAME`.

## 6. Claude Code subagents and recovery

```sh
rdd integrate claude install
```

This adds a request module and two hooks to your Claude Code user
settings. Put a model pool in `rdd.json` and use `/rdd on` in a new
Claude Code session. The profile can also enable default root sampling,
draws for new subagents, and recovery guidance after a failed build or
test.
[Claude Code profile](agents.md#claude-code-delegation)

## 7. Watch the draws

```sh
rdd watch
```

Run it in a spare pane next to your agents. It replays each committed
draw on its instrument and lists recent decisions with their state.
[Observer](observe.md)

## 8. Profiles

```sh
rdd configure claude          # answer a few questions, review, and write
rdd configure opencode --show # which profile, what it draws, what happens next
rdd configure pi --set 'effort_draws="every_request"'
```

A profile can combine the mechanisms, each optional. This Pi or OpenCode
profile weights two models 2:1, walks the effort one level at a time,
draws a new effort for every request while the model is held, and keeps
each model for four requests on average:

```json
{
  "models": [
    { "provider": "openai", "model": "gpt-6-astra", "capsules": 2 },
    { "provider": "openai", "model": "gpt-6-sol" }
  ],
  "effort_policy": "walk",
  "effort_draws": "every_request",
  "redraw_chance": 25
}
```

Add `"model_deck": true` to deal the two models from a finite pool of
three capsules instead of weighting them, and `"draw_every_requests": 3`
to hold each draw at least three requests before the gate applies.
[Interaction](interaction.md#walk-efforts) explains walks and random
lifetimes.

`rdd configure` asks for the candidate models and their efforts, their
capsules and whether they form a finite pool, how efforts are chosen, how long a draw holds, whether effort and strategy
are drawn again while the model is held, and the strategy mechanism,
then shows the changes and the resulting behavior before it writes
anything. OpenCode lists the models it offers in the configuration
directory given, without a model request, and a long list can be
searched; Pi lists models only inside a session, so you type them as
`provider/model`; Claude Code resolves aliases and exact IDs, and your
access to them, only when it runs. The file stays an ordinary `rdd.json`:
fields the questions do not cover, such as custom strategies, are kept,
a value that would not validate is refused, and the file is replaced in
one step. `--show` describes the profile, the candidates, how draws are
held, what the next request does, and the presentation in effect.
Enter keeps the value in brackets and `-` clears it; choosing a
default removes the field. `--set FIELD=JSON` and `--unset FIELD` edit
without questions. Use the
same `--settings`, `--agent-dir`, or `--config-dir` as `rdd integrate`.

### Named profiles

Keep several configurations side by side as `rdd.<name>.json` beside
`rdd.json`. A name has up to 32 lowercase letters, digits, `-`, or `_`.

```sh
rdd configure pi --profile session-galton           # create or edit one
rdd configure pi --profile fixed --from default     # start from another
rdd configure pi --list                             # each one in a line
```

Every profile uses the same fields and validation as `rdd.json`, and
`--profile` works with `--show`, `--set`, and `--unset`. `--from` never
replaces an existing profile without questions.

A conversation chooses one at its next request boundary, without
affecting other conversations:

| Host | Choose | Return to the default | Lasts |
| --- | --- | --- | --- |
| Pi | `/rdd profile NAME` | `/rdd profile default` | the session; `--save` keeps it with the session file |
| OpenCode | `/rdd-profile-NAME` | `/rdd-profile-default` | the session while OpenCode runs; subagents follow their parent |
| Claude Code | `/rdd profile NAME` | `/rdd profile default` | the conversation while Claude Code runs; its subagent and recovery hooks follow it |

`RDD_PROFILE=NAME` in the environment of a host process applies to every
conversation it starts, as the default a choice overrides. Choosing a
profile ends the current draw, so the next request draws under it. A
chosen profile that is deleted or no longer validates stops RDD for that
conversation, which then runs unmanaged; RDD never falls back to the
default silently. Pi and Claude Code show the reason, Claude Code
journals unmanaged subagents too, and OpenCode records the request as
unmanaged for `rdd watch` without a message of its own. OpenCode registers one command per
profile found when it starts, so restart it to see a new one. Forked,
new, and resumed sessions start from `RDD_PROFILE` or the default, except
a Pi session resumed from a file where the choice was saved.

Each integration reads `rdd.json` beside the agent's own configuration at
sampling boundary, so edits apply without reinstalling. An active Pi or
OpenCode session without a profile keeps its current model. Claude Code
root sampling and delegation require an explicit pool.

| Field | Pi | OpenCode | Claude Code | Meaning |
| --- | --- | --- | --- | --- |
| `models` | yes | yes | yes | Authorized models and optional efforts (Claude Code: no `provider`, Agent tool aliases for recursive delegation) |
| `min_interval_seconds` | yes | yes | yes | Hold a draw across requests for this long |
| `draw_every_requests` | yes | yes | yes | Draw at every Nth request, or once per session with `0` |
| `redraw_chance` | yes | yes | yes | Once the fixed hold lapses, redraw at each later request with this chance in percent, 1 to 99 ([details](interaction.md#random-lifetimes)) |
| `strategies` | yes | yes | yes | Your own strategy cards, drawn independently |
| `strategy_deck` | yes | yes | yes | Deal the strategy cards without repeats |
| `model_deck` | yes | yes | yes | Deal models from a finite pool of their `capsules` ([details](interaction.md#model-pools)) |
| `request_strategies` | — | — | yes | Draw a strategy for each sampled root request |
| `strategy_draws` | yes | yes | yes | `every_request` deals a new card per request while the model is held |
| `strategy_every_requests` | yes | yes | yes | Number of requests to keep a strategy while the model draw holds |
| `effort_every_requests` | yes | yes | yes | Number of requests to keep an effort while the model draw holds |
| `effort_draws` | yes | yes | yes | `every_request` draws a new effort per request while the model is held |
| `requests` | — | — | yes | `sample` draws before each request you submit |
| `delegation` | — | yes | yes | `recursive` draws for each new subagent |
| `redraw_after_seconds` | — | yes | — | Redraw a long request at the next tool boundary |
| `effort_policy` | yes | yes | yes | `galton` favors the middle of each model's ordered efforts ([details](interaction.md#galton-efforts)); `walk` moves one level at a time from the model's last effort ([details](interaction.md#walk-efforts)) |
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
| OpenCode | `/rdd-off` in the session | `rdd integrate opencode disable` |
| Claude Code | `/rdd off` for requests or `/rdd pause` for all RDD activity in the session | `rdd integrate claude disable` |

In Codex, `rdd codex-live control off` pauses the bridge's sampling. A
normal `codex` launch uses the native settings.

Removal deletes only RDD's own extension, plugin, or hooks. Your settings
and profiles stay. Restart an open Pi or OpenCode session afterwards. To
remove RDD itself, disable its integrations first, then run `cargo
uninstall roulette-driven-development` and delete its state directory.
