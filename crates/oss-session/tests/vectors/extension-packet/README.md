# extension-packet vectors

Copied unchanged from `conformance/vectors/extension-packet/` of
[subspace-foundation/subspace-extensions](https://github.com/subspace-foundation/subspace-extensions)
at commit `0f00e3f4c425a073cd27de0267097515fefbeb6d` (extension-packet 0.19.2, draft;
that repository is MIT-licensed). `tests/level_files_vectors.rs` runs them and
checks the case count.

- `level-files.json`: the `level_files` operation, the graphics files a client
  wears after arena entries and live swaps (`LEVEL_FILE`), which
  `oss_session::level_files::LevelFiles` implements.
- `staff-levels.json`: the `staff_levels` operation, the players a client tags
  as staff in its player list (`STAFF_LEVELS`), run through a real session by
  `staff_levels_vectors` in `src/lib.rs`'s tests.

The codec's own vectors (`decode.json`, `encode.json` and the rest) run in
oss-core, beside `oss_proto::ext`.
