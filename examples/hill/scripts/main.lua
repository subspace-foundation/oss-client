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
--
-- An API 2 pack, so its draw hooks run only when something changed: the ring
-- is drawn in the world, where the client moves it with the camera, and is
-- drawn again on each STATE (at most 10 a second) and event. The HUD runs on
-- each message too, and on every tick only while the ring is off screen or
-- near the edge, for the arrow (see on_draw_hud). Version 1.0.0 drew
-- everything in the HUD on every tick, several hundred lines in a contested
-- fight, and the CPU cap stopped it.

local SEGMENTS = 32       -- sides of a drawn ring
local STALE_MS = 3000     -- without STATE this long, the hill is hidden
local NONE = 0xFFFF

---@class HillScore
---@field freq integer
---@field score integer

---@class HillState
---@field x integer world pixels
---@field y integer world pixels
---@field radius integer pixels
---@field owner integer? the freq holding the ring
---@field capturing integer? the freq taking it
---@field progress integer 0-255
---@field contested boolean
---@field paused boolean
---@field target integer
---@field scores HillScore[] highest first

---@class HillEvent
---@field kind string 'taken', 'won' or 'round'
---@field freq integer?

---@type HillState?
local hill = nil          -- the last STATE, decoded
local stale_timer, banner_timer
local banner, banner_color = nil, 'white'

---------------------------------------------------------------- messages

local function u16(s, i)
  local a, b = s:byte(i, i + 1)
  return a + b * 256
end

local function freq(v)
  if v == NONE then return nil end
  return v
end

