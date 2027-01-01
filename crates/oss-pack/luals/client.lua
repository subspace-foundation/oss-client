---@meta
-- lua-client-api 0.24.1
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

--- API 2: while the world is drawn, in world pixels, after the map and
--- before ships, shots, items and name labels: for effects round ships and
--- names that never cover them.
---@param g oss.Draw
function on_draw_under(g) end

--- While the HUD is drawn, in HUD units.
---@param ui oss.Draw
function on_draw_hud(ui) end

--- Input for this pack: a key it bound, a click on one of its buttons, the
--- selection changed, or the client ended its key capture.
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

--- API 2: a goal the client announced.
---@param ev oss.GoalEvent
function on_goal(ev) end

--- API 2: a flag game was won, as the client announced it.
---@param ev oss.FlagVictoryEvent
function on_flag_victory(ev) end

--- What `oss.commands()` returns changed.
function on_commands() end

--- What `oss.settings()` or `oss.can_configure()` returns changed.
function on_settings() end

--- What `oss.look()` returns changed (since 0.15.0): the keys whose value
--- changed, in the manifest's `[[setting]]` order. Not called at load.
---@param changed string[]
function on_look(changed) end

--- The zone answered the pack's `oss.configure`: `true`, or `false` and a
--- reason.
---@param ok boolean
---@param reason string|nil
function on_configured(ok, reason) end

--- API 2 (since 0.18.0): a request the pack made with `oss.hud_take` got
--- its slot, or lost it, after a change in who owns it. Never for the call
--- that made the request, whose return says the same, nor for panels.
---@param name string the slot's name
---@param ev oss.HudSlotEvent
function on_hud_slot(name, ev) end

-- The oss table -------------------------------------------------------------

---@class oss
oss = {}

--- Sends `payload` (raw bytes, at most 472) to the zone as `DATA` for this
--- pack. At most 20 sends per second; past that it returns `false` and sends
--- nothing.
--- `nil` in a HUD style.
---@param payload string
---@return boolean queued
function oss.send(payload) end

--- Plays one of the pack's sounds by its pack path. `volume` is 0-1
--- (default 1); `x` and `y` place it in the world, in pixels (the client
--- holds it to the screen). API 2 also takes an options table:
--- `oss.sound(asset, { volume, x, y, pitch, key })`. Returns `false` for a
--- path the pack does not contain, and after 8 sounds in a second. At most
--- 16 of the pack's sounds play at once: starting a 17th stops the one that
--- started longest ago. A server's pack cues for the pack count toward the 8
--- and the 16, together with the pack's own calls.
---@param asset string
---@param volume? number|oss.SoundOptions
---@param x? number
---@param y? number
---@return boolean played
function oss.sound(asset, volume, x, y) end

---@class oss.SoundOptions
---@field volume? number 0-1, default 1
---@field x? number world pixels; give both `x` and `y` or neither
---@field y? number
---@field pitch? number 0.5-2, default 1: the rate it plays at
---@field key? string 1-64 bytes: replaces the pack's playing sound with this key

--- API 2: stops the pack's sound started with this `key`, if it is still
--- playing.
---@param key string
function oss.stop_sound(key) end

---@class oss.MusicOptions
---@field volume? number 0-1, default 1
---@field loop? boolean default true
---@field fade? number 0-10 seconds, default 0: the new track rises over it; a stop falls over it
---@field crossfade? number 0-10 seconds, default 0: the old track falls over it while the new one plays

--- API 2: sets the pack's music track (one of its sounds, `.ogg` or WAV),
--- or stops it with `nil`. One track a pack; the most recently started
--- track of all packs is heard. Returns `false` for a path the pack does
--- not contain, and after 2 changes in a second. A server's pack cues for
--- the pack count toward that limit, together with the pack's own calls.
---@param asset string|nil
---@param opts? oss.MusicOptions
---@return boolean changed
function oss.music(asset, opts) end

