# bots vectors (vendored)

`messages.json` is copied unchanged from `subspace-foundation/subspace-extensions`,
`conformance/vectors/bots/`, at commit `21d9cd8` (the bots page at 0.5.0: filling teams,
subspace-extensions#457). `tests/bots_pack.rs` runs its `LIST` decode cases through the
`foundation.bots` pack's window. All of it is synthetic test data made for the spec.
