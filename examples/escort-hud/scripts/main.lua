-- foundation.escort-hud: the HUD for Escort and other game modes that use
-- markers and a track (API 2).
--
-- The server decides everything; this pack only draws and plays what it
-- sends in game-hud DATA messages (spec page `game-hud`, 0.2.0):
--
-- - the beacon (marker 0, an object) in the world, from a 40-frame turning
--   sheet in your team's colour (yellow while your team escorts it, blue
--   otherwise), facing the way it is moving and easing through turns, with
--   a glowing core, a slowly turning ring of light and its push radius;
-- - the checkpoints still ahead (waypoint markers), and any other markers;
-- - an arrow at the edge of the screen toward the beacon when it is off it;
-- - at the top: the phase, the round, the clock, the objective and the
--   round wins, from HUD_STATE;
-- - the track: progress, the checkpoints, how many are pushing, and "HELD"
--   or "GOING BACK";
-- - banners from HUD_BANNER.
--
-- HUD_POINT is not shown: Escort sends none.
--
-- Sounds: a hum while the beacon moves, a chime at each checkpoint, an
-- alert when it is held or goes back, a win or a loss, and music for the
-- final push (the last leg, or overtime).
--
-- A key (the first free of F9, F10 and F11) plays a short preview from
-- made-up messages, to see it all without a server.
--
-- Layouts (pack-format 0.4.0, named in manifest.toml): the zone picks one
-- with the feature's pack choice `layout`, which it stores in the pack's
-- settings as `feature.layout` (pack-settings 0.2.0, "Zone keys"); anything
-- else, no settings, or a client without settings draws the first.
-- - classic: the panel at the top (phase, clock, round wins, objective) and
--   the track under it;
-- - minimal: one line in the top right corner: the clock, the round wins,
--   "HELD" or "GOING BACK", the progress and a small bar;
-- - big-progress: the route's progress large at the top middle, a wide bar
--   with the checkpoints and the percentage under it, then the phase, the
--   clock, the round wins and the objective.
-- Every layout draws the beacon and markers in the world, the edge arrow
-- and banners.

local FONT = 'assets/fonts/display.png'
local ADV = 11             -- the display font's advance
local IMG = 'assets/img/'

local FRAME = 144          -- the beacon sheet's frames, in pixels
local MINE = '#ffd84d'     -- your team
local OTHERS = '#5ea8ff'   -- the other teams
local MINT = '#5ef0b8'
local RED = '#ff5a5a'
local AMBER = '#ffa040'
local HUM_EVERY = 1.9      -- seconds: the hum is 2 s, restarted before it ends
local STALE = 15           -- seconds without HUD_STATE before it is dropped
local NONE = 0xFFFF

local PHASES = { [0] = 'none', 'warmup', 'playing', 'over' }
local STATES = { [0] = 'idle', 'moving', 'contested', 'returning' }
local KINDS = { [0] = 'remove', 'object', 'zone', 'waypoint' }
local STYLES = { [0] = 'info', 'win', 'alert' }

local KEY
local CLOCK = 0

local STATE          -- the last HUD_STATE, with `at` = CLOCK when it came
local BANNER         -- { text, style, freq, until }
local MARKERS = {}   -- id -> marker
local TRACK          -- the track, or nil
local SHOWN = 0      -- the track's progress as drawn, 0-1, eased

local HEADING        -- radians clockwise from up, as drawn (its first move sets it)
local AIM            -- where the beacon is heading
local LAST_POS       -- { x, y } of the beacon's last marker

local HUM_NEXT       -- CLOCK the hum is next restarted, while it plays
local MUSIC = false  -- whether the final-push music is on
local HELD_AT = -10  -- CLOCK the held alert last played

local PREVIEW        -- the preview's queued messages: { at, payload }

-- The layouts, in manifest.toml's order: the first is the default.
local LAYOUTS = { 'classic', 'minimal', 'big-progress' }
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

local function decode_track(p)
  if #p < 9 then return end
  local st = u8(p, 6)
  if st == 255 then return { none = true } end
  local f, reached, stops = u16(p, 4), u8(p, 8), u8(p, 9)
  if st > 3 or not freq_ok(f, true) or stops > 16 or reached > stops then return end
  if #p < 9 + 2 * stops then return end
  local list, last = {}, -1
  for i = 1, stops do
    local v = u16(p, 8 + 2 * i)
    if v <= last then return end
    list[i], last = v / 65535, v
  end
  return { progress = u16(p, 2) / 65535, freq = f ~= NONE and f or nil, state = STATES[st],
           pushers = u8(p, 7), reached = reached, stops = list }
