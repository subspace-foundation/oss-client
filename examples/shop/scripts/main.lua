local wire = require('wire')
local view = require('view')
local S
local keys = {}
local req = 0
local pending, request_timer, catalog_timer, inventory_timer, effect_timer, clock_timer
local refresh_allowed = true

local function sound(name)
  oss.sound('sounds/' .. name .. '.wav', 0.65)
end

local function reset()
  if request_timer then timer.cancel(request_timer) end
  if catalog_timer then timer.cancel(catalog_timer) end
  if inventory_timer then timer.cancel(inventory_timer) end
  if effect_timer then timer.cancel(effect_timer) end
  if clock_timer then timer.cancel(clock_timer) end
  pending, request_timer, catalog_timer, inventory_timer, effect_timer, clock_timer =
    nil, nil, nil, nil, nil, nil
  S = {
    tab = 'shop', hulls = {}, cooldowns = {}, clock = 0, clock_end = 0,
    category = 1, category_page = 1, page = 1, chosen = 1,
    hull = 0, hold_page = 1, stat_page = 1, ability_page = 1,
    serial = 0, keys = keys,
  }
end

local status = {
  [0] = 'Confirmed', 'Item no longer in catalogue', 'Trade unavailable for this item',
  'Current hull is ineligible', 'Trade outside the store area', 'Hull limit reached',
  'Insufficient credits', 'Item missing from current hull', 'Item cannot be activated',
  'Ability is cooling down', 'Exchange busy. Try again shortly.', 'Request refused',
}

local function reply(m)
  if not pending or m.req ~= pending.req or m.item_id ~= pending.id or m.action ~= pending.action then return end
  pending = nil
  timer.cancel(request_timer)
  request_timer = nil
  S.waiting = false
  S.notice = status[m.status] or status[11]
  S.detail = m.message
  S.error = m.status ~= 0
  if S.error then
    sound('refuse')
  elseif m.action ~= 'use' then
    sound(m.action)
  else
    S.activation = m.item_id
    S.serial = S.serial + 1
    if effect_timer then timer.cancel(effect_timer) end
    effect_timer = timer.after(650, function()
      effect_timer = nil
      S.activation = nil
    end)
  end
end

local function refresh()
  if S.catalog or not refresh_allowed then return end
  local msg = wire.request('catalog_req')
  if not msg or not oss.send(msg) then return end
  refresh_allowed = false
  timer.after(10000, function()
    refresh_allowed = true
  end)
end

local function selected()
  local cat = S.catalog
  local group = cat and cat.categories[S.category]
  local items = group and cat.index.groups[group.category_id]
  return items and items[S.chosen]
end

local function trade(action, item)
  if not item or not S.catalog or not S.inventory or pending then return end
  local me = oss.me()
  if me and me.ship ~= S.inventory.ship then
    S.notice, S.detail, S.error = 'Awaiting hull telemetry', nil, true
    return
  end
  req = (req + 1) % 65536
  local id = item.item_id
  local msg = wire.request(action, req, id)
  if not msg or not oss.send(msg) then
    S.notice, S.detail, S.error = 'Request queue full. Try again.', nil, true
    sound('refuse')
    return
  end
  pending = { req = req, id = id, action = action }
  S.waiting, S.notice, S.detail = true, nil, nil
  request_timer = timer.after(4000, function()
    request_timer, pending = nil, nil
    S.waiting = false
    S.notice, S.detail, S.error = 'No exchange reply. Check your inventory before retrying.', nil, true
  end)
end

