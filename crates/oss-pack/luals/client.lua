---@meta
-- lua-client-api 0.6.0
--
-- The client pack API, for editors: stubs for the Lua language server
-- (LuaLS) that give completion and hover docs. The client provides the real
-- functions; this file only describes them. See the Lua client pack API page
-- of the extension spec. Timers are in sandbox.lua.

-- Hooks ---------------------------------------------------------------------
-- The client calls these globals when the script defines them. All are
-- optional.

--- After the main chunk, when the pack starts.
function on_load() end

--- Before the pack stops or is replaced by a reload.
function on_unload() end

--- The player entered an arena. Also called right after `on_load` when the
--- pack starts, or is reloaded, while the player is already in an arena.
---@param name string the arena name
function on_arena_enter(name) end

--- The player left the arena.
function on_arena_leave() end

--- Every client frame or logic tick.
---@param dt number seconds since the last tick
function on_tick(dt) end

--- While the world is drawn, in world pixels.
---@param g oss.Draw
function on_draw_world(g) end

--- While the HUD is drawn, in HUD units.
---@param ui oss.Draw
function on_draw_hud(ui) end

--- Input for this pack: a key it bound, or a click on one of its buttons.
---@param ev oss.UiEvent
function on_ui_event(ev) end

--- `DATA` arrived for this pack from the zone.
---@param payload string raw bytes
function on_ext(payload) end

--- A player in the arena was killed. The player's own death is a kill whose
--- `killed.pid` is `oss.me().pid`.
---@param ev oss.KillEvent
function on_kill(ev) end

--- A chat message the player can see (public, team, freq or arena).
---@param ev oss.ChatEvent
function on_chat(ev) end

--- What `oss.commands()` returns changed.
function on_commands() end

-- The oss table -------------------------------------------------------------

---@class oss
oss = {}

--- Sends `payload` (raw bytes, at most 472) to the zone as `DATA` for this
--- pack. At most 20 sends per second; past that it returns `false` and sends
--- nothing.
---@param payload string
---@return boolean queued
function oss.send(payload) end

--- Plays one of the pack's sounds by its pack path. `volume` is 0-1
--- (default 1); `x` and `y` place it in the world, in pixels. Returns
--- `false` for a path the pack does not contain, and after 8 sounds in a
--- second.
---@param asset string
---@param volume? number
---@param x? number
---@param y? number
---@return boolean played
function oss.sound(asset, volume, x, y) end

--- The player's own state, or `nil` before the client knows the player.
--- A copy: changing it changes nothing in the client.
---@return oss.Me?
function oss.me() end

--- The players the client shows right now, on screen or on the radar,
--- including the player while in a ship. A copy.
---@return oss.VisiblePlayer[]
function oss.visible_players() end

--- The arena name, or `nil` outside an arena.
---@return string?
function oss.arena_name() end

--- The zone's commands the player may use, sorted by name; an empty list,
--- never `nil`, when there is none. A copy.
---@return oss.Command[]
function oss.commands() end

--- Whether the map stops a ship at world pixel (`x`, `y`): walls, and doors
--- while closed. `nil` before the client has the arena's map.
---@param x number
---@param y number
---@return boolean?
function oss.is_wall(x, y) end

--- Asks for a key, usually in `on_load`. Returns `false` for an unknown name
--- and for keys the client keeps (firing, steering, thrust, chat, menus, and
--- every key that types in the chat line), so try a few:
--- `oss.bind_key('F8') or oss.bind_key('F9')`.
---@param key oss.Key|string
---@return boolean bound
function oss.bind_key(key) end

--- Stores `value` under `key` in the pack's saved data (per zone and pack,
--- kept across restarts); `nil` deletes. Keys are 1-64 bytes. Returns `false`,
--- changing nothing, if the pack's data would pass 16 KiB.
---@param key string
---@param value string|number|nil
---@return boolean saved
function oss.save(key, value) end

--- What was saved under `key`, with its type, or `nil`.
---@param key string
---@return string|number|nil
function oss.load(key) end

-- Game state ----------------------------------------------------------------

--- The player's own state. A field is `nil` when the client does not know
--- it (a spectator has no `vx` or `energy`).
---@class oss.Me
---@field pid integer
---@field name string
---@field ship integer 0-7, or 8 for a spectator
---@field freq integer
---@field x number world pixels
---@field y number world pixels
---@field vx? number world pixels per second
---@field vy? number world pixels per second
---@field rotation? integer 0-39: 0 points up, each step is 9 degrees clockwise
---@field energy? integer as the HUD shows it
---@field bounty? integer as the HUD shows it
---@field alive? boolean `false` from the player's death until they respawn

--- A player the client shows, at the position it shows them.
---@class oss.VisiblePlayer
---@field pid integer
---@field name string
---@field ship integer
---@field freq integer
---@field x number world pixels
---@field y number world pixels

--- A player in a game event. It never says where the player is.
---@class oss.Player
---@field pid integer
---@field name string
---@field ship integer
---@field freq integer

--- One of the zone's commands. The text is the zone's: show it as plain text.
---@class oss.Command
---@field name string as typed after `?` or `*`
---@field args string such as `<name>` (required) or `[queue]` (optional)
---@field summary string one line
---@field category string a label to group it by, or `""`
---@field help string lines separated by `"\n"`, or `""`
---@field targets ("none"|"player"|"team"|"arena")[] how it may be sent

