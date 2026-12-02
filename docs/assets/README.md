# Assets

`mark.png` is the repository mark the README displays at 96×96, and
`mark-source.png` is the card it is cut from. `watch.gif` is the terminal
recording the README shows.

The selected artwork was drawn on pure white. `mark-source.png` is that
artwork, 1254×1254, with only the white ground changed to the
organization's `#f7f7f6`: the white region connected to the border was
replaced, and pixels within a few pixels of it, which antialias the art
against white, had only their white share moved to the new ground. No
other pixel differs from the original, so the light grey sectors and
their edges are untouched.

The mark follows
[the organization's mark rule](https://github.com/swarea/.github/blob/main/docs/repository-mark.md):
512 × 512, ground `#f7f7f6`, and a 75px corner radius. Its colour is
`make-mark.html`'s draw of `mark-source.png`. Chromium 153 antialiases the
clipped corner slightly differently from the browser that made the earlier
marks, and the corner holds only ground colour, so the mark carries the
alpha channel shared by the other swarea marks. The check the rule asks
for, an identical alpha channel, holds.
