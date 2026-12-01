# Distribution

Build with `cargo build --release --locked`. For an eventual GitHub release,
build on each target OS and archive `rdd` (or `rdd.exe`), the README, and the
license notices. Use `rdd-VERSION-TARGET.tar.gz` on Linux and macOS and
`rdd-VERSION-TARGET.zip` on Windows. Include SHA-256 checksums. A downloaded
binary should run `rdd --version` and `rdd --json --seed 42` without Cargo.

The current matrix builds Linux, macOS, and Windows targets and runs headless
tests. Qualify the target architectures, Linux libc baseline, and interactive
console behavior before advertising release binaries on those targets.

The `rdd` registry name is occupied. A future Cargo package can use
`roulette-driven-development` while keeping its binary named `rdd`. Check
namespace availability when publishing. Homebrew and Scoop can install
from checksummed release archives once those assets exist.

[Registry entry for rdd](https://crates.io/crates/rdd)
