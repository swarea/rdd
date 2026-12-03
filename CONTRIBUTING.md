# Contributing

RDD is a Rust application with three small TypeScript host integrations:
a Claude Code request module and Pi and OpenCode extensions. This page
covers what you need to change it and show that the change works.

## Develop

Rust 1.88 is the minimum supported version, and the checks run on it.

| Check | Command | CI |
| --- | --- | --- |
| Formatting | `cargo +1.88.0 fmt --check` | Linux |
| Lints | `cargo +1.88.0 clippy --locked --all-targets -- -D warnings` | Linux |
| Tests | `cargo +1.88.0 test --locked` | Linux, macOS, Windows |
| Release build | `cargo +1.88.0 build --locked --release` | Linux, macOS, Windows |
| Terminal capture | `python3 scripts/record.py deck --format cast --size 32x11` after a release build | Linux, macOS |
| Integrations | `tsc --strict` on the Pi and OpenCode extensions; a syntax check of the Claude Code module | Linux |
| Research scripts | `scripts/pool-sequences.py`, `scripts/strategy-sequences.py`, `scripts/effort-sequences.py`, `scripts/renewal-lengths.py`, and `scripts/outcome-pilot.py --plan` against the release build | Linux |

CI runs these checks for every pull request and every commit on `main`
that changes more than Markdown or `docs/`. A newer push to a pull
request cancels its older run. A separate check, which runs for every pull request,
rejects AI co-author trailers and tool footers in commits and in the pull
request description.

The extensions in `integrations/` are embedded into the binary at build
time. After changing one, rebuild and re-run `rdd integrate <agent>
enable` against a test directory. Type-check them with `tsc --strict`.
The Pi extension needs `@earendil-works/pi-coding-agent` and
`@earendil-works/pi-ai` installed beside it. The OpenCode plugin declares the small part of OpenCode's API it
uses, so it type-checks on its own.

## Record the instruments

Build with `cargo build --release --locked`. The recorder uses a real
PTY on Linux or macOS and writes asciicast v2. On Windows it renders
existing casts with `--from-cast`. Install
[agg 1.9](https://docs.asciinema.org/manual/agg/) to export GIFs and
[Pillow](https://pillow.readthedocs.io/) to export PNGs. Images use
DejaVu Sans Mono, as the committed assets do, or Menlo or Consolas when
it is not installed; `--font` names other families.

```sh
python3 scripts/record.py --list
python3 scripts/record.py deck --profile narrow --format both
python3 scripts/record.py gallery --size 48x15 --format png \
  --sheet target/recordings/instruments.png
python3 scripts/record.py composition --size 54x16
```

Outputs go to `target/recordings` by default. Use `--rdd` with two local
builds to compare the same scene and profile. Profiles cover ordinary,
narrow, shallow, ASCII, and light terminals. Use `--size`, `--resize`,
`--keys`, or `--appearance` for a specific check. PNGs show the settled
scene by default. `--format png --at 1.2` selects a frame by time.
Compare raster and conventional graphics with `--graphics subcells`
or `--graphics characters`.

For native captures, point `watch` recording at the same scratch
`RDD_STATE_DIR` as an agent running against a loopback provider:

```sh
python3 scripts/record.py watch --state-dir /path/to/scratch/journal --seconds 20
```

Use the `waiting` scene to capture the observer before its first decision.

For both panes in one capture, record a split terminal with asciinema
in v2 format and render it with
`python3 scripts/record.py --from-cast session.cast --format both`.
The gallery uses fixed decisions. Captures of the observer replay
what the native integration actually recorded.

## Verify against real agents

Never test an integration against your everyday configuration. Install it
into a scratch directory (`--agent-dir`, `--config-dir`, or `--settings`),
start the agent with the same directory (`PI_CODING_AGENT_DIR`,
`OPENCODE_CONFIG_DIR` or `XDG_CONFIG_HOME`, or `claude --settings`), and
set `RDD_STATE_DIR` to a scratch directory too. A local OpenAI-compatible
fixture provider lets Pi and OpenCode run end to end without an account,
and shows exactly which model, effort, and guidance reached the provider.

When you describe a result, say how far it reached: settings requested
from the agent, settings the agent reported as configured, or settings
observed in a provider request. Say whether a real provider or a fixture
was used, and name the agent version.

## Upstream changes

Coding agents change their models, settings, and extension interfaces on
their own schedule. A new upstream release is not by itself a reason to
change RDD. When a change matters:

1. Check whether it affects an integration RDD has, using the agent's
   documentation or source for the version in question.
2. Prefer what the agent reports at runtime (its model list, efforts,
   thinking levels, or variants) over a list kept in RDD.
3. Where something cannot be discovered, keep it next to the adapter that
   needs it, with the source and version it came from.
4. Exercise the affected path against a scratch configuration, update
   [compatibility](docs/agents.md#compatibility), and note the version.

## Commits and pull requests

Commit subjects follow the
[organization's commit format](https://github.com/swarea/.github/blob/main/docs/commit-format.md):
`type: lowercase imperative subject`, for example `fix: reconcile held
pi draws with native settings`. Keep bodies short and put verification
in the pull request.

A pull request follows the
[organization's template](https://github.com/swarea/.github/blob/main/.github/PULL_REQUEST_TEMPLATE.md):
what changes, why, the checks actually run, and risk where there is one.
Leave out headings that do not apply.

The repository allows rebase merges only and deletes merged branches.
Wiki, discussions, and projects are off. [AGENTS.md](AGENTS.md) holds the
project's standing rules for people and coding agents alike.

## Releases

There are no releases yet. The Package workflow builds release archives
as workflow artifacts and publishes nothing. See
[distribution](docs/distribution.md).
