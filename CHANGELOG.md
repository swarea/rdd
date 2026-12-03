# Changelog

RDD's versions so far are development milestones. None has been tagged
or published as a release. Each entry links the pull requests that
introduced it.

## Unreleased

### Fixed

- Concurrent integrations get a bounded journal lock wait and report
  submission failures internally while the agent request proceeds.
  An interrupted append leaves later records readable, and an active
  observer can finish reading the previous journal after rotation.
- History replay leaves live observer lanes and queued decisions intact.
  Lane headings stay in place as instruments change.
- The terminal no longer keeps residue from earlier frames. A line a
  terminal draws wider than measured, as consoles in a CJK locale draw
  the instruments' ambiguous-width glyphs, wrapped into the next row
  and stayed there; the screen now disables autowrap, erases a changed
  or vacated row whole, and no longer clears the whole screen between
  frames.
- A renewal gate that keeps a draw is recorded as `held`, not as newly
  configured, and `rdd watch` shows it as the die with the settings it
  kept.
- Dice, the compact Galton board and walk, and stacked compositions are
  centered on their content, and a board or walk names the model it
  decides for.
- A settled strategy card keeps one outline color. Only its printed
  strategy takes the result color.

- A codex-live walk continues from the last draw Codex accepted, not
  from a rejected proposal or restored native settings.

### Changed

- Narrow observer history keeps the decision visible beside a shorter
  host and state label. Enter opens the settings of a held or native
  decision as well as replaying an instrument when there is one.
- The full wheel draws rotating weighted sectors on a Braille rim.
  Galton balls move between recorded pegs at subcell resolution, and
  six-sided dice tumble as projected cubes on roomier screens.
  `graphics: "characters"` keeps conventional Unicode instruments.
- Strategy cards slide out of an overlapping stack and turn face up.
  Six-sided dice show pips, capsule draws move to a separate socket,
  and roomy compositions retain the result of the gate that preceded them.
- The presentation gallery covers last and full decks, blocked walks,
  renewal keeps, and a renewal followed by a walk and a deck. Start at an
  example with `rdd presentation --preview --example NAME`; an unknown
  name lists the examples.

- The presentation preview has a browsable gallery with an optional
  automatic tour. Narrow wheels show their weighted sectors and the
  exact chance under the pointer. Reels and wheels settle at a more
  readable pace, including reels that wait on a parent decision.
- The repository mark is a monochrome dial drawn as vector artwork,
  `docs/assets/mark.svg`, from which `mark.png` is rendered.
- The `mark` presentation theme is named `signal`, since its red and
  blue no longer come from the mark. `mark` still selects it.

### Added

- Pi, OpenCode, and Claude Code profiles support `effort_every_requests`
  to hold the current model with a separate effort cadence. The model
  draw restarts both effort and strategy commitments.
- Pi, OpenCode, and Claude Code can hold a strategy for a fixed number of
  requests while the model draw continues. Use `strategy_every_requests`
  in a profile or configure it interactively.

- `ambiguous_width: "wide"` fits instruments and labels to terminals that
  display East Asian ambiguous characters in two columns.
- `rdd codex-live --effort-every N` and `effort_every_requests` in profiles
  give a held model's reasoning effort its own request-count lifetime.
- `rdd configure codex` saves named bridge profiles. `rdd codex-live
  --profile NAME` loads their authorized models and sampling policy on
  launch or resume.
- `rdd codex-live --capsules N` weights the preceding `--model`, and
  `--model-deck` deals Codex models from a finite pool per conversation,
  spending a capsule only when Codex accepts the draw.
- `redraw_chance` in Pi, OpenCode, and Claude Code profiles, and
  `rdd codex-live --redraw-chance`, give draws a random length: past the
  fixed hold, each request rolls a percentile die that redraws with that
  chance. The journal records each roll, `rdd watch` and
  `rdd presentation --preview` show it as a die, `rdd configure` offers
  it, and `scripts/renewal-lengths.py` compares random and fixed lengths.