-- A STATE payload, or nil for one to ignore.
---@param p string
---@return HillState?
local function decode_state(p)
  if #p < 16 then return nil end
  local count = p:byte(16)
  if count > 8 or #p < 16 + 4 * count then return nil end
  local flags = p:byte(13)
  ---@type HillState
  local s = {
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
end

-- An EVENT payload, or nil for one to ignore.
---@param p string
---@return HillEvent?
local function decode_event(p)
  if #p < 4 then return nil end
  local kinds = { 'taken', 'won', 'round' }
  local kind = kinds[p:byte(2)]
  if not kind then return nil end
  return { kind = kind, freq = freq(u16(p, 3)) }
end

---------------------------------------------------------------- events

-- Your freq, as of the last message: the world hook reads this rather than
-- `oss.me()`, which would make it run on every tick. STATE comes at least
-- once a second, so a team change shows within a second.
local mine = nil

local function my_freq()
  return mine
end

local function note_my_freq()
  local me = oss.me()
  mine = me and me.freq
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

-- A banner for `secs` seconds (3 by default).
local function show(text, color, secs)
  banner, banner_color = text, color or 'white'
  if banner_timer then timer.cancel(banner_timer) end
  banner_timer = timer.after(math.floor((secs or 3) * 1000), function()
    banner_timer, banner = nil, nil
  end)
end

local function forget()
  if stale_timer then timer.cancel(stale_timer) end
  if banner_timer then timer.cancel(banner_timer) end
  hill, banner, stale_timer, banner_timer = nil, nil, nil, nil
end

---@param e HillEvent
local function on_event(e)
  local mine = e.freq ~= nil and e.freq == my_freq()
  if e.kind == 'taken' then
    local before = hill and hill.owner
    if mine then
      show('Your team took the hill!', 'yellow')
      oss.sound('sounds/taken.wav')
    elseif before ~= nil and before == my_freq() then
      show('Freq ' .. tostring(e.freq) .. ' took the hill from you', 'red')
      oss.sound('sounds/lost.wav')
    else
      show('Freq ' .. tostring(e.freq) .. ' took the hill', 'blue')
      oss.sound('sounds/lost.wav')
    end
  elseif e.kind == 'won' then
    if mine then
      show('Your team wins the round!', 'yellow', 5)
    else
      show('Freq ' .. tostring(e.freq) .. ' wins the round', 'blue', 5)
    end
    oss.sound('sounds/won.wav')
  elseif e.kind == 'round' then
    show('New round: take the hill', 'green')
    oss.sound('sounds/round.wav')
  end
end

function on_ext(payload)
  note_my_freq()
  local t = payload:byte(1)
  if t == 0x11 then
    local s = decode_state(payload)
    if s then
      hill = s
      if stale_timer then timer.cancel(stale_timer) end
      stale_timer = timer.after(STALE_MS, function() stale_timer, hill = nil, nil end)
    end
  elseif t == 0x12 then
    local e = decode_event(payload)
    if e then on_event(e) end
  end
end

function on_arena_enter(name)
  forget()
end

function on_arena_leave()
  forget()
end

---------------------------------------------------------------- drawing

-- An arc of the circle around (x, y), in world pixels; angles from straight up,
-- clockwise. `opts` is the lines' options.
local function arc(g, x, y, r, from, to, opts)
  local steps = math.max(1, math.ceil((to - from) / (2 * math.pi) * SEGMENTS))
  local px, py = x + math.sin(from) * r, y - math.cos(from) * r
  for i = 1, steps do
    local a = from + (to - from) * i / steps
    local nx, ny = x + math.sin(a) * r, y - math.cos(a) * r
    g.line(px, py, nx, ny, opts)
    px, py = nx, ny
  end
end

-- The ring, its marks, the red pulse while contested, the capture arc and
-- the label, in the world: the client keeps them in place as the camera
-- moves, and pulses the red ring on its own.
function on_draw_world(g)
  local st = hill
  if not st then return end
  local x, y, r = st.x, st.y, st.radius
  local color = team_color(st.owner)
  arc(g, x, y, r, 0, 2 * math.pi, { color = color, width = 2 })
  -- marks inside the ring, so it reads as a zone
  for i = 0, 7 do
    local a = i * math.pi / 4
    local ix, iy = math.sin(a), -math.cos(a)
    g.line(x + ix * (r - 10), y + iy * (r - 10), x + ix * (r - 4), y + iy * (r - 4), { color = color })
  end
  if st.contested then
    arc(g, x, y, r + 10, 0, 2 * math.pi,
      { color = 'red', width = 2, pulse = { rate = 2.5, alpha = 0.2 } })
  end
  if st.capturing and st.progress > 1 then
    arc(g, x, y, r + 5, 0, 2 * math.pi * st.progress / 255,
      { color = team_color(st.capturing), width = 2 })
  end
  local label = st.owner and team_name(st.owner) or 'HILL'
  if st.contested then label = 'CONTESTED' end
  g.text(x, y - 6, label, { color = st.contested and 'red' or color, align = 'center' })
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

-- Whether the HUD's last look found the ring's centre well inside the screen.
local in_view = false

-- The arrow at the screen's edge while the ring is off screen. Returns
-- whether the ring's centre is well inside the screen, at least 64 units in:
-- from there the ring is a long way from leaving it.
---@param st HillState
local function arrow(ui, st)
  local x, y = ui.from_world(st.x, st.y)
  local x1 = ui.from_world(st.x + 1000, st.y)
  local r = st.radius * (x1 - x) / 1000 + 24
  if x >= 64 and y >= 64 and x <= ui.width - 64 and y <= ui.height - 64 then
    return true
  end
  if x + r >= 0 and y + r >= 0 and x - r <= ui.width and y - r <= ui.height then return false end
  local me = oss.me()
  local dist = 0
  if me and me.x then
    dist = math.sqrt((st.x - me.x) ^ 2 + (st.y - me.y) ^ 2)
  end
  edge_arrow(ui, x, y, dist, st.contested and 'red' or team_color(st.owner))
  return false
end

---@param st HillState
local function panel(ui, st)
  local rows = math.min(#st.scores, 4)
  local w, h = 220, 50 + 14 * math.max(rows, 1)
  local x = math.floor((ui.width - w) / 2)
  local y = 44
  ui.panel(x, y, w, h, { title = 'Hill  (first to ' .. st.target .. ')' })
  local status, scolor
  if st.paused then
    status, scolor = 'Round over', 'green'
  elseif st.contested then
    status, scolor = 'Contested!', 'red'
  elseif st.owner then
    status, scolor = 'Held by ' .. (st.owner == my_freq() and 'your team' or ('freq ' .. tostring(st.owner))), team_color(st.owner)
  else
    status, scolor = 'Free: fly in to take it', 'white'
  end
  ui.text(x + 8, y + 18, status, { color = scolor })
  -- capture meter
  local bx, by, bw = x + 8, y + 32, w - 16
  ui.rect(bx, by, bw, 8, { color = 'white' })
  if st.capturing and st.progress > 1 then
    ui.rect(bx + 1, by + 1, math.floor((bw - 2) * st.progress / 255), 6,
      { color = team_color(st.capturing), fill = true })
  end
  if rows == 0 then
    ui.text(x + 8, y + 44, 'No points yet', { color = 'white' })
    return
  end
  for i = 1, rows do
    local s = st.scores[i]
    local ry = y + 44 + 14 * (i - 1)
    local c = team_color(s.freq)
    ui.text(x + 8, ry, s.freq == my_freq() and 'You' or ('Freq ' .. s.freq), { color = c })
    local mw = w - 110
    ui.rect(x + 66, ry + 3, math.floor(mw * math.min(1, s.score / st.target)), 6, { color = c, fill = true })
    ui.text(x + w - 8, ry, tostring(s.score), { color = c, align = 'right' })
  end
end

function on_draw_hud(ui)
  local st = hill
  if st then
    -- Reading `ui.from_world` makes the HUD run again on every tick. So
    -- while the ring is well in view, the run after a look doesn't look,
    -- and the HUD rests until the next message (STATE comes at least once a
    -- second). Off screen it looks on every tick, to keep the arrow on it.
    if in_view then
      in_view = false
    else
      in_view = arrow(ui, st)
    end
    panel(ui, st)
  end
  if banner then
    local w = ui.text_width(banner) + 24
    local bx = math.floor((ui.width - w) / 2)
    ui.panel(bx, 150, w, 24)
    ui.text(ui.width / 2, 156, banner, { color = banner_color, align = 'center' })
  end
end
