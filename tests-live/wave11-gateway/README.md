# Wave-11 gateway live proof

Real-process proof for the wave-11 gateway parity + bug-hunt lane.
See the header of `run.py` for the exact checks: case-sensitive
virtual keys, OpenAI↔Anthropic field/structured-output translation
with cache-correct usage, fragmented streaming tool name + late id,
quota-race admission (2 of 6 concurrent), and HTTP framing
hardening (conflicting Content-Length / Transfer-Encoding → 400).

```sh
python3 run.py            # builds gateway-serve, then runs
python3 run.py --skip-build
```

Local only; the mock upstream is an in-process Python HTTP server.
