# ADR-001: Workspace Crate Decomposition

## Status
Accepted (amended: connectors and ranking added)

## Context
The Daily Update is a TUI application that aggregates news, weather, and stock data.
A monolithic single-crate design would couple presentation, networking, persistence,
and configuration concerns together, making the codebase harder to test and evolve.

## Decision
Decompose the project into a Cargo workspace with 9 crates arranged as a directed
acyclic graph:

- **config** (leaf) -- settings, setup wizard, environment handling
- **data** (leaf) -- SQLite schema and persistence types
- **api** (depends on config, data) -- provider traits and concrete API clients
- **connectors** (depends on api, config, data) -- sources of stories (ADR-008)
- **ranking** (depends on config, data) -- order of the feed (ADR-009)
- **fetch** (depends on connectors, api, data, config) -- background orchestration of API calls
- **app** (depends on fetch, ranking, api, data, config) -- application state machine
- **ui** (depends on app, ranking, data) -- Ratatui-based TUI rendering
- **daily-update** (binary, depends on ui, app, data, config) -- entry point

## Consequences
### Positive
- Clean DAG ensures no circular dependencies
- Independent crates compile in parallel, improving build times
- Clear ownership boundaries make code review and refactoring easier
- Leaf crates (config, data) can be tested in isolation

### Negative
- Nine `Cargo.toml` files to maintain, although shared versions are set once in the root manifest
- New contributors must understand the crate graph before making cross-cutting changes

### Neutral
- Workspace-level `Cargo.lock` ensures reproducible builds across all crates
