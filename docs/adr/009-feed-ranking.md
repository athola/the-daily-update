# ADR-009: Feed Ranking

## Status
Accepted

## Context
Several connectors bring over a hundred stories, and the reader sees about twenty. The order
should follow the reader's interests and what is taking off, as on Reddit, but the reader
should decide how much each counts and be able to see why a story is where it is.

## Decision
```
score = weight × freshness × ((1 - virality) × interest + virality × popularity)
```

Each part lies between 0 and 1, except the connector's `weight`.

- **freshness** halves every `half_life_hours`.
- **interest** starts at 0.5. The topics that match raise or lower it with their summed
  weights, and each further one counts less.
- **popularity** compares a story's pace (points plus half its comments, per hour) with the
  median pace at the same connector. 50 points are few on Hacker News and many on Lobsters.
  The usual pace gives 0.5, and so does a source without points. Two hours at the usual
  pace are added to every story, so that a few early votes prove little. If an earlier
  fetch saw the story, what it gained since then counts more than its total. With fewer
  than five stories nothing is called usual.
- A story on **several connectors** is shown once, and the second source raises its
  popularity.

The list is then filled place by place. A story counts less the more it repeats the
headlines and connectors above it (`diversity`), and some places are kept for popular
stories that match no topic (`explore`). A story at three times the usual pace is marked
as rising. The Rising view ignores interests, and Latest ignores everything but time.

The ranking crate has no clock, network or database, so the same stories always give the
same order.

### Where this comes from
Checked at the source:

- Hacker News divides points by a power of age: `(points - 1)^0.8 / (hours + 2)^1.8`
  ([analysis of its published source](http://www.righto.com/2013/11/how-hacker-news-ranking-really-works.html)).
  The added two hours are the model for the head start above.
- Lobsters adds the logarithm of its score to the time in units of 22 hours
  (`HOTNESS_WINDOW` in [story.rb](https://github.com/lobsters/lobsters/blob/master/app/models/story.rb)).
- Reddit's "hot" does the same in units of 45,000 seconds
  ([_sorts.pyx](https://github.com/reddit-archive/reddit/blob/master/r2/r2/lib/db/_sorts.pyx)).

Known only from abstracts and search summaries, and used as motivation, not proof:

- Emergence: a system's global pattern arises from local interactions and is not visible in
  any one of them (Bedau, Chalmers on weak emergence). A front page is such a pattern. It
  cannot be read off a story in advance, only noticed early, hence pace instead of totals.
- Early popularity predicts later popularity on a logarithmic scale (Szabo and Huberman,
  2010).
- Showing people what is popular makes success more unequal and less predictable (Salganik,
  Dodds and Watts, 2006), and popularity helps quality only in moderation (Ciampaglia and
  others, 2018). Hence the adjustable balance and the places kept for discovery.
- Filling a list place by place with a penalty for repetition is maximal marginal relevance
  (Carbonell and Goldstein, 1998).

### What it does not claim
Points and comments show how fast a story spreads, not how. Whether it spread from person
to person or from one broadcast needs data that these sites do not publish. Models that
predict a final count, such as SEISMIC, need the time of every vote.

### Alternatives considered
- **The sites' own formulas**: they compare stories within one site only.
- **Z-scores per connector**: a few very popular stories distort the mean and deviation.
- **Rank fusion of each site's order**: ignores by how much a story leads, and gives feeds
  without points an order that means nothing.
- **Learning from what the reader selects**: needs a history of use and cannot be explained
  in one line.

## Consequences
### Positive
- Small sources compete with large ones, and feeds without points are not shut out
- Every order can be explained, and the line under the news does so

### Negative
- Topics are words, so "rust" also matches corrosion
- A change in pace can be seen only if the app ran at least 30 minutes earlier
- The constants are judgement. No reader data was used to tune them
