# Wave-10 gateway live harness (lane 1)

Real-process proof for:

1. **Outbound HTTP/2** — gateway → HTTPS mock provider offering ALPN
   `h2`: buffered chat and incremental streaming chat run over
   HTTP/2 (`x-upstream-protocol: h2` from the gateway; the mock logs
   the server-side negotiated protocol per connection).
2. **Fallback** — HTTP/1.1-only provider, and a provider that
   negotiates `h2` then speaks garbage (one safe pre-request retry
   offering only HTTP/1.1), both served cleanly over HTTP/1.1.
3. **Group-commit burst** — 60 concurrent chats on one virtual
   key: all succeed without per-request settle/ledger fsync
   serialising them, and all settles + ledger records reach disk
   via the background group-commit flush.
4. **Cross-process virtual-key revoke** — two `gateway-serve`
   processes share one `keys.json`; a key created on A works on B,
   revoking on A makes B reject with `key_revoked` (latency
   measured; documented bound 1 s, mechanism normally next-request).

## Run

```sh
CARGO_BUILD_JOBS=2 python3 tests-live/wave10-gateway/run.py
# (target dir defaults to the workspace target/; /tmp is tmpfs)
# or, with binaries already built in $CARGO_TARGET_DIR/debug:
python3 tests-live/wave10-gateway/run.py --skip-build
```

The mock provider (`mock-provider/`, a detached cargo package
depending on `unified-gateway` by path) generates a local CA + leaf
per run; the gateway trusts it via `tls.ca_cert_path` in the
generated config — verification is never disabled. Modes:
`MOCK_MODE=h2|http11|broken-h2`.

Honest limits: the mock is our own `serve_tls_connection` transport,
not a third-party provider; no real provider account was used.