--- API 2: a burst of particles the client moves and draws every frame. Any
--- hook may call it. Returns `false` after 8 bursts in a second, and for an
--- `image` the pack does not have; in a HUD style (since 0.22.0), also for
--- `layer` `"world"` or `"under"`, and such a burst does not count toward the 8.
---@param spec oss.BurstSpec
---@return boolean started
function oss.burst(spec) end

---@class oss.BurstSpec
---@field x number in the layer's units
---@field y number
---@field layer? "hud"|"world"|"under" default `"hud"`; `"under"` is the world beneath ships and names
---@field image? string one of the pack's images; default a 4 by 4 square
---@field count? integer 1-64, default 16
---@field speed? number|number[] units a second, 0-2000, `{min, max}`; default `{50, 150}`
---@field angle? number|number[] radians, `{min, max}`, 0 is right, clockwise; default all round
---@field life? number|number[] seconds, 0.05-5, `{min, max}`; default `{0.5, 1}`
---@field scale? number|number[] 0-16, `{start, end}`; default 1
---@field alpha? number|number[] 0-1, `{start, end}`; default `{1, 0}`
---@field color? oss.Color|oss.Hex default `"white"`
---@field blend? "normal"|"add"
---@field drag? number 0-20
---@field gravity? number -2000 to 2000 units a second squared, downward

--- The player's own state, or `nil` before the client knows the player.
--- A copy: changing it changes nothing in the client.
---@return oss.Me?
function oss.me() end

--- The players the client shows right now, on screen or on the radar,
--- including the player while in a ship. A copy.
---@return oss.VisiblePlayer[]
function oss.visible_players() end

--- API 2: the players the stat box lists in its current view, in its order:
--- every player in the arena, spectators included, or none while the box is
--- hidden or shows only team totals (at most 255). `kills`, `deaths` and
--- `points` are set only in views that draw them. No ship and no position. A
--- copy.
---@return oss.ListedPlayer[]
function oss.players() end

--- API 2: the flags the client draws on screen or on the radar (at most
--- 255). A copy.
---@return oss.Flag[]
function oss.flags() end

--- API 2: the balls the client draws on screen or on the radar (at most
--- 255). A copy.
---@return oss.Ball[]
function oss.balls() end

--- API 2: the team scores and arena timer the client shows. A copy.
---@return oss.Scores
function oss.scores() end

--- API 2 (since 0.24.0): the game mode's clock, read by the client from the
--- game-hud `HUD_STATE` its game HUD pack is sent, or `nil`: no clock shown,
--- 15 seconds with no `HUD_STATE`, after leaving the arena, or once that pack
--- stops. A draw hook that reads it runs again on every tick.
---@return oss.GameClock?
function oss.game_clock() end

--- API 2 (since 0.24.0): the arena's named timers, from the game-hud
--- `HUD_TIMER`s the client holds (at most 16), in order of `id`. They do not
--- expire. A draw hook that reads them runs again on every tick.
---@return oss.ArenaTimer[]
function oss.arena_timers() end

--- The arena name, or `nil` outside an arena.
---@return string?
function oss.arena_name() end

--- The zone's commands the player may use, sorted by name; an empty list,
--- never `nil`, when there is none. A copy.
---@return oss.Command[]
function oss.commands() end

--- The selected player's `pid`, or `nil` when nothing is selected.
---@return integer?
function oss.selected() end

--- Puts `text` in the player's chat line, unsent, replacing what it held.
--- Only while the client delivers the pack's own key or click to
--- `on_ui_event`. At most 250 bytes, no control characters.
--- `nil` in a HUD style.
---@param text string
---@return true
function oss.chat_input(text) end

--- Binds a key that opens the pack's menu: a function or editing key, or
--- one letter for a pack the player chose, while the chat line is empty.
--- `nil` in a HUD style.
---@param key oss.Key|string
---@return boolean bound
function oss.bind_menu_key(key) end

-- Actions (since 0.19.0) ----------------------------------------------------

---@class oss.ActionSpec
---@field label string 1-40 characters, no control characters: the name the client's key map shows.
---@field group? string 1-24 characters: a heading it is shown under, such as `"Abilities"`.
---@field key? oss.Key|string The key the pack suggests, taken only when it is free.

