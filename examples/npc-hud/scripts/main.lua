-- foundation.npc-hud: the reference HUD for computer-controlled ships
-- (NPCs), API 2. It draws what a zone sends in game-hud DATA messages
-- (spec page `game-hud`, 0.3.0, declared as `game_hud` in manifest.toml),
-- and the 0.1.0 and 0.2.0 messages too. The server decides everything; the
-- pack only draws, plays sounds, and sends the one message the page lets a
-- client send, DIALOG_PICK.
--
-- - Units (HUD_UNIT) at their prominence: 1 a name tag ("name - Lv n", in
--   the attitude's colour) and a marker (! ? $); 2 a bar over the ship
--   (56 units, 64 at 4; a gold frame for elites); 3 a compact bar under the
--   energy bar while engaged; 4 the boss bar under the energy bar (name,
--   title, level, phase pips, notches, a trail of recent damage, the shield
--   and the enrage clock). A `boss` banner shows the name large, then
--   shrinks into the bar.
-- - Telegraphs (HUD_TELEGRAPH): red where not to be, green where to be,
--   filling until the attack lands. Hits (HUD_HIT): a spark, and the
--   damage as a number that rises and fades (a look setting).
-- - The dialogue window (HUD_DIALOG): a window with the unit's line and a
--   list of answers; keys 1-6 or a click answer, T (or a function key when
--   the zone requires the pack) talks to the nearest marked unit.
-- - The XP bar and level (HUD_PROGRESS) at the bottom centre, a "+XP"
--   floater and a LEVEL UP toast; the loot window (HUD_LOOT); the quest
--   tracker (HUD_QUEST); player titles (HUD_TITLE) under their names.
-- - Music at prominence 3 and above while engaged: the pack's own track for
--   that unit (sounds/music/<name>.ogg, the name in lower case with "-" for
--   spaces) when it has one, otherwise its default boss or elite track.
--
-- Every position is in place.lua; the look settings are in look.lua. A key
-- (the first free of F9, F10 and F11) plays a preview from made-up
-- messages, to see it all without a zone.

local decode = require('decode')
local place = require('place')
local look = require('look')
local world = require('world')
local hud = require('hud')
local preview = require('preview')

local MAX_UNITS = 32
local MAX_NUMBERS = 24
local TALK_RANGE = 600        -- world pixels: how far T looks for a marked unit
local AWAY = 900              -- world pixels: the dialogue closes past this
local LOOT_SECS = 15
local STATE_STALE = 15
local FAST, SLOW = 100, 1000  -- the step's period, busy and idle, in ms

-- Everything the pack knows, shared with the drawing modules.
local S = {
  clock = 0,
  look = look.DEFAULTS,
  units = {}, unit_count = 0,
  telegraphs = {},
  numbers = {}, number_seq = 0,
  banner = nil,
  state = nil, points = {}, markers = {}, track = nil,
  progress = nil, xp_float = nil, toast = nil,
  loot = nil, dialog = nil, quest = nil, titles = {},
  hint = nil,
  talk_key = nil, preview_key = nil,
  music = nil,
}

local function sound(name, volume, x, y)
  local opts = { volume = volume or 0.8 }
  if x then opts.x, opts.y = x, y end
  return oss.sound('sounds/' .. name .. '.wav', opts)
end

-- ---- the step: a clock, expiry and the trail ---------------------------------------

local step_id, step_ms

local function busy()
  if next(S.telegraphs) or #S.numbers > 0 or S.banner or S.xp_float or S.toast
    or S.loot or S.hint or #S.points > 0 or S.dialog or preview.running() then
    return true
  end
  if S.quest then
    for _, t in ipairs(S.quest.timers) do if t.running then return true end end
  end
  if S.state and S.state.timer and S.state.timer.running then return true end
  for _, u in pairs(S.units) do
    if u.trail > u.hp / u.hp_max + 0.001 then return true end
    if u.enrage_s and u.engaged then return true end
  end
  return false
end

local step

local function run_every(ms)
  if step_ms == ms then return end
  if step_id then timer.cancel(step_id) end
  step_id, step_ms = timer.every(ms, function() step(ms / 1000) end), ms
end

-- Something time-dependent started: step often.
local function wake() run_every(FAST) end

-- ---- music -------------------------------------------------------------------------

local function slug(name)
  return (name:lower():gsub('[^%w]+', '-'):gsub('^-+', ''):gsub('-+$', ''))
end

-- The engaged unit at prominence 3 or more that leads the music, or nil.
local function music_unit()
  local best
  for _, u in pairs(S.units) do
    if u.prominence >= 3 and u.engaged and not u.defeated then
      if not best or u.prominence > best.prominence or
        (u.prominence == best.prominence and u.id < best.id) then
        best = u
      end
    end
  end
  return best
end

local function update_music()
  local u = S.look.music and music_unit() or nil
  local want = u and ('unit:' .. u.name .. ':' .. u.prominence) or nil
  if want == S.music then return end
  if not u then
    if oss.music(nil, { fade = 3 }) then S.music = nil end
    return
  end
  local own = 'sounds/music/' .. slug(u.name) .. '.ogg'
  local default = u.prominence >= 4 and 'sounds/music/boss.ogg' or 'sounds/music/elite.ogg'
  if oss.music(own, { volume = 0.7, fade = 1.5, crossfade = 1.5 })
    or oss.music(default, { volume = 0.7, fade = 1.5, crossfade = 1.5 }) then
    S.music = want
  end
end

-- ---- messages ----------------------------------------------------------------------

local function has(flags, name)
  for _, f in ipairs(flags) do if f == name then return true end end
  return false
end

local function close_dialog(send)
  local d = S.dialog
  if not d then return end
  S.dialog = nil
  if send and not d.preview then oss.send(decode.pick(d.unit, d.node, decode.CLOSE)) end
end

local function on_unit(m)
  local old = S.units[m.id]
  if m.op == 'remove' then
    if old then
      S.units[m.id] = nil
      S.unit_count = S.unit_count - 1
      if S.dialog and S.dialog.unit == m.id then close_dialog(false) end
      update_music()
    end
    return
  end
  if not old then
    if S.unit_count >= MAX_UNITS then return end
    S.unit_count = S.unit_count + 1
  end
  local u = m
  for _, f in ipairs(decode.UNIT_FLAGS) do u[f] = has(m.flags, f) end
  u.at = S.clock
  local frac = m.hp / m.hp_max
  -- the trail shows recent damage: it stays where the health was, then falls
  if old and old.hp_max == m.hp_max then
    u.trail = math.max(old.trail, frac)
    u.trail_hold = frac < old.hp / old.hp_max and S.clock + 0.5 or old.trail_hold
  else
    u.trail, u.trail_hold = frac, 0
  end
  if old and old.engaged ~= u.engaged and u.prominence >= 3 and u.engaged then
    sound('engage', 0.8)
  end
  S.units[m.id] = u
  if u.trail > frac or u.enrage_s then wake() end
  update_music()
end

local function on_hit(m)
  local u = S.units[m.unit]
  local colors = {
    hit = '#FFFFFF', weak_point = '#FFD24A', blocked = '#8FB8FF', kill = '#FF7A4A',
  }
  oss.burst({
    layer = 'world', x = m.x, y = m.y, image = 'assets/img/spark.png',
    count = m.kind == 'kill' and 28 or m.kind == 'weak_point' and 14 or 6,
    speed = m.kind == 'kill' and { 80, 260 } or { 40, 140 }, life = { 0.2, 0.45 },
    alpha = { 1, 0 }, scale = { 1, 0.3 }, color = colors[m.kind], blend = 'add', drag = 4,
  })
  if m.kind == 'weak_point' then sound('weak', 0.5, m.x, m.y) end
  if not S.look.numbers then return end
  S.number_seq = S.number_seq + 1
  if #S.numbers >= MAX_NUMBERS then table.remove(S.numbers, 1) end
  local text = m.kind == 'blocked' and 'BLOCKED' or tostring(m.amount)
  S.numbers[#S.numbers + 1] = {
    seq = S.number_seq, x = m.x, y = m.y, at = S.clock, text = text,
    kind = m.kind, color = colors[m.kind], unit = u and u.id,
  }
  wake()
end

local function on_telegraph(m)
  if m.shape == 'cancel' then
    S.telegraphs[m.id] = nil
    return
  end
  m.at = S.clock
  S.telegraphs[m.id] = m
  wake()
end

local function on_progress(m, from_preview)
  local old = S.progress
  m.preview = from_preview
  S.progress = m
  if m.gain > 0 then
    S.xp_float = { gain = m.gain, at = S.clock, seq = (S.xp_float and S.xp_float.seq or 0) + 1 }
    if not m.level_up then sound('xp', 0.4) end
    wake()
  end
  if m.level_up then
    S.toast = { level = m.level, at = S.clock }
    sound('levelup', 0.9)
    wake()
  end
  return old
end

local function on_loot(m, from_preview)
  m.at = S.clock
  m.preview = from_preview
  S.loot = m
  sound('loot', 0.8)
  wake()
end

local function on_dialog(m, from_preview)
  if m.op == 'close' then
    if S.dialog and S.dialog.unit == m.unit then S.dialog = nil end
    return
  end
  local was = S.dialog
  S.dialog = m
  m.preview = from_preview
  m.picked = nil
  if not was or was.unit ~= m.unit then sound('dialog', 0.6) end
  wake()
end

local function on_quest(m)
  if m.op == 'clear' then
    S.quest = nil
    return
  end
  m.at = S.clock
  S.quest = m
  wake()
end

local function on_banner(m)
  m.at = S.clock
  S.banner = m
  if m.style == 'boss' then
    sound('boss', 0.9)
  elseif m.style == 'quest' then
    sound('quest', 0.8)
  elseif m.style == 'alert' then
    sound('alert', 0.7)
  end
  wake()
end

local HANDLERS = {
  unit = on_unit, hit = on_hit, telegraph = on_telegraph, progress = on_progress,
  loot = on_loot, dialog = on_dialog, quest = on_quest, banner = on_banner,
  title = function(m) S.titles[m.pid] = m.title end,
  -- the preview's end: what it showed and no message removes
  preview_end = function()
    if S.progress and S.progress.preview then S.progress = nil end
    if S.loot and S.loot.preview then S.loot = nil end
  end,
  state = function(m)
    m.at = S.clock
    S.state = m
    if m.timer and m.timer.running then wake() end
  end,
  point = function(m)
    S.points[#S.points + 1] = { freq = m.freq, delta = m.delta, at = S.clock }
    if #S.points > 8 then table.remove(S.points, 1) end
    wake()
  end,
  marker = function(m)
    if m.kind == 'remove' then S.markers[m.id] = nil else S.markers[m.id] = m end
  end,
  track = function(m)
    if m.state == 'none' then S.track = nil else S.track = m end
  end,
}

-- One decoded message; the preview hands its own here too.
local function handle(m, from_preview)
  local f = HANDLERS[m.msg]
  if f then f(m, from_preview) end
end

function on_ext(payload)
  local m = decode.decode(payload)
  if m then handle(m) end
end

-- The decoder, as a global for the tests: the spec's `decode` result, or
-- nil and the error code.
function decode_payload(payload) return decode.decode(payload) end

-- ---- the step ----------------------------------------------------------------------

local function here()
  local me = oss.me()
  if me and me.x then return me.x, me.y end
  return nil
end

-- Where a unit is in the world, or nil when the pack cannot tell.
local function unit_pos(u, players)
  if not u.pid then return u.x, u.y end
  for _, p in ipairs(players or oss.visible_players()) do
    if p.pid == u.pid and p.x then return p.x, p.y end
  end
  return nil
end

-- A title goes when its player leaves the arena. The stat box's list is the
-- one record of who is in it (it is empty while the box is hidden, and then
-- the titles wait).
local function prune_titles()
  if next(S.titles) == nil then return end
  local list = oss.players and oss.players() or {}
  if #list == 0 then return end
  local here = {}
  for _, p in ipairs(list) do here[p.pid] = true end
  for pid in pairs(S.titles) do
    if not here[pid] then S.titles[pid] = nil end
  end
end

step = function(dt)
  S.clock = S.clock + dt
  local c = S.clock
  preview.step(c, handle)
  for id, t in pairs(S.telegraphs) do
    if c - t.at > (t.ms + t.hold_ms) / 1000 then S.telegraphs[id] = nil end
  end
  local keep = {}
  for _, n in ipairs(S.numbers) do
    if c - n.at < 1.4 then keep[#keep + 1] = n end
  end
  S.numbers = keep
  local pts = {}
  for _, p in ipairs(S.points) do if c - p.at < 1.5 then pts[#pts + 1] = p end end
  S.points = pts
  if S.banner and c - S.banner.at > S.banner.ms / 1000 + 0.6 then S.banner = nil end
  prune_titles()
  if S.xp_float and c - S.xp_float.at > 2.2 then S.xp_float = nil end
  if S.toast and c - S.toast.at > 3.5 then S.toast = nil end
  if S.hint and c > S.hint.until_ then S.hint = nil end
  if S.loot and c - S.loot.at > LOOT_SECS then S.loot = nil end
  if S.state and c - S.state.at > STATE_STALE and not (S.state.timer and S.state.timer.running) then
    S.state = nil
  end
  for _, u in pairs(S.units) do
    local frac = u.hp / u.hp_max
    if u.trail > frac and c >= u.trail_hold then
      u.trail = math.max(frac, u.trail - 0.6 * dt)
    end
  end
  -- the dialogue closes on its own when the player flies away from the unit
  if S.dialog and not S.dialog.preview then
    local u = S.units[S.dialog.unit]
    local mx, my = here()
    local ux, uy
    if u then ux, uy = unit_pos(u) end
    if mx and ux and (mx - ux) ^ 2 + (my - uy) ^ 2 > AWAY * AWAY then close_dialog(false) end
  end
  if not busy() then run_every(SLOW) end
end

-- ---- input -------------------------------------------------------------------------

local function hint(text)
  S.hint = { text = text, until_ = S.clock + 2 }
  wake()
end

-- T: talk to the nearest marked unit in range.
local function talk()
  local mx, my = here()
  if not mx then return end
  local players = oss.visible_players()
  local best, best_d
  for _, u in pairs(S.units) do
    if u.marker ~= 'none' and not u.defeated and u.prominence >= 1 then
      local ux, uy = unit_pos(u, players)
      if ux then
        local d = (ux - mx) ^ 2 + (uy - my) ^ 2
        if d <= TALK_RANGE * TALK_RANGE and (not best_d or d < best_d) then best, best_d = u, d end
      end
    end
  end
  if not best then
    hint('No one to talk to nearby')
    return
  end
  if preview.running() then
    preview.talk(best.id, handle)
    return
  end
  oss.send(decode.pick(best.id, nil, decode.OPEN))
end

-- Answer the open dialogue with option `k` (1-6), when it is offered.
local function answer(k)
  local d = S.dialog
  if not d then return false end
  if #d.options == 0 then
    close_dialog(true)
    return true
  end
  local o = d.options[k]
  if not o then return false end
  if not o.enabled then
    hint(o.reason and o.reason ~= '' and ('Not yet: ' .. o.reason) or 'Not available')
    return true
  end
  d.picked = k
  if d.preview then
    preview.pick(d.unit, d.node, k - 1, handle)
  else
    oss.send(decode.pick(d.unit, d.node, k - 1))
  end
  return true
end

function on_ui_event(ev)
  if ev.kind == 'key' and ev.down then
    if ev.key == S.talk_key then
      talk()
    elseif ev.key == S.preview_key then
      preview.start(S.clock, handle, here)
      wake()
    else
      local k = tonumber(ev.key)
      if k and k >= 1 and k <= 6 then answer(k) end
    end
  elseif ev.kind == 'pick' and ev.id == 'dialog-options' then
    answer(ev.index)
  elseif ev.kind == 'close' and ev.id == 'dialog' then
    close_dialog(true)
  elseif ev.kind == 'close' and ev.id == 'loot' then
    S.loot = nil
  end
end

-- ---- lifecycle ---------------------------------------------------------------------

local function forget()
  S.units, S.unit_count = {}, 0
  S.telegraphs, S.numbers, S.points = {}, {}, {}
  S.banner, S.state, S.markers, S.track = nil, nil, {}, nil
  S.loot, S.dialog, S.quest, S.titles = nil, nil, nil, {}
  preview.stop()
  update_music()
end

function on_arena_enter() forget() end
function on_arena_leave() forget() end

function on_settings()
  if not look.client_has_look() then
    S.look = look.current()
    update_music()
  end
end

function on_look()
  S.look = look.current()
  update_music()
end

function on_load()
  S.look = look.current()
  if oss.bind_menu_key and oss.bind_menu_key('T') then
    S.talk_key = 'T'
  else
    for _, k in ipairs({ 'F8', 'F7', 'F6' }) do
      if oss.bind_key(k) then S.talk_key = k break end
    end
  end
  for _, k in ipairs({ 'F9', 'F10', 'F11' }) do
    if k ~= S.talk_key and oss.bind_key(k) then S.preview_key = k break end
  end
  run_every(SLOW)
end

-- ---- drawing -----------------------------------------------------------------------

function on_draw_under(g) world.under(g, S) end
function on_draw_world(g) world.over(g, S) end
function on_draw_hud(ui) hud.draw(ui, S, place) end

-- For the tests: the pack's state, read only.
function npc_hud_state() return S end
