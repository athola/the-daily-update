# ADR-010: News for GitHub Projects

## Status
Accepted

## Context
Readers asked for a view of only the stories that apply to their current GitHub projects
(issues #10 and #11). The app has to learn what those projects are, and what each is about.

## Decision
`[github] user` names a GitHub account. Each refresh asks the public REST API for its
repositories, and the ten changed most recently count as current. Forks and archived
repositories are left out. The answer is stored, so the view works at startup and when GitHub
does not answer.

A project is known by its **main language and its topics**. A story fits if its headline
or tags have one of these words. The name of its source does not count: a story on Hacker News
is not about news.

- The project's name is not used: the words of "the-daily-update" are in many headlines.
- Languages named after letters or everyday words, such as C, Go and Swift, must be a tag of
  the story. "Where did the money go?" fits no project.

The reader can list words for a project under `[github.projects]`. They replace those from
GitHub, are looked for everywhere, and need no account.

The view is the fourth one that `m` reaches, and only if it is set up. It orders stories by
the formula of [ADR 009](009-feed-ranking.md), keeps no places for discovery, and names the
project of the selected story. The projects do not change the other views, whose topics the reader
sets.

Of issues #10 and #11, two requests are not built: editing the filters in the app, and a
window for each site (see [ADR 008](008-story-connectors.md)).

### Alternatives considered
- **A token, to read private repositories**: the app would hold a secret that can do more
  than it needs. Listing words covers the same projects.
- **The `gh` program**: is not installed everywhere, and has the same rights as such a token.
- **Local git folders**: finds private work, but has to search the disk, and a folder does
  not say what it is about.
- **Dependencies from `Cargo.toml`, `package.json` and others**: more precise, but one or
  more requests for each project and a parser for each language. GitHub allows 60 requests an
  hour without a token.
- **Raising these words in the "For you" view**: readers asked for a filter, and two sources
  of interests are harder to explain than one.

## Consequences
### Positive
- One setting is enough, and no secret is needed
- Every story in the view says which project it fits, and why

### Negative
- A project without topics is known only by its language, which is a broad filter
- Only public repositories are found automatically, and only among the 100 changed last
- Words have several meanings: a project with the topic "terminal" also gets news of satellite
  terminals
- The list of everyday names is judgement, and leaves out headlines that do mean Go or C

### Neutral
- GitHub learns the account name and the reader's network address at each refresh
