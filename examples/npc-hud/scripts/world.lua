-- What the pack draws in the world: telegraphs beneath the ships, and over
-- them the units' tags, markers and bars, the damage numbers, the 0.2.0
-- markers and the players' titles. World shapes are placed in world pixels
-- (a ship's own with `follow`), so they stay on their point at any frame
-- rate; telegraphs are drawn with lines between world points, so they cover
-- the ground they mean at any zoom.

local place = require('place')
local look = require('look')

local M = {}

local DANGER = '#FF4A4A'
local SAFE = '#4AE08A'
local GOLD = '#E8C040'
local DIM = '#20242C'
local MARKS = { offer = '!', turn_in = '?', shop = '$' }
local MARK_COLORS = { offer = '#FFD84D', turn_in = '#FFD84D', shop = '#7FD0FF' }

-- At most this many players' titles are drawn in one frame.
local MAX_TITLES = 64

local function rad(rotation) return rotation * math.pi / 20 end

-- A direction's unit vector: rotation 0 points up (north), clockwise.
local function dir(a) return math.sin(a), -math.cos(a) end

-- An arc of `n` segments round (x, y), radius r, from angle a0 to a1.
local function arc(g, x, y, r, a0, a1, n, opts)
  local px, py
  for k = 0, n do
    local a = a0 + (a1 - a0) * k / n
    local dx, dy = dir(a)
    local qx, qy = x + dx * r, y + dy * r
    if px then g.line(px, py, qx, qy, opts) end
    px, py = qx, qy
  end
end

-- How much detail the telegraphs get, richest first: segments in a whole
-- outline and in a fill ring, how many fill rings, and at most how many
-- stripes fill a line. The spec allows 16 telegraphs and 16 markers at
-- once, and a hook may draw 1000 times, so `M.under` takes the richest level
-- whose drawing fits in BUDGET; the last fits any legal count.
local LEVELS = {
  { edge = 32, soft = 24, rings = 4, stripes = 16 },
  { edge = 24, soft = 16, rings = 2, stripes = 8 },
  { edge = 16, soft = 12, rings = 1, stripes = 4 },
  { edge = 12, soft = 8, rings = 1, stripes = 2 },
  { edge = 8, soft = 0, rings = 0, stripes = 0 },
}
local BUDGET = 900

-- One telegraph at detail level `L`: its outline, and a fill that grows
-- until it lands, then holds bright.
local function telegraph(g, t, clock, key, L)
  local col = t.safe and SAFE or DANGER
  local since = clock - t.at
  local fill = t.ms > 0 and math.min(1, since / (t.ms / 1000)) or 1
  local landed = since >= t.ms / 1000
  local edge = { color = col, width = 2, alpha = landed and 1 or 0.85 }
  local soft = { color = col, width = 8, alpha = landed and 0.45 or 0.22, blend = 'add' }
  local a = rad(t.rotation)
  local fx, fy = dir(a)
  local sx, sy = -fy, fx
  if t.shape == 'line' or t.shape == 'lane' then
    local half = t.size2 / 2
    local len = t.size
    local x0, y0 = t.x, t.y
    local function at(f, s) return x0 + fx * len * f + sx * s, y0 + fy * len * f + sy * s end
    local ax, ay = at(0, -half)
    local bx, by = at(1, -half)
    local cx, cy = at(1, half)
    local dx, dy = at(0, half)
    g.line(ax, ay, bx, by, edge)
    g.line(bx, by, cx, cy, edge)
    g.line(cx, cy, dx, dy, edge)
    g.line(dx, dy, ax, ay, edge)
    -- the fill: stripes along it, as far as the attack has charged
    -- (at the least detail, one stripe down the middle)
    local n = math.min(L.stripes, math.max(2, math.floor(t.size2 / 10)))
    if n == 0 then
      local px, py = at(0, 0)
      local qx, qy = at(fill, 0)
      g.line(px, py, qx, qy, soft)
    end
    for k = 0, n > 0 and n or -1 do
      local s = -half + t.size2 * k / n
      local px, py = at(0, s)
      local qx, qy = at(fill, s)
      g.line(px, py, qx, qy, soft)
    end
    if t.shape == 'lane' then
      -- its direction: a chevron at the far end
      local hx, hy = at(0.92, 0)
      local lx, ly = at(0.84, -half * 0.6)
      local rx, ry = at(0.84, half * 0.6)
      g.line(lx, ly, hx, hy, edge)
      g.line(rx, ry, hx, hy, edge)
    end
  elseif t.shape == 'cone' then
    local span = t.size2 * math.pi / 180
    local a0, a1 = a - span / 2, a + span / 2
    local n = math.max(3, math.min(math.floor(L.edge * 3 / 4), math.floor(t.size2 / 8)))
    local lx, ly = dir(a0)
    local rx, ry = dir(a1)
    g.line(t.x, t.y, t.x + lx * t.size, t.y + ly * t.size, edge)
    g.line(t.x, t.y, t.x + rx * t.size, t.y + ry * t.size, edge)
    arc(g, t.x, t.y, t.size, a0, a1, n, edge)
    for k = 1, L.rings do arc(g, t.x, t.y, t.size * fill * k / L.rings, a0, a1, n, soft) end
  elseif t.shape == 'circle' then
    arc(g, t.x, t.y, t.size, 0, 2 * math.pi, L.edge, edge)
    for k = 1, L.rings do
      arc(g, t.x, t.y, t.size * fill * k / L.rings, 0, 2 * math.pi, L.soft, soft)
    end
  elseif t.shape == 'ring' then
    arc(g, t.x, t.y, t.size, 0, 2 * math.pi, L.edge, edge)
    arc(g, t.x, t.y, t.size2, 0, 2 * math.pi, L.edge, edge)
    local w = t.size - t.size2
    local rings = math.min(3, L.rings)
    for k = 1, rings do
      arc(g, t.x, t.y, t.size2 + w * fill * k / rings, 0, 2 * math.pi, L.soft, soft)
    end
  end
  -- where it comes from
  g.rect(t.x - 3, t.y - 3, 6, 6, { color = col, fill = true, key = key, pulse = { rate = 4, alpha = 0.3 } })
end

-- A 0.2.0 marker at detail level `L`: a ring for a zone, a diamond for an
-- object or waypoint.
local function marker(g, id, m, L)
  local col = m.state == 'contested' and DANGER or '#7FD0FF'
  if m.radius > 0 then
    arc(g, m.x, m.y, m.radius, 0, 2 * math.pi, math.max(8, L.soft), { color = col, alpha = 0.6, width = 2 })
  end
  local s = m.kind == 'waypoint' and 8 or 6
  g.line(m.x, m.y - s, m.x + s, m.y, { color = col, width = 2 })
  g.line(m.x + s, m.y, m.x, m.y + s, { color = col, width = 2 })
  g.line(m.x, m.y + s, m.x - s, m.y, { color = col, width = 2 })
  g.line(m.x - s, m.y, m.x, m.y - s, { color = col, width = 2, key = 'mm' .. id })
end

local function sorted_ids(t)
  local ids = {}
  for id in pairs(t) do ids[#ids + 1] = id end
  table.sort(ids)
  return ids
end

local function draw_all(g, S, L)
  for _, id in ipairs(sorted_ids(S.telegraphs)) do
    telegraph(g, S.telegraphs[id], S.clock, 'tg' .. id, L)
  end
  for _, id in ipairs(sorted_ids(S.markers)) do marker(g, id, S.markers[id], L) end
end

-- What decides the drawing's size: which telegraphs and markers there are,
-- their shapes and widths (not their fill, which moves every frame).
local function signature(S)
  local parts = {}
  for _, id in ipairs(sorted_ids(S.telegraphs)) do
    local t = S.telegraphs[id]
    parts[#parts + 1] = id .. t.shape .. ':' .. t.size2
  end
  for _, id in ipairs(sorted_ids(S.markers)) do
    parts[#parts + 1] = 'm' .. id .. (S.markers[id].radius > 0 and 'r' or '')
  end
  return table.concat(parts, ',')
end

-- The richest level whose drawing fits the budget, counted by drawing into a
-- counter (and remembered until the set of shapes changes).
local chosen = { sig = nil, level = LEVELS[1] }
local function level_for(S)
  local sig = signature(S)
  if sig == chosen.sig then return chosen.level end
  local n = 0
  local count = { line = function() n = n + 1 end, rect = function() n = n + 1 end }
  local pick = LEVELS[#LEVELS]
  for _, L in ipairs(LEVELS) do
    n = 0
    draw_all(count, S, L)
    if n <= BUDGET then pick = L break end
  end
  chosen.sig, chosen.level = sig, pick
  return pick
end

function M.under(g, S)
  -- and should a later change outgrow even the last level, stop at the
  -- budget rather than let the hook fail and lose every warning
  local n = 0
  local guard = {
    line = function(...) n = n + 1; if n <= BUDGET then g.line(...) end end,
    rect = function(...) n = n + 1; if n <= BUDGET then g.rect(...) end end,
  }
  draw_all(guard, S, level_for(S))
end

-- Exposed for the tests.
M.LEVELS, M.BUDGET = LEVELS, BUDGET

-- A shape's place: the ship's (`follow`) or the unit's own point.
local function at(u, dx, dy, opts)
  if u.pid then
    opts.follow = u.pid
    return dx, dy, opts
  end
  return u.x + dx, u.y + dy, opts
end

local function overhead(g, S, u)
  local w = u.prominence >= 4 and 64 or 56
  local h = 5
  local col = look.attitude(S.look, u.attitude)
  local frac = u.hp / u.hp_max
  local x, y, o = at(u, -w / 2, place.BAR_DY, {})
  local follow = o.follow
  local key = 'ob' .. u.id
  if u.elite then
    g.rect(x - 2, y - 2, w + 4, h + 4, { color = S.look.elite or GOLD, follow = follow })
  end
  g.rect(x, y, w, h, { color = DIM, fill = true, alpha = 0.85, follow = follow })
  if u.trail > frac then
    g.rect(x + w * frac, y, w * (u.trail - frac), h, { color = '#FFFFFF', fill = true, alpha = 0.8, follow = follow })
  end
  g.rect(x, y, math.max(0, w * frac), h, {
    color = u.defeated and '#606060' or col, fill = true, follow = follow, key = key,
  })
  if u.shielded then
    g.rect(x - 1, y - 1, w + 2, h + 2, { color = '#8FB8FF', follow = follow, pulse = { rate = 1.5, alpha = 0.4 } })
  end
  if u.prominence >= 4 and u.phases > 0 then
    local roman = { 'I', 'II', 'III', 'IV', 'V', 'VI', 'VII', 'VIII' }
    g.text(x + w + 4, y - 4, roman[u.phase] or '', { color = '#FFFFFF', follow = follow })
  end
end

-- Whether a boss banner is naming this unit on the HUD just now: its tag
-- would then draw under the big name wherever the ship is on screen.
local function bannered(S, u)
  local b = S.banner
  return b and b.style == 'boss' and u.prominence >= 4 and u.name:upper() == b.text:upper()
end

function M.over(g, S)
  for _, u in pairs(S.units) do
    if u.prominence >= 1 then
      local col = look.attitude(S.look, u.attitude)
      local alpha = u.defeated and 0.4 or 1
      if S.look.tags and not bannered(S, u) then
        local label = u.name
        if u.level > 0 then label = label .. ' - Lv ' .. u.level end
        if u.elite then label = label .. ' *' end
        local x, y, o = at(u, 0, place.TAG_DY, { color = col, align = 'center', alpha = alpha })
        g.text(x, y, label, o)
      end
      local mark = MARKS[u.marker]
      if mark and not u.defeated then
        local x, y, o = at(u, 0, place.MARK_DY, {
          color = MARK_COLORS[u.marker], align = 'center', font = 'assets/fonts/display.png',
          scale = 1.6, key = 'mk' .. u.id, pulse = { rate = 1.2, alpha = 0.5 },
        })
        g.text(x, y, mark, o)
      end
      if u.prominence >= 2 then overhead(g, S, u) end
    end
  end
  -- damage numbers rise and fade, run by the client from where they start
  for _, n in ipairs(S.numbers) do
    local age = S.clock - n.at
    local big = n.kind == 'kill' or n.kind == 'weak_point'
    -- side by side rather than on top of each other
    local dx = ((n.seq % 3) - 1) * 22
    -- above the overhead bar and the marker, so they never sit on them
    g.text(n.x + dx, n.y + place.NUM_DY, n.text, {
      color = n.color, align = 'center', font = 'assets/fonts/display.png',
      scale = big and 1.4 or 1, key = 'dn' .. n.seq, ease = 0.5,
      from = { x = n.x + dx, y = n.y + place.NUM_FROM_DY, alpha = 1, scale = big and 2.2 or 1.3 },
      alpha = age > 0.7 and 0 or 1,
    })
  end
  -- titles under the players' names
  -- (at most MAX_TITLES of them, whatever the zone sends)
  local shown = 0
  for pid, title in pairs(S.titles) do
    shown = shown + 1
    if shown > MAX_TITLES then break end
    g.text(0, 40, title, { color = '#C8B4FF', align = 'center', follow = pid })
  end
end

return M
