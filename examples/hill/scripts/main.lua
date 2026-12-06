-- foundation.hill: the zone's hill, drawn in the world.
--
-- A zone running the hill module has a ring in the arena that the teams fight
-- over. The server decides everything from the positions it already has: a
-- team alone in the ring takes it, the team holding it scores a point each
-- second, and the first to the target wins the round. This pack only draws
-- what the server sends (spec page `hill`):
--
-- - the ring in the world, yellow when your team holds it, blue when another
--   team does, white when it is free, with a red pulse while it is contested;
-- - an arc around it showing how far a team has got with taking it;
-- - an arrow at the screen's edge pointing to it when it is off screen;
-- - a panel with who holds it, the capture meter and the scores;
-- - a banner and a sound when the ring is taken or lost and a round is won.
--
-- Without the pack the game still plays: the zone announces takes and wins
-- in arena messages.

local SEGMENTS = 40       -- sides of a drawn ring
local STALE = 3           -- seconds without STATE before the hill is hidden
local NONE = 0xFFFF

local hill = nil          -- the last STATE, decoded
local age = 0             -- seconds since it came
local clock = 0
local banner, banner_color, banner_left = nil, 'white', 0
local shown_progress = 0  -- eased toward hill.progress for a smooth arc

---------------------------------------------------------------- messages

local function u16(s, i)
  local a, b = s:byte(i, i + 1)
  return a + b * 256
end

local function freq(v)
  if v == NONE then return nil end
  return v
end

