-- foundation.ctf-hud: the HUD for capture the flag (oss-server's `ctf`
-- module, and any mode that marks its flags the same way). API 2.
--
-- The server decides everything; this pack only draws and plays what it
-- sends in game-hud DATA messages (spec page `game-hud`, 0.2.0):
--
-- - each flag is an `object` marker in its team's colour: `idle` is at
--   home, `moving` is carried, `returning` is dropped and waiting to go
--   home, `contested` is fought over;
-- - at the top, from HUD_STATE: the phase, the round, the clock, the
--   objective, and the captures, yours first;
-- - under it a row for each flag: HOME, TAKEN BY <name> or DROPPED. The
--   marker has no carrier, so the carrier is the player the client shows
--   nearest to the carried flag (YOU when it is you), kept while it stays
--   carried;
-- - in the world: each flag, with a ring turning around a carried one and a
--   pulse on a dropped one, and an arrow at the edge of the screen toward a
--   flag that is off it and away from home;
-- - banners from HUD_BANNER.
--
-- Sounds: your team takes the other flag, the other team takes yours, a
-- flag goes home, a capture (HUD_POINT), and a win or a loss when the round
-- ends.
--
-- A key (the first free of F9, F10 and F11) plays a short preview from
-- made-up messages, to see it all without a server.
--
-- Layouts (pack-format 0.4.0, named in manifest.toml): the zone picks one
-- with the feature's pack choice `layout`, which it stores in the pack's
-- settings as `feature.layout` (pack-settings 0.2.0, "Zone keys"); anything
-- else, or no settings, draws the first.
-- - classic: the panel at the top (phase, clock, captures, objective) and a
--   row for each flag under it;
-- - minimal: one small line in the top right corner, the clock and the
--   captures, and a small flag for each that says only when it is away;
-- - big-score: the captures large at the top middle, the clock under them,
--   and the flags' rows at the bottom of the screen.
-- Every layout draws the flags in the world, the edge arrows and banners.

local FONT = 'assets/fonts/display.png'
local ADV = 11             -- the display font's advance
local IMG = 'assets/img/'

local MINE = '#ffcf4a'     -- your team
local OTHERS = '#5ea8ff'   -- the other team
local NEUTRAL = '#c8d0e0'  -- a flag of no team, or a team when you are on neither
local RED = '#ff5a5a'
local AMBER = '#ffa040'
local LIGHT = '#e8ecf6'
local STALE = 15           -- seconds without HUD_STATE before it is dropped
local NEAR = 48            -- pixels: how close a player is to a carried flag to carry it
local NONE = 0xFFFF

local PHASES = { [0] = 'none', 'warmup', 'playing', 'over' }
local STATES = { [0] = 'idle', 'moving', 'contested', 'returning' }
local KINDS = { [0] = 'remove', 'object', 'zone', 'waypoint' }
local STYLES = { [0] = 'info', 'win', 'alert' }

local KEY
local CLOCK = 0

local STATE          -- the last HUD_STATE, with `at` = CLOCK when it came
local BANNER         -- { text, style, freq, ends }
local FLAGS = {}     -- marker id -> flag marker, with `carrier` (a name) while carried
local SOUNDED = -10  -- CLOCK a win or loss last played

local PREVIEW        -- the preview's queued messages: { at, payload }

-- The layouts, in manifest.toml's order: the first is the default.
local LAYOUTS = { 'classic', 'minimal', 'big-score' }

-- The layout to draw: the zone's `feature.layout` setting when it names one
-- of LAYOUTS, otherwise the first. A bare `layout` key is not the zone's pick
-- and is ignored. A global, so the tests can check it.
function layout()
  local s = oss.settings()
  local want = s and s['feature.layout']
  for _, id in ipairs(LAYOUTS) do
    if id == want then return id end
  end
  return LAYOUTS[1]
