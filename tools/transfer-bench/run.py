"""Run from the repository root. Each invocation gets its own loopback network."""

import argparse
import csv
import hashlib
import os
import platform
import random
import resource
import subprocess as sp
import sys
import time
from pathlib import Path

parser = argparse.ArgumentParser()
direction = parser.add_mutually_exclusive_group()
direction.add_argument("--uploads", action="store_true")
direction.add_argument("--downloads", action="store_true")
parser.add_argument("--timeline", action="store_true")
parser.add_argument("--mib", type=int, default=64)
parser.add_argument("--pairs", type=int, default=10)
parser.add_argument("--rtt", type=int, default=0)
parser.add_argument("--rate", default="")
server_kind = parser.add_mutually_exclusive_group()
server_kind.add_argument("--without-extensions", action="store_true")
server_kind.add_argument("--asyncssh", action="store_true")
parser.add_argument("modes", nargs="+")
args = parser.parse_args()
if min(args.mib, args.pairs, args.rtt) < 0:
    parser.error("sizes, counts and delays must be non-negative")
single = args.downloads or args.uploads
fixed = "target/stage3-upload" if args.uploads else "target/stage2-download"
reference = "target/stage1-upload" if args.uploads else "target/stage1-download"
if ("stage1" in args.modes and not single) or ("stock" in args.modes and single):
    parser.error(
        "Use stage1 with --uploads or --downloads and stock with the original benchmark"
    )
if args.timeline and (
    not args.rtt
    or not args.rate
    or not single
    or any(m.startswith(("fixed", "stage1", "stock")) for m in args.modes)
):
    parser.error(
        "Timeline tests require --rtt, --rate and current upload/download binaries"
    )
if not single and any(m.startswith("fixed") for m in args.modes):
    parser.error("Use fixedN-MiB with --downloads or --uploads")
if len(set(args.modes)) != len(args.modes):
    parser.error("duplicate modes")

if "_PARENT_NET" not in os.environ:
    os.environ["_PARENT_NET"] = os.readlink("/proc/self/ns/net")
    os.execvp("unshare", ["unshare", "-Ucn", "--keep-caps", sys.executable, *sys.argv])
if (
    os.readlink("/proc/self/ns/net") == os.environ["_PARENT_NET"]
    or len(sp.check_output(["ip", "-o", "link"]).splitlines()) != 1
):
    sys.exit("Run with unshare -Ucn --keep-caps in a fresh network namespace")