end

-- ---- what changes make sounds ----------------------------------------------------

local function my_freq()
  local me = oss.me()
  return me and me.freq
end

local function team_hex(freq)
  return freq ~= nil and freq == my_freq() and MINE or OTHERS
end

local function stop_hum()
  if HUM_NEXT then
    oss.stop_sound('hum')
    HUM_NEXT = nil
  end
end

-- The final push: the last leg of the track while it is being played, or
-- overtime (play with no clock).
local function final_push()
  if not (STATE and STATE.phase == 'playing') then return false end
  if not STATE.timer then return TRACK ~= nil end
  return TRACK ~= nil and #TRACK.stops > 0 and TRACK.reached == #TRACK.stops - 1
end

-- Starts or fades the music to match. The client takes two music changes a
-- second, so a refused one is tried again on the next tick.
local function music()
  local want = final_push()
  if want ~= MUSIC then
    local ok
    if want then
      ok = oss.music('sounds/final.ogg', { volume = 0.6, fade = 1.5 })
    else
      ok = oss.music(nil, { fade = 2 })
    end
    if ok then MUSIC = want end
  end
end

local function set_track(t)
  local old = TRACK
  if t.none then
    TRACK = nil
    SHOWN = 0
    stop_hum()
    music()
    return
  end
  TRACK = t
  if not old then SHOWN = t.progress end  -- a new track starts where it is
  if old and t.reached > old.reached then
    oss.sound('sounds/checkpoint.wav', { volume = 0.8 })
  end
  local was = old and old.state
  if t.state == 'contested' and was ~= 'contested' and CLOCK - HELD_AT >= 3 then
    HELD_AT = CLOCK
    oss.sound('sounds/held.wav', { volume = 0.8 })
  elseif t.state == 'returning' and was ~= 'returning' then
    oss.sound('sounds/back.wav', { volume = 0.7 })
  end
  if t.state ~= 'moving' then stop_hum() end
  music()
end

local function set_marker(m)
  if m.kind == 'remove' then
    MARKERS[m.id] = nil
    if m.id == 0 then LAST_POS, AIM, HEADING = nil, nil, nil end
    return
  end
  if m.id == 0 and m.kind == 'object' then
    if LAST_POS then
      local dx, dy = m.x - LAST_POS.x, m.y - LAST_POS.y
      if dx * dx + dy * dy >= 1 then
        AIM = atan2(dx, -dy)
        LAST_POS = { x = m.x, y = m.y }
      end
    else
      LAST_POS = { x = m.x, y = m.y }
    end
  end
  MARKERS[m.id] = m
end

local function set_state(s)
  STATE = s
  if s.phase == 'over' then stop_hum() end
  music()
end

local function set_banner(b)
  BANNER = { text = b.text, style = b.style, freq = b.freq, ends = CLOCK + b.ms / 1000 }
  if b.style == 'win' then
    local ours = b.freq ~= nil and b.freq == my_freq()
    oss.sound(ours and 'sounds/win.wav' or 'sounds/lose.wav', { volume = 0.9 })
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
  elseif t == 0x04 then
    local m = decode_marker(payload)
    if m then set_marker(m) end
  elseif t == 0x05 then
    local tr = decode_track(payload)
    if tr then set_track(tr) end
  end
end

local function forget()
  STATE, BANNER, TRACK = nil, nil, nil
  SHOWN = 0
  MARKERS = {}
  LAST_POS, AIM, HEADING = nil, nil, nil
  stop_hum()
  music()
end

-- Markers and the track belong to the arena's game: a new arena starts clean.
function on_arena_enter(name)
  forget()
end

-- ---- the preview -----------------------------------------------------------------

local function enc16(v) return string.char(v % 256, math.floor(v / 256) % 256) end
local function enc32(v) return enc16(v % 65536) .. enc16(math.floor(v / 65536)) end

