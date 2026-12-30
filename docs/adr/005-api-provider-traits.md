# ADR-005: API Provider Traits for Dependency Inversion

## Status
Accepted (amended: news comes from connectors, see ADR-008)

## Context
Concrete API clients (OpenWeatherMap with NWS alerts, Tiingo) make real HTTP calls, which makes unit
testing slow, flaky, and dependent on API keys. The fetch and app crates should not
be tightly coupled to specific providers.

## Decision
Define async traits in the api crate:

- `WeatherProvider` -- fetches current conditions and alerts
- `StocksProvider` -- fetches quotes, including company names

The weather client finds a place's coordinates with OpenWeatherMap's Geocoding API, once
per location and session, then requests the weather by coordinates. OpenWeatherMap has
deprecated its lookup by city name, which is now used only for places the Geocoding API
does not find.

Concrete clients implement these traits. `BackgroundFetcher` is generic over them and
defaults to the concrete clients.

## Consequences
### Positive
- The whole fetch sequence is tested with fake providers, and GitHub with a local server
- Satisfies the Dependency Inversion Principle; high-level modules depend on abstractions
- Swapping a provider (e.g., replacing OpenWeatherMap) requires
  a new trait implementation, plus the default type and `BackgroundFetcher::new`.
  Replacing Tiingo also means checking the stock browser's built-in list

### Negative
- Async traits need `impl Future` return types, adding some syntax overhead

### Neutral
- Provider traits also serve as living documentation of each API's expected contract
