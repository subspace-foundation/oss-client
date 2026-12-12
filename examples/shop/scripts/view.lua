local wire = require('wire')
local view = {}
local ink, muted, mint, gold, red = '#eef5ed', '#9aafad', '#8aefc7', '#f4cc7a', '#ffa691'
local hull_names = { 'Warbird', 'Javelin', 'Spider', 'Leviathan', 'Terrier', 'Weasel', 'Lancaster', 'Shark' }
local icons = {
  energy = 1, recharge = 2, thrust = 4, speed = 5, rotation = 6, guns = 7,
  bombs = 8, repel = 9, rocket = 10, decoy = 11, brick = 12,
}

local function signed(n)
  return string.format('%+.0f', n)
end

local function credits(n)
  local s = string.format('%.0f', n)
  return (s:reverse():gsub('(%d%d%d)', '%1,'):reverse():gsub('^,', ''))
end

-- Signed, with thousands separators.
local function signed_credits(n)
  return (n < 0 and '-' or '+') .. credits(math.abs(n))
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

local function fit(ui, text, width, opts)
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

local function canvas(ui, ox, oy, scale)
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
    local sx, sw, dx, dw = { 0, k, iw - k }, { k, iw - 2 * k, k }, { 0, k, w - k }, { k, w - 2 * k, k }
    local sy, sh, dy, dh = { 0, k, ih - k }, { k, ih - 2 * k, k }, { 0, k, h - k }, { k, h - 2 * k, k }
    for row = 1, 3 do
      for col = 1, 3 do
        C.image(file, x + dx[col], y + dy[row], dw[col], dh[row], { src = { sx[col], sy[row], sw[col], sh[row] } })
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
    ui.text(ox + x * scale, oy + y * scale, width and fit(ui, plain(label), width * scale, o) or plain(label), o)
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

local function icon(item)
  if not item then return 0 end
  local props = wire.props(item)
  local first, second = props[1], props[2]
  if first and second and first.key == 'energy' and second.key == 'recharge' then return 3 end
  return (first and icons[first.key]) or (item.usable and 13 or 0)
end

local function item_art(C, item, x, y, size)
  C.image('equipment', x, y, size, size, { src = { icon(item) * 128, 0, 128, 128 } })
end

local function hull_art(C, ship, x, y, size)
  C.image('hulls', x, y, size, size, { src = { ship * 112, 0, 112, 112 } })
end

local function pager(C, x, y, w, prefix, page, pages)
  if pages <= 1 then return end
  C.button(x, y, 26, 22, '<', page > 1 and prefix .. ':' .. (page - 1) or nil)
  C.text(x + w / 2, y + 6, page .. ' / ' .. pages, 0.9, muted, w - 54, { align = 'center' })
  C.button(x + w - 26, y, 26, 22, '>', page < pages and prefix .. ':' .. (page + 1) or nil)
end

local function fit_status(item, inv)
  if not inv then return 'Awaiting inventory', muted end
  local owned = inv.counts[item.item_id] or 0
  local eligible = math.floor(item.mask / 2 ^ inv.ship) % 2 == 1
  if not eligible then return 'Hull incompatible', red end
  if owned >= item.max_count then return 'Hull limit reached', gold end
  return 'Fits this hull', mint
end

local function buy_status(item, inv)
  if item.buy_price == 0 then return 'Purchase unavailable', muted end
  if not inv then return 'Awaiting balance', muted end
  if inv.money < item.buy_price then return 'Insufficient credits', red end
  return 'Within budget', mint
end

