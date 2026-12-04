---@meta
-- lua-server-api 0.2.0
--
-- The server module API, for editors: stubs for the Lua language server
-- (LuaLS) that give completion and hover docs. The server provides the real
-- functions; this file only describes them. See the Lua server module API
-- page of the extension spec. Timers are in sandbox.lua.

--- A player: `{ pid, name, ship, freq }`.
---@class server.Player
---@field pid integer
---@field name string
---@field ship integer 0-7, or 8 for a spectator
---@field freq integer

---@alias server.ChatKind
---| "public" # public chat, macros included
---| "team" # a message to the sender's own frequency
---| "freq" # a message to another frequency

-- Events ----------------------------------------------------------------------

--- Registers `fn` as a handler for `event`. Handlers of one event run in
--- registration order. A request handler that returns `false` denies the
--- request; anything else (including `nil` and an error) is no objection.
---@param event "player.enter"
---@param fn fun(player: server.Player)
---@overload fun(event: "player.leave", fn: fun(player: server.Player))
---@overload fun(event: "ext.data", fn: fun(player: server.Player, payload: string))
---@overload fun(event: "player.kill", fn: fun(killer: server.Player, killed: server.Player, bounty: integer, flags: integer))
---@overload fun(event: "chat.message", fn: fun(player: server.Player, kind: server.ChatKind, text: string, freq: integer?))
---@overload fun(event: "ship_change.request", fn: fun(player: server.Player, ship: integer): boolean?)
---@overload fun(event: "freq_change.request", fn: fun(player: server.Player, freq: integer): boolean?)
---@overload fun(event: "module.unload", fn: fun())
function on(event, fn) end

-- Actions ---------------------------------------------------------------------

---@class server
server = {}

--- Sends `payload` (raw bytes, at most 472) as `DATA` on the module's pack,
--- to a player id or to `"arena"` (everyone in the arena who holds the
--- pack). At most 100 sends per second; past that it returns `false`.
---@param to integer|"arena"
---@param payload string
---@return boolean sent
function server.send(to, payload) end

--- Sends a private chat message (at most 200 bytes).
---@param pid integer
---@param text string
function server.message(pid, text) end

--- Sends an arena message (at most 200 bytes).
---@param text string
function server.arena_message(text) end

--- A copy of the list of players in the arena.
---@return server.Player[]
function server.players() end

-- Saved data ------------------------------------------------------------------

--- A small key-value store per module that survives reloads and restarts.
--- Keys are 1-64 bytes, values are strings; at most 64 KiB per module.
---@class store
store = {}

--- The string stored under `key`, or `nil`.
---@param key string
---@return string?
function store.get(key) end

--- Stores a string under `key`; `nil` deletes.
---@param key string
---@param value string?
function store.set(key, value) end
