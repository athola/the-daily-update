# ADR-009: Feed Ranking

## Status
Accepted

## Context
The default connectors bring up to 85 stories, and the reader sees about twenty. The order
should follow the reader's interests and what is taking off, as on Reddit, but the reader
should decide how much each counts and be able to see why a story is where it is.

## Decision
```
score = weight × freshness × ((1 - virality) × interest + virality × popularity)
```

Each part lies between 0 and 1, except the connector's `weight`.

- **freshness** halves every `half_life_hours`.
- **interest** starts at 0.5. The topics that match raise or lower it with their summed
  weights, and each further one counts less. Topics and muted words are looked for in the
  headline, the tags and the name of the source, so that a reader can favour or mute a site.
- **popularity** compares a story's pace (points plus half its comments, per hour of
  attention) with the median pace at the same connector. 50 points are few on Hacker News
  and many on Lobsters.
  The usual pace gives 0.5, and so does a source without points. Two hours at the usual
  pace are added to every story, so that a few early votes prove little. If an earlier
  fetch saw the story, what it gained since then counts too: more the longer ago that was,
  and more than its total after two hours of attention. With fewer than five stories
  nothing is called usual. If most stories have no points yet, the mean replaces the median.
  Stories without a date are compared by their totals, and are never marked as rising.
- A story on **several connectors** is shown once, as its most popular copy, whose date
  counts. A second source raises its popularity, unless both are lists of one site. One
  connector's own entries stay apart, even if they link to parts of one page. A muted word
  on any copy hides the story.

An hour of attention is an hour at first, and less and less as a story ages:
`attention = 12 × (1 - e^(-age / 12))`. Votes dry up within a day or two, so a story's total
divided by its real age falls even if it did as well as any other. `freshness` fades old
stories already, and pace should not do so again.

The list is then filled place by place. A story counts less the more it repeats the
headlines and connectors above it (`diversity`), and some places are kept for popular
stories that match no topic (`explore`). A story at three times the usual pace is marked as
rising until it is a day old. The Rising view ignores interests, and Latest orders
by time alone. Every view hides muted stories and shows copies once, and does so before it is
limited to one connector.

The ranking crate has no clock, network or database, so the same stories always give the
same order.

### Where this comes from
Checked at the source:

