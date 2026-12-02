# Assets

`mark.png` is the repository mark the README displays at 96×96, and
`mark.svg` is the vector artwork it is rendered from. `watch.gif` and
`watch-walk.gif` are the terminal recordings the README shows.

`watch-walk.gif` is `rdd watch` at 92×18 with default presentation
settings, recorded in a pseudo-terminal while a native Pi 1.7.0 session
in RPC mode sent seven requests to a local fixture provider. Its profile
draws between two models with walk efforts, a new effort for every
request, and a 35% redraw chance. Each frame is the observer's own
output; the recording was rendered with agg 1.9.0 at 16px with pauses over
1.5 seconds shortened.

`mark.svg` is the artwork as drawn: one ink colour, `#1d232c`, on a
1024 × 1024 canvas with no ground of its own. Its arcs are a dial's
rim and the thin lines are its construction, so they are meant to read
as hairlines at small sizes.

The mark follows
[the organization's mark rule](https://github.com/swarea/.github/blob/main/docs/repository-mark.md):
512 × 512, ground `#f7f7f6`, and a 75px corner radius. It is drawn as
`make-mark.html` draws a mark, clipping to the rounded square, painting
the ground, and drawing the source over it, with the vector artwork as
the source at the file's size (Chromium 153). The rounded corner holds
only ground colour, so it carries the alpha channel shared by the other
swarea marks, and its transparent pixels keep the ground colour. The
check the rule asks for, an identical alpha channel, holds against
Quiet's mark; no artwork lies under the corner.
