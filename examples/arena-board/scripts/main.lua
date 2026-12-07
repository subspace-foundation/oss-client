-- foundation.arena-board: a showcase of what a pack can read of the game
-- (API 2), and only what the player's own screen already shows.
--
-- * The board, at the right: the team scores the client shows
--   (`oss.scores()`), or else each team's points added up from the stat box
--   (`oss.players()`), with a bar of how many players each team has, and
--   the top pilots by points. Your own team and row are picked out.
-- * In view, at the bottom: how the ships the client draws right now
--   (`oss.visible_players()`) split between the teams.
-- * Flags and balls (`oss.flags()`, `oss.balls()`): a marker on each one
--   on screen, and an arrow at the screen's edge for each one only on the
--   radar, in its owner's colour.
-- * A banner for a goal (`on_goal`) and a flag game won (`on_flag_victory`).
--
-- Team colours are the colour names "yellow" (yours) and "blue" (others),
-- so they follow the player's palette. A key (the first free of F9, F10 and
-- F11) turns on a preview: a few pretend players, flags and a ball round
-- your ship, so the board can be seen offline.

local FONT = 'assets/fonts/display.png'
local ADV = 11
local GLASS = '#0a1020d0'
local DIM = '#9aa6d0'
local MINE_HEX = '#ffd84d'
local THEIRS_HEX = '#5e9bff'
local NEUTRAL_HEX = '#c8c8c8'

local KEY
local CLOCK = 0
local PREVIEW = false
local ANCHOR                -- where the preview's flags and balls are, in the world
local BANNER                -- { id, title, sub, mine, born }

