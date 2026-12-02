# Assets

`mark.png` is the repository mark the README displays at 96×96, and
`mark.svg` is the vector artwork it is rendered from. `watch.gif` and
`effort.gif`
are the terminal recordings the README shows. `effort.gif` is `rdd watch`
at 116×22 replaying the first four decisions of a Pi 1.7.0 session with a
Galton effort policy, recorded against a local fixture provider, rendered
with agg.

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
