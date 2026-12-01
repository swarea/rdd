# OpenCode request sampling

With OpenCode 2 installed and configured, enable the RDD plugin and open
OpenCode. [Compatibility](agents.md#compatibility) lists the versions exercised.

```sh
rdd integrate opencode enable
opencode
```

RDD draws before each independent request submitted to an idle session.
The plugin switches the session's model and variant through OpenCode's own
session API, confirms the stored settings, and adds strategy guidance to
every model call in that run. Tool continuations, retries, and input
queued or steered into a running session keep the current draw. Title and
compaction requests stay with OpenCode. The TUI shows the drawn model and
variant in its prompt footer.

Use `rdd watch` to see each draw and its state. The plugin has no footer
of its own. Disable the plugin and restart OpenCode to pause sampling.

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
subagent session from the same pool. The child draws once before its first
run. A resumed child keeps its settings. With `native`, subagents use
OpenCode's own model resolution.

Add `strategies` to use your own strategy cards and `strategy_deck` to deal
them without repeats. See [strategy cards and decks](interaction.md#strategy-cards-and-decks).

Set `draw_every_requests` to draw at every Nth independent request
instead of every one, or to `0` to draw once per session. With both this
and `min_interval_seconds`, a draw is held while either rule holds it.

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

The installer writes `plugins/rdd.ts` to OpenCode's user config directory:
`OPENCODE_CONFIG_DIR`, `$XDG_CONFIG_HOME/opencode`, or `~/.config/opencode`.
Pass `--config-dir /path` if you use another directory. It leaves
`opencode.json`, other plugins, and your profile intact. Re-run enable
after moving or updating RDD.

## Limits

The plugin uses OpenCode 2's plugin API, which is new and marks some hooks
experimental. Two prompts submitted to an idle session before its run
starts are treated as one request. Input from automations and plugins
that tag their prompts is left to OpenCode, but a slash command with a
configured model looks like a user prompt and receives a draw. Each draw is
also visible as a model switch in the session transcript.

[OpenCode plugins](https://opencode.ai/docs/plugins/) ·
[OpenCode models](https://opencode.ai/docs/models)
