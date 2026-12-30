# ADR-007: Cached Startup Data and Pruning

## Status
Accepted (amended: staleness thresholds removed; news history kept)

## Context
Showing nothing until the network responds makes startup feel slow and leaves the app
useless offline. Without pruning, the SQLite database could keep old news indefinitely.

## Decision
On startup, delete news older than 7 days, or last fetched that long ago if it has no date
or one in the future. After that, display whatever the database
holds, and always start a background refresh.

Each fetch adds to the stored news, replacing earlier copies of the same story, and
startup shows the latest batch of each connector. The `batches` table holds the time of
that batch, so startup need not search the history for it, and a source that has nothing
to show now stays empty. How many points and comments a story had at each fetch is kept
too, so the ranking can see its pace (ADR-009). Date navigation reads past days from this history,
because NewsAPI's `top-headlines` endpoint has no date parameter. Weather is stored under
the location that was requested, since the provider's name for a place can differ.

An earlier version of this ADR also specified per-domain staleness thresholds
(`CacheConfig`, `is_stale`) for skipping API calls while cached data was fresh. The
helpers were never called outside tests, so they were removed. Reintroduce them together
with the check in `fetch` if API quota becomes a concern.

## Consequences
### Positive
- Instant startup, and cached data remains visible when offline
- Bounded news retention without a background cleanup task
- Startup stays quick as the history grows
- Browsing past days works offline and uses no API quota

### Negative
- A past day shows only headlines fetched while the app was running
- Every launch uses API quota, even when the cache is fresh
