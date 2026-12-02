#!/usr/bin/env python3
"""Compare effort policies over a sequence of requests on one model.

Uniform draws each of n ordered efforts with probability 1/n. A Galton board
draws effort k with probability C(n-1, k) / 2^(n-1). A walk steps one level
down or up from the previous effort with probability 1/2 each, staying where
a step would leave the range, and starts from a uniform draw. Uniform and
the walk share the stationary distribution and the chance of a repeat; they
differ in how far, and how independently, consecutive requests move.

This prints exact values for all three, computed with rational arithmetic
over every reachable state, and, with --rdd, measures the same quantities
from RDD's own Pi sampler, called as the Pi extension calls it: each request
sends the effort the previous one drew.

    python3 scripts/effort-sequences.py --efforts 4 --requests 8
    python3 scripts/effort-sequences.py --rdd target/debug/rdd --trials 200
"""

import argparse
import json
import os
import subprocess
import tempfile
from collections import defaultdict
from fractions import Fraction
from math import comb


def first(policy, n):
    """The distribution of the first request's effort."""
    if policy == "galton":
        return [Fraction(comb(n - 1, k), 2 ** (n - 1)) for k in range(n)]
    return [Fraction(1, n)] * n


def step(policy, n, state):
    """The distribution of the next effort given the current one."""
    if policy != "walk":
        return first(policy, n)
    after = [Fraction(0)] * n
    for up in (False, True):
        to = min(state + 1, n - 1) if up else max(state - 1, 0)
        after[to] += Fraction(1, 2)
    return after


def exact(policy, n, requests):
    """Exact sequence properties. A state is (current, lowest, highest
    seen, visited set), enough for every quantity printed here."""
    states = defaultdict(Fraction)
    for effort, chance in enumerate(first(policy, n)):
        if chance:
            states[(effort, frozenset([effort]))] += chance
    repeats = jumps = far = Fraction(0)
    for _ in range(requests - 1):
        following = defaultdict(Fraction)
        for (effort, seen), chance in states.items():
            for to, move in enumerate(step(policy, n, effort)):
                if not move:
                    continue
                weight = chance * move
                repeats += weight * (to == effort)
                jumps += weight * abs(to - effort)
                far += weight * (abs(to - effort) >= 2)
                following[(to, seen | {to})] += weight
        states = following
    transitions = requests - 1
    distinct = sum(chance * len(seen) for (_, seen), chance in states.items())
    extremes = sum(chance for (_, seen), chance in states.items() if {0, n - 1} <= seen)
    return {
        "share of the lowest effort": sum(c for (e, _), c in states.items() if e == 0),
        "immediate repeats": repeats,
        "mean levels moved per request": jumps / transitions,
        "moves of two or more levels": far,
        "distinct efforts": distinct,
        "both ends reached": extremes,
        "lag-1 correlation": correlation(policy, n, 1),
        "lag-3 correlation": correlation(policy, n, 3),
    }


def correlation(policy, n, lag):
    """Correlation between the effort index now and `lag` requests later,
    starting from the stationary (first-request) distribution."""
    start = first(policy, n)
    joint = defaultdict(Fraction)
    for a, chance in enumerate(start):
        dist = [Fraction(0)] * n
        dist[a] = Fraction(1)
        for _ in range(lag):
            after = [Fraction(0)] * n
            for state, p in enumerate(dist):
                if p:
                    for to, move in enumerate(step(policy, n, state)):
                        after[to] += p * move
            dist = after
        for b, p in enumerate(dist):
            joint[(a, b)] += chance * p
    mean = sum(a * p for a, p in enumerate(start))
    variance = sum((a - mean) ** 2 * p for a, p in enumerate(start))
    if variance == 0:
        return Fraction(0)
    return sum((a - mean) * (b - mean) * p for (a, b), p in joint.items()) / variance


def measured(rdd, policy, n, requests, trials):
    """The same properties from RDD's Pi sampler, one session per trial."""
    efforts = [f"e{k}" for k in range(n)]
    with tempfile.TemporaryDirectory() as scratch:
        profile = os.path.join(scratch, "rdd.json")
        with open(profile, "w") as f:
            json.dump({"effort_policy": policy, "models": [
                {"provider": "fixture", "model": "m", "efforts": efforts}]}, f)
        totals = defaultdict(float)
        for _ in range(trials):
            sequence, retained = [], None
            for _ in range(requests):
                snapshot = {
                    "current": {"provider": "fixture", "model": "m", "efforts": efforts},
                    "models": [{"provider": "fixture", "model": "m", "efforts": efforts}],
                    "retained": retained,
                }
                out = subprocess.run(
                    [rdd, "__pi-draw", profile], input=json.dumps(snapshot),
                    capture_output=True, text=True, check=True,
                    env=dict(os.environ, RDD_JOURNAL="off"),
                )
                effort = json.loads(out.stdout)["effort"]
                sequence.append(efforts.index(effort))
                retained = {"provider": "fixture", "model": "m", "effort": effort, "strategy": None}
            moves = [abs(b - a) for a, b in zip(sequence, sequence[1:])]
            totals["share of the lowest effort"] += sequence[-1] == 0
            totals["immediate repeats"] += sum(m == 0 for m in moves)
            totals["mean levels moved per request"] += sum(moves) / len(moves)
            totals["moves of two or more levels"] += sum(m >= 2 for m in moves)
            totals["distinct efforts"] += len(set(sequence))
            totals["both ends reached"] += {0, n - 1} <= set(sequence)
        return {name: value / trials for name, value in totals.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--efforts", type=int, default=4, help="ordered efforts on the model")
    parser.add_argument("--requests", type=int, default=8, help="requests in a session")
    parser.add_argument("--rdd", help="measure this rdd executable's sampler as well")
    parser.add_argument("--trials", type=int, default=200)
    args = parser.parse_args()
    if args.efforts < 2 or args.requests < 2:
        parser.error("use at least two efforts and two requests")
    policies = ["uniform", "galton", "walk"]
    values = {policy: exact(policy, args.efforts, args.requests) for policy in policies}
    print(f"{args.efforts} efforts, {args.requests} requests; exact values")
    print(f"{'':32}" + "".join(f"{policy:>10}" for policy in policies))
    for name in values["uniform"]:
        print(f"{name:32}" + "".join(f"{float(values[p][name]):10.3f}" for p in policies))
    if args.rdd:
        print(f"\nmeasured from {args.rdd}, {args.trials} sessions each")
        sampled = {p: measured(args.rdd, p, args.efforts, args.requests, args.trials) for p in policies}
        for name in sampled["uniform"]:
            print(f"{name:32}" + "".join(f"{sampled[p][name]:10.3f}" for p in policies))


if __name__ == "__main__":
    main()
