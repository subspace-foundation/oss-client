-- foundation.hold-base-hud: the HUD for hold the base (oss-server's
-- `hold-base` module, and any mode where teams race to hold one place for
-- a number of seconds). API 2.
--
-- The server decides everything; this pack only draws and plays what it
-- sends in game-hud DATA messages (spec page `game-hud`, 0.2.0):
--
-- - at the top, from HUD_STATE: the phase, the round, the clock and the
--   objective;
-- - under it a bar for each team in the state (up to 8), its seconds held
--   against the seconds to win, your team in your colour. The seconds to
--   win are the first number in the objective ("Hold the base: 60 seconds
--   to win"); without one, the bars are scaled to the leader;
-- - the base's state. A `zone` marker for the base, if the zone sends one,
--   says it: held by its `freq`, `contested`, or empty (no freq). Without
--   one the pack works it out from HUD_STATE, which the module sends every
--   second while a team's seconds go up: the team whose seconds rose holds
--   it, and when none rose it is NOT HELD (contested or empty: the state
--   can't tell which);
-- - the base in the world, and an arrow at the screen's edge toward it when
--   it is off screen, when there is a marker;
-- - banners from HUD_BANNER.
--
-- Sounds: your team takes the base, another takes it from yours, a tick
-- each second while a team is within 5 seconds of winning, and a win or a
-- loss when the round ends.
--
-- A key (the first free of F9, F10 and F11) plays a short preview from
-- made-up messages, to see it all without a server.
--
-- Layouts (pack-format 0.4.0, named in manifest.toml): the zone picks one
-- with the feature's pack choice `layout`, which it stores in the pack's
-- settings as `feature.layout` (pack-settings 0.2.0, "Zone keys"); anything
-- else, no settings, or a client without settings draws the first.
-- - classic: the panel at the top (phase, clock, objective), the base's
--   state and a bar for each team under it;
-- - minimal: one line in the top right corner: the clock, the base's state
--   in a word, and each team's seconds in its colour (up to four);
-- - big-score: each team's seconds large at the top middle (up to four),
--   and under them the phase and the clock, the base's state and the
--   objective.
-- Every layout draws the base in the world, the edge arrow and banners.

local FONT = 'assets/fonts/display.png'
local ADV = 11             -- the display font's advance
local IMG = 'assets/img/'

local MINE = '#ffcf4a'     -- your team
-- the other teams, by freq: distinct, and none close to yours
local TEAM_COLOURS = { '#5ea8ff', '#ff6b8b', '#62e0a0', '#c38bff', '#ff9a4a', '#4ad8e8', '#e8e070', '#b0b8c8' }
local NEUTRAL = '#c8d0e0'
local RED = '#ff5a5a'
local AMBER = '#ffa040'
local LIGHT = '#e8ecf6'
local DIM = '#8a93a8'
local STALE = 15           -- seconds without HUD_STATE before it is dropped
local QUIET = 1.6          -- seconds without a rise before the base counts as not held
local CLOSE = 5            -- seconds from winning when the tick starts
local NONE = 0xFFFF

local PHASES = { [0] = 'none', 'warmup', 'playing', 'over' }
local STATES = { [0] = 'idle', 'moving', 'contested', 'returning' }
local KINDS = { [0] = 'remove', 'object', 'zone', 'waypoint' }
local STYLES = { [0] = 'info', 'win', 'alert' }

local KEY
local CLOCK = 0

local STATE          -- the last HUD_STATE, with `at` = CLOCK when it came
local BANNER         -- { text, style, freq, ends }
local BASE           -- the base's zone marker, or nil
local HOLDER         -- worked out from HUD_STATE: the freq that last gained a second
local ROSE_AT        -- CLOCK it last gained one
local LAST_HOLDER    -- the base's holder as last sounded (a freq, or false)
local SOUNDED = -10  -- CLOCK a win or loss last played

local PREVIEW        -- the preview's queued messages: { at, payload }

-- The layouts, in manifest.toml's order: the first is the default.
local LAYOUTS = { 'classic', 'minimal', 'big-score' }
local LAYOUT = LAYOUTS[1]

-- The layout the zone picked: its `feature.layout` setting when it names one
-- of LAYOUTS, otherwise the first. A bare `layout` key is not the zone's pick.
-- A client without `oss.settings` (before API 2's pack settings) gets the first.
local function read_layout()
  local s = type(oss.settings) == 'function' and oss.settings() or nil
  local want = type(s) == 'table' and s['feature.layout'] or nil
  LAYOUT = LAYOUTS[1]
  for _, id in ipairs(LAYOUTS) do
    if id == want then LAYOUT = id end
  end
end

-- The layout being drawn. A global, so the tests can check it.
function layout() return LAYOUT end

-- The zone's pack settings came or changed.
function on_settings() read_layout() end

-- ---- decoding (game-hud 0.2.0) -----------------------------------------------------

local function u8(s, i) return s:byte(i) end
local function u16(s, i)
  local a, b = s:byte(i, i + 1)
  return a + b * 256
end
local function u32(s, i)
  local a, b, c, d = s:byte(i, i + 3)
  return a + b * 256 + c * 65536 + d * 16777216
end
local function i32(s, i)
  local v = u32(s, i)
  return v >= 2147483648 and v - 4294967296 or v
end

local function freq_ok(f, none_ok)
  return f <= 9999 or (none_ok and f == NONE)
end

-- Whether the bytes are valid UTF-8 (the sandbox has no utf8 library).
local function text_ok(t)
  local i, n = 1, #t
  while i <= n do
    local c = t:byte(i)
    local more, low, high = 0, 0x80, 0xBF
    if c < 0x80 then
      more = 0
    elseif c >= 0xC2 and c <= 0xDF then
      more = 1
    elseif c >= 0xE0 and c <= 0xEF then
      more = 2
      if c == 0xE0 then low = 0xA0 elseif c == 0xED then high = 0x9F end
    elseif c >= 0xF0 and c <= 0xF4 then
      more = 3
      if c == 0xF0 then low = 0x90 elseif c == 0xF4 then high = 0x8F end
    else
      return false
    end
    for k = 1, more do
      local d = t:byte(i + k)
      if not d then return false end
      if k == 1 then
        if d < low or d > high then return false end
      elseif d < 0x80 or d > 0xBF then
        return false
      end
    end
    i = i + 1 + more
  end
  return true
end

-- The angle of (x, y) from the x axis, in radians.
local function atan2(y, x)
  if x > 0 then return math.atan(y / x) end
  if x < 0 then return math.atan(y / x) + (y >= 0 and math.pi or -math.pi) end
  if y > 0 then return math.pi / 2 end
  if y < 0 then return -math.pi / 2 end
  return 0
end

local function decode_state(p)
  if #p < 11 then return end
  local phase, flags, len = u8(p, 2), u8(p, 9), u8(p, 10)
  if phase > 3 or flags > 7 or len > 64 then return end
  local timer = flags % 2 == 1
  if not timer and flags ~= 0 then return end
  local ms = u32(p, 5)
  if not timer and ms ~= 0 then return end
  if #p < 11 + len or not text_ok(p:sub(11, 10 + len)) then return end
  local count = u8(p, 11 + len)
  if count > 8 or #p < 11 + len + 6 * count then return end
  local rows, seen = {}, {}
  for r = 0, count - 1 do
    local at = 12 + len + 6 * r
    local f, score = u16(p, at), i32(p, at + 2)
    if not freq_ok(f) or seen[f] then return end
    -- highest score first, and equal scores by freq, lowest first
    local prev = rows[#rows]
    if prev and (score > prev.score or (score == prev.score and f < prev.freq)) then return end
    seen[f] = true
    rows[#rows + 1] = { freq = f, score = score }
  end
  local objective = p:sub(11, 10 + len)
  return {
    phase = PHASES[phase],
    round = u16(p, 3),
    ms = ms,
    timer = timer,
    running = flags % 4 >= 2,
    up = flags >= 4,
    objective = objective,
    goal = tonumber(objective:match('%d+')),
    rows = rows,
    at = CLOCK,
  }
end

local function decode_banner(p)
  if #p < 7 then return end
  local style, f, ms, len = u8(p, 2), u16(p, 3), u16(p, 5), u8(p, 7)
  if style > 2 or not freq_ok(f, true) or ms < 100 or ms > 60000 then return end
  if len < 1 or len > 64 or #p < 7 + len or not text_ok(p:sub(8, 7 + len)) then return end
  return { style = STYLES[style], freq = f ~= NONE and f or nil, ms = ms, text = p:sub(8, 7 + len) }
end

local function decode_marker(p)
  if #p < 12 then return end
  local id, kind, f = u8(p, 2), u8(p, 3), u16(p, 4)
  if id > 15 or kind > 3 then return end
  if kind == 0 then return { id = id, kind = 'remove' } end
  local x, y, st, r = u16(p, 6), u16(p, 8), u8(p, 10), u16(p, 11)
  if not freq_ok(f, true) or x > 16383 or y > 16383 or st > 3 or r > 16383 then return end
  return { id = id, kind = KINDS[kind], freq = f ~= NONE and f or nil, x = x, y = y,
           state = STATES[st], radius = r }
end

-- ---- teams ---------------------------------------------------------------------------

local function my_freq()
  local m = oss.me()
  return m and m.freq
end

local function team_hex(freq)
  if freq == nil then return NEUTRAL end
  if freq == my_freq() then return MINE end
  return TEAM_COLOURS[freq % #TEAM_COLOURS + 1]
end

local function team_name(freq)
  if freq == my_freq() then return 'YOUR TEAM' end
  return 'FREQ ' .. freq
end

-- The base now: a freq holding it, 'contested', 'empty', 'not held', or nil
-- when there is nothing to say (no round in play).
local function base_state()
  if BASE then
    if BASE.state == 'contested' then return 'contested' end
    return BASE.freq or 'empty'
  end
  if not (STATE and STATE.phase == 'playing') then return nil end
  if HOLDER and ROSE_AT and CLOCK - ROSE_AT <= QUIET then return HOLDER end
  return 'not held'
end

-- ---- what changes make sounds ----------------------------------------------------

local function play(name, volume)
  oss.sound('sounds/' .. name .. '.wav', { volume = volume or 0.8 })
end

-- Sounds a change of holder: yours took it, or someone took it from yours.
local function holder_changed()
  local now = base_state()
  local holder = type(now) == 'number' and now or false
  if holder == LAST_HOLDER then return end
  local me = my_freq()
  if holder and holder == me then
    play('hold', 0.8)
  elseif LAST_HOLDER and LAST_HOLDER == me and holder then
    play('lost', 0.85)
  end
  LAST_HOLDER = holder
end

local function result_sound(won)
  if CLOCK - SOUNDED < 2 then return end
  SOUNDED = CLOCK
  play(won and 'win' or 'lose', 0.9)
end

local function score_of(s, freq)
  for _, r in ipairs(s.rows) do
    if r.freq == freq then return r.score end
  end
  return nil
end

local function set_state(s)
  local old = STATE
  STATE = s
  if old and old.round ~= s.round then
    HOLDER, ROSE_AT = nil, nil
  end
  if s.phase == 'playing' then
    -- the team whose seconds rose holds the base
    for _, r in ipairs(s.rows) do
      local before = old and old.round == s.round and score_of(old, r.freq) or 0
      if r.score > before then
        HOLDER, ROSE_AT = r.freq, CLOCK
      end
    end
    -- the tick while a team is close to winning
    local top = s.rows[1]
    if s.goal and top and top.score < s.goal and s.goal - top.score <= CLOSE
        and not (old and old.round == s.round and score_of(old, top.freq) == top.score) then
      play('tick', top.freq == my_freq() and 0.7 or 0.5)
    end
  end
  holder_changed()
  -- the round ends: a win or a loss for a team in the state; a draw, or a
  -- round you didn't play in, plays nothing
  if s.phase == 'over' and old and old.phase == 'playing' then
    local me, mine, best = my_freq(), nil, nil
    for _, r in ipairs(s.rows) do
      if r.freq == me then mine = r.score elseif best == nil or r.score > best then best = r.score end
    end
    if mine and mine ~= (best or 0) then result_sound(mine > (best or 0)) end
  end
end

local function set_banner(b)
  BANNER = { text = b.text, style = b.style, freq = b.freq, ends = CLOCK + b.ms / 1000 }
  if b.style == 'win' and b.freq ~= nil and score_of(STATE or { rows = {} }, my_freq()) then
    result_sound(b.freq == my_freq())
  end
end

local function set_marker(m)
  if m.kind == 'remove' then
    if BASE and BASE.id == m.id then BASE = nil end
  elseif m.kind == 'zone' then
    BASE = m
  end
  holder_changed()
end

function on_ext(payload)
  local t = payload:byte(1)
  if t == 0x01 then
    local s = decode_state(payload)
    if s then set_state(s) end
  elseif t == 0x02 then
    local b = decode_banner(payload)
    if b then set_banner(b) end
  elseif t == 0x04 then
    local m = decode_marker(payload)
    if m then set_marker(m) end
  end
end

local function forget()
  STATE, BANNER, BASE = nil, nil, nil
  HOLDER, ROSE_AT, LAST_HOLDER = nil, nil, nil
end

-- A new arena starts clean.
function on_arena_enter(name)
  forget()
end

-- ---- the preview -----------------------------------------------------------------

local function enc16(v) return string.char(v % 256, math.floor(v / 256) % 256) end
local function enc32(v) return enc16(v % 65536) .. enc16(math.floor(v / 65536)) end

-- held: { [freq] = seconds }; rows go highest first, then by freq
local function state_msg(phase, round, ms, flags, objective, held)
  local rows = {}
  for f, v in pairs(held) do rows[#rows + 1] = { f, v } end
  table.sort(rows, function(a, b)
    if a[2] ~= b[2] then return a[2] > b[2] end
    return a[1] < b[1]
  end)
  local s = string.char(1, phase) .. enc16(round) .. enc32(ms) .. string.char(flags, #objective)
    .. objective .. string.char(#rows)
  for _, r in ipairs(rows) do s = s .. enc16(r[1]) .. enc32(r[2]) end
  return s
end

local function banner_msg(style, freq, ms, text)
  return string.char(2, style) .. enc16(freq) .. enc16(ms) .. string.char(#text) .. text
end

local function start_preview()
  local m = oss.me()
  local mine = (m and m.freq) or 0
  local other = mine == 1 and 2 or 1
  local goal = 12
  local obj = 'Hold the base: ' .. goal .. ' seconds to win'
  PREVIEW = {}
  local function at(t, p) PREVIEW[#PREVIEW + 1] = { at = CLOCK + t, payload = p } end
  local held = { [mine] = 0, [other] = 0 }
  local function snapshot()
    local copy = {}
    for f, v in pairs(held) do if v > 0 then copy[f] = v end end
    return copy
  end
  at(0, state_msg(2, 1, 30000, 3, obj, {}))
  at(0, banner_msg(0, NONE, 2500, 'Preview: hold the base'))
  -- the other team holds it for 4 seconds, then yours for 3, then it is
  -- fought over, then yours holds it to the end
  local plan = { other, other, other, other, mine, mine, mine, false, false }
  for _ = 1, goal do plan[#plan + 1] = mine end
  local t = 1
  for _, who in ipairs(plan) do
    if who then held[who] = held[who] + 1 end
    at(t, state_msg(2, 1, math.max(0, 30000 - t * 1000), 3, obj, snapshot()))
    if held[mine] >= goal then break end
    t = t + 1
  end
  at(t, state_msg(3, 1, 0, 0, 'Round over', snapshot()))
  at(t, banner_msg(1, mine, 3000, 'Your team wins the preview'))
  at(t + 3.5, state_msg(0, 0, 0, 0, '', {}))
end

function on_load()
  for _, k in ipairs({ 'F9', 'F10', 'F11' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  print('Hold Base HUD: ' .. (KEY and (KEY .. ' plays a preview') or 'no free key for the preview'))
  read_layout()
end

function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == KEY and ev.down then
    start_preview()
  end
end

-- ---- each tick -------------------------------------------------------------------

function on_tick(dt)
  CLOCK = CLOCK + dt
  if PREVIEW then
    local left = {}
    for _, q in ipairs(PREVIEW) do
      if CLOCK >= q.at then on_ext(q.payload) else left[#left + 1] = q end
    end
    PREVIEW = #left > 0 and left or nil
  end
  if STATE and CLOCK - STATE.at > STALE then
    STATE = nil
    HOLDER, ROSE_AT = nil, nil
  end
  holder_changed()  -- the base goes quiet without a message
  if BANNER and CLOCK >= BANNER.ends then BANNER = nil end
end

-- ---- drawing ---------------------------------------------------------------------

local function state_colour(st)
  if st == 'contested' then return RED end
  if type(st) == 'number' then return team_hex(st) end
  return DIM
end

function on_draw_world(g)
  local b = BASE
  if not b then return end
  local st = base_state()
  local colour = state_colour(st)
  local r = math.max(b.radius, 48)
  g.image(IMG .. 'ring.png', b.x - r, b.y - r, 2 * r, 2 * r, {
    key = 'ring', blend = 'add', tint = colour, alpha = 0.6,
    spin = type(st) == 'number' and 0.8 or 0.2,
    pulse = st == 'contested' and { rate = 3, alpha = 0.4 } or nil,
  })
  g.image(IMG .. 'glow.png', b.x - r, b.y - r, 2 * r, 2 * r, {
    key = 'glow', blend = 'add', tint = colour, alpha = type(st) == 'number' and 0.3 or 0.12,
  })
  g.image(IMG .. 'base.png', b.x - 16, b.y - 16, 32, 32, { key = 'base', tint = colour })
end

local function clock_text()
  if not (STATE and STATE.timer) then return nil end
  local ms = STATE.ms
  if STATE.running then
    local gone = (CLOCK - STATE.at) * 1000
    ms = STATE.up and ms + gone or math.max(0, ms - gone)
  end
  local s = math.ceil(ms / 1000)
  return string.format('%d:%02d', math.floor(s / 60), s % 60), s
end

local function phase_text()
  if STATE.phase == 'warmup' then return 'WARMUP' end
  if STATE.phase == 'over' then return 'ROUND OVER' end
  return STATE.round > 0 and ('ROUND ' .. STATE.round) or ''
end

local function draw_top(ui)
  local w, h = 400, 74
  local x = math.floor((ui.width - w) / 2)
  local y = 8
  ui.image(IMG .. 'panel.png', x, y, w, h)
  ui.text(x + 14, y + 10, phase_text(), { font = FONT, font_advance = ADV, color = LIGHT })
  local clock, secs = clock_text()
  if clock then
    ui.text(x + w / 2, y + 8, clock, {
      font = FONT, font_advance = ADV, scale = 2, align = 'center',
      color = secs <= 10 and STATE.running and RED or LIGHT,
    })
  end
  if STATE.objective ~= '' then
    ui.text(x + w / 2, y + 46, STATE.objective, { align = 'center', color = 'white' })
  end
  return y + h
end

-- What the base line says.
local function base_text(st)
  if st == nil then return nil end
  if st == 'contested' then return 'BASE CONTESTED' end
  if st == 'empty' then return 'BASE EMPTY' end
  if st == 'not held' then return 'BASE NOT HELD' end
  return 'HELD BY ' .. team_name(st)
end

local function draw_base_line(ui, top)
  local st = base_state()
  local text = base_text(st)
  if not text then return top end
  local y = top + 6
  ui.text(ui.width / 2, y, text, {
    font = FONT, font_advance = ADV, align = 'center', color = state_colour(st),
    key = 'base', pulse = st == 'contested' and { rate = 2, alpha = 0.4 } or nil,
  })
  return y + 18
end

-- The bars, from `top`; returns how far down they reach.
local function draw_bars(ui, top)
  if not STATE then return top end
  local rows = STATE.rows
  if #rows == 0 then return top end
  local goal = STATE.goal or math.max(1, rows[1].score)
  local holder = base_state()
  local w, h, gap = 240, 14, 6
  local x = math.floor((ui.width - w) / 2) + 40
  local y = top + 4
  for i, r in ipairs(rows) do
    local ry = y + (i - 1) * (h + gap)
    local team = team_hex(r.freq)
    ui.text(x - 10, ry, team_name(r.freq), {
      font = FONT, font_advance = ADV, align = 'right', color = team, scale = 0.75,
    })
    ui.image(IMG .. 'bar.png', x, ry, w, h)
    local fw = math.floor((w - 6) * math.max(0, math.min(1, r.score / goal)))
    if fw > 0 then
      ui.image(IMG .. 'fill.png', x + 3, ry + 3, fw, h - 6, {
        tint = team, key = 'fill' .. r.freq, ease = 0.15,
        pulse = holder == r.freq and { rate = 1.5, alpha = 0.3 } or nil,
      })
    end
    local label = STATE.goal and (r.score .. '/' .. STATE.goal) or tostring(r.score)
    ui.text(x + w + 8, ry, label, { color = holder == r.freq and team or LIGHT })
  end
  return y + #rows * (h + gap) - gap
end

-- An arrow at the edge of the screen toward the base when it is off screen.
local function draw_arrow(ui)
  local b = BASE
  if not b then return end
  local margin = 30
  local sx, sy = ui.from_world(b.x, b.y)
  if sx >= margin and sx <= ui.width - margin and sy >= margin and sy <= ui.height - margin then
    return
  end
  local cx, cy = ui.width / 2, ui.height / 2
  local dx, dy = sx - cx, sy - cy
  local k = math.min((cx - margin) / math.max(1e-6, math.abs(dx)),
                     (cy - margin) / math.max(1e-6, math.abs(dy)))
  ui.image(IMG .. 'arrow.png', cx + dx * k - 14, cy + dy * k - 14, 28, 28, {
    tint = state_colour(base_state()), rotate = atan2(dx, -dy),
  })
end

local BANNER_COLOURS = { info = LIGHT, alert = AMBER }

-- The banner, at 250 or, when the layout reaches further down (classic with
-- many teams), 12 below what it drew (`below`).
local function draw_banner(ui, below)
  local b = BANNER
  local w = math.max(220, ui.text_width(b.text) + 48)
  local x = math.floor((ui.width - w) / 2)
  local y = math.max(250, below + 12)
  local colour = b.style == 'win' and team_hex(b.freq) or BANNER_COLOURS[b.style]
  ui.image(IMG .. 'banner.png', x, y, w, 40, { key = 'banner', from = { y = y - 20, alpha = 0 } })
  ui.text(ui.width / 2, y + 12, b.text, { align = 'center', color = colour })
end

-- The base's state in a word, for the minimal layout.
local function base_word(st)
  if st == nil then return nil end
  if st == 'contested' then return 'CONTESTED' end
  if st == 'empty' then return 'EMPTY' end
  if st == 'not held' then return 'NOT HELD' end
  return st == my_freq() and 'YOURS' or ('FREQ ' .. st)
end

-- A team's seconds as the layouts show them: "12/60" against a goal.
local function seconds_text(r)
  return STATE.goal and (r.score .. '/' .. STATE.goal) or tostring(r.score)
end

local MOST = 4 -- teams the minimal and big-score layouts show, the leaders

-- minimal: one line in the top right corner, right to left: each team's
-- seconds in its colour (the leaders, up to four), the base's state in a
-- word, and the clock. Returns how far down it reaches.
local function draw_minimal(ui)
  local rx, y = ui.width - 12, 10
  local holder = base_state()
  if STATE and STATE.phase ~= 'none' then
    for i = math.min(#STATE.rows, MOST), 1, -1 do
      local r = STATE.rows[i]
      local t = seconds_text(r)
      ui.text(rx, y, t, { align = 'right', color = team_hex(r.freq),
        pulse = holder == r.freq and { rate = 1.5, alpha = 0.3 } or nil })
      rx = rx - ui.text_width(t) - 10
    end
  end
  local word = base_word(holder)
  if word then
    ui.text(rx, y, word, { font = FONT, font_advance = ADV, align = 'right', color = state_colour(holder),
      key = 'base', pulse = holder == 'contested' and { rate = 2, alpha = 0.4 } or nil })
    rx = rx - #word * ADV - 12
  end
  if STATE and STATE.phase ~= 'none' then
    local clock, secs = clock_text()
    if clock then
      ui.text(rx, y, clock, { font = FONT, font_advance = ADV, align = 'right',
        color = secs <= 10 and STATE.running and RED or LIGHT })
    end
  end
  return y + 16
end

-- big-score: each team's seconds large at the top middle (the leaders, up to
-- four, between dim dashes), then the phase and the clock, the base's state,
-- and the objective. Returns how far down it reaches.
local function draw_big_score(ui)
  local y = 10
  if STATE and STATE.phase ~= 'none' then
    local parts = {}
    for i = 1, math.min(#STATE.rows, MOST) do
      if i > 1 then parts[#parts + 1] = { text = ' - ', color = DIM } end
      local r = STATE.rows[i]
      parts[#parts + 1] = { text = tostring(r.score), color = team_hex(r.freq) }
    end
    if #parts > 0 then
      local scale = 3
      local w = 0
      for _, p in ipairs(parts) do w = w + #p.text * ADV * scale end
      local x = math.floor((ui.width - w) / 2)
      for _, p in ipairs(parts) do
        ui.text(x, y, p.text, { font = FONT, font_advance = ADV, scale = scale, color = p.color })
        x = x + #p.text * ADV * scale
      end
      y = y + 54
    end
    local line = phase_text()
    local clock, secs = clock_text()
    if clock then line = line ~= '' and (line .. '  ' .. clock) or clock end
    if STATE.goal then line = line ~= '' and (line .. '  TO ' .. STATE.goal) or ('TO ' .. STATE.goal) end
    if line ~= '' then
      ui.text(ui.width / 2, y, line, { font = FONT, font_advance = ADV, align = 'center',
        color = clock and secs <= 10 and STATE.running and RED or LIGHT })
      y = y + 20
    end
  end
  y = draw_base_line(ui, y - 6)
  if STATE and STATE.phase ~= 'none' and STATE.objective ~= '' then
    ui.text(ui.width / 2, y + 2, STATE.objective, { align = 'center', color = 'white' })
    y = y + 18
  end
  return y
end

function on_draw_hud(ui)
  local below = 8
  if LAYOUT == 'minimal' then
    below = draw_minimal(ui)
  elseif LAYOUT == 'big-score' then
    below = draw_big_score(ui)
  else
    if STATE and STATE.phase ~= 'none' then
      below = draw_top(ui)
      below = draw_base_line(ui, below)
      below = draw_bars(ui, below)
    elseif BASE then
      below = draw_base_line(ui, below)
    end
  end
  draw_arrow(ui)
  if BANNER then draw_banner(ui, below) end
end
