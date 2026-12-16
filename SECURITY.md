# Security policy

## Reporting a vulnerability

Please report security problems privately, by email, to **support@lovea.io**.

- Do not open a public GitHub issue for a vulnerability.
- Include the agent version, the operating system, and the steps to reproduce.
- Do not send your agent token or your GlassNet account details. If a report needs a token to reproduce, say so and we will arrange another way.

## Supported versions

Only the most recent `agent-v*` release receives security fixes. Older releases are not patched; update to the latest release.

## Updates

The agent never downloads or installs updates by itself. It talks only to the GlassNet Cloud URL in its config (for check-ins) and to the services you configured. To update, download the new release, verify it (see "Verify your download" in README.md), and install it yourself.

## Scope

In scope: this repository's agent code (`agent/` and `macagent/`) and its release workflow.
Out of scope: the GlassNet iOS app and the GlassNet Cloud service, which are reported the same way but are not in this repository.
