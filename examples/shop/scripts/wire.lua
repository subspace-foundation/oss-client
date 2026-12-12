-- The shop page's DATA messages (spec page `shop` 0.3.0). The streaming
-- entry point bounds the work done in each sandbox call.
local wire = {}
local names = {
  [1] = 'catalog_req', [2] = 'buy', [3] = 'sell', [4] = 'use',
  [17] = 'catalog', [18] = 'inventory', [19] = 'result', [20] = 'cooldown', [21] = 'reward',
}
local actions = { 'buy', 'sell', 'use' }

-- A catalogue item as the pack keeps it: `item.name` reads `item[3]`.
local slots = {
  item_id = 1, category_id = 2, name = 3, description = 4, buy_price = 5, sell_price = 6,
  mask = 7, max_count = 8, usable = 9, cooldown = 10, props = 11, key = 12,
}
local Item = {
  __index = function(t, k)
    local i = slots[k]
    if i then return t[i] end
  end,
}

-- What the pack's copy of a catalogue may cost, in estimated bytes (the
-- message, plus each item's table and strings). A catalogue past it is
-- dropped, not kept. Every shape the page allows up to about 1.7 MB was
-- measured to fit, with all eight hulls full, well inside the sandbox's
-- memory; only the page's very largest (4096 items in nearly 256 KB) are
-- over.
wire.BUDGET = 1700000
-- An item's estimated cost before its strings: its table, its slot in the
-- index and its category's list.
local ITEM_COST = 320

local function check(ok)
  if not ok then error('malformed', 0) end
end

local function utf8(s)
  if not s:find('[\128-\255]') then return end
  local i = 1
  while i <= #s do
    local a, b = s:byte(i, i + 1)
    if a < 128 then
      i = i + 1
    else
      check(a >= 194 and a <= 244 and b and b >= 128 and b <= 191)
      local width = a < 224 and 2 or (a < 240 and 3 or 4)
      check((a ~= 224 or b >= 160) and (a ~= 237 or b < 160)
        and (a ~= 240 or b >= 144) and (a ~= 244 or b < 144))
      for j = 2, width - 1 do
        local c = s:byte(i + j)
        check(c and c >= 128 and c <= 191)
      end
      i = i + width
    end
  end
end

