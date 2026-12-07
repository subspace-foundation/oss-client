-- foundation.round-hud: a game-mode HUD made by a pack (API 2).
--
-- The pack runs timed rounds on the client: a warm-up that counts down
-- 3, 2, 1 and GO, a two-minute round in which every kill scores a point for
-- the killer's team, and a banner for the team that won. At the top of the
-- screen are the phase, the clock, the objective and a bar for each team;
-- a "+1" rises from a team's bar when it scores. The last ten seconds turn
-- the clock red, with a tick each second.
--
-- When the zone shows a timer or team scores (`oss.scores()`), the HUD
-- shows those instead of its own: then the zone runs the game, and the pack
-- only draws it. Colours follow the client's team colours: yellow for your
-- team, blue for the others.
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

local function point(freq)
  if PHASE ~= 'round' or freq == nil then return end
  SCORE[freq] = (SCORE[freq] or 0) + 1
  POP_ID = POP_ID + 1
  POPS[#POPS + 1] = { id = POP_ID, freq = freq, born = CLOCK }
  -- Higher for your team, lower for the others.
  oss.sound('sounds/point.wav', { volume = 0.7, pitch = freq == my_freq() and 1.25 or 0.85 })
end

function on_kill(ev)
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
  if ev.kind == 'key' and ev.key == KEY and ev.down then
    start_preview()
  end
end

function on_tick(dt)
  CLOCK = CLOCK + dt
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
  local keep = {}
  for _, p in ipairs(POPS) do
    if CLOCK - p.born < 1.2 then keep[#keep + 1] = p end
  end
  POPS = keep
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

-- The bars under the clock, one per team, with its score.
local function bars(ui, cx, y, scores, max)
  local list = teams()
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
        ui.text(x + w + 14, y - 4, '+1', font({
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

function on_draw_hud(ui)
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
