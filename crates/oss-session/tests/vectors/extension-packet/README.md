# extension-packet vectors

Copied unchanged from `conformance/vectors/extension-packet/` of
[subspace-foundation/subspace-extensions](https://github.com/subspace-foundation/subspace-extensions)
at commit `66c014bfde262ecdf88cf499581a5a8d9686602a` (extension-packet 0.19.0, draft;
that repository is MIT-licensed). `tests/level_files_vectors.rs` runs them and
checks the case count.

- `level-files.json`: the `level_files` operation, the graphics files a client
  wears after arena entries and live swaps (`LEVEL_FILE`), which
  `oss_session::level_files::LevelFiles` implements.

The codec's own vectors (`decode.json`, `encode.json` and the rest) run in
oss-core, beside `oss_proto::ext`.