-- Build the visible inventories and their descriptive totals in bounded slices.
local analysis_timer
local function prepare()
  if analysis_timer then timer.cancel(analysis_timer) end
  local hulls, catalog = S.hulls, S.catalog
  local ship, cursor = 0, 1
  local function slice()
    analysis_timer = nil
    local remaining = 24
    while ship < 8 and remaining > 0 do
      local hull = hulls[ship]
      if hull and cursor == 1 then
        hull.abilities, hull.stats, hull.stat_keys = {}, {}, {}
        hull.ready = false
      end
      local stack = hull and hull.items[cursor]
      if stack then
        local item = catalog and catalog.index.items[stack.item_id]
        if item then
          if item.usable then hull.abilities[#hull.abilities + 1] = item end
          for _, prop in ipairs(item.props) do
            if hull.stats[prop.key] == nil then hull.stat_keys[#hull.stat_keys + 1] = prop.key end
            hull.stats[prop.key] = (hull.stats[prop.key] or 0) + stack.count * prop.delta
          end
        end
        cursor = cursor + 1
        remaining = remaining - 1
      else
        if hull then hull.ready = true end
        ship, cursor = ship + 1, 1
      end
    end
    if ship < 8 then analysis_timer = timer.after(40, slice) end
  end
  for _, hull in pairs(hulls) do hull.ready = false end
  slice()
end

local function apply(m, index)
  if m.msg == 'catalog' then
    if S.catalog and S.catalog.catalog_id == m.catalog_id then return end
    m.index = index
    for _, item in ipairs(m.items) do
      if item.usable then m.abilities = true break end
    end
    S.catalog = m
    S.category, S.category_page, S.page, S.chosen = 1, 1, 1, 1
    prepare()
  elseif m.msg == 'inventory' then
    local old = S.inventory
    if old and old.money ~= m.money then
      S.money_delta = m.money - old.money
      S.serial = S.serial + 1
      S.money_serial = S.serial
    end
    if not old or old.ship ~= m.ship then
      if m.ship < 8 then S.hull = m.ship end
      S.hold_page, S.stat_page, S.ability_page = 1, 1, 1
    end
    m.counts = index.counts
    S.inventory = m
    if m.ship < 8 then S.hulls[m.ship] = m end
    prepare()
  elseif m.msg == 'result' then
    reply(m)
  elseif m.msg == 'cooldown' then
    local id = m.item_id
    local old = S.cooldowns[id]
    local function advance()
      S.clock = S.clock + 25
      local inv = S.inventory
      local abilities = inv and inv.ready and inv.abilities
      if abilities then
        for i = (S.ability_page - 1) * 3 + 1, S.ability_page * 3 do
          local item = abilities[i]
          local deadline = item and S.cooldowns[item.item_id]
          if deadline and deadline > S.clock - 25 and deadline <= S.clock then
            sound('ready')
            break
          end
        end
      end
      if S.clock >= S.clock_end then
        timer.cancel(clock_timer)
        clock_timer = nil
      end
    end
    if m.remaining == 0 then
      if old and old > S.clock then sound('ready') end
      S.cooldowns[id] = nil
    else
      local deadline = S.clock + m.remaining
      S.cooldowns[id] = deadline
      S.clock_end = math.max(S.clock_end, deadline)
      if not clock_timer then clock_timer = timer.every(250, advance) end
    end
  end
end

function on_ext(payload)
  local kind = payload:byte(1)
  if kind ~= 17 and kind ~= 18 and kind ~= 19 and kind ~= 20 then return end
  local index = { groups = {}, items = {}, counts = {} }
  local step = wire.start(payload, true, index)
  local slot = kind == 17 and catalog_timer or (kind == 18 and inventory_timer or nil)
  if slot then timer.cancel(slot) end
  local function consume()
    local m, err = step()
    local handle
    if m then
      apply(m, index)
    elseif not err then
      handle = timer.after(40, consume)
    end
    if kind == 17 then catalog_timer = handle end
    if kind == 18 then inventory_timer = handle end
  end
  consume()
end

function on_load()
  reset()
  for _, k in ipairs({ 'F9', 'F10', 'F11', 'F8' }) do
    if oss.bind_key(k) then keys.open = k break end
  end
  for action, key in pairs({ buy = 'F8', sell = 'F10', hangar = 'F6' }) do
    if key ~= keys.open and oss.bind_key(key) then keys[action] = key end
  end
end

function on_arena_enter()
  refresh()
end

function on_arena_leave()
  if analysis_timer then timer.cancel(analysis_timer) analysis_timer = nil end
  reset()
end

function on_ui_event(ev)
  if ev.kind == 'key' and ev.down then
    if ev.key == keys.open then
      S.open = not S.open
      if S.open then refresh() end
    elseif S.open and ev.key == keys.hangar then
      S.tab = S.tab == 'shop' and 'hangar' or 'shop'
    elseif S.open and S.tab == 'shop' then
      if ev.key == keys.buy then trade('buy', selected()) end
      if ev.key == keys.sell then trade('sell', selected()) end
    end
    return
  end
  if ev.kind ~= 'click' or not ev.id then return end
  if ev.id == 'open' then S.open = true refresh() return end
  local id, value = ev.id:match('^(%a+):(%d+)$')
  value = tonumber(value)
  if id == 'use' then
    local item = S.catalog and S.catalog.index.items[value]
    if item and item.usable and S.inventory and S.inventory.counts[value] then trade('use', item) end
  elseif id == 'abilitypage' then
    S.ability_page = value
  elseif S.open then
    if ev.id == 'close' then S.open = false
    elseif ev.id == 'shop' or ev.id == 'hangar' then S.tab = ev.id
    elseif ev.id == 'refresh' then refresh()
    elseif id == 'catpage' then S.category_page = value
    elseif id == 'category' then S.category, S.page, S.chosen, S.prop_page = value, 1, 1, 1
    elseif id == 'page' then S.page, S.chosen, S.prop_page = value, (value - 1) * 3 + 1, 1
    elseif id == 'select' then S.chosen, S.prop_page = value, 1
    elseif id == 'prop' then S.prop_page = value
    elseif id == 'hull' then S.hull, S.hold_page, S.stat_page = value, 1, 1
    elseif id == 'hold' then S.hold_page = value
    elseif id == 'stats' then S.stat_page = value
    elseif id == 'buy' or id == 'sell' then
      trade(id, S.catalog and S.catalog.index.items[value])
    end
  end
end

function on_draw_hud(ui)
  view.draw(ui, S)
end