end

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
local function i16(s, i)
  local v = u16(s, i)
  return v >= 32768 and v - 65536 or v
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
  return {
    phase = PHASES[phase],
    round = u16(p, 3),
    ms = ms,
    timer = timer,
    running = flags % 4 >= 2,
    up = flags >= 4,
    objective = p:sub(11, 10 + len),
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

local function decode_point(p)
  if #p < 7 then return end
  local f, delta, pid = u16(p, 2), i16(p, 4), u16(p, 6)
  if not freq_ok(f) or delta == 0 then return end
  return { freq = f, delta = delta, pid = pid ~= NONE and pid or nil }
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

local function me()
  return oss.me()
end

local function my_freq()
  local m = me()
  return m and m.freq
end

-- Whether you play for one of the teams the game shows (a flag's or a score's).
local function playing_side()
  local f = my_freq()
  if f == nil then return false end
  for _, m in pairs(FLAGS) do
    if m.freq == f then return true end
  end
  if STATE then
    for _, r in ipairs(STATE.rows) do
      if r.freq == f then return true end
    end
  end
  return false
end

local function team_hex(freq)
  if freq == nil then return NEUTRAL end
  local f = my_freq()
  if freq == f then return MINE end
  return playing_side() and OTHERS or NEUTRAL
end

-- The name of the player the client shows nearest to (x, y), within NEAR;
-- 'YOU' for yourself.
local function carrier_near(x, y)
  local mine = me()
  local best, best_d
  for _, p in ipairs(oss.visible_players() or {}) do
    if p.x and p.y and p.ship ~= 8 then
      local dx, dy = p.x - x, p.y - y
      local d = dx * dx + dy * dy
      if d <= NEAR * NEAR and (not best_d or d < best_d) then
        best, best_d = p, d
      end
    end
  end
  if not best then return nil end
  if mine and best.pid == mine.pid then return 'YOU' end
  return best.name
end

-- ---- what changes make sounds ----------------------------------------------------

local function play(name, volume)
  oss.sound('sounds/' .. name .. '.wav', { volume = volume or 0.8 })
end

local function set_marker(m)
  if m.kind == 'remove' then
    FLAGS[m.id] = nil
    return
  end
  if m.kind ~= 'object' then return end  -- a flag is an object; anything else isn't drawn
  local old = FLAGS[m.id]
  local was = old and old.state
  if m.state == 'moving' then
    -- carried: by whom stays known while it stays carried
    m.carrier = carrier_near(m.x, m.y) or (was == 'moving' and old.carrier) or nil
    if was ~= 'moving' then
      local f = my_freq()
      if m.freq ~= nil and m.freq == f then
        play('taken', 0.85)
      elseif playing_side() then
        play('grab', 0.8)
      end
    end
  elseif m.state == 'idle' and old and was ~= 'idle' and (old.x ~= m.x or old.y ~= m.y) then
    -- back at home, from a carrier or the ground (a capture sounds as one)
    if was == 'returning' then play('returned', 0.7) end
  end
  FLAGS[m.id] = m
end

local function result_sound(won)
  if CLOCK - SOUNDED < 2 then return end
  SOUNDED = CLOCK
  play(won and 'win' or 'lose', 0.9)
end

local function set_state(s)
  local old = STATE
  STATE = s
  -- the round ends: a win, a loss, or for a draw (or one you don't play in) nothing
  if s.phase == 'over' and old and old.phase == 'playing' and playing_side() then
    local f, mine, best = my_freq(), nil, nil
    for _, r in ipairs(s.rows) do
      if r.freq == f then mine = r.score elseif best == nil or r.score > best then best = r.score end
    end
    if mine and best and mine ~= best then result_sound(mine > best) end
  end
end

local function set_banner(b)
  BANNER = { text = b.text, style = b.style, freq = b.freq, ends = CLOCK + b.ms / 1000 }
  if b.style == 'win' and b.freq ~= nil and playing_side() then
    result_sound(b.freq == my_freq())
  end
end

local function set_point(pt)
  if pt.delta > 0 then
    play('capture', pt.freq == my_freq() and 0.9 or 0.55)
  end
end

function on_ext(payload)
  local t = payload:byte(1)
  if t == 0x01 then
    local s = decode_state(payload)
    if s then set_state(s) end
  elseif t == 0x02 then
    local b = decode_banner(payload)
    if b then set_banner(b) end
  elseif t == 0x03 then
    local pt = decode_point(payload)
    if pt then set_point(pt) end
  elseif t == 0x04 then
    local m = decode_marker(payload)
    if m then set_marker(m) end
  end
end

local function forget()
  STATE, BANNER = nil, nil
  FLAGS = {}
end

-- Markers belong to the arena's game: a new arena starts clean.
function on_arena_enter(name)
  forget()
end

-- ---- the preview -----------------------------------------------------------------

local function enc16(v) return string.char(v % 256, math.floor(v / 256) % 256) end
local function enc32(v) return enc16(v % 65536) .. enc16(math.floor(v / 65536)) end

-- rows: { {freq, score}, ... } highest first
local function state_msg(phase, round, ms, flags, objective, rows)
  local s = string.char(1, phase) .. enc16(round) .. enc32(ms) .. string.char(flags, #objective)
    .. objective .. string.char(#rows)
  for _, r in ipairs(rows) do s = s .. enc16(r[1]) .. enc32(r[2]) end
  return s
end

local function marker_msg(id, freq, x, y, st)
  return string.char(4, id, 1) .. enc16(freq) .. enc16(x) .. enc16(y) .. string.char(st) .. enc16(0)
end

local function remove_msg(id)
  return string.char(4, id, 0) .. enc16(NONE) .. string.rep('\0', 7)
end

local function banner_msg(style, freq, ms, text)
  return string.char(2, style) .. enc16(freq) .. enc16(ms) .. string.char(#text) .. text
end

local function point_msg(freq, pid)
  return string.char(3) .. enc16(freq) .. enc16(1) .. enc16(pid)
end

local function start_preview()
  local m = me()
  local mine = (m and m.freq) or 0
  local theirs = mine == 1 and 0 or 1
  local pid = (m and m.pid) or NONE
  local cx, cy = math.floor((m and m.x) or 8192), math.floor((m and m.y) or 8192)
  local home_mine, home_theirs = { cx - 300, cy }, { cx + 300, cy }
  PREVIEW = {}
  local function at(t, p) PREVIEW[#PREVIEW + 1] = { at = CLOCK + t, payload = p } end
  local function rows(a, b)
    if b > a or (b == a and theirs < mine) then return { { theirs, b }, { mine, a } } end
    return { { mine, a }, { theirs, b } }
  end
  at(0, state_msg(2, 1, 30000, 3, 'Preview: capture the flag', rows(0, 0)))
  at(0, marker_msg(0, mine, home_mine[1], home_mine[2], 0))
  at(0, marker_msg(1, theirs, home_theirs[1], home_theirs[2], 0))
  at(0, banner_msg(0, NONE, 2500, 'Preview: bring their flag home'))
  -- you take their flag and carry it home
  for k = 0, 30 do
    local x = home_theirs[1] - math.floor(600 * k / 30)
    at(1 + k * 0.1, marker_msg(1, theirs, x, cy, 1))
  end
  at(4.2, point_msg(mine, pid))
  at(4.2, banner_msg(1, mine, 2500, 'Your team captured'))
  at(4.2, marker_msg(1, theirs, home_theirs[1], home_theirs[2], 0))
  at(4.2, state_msg(2, 1, 26000, 3, 'Preview: capture the flag', rows(1, 0)))
  -- they take yours, drop it, and it goes home
  for k = 0, 10 do
    at(5 + k * 0.1, marker_msg(0, mine, home_mine[1] + 30 * k, cy - 10 * k, 1))
  end
  at(6.2, marker_msg(0, mine, home_mine[1] + 300, cy - 100, 3))
  at(6.2, banner_msg(2, NONE, 2000, 'Your flag is dropped'))
  at(8.5, marker_msg(0, mine, home_mine[1], home_mine[2], 0))
  at(10, state_msg(3, 1, 0, 0, 'Round over', rows(1, 0)))
  at(10, banner_msg(1, mine, 3000, 'Your team wins the preview'))
  at(13.5, remove_msg(0))
  at(13.5, remove_msg(1))
  at(13.5, state_msg(0, 0, 0, 0, '', {}))
end

function on_load()
  for _, k in ipairs({ 'F9', 'F10', 'F11' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  print('CTF HUD: ' .. (KEY and (KEY .. ' plays a preview') or 'no free key for the preview'))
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
  end
  if BANNER and CLOCK >= BANNER.ends then BANNER = nil end
end

-- ---- drawing ---------------------------------------------------------------------

function on_draw_world(g)
  for id, m in pairs(FLAGS) do
    local team = team_hex(m.freq)
    if m.state == 'moving' then
      g.image(IMG .. 'ring.png', m.x - 36, m.y - 36, 72, 72, {
        key = 'ring' .. id, ease = 0.15, blend = 'add', tint = team, alpha = 0.6, spin = 1.5,
      })
    end
    g.image(IMG .. 'glow.png', m.x - 32, m.y - 32, 64, 64, {
      key = 'glow' .. id, ease = 0.15, blend = 'add', tint = m.state == 'contested' and RED or team,
      alpha = 0.5,
      pulse = (m.state == 'returning' or m.state == 'contested') and { rate = 2, alpha = 0.4, scale = 1.2 } or nil,
    })
    g.image(IMG .. 'flag.png', m.x - 12, m.y - 40, 32, 32, {
      key = 'flag' .. id, ease = 0.15, tint = team,
      pulse = m.state == 'returning' and { rate = 2, alpha = 0.35 } or nil,
    })
  end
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

-- Your team's score first, then the best of the others; or, if you play
-- for neither, the two highest.
local function score_pair()
  local f = my_freq()
  local mine, theirs
  if playing_side() then
    for _, r in ipairs(STATE.rows) do
      if r.freq == f then mine = r elseif theirs == nil then theirs = r end
    end
  else
    mine, theirs = STATE.rows[1], STATE.rows[2]
  end
  return mine, theirs
end

-- The captures, yours (or the higher) then the other, drawn right to left
-- so the right one ends at `rx`. Returns the width drawn.
local function draw_score(ui, rx, y, scale)
  local a, b = score_pair()
  if not (a or b) then return 0 end
  local o = { font = FONT, font_advance = ADV, align = 'right', scale = scale ~= 1 and scale or nil }
  local function width(t) return ui.text_width(t, { font = FONT, font_advance = ADV }) * scale end
  local left = a and tostring(a.score) or '0'
  local right = b and tostring(b.score) or '0'
  o.color = b and team_hex(b.freq) or OTHERS
  ui.text(rx, y, right, o)
  local rw = width(right)
  o.color = LIGHT
  ui.text(rx - rw, y, ' - ', o)
  local dw = width(' - ')
  o.color = a and team_hex(a.freq) or MINE
  ui.text(rx - rw - dw, y, left, o)
  return rw + dw + width(left)
end

-- The width the captures take at `scale`.
local function score_width(ui, scale)
  local a, b = score_pair()
  if not (a or b) then return 0 end
  local t = (a and tostring(a.score) or '0') .. ' - ' .. (b and tostring(b.score) or '0')
  return ui.text_width(t, { font = FONT, font_advance = ADV }) * scale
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
  draw_score(ui, x + w - 14, y + 10, 1)
  if STATE.objective ~= '' then
    ui.text(x + w / 2, y + 46, STATE.objective, { align = 'center', color = 'white' })
  end
  return y + h
end

-- `text` cut, with '..' at its end, to at most `room` wide in the client's
-- font (characters, not bytes, so a name in UTF-8 is cut between them).
-- A global, so the tests can check it.
function fit(ui, text, room)
  if ui.text_width(text) <= room then return text end
  local chars = {}
  for ch in text:gmatch('[^\128-\191][\128-\191]*') do chars[#chars + 1] = ch end
  while #chars > 0 do
    chars[#chars] = nil
    local t = table.concat(chars) .. '..'
    if ui.text_width(t) <= room then return t end
  end
  return ''
end

-- What a flag's row says, in at most `room` of width: a carrier's name too
-- long for it is cut, never the words.
local function flag_text(ui, m, room)
  if m.state == 'moving' then
    if not m.carrier then return 'TAKEN' end
    local head = 'TAKEN BY '
    local name = fit(ui, m.carrier, room - ui.text_width(head))
    return name ~= '' and (head .. name) or 'TAKEN'
  elseif m.state == 'returning' then
    return 'DROPPED'
  elseif m.state == 'contested' then
    return 'CONTESTED'
  end
  return 'HOME'
end

-- The flag's own label; `short` while it is carried, to leave the row's
-- room to the carrier's name.
local function flag_name(m, short)
  if m.freq == nil then return 'FLAG' end
  local f = my_freq()
  if playing_side() then
    if short then return m.freq == f and 'YOURS' or 'THEIRS' end
    return m.freq == f and 'YOUR FLAG' or 'THEIR FLAG'
  end
  return 'FREQ ' .. m.freq
end

-- The flags in a steady order: yours first, then by marker id.
local function sorted_flags()
  local list = {}
  for id, m in pairs(FLAGS) do list[#list + 1] = { id = id, m = m } end
  local f = my_freq()
  table.sort(list, function(a, b)
    local am, bm = a.m.freq == f, b.m.freq == f
    if am ~= bm then return am end
    return a.id < b.id
  end)
  return list
end

local function draw_flags(ui, top)
  local list = sorted_flags()
  if #list == 0 then return end
  local w, h, gap = 240, 26, 8
  local total = #list * w + (#list - 1) * gap
  local x = math.floor((ui.width - total) / 2)
  local y = top < 0 and (ui.height + top - h) or top + 6
  for i, e in ipairs(list) do
    local m = e.m
    local cx = x + (i - 1) * (w + gap)
    local team = team_hex(m.freq)
    local away = m.state ~= 'idle'
    ui.image(IMG .. 'chip.png', cx, y, w, h, { tint = team })
    ui.image(IMG .. 'flag.png', cx + 12, y + 3, 20, 20, { tint = team })
    local label = flag_name(m, m.state == 'moving')
    ui.text(cx + 36, y + 7, label, { font = FONT, font_advance = ADV, color = team, scale = 0.75 })
    local colour = m.state == 'idle' and LIGHT or (m.freq == my_freq() and RED or AMBER)
    -- the room between the flag's name and the row's right edge, with a gap
    local named = ui.text_width(label, { font = FONT, font_advance = ADV }) * 0.75
    local room = (w - 10) - (36 + named) - 10
    ui.text(cx + w - 10, y + 7, flag_text(ui, m, room), {
      align = 'right', color = colour,
      key = 'state' .. e.id, pulse = away and { rate = 2, alpha = 0.35 } or nil,
    })
  end
end

-- An arrow at the edge of the screen toward each flag away from home and off screen.
local function draw_arrows(ui)
  local margin = 30
  for id, m in pairs(FLAGS) do
    if m.state ~= 'idle' then
      local sx, sy = ui.from_world(m.x, m.y)
      if sx < margin or sx > ui.width - margin or sy < margin or sy > ui.height - margin then
        local cx, cy = ui.width / 2, ui.height / 2
        local dx, dy = sx - cx, sy - cy
        local k = math.min((cx - margin) / math.max(1e-6, math.abs(dx)),
                           (cy - margin) / math.max(1e-6, math.abs(dy)))
        ui.image(IMG .. 'arrow.png', cx + dx * k - 14, cy + dy * k - 14, 28, 28, {
          key = 'arrow' .. id, tint = team_hex(m.freq), rotate = atan2(dx, -dy),
        })
      end
    end
  end
end

local BANNER_COLOURS = { info = LIGHT, alert = AMBER }

local function draw_banner(ui)
  local b = BANNER
  local w = math.max(220, ui.text_width(b.text) + 48)
  local x = math.floor((ui.width - w) / 2)
  local colour = b.style == 'win' and team_hex(b.freq) or BANNER_COLOURS[b.style]
  ui.image(IMG .. 'banner.png', x, 150, w, 40, { key = 'banner', from = { y = 130, alpha = 0 } })
  ui.text(ui.width / 2, 162, b.text, { align = 'center', color = colour })
end

-- What a flag away from home says in the minimal layout.
local SHORT = { moving = 'TAKEN', returning = 'DROPPED', contested = 'CONTESTED' }

-- minimal: one line in the top right corner, right to left: a small flag for
-- each (a word beside it only while it is away), the captures, the clock.
local function draw_minimal(ui)
  local rx, y = ui.width - 12, 10
  local list = sorted_flags()
  for i = #list, 1, -1 do
    local e = list[i]
    local m, team = e.m, team_hex(e.m.freq)
    local word = SHORT[m.state]
    if word then
      local colour = m.freq == my_freq() and RED or AMBER
      ui.text(rx, y + 2, word, { align = 'right', color = colour,
        key = 'mstate' .. e.id, pulse = { rate = 2, alpha = 0.35 } })
      rx = rx - ui.text_width(word) - 4
    end
    ui.image(IMG .. 'flag.png', rx - 16, y - 2, 16, 16, { tint = team })
    rx = rx - 26
  end
  if STATE and STATE.phase ~= 'none' then
    rx = rx - 6 - draw_score(ui, rx - 6, y, 1)
    local clock, secs = clock_text()
    if clock then
      ui.text(rx - 12, y, clock, { font = FONT, font_advance = ADV, align = 'right',
        color = secs <= 10 and STATE.running and RED or LIGHT })
    end
  end
end

-- big-score: the captures large at the top middle, the clock and the phase
-- under them, the objective under those, and the flags at the bottom.
local function draw_big_score(ui)
  if STATE and STATE.phase ~= 'none' then
    local w = score_width(ui, 3)
    draw_score(ui, math.floor((ui.width + w) / 2), 10, 3)
    local clock, secs = clock_text()
    local line = phase_text()
    if clock then line = line ~= '' and (line .. '  ' .. clock) or clock end
    ui.text(ui.width / 2, 64, line, { font = FONT, font_advance = ADV, align = 'center',
      color = clock and secs <= 10 and STATE.running and RED or LIGHT })
    if STATE.objective ~= '' then
      ui.text(ui.width / 2, 84, STATE.objective, { align = 'center', color = 'white' })
    end
  end
  draw_flags(ui, -12)
end

function on_draw_hud(ui)
  local which = layout()
  if which == 'minimal' then
    draw_minimal(ui)
  elseif which == 'big-score' then
    draw_big_score(ui)
  else
    local below = 8
    if STATE and STATE.phase ~= 'none' then
      below = draw_top(ui)
    end
    draw_flags(ui, below)
  end
  draw_arrows(ui)
  if BANNER then draw_banner(ui) end
end