function on_load()
  for _, k in ipairs({ 'F9', 'F10', 'F11' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  print('Arena Board: ' .. (KEY and (KEY .. ' turns the preview on and off') or 'no free key for the preview'))
end

function on_tick(dt)
  CLOCK = CLOCK + dt
  if BANNER and CLOCK - BANNER.born > 3.5 then BANNER = nil end
end

local function font(extra)
  local o = { font = FONT, font_advance = ADV }
  for k, v in pairs(extra or {}) do o[k] = v end
  return o
end

local function my_freq()
  local me = oss.me()
  return me and me.freq
end

local function banner(title, sub, mine)
  BANNER = { id = (BANNER and BANNER.id or 0) + 1, title = title, sub = sub, mine = mine, born = CLOCK }
end

function on_goal(ev)
  local mine = ev.freq == my_freq()
  banner(mine and 'GOAL!' or 'GOAL AGAINST', 'FREQ ' .. ev.freq, mine)
end

function on_flag_victory(ev)
  local mine = ev.freq == my_freq()
  banner(mine and 'FLAG VICTORY' or 'FLAGS LOST', ev.points .. ' POINTS', mine)
end

-- The preview's pretend arena: players with numbers, and flags and a ball
-- placed round the player's ship.
local PRETEND = {
  { name = 'Vortex', freq = 0, kills = 14, deaths = 6, points = 2210 },
  { name = 'Kestrel', freq = 1, kills = 11, deaths = 9, points = 1870 },
  { name = 'Ember', freq = 1, kills = 9, deaths = 4, points = 1650 },
  { name = 'Nova', freq = 0, kills = 7, deaths = 7, points = 1320 },
  { name = 'Halcyon', freq = 1, kills = 5, deaths = 8, points = 940 },
  { name = 'Quill', freq = 0, kills = 3, deaths = 5, points = 610 },
}

function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == KEY and ev.down then
    PREVIEW = not PREVIEW
    local me = oss.me()
    ANCHOR = me and me.x and { x = me.x, y = me.y } or { x = 8192, y = 8192 }
    if PREVIEW then
      banner('GOAL!', 'PREVIEW', true)
    end
  end
end

local function state()
  local me = oss.me()
  local mf = me and me.freq or 0
  local players = oss.players()
  local visible = oss.visible_players()
  local flags, balls = oss.flags(), oss.balls()
  local scores = oss.scores()
  if PREVIEW and me and me.x then
    players = {}
    for i, p in ipairs(PRETEND) do
      players[i] = { pid = 100 + i, name = p.name, freq = (p.freq + mf) % 2 == 0 and mf or mf + 1,
        kills = p.kills, deaths = p.deaths, points = p.points }
    end
    players[#players + 1] = { pid = me.pid, name = me.name or 'You', freq = mf, kills = 8, deaths = 3, points = 1490 }
    visible = { { pid = me.pid, name = me.name or 'You', ship = me.ship or 0, freq = mf, x = me.x, y = me.y, on_screen = true } }
    for i = 1, 5 do
      visible[#visible + 1] = { pid = 100 + i, name = PRETEND[i].name, ship = 0, freq = i % 2 == 0 and mf or mf + 1,
        x = me.x, y = me.y }
    end
    -- The flags and balls stay where the preview began, so flying away
    -- shows their arrows at the edge of the screen.
    local a = ANCHOR
    local t = CLOCK * 0.4
    flags = {
      { id = 1, x = a.x + math.cos(t) * 260, y = a.y + math.sin(t) * 160, freq = mf },
      { id = 2, x = a.x + 2600, y = a.y - 900, freq = mf + 1 },
      { id = 3, x = a.x - 1800, y = a.y + 1400 },
    }
    balls = {
      { id = 1, x = a.x - 300 + math.sin(t * 2) * 80, y = a.y - 120 },
      { id = 2, x = a.x + 500, y = a.y + 2400 },
    }
    scores = { teams = { [mf] = 3, [mf + 1] = 2 } }
  end
  return players, visible, flags, balls, scores, mf
end

local function team_hex(freq, mf)
  if freq == nil then return NEUTRAL_HEX end
  return freq == mf and MINE_HEX or THEIRS_HEX
end

local function board(ui, players, scores, mf)
  local teams = {}
  local order = {}
  for _, p in ipairs(players) do
    if p.freq ~= nil and p.freq < 8000 then -- spectators sit on a high freq
      local t = teams[p.freq]
      if not t then
        t = { freq = p.freq, count = 0, points = 0, kills = 0 }
        teams[p.freq] = t
        order[#order + 1] = t
      end
      t.count = t.count + 1
      t.points = t.points + (p.points or 0)
      t.kills = t.kills + (p.kills or 0)
    end
  end
  local shown = scores and scores.teams and next(scores.teams) ~= nil
  for _, t in ipairs(order) do
    t.score = shown and (scores.teams[t.freq] or 0) or t.points
  end
  table.sort(order, function(a, b) return a.score > b.score end)
  local w = 250
  local x = ui.width - w - 16
  local y = 120
  local rows = math.min(#order, 4)
  local pilots = {}
  for _, p in ipairs(players) do
    if p.points and p.freq and p.freq < 8000 then pilots[#pilots + 1] = p end
  end
  table.sort(pilots, function(a, b) return a.points > b.points end)
  local np = math.min(#pilots, 6)
  local h = 34 + rows * 30 + (np > 0 and (22 + np * 18) or 0) + 8
  ui.rect(x, y, w, h, { fill = true, color = GLASS, key = 'bg', ease = 0.2 })
  ui.rect(x, y, w, 2, { fill = true, color = MINE_HEX, blend = 'add', alpha = 0.8 })
  ui.text(x + 10, y + 8, 'ARENA BOARD', font({ color = '#e8ecff' }))
  ui.text(x + w - 10, y + 10, shown and 'SCORE' or 'POINTS', font({ align = 'right', color = DIM, scale = 0.75, pivot = { 1, 0 } }))
  y = y + 34
  local total = 0
  for _, t in ipairs(order) do total = total + t.count end
  for i = 1, rows do
    local t = order[i]
    local mine = t.freq == mf
    local hex = team_hex(t.freq, mf)
    ui.text(x + 10, y, (mine and 'YOUR TEAM' or ('FREQ ' .. t.freq)), {
      color = mine and 'yellow' or 'blue',
    })
    ui.text(x + w - 10, y - 2, tostring(t.score), font({
      align = 'right', color = hex, scale = 1.25, pivot = { 1, 0 },
      key = 'score' .. t.freq .. ':' .. t.score, ease = 0.25, from = { scale = 2.5, alpha = 0 },
    }))
    local bw = math.floor((w - 20) * t.count / math.max(1, total))
    ui.rect(x + 10, y + 16, w - 20, 5, { fill = true, color = '#ffffff18' })
    ui.image('assets/img/bar.png', x + 10, y + 16, math.max(3, bw), 5, {
      tint = hex, key = 'bar' .. t.freq, ease = 0.4,
    })
    ui.text(x + 10 + bw + 4, y + 12, t.count .. '', { color = 'white' })
    y = y + 30
  end
  if np > 0 then
    y = y + 4
    ui.text(x + 10, y, 'TOP PILOTS', font({ color = DIM, scale = 0.75, pivot = { 0, 0 } }))
    ui.text(x + w - 10, y, 'K / D', font({ align = 'right', color = DIM, scale = 0.75, pivot = { 1, 0 } }))
    y = y + 18
    local me = oss.me()
    for i = 1, np do
      local p = pilots[i]
      local own = me and p.pid == me.pid
      if own then
        ui.rect(x + 4, y - 2, w - 8, 17, { fill = true, color = MINE_HEX, alpha = 0.18 })
      end
      ui.text(x + 10, y, i .. '. ' .. (p.name or '?'), { color = p.freq == mf and 'yellow' or 'blue' })
      ui.text(x + w - 10, y, (p.kills or 0) .. ' / ' .. (p.deaths or 0), { align = 'right', color = 'white' })
      y = y + 18
    end
  end
end

-- The ships on screen and on the radar, split by team, under the board's
-- feet at the bottom of the screen.
local function in_view(ui, visible, mf)
  local mine, theirs = 0, 0
  for _, p in ipairs(visible) do
    if p.freq == mf then mine = mine + 1 else theirs = theirs + 1 end
  end
  local n = mine + theirs
  if n == 0 then return end
  local w = 320
  local x = math.floor(ui.width / 2 - w / 2)
  local y = ui.height - 120
  local split = math.floor(w * mine / n)
  ui.text(x + w / 2, y - 16, 'IN VIEW', font({ align = 'center', color = DIM, scale = 0.75 }))
  ui.image('assets/img/bar.png', x, y, math.max(3, split), 10, { tint = MINE_HEX, key = 'vm', ease = 0.4 })
  ui.image('assets/img/bar.png', x + split, y, math.max(3, w - split), 10, { tint = THEIRS_HEX, key = 'vt', ease = 0.4 })
  ui.text(x - 8, y - 1, tostring(mine), { align = 'right', color = 'yellow' })
  ui.text(x + w + 8, y - 1, tostring(theirs), { color = 'blue' })
end

-- The angle of (x, y) from the x axis, in every quadrant: Luau's math.atan
-- takes one argument, and this sandbox has no math.atan2.
local function angle_of(y, x)
  if x > 0 then return math.atan(y / x) end
  if x < 0 then return math.atan(y / x) + (y >= 0 and math.pi or -math.pi) end
  if y > 0 then return math.pi / 2 end
  if y < 0 then return -math.pi / 2 end
  return 0
end

-- A marker on what is on screen, an arrow at the edge for what is not.
local function marker(ui, k, wx, wy, hex, icon, label)
  local sx, sy = ui.from_world(wx, wy)
  -- Keep clear of the client's own lines at the top and the chat at the
  -- bottom.
  local left, top, right, bottom = 40, 70, ui.width - 40, ui.height - 150
  if sx >= left and sy >= top and sx <= right and sy <= bottom then
    ui.image('assets/img/glow.png', sx - 22, sy - 22, 44, 44, {
      tint = hex, blend = 'add', alpha = 0.6, key = k .. 'g', pulse = { rate = 1.2, scale = 1.3, alpha = 0.2 },
    })
    ui.image(icon, sx - 10, sy - 30, 20, 20, { tint = hex, key = k .. 'i' })
    ui.text(sx, sy + 14, label, font({ align = 'center', color = hex, scale = 0.75, key = k .. 't' }))
    return
  end
  local cx, cy = (left + right) / 2, (top + bottom) / 2
  local dx, dy = sx - cx, sy - cy
  local f = math.min((right - cx) / math.max(1, math.abs(dx)), (bottom - cy) / math.max(1, math.abs(dy)))
  local ex, ey = cx + dx * f, cy + dy * f
  local angle = angle_of(dy, dx) + math.pi / 2
  ui.image('assets/img/arrow.png', ex - 12, ey - 12, 24, 24, {
    tint = hex, rotate = angle, key = k .. 'a', ease = 0.15, pulse = { rate = 1.5, alpha = 0.5 },
  })
  ui.image(icon, ex - 10 - math.cos(angle - math.pi / 2) * 24, ey - 10 - math.sin(angle - math.pi / 2) * 24, 20, 20, {
    tint = hex, key = k .. 'i', ease = 0.15,
  })
end

local function objects(ui, flags, balls, mf)
  for _, f in ipairs(flags) do
    marker(ui, 'f' .. f.id, f.x, f.y, team_hex(f.freq, mf), 'assets/img/flag.png', 'FLAG')
  end
  for _, b in ipairs(balls) do
    marker(ui, 'b' .. b.id, b.x, b.y, '#ff8c3a', 'assets/img/ball.png', 'BALL')
  end
end

local function show_banner(ui)
  if not BANNER then return end
  local a = CLOCK - BANNER.born > 2.8 and 0 or 1
  local cx, cy = math.floor(ui.width / 2), math.floor(ui.height * 0.26)
  local hex = BANNER.mine and MINE_HEX or THEIRS_HEX
  local k = 'ban' .. BANNER.id
  ui.image('assets/img/streak.png', cx - 260, cy - 50, 520, 100, {
    tint = hex, blend = 'add', alpha = a * 0.8, key = k .. 'g', ease = 0.25, from = { scale = 0.2, alpha = 0 },
  })
  ui.text(cx, cy - 22, BANNER.title, font({
    align = 'center', scale = 3, color = '#ffffff', alpha = a, key = k .. 't', ease = 0.15,
    from = { scale = 5, alpha = 0 },
  }))
  ui.text(cx, cy + 30, BANNER.sub, font({
    align = 'center', color = hex, alpha = a, key = k .. 's', ease = 0.25, from = { y = cy + 50, alpha = 0 },
  }))
end

function on_draw_hud(ui)
  local players, visible, flags, balls, scores, mf = state()
  objects(ui, flags, balls, mf)
  board(ui, players, scores, mf)
  in_view(ui, visible, mf)
  show_banner(ui)
  if PREVIEW then
    ui.text(ui.width - 16, 100, 'PREVIEW: PRETEND PLAYERS', font({ align = 'right', color = DIM, scale = 0.75, pivot = { 1, 0 } }))
  end
end
