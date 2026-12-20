# Stage 2 download measurements

The reference is the optimized Stage 1 implementation. Its download-only executable was built and run before adding the range coordinator. Two initial 256 MiB downloads took 7.169 and 7.168 seconds at 50 ms RTT. Each comparison reused that executable with fresh connections for both modes. The Stage 1 and Stage 2 edits share an uncommitted workspace based on revision `204dc175f9360818d353e8a72ad203c059d2c72f`. The [Stage 1 environment](../README.md) and lockfile are unchanged.

| Release executable | SHA-256 |
| --- | --- |
| Stage 1, saved download-only build | `672a350317b747112b471f3c073fbe0b4d67cf1ad1a4a59f80c161f42e189f2f` |
| Stage 2, initial paired runs | `6e04f1c51cffa77e55ae07823fedecfbe9985792e85ca556ab306345e5a041ef` |
| Stage 2, repeat with bounded journal snapshots and throttle handling | `b9cbf8d0d5a69d185476f788e813a22232f136d057103e302520df15d0a78ae3` |

## Four connections versus one

Each CSV contains one warm-up pair and then randomized pairs. Times run from the start of the download to publication, including all helper startup. The mode `4-8` requests four connections and 8 MiB ranges. Each download passed an independent size and SHA-256 check. The fixture used Linux loopback and tmpfs with OpenSSH, a shared 1 Gbit/s netem queue for delayed profiles and no rate cap on local loopback. Full remote readback was off. The paired speedup is the median of baseline time divided by candidate time within each pair.

| Profile | File | Pairs | Stage 1 median | Parallel median | Speedup (95% paired bootstrap interval) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Local | 256 MiB | 10 | 0.260 s | 0.249 s | 1.07× (1.00–1.20), inconclusive |
| 20 ms RTT | 128 MiB | 5 | 2.056 s | 1.962 s | 1.06× (1.03–1.59), exploratory |
| 50 ms RTT | 32 MiB | 5 | 1.467 s | 1.960 s | 0.75× (0.73–0.77), exploratory |
| 50 ms RTT | 256 MiB | 10 | 7.175 s | 4.682 s | 1.53× (1.50–1.56) |
| 50 ms RTT, repeat | 256 MiB | 10 | 7.177 s | 4.661 s | 1.54× (1.47–1.57) |

Recompute with `python3 tools/transfer-bench/compare.py tools/transfer-bench/results/segments/*-[0-9]*-[0-9]*.csv`. See [the runner instructions](../../README.md#stage-2-downloads) to rerun the comparison.

The repeat gives about 35.7 MiB/s on one connection and 54.9 MiB/s on four. Median client CPU time for the whole process including setup and hashes was 0.965 and 0.954 seconds respectively. There were 55 independent successful logins in each 256 MiB delayed batch, as expected from 11 pairs of one and four connections. After the repeat, the idle timeout for paused downloads was added separately.

The 32 MiB test deliberately lowered the threshold. On this profile the cost of connecting three helpers outweighed their benefit. At 128 MiB the advantage was modest and the link delay was different. These runs do not establish an exact crossover size. The application starts with one connection, a 256 MiB threshold and 8 MiB ranges that grow for large files. Parallel downloads are opt-in. The local interval includes 1.0, so no loopback improvement is claimed.

## Channel and connection sweep

One trial per mode on a 256 MiB file at 50 ms RTT. OpenSSH's accepted client ports confirmed the actual connection counts. The fixture used the same host key for every connection. These are diagnostic samples, too few to rank close results reliably.

| Mode | TCP connections | Range | Seconds |
| --- | ---: | ---: | ---: |
| Tuned Stage 1 | 1 | Sequential | 7.171 |
| Two SFTP readers on one transport | 1 | 32 MiB | 6.371 |
| Two workers | 2 | 32 MiB | 5.527 |
| Four workers | 4 | 32 MiB | 4.589 |
| Eight workers | 8 | 32 MiB | 4.703 |
| Four workers | 4 | 8 MiB | 4.842 |
| Four requested, only two ranges available | 2 | 128 MiB | 5.430 |

Eight workers did not improve on four here. The paired trials use 8 MiB ranges for finer retry and progress granularity. A separate local 64 MiB smoke run with full remote readback and OpenSSH fsync and POSIX rename denied passed with both modes. It took 0.136 seconds on Stage 1 and 0.310 seconds with forced segmentation.

## Scope of verification

The coordinator checks the primary and helper file handles, writes disjoint offsets, records acknowledged ranges and verifies coverage before publishing once. A primary read failure interrupts the job. A failed helper retires and leaves its remaining suffix available to another worker. A saved range map can resume with one connection. The implementation uses up to 16 reads of at most 240 KiB per reader on an unrestricted transfer, about 3.75 MiB of requested payload per reader plus protocol and I/O buffers. The desktop permits up to six readers per file. New helpers respect tighter site restrictions and stop opening at 12 registered transports across the process. User logins have priority. Helpers are scoped to a single job and released after 30 seconds of pause.

These measurements cover one private direct OpenSSH server with a key file. They do not establish gains on physical networks, proxy or jump-host routes, slow storage or busy mixed queues. The tests cover SSH proxy routing separately. Interactive credentials cannot be reused by workers. The primary connection continues when extra logins are unavailable. Keep automatic enablement deferred pending those measurements and p95 browsing latency tests.
