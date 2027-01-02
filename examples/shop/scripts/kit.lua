-- What both styles of the window share: number and text helpers, the
-- canvas the modern style draws on, and the pictures the pack carries for
-- item keys (shop 0.3).
local kit = {}
local ink, muted, mint, gold, red = '#eef5ed', '#9aafad', '#8aefc7', '#f4cc7a', '#ffa691'
kit.ink, kit.muted, kit.mint, kit.gold, kit.red = ink, muted, mint, gold, red
kit.hull_names = { 'Warbird', 'Javelin', 'Spider', 'Leviathan', 'Terrier', 'Weasel', 'Lancaster', 'Shark' }

-- The pictures the pack carries, by item key: a cell of `assets/equipment.png`
-- (128 pixels square, from the left). Keys are the zone's own names for its
-- items (the sample zone's items.conf); an item whose key isn't here, or that
-- has none, has no picture. Never picked from a name, stats or id.
kit.ART = {
  ['patch-kit'] = 0, cell = 1, charger = 2, reactor = 3, nozzle = 4, frame = 5, gyro = 6,
  barrel = 7, payload = 8, repel = 9, rocket = 10, decoy = 11, ['wall-kit'] = 12, ['jump-coil'] = 13,
}

-- The sheet cell for `item`'s picture, or nil.
function kit.art(item)
  local key = item and item.key
  return key and kit.ART[key] or nil
end

-- `item`'s picture on its own, for an item row (`ui.item_row` draws a whole
-- image): `assets/icons/<key>.png`, the same picture as its sheet cell, or
-- a plain ability badge for an item with no picture.
function kit.icon(item)
  local key = item and item.key
  if key and kit.ART[key] then return 'assets/icons/' .. key .. '.png' end
  return 'assets/icons/ability.png'
end

-- `ui.ref(name)` (lua-client-api 0.16.0): where a part of the client's own
-- HUD is, or nil where the client hasn't it or doesn't say. It is newer
-- than the editor stubs, so it is read by name.
local REF = 'ref'
function kit.ref(ui, name)
  local f = ui[REF]
  if type(f) ~= 'function' then return nil end
  local ok, x, y = pcall(f, name)
  if ok and type(x) == 'number' and type(y) == 'number' then return x, y end
  return nil
end

-- The player list's box (the client's stat box), `x, y, w, h`:
-- `ui.slot("stat_box")` (API 2) where the client has it, and nil while the
-- list is hidden; otherwise at its home in the top left, down to
-- `ui.ref("stat_box")`, its bottom right corner; otherwise the list with one
-- player in it, 116 by 33. `ui.slot` is read by name, like `ui.ref`.
local SLOT = 'slot'
function kit.list_box(ui)
  local f = ui[SLOT]
  if type(f) == 'function' then
    local ok, s = pcall(f, 'stat_box')
    if ok and type(s) == 'table' and type(s.x) == 'number' and type(s.y) == 'number'
      and type(s.w) == 'number' and type(s.h) == 'number' then
      if s.shown == false then return nil end
      return s.x, s.y, s.w, s.h
    end
  end
  local x, y = kit.ref(ui, 'stat_box')
  if x then return 0, 0, x, y end
  return 0, 0, 116, 33
end

-- The top of the space a window from `left` to `right` across may use:
-- below the player list where the list is above the window and level with
-- it (its top in the upper quarter of the screen, and overlapping the window
-- sideways), but never lower than a quarter of the way down, so a long list
-- doesn't squeeze the window away; a window over a long list is the price.
-- A list the window doesn't reach, one starting lower than it could clear,
-- or one the player has hidden, leaves the window where it would be without
-- one.
function kit.window_top(ui, left, right)
  local x, y, w, h = kit.list_box(ui)
  if not x or y >= ui.height / 4 or x + w <= left or x >= right then return 6 end
  return math.max(6, math.min(math.floor(y + h) + 4, math.floor(ui.height / 4)))
end

