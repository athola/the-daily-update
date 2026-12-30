# ADR-008: Story Connectors

## Status
Accepted (replaces the `NewsProvider` trait of ADR-005)

## Context
News came only from NewsAPI. Readers want Hacker News and Lobsters beside it, and sources
that this project cannot know about, without waiting for a release.

## Decision
A source of stories is a `Connector`: one method, `fetch`, that returns a list of `Story`
values. A problem to show can come with them, such as "9 of 10 stories missing", because a
short list looks complete by itself. `REGISTRY` in the connectors crate maps the `type` of
a `[[connectors]]` entry to the function that builds it. The number of connectors is only
known once the config file is read, so they are trait objects, unlike the weather and
stock clients.

There are two ways to add a source:

- **In Rust**: implement `Connector`, write its build function, and add a line to
  `REGISTRY`. `newsapi`, `hackernews` and `lobsters` work this way.
- **In the config file**: `feed` reads RSS, Atom, JSON Feed and other JSON over HTTP,
  `command` reads the output of a program, and `mcp` asks a Model Context Protocol server,
  started as a program or reached over HTTP. All three share one parser.

Rules that keep connectors apart:

- They run at the same time, each with a 45 second deadline, and report errors under their
  own name. One that fails keeps its previous stories, and those are not deleted for being
  old until a week after they were fetched.
- Stories are stored under the connector's name, so two enabled entries need different
  names. An entry with a mistake is reported in the news panel without its values.
- Error messages never show addresses, headers or `env` values, which can hold a token.
  Those options can refer to environment variables as `${NAME}`. From addresses that the
  reader chose, only the status of an error page is shown, as many servers repeat the
  requested address in the page.
- The last line that a program writes to its error output is shown and logged. It is often
  the only explanation, such as "token expired", so a program must keep secrets out of it.
- Programs are started without a shell, do not receive this app's API keys, and are killed
  with everything in their process group when the fetch ends or the app exits. A program
  that starts another in a session of its own, as `setsid` does, has to stop it by itself.
  An MCP server first gets two seconds to end by itself. The app starts MCP servers itself
  instead of through the client library, which cannot stop them while the app is quitting.
- The size of an answer and the number of tags of a story are limited.

Issues #10 and #11 asked for a window for each site with its top 10. There is one list
instead: a terminal has room for few windows, a story on two sites would appear twice, and
interests could not order stories across sites. `c` shows one site at a time, with up to 50
stories. Filters are changed in the config file; editing them in the app is not built.

### Alternatives considered
- **A list of RSS addresses only**: simple, but RSS carries no points or comments, which
  the ranking needs.
- **Plugins as shared libraries**: Rust has no stable binary interface, and a plugin could
  crash the app.
- **WebAssembly plugins**: safe, but a large runtime for something a script can do.
- **Commands only**: covers everything, but makes each reader write a script for a feed.

## Consequences
### Positive
- Any program that prints JSON or RSS is a source
- `NEWS_API_KEY` is needed only while a `newsapi` connector is enabled
- The fetch sequence is still tested with fake connectors

### Negative
- `command` and `mcp` run programs named in the config file with the reader's own rights.
  Whoever can change that file can run code, as with a shell profile
- The MCP client library is the project's largest dependency

### Neutral
- Only headlines from `newsapi` add stocks to the watchlist or name a city for the weather.
  "Apple" on a technology site is rarely about its shares
