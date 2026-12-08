# Security

## Reporting a vulnerability

Report security problems privately, with GitHub's [Report a vulnerability](https://github.com/paulovillarroel/corral-term/security/advisories/new) form, not in a public issue. Only the maintainer sees the report, so the problem doesn't become public before there is a fix. It helps to include what you ran and what happened, `corral --version`, your system (Linux, WSL or macOS) and what `corral doctor` prints.

If the form isn't there, open an issue that asks for a private way to report, without the details.

The fix ships in a new version, and the advisory is published once that version is out.

## Supported versions

Only the latest release gets fixes, and `corral update` moves to it. Opening the workspace, Corral tells you when there is a new one, unless the check is off: the `sensitive` profile and `corral config update_check off` turn it off. Then, after 30 days without a look, the palette and the variables pane say how long it has been, and `corral update` looks when you run it.

## What counts

The [threat model](https://corral-term.dev/docs/threats.html) says what Corral protects, from whom, and what it leaves to the agent's own permissions, to the machine and to you. A report is in scope when one of those protections fails, for example:

- An agent's `corral eval` runs code without the approval your settings ask for, or an agent loosens the rules (`corral config`, `corral profile`) without your yes in the popup.
- With restricted output, review mode or a sensitive session, the agent gets values the [security model](https://corral-term.dev/docs/security.html) says it doesn't.
- Another user on the machine reads or drives your sessions, or a web page gets answers from Corral's local servers.
- Corral uses a program it downloaded without checking its SHA-256, or its own package without checking the attestation when the GitHub CLI is installed and logged in.

Out of scope, as the threat model explains:

- What approved code does. Corral is not a sandbox: approved code can do whatever your user can.
- Code that gets past `balanced` by hiding what it runs. `balanced` reads the code and matches calls by name, a convenience rather than a barrier; when every request should wait for you, use the `standard` or `sensitive` profile.
- An agent or another program acting with your user's rights outside Corral: its own shell, editing Corral's files, typing into panes. The agent's own permissions are what close this.
- What rig, pak, uv and your system's package manager fetch, the packages you install, and what your agent sends to its model provider.
