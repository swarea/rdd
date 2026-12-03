#!/usr/bin/env python3
"""Compare fixed and random draw lifetimes over a session of requests.

A fixed hold of N requests redraws at every Nth request. With a redraw
chance q, a draw is held for N requests and then each later request redraws
with probability q, so it serves N - 1 + G requests, G geometric on 1, 2, ...
with mean 1/q. The schedule of draws is independent of the model sampler.

Compare equally weighted models with --models or set their weights with
--capsules. Add --model-deck to deal those weights from a finite pool.
The exact calculation tracks the schedule and averages over the model
sequences it permits. With --rdd, the measurement calls the Pi sampler,
applying every returned decision as the extension would.
Pass --effort-every and --strategy-every together to measure how often
the two request cadences draw separately or on the same request.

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


CADENCE_COUNTS = ("effort draws", "strategy draws", "effort and strategy draw together")


def cadence_values(counts, requests):
    effort, strategy, both = (count / requests for count in counts)
    return dict(zip(CADENCE_COUNTS, counts)) | {
        "covariance of draw indicators": both - effort * strategy,
    }


def exact(requests, capsules, every, chance, pool, cadence=None):
    """State: requests on this draw, draws in this cycle, requests in this cycle.

    Conditional on the schedule, each draw's indicator of model i has
    variance p*(1-p). Two distinct draws in the same pool cycle have
    covariance -p*(1-p)/(size-1); all other distinct draws are independent.
    """
    q = Fraction(chance, 100) if chance else None
    size = sum(capsules) if pool else 1
    switch = 1 - sum(Fraction(c, sum(capsules)) ** 2 for c in capsules)
    within_pool = switch * Fraction(size, size - 1) if size > 1 else switch
    states = {(1, 1, 1): Fraction(1)}
    draws, gates, renewals, switches = Fraction(1), Fraction(0), Fraction(0), Fraction(0)
    draw_squares = cycle_squares = Fraction(1)
    counts = [Fraction(1)] * 3
    for _ in range(requests - 1):
        following = defaultdict(Fraction)
        for (served, slot, cycle_age), p in states.items():
            if served < every:
                renew = Fraction(0)
            elif q is None:
                renew = Fraction(1)
            else:
                gates += p
                renewals += p * q
                renew = q
            if renew < 1:
                keep = p * (1 - renew)
                following[served + 1, slot, cycle_age + 1] += keep
                if cadence:
                    effort = served % cadence[0] == 0
                    strategy = served % cadence[1] == 0
                    for i, drawn in enumerate((effort, strategy, effort and strategy)):
                        counts[i] += keep * drawn
                draw_squares += keep * (2 * served + 1)
                cycle_squares += keep * (2 * cycle_age + 1)
            if renew:
                step = p * renew
                if cadence:
                    counts = [count + step for count in counts]
                draws += step
                draw_squares += step
                if slot == size:
                    following[1, 1, 1] += step
                    switches += step * switch
                    cycle_squares += step
                else:
                    following[1, slot + 1, cycle_age + 1] += step
                    switches += step * within_pool
                    cycle_squares += step * (2 * cycle_age + 1)
        states = following
    last = sum(served * p for (served, _, _), p in states.items())
    exposure_factor = draw_squares
    if size > 1:
        exposure_factor -= (cycle_squares - draw_squares) / (size - 1)
    values = {
        "draws (first included)": draws,
        "gate evaluations": gates,
        "renewals": renewals,
        "model switches": switches,
        "requests per draw": Fraction(requests) / draws,
        "length of the last, censored draw": last,
    }
    for i, count in enumerate(capsules, 1):
        p = Fraction(count, sum(capsules))
        values[f"exposure variance, model {i}"] = p * (1 - p) * exposure_factor
    if cadence:
        values.update(cadence_values(counts, requests))
    return values


def measured(rdd, requests, capsules, every, chance, trials, pool, cadence=None):
    names = [f"m{i}" for i in range(len(capsules))]
    efforts = ["low", "high"] if cadence else ["low"]
    catalog = [{"provider": "fixture", "model": name, "efforts": efforts} for name in names]
    profile = {
        "model_deck": pool,
        "models": [{"provider": "fixture", "model": name, "capsules": count}
                   for name, count in zip(names, capsules)],
    }
    if every > 1:
        profile["draw_every_requests"] = every
    if chance:
        profile["redraw_chance"] = chance
    if cadence:
        profile["effort_every_requests"], profile["strategy_every_requests"] = cadence
    totals = defaultdict(float)
    squares = defaultdict(float)
    expected = {name: requests * count / sum(capsules) for name, count in zip(names, capsules)}
    with tempfile.TemporaryDirectory() as scratch:
        path = os.path.join(scratch, "rdd.json")
        with open(path, "w") as f:
            json.dump(profile, f)
        for _ in range(trials):
            retained, served, model = None, 0, None
            effort_age = strategy_age = 0
            used, exposures = [], defaultdict(int)
            for _ in range(requests):
                snapshot = {"current": catalog[0], "models": catalog, "retained": retained,
                            "requests_since": served if retained else None, "models_used": used}
                if cadence:
                    snapshot.update(effort_requests_since=effort_age, strategy_requests_since=strategy_age)
                out = subprocess.run([rdd, "__pi-draw", path], input=json.dumps(snapshot),
                                     capture_output=True, text=True, check=True,
                                     env=dict(os.environ, RDD_JOURNAL="off"))
                answer = json.loads(out.stdout)
                gate = next((d for d in (answer or {}).get("dimensions", []) if d["name"] == "renewal"), None)
                totals["gate evaluations"] += gate is not None
                held = answer is None or answer.get("held")
                if cadence:
                    effort = not held or "effort" in (answer or {})
                    strategy = not held or "seed" in (answer or {})
                    for key, drawn in zip(CADENCE_COUNTS, (effort, strategy, effort and strategy)):
                        totals[key] += drawn
                    effort_age = 1 if effort else effort_age + 1
                    strategy_age = 1 if strategy else strategy_age + 1
                if held:
                    served += 1
                    exposures[model] += 1
                    if cadence and answer:
                        retained.update({key: answer[key] for key in ("effort", "strategy") if key in answer})
                    continue
                totals["draws (first included)"] += 1
                totals["renewals"] += gate is not None
                totals["model switches"] += model is not None and answer["model"] != model
                model, served = answer["model"], 1
                used = answer.get("models_used", [])
                exposures[model] += 1
                retained = {"provider": "fixture", "model": model, "effort": answer["effort"],
                            "strategy": answer["strategy"] if cadence else None}
            totals["length of the last, censored draw"] += served
            for name in names:
                squares[name] += (exposures[name] - expected[name]) ** 2
    values = {name: value / trials for name, value in totals.items()}
    values["requests per draw"] = requests / values["draws (first included)"]
    for i, name in enumerate(names, 1):
        # The mean is known exactly, so use it as the variance's center.
        values[f"exposure variance, model {i}"] = squares[name] / trials
    if cadence:
        values.update(cadence_values([values[key] for key in CADENCE_COUNTS], requests))
    return values


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--chance", type=int, default=25, help="redraw chance in percent")
    parser.add_argument("--every", type=int, default=1, help="fixed hold before the gate")
    weights = parser.add_mutually_exclusive_group()
    weights.add_argument("--models", type=int, help="equally weighted models (default: 3)")
    weights.add_argument("--capsules", help="weights of each model, such as 3,2,1")
    parser.add_argument("--model-deck", action="store_true", help="deal models from the finite pool")
    parser.add_argument("--requests", type=int, default=20, help="requests in a session")
    parser.add_argument("--rdd", help="measure this rdd executable's sampler as well")
    parser.add_argument("--trials", type=int, default=200)
    parser.add_argument("--effort-every", type=int, help="requests per effort while the model holds")
    parser.add_argument("--strategy-every", type=int, help="requests per strategy while the model holds")
    args = parser.parse_args()
    if not 1 <= args.chance <= 99 or args.every < 1 or args.requests < 2 or args.trials < 1:
        parser.error("use a chance from 1 to 99, a positive hold and trials, and at least two requests")
    try:
        models = 3 if args.models is None else args.models
        capsules = [int(c) for c in args.capsules.split(",")] if args.capsules else [1] * models
    except ValueError:
        parser.error("--capsules takes integer counts")
    if not 1 <= len(capsules) <= 32 or any(not 1 <= c <= 12 for c in capsules):
        parser.error("use 1 to 32 models and 1 to 12 capsules per model")
    if args.model_deck and len(capsules) < 2:
        parser.error("a model deck needs at least two models")
    cadence = None
    if args.effort_every is not None or args.strategy_every is not None:
        cadence = (args.effort_every, args.strategy_every)
        if not all(value is not None and 1 <= value <= 10_000 for value in cadence):
            parser.error("give both --effort-every and --strategy-every, each 1 to 10000")
    mean = args.every - 1 + Fraction(100, args.chance)
    fixed_every = max(1, round(mean))
    variance = (1 - Fraction(args.chance, 100)) / Fraction(args.chance, 100) ** 2
    method = "finite model pool" if args.model_deck else "independent model draws"
    print(f"{args.requests} requests, {method}, capsules {','.join(map(str, capsules))}; "
          f"random lifetime: hold {args.every}, "
          f"then redraw with chance {args.chance}% (mean {float(mean):.2f}, variance {float(variance):.2f}); "
          f"fixed hold of {fixed_every} for comparison")
    random_ = exact(args.requests, capsules, args.every, args.chance, args.model_deck, cadence)
    fixed = exact(args.requests, capsules, fixed_every, None, args.model_deck, cadence)
    print(f"{'':36}{'random':>10}{'fixed':>10}")
    for name in random_:
        print(f"{name:36}{float(random_[name]):10.3f}{float(fixed[name]):10.3f}")
    if args.rdd:
        random_sample = measured(args.rdd, args.requests, capsules, args.every, args.chance,
                                 args.trials, args.model_deck, cadence)
        fixed_sample = measured(args.rdd, args.requests, capsules, fixed_every, None,
                                 args.trials, args.model_deck, cadence)
        print(f"\nmeasured from {args.rdd}, {args.trials} sessions per lifetime")
        for name in random_:
            print(f"{name:36}{random_sample.get(name, 0):10.3f}{fixed_sample.get(name, 0):10.3f}")


if __name__ == "__main__":
    main()