- `effort_policy: walk` (`--effort-policy walk`) moves a model's effort
  one level up or down from the effort last drawn for it, by a fair coin,
  in Pi, OpenCode, Claude Code requests, and `rdd codex-live`. Every
  effort stays equally likely, as with `uniform`, but consecutive
  requests never jump two levels. `rdd watch` shows the coin and the
  step, `rdd configure` offers the policy, and
  `scripts/effort-sequences.py` compares the three effort policies over a
  session exactly.

- `rdd codex-live` runs on Windows 10 1803 and later, over AF_UNIX
  sockets in a directory with the owner-only access list Codex requires.
  Each native process runs in a job that ends with the bridge, and the
  printed resume command is quoted for PowerShell.

- `rdd presentation --preview` plays every instrument and composition
  with the current presentation settings, without an agent.
- The `headings` presentation setting shows titles such as `RDD / WATCH`
  only when a pane has rows to spare (`auto`), always, or never.
- Models take `capsules`, which weight independent model draws, and
  `model_deck` deals them from a finite pool that refills when empty, in
  Pi, OpenCode, and Claude Code requests. A capsule is taken only once
  the drawn model is applied. `rdd watch` shows a pooled model as its
  pool and a weighted model or strategy on a proportional wheel, before
  the settings drawn for it, and `scripts/pool-sequences.py` computes
  how the two policies differ over a session exactly.
- Named profiles, `rdd.<name>.json` beside `rdd.json`, are created,
  copied, listed, and edited with `rdd configure --profile NAME`,
  `--from`, and `--list`. A Pi, OpenCode, or Claude Code conversation
  switches to one with `/rdd profile NAME` (`/rdd-profile-NAME` in
  OpenCode) without affecting other conversations, and `RDD_PROFILE`
  sets one for a whole host process. Claude Code's subagent and recovery
  hooks follow the conversation's choice.
- `rdd configure <claude|pi|opencode>` builds or edits a profile through
  a few questions, shows the changes and resulting behavior before
  writing, and keeps fields it does not ask about. `--show` explains the
  profile in effect; `--set` and `--unset` edit without questions.
- `effort_draws: every_request` (and `codex-live --effort-draws
  every_request`) keeps a held model while drawing its effort again at
  every request, uniformly or on a Galton board; `rdd watch` shows the
  effort alone, headed by the held model.
- Claude Code pairs each turn with the prompt submission still entering
  it, records nothing for a prompt cancelled while RDD draws, and asks
  the model to follow only the last of several strategy cards.
- The outcome pilot's `--study strategies` compares independent strategy
  draws with a dealt deck within native conversations, and `--plan` and
  `--confirm-requests` state and bound a real-provider run.
- `codex-live` supports Codex 0.173.0 alongside 0.172.0, and a control
  change is refused rather than sent to another bridge when the named
  conversation is open twice or a bridge does not answer.
- Presentation themes (`classic`, `mark`, later renamed `signal`,
  `terminal`, `mono`) color
  settled results, motion, held settings, and warnings; `rdd watch`
  marks held and overridden lanes.
- Strategy capsule pools: `capsules` gives a strategy several capsules,
  dealt without replacement with `strategy_deck` or used as weights
  without it. `rdd watch` shows the pool depleting, and `rdd capsules`
  draws from a pool you describe with the exact chance of the order.
- Pi and OpenCode support `strategy_draws: every_request`, and held draws
  re-send their card's current guidance. OpenCode's `/rdd-restore`
  samples one request and then restores the earlier model and variant.
- A Galton redraw states its exact conditional chance when only the
  effort could change.
- `rdd codex-live control` turns sampling on or off, arms one request, or
  returns to the launch options for a conversation in a running bridge.
  One-request draws are restored when their request completes, without
  another model request.
- Claude Code's `strategy_draws: every_request` deals a new strategy for
  each prompt while the model and effort are held. A held draw without a
  card gets one at the next prompt, and a card leaves the deck when its
  guidance reaches the model.
- `--effort-policy galton` and the profile field `effort_policy` choose
  an effort on a Galton board over the agent's ordered efforts: the
  ball's path is the draw, and `rdd watch` replays it between the model
  reel and the strategy card.
- Claude Code profiles can draw a strategy for each sampled root request
  with `request_strategies`, including custom cards and a deck. The
  guidance travels with the submitted prompt, so subagents do not
  receive it.
