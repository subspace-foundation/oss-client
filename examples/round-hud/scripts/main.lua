-- foundation.round-hud: a game-mode HUD made by a pack (API 2).
--
-- The pack runs timed rounds on the client: a warm-up that counts down
-- 3, 2, 1 and GO, a two-minute round in which every kill scores a point for
-- the killer's team, and a banner for the team that won. At the top of the
-- screen are the phase, the clock, the objective and a bar for each team;
-- a "+1" rises from a team's bar when it scores. The last ten seconds turn
-- the clock red, with a tick each second.
--
-- When the zone runs a game mode and sends game-hud DATA (spec page
-- `game-hud`), the HUD shows the zone's phase, clock, objective and team
-- scores instead of its own round, with the zone's banners and "+N" pops.
-- After 15 seconds with no HUD_STATE (three missed refreshes), or on
-- leaving the arena, it goes back to its own round. Markers and the track
-- (game-hud 0.2.0) are not drawn by this pack, and are ignored.
--
-- When the zone shows a timer or team scores (`oss.scores()`) and sends no
-- game-hud DATA, the HUD shows those instead. Either way the zone runs the
-- game, and the pack only draws it. Colours follow the client's team
-- colours: yellow for your team, blue for the others.
--
-- A key (the first free of F9, F10 and F11) starts a short preview round
-- with pretend kills, to see it all without a game.

local FONT = 'assets/fonts/display.png'
local ADV = 11

local WARMUP = 10           -- seconds
local ROUND = 120
local AFTER = 6             -- seconds the result shows before the next warm-up
local MINE = 'yellow'
local OTHERS = { 'blue', '#ff7a5e', '#9bff6a', '#b48cff' }

-- Images take a hex `tint` only, so team colour names map to their hex here.
local HEX = { yellow = '#ffd84d', blue = '#5ea8ff', green = '#7dff7d', red = '#ff5a5a', white = '#ffffff' }
local function hex(c) return HEX[c] or c end

local KEY
local CLOCK = 0
local PHASE = 'warmup'      -- 'warmup', 'round' or 'over'
local ENDS = WARMUP         -- CLOCK when the phase ends
local NUMBER = 1            -- the round's number
local SCORE = {}            -- freq -> points this round
local POPS = {}             -- "+1"s rising from a bar: { id, freq, born }
local POP_ID = 0
local RESULT                -- the last round's result: { text, colour }
local LAST_SECOND           -- the whole second last ticked
local PREVIEW = false
local QUEUE = {}            -- the preview's pretend kills: { at, freq }
local SRV                   -- the zone's game from its last HUD_STATE, with `at` = CLOCK when it came
local BANNER                -- the zone's banner: { id, text, colour, til }
local BANNER_ID = 0
local STALE = 15            -- seconds without HUD_STATE before the pack's own round comes back

---------------------------------------------------------------- game-hud DATA

local NONE = 0xFFFF
local PHASES = { [0] = 'none', 'warmup', 'playing', 'over' }
local STYLES = { [0] = 'info', 'win', 'alert' }

local function u16(p, i)
  local a, b = p:byte(i, i + 1)
  return a + b * 256
end

local function u32(p, i)
  local a, b, c, d = p:byte(i, i + 3)
  return a + b * 256 + c * 65536 + d * 16777216
end

local function i16(p, i)
  local v = u16(p, i)
  return v >= 32768 and v - 65536 or v
end

local function i32(p, i)
  local v = u32(p, i)
  return v >= 2147483648 and v - 4294967296 or v
end

-- Whether `s` is UTF-8 (no overlong forms, surrogates or values past U+10FFFF).
local function utf8_ok(s)
  local i, n = 1, #s
  while i <= n do
    local c = s:byte(i)
    local len
    if c < 0x80 then len = 1
    elseif c >= 0xC2 and c <= 0xDF then len = 2
    elseif c >= 0xE0 and c <= 0xEF then len = 3
    elseif c >= 0xF0 and c <= 0xF4 then len = 4
    else return false end
    if i + len - 1 > n then return false end
    for k = 1, len - 1 do
      local b = s:byte(i + k)
      if b < 0x80 or b > 0xBF then return false end
    end
    local b = s:byte(i + 1)
    if (c == 0xE0 and b < 0xA0) or (c == 0xED and b > 0x9F)
      or (c == 0xF0 and b < 0x90) or (c == 0xF4 and b > 0x8F) then
      return false
    end
    i = i + len
  end
  return true
end

local function team_or_none(f)
  if f == NONE then return nil end
  return f
end

