# ADR-007: Cached Startup Data and Pruning

## Status
Accepted (amended: staleness thresholds removed)

## Context
Showing nothing until the network responds makes startup feel slow and leaves the app
useless offline. Without pruning, the SQLite database could keep old news indefinitely.

## Decision
On startup, delete news older than 7 days, display whatever the database holds, then
always start a background refresh.

An earlier version of this ADR also specified per-domain staleness thresholds
(`CacheConfig`, `is_stale`) for skipping API calls while cached data was fresh. The
helpers were never called outside tests, so they were removed. Reintroduce them together
with the check in `fetch` if API quota becomes a concern.

## Consequences
### Positive
- Instant startup, and cached data remains visible when offline
- Bounded news retention without a background cleanup task

### Negative
- Every launch uses API quota, even when the cache is fresh
