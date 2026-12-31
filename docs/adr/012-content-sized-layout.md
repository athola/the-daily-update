# ADR-012: Panels as Large as Their Content

## Status
Accepted

## Context
News and stocks used to share the height 10 to 9, whatever they had to say. A stock card holds
three lines, so with three stocks a third to two thirds of the stocks panel was blank, the more
the larger the terminal. That was 20 to 36 percent of the whole screen. The weather floated over the stocks and hid part of them. Long headlines
pushed the age and the points of a story off the screen, which are what tells stories apart.

What others found:

- Content spread thinly over a large screen is
  [harder to understand](https://www.nngroup.com/articles/content-dispersion/), so more space
  should show more, not the same in larger boxes.
- Rows with aligned columns are
  [easier to compare than cards](https://www.nngroup.com/articles/data-tables/).
- Apple asks apps on the iPhone Duo to
  [show one more level of detail](https://developer.apple.com/design/human-interface-guidelines/designing-for-iphone-duo.md)
  when it is open, with the same functions in every pose, and an even number of columns around
  the fold.
- The self-published
  [Monospace TUI standard](https://coreyt.github.io/monospace-design-tui/standard/layout/) and
  [lazygit](https://github.com/jesseduffield/lazygit/blob/master/docs/Config.md) change the
  arrangement at fixed terminal sizes.

## Decision
**News takes all the height that the other panels do not need.** The others are as high as
their content:

| Terminal | Below the news |
|----------|----------------|
| 100 columns or more | Selected story, stocks and weather side by side |
| 60 to 99 columns | Stocks and weather side by side, with the story above them from 30 lines |
| Less than 60 columns | Stocks, with the weather in their border, and the story above them from 30 lines |

- A story is a row of aligned columns. The headline is shortened, and what follows it stays.
  Wider terminals add points, source, comments and the reason, in that order.
- The story panel has the whole headline, the numbers, the reason and the address. Where it
  does not fit, one line under the news goes on where the headline was cut off, followed by the
  reason.
- Stocks are rows that continue in a second column. The panel is high enough for six of them on
  every usual terminal, as before, and shows more where there is width for more columns.
- `w` opens the whole weather in a panel of its own, which covers nothing.
- Sizes follow the terminal, the number of stocks and `w`, so panels do not move with a refresh
  or the selection. There are two exceptions: a stock that a headline adds to the watchlist, and
  a weather alert or a failed check for one, which enlarges the weather panel while that is open.
  Two stories always stay in sight.

The phone page follows the same idea: two equal columns of stories on an open phone, and the
weather and stocks in one line above them. That line drifts to the left, so all of it is seen
without a touch. A swipe moves it faster, a tap or its button pauses it, and it stands still for readers who
turned on reduced motion.

### Alternatives considered
- **A sidebar for story, stocks and weather on wide terminals**: common for lists with details,
  but those three fill about 15 lines, so the rest of the sidebar would stay blank, and
  headlines would lose a third of their width.
- **Two columns of stories in the terminal**: fills wide terminals best, but the order of the
  ranking and the arrow keys would become ambiguous.
- **Two lines for each story**: shows long headlines in full, but halves the number of stories.
- **Smaller stock cards**: the smallest change, but borders would still take half of each card,
  and only six fit.
- **Sizes that the reader can set**: solves it for those who set them, and adds settings for
  what a good default can do.

## Consequences
### Positive
With 50 stories and 3 stocks:

| Terminal | Stories before | Stories now |
|----------|---------------:|------------:|
| 45×31, closed iPhone Duo | 13 | 17 |
| 80×24 | 9 | 15 |
| 82×50, open iPhone Duo | 23 | 36 |
| 118×31, open iPhone Duo on its side | 13 | 21 |
| 120×40 | 18 | 30 |
| 200×50 | 23 | 40 |

### Negative
- Long headlines are shortened in the list. Selecting one shows it in full, except for very long
  ones where the story panel does not fit.
- With more than three stocks in a narrow terminal, or five in one of 100 to 107 columns, the
  news has up to three lines less than in the table
- Very wide terminals still have much room beside short headlines

### Neutral
- The tests check the number of visible stories, and that each line of the screen shows
  something. A panel beside a higher one can still have empty lines.
