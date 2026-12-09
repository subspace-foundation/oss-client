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
    tab = 'shop', hulls = {}, cooldowns = {}, tracked = 0, clock = 0, clock_end = 0,
    category = 1, category_page = 1, page = 1, chosen = 1,
    hull = 0, hold_page = 1, stat_page = 1, ability_page = 1, prop_page = 1,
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

-- Asks for the catalogue when there is none and none is being read. The
-- zone sends it on arena entry, so this is for a catalogue that never came.
-- `asked` is the player's own button: a request already out says so.
local function refresh(asked)
  if S.catalog or catalog_timer then return end
  if not refresh_allowed then
    if asked then
      S.notice, S.detail, S.error = 'Catalogue requested', 'The exchange has been asked. Try again in a few seconds.', false
    end
    return
  end
  local msg = wire.request('catalog_req')
  if not msg or not oss.send(msg) then return end
  refresh_allowed = false
  timer.after(10000, function()
    refresh_allowed = true
  end)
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

-- Build the visible inventories and their descriptive totals in bounded
-- slices: every hull after a catalogue, or the one hull `only` whose
-- inventory came. A newer call replaces one still running.
local analysis_timer
local function prepare(only)
  if analysis_timer then
    timer.cancel(analysis_timer)
    only = nil
  end
  local hulls, catalog = S.hulls, S.catalog
  local ship, last, cursor = only or 0, only or 7, 1
  local function slice()
    analysis_timer = nil
    local remaining = 96
    while ship <= last and remaining > 0 do
      local hull = hulls[ship]
      if hull and cursor == 1 then
        hull.abilities, hull.stats, hull.stat_keys = {}, {}, {}
        hull.ready = false
      end
      local id, count
      if hull and cursor * 4 <= #hull.raw then id, count = wire.stack(hull.raw, cursor) end
      if id then
        local item = catalog and catalog.index.items[id]
        if item then
          if item.usable then hull.abilities[#hull.abilities + 1] = item end
          for _, prop in ipairs(item.props) do
            if hull.stats[prop.key] == nil then hull.stat_keys[#hull.stat_keys + 1] = prop.key end
            hull.stats[prop.key] = (hull.stats[prop.key] or 0) + count * prop.delta
          end
        end
        cursor = cursor + 1
        remaining = remaining - 1
      else
        if hull then hull.ready = true end
        ship, cursor = ship + 1, 1
      end
    end
    if ship <= last then analysis_timer = timer.after(60, slice) end
  end
  for s, hull in pairs(hulls) do
    if s >= ship and s <= last then hull.ready = false end
  end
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
    S.category, S.category_page, S.page, S.chosen, S.prop_page = 1, 1, 1, 1, 1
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
    -- Every hull is kept for the hangar, but only as its `raw` entries; only
    -- the current one keeps a count of each item.
    if old and old ~= m then old.counts = nil end
    m.counts = index.counts
    S.inventory = m
    if m.ship < 8 then
      S.hulls[m.ship] = m
      prepare(m.ship)
    end
  elseif m.msg == 'result' then
    reply(m)
  elseif m.msg == 'cooldown' then
    local id = m.item_id
    -- Only an ability of the catalogue is timed (any id until it arrives,
    -- at most 4096 of them), and only one this hull holds chimes.
    local item = S.catalog and S.catalog.index.items[id]
    if S.catalog and not (item and item.usable) then return end
    local old = S.cooldowns[id]
    if not old then
      if m.remaining == 0 or S.tracked >= 4096 then return end
      S.tracked = S.tracked + 1
    end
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
      local held = S.inventory and S.inventory.counts and S.inventory.counts[id]
      if item and held and old > S.clock then sound('ready') end
      S.cooldowns[id] = nil
      S.tracked = S.tracked - 1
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
      handle = timer.after(60, consume)
    end
    if kind == 17 then catalog_timer = handle end
    if kind == 18 then inventory_timer = handle end
  end
  consume()
end

function on_load()
  reset()
  -- One key, to open and close the window. Packs share keys and only F8 to
  -- F10 are free of the game's, all three taken by other packs, so trading
  -- and the tabs are clicks: a key held by two packs never buys anything.
  if oss.bind_key('F9') then keys.open = 'F9' end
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
    elseif ev.id == 'refresh' then refresh(true)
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
