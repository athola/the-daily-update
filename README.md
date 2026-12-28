# The Daily Update

[![Built with Ratatui](https://img.shields.io/badge/Built_With-Ratatui-blue?logo=rust)](https://ratatui.rs/)
[![Rust](https://img.shields.io/badge/Rust-1.89%2B-orange?logo=rust)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

A terminal-based daily news aggregator that displays news headlines
alongside weather and stock market data. Built with Rust using a
Cargo workspace of 7 crates for modular compilation.

## Features

- **Instant startup** with cached data from previous sessions
- **Background refresh** fetches fresh data asynchronously on startup
- **Date navigation** browse saved headlines from the past 7 days
- **News headlines** from NewsAPI with source and relative timestamps
- **Stock watchlist** with configurable default symbols and a modal
  browser for adding/removing tickers; companies named in headlines are
  added automatically unless you removed them
- **Weather widget** (collapsible) for your default location, with
  temperature, conditions, and the most severe active NWS alert for US
  locations; expanded, it also shows the weather in the selected
  headline's city when it names one
- **Offline capable** shows cached data when network unavailable
- **Graceful degradation** each panel handles errors independently

## Installation

### Prerequisites

- Rust 1.89+ (install via [rustup](https://rustup.rs/))
- API keys from:
  - [NewsAPI](https://newsapi.org/) (free tier: 100 requests/day)
  - [OpenWeatherMap](https://openweathermap.org/api) (free tier: 60 requests/minute)
  - [Tiingo](https://www.tiingo.com/) (free tier: 50 requests/hour, 1,000/day)

### Build from Source

```bash
git clone https://github.com/athola/the-daily-update.git
cd the-daily-update
cargo build --release
```

The binary will be at `target/release/daily-update`.

## Configuration

### API Keys (Required)

Set your API keys via environment variables (recommended):

```bash
export NEWS_API_KEY="your-newsapi-key"
export WEATHER_API_KEY="your-openweathermap-key"
export TIINGO_API_KEY="your-tiingo-key"
```

Add these to your shell profile (`~/.bashrc`, `~/.zshrc`, etc.) for persistence.

### First Run

On first launch, and whenever an API key is missing or malformed, the app
runs a setup wizard that will:
1. Check for API keys in environment variables and the config file
2. Offer to ask for the missing ones
3. Ask for your default location, starting watchlist, and key bindings

The starting watchlist is used only until you have a saved one. After that,
edit it in the stock browser (`s`). The wizard and the config file accept any
Tiingo ticker; the browser lists your own stocks and 10 common ones.

### Config File

Preferences are stored in `~/.config/daily-update/config.toml` (on Linux;
other platforms use their standard configuration directory):

```toml
[general]
default_location = "New York, NY"
default_watchlist = ["SPY", "QQQ", "DIA"]
vim_mode = false

[ui]
theme = "dark"
```

Unknown settings are ignored, with a warning at startup. If the setup wizard
rewrites the file, the old one is kept beside it as `config.toml.bak`.

Keys you type into the setup prompt are saved in this file. On Linux and macOS
only you can read it. Keys from environment variables are never written to disk. `theme` is
reserved and has no effect yet.

Cached data is stored in `~/.local/share/daily-update/data.db` (on Linux;
other platforms use their standard data directory). Problems are logged beside it
in `daily-update.log`, without API keys.

## Usage

```bash
./target/release/daily-update
```

Or after adding to PATH:
```bash
daily-update
```

## Keybindings

### Date Navigation

| Key | Action |
|-----|--------|
| `Left/Right` | Show headlines saved for the previous/next day (past 7 days) |
| `d` | Jump to today |

NewsAPI's headlines endpoint has no date filter, so past days show what the
app saved while it was running.

### Navigation

| Key | Action |
|-----|--------|
| `Up/Down` | Select headline |
| `Tab` | Switch to next panel |

### Actions

| Key | Action |
|-----|--------|
| `r` | Refresh all data |
| `w` | Toggle weather widget expand/collapse |
| `s` | Open stock browser modal |
| `?` | Show help overlay |
| `q` | Quit application |

### Stock Browser Modal

| Key | Action |
|-----|--------|
| `Up/Down` | Navigate stocks |
| `Space` | Toggle stock in watchlist |
| `Enter` | Save changes |
| `Esc` | Cancel without saving |
| Type | Filter stocks by symbol or name |

### Vim Mode (Optional)

Enable in config with `vim_mode = true`:

| Key | Action |
|-----|--------|
| `j/k` | Select headline |
| `h/l` | Navigate dates |

## Architecture

```
the-daily-update/
├── crates/
│   ├── daily-update/   # Main binary
│   ├── app/            # Application state
│   ├── ui/             # TUI components (ratatui)
│   ├── data/           # Models, SQLite database
│   ├── api/            # API clients (news, weather, stocks)
│   ├── config/         # Configuration and setup wizard
│   └── fetch/          # Background data fetcher
└── docs/adr/           # Architecture Decision Records
```

Each crate compiles independently, reducing rebuild times during
development.

### Architecture Decision Records

Design rationale is documented in `docs/adr/`:

| ADR | Decision |
|-----|----------|
| [001](docs/adr/001-workspace-crate-decomposition.md) | Workspace crate decomposition |
| [002](docs/adr/002-sync-sqlite-with-arc-mutex.md) | Synchronous SQLite with `Arc<Mutex>` |
| [003](docs/adr/003-background-fetching-mpsc.md) | Background fetching via mpsc channels |
| [004](docs/adr/004-dual-error-strategy.md) | Dual error strategy (thiserror + anyhow) |
| [005](docs/adr/005-api-provider-traits.md) | API provider traits for dependency inversion |
| [006](docs/adr/006-concurrent-api-fetching.md) | Concurrent API fetching with `tokio::join!` |
| [007](docs/adr/007-cache-staleness-strategy.md) | Cached startup data and pruning |

## Development

Run `make help` to list all targets. The common ones:

```bash
make run          # Run the application
make test         # Run all tests (unit and integration)
make lint         # Run clippy with strict warnings
make ci           # Full CI pipeline (fmt-check, lint, test, build)
```

### Pre-commit Hooks

Install pre-commit hooks to run validation before each commit:

```bash
pre-commit install
```

The hooks check formatting and run clippy and the tests when a commit changes Rust
code or Cargo files. The same checks run on every pull request.

## License

MIT