-- Returns a STATE table, an EVENT table, or nil for a payload to ignore.
local function decode(p)
  local t = p:byte(1)
  if t == 0x11 then
    if #p < 16 then return nil end
    local count = p:byte(16)
    if count > 8 or #p < 16 + 4 * count then return nil end
    local flags = p:byte(13)
    local s = {
      msg = 'state',
      x = u16(p, 2), y = u16(p, 4), radius = u16(p, 6),
      owner = freq(u16(p, 8)), capturing = freq(u16(p, 10)),
      progress = p:byte(12),
      contested = flags % 2 == 1, paused = math.floor(flags / 2) % 2 == 1,
      target = u16(p, 14), scores = {},
    }
    if s.radius == 0 or s.target == 0 then return nil end
    for i = 0, count - 1 do
      s.scores[#s.scores + 1] = { freq = u16(p, 17 + 4 * i), score = u16(p, 19 + 4 * i) }
    end
    return s
  elseif t == 0x12 then
    if #p < 4 then return nil end
    local kinds = { 'taken', 'won', 'round' }
    local kind = kinds[p:byte(2)]
    if not kind then return nil end
    return { msg = 'event', kind = kind, freq = freq(u16(p, 3)) }
  end
  return nil
end

---------------------------------------------------------------- events

local function my_freq()
  local me = oss.me()
  return me and me.freq
end

local function team_color(f)
  if f == nil then return 'white' end
  if f == my_freq() then return 'yellow' end
  return 'blue'
end

local function team_name(f)
  if f == my_freq() then return 'Your team' end
  return 'Freq ' .. f
end

local function show(text, color, secs)
  banner, banner_color, banner_left = text, color or 'white', secs or 3
end

local function on_event(e)
  local mine = e.freq ~= nil and e.freq == my_freq()
  if e.kind == 'taken' then
    local before = hill and hill.owner
    if mine then
      show('Your team took the hill!', 'yellow')
      oss.sound('sounds/taken.wav')
    elseif before ~= nil and before == my_freq() then
      show('Freq ' .. e.freq .. ' took the hill from you', 'red')
      oss.sound('sounds/lost.wav')
    else
      show('Freq ' .. e.freq .. ' took the hill', 'blue')
      oss.sound('sounds/lost.wav')
    end
  elseif e.kind == 'won' then
    if mine then
      show('Your team wins the round!', 'yellow', 5)
    else
      show('Freq ' .. e.freq .. ' wins the round', 'blue', 5)
    end
    oss.sound('sounds/won.wav')
  elseif e.kind == 'round' then
    show('New round: take the hill', 'green')
    oss.sound('sounds/round.wav')
  end
end

function on_ext(payload)
  local m = decode(payload)
  if not m then return end
  if m.msg == 'state' then
    hill, age = m, 0
  else
    on_event(m)
  end
end

function on_arena_enter(name)
  hill, banner_left = nil, 0
end

function on_arena_leave()
  hill = nil
end

function on_tick(dt)
  clock = clock + dt
  age = age + dt
  banner_left = math.max(0, banner_left - dt)
  if hill then
    local want = hill.capturing and hill.progress or 0
    shown_progress = shown_progress + (want - shown_progress) * math.min(1, dt * 8)
  end
end

---------------------------------------------------------------- drawing

local function arc(ui, x, y, r, from, to, color)
  local steps = math.max(1, math.ceil((to - from) / (2 * math.pi) * SEGMENTS))
  local px, py = x + math.sin(from) * r, y - math.cos(from) * r
  for i = 1, steps do
    local a = from + (to - from) * i / steps
    local nx, ny = x + math.sin(a) * r, y - math.cos(a) * r
    ui.line(px, py, nx, ny, { color = color })
    px, py = nx, ny
  end
end

local function ring(ui, x, y, r, color)
  arc(ui, x, y, r, 0, 2 * math.pi, color)
end

local function on_screen(ui, x, y, r)
  return x + r >= 0 and y + r >= 0 and x - r <= ui.width and y - r <= ui.height
end

local function edge_arrow(ui, x, y, dist, color)
  local cx, cy = ui.width / 2, ui.height / 2
  local dx, dy = x - cx, y - cy
  local len = math.sqrt(dx * dx + dy * dy)
  if len < 1 then return end
  dx, dy = dx / len, dy / len
  local m = 56
  local sx = math.abs(dx) > 0.001 and (cx - m) / math.abs(dx) or math.huge
  local sy = math.abs(dy) > 0.001 and (cy - m) / math.abs(dy) or math.huge
  local s = math.min(sx, sy)
  local ax, ay = cx + dx * s, cy + dy * s
  local px, py = -dy, dx
  local tipx, tipy = ax + dx * 12, ay + dy * 12
  for _, k in ipairs({ 0, 6 }) do
    ui.line(ax - px * 9 - dx * k, ay - py * 9 - dy * k, tipx - dx * k, tipy - dy * k, { color = color })
    ui.line(ax + px * 9 - dx * k, ay + py * 9 - dy * k, tipx - dx * k, tipy - dy * k, { color = color })
  end
  ui.text(ax - dx * 22, ay - dy * 22 - 6, 'HILL ' .. math.floor(dist / 16 + 0.5),
    { color = color, align = 'center' })
end

local function draw_ring(ui, zoom)
  local x, y = ui.from_world(hill.x, hill.y)
  local r = hill.radius * zoom
  if not on_screen(ui, x, y, r + 24) then
    local me = oss.me()
    local dist = 0
    if me and me.x then
      dist = math.sqrt((hill.x - me.x) ^ 2 + (hill.y - me.y) ^ 2)
    end
    edge_arrow(ui, x, y, dist, hill.contested and 'red' or team_color(hill.owner))
    return
  end
  local color = team_color(hill.owner)
  ring(ui, x, y, r, color)
  ring(ui, x, y, r - 2, color)
  -- tick marks inside the ring, turning slowly, so it reads as a zone
  for i = 0, 11 do
    local a = i * math.pi / 6 + clock * 0.4
    local ix, iy = math.sin(a), -math.cos(a)
    ui.line(x + ix * (r - 10), y + iy * (r - 10), x + ix * (r - 4), y + iy * (r - 4), { color = color })
  end
  if hill.contested then
    local pulse = r + 8 + 4 * math.abs(math.sin(clock * 5))
    ring(ui, x, y, pulse, 'red')
  end
  if hill.capturing and shown_progress > 1 then
    local c = team_color(hill.capturing)
    local to = 2 * math.pi * shown_progress / 255
    arc(ui, x, y, r + 5, 0, to, c)
    arc(ui, x, y, r + 7, 0, to, c)
  end
  local label = hill.owner and team_name(hill.owner) or 'HILL'
  if hill.contested then label = 'CONTESTED' end
  ui.text(x, y - 6, label, { color = hill.contested and 'red' or color, align = 'center' })
end

local function panel(ui)
  local rows = math.min(#hill.scores, 4)
  local w, h = 220, 50 + 14 * math.max(rows, 1)
  local x = math.floor((ui.width - w) / 2)
  local y = 44
  ui.panel(x, y, w, h, { title = 'Hill  (first to ' .. hill.target .. ')' })
  local status, scolor
  if hill.paused then
    status, scolor = 'Round over', 'green'
  elseif hill.contested then
    status, scolor = 'Contested!', 'red'
  elseif hill.owner then
    status, scolor = 'Held by ' .. (hill.owner == my_freq() and 'your team' or ('freq ' .. hill.owner)), team_color(hill.owner)
  else
    status, scolor = 'Free: fly in to take it', 'white'
  end
  ui.text(x + 8, y + 18, status, { color = scolor })
  -- capture meter
  local bx, by, bw = x + 8, y + 32, w - 16
  ui.rect(bx, by, bw, 8, { color = 'white' })
  if hill.capturing and shown_progress > 1 then
    ui.rect(bx + 1, by + 1, math.floor((bw - 2) * shown_progress / 255), 6,
      { color = team_color(hill.capturing), fill = true })
  end
  if rows == 0 then
    ui.text(x + 8, y + 44, 'No points yet', { color = 'white' })
    return
  end
  for i = 1, rows do
    local s = hill.scores[i]
    local ry = y + 44 + 14 * (i - 1)
    local c = team_color(s.freq)
    ui.text(x + 8, ry, s.freq == my_freq() and 'You' or ('Freq ' .. s.freq), { color = c })
    local mw = w - 110
    ui.rect(x + 66, ry + 3, mw, 6, { color = c })
    ui.rect(x + 66, ry + 3, math.floor(mw * math.min(1, s.score / hill.target)), 6, { color = c, fill = true })
    ui.text(x + w - 8, ry, tostring(s.score), { color = c, align = 'right' })
  end
end

function on_draw_hud(ui)
  if hill and age <= STALE then
    local x0 = ui.from_world(0, 0)
    local x1 = ui.from_world(1000, 0)
    local zoom = (x1 - x0) / 1000
    draw_ring(ui, zoom)
    panel(ui)
  end
  if banner_left > 0 and banner then
    local w = ui.text_width(banner) + 24
    local bx = math.floor((ui.width - w) / 2)
    ui.panel(bx, 150, w, 24)
    ui.text(ui.width / 2, 156, banner, { color = banner_color, align = 'center' })
  end
end
