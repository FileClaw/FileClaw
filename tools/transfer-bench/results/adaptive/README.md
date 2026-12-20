# Stage 4 adaptive concurrency

Both directions default to Off. On the simulated 50 ms link, try Fixed with four connections for large files. Automatic is experimental. It spends part of the transfer measuring one connection and establishing each helper in turn. Fixed opens its helpers concurrently. Parallel uploads also pay for a compatibility probe and full readback before publication.

## Method

The [Stage 1 environment](../README.md) and lockfile are unchanged. The saved release binaries and this working tree share base revision `204dc175f9360818d353e8a72ad203c059d2c72f` with uncommitted changes. See [build fingerprints and measured RTTs](builds.txt) and the [benchmark commands](../../README.md#stage-4-adaptive-concurrency). Each invocation uses a fresh loopback network namespace, tmpfs, seeded input and a dedicated OpenSSH server. Delayed runs share one 1 Gbit/s netem queue at MTU 1500. These are exploratory tests on a development machine.

The timer starts with the browser connected and transfer channel open. It includes helper setup, upload probes, range journal checkpoints, parallel upload readback and publication. The optional second SFTP download verification pass is off. Each example checks the size and SHA-256 independently outside the timer. The CSV records browser setup separately. Each randomized block uses a fresh session per mode. Pair 0 is warm-up in repeated comparisons. Files with only pair 0 are single observations. Confidence intervals resample paired ratios 10,000 times and are particularly imprecise with three pairs.

## Controller selection

- The `s4-screen` files compare a five-second interval with a 300 ms minimum at 256 MiB and 50 ms RTT. Downloads took 8.566 and 6.492 seconds, uploads 16.306 and 14.707 seconds respectively. The long interval left too little time for a second experiment.
- The `s4-wan` files compare the initial 300 ms controller with the saved Stage 1 and Stages 2–3 binaries. In three measured blocks the median seconds for one, two, four, eight and Automatic were 7.165, 6.118, 4.594, 4.235 and 7.207 for downloads and 14.888, 14.656, 10.719, 16.288 and 13.947 for uploads. Eight is diagnostic only. The desktop allows six and Automatic was capped at four.
- The revised controller discards the first completion after a join and averages the last two available rate samples before trying another helper. Its primary download pipeline allows 32 pending reads during segmented transfers. Each helper keeps 16. This adds at most 3.75 MiB of pending read payload per adaptive download.
- Decisions happen at range boundaries. Each new worker must sustain at least 10% more total payload throughput than the preceding pool over two samples before another addition. Two misses trigger retirement. A refusal or retirement imposes a 15-second backoff. Setup and verification do not contribute rate samples. Remaining upload work includes expected readback when estimating whether another login is worthwhile. The initial setup estimate is 650 ms, replaced by observed join time.
- New Automatic jobs use the sequential path when transfer channel setup took under 12 ms, another transfer is active on that site or the direction is limited to 8 MiB/s or less. Channel setup is a latency proxy, sampled once per session. A route change requires a new session to refresh that signal. A saved segmented download still checks its recorded ranges.

## Revised controller, 256 MiB at 50 ms RTT

The `s4-final` comparisons use `--pairs 3 --mib 256 --rtt 50 --rate 1gbit stage1 fixed4-8 auto4-8` for each direction. All three builds use their production transfer paths. Fixed and Automatic use 8 MiB ranges and a four-connection cap. The saved fixed binaries are the [Stage 2 download](../segments/README.md) and [Stage 3 upload](../uploads/README.md) implementations. A later fix to exclude previously copied bytes from the first resumed upload sample does not affect these fresh transfers.

| Direction | Stage 1 median | Fixed 4 median | Automatic median | Paired speedup vs Stage 1 (95%) | Paired speedup vs Fixed 4 (95%) | Share of Fixed 4 median goodput |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [Download](s4-final-downloads.csv) | 7.169 s | 4.795 s | 7.081 s | 1.012× (1.010–1.022) | 0.677× (0.630–0.686) | 67.7% |
| [Upload](s4-final-uploads.csv) | 14.894 s | 11.669 s | 13.431 s | 1.114× (0.948–1.123) | 0.794× (0.745–1.020) | 86.9% |

The final column divides median times. The preceding columns use the median of within-block ratios. Fixed 4 was the fastest allowed choice in the wider sweep. Neither direction reached the 90% target. The upload interval spans 1.0, with substantial variability even in Fixed. The earlier ten-pair Stage 3 measurement had a Fixed median of 10.593 s.

All six measured Automatic files used three SSH logins. The median last change occurred at 3.390 s for downloads and 5.870 s for uploads, with 15.887 and 30.289 ready worker-seconds respectively. The [download trace](s4-final-downloads.events.csv) shows over 100 MiB already transferred before the third connection joined. The [upload trace](s4-final-uploads.events.csv) shows a retirement just before readback in block 1. That upload took 15.673 s, including 7.576 s from the start of verification to finalization with two workers. No acknowledged payload was discarded.

## Changing conditions

The `s4-change` files use the current binaries with `--pairs 0 --timeline --mib 256 --rtt 20 --rate 1gbit default 2-8 4-8 8-8 auto4-8`. At one second the link changed to 65 ms RTT, 200 Mbit/s and 0.1% random loss. A 1 MiB job started on the same session at two seconds. At 2.0, 2.7 and 3.4 seconds the live Automatic cap changed to 2, 1 and 4. The original link returned at four seconds. Random loss locations vary. These are single runs outside the desktop scheduler.

| Mode | Download s | Small download s | Ready worker-s | Upload s | Small upload s | Ready worker-s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Off | 6.151 | 1.466 | 6.151 | 8.475 | 0.702 | 8.475 |
| Fixed 2 | 6.375 | 1.215 | 12.286 | 15.944 | 1.302 | 31.182 |
| Fixed 4 | 5.712 | 2.348 | 21.464 | 10.863 | 2.552 | 41.402 |
| Fixed 8 | 6.222 | 2.699 | 46.548 | 13.018 | 2.878 | 99.364 |
| Automatic | 6.582 | 1.170 | 10.363 | 12.151 | 0.865 | 20.748 |

The [download](s4-change-downloads.events.csv) added one helper at 0.965 s, released it at 4.745 s for lack of sustained gain and made no further attempts. The [upload](s4-change-uploads.events.csv) added one helper at 3.473 s. Small transfers first reported progress at 0.598 s and 0.336 s respectively after dispatch. Connection changes are evaluated at range boundaries, so a transient cap may expire before the next decision. Discarded acknowledged payload was zero across these runs. Ready worker-seconds exclude in-flight setup. See the event files for client CPU, count changes and time to first progress. Historical fixed binaries lack ready-worker timestamps. Empty fields denote unavailable measurements.

## Local and small controls

Use the final three modes with `--pairs 5 --mib 256` for `s4-local` and `--pairs 1 --mib 32 --rtt 50 --rate 1gbit` for `s4-short`. Fixed forces segmentation even for the short diagnostic, while Automatic uses the desktop minimum of 256 MiB.

| Profile | Stage 1 s | Fixed 4 s | Automatic s | Automatic vs Stage 1 |
| --- | ---: | ---: | ---: | ---: |
| [Local download](s4-local-downloads.csv) | 0.239 | 0.219 | 0.235 | 1.001× (0.978–1.067) |
| [Local upload](s4-local-uploads.csv) | 0.346 | 0.463 | 0.347 | 0.993× (0.981–1.029) |
| [Short download](s4-short-downloads.csv) | 1.468 | 1.952 | 1.466 | 1.001×, one pair |
| [Short upload](s4-short-uploads.csv) | 2.332 | 5.271 | 2.376 | 0.982×, one pair |

Automatic used only one login on these controls. All observed median times were within 5% of Stage 1, but a single short pair is insufficient for a release decision.

## Sustained transfers at 50 ms RTT

Use `--pairs 0 --mib 1024 --rtt 50 --rate 1gbit stage1 fixed4-8 auto4-8`. These are single runs. They show the effect of spreading startup over more data, without establishing an expected median or the fastest possible count for this size.

| Direction | Stage 1 s | Fixed 4 s | Automatic s | vs Stage 1 | Share of Fixed 4 goodput | Time to four | Ready worker-s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [Download](s4-large-downloads.csv) | 26.790 | 14.085 | 16.266 | 1.65× | 86.6% | 5.030 s | 54.523 |
| [Upload](s4-large-uploads.csv) | 57.628 | 30.181 | 34.252 | 1.68× | 88.1% | 8.807 s | 118.603 |

Both Automatic jobs added three helpers and retained them through payload and any readback. No discarded payload or extra logins were observed. Approximate client CPU seconds for Stage 1, Fixed 4 and Automatic were 3.45, 3.45 and 3.55 on download and 3.68, 5.66 and 5.65 on upload. CPU includes hashing outside the elapsed transfer timer.

## Earlier baseline and release decision

The [original executable](s4-original.csv) took 45.501 s to upload and 24.556 s to download 256 MiB at 50 ms RTT. Reproduce with `python3 tools/transfer-bench/run.py --pairs 0 --mib 256 --rtt 50 --rate 1gbit stock`. This historical harness runs an upload followed by a download over one session. Treat this single observation as context. The saved optimized Stage 1 single-direction examples are the paired reference.

Keep both modes opt-in. Prefer Fixed 4 on the measured stable high-latency workload and Off on fast local networks or for small files. Further work should focus on early connection setup and the cost of dropping an upload helper before mandatory verification. Repeat the comparisons on dedicated hardware with ten or more pairs, saturated physical links, additional servers and real proxy routes. Test p95 browsing latency and full mixed desktop queues before reconsidering defaults.
