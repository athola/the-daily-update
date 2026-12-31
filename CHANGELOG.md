# Changelog

## 0.1.1 - Unreleased

### Added

- Stories from Hacker News and Lobsters, and from any RSS, Atom or JSON feed, local command
  or MCP server, set up as `[[connectors]]` in the config file
- News ordered by your interests and by how fast stories take off, with keys to change the
  view, the source and the balance. The selected story says why it is there.
- A view of only the stories that fit your GitHub projects, set up as `[github]` in the
  config file
- `daily-update phone` writes the news as a web page for a phone and as JSON for a widget.
  `make install-phone` keeps the page fresh and offers the app itself in a browser.
  Weather and stocks drift past at the top: swipe to go faster, tap to pause.
  An app that is open shows what the timer fetched for the page.
  `contrib/phone/widget.js` is a widget for iPhone and iPad.
- The selected story in full, with its address, where the terminal is large enough
- Company names for any stock, looked up from Tiingo
- A starting watchlist, set in the setup wizard or as `default_watchlist` in the config file
- The most severe active National Weather Service alert for US locations
- A log file, `daily-update.log`, beside the database
- The weather in the selected NewsAPI headline's city, in the expanded weather panel

### Changed

- News fills the space that stocks and weather do not need, which shows about 30 to 80 percent
  more stories. Points, age and other details are in columns and are no longer cut off.
- Stocks are rows instead of at most six cards, with more of them where there is width. The
  weather no longer covers them.
- `NEWS_API_KEY` is needed only while the NewsAPI connector is enabled. The setup wizard
  offers to turn it off.
- Without `[[connectors]]` in the config file, news comes from NewsAPI, Hacker News and
  Lobsters
- Building needs Rust 1.89 or later, for a SQLite version without a known vulnerability
- The weather panel always shows your default location. It used to follow the lead story.
- Places are found with OpenWeatherMap's Geocoding API instead of its deprecated city lookup
- News, weather and stocks are fetched at the same time
- Past days show the headlines saved while the app was running
- The setup wizard also runs when an API key is malformed. Closing its input cancels it
  without saving.
- Databases from 0.1.0 are upgraded when they are opened. No action is needed. Before going
  back to 0.1.0, copy `config.toml` and `data.db`: its setup wizard overwrites the config file
  without a copy, and each refresh deletes the saved news.
- On Linux and macOS, only the owner can read the config file. The permissions of an
  existing file are tightened when the app starts.
- Unknown settings in the config file are named at startup. If setup rewrites a file with
  comments or unknown settings, the old one is kept as `config.toml.bak`.
- API keys set in the environment are never written to the config file
- A `TZ` that is not a usable time zone is reported at startup. The computer's own time zone
  is used instead.
- Help and quit come first in the status bar, so they are visible on a narrow terminal

### Fixed

- A stock named in a headline no longer replaces the rest of the watchlist
- Saving the stock browser no longer deletes stocks that it does not list
- Stocks you remove are no longer added back by headlines
- Old news is deleted at startup
- Two running copies of the app no longer undo each other's watchlist, fail with "database is
  locked" or lose lines of the log
- The text of a weather alert is no longer cut after 80 characters
- API keys no longer appear in error messages, and are not sent on when a request is
  redirected to another host
- Errors appear in their panels instead of being printed over the interface
- The app no longer crashes in short terminals, and restores the terminal when it crashes
  or is told to stop
- Closing the terminal window ends the app
- The stock browser's filter accepts punctuation, as in "S&P"
- Dates work in time zones where the clock skips midnight
- Failed connections say why, for example that the host was not found
- A watchlist that could not be saved at first is saved with the next stock that is added
- Refreshing also updates the past day on screen
- An empty news panel says why it is empty, and several errors are listed and counted
- Characters typed with AltGr on Windows are no longer taken for shortcuts
- The help window can be closed by its own instruction in low terminals, and the status bar is
  the last line of tall ones

## 0.1.0

First version: news, weather and stocks in the terminal, with a local cache.