-- A game-hud payload as a table (the spec's `decode` result, with nil for a
-- freq or pid of 0xFFFF), or nil and the spec's error code. A global, so the
-- tests run the spec's vectors through it.
function decode(p)
  local n = #p
  if n < 1 then return nil, 'truncated' end
  local t = p:byte(1)
  if t == 0x01 then
    if n < 10 then return nil, 'truncated' end
    local phase, flags, ms, len = p:byte(2), p:byte(9), u32(p, 5), p:byte(10)
    local shown, running, up = flags % 2 == 1, math.floor(flags / 2) % 2 == 1, flags >= 4
    if phase > 3 or flags > 7 or ((running or up) and not shown)
      or (not shown and ms ~= 0) or len > 64 then
      return nil, 'malformed'
    end
    if n < 11 + len then return nil, 'truncated' end
    local objective = p:sub(11, 10 + len)
    if not utf8_ok(objective) then return nil, 'malformed' end
    local count = p:byte(11 + len)
    if count > 8 then return nil, 'malformed' end
    if n < 11 + len + 6 * count then return nil, 'truncated' end
    local rows, seen = {}, {}
    for k = 0, count - 1 do
      local at = 12 + len + 6 * k
      local f, score = u16(p, at), i32(p, at + 2)
      local prev = rows[#rows]
      if f > 9999 or seen[f]
        or (prev and (score > prev.score or (score == prev.score and f < prev.freq))) then
        return nil, 'malformed'
      end
      seen[f] = true
      rows[#rows + 1] = { freq = f, score = score }
    end
    local timer
    if shown then
      timer = { ms = ms, running = running, up = up }
    end
    return {
      msg = 'state', phase = PHASES[phase], round = u16(p, 3), timer = timer,
      objective = objective, scores = rows,
    }
  elseif t == 0x02 then
    if n < 7 then return nil, 'truncated' end
    local style, f, ms, len = p:byte(2), u16(p, 3), u16(p, 5), p:byte(7)
    if style > 2 or (f ~= NONE and f > 9999) or ms < 100 or ms > 60000
      or len == 0 or len > 64 then
      return nil, 'malformed'
    end
    if n < 7 + len then return nil, 'truncated' end
    local text = p:sub(8, 7 + len)
    if not utf8_ok(text) then return nil, 'malformed' end
    return { msg = 'banner', style = STYLES[style], freq = team_or_none(f), ms = ms, text = text }
  elseif t == 0x03 then
    if n < 7 then return nil, 'truncated' end
    local f, delta = u16(p, 2), i16(p, 4)
    if f > 9999 or delta == 0 then return nil, 'malformed' end
    return { msg = 'point', freq = f, delta = delta, pid = team_or_none(u16(p, 6)) }
  end
  -- HUD_MARKER and HUD_TRACK (0.2.0) included: this pack draws neither
  return nil, 'unknown_msg'
end

function on_load()
  for _, k in ipairs({ 'F9', 'F10', 'F11' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  print('Round HUD: ' .. (KEY and (KEY .. ' starts a preview round') or 'no free key for the preview'))
end

local function my_freq()
  local me = oss.me()
  return me and me.freq
end

local function colour(freq)
  if freq == my_freq() then return MINE end
  return OTHERS[(freq or 0) % #OTHERS + 1]
end

-- The clock of the zone's game now, in seconds, or nil when it has none.
local function server_clock()
  local t = SRV and SRV.timer
  if not t then return nil end
  local ms = t.ms
  if t.running then
    local gone = (CLOCK - SRV.at) * 1000
    ms = t.up and ms + gone or math.max(0, ms - gone)
  end
  return ms / 1000
end

-- The teams to show: yours first, then every team that has scored or has
-- players, at most four.
local function teams()
  local seen, list = {}, {}
  local function add(f)
    if f ~= nil and not seen[f] and #list < 4 then
      seen[f] = true
      list[#list + 1] = f
    end
  end
  add(my_freq())
  for f in pairs(SCORE) do add(f) end
  for _, p in ipairs(oss.players()) do
    if p.freq and p.freq < 100 then add(p.freq) end
  end
  table.sort(list, function(a, b)
    if a == my_freq() then return true end
    if b == my_freq() then return false end
    return a < b
  end)
  return list
end

local function begin(phase, secs)
  PHASE, ENDS = phase, CLOCK + secs
  LAST_SECOND = nil
end

local function finish()
  local best, top, tie = nil, -1, false
  for f, s in pairs(SCORE) do
    if s > top then
      best, top, tie = f, s, false
    elseif s == top then
      tie = true
    end
  end
  if not best or tie then
    RESULT = { text = 'DRAW', colour = 'white' }
  elseif best == my_freq() then
    RESULT = { text = 'YOUR TEAM WINS', colour = MINE }
  else
    RESULT = { text = 'TEAM ' .. best .. ' WINS', colour = colour(best) }
  end
  oss.sound('sounds/end.wav', { volume = 0.9 })
  begin('over', AFTER)
end

-- A "+N" rising from a team's bar, with its sound.
local function pop(freq, delta)
  POP_ID = POP_ID + 1
  POPS[#POPS + 1] = { id = POP_ID, freq = freq, born = CLOCK, text = (delta > 0 and '+' or '') .. delta }
  -- Higher for your team, lower for the others.
  oss.sound('sounds/point.wav', { volume = 0.7, pitch = freq == my_freq() and 1.25 or 0.85 })
end

local function point(freq)
  if PHASE ~= 'round' or freq == nil then return end
  SCORE[freq] = (SCORE[freq] or 0) + 1
  pop(freq, 1)
end

-- The zone's game is over or gone: the pack's own round starts again.
local function own_round()
  SRV, BANNER = nil, nil
  SCORE, POPS, QUEUE = {}, {}, {}
  PREVIEW = false
  begin('warmup', WARMUP)
end

function on_ext(payload)
  local m = decode(payload)
  if not m then return end
  if m.msg == 'state' then
    local was = SRV and SRV.phase
    if not SRV then SCORE, POPS, QUEUE, PREVIEW = {}, {}, {}, false end
    m.at = CLOCK
    SRV = m
    LAST_SECOND = was == m.phase and LAST_SECOND or nil
    if was ~= m.phase then
      if m.phase == 'playing' and was then
        oss.sound('sounds/go.wav', { volume = 0.9 })
      elseif m.phase == 'over' then
        oss.sound('sounds/end.wav', { volume = 0.9 })
      end
    end
  elseif m.msg == 'banner' then
    BANNER_ID = BANNER_ID + 1
    local c = ({ info = 'white', win = m.freq and colour(m.freq) or 'green', alert = 'red' })[m.style]
    BANNER = { id = BANNER_ID, text = m.text, colour = c, til = CLOCK + m.ms / 1000 }
  elseif m.msg == 'point' then
    pop(m.freq, m.delta)
  end
end

function on_arena_leave()
  if SRV then own_round() end
end

function on_kill(ev)
  if SRV then return end
  if ev.killer and ev.killed and ev.killer.freq ~= ev.killed.freq then
    point(ev.killer.freq)
  end
end

local function start_preview()
  PREVIEW = true
  SCORE, POPS, QUEUE = {}, {}, {}
  NUMBER = 1
  begin('warmup', 4)
  local mine = my_freq() or 0
  local other = mine == 1 and 2 or 1
  local kills = { mine, other, mine, mine, other, other, mine, other, mine, mine }
  for i, f in ipairs(kills) do
    QUEUE[#QUEUE + 1] = { at = CLOCK + 4.6 + i * 1.3, freq = f }
  end
end

function on_ui_event(ev)
  -- no preview while the zone runs the game
  if ev.kind == 'key' and ev.key == KEY and ev.down and not SRV then
    start_preview()
  end
end

-- The zone's game on a tick: back to the pack's own round once it has gone
-- quiet, and a tick each second of its countdown's last ten.
local function server_tick()
  if CLOCK - SRV.at >= STALE then
    own_round()
    return
  end
  local secs, t = server_clock(), SRV.timer
  if secs and SRV.phase == 'playing' and t.running and not t.up then
    local second = math.ceil(secs)
    if second <= 10 and second >= 1 and second ~= LAST_SECOND then
      LAST_SECOND = second
      oss.sound('sounds/tick.wav', { volume = 0.6, pitch = 1.3 })
    end
  end
  if BANNER and CLOCK >= BANNER.til then BANNER = nil end
end

local function forget_pops()
  local keep = {}
  for _, p in ipairs(POPS) do
    if CLOCK - p.born < 1.2 then keep[#keep + 1] = p end
  end
  POPS = keep
end

function on_tick(dt)
  CLOCK = CLOCK + dt
  if SRV then
    server_tick()
    forget_pops()
    return
  end
  local waiting = {}
  for _, q in ipairs(QUEUE) do
    if CLOCK >= q.at then point(q.freq) else waiting[#waiting + 1] = q end
  end
  QUEUE = waiting
  local left = ENDS - CLOCK
  local second = math.ceil(left)
  if PHASE == 'warmup' then
    if second <= 3 and second >= 1 and second ~= LAST_SECOND then
      LAST_SECOND = second
      oss.sound('sounds/tick.wav', { volume = 0.8 })
    end
    if left <= 0 then
      SCORE, POPS = {}, {}
      oss.sound('sounds/go.wav', { volume = 0.9 })
      begin('round', PREVIEW and 16 or ROUND)
    end
  elseif PHASE == 'round' then
    if second <= 10 and second >= 1 and second ~= LAST_SECOND then
      LAST_SECOND = second
      oss.sound('sounds/tick.wav', { volume = 0.6, pitch = 1.3 })
    end
    if left <= 0 then finish() end
  elseif PHASE == 'over' and left <= 0 then
    PREVIEW = false
    NUMBER = NUMBER + 1
    begin('warmup', WARMUP)
  end
  forget_pops()
end

local function font(extra)
  local o = { font = FONT, font_advance = ADV }
  for k, v in pairs(extra or {}) do o[k] = v end
  return o
end

local function clock_text(secs)
  secs = math.max(0, math.ceil(secs))
  return string.format('%d:%02d', math.floor(secs / 60), secs % 60)
end

-- The bars under the clock, one per team, with its score: the teams of
-- `only` in its order, or else the teams to show and any that scored.
local function bars(ui, cx, y, scores, max, only)
  local list = only or teams()
  for f in pairs(scores) do
    local found = false
    for _, g in ipairs(list) do found = found or g == f end
    if not found and #list < 4 then list[#list + 1] = f end
  end
  local w, gap = 150, 12
  local x0 = cx - (#list * w + (#list - 1) * gap) / 2
  for i, f in ipairs(list) do
    local x = x0 + (i - 1) * (w + gap)
    local s = scores[f] or 0
    local c = colour(f)
    ui.rect(x, y, w, 10, { fill = true, color = '#0a1020c0' })
    ui.image('assets/img/bar.png', x, y, math.max(2, w * math.min(1, s / math.max(1, max))), 10, {
      tint = hex(c), key = 'bar' .. f, ease = 0.3,
    })
    ui.text(x, y + 14, f == my_freq() and 'YOU' or ('TEAM ' .. f), font({ color = c, scale = 0.75, pivot = { 0, 0 } }))
    ui.text(x + w, y + 12, tostring(s), font({
      color = c, align = 'right', pivot = { 1, 0 }, key = 'score' .. f .. '_' .. s, ease = 0.25,
      from = { scale = 1.8 },
    }))
    for _, p in ipairs(POPS) do
      if p.freq == f then
        ui.text(x + w + 14, y - 4, p.text or '+1', font({
          color = c, alpha = 0, key = 'pop' .. p.id, ease = 1.1,
          from = { y = y + 14, alpha = 1, scale = 1.4 },
        }))
      end
    end
  end
end

local function zone_hud(ui, sc)
  local cx = math.floor(ui.width / 2)
  ui.rect(cx - 170, 64, 340, 120, { fill = true, color = '#0a1020b0' })
  ui.text(cx, 70, 'ZONE', font({ align = 'center', pivot = { 0.5, 0 }, color = '#9aa6d0', scale = 0.75 }))
  if sc.timer then
    ui.text(cx, 84, clock_text(sc.timer), font({ align = 'center', pivot = { 0.5, 0 }, color = 'white', scale = 2.5 }))
  end
  local max = 1
  for _, s in pairs(sc.teams) do max = math.max(max, s) end
  bars(ui, cx, 148, sc.teams, max)
end

local function clock_up(secs)
  secs = math.max(0, math.floor(secs))
  return string.format('%d:%02d', math.floor(secs / 60), secs % 60)
end

-- The zone's game, from its last HUD_STATE.
local function server_hud(ui)
  local cx = math.floor(ui.width / 2)
  local s = SRV
  local numbered = s.round > 0 and (' ' .. s.round) or ''
  local phase = ({
    none = 'GAME', warmup = 'WARM-UP',
    playing = s.round > 0 and ('ROUND' .. numbered) or 'PLAYING',
    over = s.round > 0 and ('ROUND' .. numbered .. ' OVER') or 'GAME OVER',
  })[s.phase]
  ui.rect(cx - 170, 64, 340, 120, { fill = true, color = '#0a1020b0' })
  ui.text(cx, 70, phase, font({ align = 'center', pivot = { 0.5, 0 }, color = '#9aa6d0', scale = 0.75 }))
  local secs = server_clock()
  if secs then
    local t = s.timer
    local urgent = s.phase == 'playing' and t.running and not t.up and secs <= 10
    ui.text(cx, 84, t.up and clock_up(secs) or clock_text(secs), font({
      align = 'center', pivot = { 0.5, 0 }, scale = 2.5, color = urgent and 'red' or 'white',
      key = urgent and 'urgent' or 'clock', pulse = urgent and { rate = 1, scale = 0.12 } or nil,
    }))
  end
  if s.objective ~= '' then
    ui.text(cx, 130, s.objective, font({ align = 'center', pivot = { 0.5, 0 }, color = '#9aa6d0', scale = 0.75 }))
  end
  local scores, order, max = {}, {}, 1
  for i, r in ipairs(s.scores) do
    if i > 4 then break end
    scores[r.freq] = r.score
    order[#order + 1] = r.freq
    max = math.max(max, r.score)
  end
  bars(ui, cx, 148, scores, max, order)
  if BANNER then
    local cy = math.floor(ui.height * 0.38)
    ui.image('assets/img/streak.png', cx - 360, cy - 50, 720, 140, {
      tint = hex(BANNER.colour), blend = 'add', alpha = 0.5, key = 'bannerstreak' .. BANNER.id, ease = 0.4,
      from = { alpha = 0, scale = 0.2 },
    })
    ui.text(cx, cy, BANNER.text, font({
      align = 'center', scale = 3, color = BANNER.colour, key = 'banner' .. BANNER.id, ease = 0.35,
      from = { y = cy + 40, alpha = 0 },
    }))
  end
end

function on_draw_hud(ui)
  if SRV then
    server_hud(ui)
    return
  end
  local sc = oss.scores()
  if sc and (sc.timer or next(sc.teams or {})) then
    zone_hud(ui, sc)
    return
  end
  local cx = math.floor(ui.width / 2)
  local left = ENDS - CLOCK
  local phase = ({ warmup = 'WARM-UP', round = 'ROUND ' .. NUMBER, over = 'ROUND OVER' })[PHASE]
  if PREVIEW then phase = 'PREVIEW ' .. phase end
  ui.rect(cx - 170, 64, 340, 120, { fill = true, color = '#0a1020b0' })
  ui.text(cx, 70, phase, font({ align = 'center', pivot = { 0.5, 0 }, color = '#9aa6d0', scale = 0.75 }))
  local urgent = PHASE == 'round' and left <= 10
  ui.text(cx, 84, clock_text(left), font({
    align = 'center', pivot = { 0.5, 0 }, scale = 2.5, color = urgent and 'red' or 'white',
    key = urgent and 'urgent' or 'clock', pulse = urgent and { rate = 1, scale = 0.12 } or nil,
  }))
  ui.text(cx, 130, 'MOST KILLS WINS THE ROUND', font({ align = 'center', pivot = { 0.5, 0 }, color = '#9aa6d0', scale = 0.75 }))
  local max = 5
  for _, s in pairs(SCORE) do max = math.max(max, s) end
  bars(ui, cx, 148, SCORE, max)

  local cy = math.floor(ui.height * 0.38)
  -- The countdown: 3, 2, 1, each big and shrinking, then GO.
  if PHASE == 'warmup' and left <= 3 then
    local n = math.ceil(left)
    ui.text(cx, cy, tostring(n), font({
      align = 'center', scale = 6, color = 'white', alpha = 0.9, key = 'count' .. NUMBER .. '_' .. n,
      ease = 0.5, from = { scale = 12, alpha = 0 },
    }))
  elseif PHASE == 'round' and ENDS - CLOCK > (PREVIEW and 16 or ROUND) - 1.2 then
    ui.image('assets/img/streak.png', cx - 320, cy - 40, 640, 120, {
      tint = hex('green'), blend = 'add', alpha = 0, key = 'gostreak' .. NUMBER, ease = 1,
      from = { alpha = 0.9, scale = 0.4 },
    })
    ui.text(cx, cy, 'GO!', font({
      align = 'center', scale = 6, color = 'green', key = 'go' .. NUMBER, ease = 0.25,
      from = { scale = 2, alpha = 0 },
    }))
  elseif PHASE == 'over' and RESULT then
    ui.image('assets/img/streak.png', cx - 360, cy - 50, 720, 140, {
      tint = hex(RESULT.colour), blend = 'add', alpha = 0.5, key = 'endstreak' .. NUMBER, ease = 0.4,
      from = { alpha = 0, scale = 0.2 },
    })
    ui.text(cx, cy, RESULT.text, font({
      align = 'center', scale = 3.5, color = RESULT.colour, key = 'result' .. NUMBER, ease = 0.35,
      from = { y = cy + 40, alpha = 0 },
    }))
    ui.text(cx, cy + 50, 'NEXT ROUND IN ' .. math.ceil(left), font({ align = 'center', color = '#9aa6d0' }))
  end
end
