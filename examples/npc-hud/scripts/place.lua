-- Where everything goes. All of the pack's positions are here and nowhere
-- else, so a HUD layout system that moves the client's own parts can move
-- these with them by replacing this one module.
--
-- The boss bar sits just under the game's energy bar. A client with
-- `ui.ref` (lua-client-api 0.16.0) says where that is; without it the pack
-- uses the place this client draws it: the screen's centre, 28 units down,
-- 480 units wide (half of it on each side), narrower on a small screen.

local M = {}

local REF = 'ref'
local FALLBACK_Y = 28        -- the energy bar's bottom, as this client draws it
local FALLBACK_HALF = 240    -- half its measured width
local SIDE_ROOM = 170        -- what the stat box and the clock keep on each side

-- Under the energy bar: its centre x, the y below it and its half width.
function M.energy(ui)
  local x, y, half
  -- `ui.ref` is newer than the editor stubs, so it is read by name
  local ref = ui[REF]
  if type(ref) == 'function' then
    local ok, rx, ry, rh = pcall(ref, 'energy_below')
    if ok and type(rx) == 'number' and type(ry) == 'number' then
      x, y = rx, ry
      if type(rh) == 'number' and rh > 0 then half = rh end
    end
  end
  if not x then x, y = math.floor(ui.width / 2), FALLBACK_Y end
  if not half then
    half = math.max(120, math.min(FALLBACK_HALF, math.floor(ui.width / 2) - SIDE_ROOM))
  end
  return x, y, half
end

-- A point of the screen for an anchor table { anchor, dx, dy } (pack-format
-- look type `anchor`), with a box of `w` by `h` placed by it.
local function anchored(ui, a, w, h)
  local col, row = a.anchor:sub(2, 2), a.anchor:sub(1, 1)
  local x = col == 'l' and 8 or col == 'r' and ui.width - w - 8 or math.floor((ui.width - w) / 2)
  local y = row == 't' and 8 or row == 'b' and ui.height - h - 8 or math.floor((ui.height - h) / 2)
  return x + a.dx, y + a.dy
end

-- The boss bar: its box (left, top, width) and the height of its bar.
-- `tc` with no offset, the default, puts it under the energy bar at the
-- energy bar's width; another anchor puts a 480-unit bar there.
function M.boss(ui, look)
  local a = look.bar_anchor
  local cx, y, half = M.energy(ui)
  if a.anchor == 'tc' then
    return cx - half + a.dx, y + 4 + a.dy, half * 2
  end
  local w = math.min(480, ui.width - 32)
  local x, ty = anchored(ui, a, w, 40)
  return x, ty, w
end

-- The compact bars of prominence 3, stacked under the boss bar (or under
-- the energy bar when there is none): the box of the `n`th, from 1.
function M.compact(ui, look, n, under)
  local cx, y, half = M.energy(ui)
  local w = math.min(half * 2, 300)
  local top = (under or (y + 4)) + 4 + (n - 1) * 26
  if look.bar_anchor.anchor ~= 'tc' then
    local bx, by, bw = M.boss(ui, look)
    return bx + math.floor((bw - w) / 2), (under or by) + 4 + (n - 1) * 26, w
  end
  return cx - math.floor(w / 2), top, w
end

-- A banner: its centre and top.
function M.banner(ui)
  return math.floor(ui.width / 2), math.floor(ui.height * 0.24)
end

-- The XP bar at the bottom centre: left, top, width. Narrow enough to
-- leave the chat lines at the bottom left most of their room.
function M.xp(ui)
  local w = math.min(360, math.floor(ui.width * 0.3))
  return math.floor((ui.width - w) / 2), ui.height - 22, w
end

-- The LEVEL UP toast and the "+XP" floater: their centre and top.
function M.toast(ui)
  return math.floor(ui.width / 2), ui.height - 150
end

function M.floater(ui)
  local x, y, w = M.xp(ui)
  return x + w, y - 16
end

-- The dialogue window: left, top, width (its height is the content's).
function M.dialog(ui)
  local w = math.min(380, ui.width - 40)
  return math.max(20, math.floor(ui.width * 0.16)), math.floor(ui.height * 0.40), w
end

-- The loot window: left, top, width.
function M.loot(ui)
  local w = math.min(440, ui.width - 40)
  return math.floor(ui.width / 2) + 40, math.floor(ui.height * 0.34), w
end

-- The quest tracker on the right: its right edge and top.
function M.quest(ui)
  return ui.width - 40, math.floor(ui.height * 0.22)
end

-- In the world: a unit's tag, below its ship, and its bar, above it, in
-- world pixels from the ship's centre.
M.TAG_DY = 30
M.BAR_DY = -30
M.MARK_DY = -46
-- damage numbers start just above the marker and rise from there
M.NUM_FROM_DY = -60
M.NUM_DY = -84

return M