function wire.start(payload, server_only, index)
  local pos, size = 1, #payload
  local function need(n)
    if pos + n - 1 > size then error('truncated', 0) end
  end
  local function u8()
    need(1)
    local a = payload:byte(pos)
    pos = pos + 1
    return a
  end
  local function u16()
    need(2)
    local a, b = payload:byte(pos, pos + 1)
    pos = pos + 2
    return a + 256 * b
  end
  local function u32()
    need(4)
    local a, b, c, d = payload:byte(pos, pos + 3)
    pos = pos + 4
    return a + 256 * b + 65536 * c + 16777216 * d
  end
  local function i32()
    local n = u32()
    if n >= 2147483648 then n = n - 4294967296 end
    return n
  end
  local function positive(n)
    check(n > 0)
    return n
  end
  local function str(min, max)
    local n = u8()
    need(n)
    check(n >= min and n <= max)
    local s = payload:sub(pos, pos + n - 1)
    pos = pos + n
    utf8(s)
    return s
  end
  local phase, left, m
  local ids, categories, last = {}, {}, 0
  -- The catalogue's items in wire order, for their keys (shop 0.3.0), and
  -- the keys seen.
  local order, keys = {}, {}
  -- The catalogue's items are read: since 0.3.0 each item's key may follow.
  -- Returns the message when there is nothing more to read.
  local function items_done()
    if phase == 'catalog' and pos <= size and #order > 0 then
      phase, left = 'keys', #order
      return nil
    end
    return m
  end
  local function step()
    if not m then
      local t = u8()
      if not names[t] then error('unknown_msg', 0) end
      if server_only and t < 17 then return nil, 'direction' end
      m = { msg = names[t] }
      if t == 1 then return m end
      if t <= 4 then
        m.req = u16()
        m.item_id = positive(u16())
        if t ~= 4 then m.count = positive(u16()) end
        return m
      end
      if t == 19 then
        m.req = u16()
        m.action = actions[u8()]
        check(m.action)
        m.status = u8()
        m.item_id = u16()
        m.message = str(0, 255)
        return m
      end
      if t == 20 then
        m.item_id = positive(u16())
        m.remaining = u32()
        return m
      end
      if t == 21 then
        m.money_delta = i32()
        m.exp_delta = i32()
        m.reason = u8()
        m.text = str(0, 64)
        check(m.money_delta ~= 0 or m.exp_delta ~= 0)
        return m
      end
      -- The pack's own copy keeps an inventory's entries as they came, 4
      -- bytes each (see `wire.stack`), and a catalogue's items only in the
      -- index: no list per message.
      if not index then m.items = {} end
      if t == 18 then
        m.money = u32()
        m.ship = u8()
        check(m.ship <= 8)
        left = u16()
        need(left * 4)
        -- Distinct ids, each in a catalogue of at most 4096: more is hostile.
        check(left <= 4096)
        if index then m.raw = payload:sub(pos, pos + left * 4 - 1) end
        check(m.ship ~= 8 or left == 0)
        phase = 'inventory'
      else
        check(size <= 262144)
        m.catalog_id = u32()
        if index then
          index.catalog_id = m.catalog_id
          index.cost = size
        end
        left = u8()
        m.categories = {}
        phase = 'categories'
      end
    end
    -- At most 32 catalogue entries or about 2 KB of the payload per call (with
    -- a call every 80 ms, a full catalogue takes about 10 s, well under the
    -- CPU cap), or 256 inventory entries, which cost little each.
    local start = pos
    for _ = 1, phase == 'inventory' and 256 or 32 do
      if pos - start > 2048 then break end
      if left == 0 then
        if phase == 'inventory' then
          -- Since 0.2.0, the player's exp may follow the items.
          if pos <= size then m.exp = u32() end
          return m
        end
        if phase == 'categories' then
          left = u16()
          check(left <= 4096)
          phase = 'catalog'
          if left == 0 then return m end
        else
          local done = items_done()
          if done then return done end
        end
      end
      if phase == 'keys' then
        -- One key per item, in wire order: 1-32 of a-z, 0-9, _ and -, or
        -- empty for none; no two items share one.
        local key = str(0, 32)
        local item = order[#order - left + 1]
        if key ~= '' then
          check(not key:find('[^a-z0-9_%-]') and not keys[key])
          keys[key] = true
          if index then
            item[12] = key
            index.cost = index.cost + #key
          else
            item.key = key
          end
        end
      elseif phase == 'categories' then
        local id = positive(u8())
        check(not categories[id])
        categories[id] = true
        m.categories[#m.categories + 1] = { category_id = id, name = str(1, 32) }
      elseif phase == 'inventory' then
        local id = u16()
        check(id > last)
        last = id
        local count = positive(u16())
        if index then
          index.counts[id] = count
        else
          m.items[#m.items + 1] = { item_id = id, count = count }
        end
      else
        local id = positive(u16())
        check(not ids[id])
        ids[id] = true
        local category = u8()
        check(categories[category])
        local name, description = str(1, 32), str(0, 255)
        local buy_price, sell_price = u32(), u32()
        local mask = positive(u8())
        local max_count = positive(u16())
        local flags = u8()
        local usable, consumed = flags % 2 == 1, math.floor(flags / 2) % 2 == 1
        check(usable or not consumed)
        local cooldown = u32()
        local item
        if index then
          -- The pack's own copy: the fields in the array part, read by name
          -- through `Item` (a hash per item would cost twice the memory).
          item = setmetatable({ id, category, name, description, buy_price, sell_price,
            mask, max_count, usable, cooldown }, Item)
        else
          item = { item_id = id, category_id = category, name = name, description = description,
            buy_price = buy_price, sell_price = sell_price, max_count = max_count,
            usable = usable, consumed = consumed, cooldown = cooldown }
          item.ships = {}
          for ship = 0, 7 do
            if math.floor(mask / 2 ^ ship) % 2 == 1 then
              item.ships[#item.ships + 1] = ship
            end
          end
        end
        local first = pos
        local n = u8()
        check(n <= 32)
        local props = {}
        for j = 1, n do
          local key = str(1, 24)
          check(not key:find('[^!-~]'))
          local delta = u32()
          if delta >= 2147483648 then delta = delta - 4294967296 end
          if not index then props[j] = { key = key, delta = delta } end
        end
        order[#order + 1] = item
        if not index then
          item.props = props
          m.items[#m.items + 1] = item
        else
          -- Modifiers stay as they came, one string per item, read with
          -- `wire.props` for the item on screen and `wire.each_prop` for totals.
          local packed = payload:sub(first, pos - 1)
          item[11] = packed
          if usable then index.abilities = true end
          index.cost = index.cost + ITEM_COST + #name + #description + #packed
          if index.cost > wire.BUDGET then error('too_large', 0) end
          index.items[id] = item
          local group = index.groups[category]
          if not group then
            group = {}
            index.groups[category] = group
          end
          group[#group + 1] = item
        end
      end
      left = left - 1
    end
    if left == 0 and phase == 'inventory' then
      if pos <= size then m.exp = u32() end
      return m
    end
    if left == 0 and phase ~= 'categories' then
      local done = items_done()
      if done then return done end
    end
  end
  return function()
    local ok, message, reason = pcall(step)
    if ok then return message, reason end
    return nil, message
  end
end

-- Calls `fn(key, delta)` for each modifier of an item's packed modifiers
-- (the bytes `wire.start` checked); returns how many there are.
function wire.each_prop(packed, fn)
  local n, pos = packed:byte(1), 2
  for _ = 1, n do
    local len = packed:byte(pos)
    local key = packed:sub(pos + 1, pos + len)
    local a, b, c, d = packed:byte(pos + len + 1, pos + len + 4)
    local delta = a + 256 * b + 65536 * c + 16777216 * d
    if delta >= 2147483648 then delta = delta - 4294967296 end
    fn(key, delta)
    pos = pos + len + 5
  end
  return n
end

-- An item's modifiers as a list of `{key, delta}`, for the few items on
-- screen: the last few are kept, so a redraw decodes nothing.
local recent, recent_n = {}, 0
function wire.props(item)
  local packed = item.props
  if type(packed) ~= 'string' then return packed end
  local list = recent[packed]
  if list then return list end
  if recent_n >= 16 then recent, recent_n = {}, 0 end
  list = {}
  wire.each_prop(packed, function(key, delta)
    list[#list + 1] = { key = key, delta = delta }
  end)
  recent[packed] = list
  recent_n = recent_n + 1
  return list
end

-- Stack `i` of an inventory's `raw` entries: its item id and count.
function wire.stack(raw, i)
  local a, b, c, d = raw:byte(i * 4 - 3, i * 4)
  return a + 256 * b, c + 256 * d
end

function wire.decode(payload)
  local step = wire.start(payload)
  repeat
    local message, reason = step()
    if message or reason then return message, reason end
  until false
end

local function word(n)
  return string.char(n % 256, math.floor(n / 256))
end

-- A request, or nil for one the page calls malformed (an item id or a
-- count of 0, or out of range). `count` is 1 when not given.
function wire.request(action, req, id, count)
  if action == 'catalog_req' then return string.char(1) end
  local code = action == 'buy' and 2 or (action == 'sell' and 3 or 4)
  count = count or 1
  local function u16(n) return n == math.floor(n) and n >= 1 and n <= 65535 end
  if not (u16(id) and (code == 4 or u16(count)) and req == math.floor(req) and req >= 0 and req <= 65535) then
    return nil
  end
  return string.char(code) .. word(req) .. word(id) .. (code == 4 and '' or word(count))
end

return wire
