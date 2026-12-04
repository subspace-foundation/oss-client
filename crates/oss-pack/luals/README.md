# Editor stubs for pack and module scripts

`---@meta` files for the Lua language server (LuaLS), which gives an editor
completion, hover docs and a warning for a misspelt name:

- `sandbox.lua`: what every script has besides the base library (`timer`);
- `client.lua`: the client pack API (hooks, `oss`, drawing, input, events);
- `server.lua`: the server module API (`on`, `server`, `store`);
- `luarc.json`: the language server's settings for a pack or module folder.

`oss-pack new` writes the client stubs into a new pack's `.luals/` folder and
the settings as its `.luarc.json`; `oss-pack stubs <dir> [--server]` writes
them into an existing folder. Both are hidden, so `oss-pack pack` leaves them
out of the zip.

The stubs follow the extension spec, not one host's code: the spec is the
contract both the client and the servers implement. `spec/` holds the pages
they are written from, copied unchanged from the Open SubSpace extension spec
repository, `subspace-foundation/subspace-extensions`, at commit `ee69224`:

- `lua-sandbox.md`: `lua-sandbox` 0.2.0
- `lua-client-api.md`: `lua-client-api` 0.6.0
- `lua-server-api.md`: `lua-server-api` 0.2.0

`tests/luals.rs` checks the stubs against these pages in both directions, so
a stub the spec does not back, or a spec change copied in without the stubs,
fails the tests. To follow a new spec version, copy the pages again, run
`cargo test -p oss-pack --test luals`, and change the stubs until it passes.
CI's `luals` job also runs the language server itself over every template,
example pack and the two files in `check/`, which call the whole API.
