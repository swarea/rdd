# Native agent execution

Nominate agents explicitly. RDD checks that every nominated executable is
on PATH and stops if a required catalog is unavailable. Each agent gets
equal odds regardless of catalog size. When launching the agent, RDD keeps the
current directory and environment. Unix replaces RDD with the agent in
the same process. Windows starts the agent with inherited streams and
returns its exit status.

| Agent | Model and effort | How strategy reaches the agent |
| --- | --- | --- |
| Codex | The local app server advertises picker-visible models and model-specific efforts. RDD sends the selected identifiers as startup overrides. | Appended to the supplied task in the native prompt. |
| Claude Code | Inherits the agent’s settings or samples explicitly supplied model IDs. An explicit effort requires a single model. | Appended to the default system prompt using the agent’s additive option. |
| OpenCode 2 | Inherits the agent’s settings or samples explicitly supplied `provider/model` IDs. Effort is inherited. Interactive mode uses `opencode mini`. | Appended to the supplied task in the native prompt. |

[Pi](pi.md) and [OpenCode](opencode.md) can also draw inside an open native
session before each independent request.

A harness can use more than one provider. A Codex draw uses the configured
provider or an explicit `model_provider` config override. An OpenCode model
ID identifies its provider separately from the OpenCode harness. Claude Code
uses its configured provider. RDD uses each host’s existing authentication.

```sh
rdd run claude --model sonnet --effort high
rdd run opencode --model provider/model --prompt 'Explain the build'
rdd run codex --headless --prompt 'Explain the build' -- --sandbox read-only --json
```

Supply one `--model` to fix the model or repeat it to supply a candidate
list. Codex requires those IDs to appear in its catalog. An explicit Codex
effort filters the catalog to models that advertise it. Claude Code and
OpenCode accept user-supplied candidates and validate availability at
execution. A configured candidate or an advertised model still depends on
host access. RDD reports the configuration it requests before handoff.

Use `--headless` for Codex `exec`, Claude Code `--print`, or OpenCode `run`.
Codex and OpenCode require a task in `--prompt` so RDD can include the selected
strategy. Interactive Claude Code can start before a task is entered.

## Experimental Codex sessions

```sh
rdd catalog codex
rdd catalog codex --json -- --config 'model_provider="my_provider"'
rdd codex-live --model MODEL_A --model MODEL_B
rdd codex-live --model MODEL_A --effort medium --resume SESSION_UUID
rdd codex-live --model MODEL_A --model MODEL_B --every 3 --min-interval 600
rdd codex-live --model MODEL_A --model MODEL_B --once
rdd codex-live --model MODEL_A --model MODEL_B --every 0 --effort-draws every_request
```

`catalog` lists native picker-visible model IDs and reasoning efforts
without submitting a task. Use the same native configuration overrides
for catalog discovery and launch. Advertised models still depend on
provider access at execution.

`rdd run --strategy direct` fixes the built-in Direct strategy independently
of model and effort selection. Use the same strategy when replaying a preview.

`codex-live` launches the ordinary Codex TUI and a private App Server
connected over local sockets in a directory only the current user can
open: Unix domain sockets on Linux and macOS, and AF_UNIX sockets on
Windows 10 1803 and later, where the directory carries the owner-only
access list Codex itself requires. The experimental transport requires
Codex 0.172.0 or 0.173.0. It starts a new conversation, or resumes a
saved conversation by UUID. On Windows, App Server runs in a hidden
console of its own and each native process runs in a job that
ends with the bridge, including when the bridge is killed; the resume
command RDD prints is quoted for PowerShell. Launch without `codex-live` for a native
session without request sampling.

RDD changes model and effort on new user turns in the default
collaboration mode, including the same settings in its collaboration
payload. A changed native model or effort takes priority for as long as the draw
it replaced would have held, and always for at least the next request. Plan mode, steering, tool continuations, and interruptions use
Codex's own handling. Codex keeps its authentication, tool permissions
and approval prompts. App Server traffic stays in memory, and the
journal records only RDD decision metadata.

