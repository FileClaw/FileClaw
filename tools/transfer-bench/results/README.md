# Stage 1 measurement record

The baseline executable was built and run before changing any transfer code. It used the original library at `204dc175f9360818d353e8a72ad203c059d2c72f` with a new benchmark example. Each paired run used that saved executable (`stock`) and a release build with the new defaults (`default`). Both executables hashed each upload and download independently outside the timer. The optional second SFTP read for verification was disabled for timing. No failed samples were removed.

| Input | Value |
| --- | --- |
| Host | Ryzen 7 9800X3D, Linux 7.3.9-2-cachyos, tmpfs, four Tokio workers |
| Toolchain | rustc 1.100.1, OpenSSH 10.6p2, russh 0.66.1, russh-sftp 4.0.0 |
| Cargo.lock SHA-256 | `fcd3e0b8805ca1d3f638703df0ccd56ec0dc19e64a1488b1653570c5a220ece9` |
| Saved baseline SHA-256 | `466ac7447f1ee5b8283b1b37d2756dbbd503995a26b00b05fe02162729d88ece` |
| Timed candidate SHA-256 | `9de2de48afc62f22f207e033cb62e5e1653c0a265ffdeab66c1e27153824419e` |

## Decisions

- A single-channel session with 16 pending reads can request nearly 4 MiB. The old 2 MiB receive window was replenished below half its size. An 8 MiB receive window leaves about one pipeline of credit at replenishment. The 16 MiB trial offered no consistent advantage over 8 MiB. The window is per SSH channel, including browsing, and does not change the peer's receive window.
- At 1 Gbit/s the bandwidth-delay product is 2.5 MB at 20 ms and 6.25 MB at 50 ms. Sixteen 32 KiB writes carry at most 512 KiB. Increasing to 64 allows up to 2 MiB, still below the 50 ms product. More outstanding writes improve utilization, but they cannot remove server credit limits or checkpoint flushes.
- A fixed depth of 64 slowed 1 MiB loopback uploads from about 3 to 6 ms. Testing the SSH window and write depth separately isolated this effect to the deeper write queue. Use 16 writes when opening the transfer channel takes under 4 ms and 64 otherwise. The cutoff estimates how long 512 KiB covers at 1 Gbit/s. This one-time sample includes server scheduling delay and is only a latency estimate. It does not adapt to later link changes.
- Keep 16 reads, 32 KiB write framing and the 64 KiB copy buffer. Larger write frames helped some uploads, but the deeper pipeline gave comparable gains without requiring larger packets from servers. Buffers up to 1 MiB and read depths up to 64 did not consistently improve the chosen configuration.
- With ten simultaneous ordinary file jobs, nominal pending write payload is bounded by 20 MiB for all uploads or pending read payload by about 40 MiB for all downloads, plus 640 KiB of copy buffers. These are payload estimates. SSH queues, packet copies, extra handles, runtime and kernel memory are additional costs.

## Paired results

Run `python3 tools/transfer-bench/compare.py tools/transfer-bench/results/final-*.csv` to recompute the table. File names encode target RTT in ms and file size in MiB. Each row uses ten randomized pairs after warm-up. Times are medians, speedups are medians of paired ratios and intervals are paired bootstrap estimates. Delayed runs used a shared 1 Gbit/s netem queue. Loopback was unshaped.

| RTT | MiB | Direction | Stock seconds | Tuned seconds | Speedup (95% interval) |
| --- | ---: | --- | ---: | ---: | --- |
| Local | 1 | Upload | 0.00310 | 0.00294 | 1.02× (0.80–1.17) |
| Local | 1 | Download | 0.04392 | 0.00341 | 13.12× (11.61–13.99) |
| Local | 128 | Upload | 0.1810 | 0.1832 | 0.99× (0.98–1.01) |
| Local | 128 | Download | 0.1391 | 0.1333 | 1.05× (1.01–1.43) |
| 20 ms | 32 | Upload | 2.490 | 0.984 | 2.53× (2.50–2.57) |
| 20 ms | 32 | Download | 1.807 | 1.155 | 1.57× (1.42–1.60) |
| 50 ms | 16 | Upload | 3.318 | 1.434 | 2.32× (2.26–2.35) |
| 50 ms | 16 | Download | 1.987 | 0.908 | 2.19× (2.16–2.19) |

The localhost 1 MiB download result reflects a roughly 40 ms delay that frequently occurred with the original settings. This short transfer follows an upload on the same connection. Do not extrapolate its ratio to sustained throughput. Local uploads showed no statistically clear change. One tuned 20 ms download took 2.99 seconds, slower than its 1.81 second control. The original, unfiltered sample is in the CSV.

The delayed runs averaged 20.03 and 50.04 ms in the ping check. They remained well below the configured line rate. Both protocol waits and mandatory per-file operations contribute to elapsed time. These short runs establish a reference for the next implementation stage. Sustained transfers on physical hosts, other server implementations, concurrent desktop traffic, link saturation and p95 browsing latency still need separate validation.

## Diagnostic checks

- Two simultaneous full 16 MiB reads over two SFTP channels on one SSH connection completed in 0.649 seconds combined at 20 ms. Both copies matched the source. This checks channel concurrency only. The diagnostic has a different journal policy from the paired workload.
- With OpenSSH fsync and POSIX rename disabled and optional download verification enabled, both modes passed an 8 MiB upload and download twice.
- A separate 16 MiB diagnostic at 20 ms reported a 262,144-byte server packet limit and 261,120-byte read/write limits. The client copied at most 65,536 bytes per iteration. Upload write waits fell from 1.111 s to 0.235 s while flush waits rose from 0.174 s to 0.266 s. Download reads took 0.902 s and 0.765 s respectively. Peak client RSS rose from 8,192 to 9,608 KiB. These are individual observations from an instrumented build using original and tuned settings.
- A final 1 GiB loopback integrity check with the normal release build took 1.447 s stock and 1.468 s tuned for upload, 1.243 s stock and 1.131 s tuned for download. Both files passed independent SHA-256 checks. This single run is excluded from the statistical summary.
