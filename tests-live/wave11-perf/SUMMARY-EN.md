# Wave 11 — performance / load regression (lane 13)

Run (UTC): 2026-12-22T05:27:07.814767+00:00
Binary: target/release/unified (existing build, not rebuilt) — sha256 `976269d96c886c04…` (84150024 bytes, mtime 2026-12-22T04:58:16.548625+00:00, crate .rs newer than binary: 50)
Load at start (1/5/15m): [16.37, 8.5, 3.71]

> Shared box (~1.5 CPU quota); load generator + mock on the same machine, other lanes may build in parallel. Absolute numbers are not the product ceiling; wave-10 deltas, A/B rows and the direct-to-mock baseline are the signal. Client changed to asyncio (fresh TCP per request, as wave 10); threaded bridge rows included.
> Rate limiter default burst=120 refill=10/s per-key and per-provider, no knob in `unified serve`: sustained/burst rows measure that cap (fast 429s expected).

| scenario | n | conc | req/s | ok/s | statuses | err% | p50 ms | p95 ms | p99 ms | wave10 req/s | ratio | load1m |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| baseline_direct_mock_chat_c10 | 100 | 10 | 188.8 | 188.8 | {'200': 100} | 0.0 | 28.93 | 83.33 | 85.08 | 139.5 | 1.35 | 16.37 |
| baseline_direct_mock_chat_c50 | 200 | 50 | 204.6 | 204.6 | {'200': 200} | 0.0 | 191.97 | 297.37 | 309.49 | — | — | 16.37 |
| baseline_direct_mock_chat_threaded_c10 | 100 | 10 | 149.0 | 149.0 | {'200': 100} | 0.0 | 32.62 | 107.03 | 164.86 | — | — | 16.37 |
| chat_delay0ms_c1 | 100 | 1 | 31.9 | 31.9 | {'200': 100} | 0.0 | 11.82 | 92.23 | 118.77 | 5.4 | 5.91 | 16.58 |
| chat_delay0ms_c10 | 100 | 10 | 153.5 | 153.5 | {'200': 100} | 0.0 | 53.93 | 96.71 | 108.15 | 8.9 | 17.25 | 16.58 |
| chat_delay0ms_c50 | 100 | 50 | 181.8 | 181.8 | {'200': 100} | 0.0 | 201.91 | 322.67 | 328.44 | 8.1 | 22.44 | 16.58 |
| chat_delay0ms_c100 | 100 | 100 | 158.9 | 158.9 | {'200': 100} | 0.0 | 313.99 | 507.45 | 524.47 | 8.2 | 19.38 | 16.58 |
| chat_delay50ms_c10 | 100 | 10 | 79.2 | 79.2 | {'200': 100} | 0.0 | 101.24 | 183.57 | 193.59 | 8.9 | 8.9 | 16.13 |
| chat_delay50ms_c50 | 100 | 50 | 134.8 | 134.8 | {'200': 100} | 0.0 | 294.23 | 380.13 | 402.79 | 9.9 | 13.62 | 16.13 |
| chat_delay50ms_c100 | 100 | 100 | 132.8 | 132.8 | {'200': 100} | 0.0 | 391.21 | 676.32 | 676.74 | 10.1 | 13.15 | 16.13 |
| chat_delay0ms_c50_repeat2 | 100 | 50 | 219.2 | 219.2 | {'200': 100} | 0.0 | 191.57 | 306.22 | 323.57 | — | — | 16.13 |
| chat_delay0ms_c50_repeat3 | 100 | 50 | 107.5 | 107.5 | {'200': 100} | 0.0 | 316.13 | 505.82 | 577.73 | — | — | 15.8 |
| chat_threaded_client_c50 | 100 | 50 | 139.2 | 139.2 | {'200': 100} | 0.0 | 98.4 | 194.11 | 215.39 | — | — | 15.8 |
| health_echo_c10 | 500 | 10 | 241.3 | 241.3 | {'200': 500} | 0.0 | 13.79 | 91.09 | 104.2 | — | — | 15.8 |
| health_echo_c50 | 500 | 50 | 153.1 | 153.1 | {'200': 500} | 0.0 | 234.88 | 409.86 | 418.59 | — | — | 16.46 |
| health_echo_c100 | 1000 | 100 | 424.9 | 424.9 | {'200': 1000} | 0.0 | 190.05 | 400.83 | 469.06 | — | — | 16.82 |
| models_echo_c50 | 500 | 50 | 318.6 | 318.6 | {'200': 500} | 0.0 | 110.11 | 255.68 | 279.33 | — | — | 16.82 |
| mixed_endpoints_c60 | 180 | 60 | 211.5 | 211.5 | {'200': 180} | 0.0 | 200.81 | 491.41 | 593.46 | — | — | 16.82 |
| sustained_paced20rps_15s_1provider | 300 | 50 | 20.0 | 18.0 | {'200': 269, '429': 31} | 10.33 | 15.0 | 86.42 | 100.71 | 10.5 | 1.9 | 17.08 |
| burst400_c50_5providers | 400 | 50 | 217.3 | 72.8 | {'200': 134, '429': 266} | 66.5 | 260.21 | 401.38 | 477.65 | 8.7 | 24.98 | 18.19 |
| stream_20chunks25ms_c1 | 20 | 1 | 1.2 | 1.2 | {'200': 20} | 0.0 | 799.73 | 983.23 | 1082.56 | 0.8 | 1.5 | 16.12 |
| stream_20chunks25ms_c10 | 50 | 10 | 13.0 | 13.0 | {'200': 50} | 0.0 | 736.69 | 955.14 | 960.62 | 3.3 | 3.94 | 15.23 |
| stream_20chunks25ms_c50 | 50 | 50 | 37.4 | 37.4 | {'200': 50} | 0.0 | 1099.65 | 1222.93 | 1299.05 | 2.8 | 13.36 | 15.69 |
| stream_chat_mix_c50 | 100 | 50 | 61.5 | 61.5 | {'200': 100} | 0.0 | 304.6 | 1247.45 | 1288.15 | — | — | 15.69 |
| embeddings_dim384_batch1_c10 | 100 | 10 | 74.4 | 74.4 | {'200': 100} | 0.0 | 112.66 | 194.47 | 206.3 | 7.4 | 10.05 | 15.69 |
| embeddings_dim384_batch1_c50 | 100 | 50 | 106.8 | 106.8 | {'200': 100} | 0.0 | 379.25 | 519.6 | 599.12 | 7.1 | 15.04 | 14.59 |
| embeddings_dim384_batch16_c10 | 100 | 10 | 31.5 | 31.5 | {'200': 100} | 0.0 | 284.39 | 485.33 | 494.7 | 6.7 | 4.7 | 14.59 |
| chat_large_prompt32k_c10 | 50 | 10 | 15.3 | 15.3 | {'200': 50} | 0.0 | 626.74 | 913.84 | 914.33 | — | — | 15.11 |
| chat_large_prompt32k_guardrails_off_c10 | 50 | 10 | 113.7 | 113.7 | {'200': 50} | 0.0 | 30.3 | 171.71 | 191.26 | — | — | 15.11 |
| chat_prompt_size_sweep_c1 | 40 | 1 | None | None | {} | None | None | None | None | — | — | 13.23 |
| error_unknown_model_c10 | 50 | 10 | 75.2 | 0.0 | {'404': 50} | 100.0 | 99.03 | 170.82 | 177.09 | — | — | 13.23 |
| vk_off_round1_c10 | 100 | 10 | 151.8 | 151.8 | {'200': 100} | 0.0 | 70.94 | 105.47 | 120.79 | 9.4 | 16.15 | 12.33 |
| vk_on_round1_c10 | 100 | 10 | 107.2 | 107.2 | {'200': 100} | 0.0 | 88.06 | 176.35 | 276.73 | 8.9 | 12.04 | 12.33 |
| vk_off_round2_c10 | 100 | 10 | 162.4 | 162.4 | {'200': 100} | 0.0 | 40.52 | 107.27 | 123.28 | 10.4 | 15.62 | 12.33 |
| vk_on_round2_c10 | 100 | 10 | 105.9 | 105.9 | {'200': 100} | 0.0 | 82.39 | 192.16 | 203.69 | 8.4 | 12.61 | 12.33 |
| monitor_devnull_round1_c50 | 100 | 50 | 146.3 | 146.3 | {'200': 100} | 0.0 | 204.61 | 300.43 | 359.62 | 101.6 | 1.44 | 12.22 |
| monitor_realfile_round1_c50 | 100 | 50 | 93.1 | 93.1 | {'200': 100} | 0.0 | 332.55 | 409.22 | 427.37 | 9.4 | 9.9 | 12.22 |
| monitor_devnull_round2_c50 | 100 | 50 | 135.6 | 135.6 | {'200': 100} | 0.0 | 282.66 | 390.66 | 464.75 | 103.8 | 1.31 | 12.22 |
| monitor_realfile_round2_c50 | 100 | 50 | 155.0 | 155.0 | {'200': 100} | 0.0 | 238.69 | 428.7 | 430.43 | 8.6 | 18.02 | 12.22 |
| monitor_growth_health1000_chat100 | 1000 | 100 | 428.6 | 428.6 | {'200': 1000} | 0.0 | 179.68 | 376.48 | 394.83 | — | — | 11.64 |
| fsync_probe_append_fsync | 50 | 1 | None | None | {} | None | 18.95 | 70.2 | 75.36 | — | — | 11.11 |
| fsync_probe_append_nosync | 50 | 1 | None | None | {} | None | 0.01 | 0.02 | 0.03 | — | — | 11.11 |

## Streaming

| scenario | TTFT p50/p95 ms | gap p50/p95 ms | chunks/req | all [DONE] |
|---|---|---|---|---|
| stream_20chunks25ms_c1 | 10.96 / 77.05 | 29.68 / 76.24 | [20] | True |
| stream_20chunks25ms_c10 | 19.55 / 100.52 | 28.77 / 76.03 | [20] | True |
| stream_20chunks25ms_c50 | 106.76 / 234.49 | 59.77 / 91.02 | [20] | True |

## Resources / monitor

- Gateway RSS after scenarios: 11.7–26.3 MB.
- Monitor growth: {"health_events_per_req": 2.0, "health_bytes_per_req": 430.7, "chat_events_per_req": 2.0, "chat_bytes_per_req": 452.7}
- Monitor after growth run: {"lines": 2205, "bytes": 477514, "unparseable": 0, "seq_contiguous": true, "seq_last": 2205}

## Regression flags (auto, vs wave 10)

- none

Full per-scenario detail in `results.json`; method in `README.md`; interpretation in `docs/perf-wave11.md`.