-- The top of the line of text over the client's radar, from
-- `ui.ref("radar_text")` where the client has it; otherwise where the client
-- draws it: the radar is a square `floor(width / 24) * 4` across, 6 in from
-- the bottom right corner, with its text line 16 above it. A window keeps
-- 4 units above it.
function kit.radar_text_top(ui)
  local _, y = kit.ref(ui, 'radar_text')
  return y or ui.height - math.floor(ui.width / 24) * 4 - 6 - 16
end

-- The lowest a window from `top` whose right edge is at `right` may reach:
-- above the chat (72 units), and above the radar's line of text where the
-- radar lies below such a window (its text leaves at least half the room
-- above the chat, and its left edge, `ui.ref("radar")`, is left of the
-- window's right edge). A radar the player or a pack has moved up or out
-- of the way doesn't squeeze the window.
function kit.window_bottom(ui, top, right)
  local bottom = ui.height - 72
  local text = kit.radar_text_top(ui) - 4
  local left = kit.ref(ui, 'radar')
  left = left or ui.width - 6 - math.floor(ui.width / 24) * 4
  if text - top >= (bottom - top) / 2 and left < right then
    bottom = math.min(bottom, text)
  end
  return bottom
end

function kit.signed(n)
  return string.format('%+.0f', n)
end

function kit.credits(n)
  local s = string.format('%.0f', n)
  return (s:reverse():gsub('(%d%d%d)', '%1,'):reverse():gsub('^,', ''))
end

-- Signed, with thousands separators.
function kit.signed_credits(n)
  return (n < 0 and '-' or '+') .. kit.credits(math.abs(n))
end

local function plain(s)
  return (s:gsub('[%z\1-\31\127]', ' '))
end

local function glyph_end(s, i)
  local b = s:byte(i)
  return i + (b < 128 and 0 or (b < 224 and 1 or (b < 240 and 2 or 3)))
end

-- Fitted and wrapped text, by text, width and size: measuring a string a
-- glyph at a time is the costliest part of a run, and the window shows the
-- same strings run after run. Cleared when it grows past 512 entries.
local cache, cached = {}, 0

local function remember(key, value)
  if cached >= 512 then cache, cached = {}, 0 end
  cache[key], cached = value, cached + 1
  return value
end

function kit.fit(ui, text, width, opts)
  local key = 'f' .. width .. ':' .. (opts.scale or 1) .. ':' .. text
  local hit = cache[key]
  if hit then return hit end
  if ui.text_width(text, opts) <= width then return remember(key, text) end
  local i, last = 1, 0
  while i <= #text do
    local finish = glyph_end(text, i)
    if ui.text_width(text:sub(1, finish) .. '...', opts) > width then break end
    last, i = finish, finish + 1
  end
  return remember(key, text:sub(1, last) .. '...')
end

-- `text` cut into at most `lines` rows `width` wide (in HUD units), at
-- spaces where it can.
local function wrap(ui, remaining, width, lines, opts)
  local rows = {}
  for line = 1, lines do
    if remaining == '' then break end
    local row = remaining
    if line < lines and ui.text_width(row, opts) > width then
      local i, finish, space = 1, 0, nil
      while i <= #remaining do
        local stop = glyph_end(remaining, i)
        if ui.text_width(remaining:sub(1, stop), opts) > width then break end
        finish = stop
        if remaining:byte(i) == 32 then space = i end
        i = stop + 1
      end
      row = remaining:sub(1, space or finish)
    end
    rows[line] = row
    remaining = remaining:sub(#row + 1):gsub('^ +', '')
  end
  return rows
end

-- The plates' corners, in image pixels: their rounded outline fits in it.
local CORNER = 10
-- Each image's size in pixels, by file, read once.
local sizes = {}

function kit.canvas(ui, ox, oy, scale)
  local C = {}
  function C.image(file, x, y, w, h, options)
    ui.image('assets/' .. file .. '.png', ox + x * scale, oy + y * scale, w * scale, h * scale, options)
  end
  -- A plate (a panel or button image) at any size, in nine slices: the
  -- corners as drawn, the edges stretched along their length only, and the
  -- middle stretched. Its 1-pixel outline then stays whole on every side,
  -- where one image squashed to a fifth of its height loses its top and
  -- bottom edges.
  function C.plate(file, x, y, w, h)
    local size = sizes[file]
    if not size then
      local iw, ih = ui.image_size('assets/' .. file .. '.png')
      size = { iw or 0, ih or 0 }
      sizes[file] = size
    end
    local iw, ih, k = size[1], size[2], CORNER
    if (w == iw and h == ih) or w < 2 * k or h < 2 * k or iw < 2 * k + 1 or ih < 2 * k + 1 then
      C.image(file, x, y, w, h)
      return
    end
    -- The slices' edges on the screen, each on a whole pixel (HUD units times
    -- `ui.scale`), so that at a fractional scale neighbours still meet
    -- exactly: no seam, and no overlap.
    local px = ui.scale > 0 and ui.scale or 1
    local function snap(v)
      return math.floor(v * px + 0.5) / px
    end
    local xs = { snap(ox + x * scale), snap(ox + (x + k) * scale), snap(ox + (x + w - k) * scale), snap(ox + (x + w) * scale) }
    local ys = { snap(oy + y * scale), snap(oy + (y + k) * scale), snap(oy + (y + h - k) * scale), snap(oy + (y + h) * scale) }
    local sx, sw = { 0, k, iw - k }, { k, iw - 2 * k, k }
    local sy, sh = { 0, k, ih - k }, { k, ih - 2 * k, k }
    local asset = 'assets/' .. file .. '.png'
    for row = 1, 3 do
      for col = 1, 3 do
        ui.image(asset, xs[col], ys[row], xs[col + 1] - xs[col], ys[row + 1] - ys[row], {
          src = { sx[col], sy[row], sw[col], sh[row] },
        })
      end
    end
  end
  function C.rect(x, y, w, h, color)
    ui.rect(ox + x * scale, oy + y * scale, w * scale, h * scale, { fill = true, color = color })
  end
  function C.text(x, y, label, size, color, width, options)
    local o = options or {}
    o.scale, o.color = size * scale, color
    o.pivot = { o.align == 'right' and 1 or (o.align == 'center' and 0.5 or 0), 0 }
    ui.text(ox + x * scale, oy + y * scale, width and kit.fit(ui, plain(label), width * scale, o) or plain(label), o)
  end
  function C.paragraph(x, y, label, w, lines)
    local key = 'p' .. w * scale .. ':' .. lines .. ':' .. label
    local rows = cache[key] or remember(key, wrap(ui, plain(label), w * scale, lines, { scale = scale }))
    for line, row in ipairs(rows) do
      C.text(x, y + (line - 1) * 15, row, 1, muted, w)
    end
  end
  -- Where (x, y) is on the screen, for an element's `from`.
  function C.at(x, y)
    return ox + x * scale, oy + y * scale
  end
  function C.hit(x, y, w, h, id)
    ui.button(ox + x * scale, oy + y * scale, w * scale, h * scale, '', { id = id, alpha = 0 })
  end
  function C.button(x, y, w, h, label, id, selected)
    C.plate(selected and 'active' or 'button', x, y, w, h)
    C.text(x + w / 2, y + (h - 10) / 2, label, 1, selected and mint or ink, w - 10, { align = 'center' })
    if id then C.hit(x, y, w, h, id) end
  end
  return C
end

function kit.fit_status(item, inv)
  if not inv then return 'Awaiting inventory', muted end
  local owned = inv.counts[item.item_id] or 0
  local eligible = math.floor(item.mask / 2 ^ inv.ship) % 2 == 1
  if not eligible then return 'Hull incompatible', red end
  if owned >= item.max_count then return 'Hull limit reached', gold end
  return 'Fits this hull', mint
end

function kit.buy_status(item, inv)
  if item.buy_price == 0 then return 'Purchase unavailable', muted end
  if not inv then return 'Awaiting balance', muted end
  if inv.money < item.buy_price then return 'Insufficient credits', red end
  return 'Within budget', mint
end

return kit
