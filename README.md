# RDD

Roulette-Driven Development.

A stochastic execution layer for coding agents.

Choose a model, a reasoning effort, and an approach to the task. Or pull
three reels and take what lands.

**Let entropy decide.**

![Model, effort, and strategy reels settle in sequence](docs/reel.gif)

## Spin

Install from a checkout with Rust 1.88 or later.

```sh
cargo install --locked --path .
rdd
```

```sh
rdd spin --manual                  # wait for Enter or Space to spin
rdd --no-animation                 # print the draw immediately
rdd --json --seed 42                # replay a draw as JSON
```

Automatic spins run once and exit. Enter or Space skips the motion and
reveals the same draw. Escape, `q`, or Ctrl+C cancels and returns exit
status 130 without emitting a result. Automatic runs skip presentation
when redirected, when using JSON, or in a basic terminal. With `--manual`,
prompts and frames go to stderr and the result goes to stdout. Set
`NO_COLOR=1` for monochrome presentation.

## The draw

RDD picks a model uniformly, then picks an effort uniformly from that
model’s allowed values. It picks the strategy independently and uniformly.
This gives each model equal odds while keeping every model/effort pair
compatible. A seed replays the draw with the same RDD version. JSON includes
the seed as a decimal string so a 64-bit value survives round trips.

The standalone instrument uses a fictional demo catalog and requires no
agent account or credentials. JSON includes strategy guidance and reports
`"applied": false`.

[MIT License](LICENSE)
