# ship-visual vectors

Copied unchanged from `conformance/vectors/ship-visual/` of
[subspace-foundation/subspace-extensions](https://github.com/subspace-foundation/subspace-extensions)
at commit `9f4c65672d5a7b584fa4cfeaa2cc76cd9455ffa5` (ship-visual 0.1.0, draft;
that repository is MIT-licensed). `tests/ship_visual_vectors.rs` runs them and
checks the case counts.

- `resolve.json`: the client rules, which `oss_session::visual::ShipVisuals`
  implements.
- `sheets.json`: the `load_sheets` operation, `oss_session::pack::load_sheets`.
- `choose.json`: the `choose_sprite` operation, `oss_session::pack::draws_sheet`.

`sheets.json` and `choose.json` are copied again with each ship-visual version
the client implements; they are now at ship-visual 0.3.0 (skins).

`fanout.json` is the server's operation and runs in oss-server.
