# Lua conformance vectors (vendored)

Copied unchanged from the Open SubSpace extension spec repository,
`subspace-foundation/subspace-extensions`. The `lua-client-api` files are from commit
`5e84df8` (the client API page at 0.3.0: drawing options, `rect`, `line`,
`text_width`, `from_world`, key names and `on_arena_enter` on start), except
`lua-client-api/state.json` from commit `ee69224` (own ship state, `visible_players` on screen
or radar, `oss.is_wall`; API page 0.4.0, with 0.5.0's not-finite `is_wall` case); the rest are
unchanged since `9f4c656` (the Lua pages at 0.2.0):

- `lua-sandbox/*.json` from `conformance/vectors/lua-sandbox/`
- `lua-client-api/*.json` from `conformance/vectors/lua-client-api/`
- `fixtures/lua-sandbox/*.lua` from `conformance/fixtures/lua-sandbox/`

`lua-client-api/commands.json` (`oss.commands()` and `on_commands`, for a later version
of the API page) was written here first and goes to the spec repository with that page's change
(subspace-extensions#40); refresh it from there once it has landed.

`source_file` names (`lua-sandbox/<name>.lua`) resolve to `fixtures/` here.
The server module API vectors (`lua-server-api/`) are not vendored: the client
has no server profile. All of it is synthetic test data made for the spec.
Refresh by copying the same files again; `tests/vectors.rs` runs every case.
