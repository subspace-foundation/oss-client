# shop vectors (vendored)

`messages.json`, `rewards.json` and `handle.json` are copied unchanged from
`subspace-foundation/subspace-extensions`, `conformance/vectors/shop/`, at commit
`7861cb3` (the shop page at 0.2.1, subspace-extensions#94). `tests/shop.rs` runs
their decode cases through the `example.shop` pack's decoder and their request
cases through its encoder.
