# Feature-bundle conformance vectors (vendored)

Copied unchanged from the Open SubSpace extension spec repository,
`subspace-foundation/subspace-extensions`, at commit `ca3decc` (the
feature-bundle page at 0.5.0, with `[pack_settings]` pack choices):

- `manifest.json`, `archive.json`, `resolve.json`, `migrate.json`,
  `signature.json`, `owner.json` and `pack-settings.json` from
  `conformance/vectors/feature-bundle/`
- `fixtures/*.feature.zip` from `conformance/fixtures/feature-bundle/`

The files written before 0.5.0 have no `pack_settings` or pack `layouts` in
their results; as the page says, `tests/feature_vectors.rs` compares a
missing `pack_settings` as `{}` and a missing `layouts` as `[]`.

`owner.json`, `fixtures/owner-staged.feature.zip` and
`fixtures/owner-staged-range.feature.zip` were copied again at commit
`8f32e17` (the feature-bundle page at 0.6.0): a `staged_regions` setting may
be an owner setting, with `min` and `max` on its stage count.

`pack-settings.json` and the `pc-map-*` fixtures again, from subspace-extensions
`a997ed7` (the feature-bundle page at 0.7.1): `point` and `path` pack choices,
pack choice keys and their count, and `[owner]` entries naming them.

`manifest.json` again, from subspace-extensions `c9b20b9` (the feature-bundle
page at 0.10.0): an id may not start with `.`, which rules out `.` and `..`
(`invalid_id`); `a.b` and `x.` stay valid.

`look.json` and the `fixtures/look-owner-*` fixtures from subspace-extensions
`1bec347` (the feature-bundle page at 0.8.0), unchanged since: `[owner]
settings` naming the pack's look settings as `look.<key>`, their shape and
their fit with the pack (step 13.6). The other files above already match
0.8.0.

`npc.json` and the eighteen `fixtures/npc-*` fixtures it names from
subspace-extensions `59c70f6` (the feature-bundle page at 0.10.0, `npc.json`
written for 0.9.0): NPC packs (`kind = "npcs"`, `[uses] banners`, the NPC
files and `check_npc_pack`), mode bundles that require them, and their
`arena/` files. The other files above are unchanged at that commit. The
files written before 0.9.0 have no `kind`, `banners` or `npc_pack` in their
results; as the page says, `tests/feature_vectors.rs` compares a missing
`kind` and `npc_pack` as `null` and a missing `banners` as `[]`.

`pack-signature.json` and the sixteen `fixtures/ps-*` fixtures from
subspace-extensions `6b9c719` (the feature-bundle page at 0.13.0): a bundle
carrying its pack's signature, `pack/<pack_id>-<version>.pack.sig`, its layout
check and the `pack_signature` operation.

Every vector file and fixture again from subspace-extensions `54a80df` (the
feature-bundle page at 0.13.3), so all of them match that commit:
`graphics.json` and the twenty-nine `fixtures/gs-*` fixtures (0.12.0 graphics
slots, the vectors at 0.13.3), and the newer `look.json`, `npc.json` and
`signature.json` with the nine fixtures they add. The files unchanged there
are as described above.

`archive_file` names in the vectors (`feature-bundle/<name>.feature.zip`)
resolve to `fixtures/<name>.feature.zip` here. All of it is synthetic test
data made for the spec, and every key in `signature.json` is an invented test
key. Refresh by copying the same files again; `tests/feature_vectors.rs` runs
every case.
