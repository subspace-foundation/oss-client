# Lua conformance vectors (vendored)

Copied unchanged from the Open SubSpace extension spec repository,
`subspace-foundation/subspace-extensions`, at commit `a3e163b` (the client API page
at 0.7.0: drawing, own ship state and `oss.is_wall`, saved data, command discovery,
ship selection and `oss.chat_input`):

- `lua-sandbox/*.json` from `conformance/vectors/lua-sandbox/`
- `lua-client-api/*.json` from `conformance/vectors/lua-client-api/`
- `fixtures/lua-sandbox/*.lua` from `conformance/fixtures/lua-sandbox/`

`lua-client-api/menu-keys.json` (the client API page at 0.8.0: menu keys, key
capture, `oss.read`) is from spec commit `76a7f71`
(subspace-extensions#57).

`lua-client-api/settings.json` (the client API page at 0.9.0: pack
settings) is from spec commit `bd107a2` (subspace-extensions#68).

`lua-client-api/graphics-2.json` (the client API page at 0.10.0: graphics
for API 2 packs) is from spec commit `5b815f2`.

`lua-client-api/game-state.json` (the client API page at 0.11.1: game
state for API 2 packs) is from spec commit `07a1e5e`.

`lua-client-api/widgets.json` (the client API page at 0.12.0: widgets for
API 2 packs) is from spec commit `94c61f8`, which fixes one window case
of `47036a4`.

`lua-client-api/sound-music.json` (the client API page at 0.13.0: sound
and music for API 2 packs) is from spec commit `0af2ccb`
(subspace-extensions#81).

`lua-client-api/follow.json` (the client API page at 0.14.0: shapes that
follow a ship) is from spec commit `1e6dd39` (subspace-extensions#85).

`lua-client-api/capture-edit.json` (the client API page at 0.17.0: the
editing capture) is from spec commit `3bffac7` (subspace-extensions#212).

`lua-client-api/look.json` (the client API page at 0.15.0: `oss.look()`,
`on_look` and `oss.variant_path`) is from spec commit `a8f5b1d`
(subspace-extensions#177).

`lua-client-api/item-rows.json` (the client API page at 0.20.0: item rows,
`ui.item_row` and the `item_rows` operation) is from spec commit `66c014b`
(subspace-extensions#458).

`lua-client-api/actions.json` (the client API page at 0.19.1: pack actions,
`oss.action`, `oss.remove_action`, `oss.action_key`, the `action` and
`rebind` events and the 64 saved bindings) is from spec commit `073a146`
(subspace-extensions#433, after 0.19.0 in #426).

`lua-sandbox/limits.json` (the sandbox page at 0.3.0: the per-second
instruction budget) is from spec commit `2ded783` (subspace-extensions#99).

`game-hud/messages.json` (HUD_STATE, HUD_BANNER and HUD_POINT, for
`tests/round_hud.rs` and the client's own decoder in `tests/game_hud.rs`) is
from spec commit `b22373d` (subspace-extensions#187), where type 0x06 is on
the page and banner style 3 is `boss`.

`game-hud/timers.json` (the game-hud page at 0.4.0: HUD_TIMER, for
`tests/game_hud.rs`) is from spec commit `71abb26` (subspace-extensions#368).

`game-hud/npc.json` (the game-hud page at 0.3.0: units, hits, telegraphs,
progress, loot, dialogue, quests and titles, for `tests/npc_hud_pack.rs`) is
from spec commit `b22373d` (subspace-extensions#187).

`matchmaking/messages.json` and `matchmaking/errors.json` (the matchmaking
page at 0.2.0, for `tests/matchmaking.rs`) are from spec commit `1e4a80e`
(subspace-extensions#115).

`shop/messages.json`, `shop/handle.json` and `shop/rewards.json` (the shop
page, for `tests/shop.rs`) are from spec commit `7861cb3` (0.2.1), and
`shop/messages.json` again from `005fc96` (0.3.0: item keys,
subspace-extensions#217).

`source_file` names (`lua-sandbox/<name>.lua`) resolve to `fixtures/` here.
The server module API vectors (`lua-server-api/`) are not vendored: the client
has no server profile. All of it is synthetic test data made for the spec.
Refresh by copying the same files again; `tests/vectors.rs` runs every case.

`lua-client-api/hud-slots.json` (the client API page at 0.23.0: HUD slots and
the `hud_slots` operation, with a pack panel taking the nearest free place
before a corner stack) is from spec commit `977fd7b`
(subspace-extensions#486). Seven of its `resize-scale-*` cases, 0.21.0's `scale`
size field, are not passed yet (oss-client#635); `tests/hud_slots.rs` lists
them exactly.

`lua-client-api/game-clock.json` (the client API page at 0.24.0:
`oss.game_clock()` and `oss.arena_timers()`, with the test host's `hud_state`,
`hud_timer` and `hud_drop` game steps) is from spec commit `e0a9a2b`
(subspace-extensions#492).
