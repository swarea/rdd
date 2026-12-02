#!/usr/bin/env python3
"""Compare independent weighted draws with a finite capsule pool over a sequence.

Both give the first draw outcome i with probability c_i / N, for capsule
counts c and N = sum(c). They differ over a sequence of new draws: how often
an outcome repeats immediately, how many outcomes appear, and how much each
outcome's count varies. This prints exact values for both, computed by
enumerating every reachable state with rational arithmetic, and, with --rdd,
measures the same quantities from RDD's own Pi sampler, called as the Pi
extension calls it.

    python3 scripts/pool-sequences.py --capsules 3,2,1 --draws 12
    python3 scripts/pool-sequences.py --rdd target/debug/rdd --trials 300
"""

import argparse
import json
import os
import subprocess
import tempfile
from collections import defaultdict
from fractions import Fraction


def exact(capsules, draws, pool):
    """Distribution over (left, last, counts) after each draw, with the
    expected number of immediate repeats accumulated along the way."""
    full = tuple(capsules)
    states = {(full, None, (0,) * len(full)): Fraction(1)}
    repeats = Fraction(0)
    for _ in range(draws):
        following = defaultdict(Fraction)
        for (left, last, counts), chance in states.items():
            weights = left if pool else full
            total = sum(weights)
            for outcome, weight in enumerate(weights):
                if weight == 0:
                    continue
                step = chance * Fraction(weight, total)
                if outcome == last:
                    repeats += step
                after = list(left)
                if pool:
                    after[outcome] -= 1
                    if sum(after) == 0:
                        after = list(full)
                tally = list(counts)
                tally[outcome] += 1
                following[(tuple(after), outcome, tuple(tally))] += step
        states = following
    k = len(full)
    distinct = sum(chance * sum(1 for c in counts if c) for (_, _, counts), chance in states.items())
    every = sum(chance for (_, _, counts), chance in states.items() if all(counts))
    variances = []
    for i in range(k):
        mean = sum(chance * counts[i] for (_, _, counts), chance in states.items())
        square = sum(chance * counts[i] ** 2 for (_, _, counts), chance in states.items())
        variances.append(square - mean**2)
    return {
        "distinct outcomes": distinct,
        "all outcomes seen": every,
        "immediate repeats": repeats,
        **{f"variance of count {i + 1}": v for i, v in enumerate(variances)},
    }


def measured(rdd, capsules, draws, trials, pool):
    """Run RDD's Pi sampler for `trials` sessions of `draws` new model draws."""
    models = [{"provider": "fixture", "model": f"m{i + 1}", "efforts": ["low"]} for i in range(len(capsules))]
    profile = {
        "model_deck": pool,
        "models": [{"provider": "fixture", "model": f"m{i + 1}", "capsules": c} for i, c in enumerate(capsules)],
    }
    totals = defaultdict(float)
    counts = [[] for _ in capsules]
    with tempfile.TemporaryDirectory() as scratch:
        path = os.path.join(scratch, "rdd.json")
        with open(path, "w") as file:
            json.dump(profile, file)
        env = dict(os.environ, RDD_JOURNAL="off")
        for _ in range(trials):
            used, sequence = [], []
            for _ in range(draws):
                snapshot = {"current": None, "models": models, "elapsed_seconds": None,
                            "requests_since": None, "retained": None, "models_used": used}
                out = subprocess.run([rdd, "__pi-draw", path], input=json.dumps(snapshot).encode(),
                                     capture_output=True, check=True, env=env)
                answer = json.loads(out.stdout)
                sequence.append(int(answer["model"][1:]) - 1)
                # The extension keeps the pool state once the draw is applied.
                used = answer.get("models_used", [])
            totals["distinct outcomes"] += len(set(sequence))
            totals["all outcomes seen"] += len(set(sequence)) == len(capsules)
            totals["immediate repeats"] += sum(a == b for a, b in zip(sequence, sequence[1:]))
            for i in range(len(capsules)):
                counts[i].append(sequence.count(i))
    result = {name: value / trials for name, value in totals.items()}
    for i, values in enumerate(counts):
        mean = sum(values) / trials
        result[f"variance of count {i + 1}"] = sum((v - mean) ** 2 for v in values) / trials
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--capsules", default="3,2,1", help="capsules of each outcome, such as 3,2,1")
    parser.add_argument("--draws", type=int, default=12, help="new draws in a session")
    parser.add_argument("--rdd", help="measure this rdd executable's sampler as well")
    parser.add_argument("--trials", type=int, default=200)
    args = parser.parse_args()
    capsules = [int(c) for c in args.capsules.split(",")]
    if not capsules or any(c < 1 for c in capsules):
        parser.error("--capsules takes positive counts")
    exacts = {"independent": exact(capsules, args.draws, False), "pool": exact(capsules, args.draws, True)}
    print(f"capsules {args.capsules}, {args.draws} new draws; the first draw has the same chances in both")
    rows = list(exacts["independent"])
    print(f"{'':30}{'independent':>14}{'pool':>10}")
    for row in rows:
        print(f"{row:30}{float(exacts['independent'][row]):>14.3f}{float(exacts['pool'][row]):>10.3f}")
    if args.rdd:
        print(f"\nMeasured from {args.rdd}, {args.trials} sessions each")
        sampled = {mode: measured(args.rdd, capsules, args.draws, args.trials, mode == "pool") for mode in exacts}
        for row in rows:
            print(f"{row:30}{sampled['independent'][row]:>14.3f}{sampled['pool'][row]:>10.3f}")


if __name__ == "__main__":
    main()
