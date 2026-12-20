# Single-file SFTP uploads

The optimized Stage 1 upload path is the reference. Before any upload changes, the [pre-change run](s3-before.csv) took 14.746 seconds for 256 MiB at 50 ms RTT. Every paired test reuses that saved upload-only executable. All three stages share an uncommitted workspace based on revision `204dc175f9360818d353e8a72ad203c059d2c72f`. The [Stage 1 environment and lockfile](../README.md) are unchanged.

## Measurements

The desktop defaults to one writer. The candidate requests four SSH connections and 8 MiB ranges. Each sample starts with a connected browser and its transfer channel ready. Timing runs through final publication and includes setting up three additional connections, testing the server, syncing checkpoint records, writing, closing worker handles and reading the entire staged file back. The Stage 1 path only uploads. Both paths independently check the final byte count and SHA-256 on the fixture filesystem outside the timer.

| Server and profile | MiB | Pairs | Stage 1 median | Parallel median | Median paired speedup (95% interval) |
| --- | ---: | ---: | ---: | ---: | ---: |
| [OpenSSH, 50 ms](s3-main.csv) | 256 | 10 | 14.599 s | 10.654 s | 1.370× (1.348–1.384) |
| [OpenSSH, 50 ms, repeat](s3-final.csv) | 256 | 10 | 14.495 s | 10.593 s | 1.360× (1.289–1.380) |
| [AsyncSSH 2.25.0, 50 ms](s3-secondary.csv) | 256 | 3 | 16.753 s | 12.891 s | 1.300× (1.230–1.420) |
| [OpenSSH, local](s3-local.csv) | 256 | 10 | 0.323 s | 0.463 s | 0.697× (0.670–0.740) |
| [OpenSSH, 50 ms, fsync and POSIX rename denied](s3-small.csv) | 32 | 3 | 2.084 s | 5.124 s | 0.407× (0.324–0.412) |

Each paired CSV includes a warm-up pair at index zero. Timed pairs randomize order with seed 123. Each interval comes from 10,000 bootstrap resamples of the paired ratios. The smaller file tests deliberately bypass the desktop threshold. Three-pair tests are exploratory. Native loopback is unrestricted. Delayed profiles use measured 50 ms RTT and a shared 1 Gbit/s netem queue on isolated loopback with MTU 1500. Both directions share that queue. Data is seeded, incompressible and stored on tmpfs.

The [screening run](s3-screen.csv) tried two writers with 8 MiB ranges (14.71 s), four with 8 MiB (10.48 s) and six with 16 MiB (11.25 s). These single observations selected the four-writer configuration for paired runs. The first 256 MiB delayed batch used 0.983 and 1.438 median client CPU seconds respectively, including primary login and independent hashing. The repeat reached 17.7 and 24.2 MiB/s respectively and used 0.987 and 1.463 median client CPU seconds. Each ten-pair OpenSSH batch had 55 accepted logins including warm-up. The second server used AsyncSSH 2.25.0 on Python 3.13.18 with the repeat binary. Its four pairs including warm-up produced 20 successful logins. Median client CPU time rose from 1.061 to 1.523 seconds. A separate 8 MiB smoke check with two writers was run during the OpenSSH repeat. The parallel benchmark requires a complete range checkpoint, so a sequential fallback fails the run.

## Compatibility and recovery

- The opt-in applies to a saved site after connecting. New and existing profiles start at one writer. The desktop permits up to six per file, with the strictest site limits among open tabs. Parallel uploads require reusable unattended authentication, a regular source of at least 256 MiB and a successful directory-specific write probe.
- The owner creates a private staging file exclusively. Every worker must see the same random marker before data writes. Each uses positional local reads in blocks up to 1 MiB and up to 64 outstanding SFTP writes of at most 32 KiB each. Upload progress counts acknowledged payload once. Readback uses the download throttle and compares the remote ranges against both the local file and recorded SHA-256 digests.
- A write error stops further dispatch and drains acknowledgements. A single sequential retry uses a fresh exclusive file. On resume, the old partial is only a read source. Validate both sides of saved ranges, copy them into a new partial using SFTP `copy-data`, fill holes and verify again. If the server refuses the copy, restart sequentially. An uncertain rename is never retried automatically.
- The integration suite uses OpenSSH with the usual extensions and with separate restrictions on readback, replacement and server-side copying. In-memory SFTP handlers exercise competing opens, append behavior, inconsistent views, rejected and delayed writes, close failures and a lost rename reply.

Keep uploads opt-in. The local and small-file controls exceed the regression limit. Reading back the full file costs about one file of additional downstream traffic. Physical links, slow storage, large mixed queues, browsing latency and proxy or jump-host throughput remain unmeasured.

## Reproduction

See the [runner instructions](../../README.md#stage-3-uploads). For these saved comparisons use `stage1 4-8`. Recompute the table from the repository root with `python3 tools/transfer-bench/compare.py tools/transfer-bench/results/uploads/s3-{main,final,local,small,secondary}.csv`.

| Release binary | SHA-256 |
| --- | --- |
| Saved Stage 1 upload | `822d813a20b0902bc5a9e6227fe61ec2368167d011fe4915d82dfd2dc05a9e15` |
| Stage 3 screening | `1222a808602cbec96acad5203c32cfa095b52893a6d4eae2dce5f2005c2bd192` |
| Stage 3 initial pairs | `9f05efa1cfeb2938afa3df9a88ac3cb4a13e28ec79a65069edf36490945a072f` |
| Stage 3 repeat with recovery, shared writer stop signal and post-close file checks | `e5e25cf5b65ecea6f5b72e0e52e4ac85c06ddd616c465b73bf8fb506db0cbed9` |
