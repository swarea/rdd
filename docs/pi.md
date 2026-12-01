# Pi request sampling

With Pi installed and configured, enable the RDD extension and open Pi.
The integration was exercised on Pi 1.7.0.

```sh
rdd integrate pi enable
pi
```

Pi receives one automatic draw before each independent request submitted
while idle. Its native conversation, terminal, tools, and provider
configuration stay in use. Tool calls, retries, steering, and queued
follow-ups use the current settings. RDD also adds strategy guidance for
the request. The Pi footer shows the latest model, effort, and strategy
after Pi reports the selected settings. Pi can resolve provider limits
again at dispatch.

In Pi, use `/rdd` for status and `/rdd off` or `/rdd on` to change sampling
for the current Pi process. Native model and thinking controls remain
available. A fresh draw can replace those settings at the next eligible
request.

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

Set a positive `min_interval_seconds` to retain a draw across requests.
After the interval elapses, the next independent request may draw again.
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

The installer writes `extensions/rdd.ts` to Pi's agent directory and
leaves `settings.json` and your profile intact. It uses
`PI_CODING_AGENT_DIR` or defaults to `~/.pi/agent`. Pass
`--agent-dir /path` to RDD if you launch Pi with that directory. Re-run
enable after moving the RDD binary or updating RDD. Restart Pi or use
`/reload` after installing or removing the extension. Pi's
`--no-extensions` flag starts a session with extension discovery turned off.

[Pi extension API](https://docs.pi.dev/latest/extensions) ·
[Pi model configuration](https://docs.pi.dev/latest/models)