-- Game events ---------------------------------------------------------------

---@class oss.KillEvent
---@field killer oss.Player
---@field killed oss.Player may be the same player as `killer`
---@field bounty integer what the kill was worth
---@field flags integer flags that passed to the killer

---@class oss.ChatEvent
---@field kind oss.ChatKind
---@field from oss.Player? the sender; `nil` for an arena message or a sender the client no longer knows
---@field text string as the client shows it, UTF-8

---@alias oss.ChatKind
---| "public" # public chat in the arena, macros included
---| "team" # a message to the player's team
---| "freq" # a message from another frequency to the player's
---| "arena" # a message from the zone to the whole arena

-- Drawing -------------------------------------------------------------------

--- A drawing context: HUD units in `on_draw_hud`, world pixels in
--- `on_draw_world`. Valid only during the hook it was passed to. At most 1000
--- drawing calls per hook call.
---@class oss.Draw
---@field width number the HUD's size in HUD units
---@field height number the HUD's size in HUD units
---@field scale number the player's UI scale
local Draw = {}

---@param x number
---@param y number
---@param w number
---@param h number
---@param opts? oss.PanelOptions
function Draw.panel(x, y, w, h, opts) end

---@param x number
---@param y number top of the text
---@param text string
---@param opts? oss.TextOptions
function Draw.text(x, y, text, opts) end

---@param x number
---@param y number
---@param w number
---@param h number
---@param label string
---@param opts? oss.ButtonOptions
function Draw.button(x, y, w, h, label, opts) end

--- Draws one of the pack's images by its pack path.
---@param asset string
---@param x number
---@param y number
---@param w? number
---@param h? number
function Draw.image(asset, x, y, w, h) end

--- A rectangle, outlined (one unit wide, inside it) or filled.
---@param x number
---@param y number
---@param w number
---@param h number
---@param opts? oss.RectOptions
function Draw.rect(x, y, w, h, opts) end

--- A straight line, one unit wide.
---@param x1 number
---@param y1 number
---@param x2 number
---@param y2 number
---@param opts? oss.LineOptions
function Draw.line(x1, y1, x2, y2, opts) end

--- The width `text` takes when drawn, in the context's units, with the
--- client's own font. Counts characters (UTF-8), not bytes. Draws nothing.
---@param text string
---@return number
function Draw.text_width(text) end

--- Where world pixel (`x`, `y`) is on this context this frame. On the world
--- context it returns `x, y` unchanged. Draws nothing.
---@param x number
---@param y number
---@return number x
---@return number y
function Draw.from_world(x, y) end

---@class oss.PanelOptions
---@field title? string shown as the panel's title

---@class oss.TextOptions
---@field color? oss.Color default `"white"`
---@field align? "left"|"center"|"right" `x` is the left edge (default), the centre or the right edge

---@class oss.ButtonOptions
---@field id? string names the button in click events

---@class oss.RectOptions
---@field color? oss.Color default `"white"`
---@field fill? boolean `true` to fill; default an outline

---@class oss.LineOptions
---@field color? oss.Color default `"white"`

--- The game's text colours, drawn in the client's own palette.
---@alias oss.Color
---| "white" # ordinary text
---| "yellow" # your team
---| "green" # good news, arena messages
---| "blue" # other teams
---| "red" # warnings

-- Input ---------------------------------------------------------------------

--- `{ kind = "key", key = name, down = true|false }` for a key bound to the
--- pack, or `{ kind = "click", id = button_id }` for a click on one of its
--- buttons.
---@class oss.UiEvent
---@field kind "key"|"click"
---@field key? oss.Key for `"key"`
---@field down? boolean for `"key"`
---@field id? string for `"click"`: the button's `id`

---@alias oss.Key
---| "F1"
---| "F2"
---| "F3"
---| "F4"
---| "F5"
---| "F6"
---| "F7"
---| "F8"
---| "F9"
---| "F10"
---| "F11"
---| "F12"
---| "Insert"
---| "Delete"
---| "Home"
---| "End"
---| "PgUp"
---| "PgDn"
---| "Up"
---| "Down"
---| "Left"
---| "Right"
---| "A"
---| "B"
---| "C"
---| "D"
---| "E"
---| "F"
---| "G"
---| "H"
---| "I"
---| "J"
---| "K"
---| "L"
---| "M"
---| "N"
---| "O"
---| "P"
---| "Q"
---| "R"
---| "S"
---| "T"
---| "U"
---| "V"
---| "W"
---| "X"
---| "Y"
---| "Z"
---| "0"
---| "1"
---| "2"
---| "3"
---| "4"
---| "5"
---| "6"
---| "7"
---| "8"
---| "9"
---| "Numpad 0"
---| "Numpad 1"
---| "Numpad 2"
---| "Numpad 3"
---| "Numpad 4"
---| "Numpad 5"
---| "Numpad 6"
---| "Numpad 7"
---| "Numpad 8"
---| "Numpad 9"
---| "Numpad +"
---| "Numpad -"
---| "Numpad *"
---| "Numpad /"
---| "Numpad Enter"
---| "Space"
---| "Enter"
---| "Tab"
---| "Backspace"
---| "Esc"
---| "Shift"
---| "Ctrl"
---| "Alt"
