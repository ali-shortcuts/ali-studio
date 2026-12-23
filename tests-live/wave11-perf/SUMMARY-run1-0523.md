# Wave 11 — performance / load regression (lane 13)

Run (UTC): 2026-12-22T05:23:30.239401+00:00
Binary: target/release/unified (existing build, not rebuilt) — sha256 `976269d96c886c04…` (84150024 bytes, mtime 2026-12-22T04:58:16.548625+00:00, crate .rs newer than binary: 15)
Load at start (1/5/15m): [4.23, 2.99, 1.28]

> Shared box (~1.5 CPU quota); load generator + mock on the same machine, other lanes may build in parallel. Absolute numbers are not the product ceiling; wave-10 deltas, A/B rows and the direct-to-mock baseline are the signal. Client changed to asyncio (fresh TCP per request, as wave 10); threaded bridge rows included.
> Rate limiter default burst=120 refill=10/s per-key and per-provider, no knob in `unified serve`: sustained/burst rows measure that cap (fast 429s expected).

| scenario | n | conc | req/s | ok/s | statuses | err% | p50 ms | p95 ms | p99 ms | wave10 req/s | ratio | load1m |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| baseline_direct_mock_chat_c10 | 100 | 10 | 228.2 | 228.2 | {'200': 100} | 0.0 | 34.23 | 76.03 | 82.14 | 139.5 | 1.64 | 4.23 |
| baseline_direct_mock_chat_c50 | 200 | 50 | 194.9 | 194.9 | {'200': 200} | 0.0 | 212.83 | 299.64 | 353.25 | — | — | 4.23 |
| baseline_direct_mock_chat_threaded_c10 | 100 | 10 | 200.2 | 200.2 | {'200': 100} | 0.0 | 20.49 | 83.0 | 87.13 | — | — | 3.97 |
| chat_delay0ms_c1 | 100 | 1 | 65.3 | 65.3 | {'200': 100} | 0.0 | 6.85 | 64.04 | 72.86 | 5.4 | 12.09 | 3.97 |
| chat_delay0ms_c10 | 100 | 10 | 282.2 | 282.2 | {'200': 100} | 0.0 | 13.91 | 154.92 | 160.27 | 8.9 | 31.71 | 3.97 |
| chat_delay0ms_c50 | 100 | 50 | 341.1 | 341.1 | {'200': 100} | 0.0 | 114.37 | 172.28 | 189.98 | 8.1 | 42.11 | 3.97 |
| chat_delay0ms_c100 | 100 | 100 | 232.8 | 232.8 | {'200': 100} | 0.0 | 215.13 | 391.96 | 402.47 | 8.2 | 28.39 | 3.97 |
| chat_delay50ms_c10 | 100 | 10 | 79.9 | 79.9 | {'200': 100} | 0.0 | 101.79 | 152.16 | 180.33 | 8.9 | 8.98 | 3.65 |
| chat_delay50ms_c50 | 100 | 50 | 186.6 | 186.6 | {'200': 100} | 0.0 | 174.61 | 228.73 | 292.52 | 9.9 | 18.85 | 3.65 |
| chat_delay50ms_c100 | 100 | 100 | 230.2 | 230.2 | {'200': 100} | 0.0 | 304.4 | 397.52 | 402.39 | 10.1 | 22.79 | 3.65 |
| chat_delay0ms_c50_repeat2 | 100 | 50 | 153.0 | 153.0 | {'200': 100} | 0.0 | 243.16 | 323.93 | 406.17 | — | — | 3.65 |
| chat_delay0ms_c50_repeat3 | 100 | 50 | 213.8 | 213.8 | {'200': 100} | 0.0 | 132.71 | 393.12 | 397.67 | — | — | 3.65 |
| chat_threaded_client_c50 | 100 | 50 | 141.7 | 141.7 | {'200': 100} | 0.0 | 92.1 | 207.34 | 285.22 | — | — | 3.36 |
| health_echo_c10 | 500 | 10 | 336.4 | 336.4 | {'200': 500} | 0.0 | 9.13 | 75.73 | 100.1 | — | — | 3.36 |
| health_echo_c50 | 500 | 50 | 552.4 | 552.4 | {'200': 500} | 0.0 | 78.05 | 190.49 | 191.61 | — | — | 3.36 |
| health_echo_c100 | 1000 | 100 | 946.4 | 946.4 | {'200': 1000} | 0.0 | 95.23 | 180.47 | 211.04 | — | — | 3.36 |
| models_echo_c50 | 500 | 50 | 677.6 | 677.6 | {'200': 500} | 0.0 | 38.25 | 94.03 | 164.42 | — | — | 3.09 |
| mixed_endpoints_c60 | 180 | 60 | 465.3 | 465.3 | {'200': 180} | 0.0 | 93.31 | 206.99 | 280.31 | — | — | 3.09 |
| sustained_paced20rps_15s_1provider | 300 | 50 | 20.1 | 17.9 | {'200': 268, '429': 32} | 10.67 | 9.58 | 52.73 | 67.7 | 10.5 | 1.91 | 2.55 |
| burst400_c50_5providers | 400 | 50 | 317.2 | 103.9 | {'200': 131, '429': 269} | 67.25 | 115.14 | 300.75 | 314.5 | 8.7 | 36.46 | 2.55 |
| stream_20chunks25ms_c1 | 20 | 1 | 1.3 | 1.3 | {'200': 20} | 0.0 | 734.85 | 981.41 | 994.1 | 0.8 | 1.62 | 2.13 |
| stream_20chunks25ms_c10 | 50 | 10 | 10.4 | 10.4 | {'200': 50} | 0.0 | 917.19 | 1070.23 | 1097.97 | 3.3 | 3.15 | 2.12 |
| stream_20chunks25ms_c50 | 50 | 50 | 34.7 | 34.7 | {'200': 50} | 0.0 | 1199.67 | 1396.53 | 1422.67 | 2.8 | 12.39 | 2.03 |
| stream_chat_mix_c50 | 100 | 50 | 64.4 | 64.4 | {'200': 100} | 0.0 | 231.59 | 969.18 | 1111.82 | — | — | 2.03 |
| embeddings_dim384_batch1_c10 | 100 | 10 | 85.2 | 85.2 | {'200': 100} | 0.0 | 99.15 | 200.59 | 259.75 | 7.4 | 11.51 | 1.87 |
| embeddings_dim384_batch1_c50 | 100 | 50 | 157.2 | 157.2 | {'200': 100} | 0.0 | 289.12 | 373.58 | 414.8 | 7.1 | 22.14 | 1.87 |
| embeddings_dim384_batch16_c10 | 100 | 10 | 49.0 | 49.0 | {'200': 100} | 0.0 | 183.1 | 304.76 | 319.37 | 6.7 | 7.31 | 1.87 |
| chat_large_prompt32k_c10 | 50 | 10 | 25.8 | 25.8 | {'200': 50} | 0.0 | 285.97 | 749.36 | 750.0 | — | — | 2.12 |
| error_unknown_model_c10 | 50 | 10 | 87.7 | 0.0 | {'404': 50} | 100.0 | 97.87 | 175.32 | 178.77 | — | — | 2.12 |
| vk_off_round1_c10 | 100 | 10 | 118.5 | 118.5 | {'200': 100} | 0.0 | 76.63 | 121.22 | 133.2 | 9.4 | 12.61 | 2.12 |
| vk_on_round1_c10 | 100 | 10 | 121.6 | 121.6 | {'200': 100} | 0.0 | 74.06 | 131.36 | 187.18 | 8.9 | 13.66 | 2.12 |
| vk_off_round2_c10 | 100 | 10 | 160.5 | 160.5 | {'200': 100} | 0.0 | 66.32 | 101.91 | 121.22 | 10.4 | 15.43 | 2.12 |
| vk_on_round2_c10 | 100 | 10 | 103.7 | 103.7 | {'200': 100} | 0.0 | 85.51 | 187.51 | 207.24 | 8.4 | 12.35 | 4.11 |
| monitor_devnull_round1_c50 | 100 | 50 | 184.4 | 184.4 | {'200': 100} | 0.0 | 212.92 | 297.38 | 298.11 | 101.6 | 1.81 | 4.11 |
| monitor_realfile_round1_c50 | 100 | 50 | 116.5 | 116.5 | {'200': 100} | 0.0 | 382.9 | 518.87 | 566.1 | 9.4 | 12.39 | 4.11 |
| monitor_devnull_round2_c50 | 100 | 50 | 198.7 | 198.7 | {'200': 100} | 0.0 | 175.08 | 317.69 | 322.59 | 103.8 | 1.91 | 4.11 |
| monitor_realfile_round2_c50 | 100 | 50 | 149.1 | 149.1 | {'200': 100} | 0.0 | 260.1 | 399.91 | 402.27 | 8.6 | 17.34 | 5.54 |
| monitor_growth_health1000_chat100 | 1000 | 100 | 443.3 | 443.3 | {'200': 1000} | 0.0 | 163.91 | 402.56 | 503.0 | — | — | 7.1 |
| fsync_probe_append_fsync | 50 | 1 | None | None | {} | None | 17.86 | 66.62 | 83.34 | — | — | 7.1 |
| fsync_probe_append_nosync | 50 | 1 | None | None | {} | None | 0.0 | 0.01 | 0.02 | — | — | 7.1 |

## Streaming

| scenario | TTFT p50/p95 ms | gap p50/p95 ms | chunks/req | all [DONE] |
|---|---|---|---|---|
| stream_20chunks25ms_c1 | 11.71 / 71.14 | 27.49 / 75.12 | [20] | True |
| stream_20chunks25ms_c10 | 57.75 / 96.11 | 32.94 / 81.9 | [20] | True |
| stream_20chunks25ms_c50 | 234.09 / 412.03 | 39.15 / 91.95 | [20] | True |

## Resources / monitor

- Gateway RSS after scenarios: 11.7–28.7 MB.
- Monitor growth: {"health_events_per_req": 2.0, "health_bytes_per_req": 430.7, "chat_events_per_req": 2.0, "chat_bytes_per_req": 452.4}
- Monitor after growth run: {"lines": 2205, "bytes": 477479, "unparseable": 0, "seq_contiguous": true, "seq_last": 2205}

## Regression flags (auto, vs wave 10)

- none

Full per-scenario detail in `results.json`; method in `README.md`; interpretation in `docs/perf-wave11.md`.
