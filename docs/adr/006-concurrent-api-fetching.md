# ADR-006: Concurrent API Fetching with tokio::join!

## Status
Accepted (amended: weather and stocks no longer wait for news; news is a list of connectors)

## Context
The application fetches data from three API sources (news, weather, stocks). Calling
them sequentially serializes network latency, resulting in a total wait time equal to
the sum of all three round trips.

## Decision
Fetch all three, and the reader's GitHub projects (ADR-010), concurrently using
`tokio::join!`. News is itself a group of connectors
that run together, each with a deadline (ADR-008). None needs another's result: weather is
for the user's default location, and stocks for the watchlist.

Two kinds of request follow later, each on its own: a stock newly named in a headline, and
the weather in the selected headline's city once the expanded weather widget shows it.

An earlier version fetched news first, because the lead story chose the weather location.

## Consequences
### Positive
- Total fetch latency is that of the slowest source instead of the sum of all three
- One slow or failing source does not delay the others
- `tokio::join!` is straightforward and does not require manual task management

### Negative
- A stock first named in today's headlines appears a moment after the rest
