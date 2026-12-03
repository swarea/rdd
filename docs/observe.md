# Watch decisions

Open a spare terminal pane and run:

```sh
rdd watch
```

Integrated agents keep working in their own terminals. Each fresh draw
from Codex, Pi, OpenCode, and Claude Code requests, OpenCode timed redraws, OpenCode and
Claude Code subagents, Claude Code recovery, and `rdd run` appears in the pane through its instrument: reels for model,
effort, and strategy, and for recovery a percentile die followed by the
wheel when the die calls for an intervention. The instrument replays the
committed outcome. It does not draw again, and the agent never waits for
it. Each agent session gets its own lane (`rdd run` launches of one
agent share one), so draws from several sessions
animate side by side when the pane is wide enough, up to four lanes. When
one session draws again before its lane settles, only its newest draw
plays next. A dealt strategy card appears after the reels of the same
decision. An effort chosen on a Galton board falls once the model reel
settles, along the path the journal recorded, and a pooled strategy is
shown as its pool with the capsules left before the draw. A pooled
model is shown first, as its pool, and a weighted model or strategy on
a wheel in proportion; the model then stays still beside the effort and
strategy drawn for it. When a request
keeps its model and draws only the effort or the strategy, the lane shows
just the new instrument, headed by the settings it joins.

A walk effort is replayed as a coin over the effort the walk stood on,
then the marker moving one place along the model's efforts, or bumping
against the end and staying. The coin's face and the starting effort are
the ones the journal recorded. A renewal gate is a percentile die: a face
at or under the redraw chance redraws, and anything higher keeps the
draw. When it keeps, the die is all that plays, with the kept settings
beneath it, and the record's state is `held`; when it redraws, the new
draw's instruments follow. A redraw is a new draw, so it can land on the
model already in use, which then continues its walk. A recorded Galton
path, walk step, pool, or gate face that does not agree with the recorded
selection is shown as an ordinary reel instead.

The history lists recent decisions with their host, session, state, and
selection. In a narrow pane, it abbreviates the context to leave room
for the model, effort, and strategy. Ordinary held requests, native overrides, and unmanaged
requests appear there without motion. A held record with a renewal roll
also plays its die in the lane. An override, unmanaged request, or explicit
native transition such as Pi restoration clears that session's instrument.
A settled instrument can outlast the request that produced it. Late
asynchronous events remain available in history.

- **Up / Down** selects a history entry. **Enter** opens its instrument
  replay or shows the recorded settings for a decision without motion.
  Live lanes keep tracking decisions in the background. **Esc** returns
  to the live view.
- **Tab / Shift-Tab** focuses a live lane. The focused lane stays in view
  when others do not fit. **Enter / Space** settles that lane's motion, or
  all lanes when none is focused.
- **q** closes the observer. **Esc** also closes it from the live view
  when history has no selection.

`--focus` shows only the newest lane at full width, and `--host pi` (or
`opencode`, `claude`, `codex`) limits the pane to one agent.
`--no-animation` shows the settled result immediately, including when
you select a decision from history.
`rdd watch --json` streams new records as JSON lines for scripts, with the
same `--host` filter.

## States

| State in records | Shown as | Meaning |
| --- | --- | --- |
| `requested` | requested | Passed to the host as launch options or tool input |
| `configured` | configured | The host reported the drawn settings as set (Pi, OpenCode) |
| `held` | held | The integration reused its earlier decision; with a renewal gate, the gate decided to keep it |
| `overridden` | override | A native selection replaced the drawn settings |
| `native` | native | The session paused RDD or restored its earlier native settings |
| `advised` | advised | Recovery guidance was sent to the agent |
| `declined` | no action | The recovery die did not activate, or the wheel landed on Continue |
| `limited` | limited | The recovery die activated, but the session's cooldown or limit held the wheel back |
| `unmanaged` | unmanaged | The settings could not be requested or confirmed, and the host continued |

A requested or configured setting is not proof of the provider's final
request parameters.

## Records

Decisions are appended to `decisions.jsonl` in RDD's state directory:
`$XDG_STATE_HOME/rdd` or `~/.local/state/rdd` on Linux,
`~/Library/Application Support/rdd` on macOS, and `%LOCALAPPDATA%\rdd` on
Windows. Set `RDD_STATE_DIR` to an absolute path to use another directory,
or `RDD_JOURNAL=off` to stop recording.

A record holds the host, session and parent identifiers, the event, the
state, the presented candidates with the selected index, the exact
selected identifiers, and the seed and fingerprint when available. Prompts,
task text, tool content, and credentials are not recorded. The file is
replaced by a fresh one after 256 KiB, keeping one previous file.

Producers wait up to 750 ms for the journal lock. If recording fails, the
agent request continues. Treat journal counts as observed decisions when
analyzing an experiment. Compare them with the expected request count
or provider observations when completeness matters.
