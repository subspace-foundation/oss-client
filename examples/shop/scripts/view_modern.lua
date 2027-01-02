-- The modern style of the window: plates and cards from the pack's own art.
local wire = require('wire')
local kit = require('kit')
local modern = {}
local ink, muted, mint, gold, red = kit.ink, kit.muted, kit.mint, kit.gold, kit.red
local hull_names, signed, credits, signed_credits = kit.hull_names, kit.signed, kit.credits, kit.signed_credits
local fit_status, buy_status = kit.fit_status, kit.buy_status

-- The item's picture by its key, or none.
local function item_art(C, item, x, y, size)
  local cell = kit.art(item)
  if cell then C.image('equipment', x, y, size, size, { src = { cell * 128, 0, 128, 128 } }) end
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
  if not current.usable then
    C.button(460, 368, 139, 27, buy, not S.waiting and 'buy:' .. current.item_id or nil, not S.waiting)
    C.button(607, 368, 139, 27, sell, not S.waiting and 'sell:' .. current.item_id or nil)
    return
  end
  -- An ability: Use beside Buy and Sell, while the hull holds one. While
  -- it cools down, the button counts the seconds left.
  C.button(460, 368, 92, 27, buy, not S.waiting and 'buy:' .. current.item_id or nil, not S.waiting)
  C.button(557, 368, 92, 27, sell, not S.waiting and 'sell:' .. current.item_id or nil)
  local left = math.max(0, (S.cooldowns[current.item_id] or 0) - S.clock)
  local use = left > 0 and string.format('Use  %ds', math.ceil(left / 100)) or 'Use'
  local can = (count or 0) > 0 and not S.waiting
  C.button(654, 368, 92, 27, use, can and 'use:' .. current.item_id or nil, can and left == 0)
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

-- Rows per page of each list, for `main.lua`'s paging.
modern.pages = { items = 3, categories = 7 }

-- The window's size in its own units: its frame, which everything is drawn
-- inside.
local FW, FH = 784, 446

function modern.draw(ui, S, style_label)
  -- Its size and centring leave room for the HUD's side columns and radar
  -- (hence more room than its frame needs); it is moved down to clear the
  -- player list, and scaled down further only where the room between the
  -- list and the chat (72 units) or the radar's text is too short for it.
  -- The list and the radar are weighed against the window at its widest,
  -- as if neither were there.
  local widest = math.min(1, (ui.width - 20) / 792, (ui.height - 72) / 604,
    (ui.height - 78) / FH)
  local left = (ui.width - FW * widest) / 2
  local top = kit.window_top(ui, left, ui.width - left)
  widest = math.min(widest, (ui.height - 72 - top) / FH)
  local bottom = kit.window_bottom(ui, top, (ui.width + FW * widest) / 2)
  local scale = math.min(widest, (bottom - top) / FH)
  if scale <= 0 then return end
  local y = math.max(top, (ui.height - 620 * scale - 58) / 2)
  y = math.min(y, bottom - FH * scale)
  local inv = S.inventory
  local C = kit.canvas(ui, (ui.width - FW * scale) / 2, y, scale)
  C.image('frame', 0, 0, FW, FH)
  C.text(24, 20, 'ORBITAL EXCHANGE', 2.4, ink)
  C.text(26, 55, inv and (inv.ship < 8 and hull_names[inv.ship + 1] or 'Spectating') or 'Awaiting arena telemetry', 1, muted, 280)
  if inv then C.text(306, 55, 'This visit ' .. signed_credits(S.earned) .. ' cr', 1, muted, 180) end
  C.button(24, 78, 112, 26, 'Market', 'shop', S.tab == 'shop')
  C.button(144, 78, 112, 26, 'Hangar', 'hangar', S.tab == 'hangar')
  C.button(725, 18, 34, 28, 'X', 'close')
  if style_label then C.button(588, 18, 130, 28, style_label, 'style') end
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

return modern
