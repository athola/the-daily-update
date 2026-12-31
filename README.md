# The Daily Update

[![Built with Ratatui](https://img.shields.io/badge/Built_With-Ratatui-blue?logo=rust)](https://ratatui.rs/)
[![Rust](https://img.shields.io/badge/Rust-1.89%2B-orange?logo=rust)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

A terminal-based daily news aggregator that displays stories from the
sources you choose, ordered by your interests and their popularity,
alongside weather and stock market data.

## Features

- **Instant startup** with cached data from previous sessions
- **Background refresh** fetches fresh data asynchronously on startup
- **Date navigation** browse saved headlines from the past 7 days
- **Stories from many sources**: NewsAPI, Hacker News, Lobsters, any
  RSS, Atom or JSON feed, your own scripts, and MCP servers
- **A feed ordered for you** by topics you choose and by how fast stories
  take off, with a line that says why the selected one is there
- **Stock watchlist** with configurable default symbols and a modal
  browser for adding/removing tickers; companies named in NewsAPI headlines are added
  automatically unless you removed them
- **Weather** (`w` for more) for your default location, with
  temperature, conditions, and the most severe active NWS alert for US
  locations; expanded, it also shows the weather in the selected
  NewsAPI headline's city when it names one
- **On your phone** as a web page, as the app itself in a browser, and as data for a widget
- **Works offline** with the data saved before
- **Separate errors**: a source that fails does not affect the others

## Installation

### Prerequisites

- Rust 1.89+ (install via [rustup](https://rustup.rs/))
- On Linux: a C compiler, `pkg-config` and the OpenSSL headers (`libssl-dev` or
  `openssl-devel`)
- API keys from these providers. The setup wizard asks for the ones from OpenWeatherMap and
  Tiingo. With `--no-setup` the app starts without them, and so does `daily-update phone`:
  - [NewsAPI](https://newsapi.org/) (free tier: 100 requests/day), optional: Hacker
    News, Lobsters and your own sources need no key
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

### API Keys

Set your API keys via environment variables (recommended):

```bash
export NEWS_API_KEY="your-newsapi-key"
export WEATHER_API_KEY="your-openweathermap-key"
export TIINGO_API_KEY="your-tiingo-key"
```

`NEWS_API_KEY` is needed only while the `newsapi` connector is enabled.

Add these to your shell profile (`~/.bashrc`, `~/.zshrc`, etc.) for persistence.

### First Run

On first launch, and whenever an API key is missing or malformed, the app
runs a setup wizard that will:
1. Check for API keys in environment variables and the config file
2. Offer to ask for the missing ones
3. Offer to turn NewsAPI off if its key is missing
4. Ask for your default location, starting watchlist, and key bindings

The starting watchlist is used only until you have a saved one. After that,
edit it in the stock browser (`s`). The wizard and the config file accept any
Tiingo ticker; the browser lists your own stocks, 10 common ones and those you removed.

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

The setup wizard writes every section, including the three default sources. Edit those
instead of adding a second section of the same name.

Unknown settings are ignored, with a warning at startup. A wrong value in a `[[connectors]]`
entry stops only that source and is shown in the news panel. Any other wrong value, or text
that is not TOML, stops the app with the number of the line. If the setup wizard rewrites a
file with comments or unknown settings, the old one is kept beside it as `config.toml.bak`.

Keys you type into the setup prompt are saved in this file, as `news_api_key`,
`weather_api_key` and `tiingo_api_key` under `[apis]`. Environment variables come first. On
Linux and macOS only you can read it. Keys from environment variables are never written to
disk. `theme` is reserved and has no effect yet.

Cached data is stored in `~/.local/share/daily-update/data.db` (on Linux;
other platforms use their standard data directory). Problems are logged beside it
in `daily-update.log`, without API keys.

### Sources

Each `[[connectors]]` entry in the config file is a source of stories. Without any, the app
uses `newsapi`, `hackernews` and `lobsters`. To turn all of them off, replace the entries
with `connectors = []` at the top of the file.

```toml
[[connectors]]
type = "hackernews"
list = "top"                    # or new, best, ask, show, job

[[connectors]]
type = "lobsters"
tags = ["rust", "linux"]        # or list = "hottest" or "newest"

[[connectors]]
type = "feed"                   # RSS, Atom, JSON Feed or other JSON
name = "LWN"
url = "https://lwn.net/headlines/rss"
weight = 1.5

[[connectors]]
type = "command"                # a program that prints any of those formats
name = "notes"
command = "/home/me/bin/my-notes"
args = ["--json"]

[[connectors]]
type = "mcp"                    # a Model Context Protocol server
name = "tracker"
url = "https://example.com/mcp" # or command, args and env to start one
headers = { Authorization = "Bearer ${TRACKER_TOKEN}" }
tool = "recent_items"           # or resource = "feed://recent"
arguments = { count = 20 }
```

Every type also takes:

| Setting | Meaning | Default |
|---------|---------|---------|
| `name` | Name to show and to save stories under. Two enabled entries need different names | the type |
| `enabled` | `false` turns it off and keeps its settings | `true` |
| `weight` | How much its stories count: 2 doubles their score | `1` |
| `limit` | Most stories to take, up to 100 | `30` |

Lobsters gives at most 25 stories. The panel shows the best 50 of all sources. After a change
of `name`, stories saved under the old one are no longer shown.

`newsapi` takes a `country` (default `us`). `feed` takes `headers`, and so does `mcp` with a
`url`. In web addresses, `headers` and `env`, `${NAME}` is replaced by that environment
variable, so tokens can stay out of the file.

`command` and `mcp` entries run programs with your own rights, so add only ones you trust.
The last line that such a program writes to its error output can be shown and logged, so it
should not contain secrets.

JSON can be a list of stories or an object that holds one, and JSON lines work too. Common
names such as `title`, `url`, `score` or `points`, `comments` and `published_at` are found
by themselves. An object that is not in a list counts as a story if it has a link or an
`id`. For other names, `feed`, `command` and `mcp` entries can say where they are. A path
that starts with a slash is a [JSON Pointer](https://www.rfc-editor.org/rfc/rfc6901):

```toml
[[connectors]]
type = "feed"
name = "example"
url = "https://example.com/api/list"
items = "/data/children"
fields = { title = "/data/title", url = "/data/link", score = "/data/votes" }
```

`fields` can name `title`, `url`, `id`, `source`, `score`, `comments`, `published` and `tags`.

To add a type of source in Rust, see [ADR 008](docs/adr/008-story-connectors.md).

### Interests and Order

```toml
[interests]
mute = ["sponsored"]            # hide stories with these words or phrases

[interests.topics]              # words or phrases, and how much they matter
rust = 2
"open source" = 1
crypto = -1                     # below zero pushes stories down

[ranking]
virality = 0.5                  # 0: only interests, 1: only popularity
half_life_hours = 24            # a story loses half its score in this time
diversity = 0.3                 # 0 to 1: spread similar stories and sources
explore = 0.1                   # 0 to 0.5: share of places for stories outside your topics
```

Topics and muted words are looked for in the headline, the tags and the name of the source, as
whole words: `mute = ["hacker"]` hides everything from Hacker News.

Popularity means how fast a story gathers points and comments compared with what is usual at
its own source and for its age, so a small site can compete with a large one. `↑` marks
stories up to a day old at three times the usual pace or more, and `◇` marks those shown to
widen your view. A story that is both shows only `↑`.
[ADR 009](docs/adr/009-feed-ranking.md) explains the formula.

### GitHub Projects

```toml
[github]
user = "your-github-name"       # whose public repositories to use

[github.projects]               # optional: your own words for a project
my-app = ["ratatui", "sqlite"]
old-experiment = []             # leave this one out
```

This adds a view, reached with `m`, of only the stories that fit your projects. The
selected story says which one. The app looks at your ten most recently changed public repositories,
without forks and archived ones, and searches the news for each one's main language and topics.
Languages with everyday names, such as Go or C, count only as a story's tag, although
"golang" in a headline counts for Go. Topics are set on the repository's GitHub page, under
"About".

Words under `[github.projects]` replace GitHub's. They also work for private repositories, and
without `user`. No GitHub token is needed.

## Usage

```bash
./target/release/daily-update
```

Or after adding to PATH:
```bash
daily-update
```

With `--no-setup` it starts without the wizard, and missing keys are shown in the panels.

### On a Phone

```bash
daily-update phone [FOLDER]
```

This fetches the news once and writes a web page into the folder, by default `phone` beside
`data.db`. The page shows the same views, weather and stocks as the app, and adapts to small,
large and folding screens. `today.json` in the same folder holds the same data for a widget
or a script. A missing key does not stop it: the page says which one is missing.

To reach it from a phone, use [Tailscale](https://tailscale.com/), a private network between
your own devices. On Linux with systemd, and with `tmux` and
[`ttyd`](https://github.com/tsl0922/ttyd) 1.7.7 or newer installed, `make install-phone`
installs the app and starts two user services:

- a timer that writes the page every 30 minutes
- the app itself in a browser, with buttons for the keys that a phone lacks

Run it again after an update. The services stop when you log out, unless you allow them to go
on, which also starts them with the computer:

```bash
loginctl enable-linger
```

The timer makes 48 of the 100 requests a day that NewsAPI allows without payment. The app counts
towards the same limit when it starts and when you press `r`.

Services do not see the variables from your shell profile, so put the API keys in the config
file. The app in the browser never asks for keys. Then connect both to Tailscale, on a port that
`tailscale serve status` does not list yet. On Linux, a folder and a socket need `sudo`, and the
socket needs Tailscale 1.94 or newer:

```bash
sudo tailscale serve --bg --https=8450 ~/.local/share/daily-update/phone
sudo tailscale serve --bg --https=8450 --set-path=/terminal unix:$XDG_RUNTIME_DIR/daily-update/terminal.sock
```

Open the address that it prints in Safari, and add it to the Home Screen from the Share menu.

- Everyone in your Tailscale network whose access rules allow it can read the page and use the
  app, including its watchlist. The app in the browser has no way to a shell.
- `tailscale funnel` makes a port public. Do not use it for this one: the page has no password.
- To undo it: `sudo tailscale serve --https=8450 off`, then
  `systemctl --user disable --now daily-update-phone.timer daily-update-terminal.service`.

iOS does not allow a web page as a widget, but the free app
[Scriptable](https://scriptable.app/) can show one on the Home and Lock Screen:

1. Copy [`contrib/phone/widget.js`](contrib/phone/widget.js) into a new script and run it.
   Enter the address of the page.
2. Add a Scriptable widget and choose the script. Its parameter can name a view, such as
   `Rising`.

The bar beside a story fills with its pace, and is full only where the app shows `↑`. `~` marks
an age that counts from when the story was first seen. If the computer does not answer, the
widget keeps the last news and says how old it is. It does not update itself: after an update of
the app, copy it again.

[ADR 011](docs/adr/011-phone.md) compares the ways to do this.

## Keybindings

### Date Navigation

| Key | Action |
|-----|--------|
| `Left/Right` | Show headlines saved for the previous/next day (past 7 days) |
| `d` | Jump to today |

Sources only give their current stories, so past days show what the
app saved while it was running.

### News

| Key | Action |
|-----|--------|
| `m` | Switch between For you, Rising, Latest and, if set up, your GitHub projects |
| `c` | Show one source, the next, or all |
| `[` / `]` | Count interests / popularity more, until you quit |

### Navigation

| Key | Action |
|-----|--------|
| `Up/Down` | Select headline |
| `Tab` | Highlight the next panel |

### Actions

| Key | Action |
|-----|--------|
| `r` | Refresh all data |
| `w` | Show more or less about the weather |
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
│   ├── api/            # API clients (weather, stocks, GitHub) and shared HTTP code
│   ├── connectors/     # Sources of stories
│   ├── ranking/        # Order of the feed
│   ├── config/         # Configuration and setup wizard
│   └── fetch/          # Background data fetcher
├── contrib/phone/      # Services for the page and the app on a phone
└── docs/adr/           # Architecture Decision Records
```

### Architecture Decision Records

The reasons for the design are in `docs/adr/`:

| ADR | Decision |
|-----|----------|
| [001](docs/adr/001-workspace-crate-decomposition.md) | Workspace crate decomposition |
| [002](docs/adr/002-sync-sqlite-with-arc-mutex.md) | Synchronous SQLite with `Arc<Mutex>` |
| [003](docs/adr/003-background-fetching-mpsc.md) | Background fetching via mpsc channels |
| [004](docs/adr/004-dual-error-strategy.md) | Dual error strategy (thiserror + anyhow) |
| [005](docs/adr/005-api-provider-traits.md) | API provider traits for dependency inversion |
| [006](docs/adr/006-concurrent-api-fetching.md) | Concurrent API fetching with `tokio::join!` |
| [007](docs/adr/007-cache-staleness-strategy.md) | Cached startup data and pruning |
| [008](docs/adr/008-story-connectors.md) | Story connectors, built in and custom |
| [009](docs/adr/009-feed-ranking.md) | Ranking by interests and popularity |
| [010](docs/adr/010-github-projects.md) | News for the reader's GitHub projects |
| [011](docs/adr/011-phone.md) | The news on a phone |
| [012](docs/adr/012-content-sized-layout.md) | Panels as large as their content |

## Development

Run `make help` to list all targets. The common ones:

```bash
make run          # Run the application
make test         # Run all tests (unit and integration)
make lint         # Run clippy with strict warnings
make test-phone   # Test the phone page and widget (needs Node.js 20 and Chrome or Chromium)
make ci           # Full CI pipeline (fmt-check, lint, test, test-phone, build)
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
