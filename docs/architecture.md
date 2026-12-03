# Architecture

RDD is one Rust binary plus small native host integrations. Every stochastic
choice is made in Rust. Hosts contribute their catalogs and apply the
result through their own settings, and the terminal only presents
decisions that already exist.

```mermaid
flowchart LR
  subgraph host[Agent host]
    E[Pi extension / OpenCode plugin / Claude Code hook / rdd run]
  end
  C[Candidates<br/>host catalog ∩ profile] --> S[Draw<br/>sample.rs, wheel.rs]
  S --> A{Manual review?}
  A -- accept --> K[Commitment]
  A -- automatic --> K
  K --> E
  E -- applied state --> J[(Decision journal)]
  J --> W[rdd watch<br/>replays the instrument]
  E -- catalog snapshot --> C
```

## Responsibilities

| Stage | What happens | Where |
| --- | --- | --- |
| Candidate discovery | Codex advertises models and efforts through its local app server. Claude Code and OpenCode launches use inherited or explicitly named models. Pi and OpenCode extensions send their live catalog, which is intersected with the user's profile. The Claude Code subagent hook uses the profile's aliases. | `agent/`, `integrate.rs`, `hook/` |
| Draw | A seeded ChaCha8 draw picks an agent uniformly, then a model, by its capsules as weights or from a finite per-session pool, then an effort that model supports: evenly, on a Galton board, or by a walk from the model's last effort. The strategy is independent, weighted, or dealt without replacement. The recovery wheel draws by weight. | `sample.rs`, `wheel.rs` |
| Proposal and acceptance | Automatic mode commits the first draw. Manual mode presents a proposal that can be held, redrawn (conditioned on a different result), shown again, accepted, or bypassed. Presentation never changes the draw. | `terminal/`, `interaction.rs` |
| Commitment | The accepted draw stays binding until the next authorized boundary, for a fixed hold or, with a redraw chance, until a renewal gate at a request boundary redraws it. Extensions and codex-live keep it per session with its time, request count, dealt cards, and pool; a pool capsule or a walk's starting effort changes only when the host accepts the draw, never for a rejected or cancelled proposal. | `integrations/*.ts`, `integrate.rs`, `agent/codex_live.rs` |
| Application | `rdd run` passes native launch options and replaces its process with the agent. Pi and OpenCode apply settings through their own setters and read them back. Claude Code hooks patch the Agent tool input or return advisory context. Permissions and approvals stay with the host. | `agent/mod.rs`, `integrations/`, `hook/` |
| Lifecycle intervention | The recovery hook draws after an eligible failed build or test, with a per-session cooldown and limit. The OpenCode plugin can redraw a long request at the next tool boundary. | `hook.rs`, `integrations/opencode.ts` |
| Recording | Each committed outcome is appended to a bounded local journal with its candidates, selected index, identifiers, and state, and with what decided it: a Galton path, a walk's start and coin, a pool's capsules, or a renewal gate's face. A gate that keeps the draw with no fresh dimension produces a held record. Prompts and task content are never recorded. | `journal.rs` |
| Presentation | Reels, the wheel, the deck, dice, the Galton board, capsule pools, the walk's coin and track, and the renewal die render from presentation data into frames, and the screen writes only the rows that changed, with autowrap off so a line drawn wider than measured cannot spill into the next row. Per-user preferences choose color, glyphs, motion, and legends without reaching the draw. The observer builds the same instruments from journal records and gives each session a lane. | `terminal/`, `dice.rs`, `galton.rs` |

The wheel, Galton board, and six-sided dice derive their geometry from
the decision and the current elapsed time. A small raster samples it
at a nominal 1:2 cell aspect ratio and emits Braille or quadrant
characters into the same rows as text. Probability labels and the
dominant die face's pips use whole cells. The scene compositor and
row diff handle those rows alongside the conventional instruments.

## Boundaries and identity

| Boundary | Detected by | Repeated delivery |
| --- | --- | --- |
| Session start | `rdd run` | — |
| Request in a saved session | `rdd run --resume` with the native session ID | A new invocation is a new draw |
| Request in an experimental Codex session | The native TUI's user `turn/start` on a tracked idle thread | Busy starts and steering pass through |
| Request in an open Pi session | Pi's `input` event while idle, then its pre-run hook | Continuations, steering, follow-ups, and retries keep the draw |
| Request in an open OpenCode session | The session `prompt` hook while the session is idle | Busy-session input and input before the run starts keep the draw |
| Request in an open Claude Code session | The plugin `turn.start` event on the main loop with submitted text | Every `turn.step` of that turn, including steps after tool calls, gets the same draw |
| New Claude Code subagent | `PreToolUse` for `Agent` with a role and prompt | The seed derives from session, parent, and tool-use ID, so a duplicate delivery yields the same settings |
| New OpenCode subagent | `prompt` on a child session that has never run | A resumed child keeps its settings |
| Recovery | `PostToolUseFailure` for a simple build or test command | A claim file rejects duplicates and enforces the cooldown |
| Timed redraw | OpenCode `execute.after` once the draw is old enough | One redraw per step |

Installation makes the hooks or commands available. Pi and OpenCode's
installation default applies when a conversation has no session override.
Claude Code takes the root default from the profile, and applies
delegation and recovery independently. An explicit one-request
activation turns root sampling off after that request. Changes are read
at the next independent request and leave in-flight work alone.

Pi can store activation in the native session file, keyed by the session
ID, while deck and draw state are kept in memory. OpenCode keeps
activation and decisions by native session ID in the running plugin.
Claude Code holds per-turn decisions and resets root overrides when the
native session ends. When a native model selection takes priority or a
sampler fails, the host runs with its own settings. A held draw is checked
against the currently authorized pool before it is reused.

The Codex relay owns the App Server process and two local sockets. It sees
thread state and provider IDs on the native session connection, uses
separate request IDs for inventory queries, and forwards ordinary RPC
messages in order per direction. A profile supplies the authorization for
the life of the bridge. The model and reasoning effort can have separate
holds, each advanced by accepted requests.

## Randomness and replay

`rdd` and `rdd run` use a random seed unless `--seed` is given. A preview
records the seed and a fingerprint of the candidate catalog, strategies,
and sampling version. `--replay` reproduces a saved preview only while
that fingerprint still matches, because an agent's catalog can change.
Hooks derive their seeds from host event identities, so they are
deterministic per event. Extensions draw a fresh seed for each request.

## What RDD does not control

RDD applies settings through supported host mechanisms and reports what
the host confirms. A provider can still substitute or limit a model after
dispatch, and an agent keeps any execution path outside these
integrations, such as running another CLI directly. RDD grants no
permissions and changes no sandbox or approval setting.