local function state_msg(phase, round, ms, flags, objective)
  return string.char(1, phase) .. enc16(round) .. enc32(ms) .. string.char(flags, #objective)
    .. objective .. string.char(2) .. enc16(0) .. enc32(1) .. enc16(1) .. enc32(0)
end

local function marker_msg(id, kind, freq, x, y, st, r)
  return string.char(4, id, kind) .. enc16(freq) .. enc16(x) .. enc16(y) .. string.char(st) .. enc16(r)
end

local function track_msg(progress, freq, st, pushers, reached, stops)
  local s = string.char(5) .. enc16(progress) .. enc16(freq) .. string.char(st, pushers, reached, #stops)
  for _, v in ipairs(stops) do s = s .. enc16(v) end
  return s
end

local function banner_msg(style, freq, ms, text)
  return string.char(2, style) .. enc16(freq) .. enc16(ms) .. string.char(#text) .. text
end

local function start_preview()
  local me = oss.me()
  local mine = (me and me.freq) or 0
  local cx, cy = (me and me.x) or 8192, (me and me.y) or 8192
  -- a route of three legs around where you are
  local route = { { cx - 400, cy + 200 }, { cx, cy + 200 }, { cx, cy - 200 }, { cx + 400, cy - 200 } }
  local stops = { 21845, 43690, 65535 }
  PREVIEW = {}
  local function at(t, p) PREVIEW[#PREVIEW + 1] = { at = CLOCK + t, payload = p } end
  at(0, state_msg(1, 1, 3000, 3, 'Take your positions'))
  at(0, banner_msg(0, NONE, 2500, 'Preview: escort the beacon'))
  for i = 1, #stops do
    local x, y = route[i + 1][1], route[i + 1][2]
    at(0, marker_msg(i, 3, mine, x, y, 0, 0))
  end
  at(3, state_msg(2, 1, 60000, 3, 'Escort the beacon to the end of the route'))
  local n = 90
  local passed = 0
  for k = 0, n do
    local f = k / n
    local leg = math.min(3, math.floor(f * 3) + 1)
    local lf = f * 3 - (leg - 1)
    local a, b = route[leg], route[leg + 1]
    local x = math.floor(a[1] + (b[1] - a[1]) * lf)
    local y = math.floor(a[2] + (b[2] - a[2]) * lf)
    local reached = math.min(3, math.floor(f * 3 + 0.0001))
    local st = (k > 40 and k < 48) and 2 or 1
    at(3 + k * 0.1, marker_msg(0, 1, mine, x, y, st, 96))
    at(3 + k * 0.1, track_msg(math.floor(f * 65535), mine, st, st == 1 and 2 or 1, reached, stops))
    while passed < reached do  -- a reached checkpoint's waypoint goes
      passed = passed + 1
      at(3 + k * 0.1, marker_msg(passed, 0, NONE, 0, 0, 0, 0))
    end
  end
  at(12.2, banner_msg(1, mine, 3000, 'Your team wins the preview'))
  at(12.2, state_msg(3, 1, 0, 0, 'Round over'))
  at(15.5, track_msg(0, NONE, 255, 0, 0, {}))
  at(15.5, marker_msg(0, 0, NONE, 0, 0, 0, 0))
  at(15.5, state_msg(0, 0, 0, 0, ''))
end

function on_load()
  for _, k in ipairs({ 'F9', 'F10', 'F11' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  print('Escort HUD: ' .. (KEY and (KEY .. ' plays a preview') or 'no free key for the preview'))
  read_layout()
end

function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == KEY and ev.down then
    start_preview()
  end
end

-- ---- each tick -------------------------------------------------------------------

local function wrap(a)
  return (a + math.pi) % (2 * math.pi) - math.pi
end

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
  music()
  if BANNER and CLOCK >= BANNER.ends then BANNER = nil end
  -- the hum, while the beacon moves: one keyed voice, restarted before it ends
  if TRACK and TRACK.state == 'moving' and not (STATE and STATE.phase == 'over') then
    if not HUM_NEXT or CLOCK >= HUM_NEXT then
      local pitch = 1 + 0.08 * math.max(0, math.min(TRACK.pushers, 6) - 1)
      oss.sound('sounds/hum.wav', { key = 'hum', volume = 0.35, pitch = pitch })
      HUM_NEXT = CLOCK + HUM_EVERY
    end
  else
    stop_hum()
  end
  -- turn towards where it is heading, easing through corners
  if AIM then
    if not HEADING then HEADING = AIM end
    HEADING = wrap(HEADING + wrap(AIM - HEADING) * math.min(1, dt * 5))
  end
  if TRACK then
    SHOWN = SHOWN + (TRACK.progress - SHOWN) * math.min(1, dt * 8)
  end
end

-- ---- drawing ---------------------------------------------------------------------

-- The frame of the turning sheet for a heading: frame 0 has the nose up,
-- and each next one is 9 degrees clockwise.
local function frame_of(heading)
  return math.floor(((heading or 0) % (2 * math.pi)) / (2 * math.pi) * 40 + 0.5) % 40
end

local function draw_beacon(g, m)
  local x, y = m.x, m.y
  local team = team_hex(m.freq)
  local sheet = IMG .. (team == MINE and 'beacon-yellow.png' or 'beacon-blue.png')
  local f = frame_of(HEADING)
  local half = FRAME / 2
  -- the push radius, red and pulsing while held
  if m.radius > 0 then
    local r = m.radius
    local held = m.state == 'contested'
    g.image(IMG .. 'radius.png', x - r, y - r, 2 * r, 2 * r, {
      key = 'radius', ease = 0.12, blend = 'add',
      tint = held and RED or (m.state == 'returning' and AMBER or team),
      alpha = held and 0.45 or 0.22,
      pulse = held and { rate = 3, alpha = 0.3 } or nil,
    })
  end
  -- a ring of light turning under it
  g.image(IMG .. 'ring.png', x - 80, y - 80, 160, 160, {
    key = 'ring', ease = 0.12, blend = 'add', tint = team, alpha = 0.35,
    spin = m.state == 'moving' and 1.2 or 0.4,
  })
  g.image(sheet, x - half, y - half, FRAME, FRAME, {
    key = 'beacon', ease = 0.12,
    src = { (f % 10) * FRAME, math.floor(f / 10) * FRAME, FRAME, FRAME },
    pulse = { rate = 0.4, scale = 1.015 },
  })
  -- the core's glow, breathing
  g.image(IMG .. 'glow.png', x - 34, y - 34, 68, 68, {
    key = 'core', ease = 0.12, blend = 'add', tint = MINT, alpha = 0.55,
    pulse = { rate = 0.7, alpha = 0.3, scale = 1.1 },
  })
end

function on_draw_world(g)
  for id, m in pairs(MARKERS) do
    if id == 0 and m.kind == 'object' then
      draw_beacon(g, m)
    elseif m.kind == 'waypoint' then
      g.image(IMG .. 'waypoint.png', m.x - 24, m.y - 24, 48, 48, {
        key = 'wp' .. id, tint = team_hex(m.freq), alpha = 0.85, blend = 'add',
        pulse = { rate = 1, alpha = 0.3 },
      })
    elseif m.kind == 'zone' and m.radius > 0 then
      g.image(IMG .. 'radius.png', m.x - m.radius, m.y - m.radius, 2 * m.radius, 2 * m.radius, {
        key = 'zone' .. id, tint = team_hex(m.freq), alpha = 0.3, blend = 'add',
      })
    elseif m.kind == 'object' then
      g.image(IMG .. 'glow.png', m.x - 24, m.y - 24, 48, 48, {
        key = 'obj' .. id, tint = team_hex(m.freq), blend = 'add', alpha = 0.8,
      })
    end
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
  if STATE.phase == 'playing' and not STATE.timer then return 'OVERTIME' end
  return STATE.round > 0 and ('ROUND ' .. STATE.round) or ''
end

local function draw_top(ui)
  local w, h = 360, 74
  local x = math.floor((ui.width - w) / 2)
  local y = 8
  ui.image(IMG .. 'panel.png', x, y, w, h)
  ui.text(x + 14, y + 10, phase_text(), { font = FONT, font_advance = ADV, color = MINT, scale = 1 })
  local clock, secs = clock_text()
  if clock then
    ui.text(x + w / 2, y + 8, clock, {
      font = FONT, font_advance = ADV, scale = 2, align = 'center', color = secs <= 10 and STATE.running and RED or '#e8fff6',
    })
  end
  -- round wins: yours on the left, the others on the right
  local me = my_freq()
  local mine, theirs = nil, nil
  for _, r in ipairs(STATE.rows) do
    if r.freq == me then mine = r.score elseif theirs == nil then theirs = r.score end
  end
  if mine or theirs then
    ui.text(x + w - 14, y + 10, string.format('%d - %d', mine or 0, theirs or 0),
      { font = FONT, font_advance = ADV, align = 'right', color = MINE })
  end
  if STATE.objective ~= '' then
    ui.text(x + w / 2, y + 44, STATE.objective, { align = 'center', color = 'white' })
  end
  return y + h
end

local function draw_track(ui, top)
  local t = TRACK
  local w, h = 320, 16
  local x = math.floor((ui.width - w) / 2)
  local y = top + 6
  local team = team_hex(t.freq)
  ui.image(IMG .. 'bar.png', x, y, w, h)
  local fw = math.floor((w - 6) * math.max(0, math.min(1, SHOWN)))
  if fw > 0 then
    ui.image(IMG .. 'fill.png', x + 3, y + 3, fw, h - 6, {
      tint = t.state == 'contested' and RED or (t.state == 'returning' and AMBER or team),
      key = 'fill', ease = 0.1,
    })
  end
  for i, v in ipairs(t.stops) do
    local sx = x + 3 + math.floor((w - 6) * v) - 6
    ui.image(IMG .. 'stop.png', sx, y + 2, 12, 12, {
      tint = i <= t.reached and team or '#5b6d6a',
    })
  end
  -- pushers, as pips under the bar
  local n = math.min(t.pushers, 8)
  for i = 1, n do
    ui.rect(x + 4 + (i - 1) * 9, y + h + 4, 6, 4, { color = team, fill = true })
  end
  if t.pushers > 8 then
    ui.text(x + 4 + 8 * 9, y + h + 1, 'x' .. t.pushers, { color = team })
  end
  local tag = t.state == 'contested' and 'HELD' or (t.state == 'returning' and 'GOING BACK' or nil)
  if tag then
    ui.text(x + w, y + h + 2, tag, {
      font = FONT, font_advance = ADV, align = 'right', color = t.state == 'contested' and RED or AMBER,
      key = 'tag', pulse = { rate = 2, alpha = 0.4 },
    })
  end
end

local function draw_arrow(ui)
  local m = MARKERS[0]
  if not (m and m.kind == 'object') then return end
  local sx, sy = ui.from_world(m.x, m.y)
  local margin = 30
  if sx >= margin and sx <= ui.width - margin and sy >= margin and sy <= ui.height - margin then
    return
  end
  local cx, cy = ui.width / 2, ui.height / 2
  local dx, dy = sx - cx, sy - cy
  local k = math.min((cx - margin) / math.max(1e-6, math.abs(dx)), (cy - margin) / math.max(1e-6, math.abs(dy)))
  local ax, ay = cx + dx * k, cy + dy * k
  ui.image(IMG .. 'arrow.png', ax - 14, ay - 14, 28, 28, {
    tint = team_hex(m.freq), rotate = atan2(dx, -dy),
  })
end

local BANNER_COLOURS = { info = '#e8fff6', alert = AMBER }

local function draw_banner(ui)
  local b = BANNER
  local w = math.max(220, ui.text_width(b.text) + 48)
  local x = math.floor((ui.width - w) / 2)
  local colour = b.style == 'win' and team_hex(b.freq) or BANNER_COLOURS[b.style]
  ui.image(IMG .. 'banner.png', x, 150, w, 40, { key = 'banner', from = { y = 130, alpha = 0 } })
  ui.text(ui.width / 2, 162, b.text, { align = 'center', color = colour })
end

-- The round wins: yours, and the first other team's.
local function wins()
  local me = my_freq()
  local mine, theirs = nil, nil
  for _, r in ipairs(STATE.rows) do
    if r.freq == me then mine = r.score elseif theirs == nil then theirs = r.score end
  end
  if mine or theirs then return string.format('%d - %d', mine or 0, theirs or 0) end
  return nil
end

local function fill_tint(t)
  return t.state == 'contested' and RED or (t.state == 'returning' and AMBER or team_hex(t.freq))
end

local function tag_of(t)
  return t.state == 'contested' and 'HELD' or (t.state == 'returning' and 'GOING BACK' or nil)
end

local function percent()
  return string.format('%d%%', math.floor(math.max(0, math.min(1, SHOWN)) * 100 + 0.5))
end

-- minimal: one line in the top right corner, right to left: a small bar, the
-- progress, "HELD" or "GOING BACK", the round wins and the clock.
local function draw_minimal(ui)
  local rx, y = ui.width - 12, 10
  local t = TRACK
  if t then
    local w, h = 96, 12
    ui.image(IMG .. 'bar.png', rx - w, y, w, h)
    local fw = math.floor((w - 4) * math.max(0, math.min(1, SHOWN)))
    if fw > 0 then
      ui.image(IMG .. 'fill.png', rx - w + 2, y + 2, fw, h - 4, { tint = fill_tint(t), key = 'fill', ease = 0.1 })
    end
    rx = rx - w - 8
    local p = percent()
    ui.text(rx, y, p, { align = 'right', color = team_hex(t.freq) })
    rx = rx - ui.text_width(p) - 10
    local tag = tag_of(t)
    if tag then
      ui.text(rx, y, tag, { align = 'right', color = t.state == 'contested' and RED or AMBER,
        key = 'tag', pulse = { rate = 2, alpha = 0.4 } })
      rx = rx - ui.text_width(tag) - 10
    end
  end
  if STATE and STATE.phase ~= 'none' then
    local w = wins()
    if w then
      ui.text(rx, y, w, { align = 'right', color = MINE })
      rx = rx - ui.text_width(w) - 10
    end
    local clock, secs = clock_text()
    if clock then
      ui.text(rx, y, clock, { font = FONT, font_advance = ADV, align = 'right',
        color = secs <= 10 and STATE.running and RED or '#e8fff6' })
    end
  end
end

-- big-progress: the route's progress large at the top middle: a wide bar with
-- the checkpoints, the percentage large under it, then a line with the phase,
-- the clock and the round wins, and the objective under that.
local function draw_big_progress(ui)
  local y = 12
  local t = TRACK
  if t then
    local w, h = math.min(ui.width - 80, 720), 28
    local x = math.floor((ui.width - w) / 2)
    ui.image(IMG .. 'bar.png', x, y, w, h)
    local fw = math.floor((w - 8) * math.max(0, math.min(1, SHOWN)))
    if fw > 0 then
      ui.image(IMG .. 'fill.png', x + 4, y + 4, fw, h - 8, { tint = fill_tint(t), key = 'fill', ease = 0.1 })
    end
    local team = team_hex(t.freq)
    for i, v in ipairs(t.stops) do
      ui.image(IMG .. 'stop.png', x + 4 + math.floor((w - 8) * v) - 10, y + 4, 20, 20, {
        tint = i <= t.reached and team or '#5b6d6a',
      })
    end
    local n = math.min(t.pushers, 8)
    for i = 1, n do
      ui.rect(x + 4 + (i - 1) * 9, y + h + 4, 6, 4, { color = team, fill = true })
    end
    local tag = tag_of(t)
    if tag then
      ui.text(x + w, y + h + 2, tag, { font = FONT, font_advance = ADV, align = 'right',
        color = t.state == 'contested' and RED or AMBER, key = 'tag', pulse = { rate = 2, alpha = 0.4 } })
    end
    ui.text(ui.width / 2, y + h + 6, percent(), { font = FONT, font_advance = ADV, scale = 3,
      align = 'center', color = team })
    y = y + h + 60
  end
  if STATE and STATE.phase ~= 'none' then
    local parts = {}
    local phase = phase_text()
    if phase ~= '' then parts[#parts + 1] = phase end
    local clock, secs = clock_text()
    if clock then parts[#parts + 1] = clock end
    local w = wins()
    if w then parts[#parts + 1] = w end
    if #parts > 0 then
      ui.text(ui.width / 2, y, table.concat(parts, '   '), { font = FONT, font_advance = ADV,
        align = 'center', color = clock and secs <= 10 and STATE.running and RED or '#e8fff6' })
    end
    if STATE.objective ~= '' then
      ui.text(ui.width / 2, y + 20, STATE.objective, { align = 'center', color = 'white' })
    end
  end
end

function on_draw_hud(ui)
  if LAYOUT == 'minimal' then
    draw_minimal(ui)
  elseif LAYOUT == 'big-progress' then
    draw_big_progress(ui)
  else
    local below = 8
    if STATE and STATE.phase ~= 'none' then
      below = draw_top(ui)
    end
    if TRACK then draw_track(ui, below) end
  end
  draw_arrow(ui)
  if BANNER then draw_banner(ui) end
end
