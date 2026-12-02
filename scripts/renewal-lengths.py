#!/usr/bin/env python3
"""Compare fixed and random draw lifetimes over a session of requests.

A fixed hold of N requests redraws at every Nth request. With a redraw
chance q, a draw is held for N requests and then each later request redraws
with probability q, so it serves N - 1 + G requests, G geometric on 1, 2, ...
with mean 1/q: mean N - 1 + 1/q and variance (1 - q)/q^2. A redraw is a new
draw, not necessarily a new model: among k equally weighted models it picks
the model already in use with probability 1/k.

This prints exact values for a session of R requests, computed with rational
arithmetic over every reachable state, for the random lifetime and for the
fixed hold with the nearest mean, and, with --rdd, measures the same
quantities from RDD's own Pi sampler, called as the Pi extension calls it.

    python3 scripts/renewal-lengths.py --chance 25 --requests 20
    python3 scripts/renewal-lengths.py --rdd target/debug/rdd --trials 200
"""

import argparse
import json
import os
import subprocess
import tempfile
from collections import defaultdict
from fractions import Fraction


def exact(requests, models, every, chance):
    """State: requests served by the current draw. Returns expected draws,
    gate evaluations, renewals, model switches, the share of requests served
    by draws that ended within the session, and the last draw's length."""
    q = Fraction(chance, 100) if chance else None
    states = {1: Fraction(1)}  # the first request makes the first draw
    draws, gates, renewals, switches = Fraction(1), Fraction(0), Fraction(0), Fraction(0)
    for _ in range(requests - 1):
        following = defaultdict(Fraction)
        for served, p in states.items():
            if served < every:
                following[served + 1] += p
                continue
            if q is None:
                renew = Fraction(1)
            else:
                gates += p
                renew = q
                following[served + 1] += p * (1 - q)
            if renew:
                renewals += p * renew if q is not None else 0
                draws += p * renew
                switches += p * renew * Fraction(models - 1, models)
                following[1] += p * renew
        states = following
    last = sum(served * p for served, p in states.items())
    return {
        "draws (first included)": draws,
        "gate evaluations": gates,
        "renewals": renewals,
        "model switches": switches,
        "requests per draw": Fraction(requests) / draws,
        "length of the last, censored draw": last,
    }


def measured(rdd, requests, models, every, chance, trials):
    names = [f"m{i}" for i in range(models)]
    catalog = [{"provider": "fixture", "model": name, "efforts": ["low"]} for name in names]
    profile = {"models": [{"provider": "fixture", "model": name} for name in names]}
    if every > 1:
        profile["draw_every_requests"] = every
    if chance:
        profile["redraw_chance"] = chance
    totals = defaultdict(float)
    with tempfile.TemporaryDirectory() as scratch:
        path = os.path.join(scratch, "rdd.json")
        with open(path, "w") as f:
            json.dump(profile, f)
        for _ in range(trials):
            retained, served, model = None, 0, None
            for _ in range(requests):
                snapshot = {"current": catalog[0], "models": catalog, "retained": retained,
                            "requests_since": served if retained else None}
                out = subprocess.run([rdd, "__pi-draw", path], input=json.dumps(snapshot),
                                     capture_output=True, text=True, check=True,
                                     env=dict(os.environ, RDD_JOURNAL="off"))
                answer = json.loads(out.stdout)
                gate = next((d for d in (answer or {}).get("dimensions", []) if d["name"] == "renewal"), None)
                totals["gate evaluations"] += gate is not None
                if answer is None or answer.get("held"):
                    served += 1
                    continue
                totals["draws (first included)"] += 1
                totals["renewals"] += gate is not None
                totals["model switches"] += model is not None and answer["model"] != model
                model, served = answer["model"], 1
                retained = {"provider": "fixture", "model": model, "effort": "low", "strategy": None}
            totals["length of the last, censored draw"] += served
    values = {name: value / trials for name, value in totals.items()}
    values["requests per draw"] = requests / values["draws (first included)"]
    return values


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--chance", type=int, default=25, help="redraw chance in percent")
    parser.add_argument("--every", type=int, default=1, help="fixed hold before the gate")
    parser.add_argument("--models", type=int, default=3, help="equally weighted models")
    parser.add_argument("--requests", type=int, default=20, help="requests in a session")
    parser.add_argument("--rdd", help="measure this rdd executable's sampler as well")
    parser.add_argument("--trials", type=int, default=200)
    args = parser.parse_args()
    if not 1 <= args.chance <= 99 or args.every < 1 or args.models < 1 or args.requests < 2:
        parser.error("use a chance from 1 to 99, a hold of at least 1, and at least two requests")
    mean = args.every - 1 + Fraction(100, args.chance)
    fixed_every = max(1, round(mean))
    variance = (1 - Fraction(args.chance, 100)) / Fraction(args.chance, 100) ** 2
    print(f"{args.requests} requests, {args.models} models; random lifetime: hold {args.every}, "
          f"then redraw with chance {args.chance}% (mean {float(mean):.2f}, variance {float(variance):.2f}); "
          f"fixed hold of {fixed_every} for comparison")
    random_ = exact(args.requests, args.models, args.every, args.chance)
    fixed = exact(args.requests, args.models, fixed_every, None)
    print(f"{'':36}{'random':>10}{'fixed':>10}")
    for name in random_:
        print(f"{name:36}{float(random_[name]):10.3f}{float(fixed[name]):10.3f}")
    if args.rdd:
        sampled = measured(args.rdd, args.requests, args.models, args.every, args.chance, args.trials)
        print(f"\nmeasured from {args.rdd}, {args.trials} sessions")
        for name in random_:
            print(f"{name:36}{sampled.get(name, 0):10.3f}")


if __name__ == "__main__":
    main()
