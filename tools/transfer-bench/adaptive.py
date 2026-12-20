"""Summarize complete randomized blocks and optionally export sanitized telemetry."""

import argparse
import csv
import random
import re
from pathlib import Path
from statistics import median


def telemetry(log):
    blocks = {}
    for line in log.read_text().splitlines():
        if line.startswith("sample,"):
            _, index, mode = line.split(",")
            block = blocks[int(index), mode] = {"changes": [], "ports": 0}
        elif line.startswith("workers,"):
            _, t, n, progress, reason = line.split(",", 4)
            block["changes"].append((float(t), int(n), int(progress), reason))
        elif line.startswith("discarded,"):
            block["discarded"] = line.split(",")[1]
        elif line.startswith("small,"):
            _, block["wait"], block["small"] = line.split(",")
        elif line.startswith("Accepted publickey"):
            block["ports"] += 1
        elif match := re.search(r"client_cpu_s=([.0-9]+)", line):
            block["cpu"] = match[1]
    return blocks


def export(path, rows, blocks):
    with path.open("w", newline="") as out:
        report = csv.writer(out, lineterminator="\n")
        report.writerow(
            [
                "pair",
                "mode",
                "logins",
                "client_cpu_s",
                "last_change_s",
                "worker_seconds",
                "small_first_s",
                "small_done_s",
                "discarded_bytes",
                "events",
            ]
        )
        for row in rows:
            mode = row["mode"]
            entry = blocks[int(row["pair"]), mode]
            workers = 1
            settled = 0.0
            last = 0.0
            total = 0.0
            events = []
            for t, n, progress, reason in entry["changes"]:
                if n != workers:
                    total += workers * (t - last)
                    if reason != "Finalizing":
                        settled = t
                    last = t
                    workers = n
                events.append(f"{t:.3f}s {n} @ {progress} B {reason}")
            total += workers * (float(row["seconds"]) - last)
            # Old executables lack readiness timestamps. Do not invent them.
            known = not mode.startswith("fixed")
            report.writerow(
                [
                    row["pair"],
                    mode,
                    entry["ports"],
                    entry["cpu"],
                    f"{settled:.3f}" if known else "",
                    f"{total:.3f}" if known else "",
                    entry.get("wait", ""),
                    entry.get("small", ""),
                    entry.get("discarded", ""),
                    " | ".join(events),
                ]
            )


def summarize(path, events):
    with path.open() as f:
        rows = list(csv.DictReader(f))
    modes = {r["mode"] for r in rows}
    pairs = {int(r["pair"]) for r in rows}
    times = {(int(r["pair"]), r["mode"]): float(r["seconds"]) for r in rows}
    if (
        len({(r["direction"], r["rtt"], r["bytes"]) for r in rows}) != 1
        or len(times) != len(rows)
        or pairs != set(range(len(pairs)))
        or set(times) != {(i, m) for i in pairs for m in modes}
    ):
        raise SystemExit(f"{path}: missing or duplicate rows or mixed profiles")
    if events:
        export(
            path.with_suffix(".events.csv"), rows, telemetry(path.with_suffix(".log"))
        )
    if len(pairs) == 1:
        print(path, "screen only")
        return
    pairs = sorted(pairs - {0})
    central = {m: median(times[i, m] for i in pairs) for m in modes}
    print(path, len(pairs), "pairs", {m: round(central[m], 3) for m in sorted(modes)})
    for auto in sorted(m for m in modes if m.startswith("auto")):
        cap = int(auto[4:].split("-")[0])
        base = "stage1" if "stage1" in modes else "default"
        allowed = [
            m
            for m in modes
            if m == base
            or (
                re.fullmatch(r"(fixed)?\d+-\d+", m)
                and int(m.removeprefix("fixed").split("-")[0]) <= cap
            )
        ]
        best = min(allowed, key=central.get)
        for reference in dict.fromkeys([base, best]):
            ratios = [times[i, reference] / times[i, auto] for i in pairs]
            if len(ratios) == 1:
                print(f"{auto}: {ratios[0]:.3f}x vs {reference} (single pair)")
                continue
            rng = random.Random(123)
            boot = sorted(
                median(rng.choices(ratios, k=len(pairs))) for _ in range(10000)
            )
            print(
                f"{auto}: {median(ratios):.3f}x vs {reference} (95% bootstrap {boot[249]:.3f}–{boot[9749]:.3f})"
            )
        print(f"{auto}: {central[best] / central[auto]:.1%} of best allowed ({best})")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--events",
        action="store_true",
        help="read adjacent .log files and export .events.csv",
    )
    parser.add_argument("files", type=Path, nargs="+")
    args = parser.parse_args()
    for path in args.files:
        summarize(path, args.events)