--- Since 0.19.0: declares an action, a named thing the player binds to a
--- key in the client's key map, or updates one declared already, keeping
--- its binding. `id` is 1-32 characters: lower-case ASCII letters, digits,
--- `_`, `.` or `-`. Its key is the player's saved binding, else the
--- suggested key if nothing holds it, else none. A press of it sends
--- `on_ui_event({ kind = "action", id = id })`. `false` for an `id`, label,
--- group or key out of range, or a 33rd action.
--- `nil` in a HUD style.
---@param id string
---@param opts oss.ActionSpec
---@return boolean declared
function oss.action(id, opts) end

--- Since 0.19.0: removes an action: it no longer fires and its key is free,
--- until it is declared again. The player's binding stays saved.
--- `nil` in a HUD style.
---@param id string
---@return boolean removed `true` if it was declared
function oss.remove_action(id) end

--- Since 0.19.0: the key an action is bound to now, or `nil` when it is
--- unbound, removed or never declared.
--- `nil` in a HUD style.
---@param id string
---@return oss.Key|string?
function oss.action_key(id) end

--- Takes the keys that type (letters, digits, Backspace, Esc) until
--- `oss.release_keys`, Esc, four idle seconds or another key that types.
--- Only in answer to the player's own key or click. With `opts.edit`
--- (since 0.17.0) also Enter, Delete and the arrow keys, which then steer
--- nothing until the capture ends; an earlier client ignores `opts`.
--- `nil` in a HUD style.
---@param opts? { edit?: boolean }
---@return boolean taken
function oss.capture_keys(opts) end

--- Gives the key capture back. `true` if the pack held it.
--- `nil` in a HUD style.
---@return boolean released
function oss.release_keys() end

--- The text of one of the pack's data files (`assets/`, `.txt` or `.json`),
--- or `nil`.
---@param asset string
---@return string?
function oss.read(asset) end

--- The pack's look (since 0.15.0): key to value for every look setting it
--- loaded, each resolved from the player's override, the arena's
--- `look.<key>`, then the default. A client before 0.15.0 has no `oss.look`.
---@return table<string, any>
function oss.look() end

--- The path of `file` in the variant chosen for `set` (since 0.15.0), else
--- in the set's default variant, else `nil`.
---@param set string
---@param file string
---@return string?
function oss.variant_path(set, file) end

--- The zone's settings for this pack in this arena, key to value, or `nil`
--- before they arrive. A copy.
---@return table<string, string>?
function oss.settings() end

--- Whether the zone lets this player change the pack's settings.
---@return boolean
function oss.can_configure() end

--- Asks the zone to change the settings: key to new value, or `false` or
--- `""` to delete it. `true` if sent, or `false` and a reason
--- (`"unavailable"`, `"denied"`, `"busy"`, ...); `on_configured` answers.
--- `nil` in a HUD style.
---@param changes table<string, string|false>
---@return boolean sent
---@return string? reason
function oss.configure(changes) end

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
--- `nil` in a HUD style.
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

-- HUD slots (API 2) ---------------------------------------------------------

--- API 2 (since 0.18.0): asks for a slot of the slot table (`energy_bar`,
--- `energy_number`, `effects`, `status`, `items`, `weapons`, `radar`,
--- `stat_box`, `chat`, `centre_note`): to place it, resize it, turn it,
--- hide it or draw it itself. `true` if the pack has it now, or `false` and
--- why: who has it (`"player"`, `"player_off"`, `"zone_pack"`, `"style"`,
--- `"earlier"`, `"zone_rule"`), or `"unknown_slot"` for a name not in the
--- table, a panel's included. The request stays in force while the pack
--- runs; `on_hud_slot` says when it gets or loses the slot. A second call
--- for the same slot replaces it.
---@param name string
---@param how oss.HudTake
---@return boolean got
---@return string? why
function oss.hud_take(name, how) end

--- API 2 (since 0.18.0): withdraws the pack's request for a slot, or
--- removes one of its panels. `true` if there was one.
---@param name string
---@return boolean
function oss.hud_release(name) end

