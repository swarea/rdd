# Proposals and recovery

```sh
rdd spin --manual --seed 42
rdd spin --strategy-wheel --layout focused
rdd wheel --manual --attempts 2
rdd wheel --json --seed 42
```

Automatic operation commits one draw. In manual mode, Enter or Space
reveals a proposal and skips any motion already in progress. In review,
press **A** to accept, **R** to redraw, or **P** to replay the motion of the same proposal.
Press **B** to end the intervention without launching a session, or **Esc**
to cancel with status 130. A proposal can be accepted as soon as it appears.
After three total draws by default, the final proposal remains available for
acceptance, replay, bypass, or cancellation.

Number keys hold the displayed dimensions. Holding Model also holds Agent.
Holding Effort holds Model and Agent. An asterisk marks effective holds.
Fixed and inherited settings stay off the instrument. A redraw excludes the
current proposal and keeps every held identifier. If there is no alternative,
the existing proposal and attempt count stay in place. Scroll the review with
Up and Down in a short pane.

`--layout auto` uses side-by-side reels when they fit. `stacked` uses a
vertical readout and `focused` follows one reel at a time. With
`--strategy-wheel`, the configuration reels settle before a wheel presents
the independently sampled strategy. The two instruments share one proposal
and one acceptance. Changing presentation keeps the draw unchanged.
On wide terminals the settled reels remain visible beside the wheel.
Narrow panes show the same instruments in sequence.

## Presentation

RDD reads presentation preferences from `presentation.json` in the
per-user configuration directory: `$XDG_CONFIG_HOME/rdd` or
`~/.config/rdd` on Linux, `~/Library/Application Support/rdd` on macOS,
and `%APPDATA%\rdd` on Windows. `RDD_PRESENTATION` names another file by
absolute path. The same preferences apply to interactive draws and
`rdd watch`. `rdd presentation` shows which file is in effect and the
settings it produces, and reports an invalid file. `rdd presentation
--preview` opens a gallery with those settings. Use the arrow keys to
browse, Enter or Space to settle the motion or replay the example, and
Esc to close. Add `--tour` to play through once, or `--example NAME` to
open at one example. Its name is its title in lowercase with hyphens,
such as `deck` or `renewal-walk-and-deck`. The gallery shows fixed
examples, including composed draws, using the instruments from `rdd
watch`. Press **g** to compare subcell and conventional graphics in
the gallery without restarting the current example.

```json
{
  "theme": "signal",
  "accent": "amber",
  "speed": "fast",
  "settle_ms": 700,
  "glyphs": "unicode",
  "hints": false
}
```

