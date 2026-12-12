local wire = require('wire')
local view = require('view')
local S
local keys = {}
local req = 0
local pending, request_timer, effect_timer, clock_timer, quiet_timer
-- The notice's lifetime, then its fade: one slot. With it the pack holds at
-- most all 8 of its timers (this, the request, the effect, the clock, the
-- loader, the chime, the reward and the catalogue request's), never more:
-- a one-shot timer is let go before its function runs, so the fade's timer
-- takes the lifetime's slot.
local notice_timer
-- One second from a reward's toast: later rewards join it, and its sound
-- is not played again.
local reward_timer
local refresh_allowed = true
-- Background work (reading long messages, totalling hulls) is a queue of
-- jobs run one slice at a time by one timer, so the HUD reruns at most
-- every 80 ms however many messages arrive at once.
local jobs, loader = {}, nil
-- The hull totals' job: hulls still to build, the one being built, its next stack.
local dirty, building, cursor = {}, nil, 1
local SLICE_MS = 80
-- Per hull, at most this many modifier totals and abilities are kept.
local MAX_STATS, MAX_ABILITIES = 48, 48
-- The fade at the end of a notice, in ms. How long one stays is the look's
-- `notice_secs` (a refusal 2 s more). (Not counted in `on_tick`: an API 2
-- pack with `on_tick` has its HUD drawn again on every tick.)
local FADE_MS = 500

-- The pack's look (manifest `[[setting]]`), which the zone's staff set per
-- arena: the defaults here are the manifest's. `oss.look()` where the client
-- has it; otherwise the zone's `look.<key>` settings in their text form,
-- read here with the same rules (a value that isn't one is the default).
local LOOK = {
  credits_at = { default = 'radar', choices = { radar = true, top_right = true, under_energy = true, off = true } },
  notices = { default = true, bool = true },
  notice_secs = { default = 4, min = 2, max = 15 },
  style = { default = 'classic', choices = { classic = true, modern = true } },
  style_locked = { default = false, bool = true },
}

-- The window's styles, in the order the player's Style line steps through.
local STYLES = { 'classic', 'modern' }

-- The style the window is drawn in: the zone's `style`, or the player's own
-- choice (saved in the pack's saved data) unless the zone locks it.
local function apply_style()
  local look = S.look
  S.style_locked = look.style_locked
  local mine = not look.style_locked and oss.load and oss.load('style') or nil
  S.style = (mine == 'classic' or mine == 'modern') and mine or look.style
end

local LOOK_FN = 'look'

local function read_look()
  local out = {}
  -- `oss.look` is newer than the editor stubs, so it is read by name.
  local look_fn = oss[LOOK_FN]
  local got = type(look_fn) == 'function' and look_fn() or nil
  if type(got) ~= 'table' then got = nil end
  local stored = not got and oss.settings and oss.settings() or nil
  for key, rule in pairs(LOOK) do
    local v
    if got then
      v = got[key]
    elseif stored then
      v = stored['look.' .. key]
      if rule.bool then
        if v == '1' then v = true elseif v == '0' then v = false else v = nil end
      elseif rule.min then
        v = type(v) == 'string' and v:match('^%-?[1-9]%d?$') and tonumber(v) or (v == '0' and 0 or nil)
      end
    end
    local ok
    if rule.choices then ok = type(v) == 'string' and rule.choices[v]
    elseif rule.bool then ok = type(v) == 'boolean'
    else ok = type(v) == 'number' and v == math.floor(v) and v >= rule.min and v <= rule.max end
    if ok then out[key] = v else out[key] = rule.default end
  end
  return out
end

local function sound(name, volume)
  oss.sound('sounds/' .. name .. '.wav', volume or 0.65)
end

local function reset()
  if request_timer then timer.cancel(request_timer) end
  if effect_timer then timer.cancel(effect_timer) end
  if clock_timer then timer.cancel(clock_timer) end
  if loader then timer.cancel(loader) end
  if quiet_timer then timer.cancel(quiet_timer) end
  if reward_timer then timer.cancel(reward_timer) end
  if notice_timer then timer.cancel(notice_timer) end
  reward_timer, notice_timer = nil, nil
  pending, request_timer, effect_timer, clock_timer, loader, quiet_timer = nil, nil, nil, nil, nil, nil
  jobs, dirty, building, cursor = {}, {}, nil, 1
  S = {
    tab = 'shop', hulls = {}, hull_seq = {}, inventories = 0, inventory_seq = 0, cooldowns = {}, tracked = 0, clock = 0, clock_end = 0,
    category = 1, category_page = 1, page = 1, chosen = 1,
    hull = 0, hold_page = 1, stat_page = 1, ability_page = 1, prop_page = 1,
    serial = 0, keys = keys,
    -- Money changes that were not the player's own trades, this arena.
    earned = 0,
    -- A confirmed buy or sell not yet seen in an inventory, and how many
    -- inventories had arrived when the last was confirmed.
    traded = false, traded_after = 0,
    -- Whether the zone has sent a REWARD (shop 0.2) in this arena: it then
    -- says why money changes, and the pack stops guessing from them.
    told = false,
    -- The player's exp, from the newest INVENTORY that carries it (shop
    -- 0.2); nil draws nothing.
    exp = nil,
    -- The line under the window, and over the HUD while it is closed: a
    -- trade's answer or a problem, for its lifetime (`notify`).
    notice = nil, detail = nil, error = false, fading = false, notice_serial = 0,
    look = read_look(),
    -- Rows per page of the window's lists, as the style draws them.
    pages = { items = 3, categories = 7 },
  }
  apply_style()
end

-- Shows `text` (and `detail` under it) as the notice, red if `err`, for its
-- lifetime; a new notice starts its own. `nil` clears it.
local function notify(text, detail, err)
  if notice_timer then timer.cancel(notice_timer) end
  notice_timer = nil
  S.notice, S.detail, S.error, S.fading = text, detail, err and true or false, false
  if not text then return end
  S.notice_serial = S.notice_serial + 1
  local ms = (S.look.notice_secs + (err and 2 or 0)) * 1000
  notice_timer = timer.after(ms - FADE_MS, function()
    S.fading = true
    notice_timer = timer.after(FADE_MS, function()
      notice_timer = nil
      S.notice, S.detail, S.error, S.fading = nil, nil, false, false
    end)
  end)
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
  -- A new trade's RESULT ends any earlier trade's wait for its INVENTORY.
  S.traded = false
  S.waiting = false
  notify(status[m.status] or status[11], m.message, m.status ~= 0)
  if S.error then
    sound('refuse')
  elseif m.action ~= 'use' then
    sound(m.action)
    -- The zone sends the trade's INVENTORY next: its money change is the
    -- trade's, never a reward. If it never comes (a server breaking the
    -- spec), the mark lapses so later changes are rewards again. The
    -- request's timer slot is free now, so it times this too.
    S.traded, S.traded_after = true, S.inventories
    request_timer = timer.after(2000, function()
      request_timer = nil
      S.traded = false
    end)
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

local function pump()
  loader = nil
  local job = table.remove(jobs, 1)
  if job and not job.run() then jobs[#jobs + 1] = job end
  -- A job may have queued another (and the timer with it).
  if #jobs > 0 and not loader then loader = timer.after(SLICE_MS, pump) end
end

local function loading(kind)
  for _, job in ipairs(jobs) do
    if job.kind == kind then return true end
  end
  return false
end

-- Runs `run` (a slice at a time; true when finished) now, and queues the
-- rest, in place of a queued job of the same kind.
local function start(kind, run)
  for i, job in ipairs(jobs) do
    if job.kind == kind then
      table.remove(jobs, i)
      break
    end
  end
  if run() then return end
  jobs[#jobs + 1] = { kind = kind, run = run }
  if not loader then loader = timer.after(SLICE_MS, pump) end
end

local reasons = { 'kill', 'play time', 'objective', 'staff' }

-- A change of money or exp that was not the player's trade: a toast that
-- rises and fades, joined by any more within a second, and one quiet sound.
-- `label` is the zone's text or reason, if it gave one.
local function reward(money, exp, label)
  S.earned = S.earned + money
  S.serial = S.serial + 1
  local toast = S.toast
  if reward_timer and toast then
    toast.money, toast.exp, toast.serial = toast.money + money, toast.exp + exp, S.serial
    if toast.label ~= label then toast.label = nil end
    return
  end
  S.toast = { money = money, exp = exp, label = label, serial = S.serial }
  sound('reward', 0.4)
  reward_timer = timer.after(1000, function()
    reward_timer = nil
  end)
end

-- The ready chime, at most once a second.
local function chime()
  if quiet_timer then return end
  sound('ready')
  quiet_timer = timer.after(1000, function()
    quiet_timer = nil
  end)
end

-- Asks for the catalogue when there is none and none is being read. The
-- zone sends it on arena entry, so this is for a catalogue that never came.
-- `asked` is the player's own button: a request already out says so.
local function refresh(asked)
  if S.catalog or S.too_large or loading('catalog') then return end
  if not refresh_allowed then
    if asked then
      notify('Catalogue requested', 'The exchange has been asked. Try again in a few seconds.', false)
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
    notify('Awaiting hull telemetry', nil, true)
    return
  end
  req = (req + 1) % 65536
  local id = item.item_id
  local msg = wire.request(action, req, id)
  if not msg or not oss.send(msg) then
    notify('Request queue full. Try again.', nil, true)
    sound('refuse')
    return
  end
  pending = { req = req, id = id, action = action }
  S.waiting = true
  notify(nil)
  if request_timer then timer.cancel(request_timer) end
  request_timer = timer.after(4000, function()
    request_timer, pending = nil, nil
    S.traded = false
    S.waiting = false
    notify('No exchange reply. Check your inventory before retrying.', nil, true)
  end)
end

-- The hulls' totals are built in bounded slices by one job. `dirty` holds
-- the hulls still to (re)build; the one being built starts again if its
-- inventory changes meanwhile.
local function build_slice()
  -- About 128 stacks or modifiers a slice.
  local remaining, catalog = 128, S.catalog
  while remaining > 0 do
    if building == nil or dirty[building] then
      if building == nil then
        -- The hull on screen first.
        if dirty[S.hull] then building = S.hull end
        for ship = 0, 7 do
          if building == nil and dirty[ship] then building = ship end
        end
        if building == nil then return true end
      end
      dirty[building], cursor = nil, 1
      local hull = S.hulls[building]
      if hull then hull.abilities, hull.stats, hull.stat_keys, hull.more = {}, {}, {}, false end
    end
    local hull = S.hulls[building]
    local id, count
    if hull and cursor * 4 <= #hull.raw then id, count = wire.stack(hull.raw, cursor) end
    if id then
      local item = catalog and catalog.index.items[id]
      remaining = remaining - 1
      if item then
        if item.usable then
          if #hull.abilities < MAX_ABILITIES then
            hull.abilities[#hull.abilities + 1] = item
          else
            hull.more = true
          end
        end
        local stats, keys = hull.stats, hull.stat_keys
        remaining = remaining - wire.each_prop(item.props, function(key, delta)
          if stats[key] == nil then
            if #keys >= MAX_STATS then
              hull.more = true
              return
            end
            keys[#keys + 1] = key
          end
          stats[key] = (stats[key] or 0) + count * delta
        end)
      end
      cursor = cursor + 1
    else
      if hull then hull.ready = true end
      building = nil
    end
  end
  return false
end

-- (Re)builds the totals of hull `only`, or of every hull.
local function prepare(only)
  for ship = only or 0, only or 7 do
    dirty[ship] = true
    if S.hulls[ship] then S.hulls[ship].ready = false end
  end
  if not loading('prepare') then start('prepare', build_slice) end
end

-- Drops what a hull's totals hold of a catalogue that is going.
-- Every hull is built again from the start, the one in progress too: a
-- hull is never marked ready without its totals. The totals job stops; the
-- next catalogue (or none, when one is too large) starts it again.
local function forget_totals()
  building, cursor = nil, 1
  for i, job in ipairs(jobs) do
    if job.kind == 'prepare' then
      table.remove(jobs, i)
      break
    end
  end
  for ship, hull in pairs(S.hulls) do
    hull.abilities, hull.stats, hull.stat_keys, hull.ready = nil, nil, nil, false
    dirty[ship] = true
  end
end

local function apply(m, index)
  if m.msg == 'catalog' then
    if S.catalog and S.catalog.catalog_id == m.catalog_id then return end
    m.index = index
    m.abilities = index.abilities
    S.catalog = m
    S.too_large = nil
    -- Cooldowns heard before it: only the catalogue's abilities stay.
    for id in pairs(S.cooldowns) do
      local item = index.items[id]
      if not (item and item.usable) then
        S.cooldowns[id] = nil
        S.tracked = S.tracked - 1
      end
    end
    S.category, S.category_page, S.page, S.chosen, S.prop_page = 1, 1, 1, 1, 1
    prepare()
  elseif m.msg == 'inventory' then
    -- Inventories are numbered as they arrive (`index.seq`), and a large one
    -- may finish after a newer one for another hull: it still fills in its
    -- hull for the hangar, but only the newest sets the current hull and money.
    if m.ship < 8 then
      if (S.hull_seq[m.ship] or 0) > index.seq then return end
      S.hull_seq[m.ship] = index.seq
    end
    if index.seq < S.inventory_seq then
      if m.ship < 8 then
        S.hulls[m.ship] = m
        prepare(m.ship)
      end
      return
    end
    S.inventory_seq = index.seq
    local old = S.inventory
    S.exp = m.exp
    -- A trade confirmed before this inventory arrived is in its money: the
    -- change is shown as the trade's, and never toasted, even if a reward
    -- came with it (a price may have changed, or hit the cap).
    local traded = S.traded and index.seq > S.traded_after
    if traded then S.traded = false end
    if old and old.money ~= m.money then
      local change = m.money - old.money
      if traded then
        S.money_delta = change
        S.serial = S.serial + 1
        S.money_serial = S.serial
      elseif not S.told then
        -- A shop 0.1 zone says nothing of why: any other change is a reward.
        reward(change, 0)
      end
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
  elseif m.msg == 'reward' then
    -- Shop 0.2: the zone says why money or exp changed, before the
    -- INVENTORY with the new totals.
    S.told = true
    -- The HUD shows credits only, so exp alone is no toast and no sound.
    local label = m.text ~= '' and m.text or reasons[m.reason] or 'other'
    if m.money_delta ~= 0 then reward(m.money_delta, m.exp_delta, label) end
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
            chime()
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
      if item and held and old > S.clock then chime() end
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
  if not kind or kind < 17 or kind > 21 then return end
  local index = { groups = {}, items = {}, counts = {} }
  if kind == 18 then
    S.inventories = S.inventories + 1
    index.seq = S.inventories
  end
  local step = wire.start(payload, true, index)
  local checked = kind ~= 17
  local function run()
    local m, err = step()
    if m then
      apply(m, index)
      return true
    end
    if err == 'too_large' then
      -- More than the pack can hold: drop it whole and say so.
      S.catalog, S.too_large = nil, true
      forget_totals()
      -- No catalogue will come to total them by: total them without one.
      prepare()
      return true
    end
    if err then
      -- A new catalogue that turns out malformed after the old one was let
      -- go: total the hulls without one, rather than leave them reading.
      if kind == 17 and index.catalog_id and not S.catalog then prepare() end
      return true
    end
    if not checked and index.catalog_id then
      checked = true
      -- The catalogue already shown: nothing to read. A new one: the old
      -- one goes now, so two are never held at once.
      if S.catalog and S.catalog.catalog_id == index.catalog_id then return true end
      if S.catalog then
        S.catalog = nil
        forget_totals()
      end
    end
    return false
  end
  if kind == 17 or kind == 18 then
    -- A newer inventory replaces one still being read only for the same
    -- hull (the byte after the money); another hull's is read as well.
    start(kind == 17 and 'catalog' or ('inventory' .. tostring(payload:byte(6))), run)
  else
    run()
  end
end

function on_load()
  reset()
  -- The way in is a letter menu key: the client lists it in its Esc menu
  -- (Esc, then the letter), and it opens the window in flight with the chat
  -- line empty. A letter is one pack's alone, so if another pack holds `X`
  -- (for the Exchange) the shop tries the next; F8 to F10 are shared by
  -- many packs, so it binds none of those. Only with no letter free does it
  -- draw a Shop button on the HUD. Trading and the tabs are clicks.
  for _, k in ipairs({ 'X', 'O', 'K', 'J' }) do
    if oss.bind_menu_key(k) then keys.open = k break end
  end
end

function on_arena_leave()
  reset()
end

-- The look is read again on entering an arena (the settings of the arena
-- left are gone by then: no `on_settings` says so), and whenever the
-- zone's settings or the look change.
function on_arena_enter()
  S.look = read_look()
  apply_style()
end

function on_settings()
  S.look = read_look()
  apply_style()
end

function on_look()
  S.look = read_look()
  apply_style()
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
    elseif ev.id == 'style' then
      -- The player's own style, kept in the pack's saved data for the next
      -- visit; not while the zone locks it.
      if S.style_locked then return end
      local next = STYLES[1]
      for i, name in ipairs(STYLES) do
        if name == S.style then next = STYLES[i % #STYLES + 1] end
      end
      if oss.save then oss.save('style', next) end
      S.style = next
    elseif id == 'catpage' then S.category_page = value
    elseif id == 'category' then S.category, S.page, S.chosen, S.prop_page = value, 1, 1, 1
    elseif id == 'page' then S.page, S.chosen, S.prop_page = value, (value - 1) * S.pages.items + 1, 1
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
