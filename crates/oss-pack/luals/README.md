# Editor stubs for pack and module scripts

`---@meta` files for the Lua language server (LuaLS), which gives an editor
completion, hover docs and a warning for a misspelt name:

- `sandbox.lua`: what every script has besides the base library (`timer`);
- `client.lua`: the client pack API (hooks, `oss`, drawing, input, events);
- `server.lua`: the server module API (`on`, `server`, `store`);
- `luarc.json`: the language server's settings for a pack or module folder.

`oss_pack::luals::write` puts the stubs for a client pack or a server module
in a folder's `.luals/` and the settings in its `.luarc.json`, the layout CI's
`luals` job checks. Both are hidden, so `oss-pack pack` leaves them out of the
zip.

The stubs follow the extension spec, not one host's code: the spec is the
contract both the client and the servers implement. `spec/` holds the pages
they are written from, copied unchanged from the Open SubSpace extension spec
repository, `subspace-foundation/subspace-extensions`, at commit `ee69224`:

- `lua-sandbox.md`: `lua-sandbox` 0.5.0, copied from commit `b5b4755`, a load's own backstop
- `lua-client-api.md`: `lua-client-api` 0.24.1, copied from commit `0b01740`: scale, HUD styles, the nearest free place and the game clock
- `lua-server-api.md`: `lua-server-api` 0.2.0

`tests/luals.rs` checks the stubs against these pages in both directions, so
a stub the spec does not back, or a spec change copied in without the stubs,
fails the tests. To follow a new spec version, copy the pages again, run
`cargo test -p oss-pack --test luals`, and change the stubs until it passes.
For the client API it also checks what may be `nil`. The page says that in
prose, so the test lists each optional field and each return (at any
position) that can be `nil`, with the page's words for it, works out the rest from
the shapes the page gives (input events, slot sizes, options), and requires
the stub to match exactly: a `?` on the name or a type that admits `nil`. A
page change that makes something nullable needs its line in the test as well
as its `?` in the stub, and one that makes something required needs both
taken out.
CI's `luals` job also runs the language server itself over every template,
example pack and the two files in `check/`, which call the whole API.

`check/bad` must fail: the job expects a problem on each line with a `bad:`
comment and on no other. The files in `check/` type their hooks' parameters
with `---@param`. The language server gives an unannotated hook parameter (the
`ui` of `function on_draw_hud(ui)`) the stubs' type only on some runs: the
hook has two definitions, the stubs' and the script's, and which one it reads
the type from is not fixed. On the other runs that parameter has no type and
nothing called on it is checked, which made `check/bad` report two of its
four problems at random. A pack's author can add the same `---@param` lines to
make the editor's checks of a hook certain.