- `rdd galton` drops a ball through a Galton board. Bins follow the
  binomial distribution, which the board shows beneath its pegs, and
  `--labels` names the bins of an ordered choice.
- Experimental `rdd codex-live` draws from an explicit model pool at
  independent native TUI request boundaries. `rdd catalog codex` lists
  the models and efforts the App Server advertises. `--every` and
  `--min-interval` keep an accepted draw across requests, and `--once`
  samples one request and then restores the earlier settings. After the
  TUI exits, RDD prints the command that resumes through a new bridge.
- Pi's `/rdd once --restore` restores earlier native settings at
  settlement when they are still available and the draw was not overridden.
- Claude Code's `/rdd pause` pauses request sampling, delegation, and
  recovery together for the current conversation.
- Presentation preferences set the accent color (named, 256-color, or
  24-bit), animation speed, result dwell, ASCII glyphs, and key legends.
  RDD reads them from the per-user configuration directory or the file
  `RDD_PRESENTATION` names, and `rdd presentation` shows the result.
  Wide compositions keep the settled reels visible next to a wheel or
  strategy card.
- The outcome pilot can run fixed, session-sampled, and request-sampled
  arms through native Claude Code against a loopback fixture. Use
  `rdd run --strategy` to fix a built-in strategy while drawing settings.

- Fresh Pi and OpenCode installs can stay native until enabled in a
  session. Their native commands support one-request sampling. Pi can
  also save activation with the conversation.
- Claude Code root request controls, request-count and interval holds,
  exact model identifiers, and filtering by the native effort limit.
- `rdd watch --no-animation` presents settled decisions immediately.

- Claude Code request sampling: `rdd integrate claude enable` also installs
  a request module. With `"requests": "sample"` in the profile, it draws a
  model and effort before each request in an open session and applies them
  to every model call of that request.
- Dice: `rdd dice NdM` rolls independent dice and shows the exact
  probability of the total. The recovery hook's activation chance is
  shown as a percentile die, followed by the wheel when it activates,
  and rolls that do not activate, or that a session's cooldown or limit
  holds back, are recorded as well.
- `draw_every_requests` in Pi and OpenCode profiles draws at every Nth
  independent request, or once per session with `0`.
- `rdd watch --focus` shows the newest lane at full width, and `--host`
  limits the pane or the JSON stream to one agent. Tab moves between
  lanes, Enter or Space skips the focused lane's motion, and the pane
  shows how many lanes are out of view and the keys it accepts.
- Dice slow down as they settle and mark the landing, and totals are
  stated as exact fractions.

