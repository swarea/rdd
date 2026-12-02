# Pi request sampling

With Pi installed and configured, enable the RDD extension and open Pi.
[Compatibility](agents.md#compatibility) lists the versions exercised.

```sh
rdd integrate pi install
pi
```

Use `/rdd on` to receive a draw before each independent request submitted
while idle. Its native conversation, terminal, tools, and provider
configuration stay in use. Tool calls, retries, steering, and queued
follow-ups use the current settings. RDD also adds strategy guidance for
the request. The Pi footer shows the latest model, effort, and strategy
after Pi reports the selected settings. Pi may still adjust them to
provider limits when it sends the request.

In Pi, use `/rdd` for status, `/rdd off` to pause, or `/rdd once` to
sample one independent request and then turn sampling off. Controls
take effect at the next independent request. Add `--save` to `on` or
`off` to remember the preference when resuming that session file.
`/rdd profile NAME` switches the session to `rdd.NAME.json`; see
[Named profiles](getting-started.md#named-profiles).
New and forked sessions start from the installation default. Native
model and thinking controls remain available. Turning sampling off
leaves Pi's current settings in place.

Use `/rdd once --restore` for a temporary configuration. Pi keeps the
draw across continuations and attempts restoration after the request
settles, including after cancellation. Restoration requires the earlier
settings to remain available. A later native model or thinking selection
has priority. A failed restoration is reported as unmanaged.

## Commitment

The footer shows what RDD holds for the current request.

| Footer | Meaning |
| --- | --- |
| `RDD · provider/model · level · Strategy` | A fresh draw that Pi reports as configured |
| `RDD · held · …` | A draw kept within the minimum interval |
| `RDD · native override · Strategy` | A model or thinking selection made after the draw stays in place until the next draw. The strategy still applies |
| `RDD · mismatch · …` | Pi recorded a response that used settings other than the drawn ones |
| `RDD unmanaged. …` | The draw or its settings could not be applied. Pi runs the request with its current settings and no RDD guidance |

Pi reports each selection's model or level but not who made it. A `/model`
choice, the model cycle key, and another extension's setter look the same.
RDD therefore treats every native selection after a draw as an explicit
override. A held draw that drifted without any selection is restored before
the request. The mismatch check compares the provider, model, and Pi
thinking level that Pi records on each response. Provider-side
substitution after dispatch is outside that record.

## Configure

By default, RDD keeps the current model and draws among its supported
thinking levels. To authorize a specific model pool, put an `rdd.json`
file in Pi's user agent directory.

```json
{
  "models": [
    { "provider": "my-provider", "model": "model-a", "efforts": ["low", "medium"] },
    { "provider": "my-provider", "model": "model-b" }
  ],
  "min_interval_seconds": 0
}
```

Use exact provider and model identifiers from your Pi setup. A draw chooses
a model uniformly, then a thinking level from that model. Omit `efforts`
to use its full Pi catalog. The model pool must also fit any active Pi
model scope. Unavailable choices cause RDD to report an error and leave
the request to Pi. The profile is read at each independent submission.

Add `strategies` to use your own strategy cards and `strategy_deck` to deal
them without repeats. See [strategy cards and decks](interaction.md#strategy-cards-and-decks).

Set `draw_every_requests` to draw at every Nth independent request
instead of every one, or to `0` to draw once per session. With both this
and `min_interval_seconds`, a draw is held while either rule holds it.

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

Set a positive `min_interval_seconds` to retain a draw across requests.
After the interval elapses, the next independent request may draw again.
A held draw ends early when the profile or the active model scope no longer
authorizes it. An invalid profile leaves the request unmanaged.
Elapsed time is local to the current Pi session in this process. Nothing
wakes up or interrupts an active request. A fresh session or history
branch starts with a fresh draw at its next independent submission.

The integration uses Pi's root request boundary. Delegation initiated by
other Pi extensions stays with those extensions.

## Manage

```sh
rdd integrate pi status
rdd integrate pi disable
```

Status also checks the profile and reports an extension installed by
another RDD build.

Fresh installs start inactive. `enable` opts in to sampling by default,
and `install --manual` sets the default back to inactive. Plain `install`
preserves an existing installation's default, including older installs.
The installer writes `extensions/rdd.ts` to Pi's agent directory and
leaves `settings.json` and your profile intact. It uses
`PI_CODING_AGENT_DIR` or defaults to `~/.pi/agent`. Pass
`--agent-dir /path` to RDD if you launch Pi with that directory. Re-run
install after moving the RDD binary or updating RDD. Restart Pi or use
`/reload` after installing or removing the extension. Pi's
`--no-extensions` flag starts a session with extension discovery turned off.

[Pi extension API](https://docs.pi.dev/latest/extensions) ·
[Pi model configuration](https://docs.pi.dev/latest/models)
