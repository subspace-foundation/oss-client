# Lua conformance vectors (vendored)

Copied unchanged from the Open SubSpace extension spec repository,
`subspace-foundation/subspace-extensions`, at commit `9f4c656` (the Lua pages
at 0.2.0, with the kill and chat events):

- `lua-sandbox/*.json` from `conformance/vectors/lua-sandbox/`
- `lua-client-api/*.json` from `conformance/vectors/lua-client-api/`
- `fixtures/lua-sandbox/*.lua` from `conformance/fixtures/lua-sandbox/`

`lua-client-api/commands.json` (`oss.commands()` and `on_commands`, API page 0.3.0) was
written here first and goes to the spec repository with that page's change
(subspace-extensions#40); refresh it from there once it has landed.

`source_file` names (`lua-sandbox/<name>.lua`) resolve to `fixtures/` here.
The server module API vectors (`lua-server-api/`) are not vendored: the client
has no server profile. All of it is synthetic test data made for the spec.
Refresh by copying the same files again; `tests/vectors.rs` runs every case.