local function storefront(C, S)
  local cat, inv = S.catalog, S.inventory
  if not cat and S.too_large then
    C.text(36, 146, "This zone's catalogue is too large", 1.6, red, 700)
    C.text(36, 180, 'The exchange listed more stock than the shop can hold, so none is shown.', 1, muted, 700)
    return
  end
  if not cat then
    C.text(36, 146, 'Awaiting catalogue', 1.6, ink)
    C.text(36, 180, 'The arena supplies all available stock.', 1, muted)
    C.button(36, 208, 148, 27, 'Request catalogue', 'refresh')
    return
  end
  local category = cat.categories[S.category]
  if not category then C.text(36, 146, 'No categories available', 1.4, muted) return end

  C.text(32, 123, 'CATEGORIES', 0.95, mint)
  local first = (S.category_page - 1) * 7 + 1
  for i = first, math.min(first + 6, #cat.categories) do
    C.button(24, 146 + (i - first) * 32, 140, 27, cat.categories[i].name, 'category:' .. i, i == S.category)
  end
  pager(C, 24, 379, 140, 'catpage', S.category_page, math.ceil(#cat.categories / 7))

  local group = cat.index.groups[category.category_id] or {}
  local current = group[S.chosen]
  C.text(187, 120, category.name, 1.45, ink, 241)
  if not current then C.text(187, 161, 'No stock in this category', 1, muted) return end
  local start = (S.page - 1) * 3 + 1
  for i = start, math.min(#group, start + 2) do
    local item = group[i]
    local y = 149 + (i - start) * 76
    C.plate(i == S.chosen and 'active' or 'button', 183, y, 246, 68)
    item_art(C, item, 187, y + 3, 61)
    C.text(251, y + 12, item.name, 1.15, ink, 170)
    local info, color = buy_status(item, inv)
    C.text(251, y + 33, item.buy_price == 0 and info or credits(item.buy_price) .. ' CR', 1, color, 169)
    local prop = wire.props(item)[1]
    local effect = prop and (prop.key .. ' ' .. signed(prop.delta))
    C.text(251, y + 50, effect or (item.usable and 'Ability' or 'Module'), 0.88, muted, 168)
    C.hit(183, y, 246, 68, 'select:' .. i)
  end
  pager(C, 183, 379, 246, 'page', S.page, math.ceil(#group / 3))

  C.plate('detail', 445, 115, 317, 294)
  item_art(C, current, 533, 112, 148)
  C.text(461, 240, current.name, 1.4, ink, 281)
  C.paragraph(461, 262, current.description, 281, 2)
  local fit_text, fit_color = fit_status(current, inv)
  local count = inv and (inv.counts[current.item_id] or 0)
  C.text(461, 299, fit_text, 0.95, fit_color, 192)
  C.text(746, 299, count and (count .. ' / ' .. current.max_count .. ' held') or 'Hull pending', 0.9, muted, 100, { align = 'right' })
  local props = wire.props(current)
  local page = math.min(S.prop_page or 1, math.max(1, #props))
  local prop = props[page]
  if prop then
    C.text(461, 326, prop.key .. '  ' .. signed(prop.delta), 1, gold, 177)
    pager(C, 644, 320, 101, 'prop', page, #props)
  elseif current.usable then
    C.text(461, 326, string.format('Ability  /  %.2fs cooldown', current.cooldown / 100), 0.95, mint, 279)
  end
  local buy = current.buy_price > 0 and ('Buy  ' .. credits(current.buy_price)) or 'Buy'
  local sell = current.sell_price > 0 and ('Sell  ' .. credits(current.sell_price)) or 'Sell'
  C.button(460, 368, 139, 27, buy, not S.waiting and 'buy:' .. current.item_id or nil, not S.waiting)
  C.button(607, 368, 139, 27, sell, not S.waiting and 'sell:' .. current.item_id or nil)
end

local function hangar(C, S)
  local hull, inv = S.hulls[S.hull], S.inventory
  for ship = 0, 7 do
    local x = 24 + ship * 93
    C.plate(ship == S.hull and 'active' or 'button', x, 116, 86, 74)
    hull_art(C, ship, x + 20, 117, 46)
    C.text(x + 43, 165, hull_names[ship + 1], 0.87, ink, 82, { align = 'center' })
    if inv and ship == inv.ship then C.rect(x + 38, 182, 10, 2, mint) end
    C.hit(x, 116, 86, 74, 'hull:' .. ship)
  end
  C.plate('detail', 24, 202, 288, 202)
  hull_art(C, S.hull, 80, 195, 174)
  C.text(38, 352, hull_names[S.hull + 1], 1.5, ink, 250)
  C.text(38, 376, (inv and inv.ship == S.hull) and 'Active hull' or
    (hull and 'Last received loadout' or 'Fly this hull to load inventory'), 1, mint, 254)
  C.text(330, 210, 'CARRIED MODULES', 1, mint)
  C.text(555, 210, 'CATALOGUE MODIFIERS', 1, mint)
  C.text(555, 230, 'Stock  >  Fitted', 1, muted, 199)
  if not hull then
    C.text(330, 249, 'Telemetry unavailable', 1, muted, 204)
    return
  end
  local stacks = #hull.raw / 4
  local hold_pages = math.max(1, math.ceil(stacks / 3))
  local page = math.min(S.hold_page, hold_pages)
  for i = (page - 1) * 3 + 1, math.min(page * 3, stacks) do
    local id, count = wire.stack(hull.raw, i)
    local entry = S.catalog and S.catalog.index.items[id]
    local y = 231 + (i - (page - 1) * 3 - 1) * 42
    C.plate('button', 325, y, 211, 38)
    item_art(C, entry, 326, y + 1, 36)
    C.text(366, y + 13, entry and entry.name or ('Item ' .. id), 0.98, ink, 113)
    C.text(527, y + 13, 'x' .. count, 0.9, gold, 47, { align = 'right' })
  end
  if stacks == 0 then C.text(330, 249, 'No modules carried', 1, muted, 204) end
  pager(C, 325, 369, 211, 'hold', page, hold_pages)
  if not (hull.ready and hull.stat_keys) then C.text(555, 252, 'Reading loadout...', 1, muted) return end
  local stat_pages = math.max(1, math.ceil(#hull.stat_keys / 4))
  page = math.min(S.stat_page, stat_pages)
  for i = (page - 1) * 4 + 1, math.min(page * 4, #hull.stat_keys) do
    local key = hull.stat_keys[i]
    local y = 253 + (i - (page - 1) * 4 - 1) * 24
    C.rect(550, y + 17, 205, 1, '#294344')
    C.text(555, y, key, 0.9, ink, 100)
    C.text(749, y, '0  >  ' .. signed(hull.stats[key]), 0.9, gold, 93, { align = 'right' })
  end
  if #hull.stat_keys == 0 then C.text(555, 252, 'No modifiers reported', 1, muted, 199) end
  pager(C, 550, 369, 205, 'stats', page, stat_pages)
  C.text(555, 395, hull.more and ('First ' .. #hull.stat_keys .. ' modifiers shown') or 'Actual ship stats unavailable', 0.8, muted, 199)
end

-- Where the wallet strip hangs from: the radar's right edge, and just
-- above the line of text over the radar. Read each run, since the HUD moves.
-- A client with `ui.ref` (lua-client-api 0.16.0) says where that text is;
-- otherwise it is where the client draws it: the radar is a square
-- `floor(width / 24) * 4` across, 6 in from the bottom right corner, with
-- its text line 16 above it.
local function above_radar(ui)
  local top
  if ui.ref then
    local _, y = ui.ref('radar_text')
    top = y
  else
    top = ui.height - math.floor(ui.width / 24) * 4 - 6 - 16
  end
  return ui.width - 6, top - 4
end

function view.draw(ui, S)
  local scale = math.min(1, (ui.width - 20) / 792, (ui.height - 72) / 604)
  if scale <= 0 then return end
  local right, bottom = above_radar(ui)
  local left = math.max(4, right - 320 * scale)
  local hud = canvas(ui, left, bottom - 57 * scale, scale)
  hud.plate('detail', 0, 0, 320, 57)
  hud.text(13, 9, 'CREDITS', 1, mint)
  local inv = S.inventory
  hud.text(13, 24, inv and credits(inv.money) or '---', 1.55, gold, 132, {
    key = 'wallet' .. (S.money_serial or 0), ease = 0.4, from = { alpha = 0.25, scale = 1 },
  })
  if S.money_delta then
    hud.text(199, 25, signed(S.money_delta), 1, S.money_delta > 0 and mint or red, 65, {
      align = 'right', key = 'delta' .. S.money_serial, alpha = 0, ease = 1.35, from = { alpha = 1 },
    })
  end
  if inv then
    hud.text(13, 42, 'Session ' .. signed_credits(S.earned), 0.85, muted, 120)
    -- Experience: drawn only once the zone sends it.
    if type(S.exp) == 'number' then
      hud.text(199, 42, 'EXP ' .. credits(S.exp), 0.85, mint, 75, { align = 'right' })
    end
  end
  -- A reward rises from beside the credits and fades out over 1.5 s.
  local toast = S.toast
  if toast and (toast.money ~= 0 or toast.exp ~= 0) then
    local parts = {}
    if toast.money ~= 0 then parts[#parts + 1] = signed_credits(toast.money) end
    if toast.exp ~= 0 then parts[#parts + 1] = signed_credits(toast.exp) .. ' EXP' end
    local color = mint
    if toast.money ~= 0 then
      color = toast.money > 0 and gold or red
    elseif toast.exp < 0 then
      color = red
    end
    -- The amounts, and under them the zone's reason or text, centred in the
    -- space left of the Shop button.
    local _, start = hud.at(0, 20)
    hud.text(140, 2, table.concat(parts, '  '), 1.1, color, 136, {
      align = 'center', key = 'reward' .. toast.serial, alpha = 0, ease = 1.5, from = { alpha = 1, y = start },
    })
    if toast.label then
      local _, below = hud.at(0, 34)
      hud.text(140, 16, toast.label, 0.85, muted, 136, {
        align = 'center', key = 'why' .. toast.serial, alpha = 0, ease = 1.5, from = { alpha = 1, y = below },
      })
    end
  end
  hud.button(211, 14, 96, 28, S.keys.open and ('Shop  ' .. S.keys.open) or 'Shop', 'open')

  -- The ability bar, when the catalogue has abilities at all.
  if inv and S.catalog and S.catalog.abilities then
    local abilities = inv.ready and inv.abilities or {}
    local ap = math.min(S.ability_page, math.max(1, math.ceil(#abilities / 3)))
    local bar = canvas(ui, left, bottom - 118 * scale, scale)
    bar.plate('detail', 0, 0, 320, 55)
    bar.text(12, 8, 'ABILITIES', 1, mint)
    if #abilities == 0 then
      bar.text(12, 27, 'No abilities on this hull', 0.98, muted)
    end
    local start, finish = (ap - 1) * 3 + 1, math.min(#abilities, ap * 3)
    local width = math.floor(300 / math.max(1, finish - start + 1))
    for i = start, finish do
      local item = abilities[i]
      local x = 10 + (i - start) * width
      local left = math.max(0, (S.cooldowns[item.item_id] or 0) - S.clock)
      bar.plate(S.activation == item.item_id and 'active' or 'button', x, 21, width - 4, 28)
      item_art(bar, item, x + 1, 21, 28)
      bar.text(x + 31, 23, item.name, 0.94, ink, width - 39)
      bar.text(x + 31, 36, left > 0 and string.format('%.1fs', math.ceil(left / 10) / 10) or 'READY', 0.85,
        left > 0 and gold or mint, width - 39)
      if left > 0 and item.cooldown > 0 then
        bar.rect(x + 3, 47, (width - 10) * math.min(1, left / item.cooldown), 1, gold)
      end
      if S.activation == item.item_id then
        bar.image('flare', x - 6, 11, width + 8, 47, {
          key = 'activate' .. S.serial, blend = 'add', alpha = 0, ease = 0.58, from = { alpha = 1, scale = 0.75 },
        })
      end
      if not S.waiting then bar.hit(x, 21, width - 4, 28, 'use:' .. item.item_id) end
    end
    if #abilities > 3 then
      pager(bar, 226, -4, 88, 'abilitypage', ap, math.ceil(#abilities / 3))
    end
  end
  if not S.open then
    if S.notice then
      -- It fades out over its last half second (`S.fading`).
      local alpha = S.fading and 0 or 1
      hud.text(160, -92, S.notice, 1, S.error and red or mint, 300, {
        align = 'center', key = 'notice' .. S.notice_serial, alpha = alpha, ease = 0.5,
      })
      if S.detail then
        hud.text(160, -77, S.detail, 0.9, ink, 300, {
          align = 'center', key = 'detail' .. S.notice_serial, alpha = alpha, ease = 0.5,
        })
      end
    end
    return
  end

  local C = canvas(ui, (ui.width - 784 * scale) / 2, (ui.height - 620 * scale - 58) / 2, scale)
  C.image('frame', 0, 0, 784, 446)
  C.text(24, 20, 'ORBITAL EXCHANGE', 2.4, ink)
  C.text(26, 55, inv and (inv.ship < 8 and hull_names[inv.ship + 1] or 'Spectating') or 'Awaiting arena telemetry', 1, muted, 280)
  C.button(24, 78, 112, 26, 'Market', 'shop', S.tab == 'shop')
  C.button(144, 78, 112, 26, 'Hangar', 'hangar', S.tab == 'hangar')
  C.button(725, 18, 34, 28, 'X', 'close')
  if S.tab == 'shop' then storefront(C, S) else hangar(C, S) end
  if S.waiting then
    C.text(26, 418, 'Awaiting exchange reply...', 1, gold)
  elseif S.notice then
    local alpha = S.fading and 0 or 1
    C.text(26, 414, S.notice, 0.95, S.error and red or mint, 728, { key = 'wnotice' .. S.notice_serial, alpha = alpha, ease = 0.5 })
    if S.detail then
      C.text(26, 429, S.detail, 0.86, ink, 728, { key = 'wdetail' .. S.notice_serial, alpha = alpha, ease = 0.5 })
    end
  end
end

return view