By default every new user turn draws. `--every N` keeps a draw for N
accepted requests of the thread, and `--every 0` keeps it for the whole
conversation. `--min-interval SECONDS` keeps it for at least that long.
As in Claude Code profiles, a draw is kept while either rule holds it,
and only while the provider still advertises it. `--effort-draws
every_request` keeps the held model but draws its effort again at every
turn, by `--effort-policy`. Use `--effort-every N` to keep each effort
for N accepted user requests while its model is held. A model draw
starts a new effort commitment. If its reasoning effort disappears
from the catalog, RDD refreshes it early. `--capsules N` after a `--model` gives that model N capsules (1 to 12),
which weight its independent draws, and `--model-deck` deals models from
a finite pool of those capsules for each conversation, refilled when
empty; a capsule is spent only when Codex accepts the draw, as in Pi and
OpenCode ([model pools](interaction.md#model-pools)).
`--redraw-chance PERCENT` gives draws a
random length: once the fixed rules no longer hold a draw, each request
redraws it with that chance and otherwise keeps it
([random lifetimes](interaction.md#random-lifetimes)). A draw becomes the
thread's commitment only when Codex accepts the turn, and a native model
or effort change ends it.

Codex keeps a turn's model and effort as the thread's settings, and the
TUI shows them as current. After a draw, the TUI therefore shows the
drawn settings, and they remain the conversation's settings after the
bridge closes. `--once` samples only the first request the bridge
manages, across all its conversations, so a later fork is not sampled.
When that request completes, whether it finished or was interrupted,
RDD sets the conversation back to the settings in effect before the
draw through App Server's thread settings, without another model
request, and records the restoration once App Server reports those
settings. It does not if they were changed natively during the request.
When the earlier pair had no explicit effort, which App Server cannot
restore, or the restoration is refused, the next request restores it
instead, provided the provider still advertises it. Later requests are
left to Codex.

### Save a bridge profile

Use `rdd catalog codex` to find model IDs, with the same native options
you plan to pass to the bridge.

```sh
rdd configure codex --profile walk
rdd configure codex --list
rdd codex-live --profile walk
rdd codex-live --profile walk --resume SESSION_UUID
```

The profile is `rdd.walk.json` in the Codex subdirectory of RDD's
[user configuration directory](interaction.md#presentation). Use
`--config-dir PATH` on both commands to choose another absolute directory.
`rdd configure codex --show --profile walk` shows the authorized model
pool and sampling policy. The default filename is `rdd.json`, selected
with `--profile default`.

```json
{
  "models": [{ "model": "MODEL_A", "capsules": 2 }, { "model": "MODEL_B" }],
  "model_deck": true,
  "effort_policy": "walk",
  "draw_every_requests": 3,
  "effort_every_requests": 2
}
```

A bridge takes its settings from one profile or from explicit sampling
flags. Native options after `--` still determine the provider and other
Codex settings. The bridge checks its candidates against the catalog
for each conversation's provider. It reads the RDD profile on launch.
After exit, the suggested resume command spells out the sampling
options so it repeats the bridge's authorization even if the profile
changes. Selecting a profile explicitly on resume uses its current
contents. A fresh bridge starts a fresh commitment, pool, and walk for
the resumed conversation.

### Control a running bridge

```sh
rdd codex-live control                     # every open conversation
rdd codex-live control off                 # the only open conversation
rdd codex-live control --thread UUID once
```

From another terminal, `off` keeps a conversation's native settings,
`on` enables sampling under the launch policy, `once` samples its next request and then
restores the earlier settings as `--once` does, and `default` returns to
the launch options. A change applies from the conversation's next new
request; a running request, its tools, and approvals continue as they
are. Without `--thread`, a change applies only when one bridge with one
conversation is running. A change is refused when the named conversation
is open in two bridges, and a bridge that does not answer is reported
rather than passed over. The launch option `--once` samples one request
for the whole bridge; `control once` arms one request of one
conversation. `--json` prints the bridge's answer. Each bridge listens on a
socket in its private temporary directory and registers it in RDD's
state directory (`RDD_STATE_DIR`) while it runs. Pausing leaves the
settings Codex last adopted, which after a draw are the drawn ones.

Each thread uses the catalog for its reported provider. Wait for the
native TUI to finish opening the thread. While a catalog is unavailable
or still being refreshed, RDD forwards the request with native settings.
The bridge closes on disconnect. When the TUI exits, RDD prints the
`codex-live` command that resumes the conversation through a fresh
bridge. The reconnect command Codex prints names the bridge's private
socket, which closes with it.

## Requests in a saved conversation

```sh
rdd run codex --resume "$session_id" --prompt 'Review the next change'
rdd run claude --resume "$session_id" --model sonnet --model haiku --prompt 'Summarize the decision'
```

Use the native session UUID and wait for the preceding request to finish.
For Codex, the UUID appears in headless output as `session id` or in the
`thread.started` JSON event. For Claude Code, look for `session_id` in
`--output-format json` or the `init` event in verbose stream JSON. RDD
resolves a draw before calling `codex exec resume` or `claude --print --resume`
with the original conversation ID and the new prompt. Keep using the
same working directory and native account configuration.

Each invocation authorizes one automatic draw, or one accepted proposal
with `--manual`. A seed reproduces the selection with an identical
catalog. Running the command again submits a new request. For retries
that should keep the previous draw, reuse the same catalog and seed.
You can also fix the earlier model and effort while sampling strategy
again. Use `--dry-run` to preview a proposal without sending the prompt.

The host continues its internal model calls and tools after handoff. An
already open native session, its queued messages, and in-flight steering
remain under host control. RDD reports the model and effort it requests.
Codex lists the resolved request settings in its text preamble. Claude
Code reports the effective model in stream JSON and can expose resolved
effort in hook events. Model availability, substitutions, and explicit
user overrides remain host behavior. Strategy is guidance for the
current request. Switching models may affect prompt-cache reuse and
context limits. RDD keeps the saved conversation and lets the host
handle its context.

## Claude Code delegation

Use `--delegation inherit` with an explicit Claude Code model pool to
request that children use the selected model. An explicit RDD effort
also applies through Claude Code's effort environment override. RDD
sets these options for this invocation. With the default `native`
setting, Claude Code uses its normal delegation policy and installed hooks.

For independent draws, install RDD's Claude Code hooks and describe the
pool in a profile.

```sh
rdd integrate claude install
```

The installer writes a small request module (a Claude Code plugin) beside
your settings, lists it in the settings' `CLAUDE_CODE_PLUGIN_DIRS`, and
adds one subagent handler and one recovery handler to your user settings (`$CLAUDE_CONFIG_DIR/settings.json` or
`~/.claude/settings.json`, or `--settings /path`). Re-running it replaces
them, and `disable` removes the module and its two handlers. `status` reports the
handlers and the profile. Other settings and hooks stay as they are. The
hooks read `rdd.json` next to the settings file at each event, so changes
apply without a reinstall. The subagent and recovery hooks each have
their own switches. `enable` is an alias for `install` for Claude Code.

```json
{
  "requests": "sample",
  "delegation": "recursive",
  "models": [
    { "model": "haiku", "efforts": ["low"] },
    { "model": "sonnet", "efforts": ["medium", "high"] }
  ],
  "recovery_chance": 50
}
```

Use `/rdd` to inspect root request sampling, `/rdd on` to enable it in
this conversation, or `/rdd once` to sample the next request and then turn
it off. `/rdd off` pauses root sampling. `/rdd pause` suspends RDD
request sampling, delegation, and recovery for this conversation.
`/rdd default` restores the profile. `/rdd profile NAME` uses
`rdd.NAME.json` for this conversation, including its subagent and recovery
hooks; see [Named profiles](getting-started.md#named-profiles). Session
overrides reset on a new or resumed conversation.
`"requests": "sample"` enables root sampling by default.

The module passes the selected model and effort at each model step of a
root turn, including steps after tools. The status line shows the request
while it runs. Claude Code's own model indicator continues to show the
session model. Set `draw_every_requests` to reuse a draw for N independent
requests, or `0` to hold for the conversation. A positive
`min_interval_seconds` also retains the draw while the interval lasts.
A native model or effort selection can take over a held draw until the
next fresh draw. When Claude Code supplies a different model within the
same turn, the module lets the native step proceed.

`models` accepts aliases and exact native identifiers for root sampling.
Recursive delegation uses only the Agent tool's aliases (see
[compatibility](#compatibility)). RDD reads Claude Code's effective
`maxEffortLevel` and excludes explicit root efforts above a recognized
limit. A model without `efforts` keeps native effort resolution. Claude
Code resolves aliases, model access, and model-specific effort limits at
execution.

Set `"request_strategies": true` to draw a strategy for each sampled root
request as well. The module draws when an idle conversation accepts a
prompt and sends the strategy's guidance with that prompt as context the
transcript does not show. The same draw then sets the turn's model and
effort. Subagents receive their prompts through the Agent tool, so the
guidance stays with the root request. A prompt delivered into a running
turn keeps that turn's draw and adds no guidance. Guidance follows
prompts you submit at the terminal, through Remote Control, or through
the SDK. A turn started by a background-task notification, a scheduled
task, or another session draws model and effort only and leaves the deck
as it was. A held draw sends its
strategy again with each request it covers, with the card's current
guidance. If the held draw has no card, because a notification started
it, or its card left the profile, the next prompt you submit gets a new
card and keeps the model and effort. `"strategy_draws": "every_request"`
deals a new card for every prompt even while `draw_every_requests` or
`min_interval_seconds` holds the model, and `"effort_draws":
"every_request"` draws the held model's effort again for every prompt,
under the native effort limit. `strategies` replaces the
built-in cards and `strategy_deck` deals them without repeats within a
conversation, as for Pi and OpenCode. A card leaves the deck once its
guidance reaches a model request, even if you then cancel that request;
a prompt cancelled or refused before any model request leaves the deck
as it was and records nothing. An interrupted prompt keeps its card in
the transcript, so the next prompt can carry two; the guidance asks the
model to follow only the last, which is the current one. A root turn whose prompt the module
did not see at submission draws model and effort only, and the journal
records a strategy only for a request that carried its guidance, also
when a native model choice then overrides the draw.
`recovery_chance` enables the
[recovery hook](interaction.md#claude-code-recovery-hook) for that share of
eligible failures and defaults to 0.

To configure the subagent hook by hand instead, add a synchronous handler
to the Claude Code settings scope where you want it enabled. Use the absolute path to your
RDD executable and merge the handler into existing hooks.

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Agent",
        "hooks": [
          {
            "type": "command",
            "command": "/path/to/rdd hook claude-delegate --candidate haiku/low --candidate sonnet/medium --candidate sonnet/high",
            "timeout": 5
          }
        ]
      }
    ]
  }
}
```

The hook samples among the configured aliases, then among the explicit
efforts for the selected alias. A model-only candidate preserves the
incoming Agent tool's effort if it has one. With no incoming effort,
Claude Code resolves it from its native precedence rules, which may
include the role definition or session effort. Choose pairs available to your account
and provider. Claude Code resolves aliases, enforces availability and
effort limits, and retains the tool's permission checks and role and
task input. A host-wide effort override can take precedence. Model
inheritance takes precedence over the hook when native force is enabled.
Remove the handler to disable recursive draws.

This applies to new `Agent` tool calls with a recognized role-and-prompt
shape, including nested calls delivered through that hook. `SendMessage`
resumes an existing child through Claude Code. Forks, team launches,
external processes, and unfamiliar tool input are outside this hook.
Identical deliveries with the same session, parent, tool-use ID, and
candidate pool yield the same settings. A new tool-use ID is a new
draw. No RDD prompt, animation, or shared state is involved. Claude
Code's own depth and concurrency limits continue to apply.

Version requirements are listed under [compatibility](#compatibility).
Use Claude Code's
`/tasks` to inspect a running child's model and effort where available.
See [Claude Code subagents](https://code.claude.com/docs/en/sub-agents)
and [Claude Code hooks](https://code.claude.com/docs/en/hooks).

## Compatibility

Each agent names its reasoning setting differently and decides which
values a model accepts. RDD keeps each agent's own identifiers and draws
only among values the agent reports or accepts. Levels with the same name
are not equivalent across agents or models: `high` on one model does not
mean the same reasoning budget, cost, or latency as `high` on another.

| Agent | Candidate discovery | Interface requirement |
| --- | --- | --- |
| Codex | Picker-visible models and per-model reasoning efforts from App Server `model/list` | The experimental live bridge requires 0.172.0 or 0.173.0 |
| Claude Code | Explicit aliases or IDs and the effective effort cap for requests. Delegation uses the Agent tool's aliases and its `low` to `max` effort scale | Model forcing from 2.1.257 and per-subagent effort from 2.1.292 |
| OpenCode | Picker-visible models and provider-specific variants | OpenCode 2 plugin API |
| Pi | The session's model registry and supported thinking levels | Pi 1.7.0 requires Node.js 22.19 or later |

**Native verification.** Versions below were exercised in Linux under WSL
unless a row names Windows 11. CI builds and tests RDD on macOS. Native
macOS agent and interactive terminal behavior still need direct verification.

| Agent | Tested versions and boundaries |
| --- | --- |
| Codex | 0.172.0 with a real provider for startup and saved-session requests. 0.172.0 and 0.173.0 against a loopback provider for the live TUI, tool continuation, cancellation, holds, restoration, and live control. 0.173.0 also covered forks, Galton and walk efforts, random lifetimes, named profiles and resume, and separate reasoning-effort holds. On Windows 11, 0.173.0 in ConPTY covered sampling, restoration, approval and tool continuation, interruption, resume, and process cleanup. |
| Claude Code | 2.1.330 with a real provider for startup, saved-session requests, recovery, and delegation. Request modules and tool continuations ran with 2.1.333 against a real provider and 2.1.330 against a loopback provider. With 2.1.331, a loopback provider covered pause, named profiles, model pools, walk efforts, and random lifetimes. 2.1.335 matched the journaled models for both renewal outcomes and the journaled guidance for fixed strategy holds at the loopback provider. On Windows 11, 2.1.331 request sampling matched the fixture provider's model across 12 requests in one session, including renewal keeps and redraws. |
| OpenCode | 2.4.1 against a loopback provider for headless and TUI requests, session controls, named profiles, model pools, separate effort walks per session, and fixed strategy holds with provider-observed guidance. On Linux and Windows 11, 12 requests per session exercised random lifetimes and matched the journaled model at the provider, including both renewal outcomes. |
| Pi | 1.7.0 against a loopback provider for TUI and RPC requests, saved activation, one-request restoration, profiles, model pools, walk efforts, random lifetimes, and fixed strategy holds with provider-observed guidance. On Windows 11 with Node.js 24.23, RPC requests matched the fixture provider's thinking levels. |

The Windows Pi, OpenCode, and Claude Code fixtures used scratch paths with
spaces and Hangul. Fixture observations establish the settings received
by the loopback provider.

The experimental Codex bridge checks its supported versions at launch.
The Pi, OpenCode, and Claude Code integrations validate the settings at
the request boundary. A changed interface can leave a request unmanaged
or cause the profile to be refused. Pi and OpenCode
profiles are checked against the models and levels the agent currently
reports. If a requested candidate is outside that catalog, RDD reports
the request as unmanaged. The Claude Code SDK exposes the picker catalog
for a session it launches. The request module runs in an existing native
conversation, where there is no equivalent model-list method. RDD never
substitutes a similar value.

## Native options

For a fixed agent, pass supported native startup options after `--`. Put
RDD options, including task and model selection, before that separator.

- Codex accepts `--config`, `--cd`, `--sandbox`, `--ask-for-approval`,
  `--add-dir`, `--image`, feature overrides, and mode-specific output or
  presentation options. Discovery also receives `--config`, `--cd`, and
  feature overrides. An explicit `model_provider` also scopes the App
  Server model list when given as a simple provider ID.
  `--ask-for-approval` is interactive. For headless launches,
  pass native settings with `--config`. Use the ordinary CLI for a remote endpoint
  or a named profile whose catalog RDD cannot resolve.
- Claude Code accepts `--settings`, `--setting-sources`, `--permission-mode`,
  tool options, `--add-dir`, and print options. A supplied
  `--append-system-prompt` is kept alongside the strategy.
- OpenCode accepts `--standalone`, `--agent`, and headless output and
  attachment options.

The launcher rejects native model, effort, continuation, and subcommand
arguments. Use RDD's explicit `--resume` for supported saved conversations.
For a mixed pool, keep native settings in each agent’s own configuration
and use the common RDD options on the command line.

[Codex App Server](https://developers.openai.com/codex/app-server) ·
[Claude Code CLI](https://code.claude.com/docs/en/cli-reference) ·
[OpenCode CLI](https://opencode.ai/docs/cli/)

[Manual review and Claude Code recovery](interaction.md)
