#!/usr/bin/env python3
"""Compare independent strategy draws with a dealt deck over a request sequence.

Both give each request every card with probability 1/k. They differ in what a
sequence of requests sees: repeats, coverage, and how evenly cards are
exposed. This prints exact values for both and, with --rdd, measures the same
quantities from RDD's own Claude Code sampler, called as its module calls it.

    python3 scripts/strategy-sequences.py --cards 6 --requests 12
    python3 scripts/strategy-sequences.py --rdd target/debug/rdd --trials 300
"""

import argparse
import json
import math
import os
import subprocess
import tempfile
from fractions import Fraction


def stirling2(n, k):
    """Ways to split n labeled requests into k nonempty groups."""
    return sum((-1) ** j * math.comb(k, j) * (k - j) ** n for j in range(k + 1)) // math.factorial(k)


def independent(k, n):
    """Exact sequence properties when every request draws uniformly."""
    distinct = k * (1 - Fraction(k - 1, k) ** n)
    covered = Fraction(math.factorial(k) * stirling2(n, k), k**n) if n >= k else Fraction(0)
    adjacent = Fraction(n - 1, k)  # expected immediate repeats
    variance = n * Fraction(1, k) * Fraction(k - 1, k)  # one card's exposure count
    return {
        "distinct cards": distinct,
        "all cards seen": covered,
        "immediate repeats": adjacent,
        "variance of one card's count": variance,
    }


def deck(k, n):
    """Exact sequence properties when cards are dealt without replacement and
    the deck is reshuffled whole once every card has been dealt."""
    cycles, rest = divmod(n, k)
    distinct = Fraction(min(n, k))
    covered = Fraction(1 if n >= k else 0)
    # Within a cycle no card repeats. At each reshuffle the next card equals
    # the last one with probability 1/k.
    boundaries = cycles if rest else max(cycles - 1, 0)
    adjacent = Fraction(boundaries, k)
    # A card's count is cycles, plus one if it falls among the rest dealt from
    # the last, partial cycle.
    p = Fraction(rest, k)
    variance = p * (1 - p)
    return {
        "distinct cards": distinct,
        "all cards seen": covered,
        "immediate repeats": adjacent,
        "variance of one card's count": variance,
    }


def measured(rdd, k, n, trials, deck_mode):
    """Run RDD's sampler for `trials` conversations of `n` requests."""
    names = [f"S{i}" for i in range(k)]
    profile = {
        "requests": "sample",
        "models": [{"model": "fixture"}],
        "request_strategies": True,
        "strategy_deck": deck_mode,
        "strategies": [{"name": name, "guidance": f"Card {name}."} for name in names],
    }
    totals = {"distinct cards": 0, "all cards seen": 0, "immediate repeats": 0}
    counts = []
    with tempfile.TemporaryDirectory() as scratch:
        path = os.path.join(scratch, "rdd.json")
        with open(path, "w") as file:
            json.dump(profile, file)
        env = dict(os.environ, RDD_JOURNAL="off")
        for _ in range(trials):
            dealt, sequence = [], []
            for _ in range(n):
                request = {"force": False, "strategy": True, "dealt": dealt}
                out = subprocess.run(
                    [rdd, "__claude-draw", path, "--session-policy"],
                    input=json.dumps(request).encode(), capture_output=True, check=True, env=env,
                )
                answer = json.loads(out.stdout)
                sequence.append(answer["strategy"]["name"])
                # The module plays the card once its guidance reaches the model.
                dealt = answer.get("dealt", [])
            totals["distinct cards"] += len(set(sequence))
            totals["all cards seen"] += len(set(sequence)) == k
            totals["immediate repeats"] += sum(a == b for a, b in zip(sequence, sequence[1:]))
            counts.append(sequence.count(names[0]))
    mean = sum(counts) / trials
    result = {name: value / trials for name, value in totals.items()}
    result["variance of one card's count"] = sum((c - mean) ** 2 for c in counts) / trials
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--cards", type=int, default=6)
    parser.add_argument("--requests", type=int, default=12)
    parser.add_argument("--rdd", help="measure this rdd executable's sampler as well")
    parser.add_argument("--trials", type=int, default=200)
    args = parser.parse_args()
    k, n = args.cards, args.requests
    exact = {"independent": independent(k, n), "deck": deck(k, n)}
    print(f"{k} cards, {n} requests; each request sees each card with probability 1/{k} in both")
    rows = list(exact["independent"])
    print(f"{'':30}{'independent':>14}{'deck':>10}")
    for row in rows:
        print(f"{row:30}{float(exact['independent'][row]):>14.3f}{float(exact['deck'][row]):>10.3f}")
    if args.rdd:
        print(f"\nMeasured from {args.rdd}, {args.trials} conversations each")
        sampled = {mode: measured(args.rdd, k, n, args.trials, mode == "deck") for mode in exact}
        for row in rows:
            print(f"{row:30}{sampled['independent'][row]:>14.3f}{sampled['deck'][row]:>10.3f}")


if __name__ == "__main__":
    main()
