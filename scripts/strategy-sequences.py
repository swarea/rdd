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


def lengths(requests, model_every, strategy_every):
    """Each fresh model draw starts a new strategy commitment."""
    schedule = []
    model_every = model_every or requests
    for start in range(0, requests, model_every):
        block = min(model_every, requests - start)
        schedule.extend(min(strategy_every, block - offset)
                        for offset in range(0, block, strategy_every))
    return schedule


def exposure(k, schedule, deck_mode):
    """Weight each strategy draw by the requests it serves."""
    draws = len(schedule)
    metrics = deck(k, draws) if deck_mode else independent(k, draws)
    metrics["immediate repeats"] += sum(schedule) - draws
    squares = sum(length * length for length in schedule)
    # For one card, two distinct positions of one deck cycle have negative
    # covariance. A cycle that crosses a model renewal still shares its deck.
    if deck_mode and k > 1:
        cycle_squares = sum(sum(schedule[i:i + k]) ** 2 for i in range(0, draws, k))
        squares -= Fraction(cycle_squares - squares, k - 1)
    metrics["variance of one card's count"] = Fraction(k - 1, k * k) * squares
    return metrics


def measured(rdd, k, n, trials, deck_mode, model_every, strategy_every):
    """Run RDD's sampler for `trials` conversations of `n` requests."""
    names = [f"S{i}" for i in range(k)]
    profile = {
        "requests": "sample",
        "models": [{"model": "fixture"}],
        "request_strategies": True,
        "strategy_deck": deck_mode,
        "draw_every_requests": model_every,
        "strategy_every_requests": strategy_every,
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
            retained, model_age, strategy_age = None, 0, 0
            for _ in range(n):
                request = {"force": False, "strategy": True, "dealt": dealt,
                           "retained": retained, "requests_since": model_age,
                           "strategy_requests_since": strategy_age}
                out = subprocess.run(
                    [rdd, "__claude-draw", path, "--session-policy"],
                    input=json.dumps(request).encode(), capture_output=True, check=True, env=env,
                )
                answer = json.loads(out.stdout)
                sequence.append(answer["strategy"]["name"])
                # The module plays the card once its guidance reaches the model.
                dealt = answer.get("dealt", dealt)
                if answer.get("held"):
                    model_age += 1
                else:
                    retained = {"model": answer["model"], "effort": answer["effort"]}
                    model_age = 1
                retained["strategy"] = sequence[-1]
                strategy_age = 1 if "seed" in answer else strategy_age + 1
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
    parser.add_argument("--model-every", type=int, default=1, help="requests per model draw (0 holds for the session)")
    parser.add_argument("--strategy-every", type=int, default=1, help="requests per strategy while the model holds")
    parser.add_argument("--rdd", help="measure this rdd executable's sampler as well")
    parser.add_argument("--trials", type=int, default=200)
    args = parser.parse_args()
    k, n = args.cards, args.requests
    if not (1 <= k <= 12 and n > 0 and args.trials > 0
            and 0 <= args.model_every <= 10_000 and 1 <= args.strategy_every <= 10_000):
        parser.error("use up to 12 cards, positive requests and trials, and holds up to 10000 requests")
    schedule = lengths(n, args.model_every, args.strategy_every)
    exact = {mode: exposure(k, schedule, mode == "deck") for mode in ("independent", "deck")}
    print(f"{k} cards, {n} requests, {len(schedule)} strategy draws; "
          f"each request sees each card with probability 1/{k} in both")
    rows = list(exact["independent"])
    print(f"{'':30}{'independent':>14}{'deck':>10}")
    for row in rows:
        print(f"{row:30}{float(exact['independent'][row]):>14.3f}{float(exact['deck'][row]):>10.3f}")
    if args.rdd:
        print(f"\nMeasured from {args.rdd}, {args.trials} conversations each")
        sampled = {mode: measured(args.rdd, k, n, args.trials, mode == "deck",
                                  args.model_every, args.strategy_every) for mode in exact}
        for row in rows:
            print(f"{row:30}{sampled['independent'][row]:>14.3f}{sampled['deck'][row]:>10.3f}")


if __name__ == "__main__":
    main()
