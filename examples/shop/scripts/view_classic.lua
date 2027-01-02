-- The classic style of the window: drawn only with what the client draws
-- itself, so it follows the player's and the zone's replacement graphics.
-- Boxes are `ui.panel` and `ui.button` (the client's own panel: its
-- colours' fill inside its three-ply border); text is the client's font at
-- its own size, in its named colours: white, yellow for what is chosen,
-- green for headings and stats, blue for hints, red for what can't be had.
-- No pictures: the classic client's windows have none.
local wire = require('wire')
local kit = require('kit')
local classic = {}
local hull_names, signed, credits, signed_credits = kit.hull_names, kit.signed, kit.credits, kit.signed_credits

-- The window, in HUD units: the same size at every screen size, as the
-- client's own windows are. A glyph is 8 wide and 12 high; a row is 14.
local W, H = 560, 290
local ROW = 14
-- Rows per page of each list, for `main.lua`'s paging.
classic.pages = { items = 6, categories = 14 }

-- Text that fits `n` glyphs: cut, with '..' at the end.
local function cut(s, n)
  s = s:gsub('[%z\1-\31\127]', ' ')
  if #s <= n then return s end
  return s:sub(1, math.max(0, n - 2)) .. '..'
end

local function frame(ui)
  local x0 = math.floor((ui.width - W) / 2)
  -- Centred above the chat (72 units) and the radar, and below the player
  -- list. Its size is fixed, so where there isn't room for all of that (at
  -- 640x480 with more than about two players in the list) it covers the
  -- list's bottom rather than the radar or the chat; it stays on screen
  -- before either.
  local top = kit.window_top(ui, x0, x0 + W)
  local bottom = kit.window_bottom(ui, top, x0 + W)
  local y0 = math.max(top, math.floor((ui.height - 72 - H) / 2))
  y0 = math.max(6, math.min(y0, bottom - H))
  local F = {}
  function F.text(x, y, s, color, opts)
    local o = opts or {}
    o.color = color
    ui.text(x0 + x, y0 + y, s, o)
  end
  function F.hit(x, y, w, h, id)
    ui.button(x0 + x, y0 + y, w, h, '', { id = id, alpha = 0 })
  end
  function F.panel(x, y, w, h)
    ui.panel(x0 + x, y0 + y, w, h)
  end
  -- A client button, its label in the client's button text; no `id` draws
  -- it without a click.
  function F.button(x, y, w, label, id)
    ui.button(x0 + x, y0 + y, w, 16, label, { id = id })
  end
  -- A line of text that is also a click: `> ` and yellow when chosen.
  function F.choice(x, y, w, label, id, on, glyphs)
    F.text(x, y, (on and '> ' or '  ') .. cut(label, (glyphs or 99) - 2), on and 'yellow' or 'white')
    F.hit(x - 4, y - 1, w, ROW, id)
  end
  -- `<  1/3  >` at (x, y), right-aligned at `right`; nothing for one page.
  function F.pager(right, y, prefix, page, pages)
    if pages <= 1 then return end
    local label = page .. '/' .. pages
    F.text(right - 20, y, label, 'blue', { align = 'right' })
    if page > 1 then
      F.text(right - 28 - 8 * #label, y, '<', 'blue', { align = 'right' })
      F.hit(right - 44 - 8 * #label, y - 1, 20, ROW, prefix .. ':' .. (page - 1))
    end
    if page < pages then
      F.text(right - 4, y, '>', 'blue', { align = 'right' })
      F.hit(right - 16, y - 1, 20, ROW, prefix .. ':' .. (page + 1))
    end
  end
  return F
end

-- Wraps `s` at spaces into at most `lines` rows of `n` glyphs.
local function wrap(s, n, lines)
  local rows, line = {}, ''
  for word in s:gsub('[%z\1-\31\127]', ' '):gmatch('%S+') do
    if line ~= '' and #line + 1 + #word > n then
      rows[#rows + 1] = line
      if #rows == lines then return rows end
      line = ''
    end
    line = line == '' and cut(word, n) or (line .. ' ' .. word)
  end
  if line ~= '' and #rows < lines then rows[#rows + 1] = line end
  return rows
end

local function market(F, S)
  local cat, inv = S.catalog, S.inventory
  if not cat then
    if S.too_large then
      F.text(9, 50, "This zone's catalogue is too large to show.", 'red')
    else
      F.text(9, 50, 'Awaiting catalogue', 'white')
      F.button(9, 70, 150, 'Request catalogue', 'refresh')
    end
    return
  end
  -- Categories.
  local cx, cy, cw, ch = 9, 44, 118, H - 44 - 26
  F.panel(cx, cy, cw, ch)
  local per = classic.pages.categories
  local cpages = math.max(1, math.ceil(#cat.categories / per))
  local cpage = math.min(S.category_page, cpages)
  for i = (cpage - 1) * per + 1, math.min(cpage * per, #cat.categories) do
    local row = i - (cpage - 1) * per - 1
    F.choice(cx + 4, cy + 4 + row * ROW, cw, cat.categories[i].name, 'category:' .. i, i == S.category, 14)
  end
  F.pager(cx + cw - 2, cy + ch - 16, 'catpage', cpage, cpages)

  -- The category's items, as a table.
  local category = cat.categories[S.category]
  local group = category and cat.index.groups[category.category_id] or {}
  local tx, ty, tw, th = 136, 44, W - 136 - 9, 118
  F.panel(tx, ty, tw, th)
  F.text(tx + 4, ty + 3, 'Item', 'green')
  F.text(tx + tw - 74, ty + 3, 'Cost', 'green', { align = 'right' })
  F.text(tx + tw - 4, ty + 3, 'Held', 'green', { align = 'right' })
  if #group == 0 then F.text(tx + 4, ty + 19, 'No stock in this category', 'white') end
  per = classic.pages.items
  local pages = math.max(1, math.ceil(#group / per))
  local page = math.min(S.page, pages)
  for i = (page - 1) * per + 1, math.min(page * per, #group) do
    local item = group[i]
    local y = ty + 19 + (i - (page - 1) * per - 1) * ROW
    local on = i == S.chosen
    local color = on and 'yellow' or 'white'
    F.choice(tx + 4, y, tw, item.name, 'select:' .. i, on, 32)
    local short = inv and item.buy_price > 0 and inv.money < item.buy_price
    F.text(tx + tw - 74, y, item.buy_price > 0 and credits(item.buy_price) or '-', short and 'red' or color, { align = 'right' })
    local held = inv and (inv.counts[item.item_id] or 0)
    F.text(tx + tw - 4, y, (held or '-') .. '/' .. item.max_count, color, { align = 'right' })
  end
  F.pager(tx + tw - 2, ty + th - 16, 'page', page, pages)

  -- The chosen item.
  local item = group[S.chosen]
  local dx, dy, dw, dh = 136, 170, W - 136 - 9, H - 170 - 26
  F.panel(dx, dy, dw, dh)
  if not item then return end
  local fits = kit.fit_status(item, inv)
  F.text(dx + dw - 4, dy + 3, fits, 'blue', { align = 'right' })
  F.text(dx + 4, dy + 3, cut(item.name, math.floor((dw - 16) / 8) - #fits - 1), 'yellow')
  for row, line in ipairs(wrap(item.description, math.floor((dw - 8) / 8), 2)) do
    F.text(dx + 4, dy + 19 + (row - 1) * 13, line, 'white')
  end
  local parts = {}
  for _, p in ipairs(wire.props(item)) do parts[#parts + 1] = p.key .. ' ' .. signed(p.delta) end
  if item.usable then parts[#parts + 1] = string.format('ability, %gs cooldown', item.cooldown / 100) end
  F.text(dx + 4, dy + 49, cut(table.concat(parts, '  '), math.floor((dw - 8) / 8)), 'green')

  local buy = item.buy_price > 0 and ('Buy ' .. credits(item.buy_price)) or 'Buy'
  local sell = item.sell_price > 0 and ('Sell ' .. credits(item.sell_price)) or 'Sell'
  local labels = { buy, sell }
  local ids = { not S.waiting and 'buy:' .. item.item_id or nil, not S.waiting and 'sell:' .. item.item_id or nil }
  if item.usable then
    -- An ability: Use beside Buy and Sell while the hull holds one, counting
    -- its cooldown down.
    local left = math.max(0, (S.cooldowns[item.item_id] or 0) - S.clock)
    local held = inv and (inv.counts[item.item_id] or 0) or 0
    labels[3] = left > 0 and string.format('Use %ds', math.ceil(left / 100)) or 'Use'
    ids[3] = held > 0 and not S.waiting and 'use:' .. item.item_id or nil
  end
  local bw = 0
  for _, l in ipairs(labels) do bw = math.max(bw, 8 * #l + 10) end
  local x = dx + dw - 4 - #labels * (bw + 4) + 4
  for i, l in ipairs(labels) do
    F.button(x + (i - 1) * (bw + 4), dy + dh - 20, bw, l, ids[i])
  end
end

local function hangar(F, S)
  local inv, hull = S.inventory, S.hulls[S.hull]
  -- The hulls, the one flown marked.
  local cx, cy, cw, ch = 9, 44, 118, H - 44 - 26
  F.panel(cx, cy, cw, ch)
  for ship = 0, 7 do
    local flown = inv and inv.ship == ship
    F.choice(cx + 4, cy + 4 + ship * ROW, cw, hull_names[ship + 1] .. (flown and ' *' or ''), 'hull:' .. ship, ship == S.hull, 14)
  end
  F.text(cx + 4, cy + ch - 16, '* flying', 'blue')

  -- What the hull carries.
  local tx, ty, tw, th = 136, 44, W - 136 - 9, 118
  F.panel(tx, ty, tw, th)
  F.text(tx + 4, ty + 3, hull_names[S.hull + 1] .. ' carries', 'green')
  F.text(tx + tw - 4, ty + 3, (inv and inv.ship == S.hull) and 'Active hull' or
    (hull and 'Last loadout' or 'Fly it to load'), 'blue', { align = 'right' })
  if hull then
    local stacks = #hull.raw / 4
    local per = 6
    local pages = math.max(1, math.ceil(stacks / per))
    local page = math.min(S.hold_page, pages)
    for i = (page - 1) * per + 1, math.min(page * per, stacks) do
      local id, count = wire.stack(hull.raw, i)
      local entry = S.catalog and S.catalog.index.items[id]
      local y = ty + 19 + (i - (page - 1) * per - 1) * ROW
      F.text(tx + 4, y, cut(entry and entry.name or ('Item ' .. id), 40), 'white')
      F.text(tx + tw - 4, y, 'x' .. count, 'yellow', { align = 'right' })
    end
    if stacks == 0 then F.text(tx + 4, ty + 19, 'Nothing carried', 'white') end
    F.pager(tx + tw - 2, ty + th - 16, 'hold', page, pages)
  end

  -- What it changes.
  local dx, dy, dw, dh = 136, 170, W - 136 - 9, H - 170 - 26
  F.panel(dx, dy, dw, dh)
  F.text(dx + 4, dy + 3, 'Modifiers', 'green')
  if not hull then return end
  if not (hull.ready and hull.stat_keys) then F.text(dx + 4, dy + 19, 'Reading loadout...', 'white') return end
  if #hull.stat_keys == 0 then F.text(dx + 4, dy + 19, 'None', 'white') return end
  local per = 8
  local pages = math.max(1, math.ceil(#hull.stat_keys / per))
  local page = math.min(S.stat_page, pages)
  local half = math.floor(dw / 2)
  for i = (page - 1) * per + 1, math.min(page * per, #hull.stat_keys) do
    local n = i - (page - 1) * per - 1
    local x, y = dx + 4 + (n % 2) * half, dy + 19 + math.floor(n / 2) * 13
    local key = hull.stat_keys[i]
    F.text(x, y, cut(key, 18), 'white')
    F.text(x + half - 12, y, signed(hull.stats[key]), 'green', { align = 'right' })
  end
  F.pager(dx + dw - 2, dy + 3, 'stats', page, pages)
end

function classic.draw(ui, S, style_label)
  local inv = S.inventory
  local F = frame(ui)
  F.panel(0, 0, W, H)
  F.text(6, 4, 'Orbital Exchange', 'white')
  local money = (inv and credits(inv.money) or '---') .. ' cr'
  F.text(W - 6, 4, money, 'green', { align = 'right' })
  local hull = inv and (inv.ship < 8 and hull_names[inv.ship + 1] or 'Spectating') or ''
  F.text(W - 6 - 8 * #money - 16, 4, hull, 'yellow', { align = 'right' })
  -- The tabs, as the menu's own lines: the chosen one yellow.
  F.text(6, 22, 'Market', S.tab == 'shop' and 'yellow' or 'white')
  F.hit(2, 21, 56, ROW, 'shop')
  F.text(70, 22, 'Hangar', S.tab == 'hangar' and 'yellow' or 'white')
  F.hit(66, 21, 56, ROW, 'hangar')
  if style_label then
    F.text(140, 22, style_label, 'blue')
    F.hit(136, 21, 8 * #style_label + 8, ROW, 'style')
  end
  local close = (S.keys.open or 'Esc') .. ' close'
  F.text(W - 6, 22, close, 'blue', { align = 'right' })
  F.hit(W - 10 - 8 * #close, 21, 8 * #close + 8, ROW, 'close')

  if S.tab == 'shop' then market(F, S) else hangar(F, S) end

  -- The footer: this visit, and a trade's answer.
  if inv then F.text(9, H - 16, 'This visit ' .. signed_credits(S.earned) .. ' cr', 'white') end
  if S.waiting then
    F.text(W - 6, H - 16, 'Awaiting exchange reply...', 'yellow', { align = 'right' })
  elseif S.notice then
    local alpha = S.fading and 0 or 1
    F.text(W - 6, H - 16, cut(S.notice, 44), S.error and 'red' or 'green', {
      align = 'right', key = 'wnotice' .. S.notice_serial, alpha = alpha, ease = 0.5,
    })
  end
end

return classic
