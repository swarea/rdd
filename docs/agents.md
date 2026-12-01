# Native agent startup

Nominate agents explicitly. RDD checks that every nominated executable is
on PATH and stops if a required catalog is unavailable. Each agent gets
equal odds regardless of catalog size. When delegating, RDD keeps the
current directory and environment. Unix replaces RDD with the agent in
the same process. Windows starts the agent with inherited streams and
returns its exit status.

| Agent | Model and effort | How strategy reaches the agent |
| --- | --- | --- |
| Codex | The local app server advertises picker-visible models and model-specific efforts. RDD sends the selected identifiers as startup overrides. | Appended to the supplied task in the native prompt. |
| Claude Code | Inherits the agent’s settings or samples explicitly supplied model IDs. An explicit effort requires a single model. | Appended to the default system prompt using the agent’s additive option. |
| OpenCode 2 | Inherits the agent’s settings or samples explicitly supplied `provider/model` IDs. Effort is inherited. Interactive mode uses `opencode mini`. | Appended to the supplied task in the native prompt. |

A harness can use more than one provider. A Codex draw uses the configured
provider or an explicit `model_provider` config override. An OpenCode model
ID identifies its provider separately from the OpenCode harness. Claude Code
uses its configured provider. RDD uses each host’s existing authentication.

```sh
rdd run claude --model sonnet --effort high
rdd run opencode --model provider/model --prompt 'Explain the build'
rdd run codex --headless --prompt 'Explain the build' -- --sandbox read-only --json
```

Supply one `--model` to fix the model or repeat it to supply a candidate
list. Codex requires those IDs to appear in its catalog. An explicit Codex
effort filters the catalog to models that advertise it. Claude Code and
OpenCode accept user-supplied candidates and validate availability at
execution. A configured candidate or an advertised model still depends on
host access. RDD reports the configuration it requests before delegation.

Use `--headless` for Codex `exec`, Claude Code `--print`, or OpenCode `run`.
Codex and OpenCode require a task in `--prompt` so RDD can include the selected
strategy. Interactive Claude Code can start before a task is entered.

## Native options

For a fixed agent, pass supported native startup options after `--`. Put
RDD options, including task and model selection, before that separator.

- Codex accepts `--config`, `--cd`, `--sandbox`, `--ask-for-approval`,
  `--add-dir`, `--image`, feature overrides, and mode-specific output or
  presentation options. Discovery also receives `--config`, `--cd`, and
  feature overrides. `--ask-for-approval` is interactive. For headless launches,
  pass native settings with `--config`. Use the ordinary CLI for a remote endpoint
  or a named profile whose catalog RDD cannot resolve.
- Claude Code accepts `--settings`, `--setting-sources`, `--permission-mode`,
  tool options, `--add-dir`, and print options. A supplied
  `--append-system-prompt` is kept alongside the strategy.
- OpenCode accepts `--standalone`, `--agent`, and headless output and
  attachment options.

The launcher starts fresh sessions and rejects native model, effort,
continuation, and subcommand arguments. Use the agent directly for session
continuation. For a mixed pool, keep native settings in each agent’s own
configuration and use the common RDD options on the command line.

[Codex App Server](https://developers.openai.com/codex/app-server) ·
[Claude Code CLI](https://code.claude.com/docs/en/cli-reference) ·
[OpenCode CLI](https://opencode.ai/docs/cli/)

[Manual review and Claude Code recovery](interaction.md)