--- API 2 (since 0.18.0): adds a panel, a HUD part of the pack's own that the
--- player can move, resize, hide and reset like the game's, or changes the
--- pack's panel of that name. Its slot is `<pack id>:<name>`; `name` is 1 to
--- 32 of `a`-`z`, `0`-`9` and `_`, and not a slot table name. `true`, or
--- `false` and `"too_many"` for a 17th panel.
---@param name string
---@param spec oss.HudPanel
---@return boolean added
---@return string? why
function oss.hud_panel(name, spec) end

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
---@field flags? integer API 2: the carried-flags count the HUD shows

--- A player the client shows, at the position it shows them.
---@class oss.VisiblePlayer
---@field pid integer
---@field name string
---@field ship? integer `nil` in API 2 for a radar dot (`on_screen` false)
---@field freq integer
---@field x number world pixels
---@field y number world pixels
---@field on_screen? boolean API 2: drawn on screen (`false`: only on the radar)
---@field rotation? integer API 2, only when `on_screen`: 0-39, as for `oss.me()`
---@field label? oss.Box API 2, only when `on_screen`: the name label's box, in HUD units

--- A box in HUD units.
---@class oss.Box
---@field x number
---@field y number
---@field w number
---@field h number

--- API 2: a player as the stat box lists them.
---@class oss.ListedPlayer
---@field pid integer
---@field name string
---@field freq integer
---@field kills? integer when the stat box's view shows it
---@field deaths? integer when the stat box's view shows it
---@field points? integer when the stat box's view shows it

--- API 2: a flag the client draws.
---@class oss.Flag
---@field id integer
---@field x number world pixels
---@field y number world pixels
---@field freq? integer the owner's frequency; `nil` for a neutral flag

--- API 2: a ball the client draws.
---@class oss.Ball
---@field id integer
---@field x number world pixels, as drawn
---@field y number world pixels, as drawn
---@field carrier? integer the pid of the ship drawn carrying it, when that ship is visible

--- API 2: the scoreboard and timer the client shows.
---@class oss.Scores
---@field teams table<integer, integer> score by frequency; empty when none is shown
---@field timer? number seconds left, when the client shows a timer

--- `oss.game_clock()`: the clock now.
---@class oss.GameClock
---@field seconds number moved on from the message while running: down, stopping at 0, or up
---@field up boolean it counts up (time played), not down (time left)
---@field running boolean the clock is moving

--- One of `oss.arena_timers()`.
---@class oss.ArenaTimer
---@field id string the timer's id
---@field label string what it counts
---@field seconds number time left now, counted down while running, stopping at 0
---@field total number the timer's whole length, in seconds
---@field running boolean it is counting down
---@field freq? integer the team it is for; `nil` for everyone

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

---@class oss.GoalEvent
---@field freq integer the scoring frequency
---@field pid? integer the scorer, when the announcement names one

---@class oss.FlagVictoryEvent
---@field freq integer
---@field points integer

---@class oss.ChatEvent
---@field kind oss.ChatKind
---@field from oss.Player? the sender; `nil` for an arena message or a sender the client no longer knows
---@field text string as the client shows it, UTF-8

---@alias oss.ChatKind
---| "public" # public chat in the arena, macros included
---| "team" # a message to the player's team
---| "freq" # a message from another frequency to the player's
---| "arena" # a message from the zone to the whole arena

-- HUD slots -----------------------------------------------------------------

--- A place on the HUD, as a look anchor.
---@class oss.HudPlace
---@field anchor "tl"|"tc"|"tr"|"ml"|"mc"|"mr"|"bl"|"bc"|"br"
---@field dx? integer -1000 to 1000, default 0
---@field dy? integer -1000 to 1000, default 0

--- A slot's size fields. A field the slot does not have is ignored, and a
--- value outside its range is kept within it.
---@class oss.HudSize
---@field half? integer `energy_bar`: half its width, 80 to 240
---@field side? integer `radar`: its side
---@field lines? integer `chat`: 1 to 16 lines
---@field width? integer `chat`: 160 to the HUD's width
---@field scale? integer since 0.21.0, the slots with `scale` in the slot table: a whole step, 1 to 4 (default 1)

