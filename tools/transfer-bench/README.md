# SFTP transfer benchmarks

Run from the repository root as an ordinary Linux user. Requirements include Python 3.11+, Cargo, OpenSSH client and server, util-linux with `unshare --keep-caps`, iproute2, ping and permission to create unprivileged user and network namespaces. Delay tests also need netem. The runner creates a private loopback network, starts the repository's pinned-key OpenSSH fixture, then shuts it down and removes its files. It does not need root. Allow space in /tmp for three copies of the input (five for the dual-channel diagnostic).

## Reproduce the comparison

```sh
cargo build --release --locked -p fileclaw-sftp --example transfer_bench
python3 tools/transfer-bench/run.py --pairs 10 --mib 32 --rtt 20 --rate 1gbit w2+a16 default >target/times.csv 2>target/times.log
python3 tools/transfer-bench/compare.py target/times.csv
```

- `default` uses production SSH and SFTP settings. `w2+a16` recreates the original configuration with the pinned libraries. For comparisons across revisions, save the old release example as `target/stock-bench` **before** rebuilding and use `stock` instead of `w2+a16`. The two binaries must produce the same four output columns.
- Experimental modes start with library defaults. Combine options with `+`. Use `w2`, `w8` or `w16` for SSH receive window in MiB, `r1` through `r64` for read depth, `a1` through `a64` for write depth, `p32`, `p64` or `p128` for preferred write frame size in KiB and `b64`, `b256` or `b1024` for copy buffer in KiB. Server limits still apply. The comparison script expects two modes including `default`.
- Omit both network flags for native loopback. A positive `--rtt` sets the isolated loopback MTU to 1500 and adds half that many milliseconds of delay per traversal. `--rate` adds a netem rate on that same queue. Both directions and ACKs share it. Confirm the observed ping latency in the log. This emulates delay on a single host and cannot certify real link capacity.
- Use `VERIFY=1` to include remote download verification and `--without-extensions` to deny OpenSSH fsync and POSIX rename. Use `DIAGNOSTICS=1` separately for advertised limits, checkpoint offsets and times, publication start and peak client RSS. Logs also record tool versions, revision, binary and lockfile digests, and client CPU time for the whole process including login and hashing.
- `python3 tools/transfer-bench/run.py --pairs 0 --mib 16 --rtt 20 --rate 1gbit dual` runs an extra diagnostic with two concurrent complete downloads on separate channels of one SSH connection. The third row reports combined bytes and elapsed time. These two reads use fresh files without journaling. Do not compare this row as a single-file speedup.

## Measurement boundaries

The data generator uses seed 42. Each sample starts a new process and SSH login, opens two channels, uploads once, then downloads the published file over the same transfer channel. Setup time is reported separately and repeated on both rows. Each direction times the production transfer function through publication, including a shared-throttle object with no speed limit and recovery checkpoints synced to a disposable journal. The callback writes debug records, so this measures checkpoint and sync costs without the desktop queue database. SHA-256 and length checks run outside the timer. Failure stops the run and leaves earlier samples in the CSV.

Pair zero warms up each mode. Later pairs randomize mode order with seed 123. The comparison prints medians of seconds and of within-pair baseline/candidate time ratios. The 95% interval uses 10,000 bootstrap resamples of the paired ratios. Check the requested number of pairs completed and review outliers. Keep the machine idle, retain stderr locally and avoid publishing raw sshd logs. For sustained throughput use larger inputs to reach at least 30 seconds per direction and repeat on separate physical hosts before drawing deployment conclusions.

For time spent waiting on reads, writes, checkpoint and terminal flushes, and journal callbacks, build a **separate diagnostic run**. Copy metrics count application chunks. An SFTP request can span several chunks and a write can produce several requests. A write may wait for an earlier acknowledgement. Do not treat these totals as wire-level packet timings.

```sh
cargo build --release --locked -p fileclaw-sftp --example transfer_bench --features transfer-metrics
DIAGNOSTICS=1 python3 tools/transfer-bench/run.py --pairs 0 --mib 16 --rtt 20 --rate 1gbit w2+a16 default
cargo build --release --locked -p fileclaw-sftp --example transfer_bench
```

See the [Stage 1 measurement record](results/README.md) for the initial comparison.

## Stage 2 downloads

Build the download-only example. The fixture generates a deterministic remote file before timing and uses the desktop login and transfer paths. Each process connects the primary browser and prepares the transfer channel before the measured interval. The timer includes additional SSH logins, range work, journal callbacks, handle checks and final publication. It excludes the independent local SHA-256 comparison. SSHD logs show accepted TCP client ports. The disposable fixture allows four session channels per transport in this mode for the channels-only comparison.

```sh
cargo build --locked --release -p fileclaw-sftp --example download_bench
python3 tools/transfer-bench/run.py --downloads --pairs 10 --mib 256 --rtt 50 --rate 1gbit default 4-8 >target/downloads.csv 2>target/downloads.log
python3 tools/transfer-bench/compare.py target/downloads.csv
```

