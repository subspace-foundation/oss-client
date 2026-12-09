# shop vectors (vendored)

`messages.json` and `handle.json` are copied unchanged from
`subspace-foundation/subspace-extensions`, `conformance/vectors/shop/`, at commit
`669df74` (the shop page at 0.1.1, subspace-extensions#61). `tests/shop.rs` runs
their decode cases through the `example.shop` pack's decoder and their request
cases through its encoder.
