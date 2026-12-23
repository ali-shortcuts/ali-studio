# fixture-shop (wave-10 agent e2e fixture)

Tiny Rust checkout library used only by the wave-10 agent proof.
The harness copies this directory to `../work/fixture/`; the agent
under test reads, searches, edits and test-runs the copy.

## Spec

`checkout_total(subtotal_cents, discount_percent)` returns the total
in integer cents:

1. apply the percentage discount to the subtotal;
2. add `TAX_PERCENT` (9%) tax on the **discounted** amount;
3. truncating integer division.

## Tests

```sh
rustc --edition 2021 --test src/lib.rs -o ../work/fixture-test-bin && ../work/fixture-test-bin
```

The pristine fixture is intentionally buggy (two defects in
`checkout_total`); its tests fail until both are fixed.