`theme` sets the colors of the instruments' roles: settled results,
apertures in motion, held settings, and warnings for overridden or
unmanaged settings. `classic` (the default) uses cyan results on the
terminal's colors; `signal` uses red results and blue motion, chosen
to read on light and dark backgrounds, and is still accepted by its
earlier name, `mark`; `terminal`
keeps the terminal's foreground with attributes; `mono` uses attributes
only. `accent` overrides the theme's result color and accepts `cyan`,
`amber`, `magenta`, `terminal`, a 256-color index such as `208`, or a
24-bit color such as `"#ff5f00"`.
The named accents follow the terminal theme. `NO_COLOR` uses
terminal-default colors and keeps the attributes that mark outcomes.
`speed` accepts `slow`, `normal`, `fast`, or `off`. Manual operation
still requires acceptance, and an explicit `--no-animation` takes
priority over the file. `settle_ms` sets the display time after
settling, from 0 to 5000 ms. Omit it for the standalone or observer
default. `glyphs` set to `ascii` draws instruments with ASCII characters
for terminals and fonts without box drawing. If your terminal displays
[East Asian ambiguous characters](https://www.unicode.org/reports/tr11/)
as two columns, set `"ambiguous_width": "wide"`. RDD uses single-column
ASCII rails and markers and measures labels at their wide display width.
`graphics` defaults to `subcells` where Unicode and space permit. The
wheel and Galton board use Braille for their fine outlines and motion,
and six-sided dice use filled quadrant characters for their projected
faces. Set `"graphics": "characters"` to keep the conventional Unicode
drawings. ASCII and wide ambiguous-width mode use character graphics.
`hints` set to `false`
hides key legends during automatic draws and in the observer; manual
review keeps its keys. `headings` decides when titles such as
`RDD / WATCH` appear above the instruments: `auto` (the default) shows
them only when the pane has rows to spare, and `shown` or `hidden` always
or never. Labels such as MODEL and EFFORT stay, since they say what each
instrument decides. These settings affect presentation only.

## Weighted decisions

The recovery wheel uses four sectors with weights 4, 3, 2, and 1.
Its manual redraw recomputes the relative weights after excluding the
current sector. Redrawing until a preferred result appears therefore skews committed
decisions toward it. For example, Isolate has a 40% first-draw chance.
Accepting it immediately and otherwise drawing once more raises the chance
of committing Isolate to about 71.6%. The gain depends on how much
weight each possible first result removes.

Use `rdd wheel --sectors wheel.json` for a custom decision. A file contains
two to nine sectors.

```json
[
  {"id":"narrow","label":"Narrow the reproduction","weight":3},
  {"id":"compare","label":"Compare diagnoses","weight":1}
]
```

Weights are positive integers and default to one. A custom wheel returns
the chosen ID and label. Its sectors carry no commands or agent permissions.

## Dice

```sh
rdd dice            # one six-sided die
rdd dice 2d6        # two dice and their total
rdd dice d100 --json --seed 7
```

`NdM` rolls N independent dice with M faces each (1 to 10 dice, 2 to
1000 faces). Each die is uniform, but the total of several dice is not:
two six-sided dice total 7 with probability 6/36 and 2 with probability
1/36. The result shows each die and the exact probability of the total.

The Claude Code recovery hook uses a percentile die. It intervenes when
the roll is at most the configured chance, which is exactly a chance of
that many percent. Only then does the recovery wheel choose the
approach, so `rdd watch` shows the die first and the wheel after it. A
roll that does not activate is recorded too, as `no action`, and an
activating roll that meets the session's cooldown or limit as `limited`.
A repeated delivery of the same failure is not recorded again.

## Galton board

```sh
rdd galton                              # six rows of pegs, seven bins
rdd galton 10 --seed 7
rdd galton --labels low,medium,high --json
```

A ball falls through 1 to 12 rows of pegs, and each peg sends it left or
right with equal chance. It lands in bin k, the number of rightward
bounces, with probability C(n, k)/2^n. Every path is equally likely, but
the middle bins collect more of them: with six rows, bin 3 takes 20 of
the 64 paths and each end takes one. A histogram of these exact chances
stands under the pegs, so the landing reads against its chance.

`--labels` names the bins in order and sets the board to one row fewer
than the labels. Over an ordered set, the board favors the middle and
rarely reaches either end; three labels come out 1/4, 1/2, and 1/4.
The result is a draw to read, like the dice. It does not configure an
agent. A seed replays the same fall, and `--json` reports the path, the
bin, and its exact fraction.

### Galton efforts

`--effort-policy galton` on `rdd spin`, `rdd run`, and `rdd codex-live`,
or `"effort_policy": "galton"` in a Pi, OpenCode, or Claude Code profile,
chooses a model's effort on a board instead of uniformly. The agent and
model are drawn exactly as before, so a model with more efforts is not
more likely. The board has one row fewer than the efforts that remain
after every restriction (a fixed `--effort`, a profile's list, Claude
Code's effort limit), and the ball's path is the draw: with low, medium,
high, and max the chances are 1/8, 3/8, 3/8, and 1/8. One effort needs
no board, two stay even, and an even number keeps two equally likely
middles.

The order is the agent's own: Codex lists efforts from least to most,
Pi's thinking levels run from off to max, and Claude Code's from low to
max. OpenCode variants are named by each provider with no shared order,
so an OpenCode profile with this policy lists every model's `efforts`
in the order to use. The journal keeps the path beside the efforts, and
`rdd watch` drops the ball along it after the model settles. A saved
preview records the policy and path, and replays only with the same
policy. Held draws keep their effort without a new fall.

The histogram shows the board's base chances. A manual redraw falls again
until the proposal differs, which conditions its chance. When only the
effort may change, the board removes the excluded bin and states the
exact remaining chance: excluding medium from low, medium, and high
leaves low and high at 1/2 each. When other dimensions may change as
well, it reports the base chance and says that the redraw conditioned
it. Paths up to 64 bounces are recorded and replayed; a board taller
than the pane shows its path and result on one line.

### Walk efforts

`--effort-policy walk`, or `"effort_policy": "walk"` in a profile, makes
a model's effort a random walk over its ordered efforts. Each request
tosses a fair coin: the effort moves one level down or up from the effort
last drawn for the same model in that session, and a step past either
end stays there. Where there is no such effort, at a session's first
request, after a different model was drawn, or when the previous effort
is no longer offered, the walk starts from an even draw.

Over a long session every effort is used equally often, exactly as with
`uniform`, and an effort repeats the previous one with the same chance,
1/n among n efforts. What changes is the sequence: the walk never jumps
two or more levels, so efforts drift rather than scatter. Among four
efforts, consecutive requests have correlation 7/10 instead of 0, and
eight requests reach both the lowest and the highest effort with
probability 0.34 instead of 0.80. `scripts/effort-sequences.py` prints
these values exactly for any number of efforts and requests, and
measures them from RDD's own sampler.

The order is the agent's, as for Galton efforts, and an OpenCode profile
lists each model's `efforts` in the order to walk. Each new effort draw
walks one step from the previous applied effort for the same model.
Native changes leave the walk's position alone. Claude Code's subagent hook keeps
no state between launches, so subagents start from an even draw. The
journal records where the walk stood and the coin's face, and `rdd
watch` replays them: the coin spins above the previous effort, then the
marker moves one place or bumps against the end. A recorded step that
does not lead to the recorded effort is shown as a plain reel.

### Separate effort commitments

Effort normally holds with the model. Set `"effort_every_requests": 2`
to keep each effort for two requests while a model is held. This is
Pi's thinking level, OpenCode's variant, and Claude Code or Codex effort.
`"effort_draws": "every_request"` is the one-request shortcut. Use one
field or the other.

For example, `draw_every_requests: 5`, `effort_every_requests: 2`, and
`strategy_every_requests: 3` draw effort on requests 1, 3, and 5, and
strategy on 1 and 4. A model draw on 6 starts both commitments again,
even if the same model comes up. The next card comes from the existing
deck cycle. A change in the available efforts can end an effort hold
early. If a native selection overrides a proposed effort, the proposal
does not become the next walk's starting point.

## Random lifetimes

`"redraw_chance": 25` in a Pi, OpenCode, or Claude Code profile, or
`rdd codex-live --redraw-chance 25`, gives each draw a random length. The
first request draws as usual. From then on, each request that the fixed
rules (`draw_every_requests`, `min_interval_seconds`) no longer hold rolls
a percentile die: a face of 25 or less redraws, and anything higher keeps
the draw for this request. Without fixed rules, the number of requests a
draw serves is geometric: 4 on average at 25%, 1 in a quarter of draws,
and more than 12 in about one in thirty. After a fixed hold of N requests,
the mean is N − 1 + 100 / chance.

The roll happens only at a request boundary, never inside a request, tool
call, or approval, and a draw the agent no longer offers is replaced
without one. A redraw is a new draw, so it can land on the same model; a
model pool takes a capsule only for a model draw actually applied, as
before, and the gate alone takes none. A keep still allows either
independent cadence to draw at its usual request boundary. `0` for
`draw_every_requests` holds a draw for the whole session and cannot be
combined with a redraw chance. The journal records each roll, and `rdd
watch` shows the die first, alone when it kept the draw and before the
new draw's instruments when it redrew. `scripts/renewal-lengths.py`
compares random and fixed lengths over a session exactly.

## Strategy cards and decks

Pi, OpenCode, and Claude Code profiles can replace the six built-in
strategies with your own cards and deal them from a deck. Enable
`request_strategies` for Claude Code.

```json
{
  "strategies": [
    { "name": "Test first", "guidance": "Write a failing test before the change." },
    { "name": "Sketch", "guidance": "Outline the design before editing." },
    { "name": "Pair", "guidance": "Explain each step as if pairing." }
  ],
  "strategy_deck": true
}
```

List 1 to 24 cards with unique names of up to 24 characters and guidance
of up to 400. Without `strategy_deck`, a fresh strategy is drawn uniformly
and independently. With it, each session deals cards without replacement:
a card returns only after every card has been dealt, and then the whole
deck is reshuffled. Without knowing the earlier cards, each draw is
equally likely to be any card, but within one pass through the deck no
card repeats. Only the first card
after a reshuffle can match the last card before it, with probability
1/n for n cards. A new session starts with a full deck.

A strategy ordinarily holds with the model. Set `strategy_every_requests`
to renew it after that many requests using the same model commitment.
For example, combine `"draw_every_requests": 6` with
`"strategy_every_requests": 2` to use up to three cards while the first model
draw holds. A fresh model draw starts a new strategy commitment and
continues the existing deck cycle. A card removed from the profile is
replaced early. `"strategy_draws": "every_request"` is the existing one-request
shortcut. Use one of these fields.

`rdd watch` shows a dealt card after the model and effort reels: the
remaining stack, the card turning face up, and how many cards are left.
The stack reads as full when every card is available, including the
first draw after a refill. The last deal leaves an empty deck until
the next draw. [Watch a deal](assets/deck.gif)

### Capsule pools

```json
{
  "strategies": [
    { "name": "Test first", "guidance": "Write a failing test before the change.", "capsules": 3 },
    { "name": "Sketch", "guidance": "Outline the design before editing.", "capsules": 2 },
    { "name": "Pair", "guidance": "Explain each step as if pairing." }
  ],
  "strategy_deck": true
}
```

`capsules` (1 to 12, default 1) puts several capsules of one strategy in
the pool. With `strategy_deck`, capsules are dealt without replacement:
the first draw is Test first, Sketch, or Pair with chances 3/6, 2/6, and
1/6, and each dealt capsule changes the next draw, so after a Test first
the chances are 2/5, 2/5, and 1/5. A full cycle deals exactly three Test
first, two Sketch, and one Pair before the pool refills. Without
`strategy_deck`, the same counts weight independent draws with
replacement, which keep 3/6, 2/6, and 1/6 at every request. One capsule
each is the ordinary deck. The same fields apply to Claude Code request
strategies.

`rdd watch` presents a pooled draw as the pool itself: each strategy's
capsules, those already dealt shown hollow, and the drawn capsule lifting
out, with the chance it had. The journal records the capsules left
before the draw and the pool's full counts, and the observer presents a
pool only when the drawn capsule was there to draw.

```sh
rdd capsules A:3,B:2,C --draws 4 --seed 2
```

`rdd capsules` draws from a pool you describe, refilling it when empty,
and reports the exact chance of the order drawn: A, A, B, C from
A:3,B:2,C has chance (3/6)(2/5)(2/4)(1/3) = 1/30.

### Model pools

```json
{
  "models": [
    { "provider": "anthropic", "model": "claude-sonnet-5-5", "capsules": 3 },
    { "provider": "openai", "model": "gpt-6.1-terra", "capsules": 2 },
    { "provider": "google", "model": "gemini-4-pro" }
  ],
  "model_deck": true
}
```

Models take `capsules` (1 to 12, default 1) as strategies do. Without
`model_deck`, the counts weight each new model draw independently, so
every draw keeps 3/6, 2/6, and 1/6. With `model_deck`, models are dealt
from a finite pool: each new draw takes one capsule, a cycle of six new
draws uses exactly three, two, and one, and the empty pool refills. The
two have the same chance for the first draw and differ over a sequence;
[Research](research.md#model-pools) compares them. Claude Code profiles
omit `provider`.

The model is still chosen within the eligible catalog: listed models must
be available, efforts are then drawn among the chosen model's, and the
strategy keeps its own policy. A capsule is taken when Pi starts the
run with the confirmed settings, when OpenCode confirms the session
settings, or at Claude Code's first model step with the draw. A fresh
draw can confirm the model already in use. Held models, independent
effort and strategy draws, failed applications, and cancellations or
overrides before application leave the pool as it was. A cancellation
or native choice after application keeps the capsule spent. The pool
belongs to the session, or to the conversation in Claude Code. Turning
sampling off and on, choosing another profile, or a new session starts
a full pool. Editing the counts keeps the capsules already taken that
still apply. Claude Code's subagent hooks keep no state between
launches, so subagents draw by weight even with `model_deck`, and
`codex-live` takes its models from `--model` without capsules.

`rdd watch` shows a pooled model first, as its pool, then the effort and
strategy drawn for it. A Galton board gives way to the strategy reel
after its ball lands. A weighted independent draw turns on a wheel
with sectors in proportion,
and a weighted strategy drawn without a deck does the same.

## Replay

Save a preview with `--json` and use `--replay FILE` on the same command.
Agent launches require `run --dry-run` for replay. Fingerprints include
ordered candidates, weights or strategy definitions as applicable, and
the sampling version. Startup previews record the holds used for each
redraw. Replay verifies the catalog and the selected identifiers.
Seeds from version 0.2 produce the same first startup draw against an
identical catalog. Saved previews with earlier fingerprints need a fresh
preview using that seed.

## Claude Code recovery hook

`rdd integrate claude enable` installs this hook. Set `recovery_chance` in
its [profile](agents.md#claude-code-delegation) to turn it on. Its state
lives in RDD's state directory. To configure it by hand, merge this one entry into your existing Claude Code settings. Replace both
example paths with absolute paths on the machine that runs Claude Code.
Use a private local state directory shared by your hook invocations.

```json
{
  "hooks": {
    "PostToolUseFailure": [
      {
        "matcher": "Bash",
        "hooks": [
          {
            "type": "command",
            "command": "'/absolute/path/rdd' hook claude --state-dir '/absolute/path/rdd-recovery'",
            "timeout": 5
          }
        ]
      }
    ]
  }
}
```

Keep one RDD entry. To disable recovery, remove that entry. You can delete
the generated state directory after its sessions end.

The hook recognizes simple foreground Cargo, Go, npm, and pytest build or
test commands with a reported failure exit code. It skips compound commands,
interruption, and recognizable permission, authentication, timeout, or
rate-limit errors. A hand-configured hook acts on 50% of eligible events by default
(`--chance 0..100`); the installed hook uses the profile's
`recovery_chance`, which defaults to 0.
Adjust it with `--chance 0..100`. Outcome weights apply after activation.

Each session can commit up to three decisions, separated by at least
60 seconds. The Continue sector counts as a decision and returns no additional
guidance. An event already committed for that session cannot be applied again.
Per-session locks are nonblocking, so simultaneous calls contend only within
the same host session. State contains digests and timestamps. A claim is
recorded before the response is emitted, so interruption at that boundary
can drop the guidance. The host receives advisory context through its hook
response and keeps the original tool result. The hook uses no terminal
animation or input.

[Claude Code hooks](https://code.claude.com/docs/en/hooks#posttoolusefailure)