--- How `oss.hud_take` asks for a slot.
---@class oss.HudTake
---@field draw? "classic"|"own"|"hidden" who draws it: the client (default), the pack in `on_draw_hud`, or nobody
---@field place? oss.HudPlace absent, the slot stays at its home
---@field size? oss.HudSize
---@field row? boolean `items` and `weapons` only: the column as a row

--- What `oss.hud_panel` adds.
---@class oss.HudPanel
---@field w integer 8 to 1000
---@field h integer 8 to 1000
---@field min_w? integer the smallest the player can make it; default `w`
---@field min_h? integer default `h`
---@field max_w? integer the largest the player can make it; default `w`
---@field max_h? integer default `h`
---@field place oss.HudPlace its default place
---@field frame? "none"|"box" `"box"`: the client draws its own box beneath the pack's drawing

--- Where a slot is this frame (`ui.slot`), in HUD units.
---@class oss.HudSlot
---@field x integer
---@field y integer
---@field w integer
---@field h integer
---@field shown boolean `false` while it is hidden
---@field by oss.HudBy whose it is
---@field frame? "none"|"box" a panel's frame

--- Whose a slot is.
---@alias oss.HudBy
---| "classic" # the client's, as classic
---| "player" # pinned by the player
---| "pack" # another pack's
---| "you" # this pack's: it took it, or it is its unpinned panel

--- `on_hud_slot`'s event.
---@class oss.HudSlotEvent
---@field kind "got"|"lost"
---@field why? oss.HudWhy for `lost`

--- Who has a slot a pack asked for instead.
---@alias oss.HudWhy
---| "player" # the player, who pinned it
---| "player_off" # nobody: "Let packs change my HUD" is off
---| "zone_pack" # a pack the zone requires
---| "style" # the player's HUD style
---| "earlier" # a pack that loads earlier
---| "zone_rule" # nobody: the zone's HUD_POLICY keeps packs off it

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

--- Draws one of the pack's images by its pack path. `opts` is API 2.
---@param asset string
---@param x number
---@param y number
---@param w? number
---@param h? number
---@param opts? oss.ImageOptions
function Draw.image(asset, x, y, w, h, opts) end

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
--- API 2: `opts` measures with a grid `font`, `font_advance` and `scale`.
---@param text string
---@param opts? oss.TextWidthOptions
---@return number
function Draw.text_width(text, opts) end

--- HUD context only (since 0.16.0): where a part of the game's own HUD is
--- this frame, in HUD units, by its LVZ reference point name.
--- `"energy_below"` also returns half the energy bar's width.
---@param name string
---@return number x
---@return number y
---@return number? half_width
function Draw.ref(name) end

--- API 2: the width and height of one of the pack's images in pixels, or
--- `nil` for a path that is not one. Draws nothing.
---@param asset string
---@return integer? width
---@return integer? height
function Draw.image_size(asset) end

--- Where world pixel (`x`, `y`) is on this context this frame. On the world
--- context it returns `x, y` unchanged. Draws nothing.
---@param x number
---@param y number
---@return number x
---@return number y
function Draw.from_world(x, y) end

--- API 2, HUD only (since 0.18.0): where a slot is this frame, a slot of the
--- table or one of the pack's own panels (`<pack id>:<name>`), and `nil`
--- for any other name. Read it in each `on_draw_hud` rather than keep it.
---@param name string
---@return oss.HudSlot?
function Draw.slot(name) end

---@class oss.ItemRowOptions
---@field count? integer A whole number 0-9999, in the count tab as the client shows its own items' counts.
---@field cooldown? number Seconds greater than 0, counted down from this run: the row is dimmed and its tab shows the seconds left.
---@field id? string 1-64 bytes: a click on the row sends `on_ui_event({ kind = "click", id = id })`.