- `default` exercises the optimized single-connection path in the current binary. Use `stage1` instead to compare with the separately saved pre-implementation executable at `target/stage1-download` if available. The saved executable is a local build artifact.
- `4-8` requests four independent transports including the primary and 8 MiB ranges. The benchmark lowers the minimum file size to 1 MiB and permits up to eight connections for experiments. Desktop users can select up to six. A file with just one range stays sequential. The engine caps worker count at the number of ranges.
- `channels-32` requests two readers with 32 MiB ranges over one SSH connection. For an exploratory sweep use `--pairs 0` with `default channels-32 2-32 4-32 8-32 4-8 4-128`. Inspect the CSV directly. For each timed comparison use exactly two modes, one of them a reference.
- Compare like profiles. SSH login cost, network delay, the number of ranges and local storage can all move the crossover point. Use `VERIFY=1` for the extra remote readback. The fixture uses key authentication and does not measure interactive login or workstation proxy performance.

See the [Stage 2 results](results/segments/README.md) for timings, boundaries and remaining tests.

## Stage 3 uploads

The upload-only example uses the desktop SFTP session with a pre-opened transfer channel. The timer includes helper authentication, probing, writing, checkpoint sync, close, full parallel readback and publication. A second SHA-256 comparison on the fixture filesystem runs after timing for both modes. Stage 1 has no mandatory SFTP readback. The benchmark fails if the parallel sample does not finish with a complete range checkpoint. Use a file larger than the chosen range size. The example lowers the desktop eligibility threshold to 1 MiB to measure small-file overhead.

```sh
cargo build --locked --release -p fileclaw-sftp --example upload_bench
python3 tools/transfer-bench/run.py --uploads --pairs 10 --mib 256 --rtt 50 --rate 1gbit default 4-8 >target/uploads.csv 2>target/uploads.log
python3 tools/transfer-bench/compare.py target/uploads.csv
```

Use `default` for the optimized one-connection production path or `stage1` for a pre-change upload-only executable saved at `target/stage1-upload`. The two numbers in `4-8` select four SSH connections and 8 MiB ranges. The desktop permits up to six connections. See the [Stage 3 results](results/uploads/README.md).

For a second implementation, the optional AsyncSSH fixture runs with its own disposable keys and SFTP root inside the private network namespace. The Python dependency is only for that fixture.

```sh
uv venv target/s3-asyncssh
uv pip install --python target/s3-asyncssh/bin/python asyncssh==2.25.0
target/s3-asyncssh/bin/python tools/transfer-bench/run.py --uploads --asyncssh --mib 256 --rtt 50 --rate 1gbit --pairs 3 default 4-8 >target/secondary.csv 2>target/secondary.log
python3 tools/transfer-bench/compare.py target/secondary.csv
```

Run `bash tools/upload-compat.sh` separately to test OpenSSH with readback, replacement or server-side copying denied.

## Stage 4 adaptive concurrency

Prepare release versions of both single-file examples. Use the same binaries for every sample of a batch. For cross-revision testing save the optimized Stage 1 binaries as `target/stage1-download` and `target/stage1-upload`, and the fixed examples as `target/stage2-download` and `target/stage3-upload`. The logged binary hashes distinguish working-tree builds even when their Git revision is the same.

```sh
cargo build --locked --release -p fileclaw-sftp --example download_bench --example upload_bench
for direction in downloads uploads; do
    out=target/stable-$direction
    python3 tools/transfer-bench/run.py --"$direction" --pairs 10 --mib 256 --rtt 50 --rate 1gbit stage1 fixed2-8 fixed4-8 fixed8-8 auto4-8 >"$out.csv" 2>"$out.log"
    python3 tools/transfer-bench/adaptive.py --events "$out.csv"
done
```

- Without saved builds substitute `default 2-8 4-8 8-8 auto4-8` to measure the current single-connection, fixed and automatic paths. Each number after the dash is the range size in MiB. `auto4-8` starts with one connection and has a cap of four. `trial4-8` uses a five-second minimum interval. The automatic path honors the 256 MiB desktop threshold. Fixed benchmark modes force segmentation for smaller test files.
- The eight-connection diagnostic raises the fixture budget beyond the six-connection desktop maximum. The comparison uses the fastest median among the single and fixed counts at or below the automatic cap. Pair zero is excluded from medians. Use `--pairs 0` for one exploratory run of each mode.
- `--events` reads a log next to each CSV and emits a sanitized `.events.csv`. Keep the original logs private. Worker-seconds integrate the reported ready worker counts through publication, including one primary from dispatch. The last change is measured from dispatch to the last observed change in count, excluding final teardown. Connection startup and probe time contribute to elapsed time. The worker metric excludes helpers still connecting. Historical fixed binaries only report login counts. Discarded bytes count acknowledged payload lost on a sequential restart, excluding probe traffic, readback and TCP retransmission.
- To replay changing conditions use the current binaries and add `--timeline`. Start with a positive RTT and rate. One second after transfer start the isolated loopback changes to 65 ms RTT, 200 Mbit/s and 0.1% random loss. At two seconds a 1 MiB job starts on the same browser session. The automatic cap changes to 2, 1 and 4 at 700 ms intervals. At four seconds the original network settings return. Every mode sees the same scheduled changes. Exact lost packets vary. The small job reports dispatch to first progress and dispatch to completion. The upload progress signal can precede server acknowledgement on the sequential path. This exercises the production transport outside the desktop scheduler.

```sh
python3 tools/transfer-bench/run.py --downloads --pairs 0 --timeline --mib 256 --rtt 20 --rate 1gbit default 2-8 4-8 8-8 auto4-8 >target/change.csv 2>target/change.log
python3 tools/transfer-bench/adaptive.py --events target/change.csv
```