- `rdd watch` gives each session its own lane, so draws from concurrent
  sessions animate side by side ([#20]).
- Pi and OpenCode profiles can define their own strategy cards and deal them
  from a per-session deck without replacement. The observer presents a dealt
  card with the remaining stack ([#20]).
- OpenCode can redraw a long request after a set time at the next tool
  boundary, without interrupting running work (`redraw_after_seconds`) ([#20]).
- `rdd agents` shows each agent's supported boundaries and whether its
  integration is installed, current, or from another RDD build.
- A getting-started guide, an architecture overview, research notes on
  the sampling semantics and findings, contributing and security notes,
  and a recording of a Pi session with `rdd watch`.

### Fixed

- With `effort_draws: every_request`, Pi and OpenCode keep a held model
  when only its previous effort is no longer offered, and draw a new one.
- `rdd configure` refuses to write over a profile changed during its
  questions, reads OpenCode's model list without blocking on a long
  listing, and lists the models of the configuration directory given.
- The strategy study's timeout holds while Claude Code keeps writing
  without finishing a request.
- A manual redraw with one model, one effort, and one strategy no longer
  searches forever for an alternative that does not exist.
- The outcome pilot's strategies study enforces its timeout when Claude
  Code stalls, pairs each request with its own journal record, and fixes
  the effort as well as the model.
- Delayed journal events no longer replace a newer observer lane or
  reopen one cleared by an explicit return to native settings.
- Exact dice counting uses a rolling sum and computes each distribution once.

- Claude Code records decisions off the request-start path and clears
  request status when a turn ends. Launches with an explicit RDD draw
  keep that draw for the initial task.
- OpenCode admits simultaneous input behind one draw and clears stale
  strategy guidance when a request returns to native execution.
- Codex catalog discovery scopes lists to an explicitly selected provider.
- Observer lanes clear on a native override or unmanaged request.
- Instrument views keep the outcome and use fewer repeated headings
  and status messages.

- In a recovery replay, the wheel now starts turning when it appears
  instead of having already turned unseen behind the settled die.
- Codex reasoning efforts keep Codex's own order on the reels, and two
  presets that share a model slug no longer stop model discovery.
- Without color (`NO_COLOR`), instruments keep bold, dim, and reverse
  video, so a settled reel and the history cursor stay visible.
- Pi thinking levels that RDD did not list were dropped from the draw.
  RDD now keeps each agent's reported levels and variants, and the
  Claude Code subagent profile accepts the Agent tool's `fable` alias.
- A failed timed redraw in OpenCode could keep showing the earlier draw
  after the session's settings had changed. It is now recorded as
  unmanaged. A strategy card counts as dealt only once its draw applies.
- Release archives also carry the license texts of the Rust standard
  library and, on Linux, musl libc.

## 0.6.0 — 2026-12-01

### Added

- A bounded local decision journal and `rdd watch`, which replays committed
  draws from Pi, Claude Code hooks, and `rdd run` on the reels or the wheel
  while the agents continue ([#14]).
- Continuous request sampling inside OpenCode 2 sessions through a plugin,
  with optional draws for new subagent sessions (`rdd integrate opencode`)
  ([#16]).
- `rdd integrate claude`, which installs profile-driven subagent and recovery
  hooks into Claude Code settings and removes only those ([#18]).
- A packaging workflow that builds archives for Linux (static musl), macOS,
  and Windows with third-party license texts and checksums. It publishes
  nothing ([#19]).

### Fixed

- A Pi draw held within its minimum interval is reconciled with Pi's actual
  settings. Native selections are kept as overrides, and unauthorized or
  failed settings run unmanaged instead of showing a stale draw ([#12]).
- The observer exits when its terminal hangs up instead of spinning ([#18]).

## 0.5.0 — 2026-12-01

### Added

- Continuous request sampling inside native Pi sessions through an
  extension, with a user profile, a minimum interval, a footer, and
  session-local on and off controls (`rdd integrate pi`) ([#10]).

## 0.4.0 — 2026-12-01

### Added

- Request sampling for an explicit request in a saved Codex or Claude Code
  conversation (`rdd run --resume`) ([#8]).
- Claude Code delegation: inheritance of the drawn settings, and an opt-in
  hook that draws a model and effort for each new subagent ([#8]).

## 0.3.0 — 2026-12-01

### Added

- Manual review with accept, bounded redraws, dependency-aware holds,
  replay, and bypass ([#6]).
- A weighted recovery wheel with custom sectors, stacked and focused reel
  layouts, and a strategy wheel ([#6]).
- An opt-in Claude Code hook that draws recovery guidance after a failed
  build or test ([#6]).

## 0.2.0 — 2026-12-01

### Added

- Native startup through Codex, Claude Code, and OpenCode from an explicit
  agent pool, with hierarchical agent, model, effort, and strategy draws
  ([#4]).
- Codex model and effort discovery through its local app server, catalog
  fingerprints, and dry-run JSON ([#4]).

## 0.1.0 — 2026-12-01

### Added

- The standalone three-reel instrument with mechanical motion, seeded draws,
  manual and automatic interaction, and JSON output ([#2]).

[#2]: https://github.com/swarea/rdd/pull/2
[#4]: https://github.com/swarea/rdd/pull/4
[#6]: https://github.com/swarea/rdd/pull/6
[#8]: https://github.com/swarea/rdd/pull/8
[#10]: https://github.com/swarea/rdd/pull/10
[#12]: https://github.com/swarea/rdd/pull/12
[#14]: https://github.com/swarea/rdd/pull/14
[#16]: https://github.com/swarea/rdd/pull/16
[#18]: https://github.com/swarea/rdd/pull/18
[#19]: https://github.com/swarea/rdd/pull/19
[#20]: https://github.com/swarea/rdd/pull/20
