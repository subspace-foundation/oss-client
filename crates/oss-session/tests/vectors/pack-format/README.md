# Pack-format conformance vectors (vendored)

Copied unchanged from the Open SubSpace extension spec repository,
`subspace-foundation/subspace-extensions`, at commit `c9b20b9` (pack-format 0.6.0; the pack-format
page was added in `e9bc219`):

- `manifest.json`, `archive.json`, `content-hash.json` from
  `conformance/vectors/pack-format/`
- `fixtures/*.zip` from `conformance/fixtures/pack-format/`

`manifest.json`, `archive.json` and the `ogg-api-*.zip` fixtures (the
pack-format page at 0.3.0: `cosmetic`, `ogg` and `needs_api_2`) are from spec
commit `0af2ccb` (subspace-extensions#81).

`layouts.json` (the pack-format page at 0.4.0: `[[layout]]` and the
`load_layouts` operation) is from spec commit `0d92bfb`
(subspace-extensions#146); the other files are unchanged at that commit.

`look.json` and `look-values.json` (the pack-format page at 0.5.0: `[[variant]]`,
`[[setting]]` and the `load_look` and `read_look_value` operations) are from spec
commit `ddf34c2` (subspace-extensions#173).
`look.json` was refreshed from spec commit `f93ebb9` (the pack-format page at
0.9.0: an `int` setting's `min` and `max` lie in the 32-bit range;
subspace-extensions#250).

`stock-sheets.json` (the `stock_sheets` operation: pack-format "Stock sheets",
0.11.0 and the HUD sheets of 0.13.0) is from spec commit `31a9d2d`.
`manifest.json` and `archive.json` were refreshed from the same commit
(pack-format 0.13.0: the `hud_style` field, and a bad `[stock_sheets]`
leaves the manifest valid).

`signature.json` (the `verify_pack_signature` operation: pack-format
"Signatures", 0.15.0) is from spec commit `ea12f61`; its archives are the
`explicit-entry.zip` and `asset-only.zip` fixtures, unchanged.

`hud.json` (the `load_hud` operation: pack-format "HUD slots and panels",
0.13.0) is from spec commit `31a9d2d`, unchanged at main; `tests/pack_hud.rs`
runs it.

`archive_file` names in `archive.json` and `signature.json` (`pack-format/<name>.zip`) resolve to
`fixtures/<name>.zip` here. All of it is synthetic test data made for the spec.
Refresh by copying the same files again; `tests/pack_vectors.rs` runs every case.

`personal-packs.json` (the `personal_packs` operation: pack-format "Personal
packs", 0.13.0) is from spec commit `31a9d2d`, unchanged at `2cdd6ee`.
