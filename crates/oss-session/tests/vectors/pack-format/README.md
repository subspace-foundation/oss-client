# Pack-format conformance vectors (vendored)

Copied unchanged from the Open SubSpace extension spec repository,
`subspace-foundation/subspace-extensions`, at commit `5ce6b0f` (the pack-format
page was added in `e9bc219`):

- `manifest.json`, `archive.json`, `content-hash.json` from
  `conformance/vectors/pack-format/`
- `fixtures/*.zip` from `conformance/fixtures/pack-format/`

`archive_file` names in `archive.json` (`pack-format/<name>.zip`) resolve to
`fixtures/<name>.zip` here. All of it is synthetic test data made for the spec.
Refresh by copying the same files again; `tests/pack_vectors.rs` runs every case.
