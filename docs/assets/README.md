# Assets

`mark.png` is the repository mark the README displays at 96×96, and
`mark.svg` is the vector artwork it is rendered from.

`composition.gif` is a fixed gallery example of a renewal, reel, walk,
and deck. `instruments.png` combines eight settled terminal captures.
`deck.gif` shows a deal, the card turning, and the remaining stack.
They are recorded with `scripts/record.py` as described in
[CONTRIBUTING](../../CONTRIBUTING.md#record-the-instruments) and rendered
with agg 1.9.0 in DejaVu Sans Mono at 15px.

`watch.gif` shows Pi 1.7.0 above `rdd watch` in a 100×40 terminal
during four requests against a loopback fixture provider. Its profile
authorizes two models with `low` and `high` thinking and deals the
built-in strategy deck on every request. The provider received the
journaled model for each request. It is rendered from the cast with
`scripts/record.py --from-cast`.

`watch-walk.gif` shows `rdd watch` at 88×18 during five requests in one
Claude Code 2.1.331 session against a loopback fixture provider. Its
profile authorizes two models, a 35% redraw chance, and a new walk effort
on every request. The recording includes a redraw to a different model.
It and the standalone reel and wheel recordings, which use seed 42, were
rendered with agg 1.9.0 at 17px. The observer recording shortens pauses
over 0.95 seconds.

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
