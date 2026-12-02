# Security

## Reporting

Report a vulnerability privately, through GitHub's private vulnerability
reporting for this repository:
[Security → Report a vulnerability](https://github.com/swarea/rdd/security/advisories/new).
Never put one in a public issue or pull request. Include the RDD commit,
the operating system, the agent and its version, and the smallest profile
that shows the problem.

RDD is pre-release and maintained by one person. Expect a first reply
within a week; there is no bounty and no guaranteed response time. Fixes
land on `main`, which is the only supported version until there is a
release.

## What RDD touches

RDD runs with your user's permissions and changes only what you ask it to:

- `rdd integrate pi` and `rdd integrate opencode` write one extension file
  into the agent's user configuration directory. `rdd integrate claude`
  adds two hook entries to your Claude Code user settings. Each records
  the absolute path of the `rdd` binary, which the agent then runs. Keep
  that binary where only you can write it.
- The profiles (`rdd.json`) decide which models RDD may select. Pi and
  OpenCode read them from your user configuration directory. The Claude
  Code hooks read the profile beside the settings file they were
  installed into, so install them into your user settings.
- The decision journal stays in your local state directory, readable only
  by your user on Unix. It holds identifiers and drawn settings, not
  prompts or task content.

## Scope

In scope: RDD selecting outside the authorized pool, an installer
changing settings it does not own, the journal or an extension leaking
prompt or credential content, and anything that lets a project or agent
widen what RDD may select.

Out of scope: what an agent does with the permissions it already has,
model substitution by a provider, and the agents' own vulnerabilities.
RDD is not a sandbox and does not change any permission, sandbox, or
approval setting.
