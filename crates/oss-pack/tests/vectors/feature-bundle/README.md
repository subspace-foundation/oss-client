# Feature-bundle conformance vectors (vendored)

Copied unchanged from the Open SubSpace extension spec repository,
`subspace-foundation/subspace-extensions`, at commit `a8bc54f` (the
feature-bundle page at 0.3.0, with pack-only bundles):

- `manifest.json`, `archive.json`, `resolve.json`, `migrate.json` and
  `signature.json` from `conformance/vectors/feature-bundle/`
- `fixtures/*.feature.zip` from `conformance/fixtures/feature-bundle/`

`archive_file` names in the vectors (`feature-bundle/<name>.feature.zip`)
resolve to `fixtures/<name>.feature.zip` here. All of it is synthetic test
data made for the spec, and every key in `signature.json` is an invented test
key. Refresh by copying the same files again; `tests/feature_vectors.rs` runs
every case.
