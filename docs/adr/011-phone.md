# ADR-011: The News on a Phone

## Status
Accepted

## Context
The app runs in a terminal on a computer. Readers want to see it, use it and have it as a
Home Screen widget on a phone, first of all on an iPhone Duo. Safari there is
[382 to 951 points wide](https://ppc.land/safari-27-1-on-iphone-duo-runs-web-pages-from-382-to-951-pixels-wide/),
depending on how it is folded and held. iOS keyboards have no `Esc`, `Tab` or arrow keys, and
iOS does not let a
[web app have a widget](https://www.magicbell.com/blog/pwa-ios-limitations-safari-support-complete-guide).

## Decision
`daily-update phone` fetches once and writes **plain files**: a page, and the same data as
`today.json`. The app does not listen on the network. A timer runs the command every 30
minutes, which stays within NewsAPI's 100 requests a day.

[Tailscale Serve](https://tailscale.com/docs/features/tailscale-serve) carries the files to the
phone over HTTPS, inside the reader's private network.

The app itself is reached through **`ttyd` and `tmux`**, on the same address under `/terminal`.
`ttyd` listens on a socket that only the reader's account can open, and refuses requests
without the header in which Tailscale names the sender. `tmux` keeps one app running, so
opening the page again fetches nothing. All its keys are removed, so it opens no shell, and it
ends with the app. It does not start if the file that removes them is missing. The page around
it has buttons for the missing keys.

The widget is a **script for [Scriptable](https://scriptable.app/)**, a free app, and reads
`today.json`. The reader enters the address on the phone, so it is in no file.

The files can be read by their owner only. Error messages of the reader's own programs are
left out of them, since such a message can hold anything.

### Alternatives considered
- **An SSH app with `tmux`**: needs no code, but needs an SSH server that gives a whole shell,
  and small text and special keys make it hard to read news on a closed phone.
- **Only the terminal in a browser**, with `ttyd` or
  [remobi](https://github.com/connorads/remobi): the whole app, but 45 columns on a closed
  phone, no links to tap, and nothing that a widget can read.
- **A web server in the app**: could answer live, but would need its own login, certificates
  and a program that always runs.
- **A native app with WidgetKit**: the best widget, but needs a Mac, and without a paid Apple
  account it
  [stops after 7 days](https://developer.apple.com/help/account/basics/about-your-developer-account).
- **A widget in the Claude app**: needs no other app, but
  fetches from port 443 only, which often belongs to another service already.
- **Publishing the page on the internet**: works without Tailscale, but shows the reader's
  interests, location and stocks to anyone who finds the address.

## Consequences
### Positive
- No new port is open to the local network or the internet
- The page, a widget and any script use the same data
- A phone never waits for a news source

### Negative
- The computer has to be on, and the phone needs Tailscale switched on
- The page can be 30 minutes old. It always shows its age, and "Out of date" after 2 hours.
- Everyone whom the Tailscale access rules let in sees the page and shares the one running app.
  Devices with a tag have no user, so they can read the page but not use the app.
- The user services run without a login only after `loginctl enable-linger`
- The service files are for Linux with systemd only

### Neutral
- The page and the running app share the database. The app shows what the timer stored, and
  fetches by itself only at the start and for `r`. Both count towards the same limits: the timer
  makes 48 of the 100 requests a day that NewsAPI allows.
