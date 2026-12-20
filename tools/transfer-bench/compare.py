"""Summarize paired application timings. Pair zero is always a warm-up."""

import csv
import random
import sys
from statistics import median


def summarize(path):
    with open(path) as file:
        rows = list(csv.DictReader(file))
    profiles = {(r["rtt"], r["bytes"]) for r in rows}
    modes = {r["mode"] for r in rows}
    directions = {r["direction"] for r in rows}
    single_direction = len(directions) == 1
    if (
        len(profiles) != 1
        or len(modes) != 2
        or (not single_direction and "default" not in modes)
    ):
        sys.exit(f"{path}: expected one profile and two modes including default")
    if single_direction:
        baseline = "stage1" if "stage1" in modes else "default"
        if baseline not in modes:
            sys.exit("Include stage1 or default as the single-connection reference")
        (candidate,) = modes - {baseline}
    else:
        candidate = "default"
        (baseline,) = modes - {candidate}
    pairs = {int(r["pair"]) for r in rows} - {0}
    samples = {
        (int(r["pair"]), r["mode"], r["direction"]): float(r["seconds"]) for r in rows
    }
    if (
        not pairs
        or len(samples) != len(rows)
        or set(samples)
        != {(i, m, d) for i in pairs | {0} for m in modes for d in directions}
    ):
        sys.exit(f"{path}: missing or duplicate samples")
    print(f"{path} ({len(pairs)} pairs, {baseline} vs {candidate})")
    for direction in sorted(directions):
        before = [samples[i, baseline, direction] for i in sorted(pairs)]
        after = [samples[i, candidate, direction] for i in sorted(pairs)]
        ratios = [a / b for a, b in zip(before, after)]
        rng = random.Random(123)
        boot = sorted(median(rng.choices(ratios, k=len(pairs))) for _ in range(10000))
        print(
            f"{direction}: {median(before):.6f} -> {median(after):.6f} s, "
            f"{median(ratios):.3f}x (95% CI {boot[249]:.3f}–{boot[9749]:.3f})"
        )


for path in sys.argv[1:]:
    summarize(path)
