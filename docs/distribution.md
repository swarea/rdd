# Distribution

The Package workflow builds verification archives on main when code changes,
for pull requests that change packaging or dependencies, and on demand
(Actions → Package → Run workflow). Download the archives from the
workflow run's artifacts.

| Target | Archive | Smoke test |
| --- | --- | --- |
| `x86_64-unknown-linux-musl` | `rdd-VERSION-TARGET.tar.gz` | `--version`, `--json --seed 42` |
| `aarch64-apple-darwin` | `rdd-VERSION-TARGET.tar.gz` | `--version`, `--json --seed 42` |
| `x86_64-apple-darwin` | `rdd-VERSION-TARGET.tar.gz` | Cross-built, not run |
| `x86_64-pc-windows-msvc` | `rdd-VERSION-TARGET.zip` | `--version`, `--json --seed 42` |

Each archive holds the `rdd` binary, the README, the license, and
`THIRD-PARTY-LICENSES.txt` with the license texts of the crates linked for
that target, collected by `scripts/third-party-licenses.py`, followed by
the Rust standard library and, for the musl target, musl libc. Those two
texts are kept in `scripts/licenses/`. A separate
`SHA256SUMS` artifact covers all archives. The Linux binary is statically
linked against musl, so it does not depend on the host's glibc version.
Interactive console behavior on each target still needs a manual check
before release binaries are advertised.

To build from a checkout instead, use `cargo build --release --locked`.

The `rdd` registry name is occupied. A future Cargo package can use
`roulette-driven-development` while keeping its binary named `rdd`. Check
namespace availability when publishing. Homebrew and Scoop can install
from checksummed release archives once a release exists.

[Registry entry for rdd](https://crates.io/crates/rdd)
