# OpenCode request sampling

With OpenCode 2 installed and configured, enable the RDD plugin and open
OpenCode. [Compatibility](agents.md#compatibility) lists the versions exercised.

```sh
rdd integrate opencode install
opencode
```

Use `/rdd-on` to draw before each independent request submitted to the session.
The plugin switches the session's model and variant through OpenCode's own
session API, confirms the stored settings, and adds strategy guidance to
every model call in that run. Tool continuations, retries, and input
queued or steered into a running session keep the current draw. Title and
compaction requests stay with OpenCode. The TUI shows the drawn model and
variant in its prompt footer.

Use `/rdd-off` to pause or `/rdd-once` to draw for the next independent
request only. `/rdd-restore` draws for the next request and, once the
session is idle again, switches back to the model and variant it had
before, unless you chose another during the request or OpenCode no
longer offers them. These commands take effect at the next request boundary
and are local to the native session ID while the plugin is loaded.
`/rdd-profile-NAME` switches the session to `rdd.NAME.json`; see
[Named profiles](getting-started.md#named-profiles).
Disabling leaves the session's stored model and variant in place. Use
`rdd watch` to see each draw and its state.

## Configure

By default, RDD keeps the current model and draws among its variants.
Put an `rdd.json` file in OpenCode's user config directory to authorize a
model pool.

```json
{
  "models": [
    { "provider": "my-provider", "model": "model-a", "efforts": ["low", "high"] },
    { "provider": "my-provider", "model": "model-b" }
  ],
  "min_interval_seconds": 0,
  "delegation": "native"
}
```

`efforts` lists variant IDs, which differ between providers. Omit it to use
all of a model's variants. A model without variants runs at its provider
default. A draw chooses a model uniformly, then a variant of that model.
Unavailable choices leave the request to OpenCode and are recorded as
unmanaged.

Set `delegation` to `recursive` to draw independently for each new
subagent of an active request in the same plugin instance. The child
draws once before its first run. A resumed child keeps its settings.
With `native`, subagents use OpenCode's own model resolution.

Add `strategies` to use your own strategy cards and `strategy_deck` to deal
them without repeats. See [strategy cards and decks](interaction.md#strategy-cards-and-decks).

Set `draw_every_requests` to draw at every Nth independent request
instead of every one, or to `0` to draw once per session. With both this
and `min_interval_seconds`, a draw is held while either rule holds it.
Add `redraw_chance` for a [random lifetime](interaction.md#random-lifetimes)
after the fixed hold. A renew decision can draw the same model again.
See [model pools](interaction.md#model-pools) for weighted models and finite
pools, and [effort policies](interaction.md#galton-efforts) for variant draws.

A held draw re-sends its strategy with the card's current guidance. With
`"strategy_draws": "every_request"`, each request takes a new strategy,
dealt from the deck when there is one, while the model and effort stay
held; `rdd watch` then shows only the new card, headed by the held
settings. A held draw whose card has left the profile gets a new one.

`"effort_draws": "every_request"` keeps the held model but draws its
effort again at every request, among the efforts that model offers then
and by the profile's `effort_policy`. With `"draw_every_requests": 0`,
that holds one model for the session while its effort, and with
`strategy_draws` its strategy, change per request. A native model or
effort choice since the draw stays in place, and `rdd watch` shows only
the new effort, headed by the held model.

Set a positive `min_interval_seconds` to hold a draw across requests in the
same OpenCode process. A model or variant you choose during that interval
stays in place until the next draw. A held draw ends early when the profile
no longer authorizes it. Without an interval, every independent request
draws again, replacing a model chosen with `--model` or in the TUI.

## Timed redraws

Set `redraw_after_seconds` to let a long request change its settings
while it runs. Once a draw has been in effect for that many seconds, the
next finished tool call triggers a fresh draw, and the following model
step uses it. Nothing is interrupted: a running generation, tool, or
build completes under the earlier draw. A request without another tool
call keeps its draw, and the next independent request draws as usual.
Retries keep their settings because they run no tools. A model or variant
you pick during the run stays in place. The policy is off by default, and
`min_interval_seconds` stays a separate rule for independent requests.
`rdd watch` shows each timed redraw as an `interval` event.

## Manage

```sh
rdd integrate opencode status
rdd integrate opencode disable
```

Fresh installs start inactive. `enable` opts in to sampling by default,
and `install --manual` sets the default back to inactive. Plain `install`
preserves an existing installation's default, including older installs.
The installer writes `plugins/rdd.ts` to OpenCode's user config directory:
`OPENCODE_CONFIG_DIR`, `$XDG_CONFIG_HOME/opencode`, or `~/.config/opencode`.
Pass `--config-dir /path` if you use another directory. It leaves
`opencode.json`, other plugins, and your profile intact. Re-run install
after moving or updating RDD.

## Limits

The plugin uses OpenCode 2's plugin API, which is new and marks some hooks
experimental. The live model list contains enabled models from the
providers OpenCode considers available. A configured or unauthenticated
provider can still advertise a model that fails at dispatch. Two prompts
submitted to an idle session before its run
starts are treated as one request. Input from automations and plugins
that tag their prompts is left to OpenCode, but a slash command with a
configured model looks like a user prompt and receives a draw. Each draw is
also visible as a model switch in the session transcript.

[OpenCode plugins](https://opencode.ai/docs/plugins/) ·
[OpenCode models](https://opencode.ai/docs/models)