--- API 2, HUD only (since 0.20.0): a row added to the client's item column,
--- in its own item frame and count tab, with `icon` (one of the pack's
--- images) in it. The rows continue the `items` slot wherever the player
--- puts it, in pack load order, then call order. Returns the row's rect, or
--- `nil` while the client draws no item column, or for a row off screen or
--- over the chat lines (and every later one). Each call counts toward the
--- 1000 drawing calls.
---@param icon string
---@param opts? oss.ItemRowOptions
---@return number? x
---@return number? y
---@return number? w
---@return number? h
function Draw.item_row(icon, opts) end

-- Widgets (API 2) -----------------------------------------------------------

--- API 2, HUD only: a window with a title bar the player may drag, close or
--- fold. Returns its content box, or `nil` while collapsed. `id` is 1-64
--- bytes, unique in the hook call.
--- `nil` in a HUD style.
---@param id string
---@param x number
---@param y number
---@param w number
---@param h number
---@param opts? oss.WindowOptions
---@return number? x
---@return number? y
---@return number? w
---@return number? h
function Draw.window(id, x, y, w, h, opts) end

--- API 2, HUD only: a switch with a label, showing `on`. The player's switch
--- arrives as a `change` event; the pack draws the new value.
--- `nil` in a HUD style.
---@param id string
---@param x number
---@param y number
---@param label string at most 128 characters
---@param on boolean
---@param opts? oss.ToggleOptions
---@return number w
---@return number h
function Draw.toggle(id, x, y, label, on, opts) end

--- API 2, HUD only: a bar with a handle showing `value`, held to its range
--- and step.
--- `nil` in a HUD style.
---@param id string
---@param x number
---@param y number
---@param w number
---@param value number
---@param opts? oss.SliderOptions
---@return number w
---@return number h
function Draw.slider(id, x, y, w, value, opts) end

--- API 2, HUD only: a one-line text field showing `text`. Keys reach it only
--- while it has focus.
--- `nil` in a HUD style.
---@param id string
---@param x number
---@param y number
---@param w number
---@param text string at most 256 characters
---@param opts? oss.InputOptions
---@return number w
---@return number h
function Draw.input(id, x, y, w, text, opts) end

--- API 2, HUD only: a list of rows that scrolls; a click on a row arrives
--- as a `pick` event.
--- `nil` in a HUD style.
---@param id string
---@param x number
---@param y number
---@param w number
---@param h number
---@param items (string|oss.ListRow)[] at most 1000
---@param opts? oss.ListOptions
function Draw.list(id, x, y, w, h, items, opts) end

---@class oss.ListRow
---@field text string at most 256 characters
---@field color? oss.Color|string default `"white"`
---@field icon? string one of the pack's images, drawn at the row's start

---@class oss.WindowOptions
---@field title? string at most 128 characters
---@field draggable? boolean the player may drag it; the client keeps where it was dropped
---@field closable? boolean a close box, which sends `close`
---@field collapsible? boolean a click on the title bar sends `collapse`
---@field collapsed? boolean only the title bar is drawn
---@field color? oss.Color|string the accent: frame, handle and highlight
---@field alpha? number 0-1; below 0.05 it takes no clicks
---@field font? string a grid font, by pack path
---@field font_advance? number

---@class oss.ToggleOptions
---@field color? oss.Color|string the accent: frame, handle and highlight
---@field alpha? number 0-1; below 0.05 it takes no clicks
---@field font? string a grid font, by pack path
---@field font_advance? number

---@class oss.SliderOptions
---@field min? number default 0
---@field max? number default 1, above `min`
---@field step? number 0 or more, default 0 (any value)
---@field color? oss.Color|string the accent: frame, handle and highlight
---@field alpha? number 0-1; below 0.05 it takes no clicks
---@field font? string a grid font, by pack path
---@field font_advance? number

---@class oss.InputOptions
---@field max? integer 1-256 characters, default 256
---@field placeholder? string shown while `text` is empty
---@field focus? boolean takes focus only in the first `on_draw_hud` after one of the pack's bound keys is pressed, never while chat is open
---@field color? oss.Color|string the accent: frame, handle and highlight
---@field alpha? number 0-1; below 0.05 it takes no clicks
---@field font? string a grid font, by pack path
---@field font_advance? number

