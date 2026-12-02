# Working on Roulette-Driven Development

This file is the canonical guidance for people and coding agents working in
this repository. `CLAUDE.md` imports it. Organization-wide rules live in
[swarea/.github](https://github.com/swarea/.github); this file adds what is
specific to RDD.

## Naming and language

- The product is **Roulette-Driven Development**, with the hyphen. Introduce
  it by that name, then use RDD. The repository, executable, directories,
  and configuration namespace stay `rdd`. The Cargo package is
  `roulette-driven-development`, which builds the `rdd` binary.
- The description is "A stochastic execution layer for coding agents." The
  tagline is "Let entropy decide."
- Everything committed is in English.

## Records

- Commits follow the organization's
  [commit format](https://github.com/swarea/.github/blob/main/docs/commit-format.md)
  with the types listed there, no scope, and subjects of about 70
  characters or less.
- Never add an AI co-author trailer or a "Generated with" footer to a
  commit, pull request, or issue. CI rejects such trailers in pull
  requests.
- Pull requests follow the organization's template: what changes, why,
  the verification actually run, and risk where there is one. Leave out
  headings that do not apply. Merge by rebase.
- Write for the reader of each surface. Records keep durable engineering
  facts, not session narratives, tool workflow, or local environment
  details. Limitations that affect users stay easy to find; resolved
  problems and hypothetical risks do not need repeating.
- State evidence at its actual level: settings requested from a host,
  configured by it, or observed in a provider request; a fixture provider
  or a real one; and the host version.

## Behavior that must not regress

- RDD selects only from candidates the user authorized. A project
  checkout or agent input never widens that set.
- Installers change only files and entries RDD owns, and removal leaves
  user settings, profiles, and other extensions as they were.
- RDD never grants permissions or changes sandbox or approval settings.
- When a draw cannot be applied, the host runs unmanaged and RDD says so.
  It never presents a stale or unapplied draw as current.
- The observer and terminal instruments present decisions. They never
  draw.

## Upstream agents

- Keep each agent's own terms and identifiers: Codex reasoning effort,
  Claude Code effort and model aliases, Pi thinking levels, OpenCode
  variants. Never map one agent's values onto another's, and never treat
  same-named levels as equivalent.
- Prefer values the agent reports at runtime. Knowledge that cannot be
  discovered lives next to its adapter, with its source and version, and
  versions exercised are recorded once, in
  [docs/agents.md](docs/agents.md#compatibility).
- A profile restricts what the agent offers; it never adds to it.

## Verification

See [CONTRIBUTING.md](CONTRIBUTING.md#develop). Test integrations against
scratch configuration directories and local fixture providers, never a
real user configuration. Never commit credentials, tokens, or `.env`
values. Secret scanning and push protection are enabled, but they are a
backstop: a leaked credential is rotated first and cleaned up second.

## Publication

The repository is public and developed in the open, and RDD is
pre-release. Tagging, creating releases, and publishing packages each
need a separate decision by the owner, and `publish = false` in
`Cargo.toml` stays until then. Pull request workflows run on standard
hosted runners without provider credentials.
