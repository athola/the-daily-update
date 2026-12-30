# ADR-004: Dual Error Strategy with thiserror and anyhow

## Status
Accepted

## Context
Callers of the API clients act on the kind of failure: a rejected key needs different
advice from a timeout. Elsewhere errors are mostly passed up and shown to the user, where
adding context matters more than matching on variants.

## Decision
- **api**: Use `thiserror`. Clients return `HttpError` for transport failures and
  unexpected responses. `GithubError` wraps it to add a missing user and the request limit.
- **connectors**: Use `thiserror`. Every connector returns `ConnectorError`, whose messages
  never show addresses, headers or `env` values. What a program writes to its error output is
  shown, and is the program's responsibility (ADR-008).
- **data, config, daily-update**: Use `anyhow::Result` for ergonomic error propagation
  with `.context()`.
- **fetch, app**: Turn failures into per-panel messages (`FetchUpdate::Error`,
  `PanelErrors`). Nothing may print while the TUI owns the terminal.
- **Log file**: Problems also go through the `log` crate to `daily-update.log`, including
  those with no place on screen, such as a failed company name lookup. Only this project's
  crates are logged: HTTP libraries log URLs, which can contain an API key.

## Consequences
### Positive
- API consumers can pattern-match on specific error variants for recovery logic
- Internal code avoids boilerplate `From` impls; `anyhow` handles conversion automatically
- Error messages carry contextual information through the `anyhow` chain

### Negative
- Two error libraries in the dependency tree; contributors must know which to use where
- Crossing the boundary (thiserror -> anyhow) is automatic, but the reverse requires
  downcasting

### Neutral
- This split aligns with the Rust ecosystem convention for library-vs-application error
  handling