def fingerprint(path):
    with open(path, "rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


binary = (
    Path(os.getenv("CARGO_TARGET_DIR", "target")) / "release/examples/transfer_bench"
)
if single:
    binary = binary.with_name("upload_bench" if args.uploads else "download_bench")
print(args, platform.release(), "verify", "VERIFY" in os.environ, file=sys.stderr)
for command in [["git", "rev-parse", "HEAD"], ["rustc", "-V"], ["ssh", "-V"]]:
    sp.run(command, stdout=sys.stderr, check=True)
for path in [
    "Cargo.lock",
    *([fixed] if any(m.startswith("fixed") for m in args.modes) else []),
    *([reference] if "stage1" in args.modes else []),
    binary,
    *(["target/stock-bench"] if "stock" in args.modes else []),
]:
    print(path, fingerprint(path), file=sys.stderr)
sp.run(["ip", "link", "set", "lo", "up"], check=True)
if args.rtt:
    sp.run(["ip", "link", "set", "lo", "mtu", "1500"], check=True)
    sp.run(
        [
            "tc",
            "qdisc",
            "add",
            "dev",
            "lo",
            "root",
            "netem",
            "delay",
            f"{args.rtt / 2}ms",
        ]
        + (["rate", args.rate] if args.rate else []),
        check=True,
    )
sp.run(["ping", "-c", "3", "-i", "0.2", "127.0.0.1"], stdout=sys.stderr, check=True)


def shape(delay, rate, loss):
    sp.run(
        [
            "tc",
            "qdisc",
            "change",
            "dev",
            "lo",
            "root",
            "netem",
            "delay",
            f"{delay / 2}ms",
            "rate",
            rate,
            "loss",
            loss,
        ],
        check=True,
    )


def timed_run(command, env):
    if not args.timeline:
        return sp.check_output(command, env=env, text=True, timeout=600)
    with sp.Popen(
        command, env=dict(env, FILECLAW_BENCH_TIMELINE="1"), stdout=sp.PIPE, text=True
    ) as child:
        try:
            if child.stdout.readline().strip() != "ready":
                sys.exit("Missing timeline start signal")
            start = time.monotonic()
            time.sleep(1)
            shape(65, "200mbit", "0.1%")
            time.sleep(max(0, 4 - (time.monotonic() - start)))
            shape(args.rtt, args.rate, "0%")
            result = child.communicate(timeout=600)[0]
            if child.returncode:
                raise sp.CalledProcessError(child.returncode, command)
            return result
        finally:
            if child.poll() is None:
                child.kill()
            shape(args.rtt, args.rate, "0%")


cmd = ["bash", "tools/sftp-fixture.sh", "40222"]
if args.asyncssh:
    cmd = [sys.executable, Path(__file__).with_name("secondary.py")]
elif args.without_extensions:
    cmd.append("--without-extensions")
server = sp.Popen(
    cmd,
    stdout=sp.PIPE,
    text=True,
    env=dict(os.environ, SFTP_BENCH_CHANNELS="1" if single else "0"),
)
try:
    line = server.stdout.readline()
    if not line.startswith("Fixture directory: "):
        sys.exit("SFTP fixture failed to start")
    directory = Path(line.strip().split(": ", 1)[1])
    for line in server.stdout:
        if line.startswith("Press Ctrl"):
            break
    env = dict(
        os.environ,
        SFTP_FIXTURE_PORT="40222",
        SFTP_FIXTURE_USER=sp.check_output(["id", "-un"], text=True).strip(),
        SFTP_FIXTURE_DIR=str(directory),
    )
    env.pop("FILECLAW_BENCH_TIMELINE", None)
    env["SFTP_FIXTURE_PIN"] = sp.check_output(
        ["ssh-keygen", "-lf", directory / "host_key.pub"], text=True
    ).split()[1]
    data = random.Random(42)
    with (directory / ("remote/payload" if args.downloads else "local/input")).open(
        "wb"
    ) as file:
        for _ in range(args.mib):
            file.write(data.randbytes(1024**2))
    if args.timeline:
        (directory / ("remote/small" if args.downloads else "local/small")).write_bytes(
            b"\xab" * (1024**2)
        )
    csvout = csv.writer(sys.stdout, lineterminator="\n")
    csvout.writerow(["rtt", "pair", "mode", "direction", "bytes", "setup_s", "seconds"])
    rng = random.Random(123)
    for pair in range(args.pairs + 1):
        rng.shuffle(args.modes)
        for mode in args.modes:
            command = ["target/stock-bench"] if mode == "stock" else [binary, mode]
            if mode.startswith("fixed") and single:
                command = [fixed, mode.removeprefix("fixed")]
            if mode == "stage1":
                command = [reference]
            print(f"sample,{pair},{mode}", file=sys.stderr, flush=True)
            before = resource.getrusage(resource.RUSAGE_CHILDREN)
            result = timed_run(command, env)
            after = resource.getrusage(resource.RUSAGE_CHILDREN)
            cpu = (after.ru_utime - before.ru_utime) + (
                after.ru_stime - before.ru_stime
            )
            print(f"{mode} pair={pair} client_cpu_s={cpu:.4f}", file=sys.stderr)
            for row in csv.reader(result.splitlines()):
                csvout.writerow([args.rtt, pair, mode, *row])
            sys.stdout.flush()
finally:
    server.terminate()
    server.wait()