- Hacker News divides points by a power of age: `(points - 1)^0.8 / (hours + 2)^1.8`
  ([analysis of its published
  source](http://www.righto.com/2013/11/how-hacker-news-ranking-really-works.html)). The
  added two hours are the model for the head start above.
- Lobsters adds the logarithm of its score to the time in units of 22 hours
  (`HOTNESS_WINDOW` in
  [story.rb](https://github.com/lobsters/lobsters/blob/master/app/models/story.rb)).
- Reddit's "hot" does the same in units of 45,000 seconds
  ([_sorts.pyx](https://github.com/reddit-archive/reddit/blob/master/r2/r2/lib/db/_sorts.pyx)).

Papers whose main text was read in full:

- Attention runs out. "After 12 hours, over 95% of articles have received over 90% of votes
  that they will ever receive" on Reddit and Hacker News ([Stoddard,
  2015](https://arxiv.org/abs/1501.07860)), and Digg stories mostly stop growing within a
  day ([Szabo and Huberman, 2010](https://arxiv.org/abs/0811.0405)). The latter also
  measure time in votes cast at the site instead of hours, as activity there varies
  threefold over a day.
- Early popularity predicts later popularity on a logarithmic scale (Szabo and Huberman).
  `pace / (pace + 1)` is the logistic function of the logarithm of the pace, so twice and
  half the usual pace lie equally far from the middle.
- What a story gained lately says more than its total. Among Facebook photos shared a few
  times, the rate of the later shares was the best single sign of which would double ([Cheng
  and others, 2014](https://arxiv.org/abs/1403.4608)), and the content was the weakest.
  [SEISMIC](https://arxiv.org/abs/1506.02594), which predicts final counts on Twitter, drops
  the older half of a post's life because the first burst misleads. Hence the greater
  weight of the gain since an earlier fetch.
- Votes depend on how visible a story is as well as how interesting it is ([Lerman and
  Hogg, 2010](https://arxiv.org/abs/1004.5354)). On Hacker News, the page a story starts
  on, first or second, decides much, and more than two thirds of the submissions never
  reach the pages at all (Stoddard). Hence the head start, which mistrusts early votes, and
  the second source, which is independent evidence.
- The research disagrees on how far to trust popularity. In a simulation, some of it helps
  quality and too much harms it, with the best results a little below one half ([Nematzadeh
  and others, 2017](https://arxiv.org/abs/1707.00574)). On Hacker News the final score
  follows estimated quality well, with a rank correlation of 0.80 among the stories that
  were noticed (Stoddard). The default `virality` of 0.5 lies between them, and the reader
  can change it.
- Showing people what is popular makes success more unequal and less predictable: the best
  rarely do poorly, the worst rarely do well, and anything else can happen (Salganik, Dodds
  and Watts, 2006; the article, not all of its supplement). Hence the places kept for
  discovery.
- Filling a list place by place with a penalty for repetition is maximal marginal relevance
  (Carbonell and Goldstein, 1998). Their λ of 0.7, for a reader who knows what they want,
  is close to a `diversity` of 0.3.
- Emergence: a front page arises from many single votes, and is unexpected given what is
  known of each. Chalmers calls this weak emergence ("Strong and Weak Emergence", 2006): it
  could be deduced in principle, but surprises us. It is not that the parts fail to show
  the pattern, a definition he rejects.
- Bedau ("Weak Emergence", 1997) means something else by the term: a pattern that can be
  derived from its parts, but only by simulation. Surprise has no part in it. Read that way,
  a front page has to run its course before its result is known, so the feed watches votes
  and does not guess them from the story.

Consulted for a single point, not read in full:

- Engagement ranking on Twitter showed more divisive posts, and its readers did not prefer
  the political ones it chose ([Milli and others, 2023](https://arxiv.org/abs/2305.16941)).
  This is why the topics are stated by the reader and not guessed from what they open.

### How the 12 hours were chosen
Neither site publishes when votes were cast, but comments carry their time. In December
2026, the comments on finished stories arrived like this:

| Share of all comments (mean) | 2 h | 6 h | 12 h | 24 h | 48 h | Best fit |
|------------------------------|-----|-----|------|------|------|----------|
| Hacker News, 60 stories      | 24% | 54% | 71%  | 82%  | 94%  | 9 h      |
| Lobsters, 25 stories         | 8%  | 24% | 50%  | 80%  | 95%  | 18 h     |

As a check, the pace of a story should not depend on its age. On one snapshot of the front
pages, the rank correlation of the two was:

| Hours             | 5     | 9     | 12    | 18    | Real age |
|-------------------|-------|-------|-------|-------|----------|
| Hacker News, 100  | +0.24 | +0.12 | +0.05 | -0.03 | -0.27    |
| Lobsters, 100     | +0.19 | +0.11 | +0.06 | -0.03 | -0.50    |

The app fetches one page of Lobsters, 25 stories. On those alone it was +0.20 at 12 hours and
-0.34 with the real age, and near zero only at 30 hours.

Twelve lies between the two best fits. A value for each connector would fit better, but would have
to be guessed for every feed that is not one of these two. The limits: comments may come
later than votes, these stories had all found some readers, and a front page keeps only the
old stories that did well. The optional `best` list of Hacker News still favours new
stories at twelve hours (-0.35, and -0.62 with the real age).

The effect on the list is small. On the same snapshot, at most one of the first 20 stories
changed in the "For you" view and at most three in Rising. It is mainly stories from half a
day to a day old that move up.

### What it does not claim
Points and comments show how fast a story spreads, not how. Whether it spread from person to
person or from one broadcast needs data that these sites do not publish. Neither a high count
nor fast growth tells: on Twitter, the correlation of size with person-to-person spread was
0.2 for news and near zero for pictures and videos ([Goel and others,
2016](https://5harad.com/papers/twiral.pdf); main text read in full). SEISMIC needs the time
of every share and how many followers each sharer has, so its model cannot be used here.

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
- The time of day is ignored, although sites are busier at some hours than at others
- Apart from the 12 hours, the constants are judgement, such as a comment counting as half a
  point. No reader data was used to tune them