---@class oss.ListOptions
---@field selected? integer the highlighted row, 1 to the number of rows
---@field color? oss.Color|string the accent: frame, handle and highlight
---@field alpha? number 0-1; below 0.05 it takes no clicks
---@field font? string a grid font, by pack path
---@field font_advance? number

--- API 2 options every drawing function takes. An API 1 pack's are ignored.
---@class oss.Style
---@field alpha? number 0-1, default 1: multiplied into the opacity
---@field blend? "normal"|"add" `"add"` adds the colour to what is beneath: a glow
---@field key? string 1-64 bytes: the same element from one hook run to the next
---@field ease? number 0-2 seconds: how the element moves to new values, every frame
---@field from? oss.Motion where a new element starts
---@field spin? number radians a second, -50 to 50: the client keeps turning it
---@field pulse? oss.Pulse it swings between its own alpha or scale and these
---@field follow? integer world and under only, a pid 0-65535: x, y are from that player's ship, placed every frame

--- API 2: rotation and scale about a pivot.
---@class oss.Transform: oss.Style
---@field rotate? number radians, clockwise
---@field scale? number 0-16, default 1
---@field pivot? number[] `{px, py}` as fractions of the box; default `{0.5, 0.5}`

---@class oss.Motion
---@field x? number
---@field y? number
---@field alpha? number 0-1
---@field scale? number 0-16
---@field rotate? number radians

---@class oss.Pulse
---@field rate number cycles a second, 0.05-20
---@field alpha? number 0-1
---@field scale? number 0-16

---@class oss.PanelOptions: oss.Transform
---@field title? string shown as the panel's title

---@class oss.TextOptions: oss.Transform
---@field color? oss.Color|oss.Hex default `"white"`; hex is API 2
---@field align? "left"|"center"|"right" `x` is the left edge (default), the centre or the right edge
---@field font? string API 2: a grid font, one of the pack's images (16 by 6 cells, characters 32-127)
---@field font_advance? number API 2: 1-256 units a character moves the next; default the cell's width

---@class oss.TextWidthOptions
---@field font? string a grid font, one of the pack's images
---@field font_advance? number 1-256
---@field scale? number 0-16

---@class oss.ButtonOptions: oss.Style
---@field id? string names the button in click events

---@class oss.ImageOptions: oss.Transform
---@field tint? oss.Hex multiplied into the image's pixels
---@field src? number[] `{x, y, w, h}` in the image's pixels: draw only that part

---@class oss.RectOptions: oss.Transform
---@field color? oss.Color|oss.Hex default `"white"`; hex is API 2
---@field fill? boolean `true` to fill; default an outline

---@class oss.LineOptions: oss.Style
---@field color? oss.Color|oss.Hex default `"white"`; hex is API 2
---@field width? number API 2: 1-8, default 1

--- API 2: `"#rrggbb"` or `"#rrggbbaa"`, drawn as given rather than in the
--- player's palette. Use colour names for team, enemy and warning.
---@alias oss.Hex string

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
--- buttons or item rows. API 2 adds the widget events; 0.19.0 adds
--- `{ kind = "action", id = id }` for a press of an action's key and
--- `{ kind = "rebind", id = id, key = name or nil }` when its key changes.
---@class oss.UiEvent
---@field kind "key"|"click"|"select"|"release"|"change"|"submit"|"pick"|"move"|"close"|"collapse"|"focus"|"action"|"rebind"
---@field key? oss.Key for `"key"`; for `"rebind"`: the action's key now, `nil` when unbound
---@field down? boolean for `"key"`
---@field id? string for `"click"`: the button's or item row's `id`; for a widget event, the widget's; for `"action"` and `"rebind"`: the action's
---@field value? boolean|number|string `"change"`: the new value; `"submit"`: the text; `"collapse"`: the new `collapsed`; `"focus"`: gained or lost
---@field index? integer for `"pick"`: the row, 1 first
---@field x? number for `"move"`: where the window was dropped
---@field y? number for `"move"`
---@field pid? integer for `"select"`: the selected player, `nil` when cleared
---@field reason? "esc"|"idle"|"typing"|"client" for `"release"`: why the client ended the capture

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
