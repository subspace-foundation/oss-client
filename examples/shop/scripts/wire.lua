-- The shop page's DATA messages (spec page `shop` 0.1.1). The streaming
-- entry point bounds the work done in each sandbox call.
local wire = {}
local names = {
  [1] = 'catalog_req', [2] = 'buy', [3] = 'sell', [4] = 'use',
  [17] = 'catalog', [18] = 'inventory', [19] = 'result', [20] = 'cooldown',
}
local actions = { 'buy', 'sell', 'use' }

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
      m.items = {}
      if t == 18 then
        m.money = u32()
        m.ship = u8()
        check(m.ship <= 8)
        left = u16()
        need(left * 4)
        check(m.ship ~= 8 or left == 0)
        phase = 'inventory'
      else
        check(size <= 262144)
        m.catalog_id = u32()
        left = u8()
        m.categories = {}
        phase = 'categories'
      end
    end
    for _ = 1, 8 do
      if left == 0 then
        if phase ~= 'categories' then return m end
        left = u16()
        check(left <= 4096)
        phase = 'catalog'
        if left == 0 then return m end
      end
      if phase == 'categories' then
        local id = positive(u8())
        check(not categories[id])
        categories[id] = true
        m.categories[#m.categories + 1] = { category_id = id, name = str(1, 32) }
      elseif phase == 'inventory' then
        local id = u16()
        check(id > last)
        last = id
        local count = positive(u16())
        m.items[#m.items + 1] = { item_id = id, count = count }
        if index then index.counts[id] = count end
      else
        local id = positive(u16())
        check(not ids[id])
        ids[id] = true
        local category = u8()
        check(categories[category])
        local item = { item_id = id, category_id = category }
        item.name = str(1, 32)
        item.description = str(0, 255)
        item.buy_price = u32()
        item.sell_price = u32()
        local mask = positive(u8())
        item.ships = {}
        for ship = 0, 7 do
          if math.floor(mask / 2 ^ ship) % 2 == 1 then
            item.ships[#item.ships + 1] = ship
          end
        end
        item.max_count = positive(u16())
        local flags = u8()
        item.usable = flags % 2 == 1
        item.consumed = math.floor(flags / 2) % 2 == 1
        check(item.usable or not item.consumed)
        item.cooldown = u32()
        local n = u8()
        check(n <= 32)
        item.props = {}
        for j = 1, n do
          local key = str(1, 24)
          check(not key:find('[^!-~]'))
          local delta = u32()
          if delta >= 2147483648 then delta = delta - 4294967296 end
          item.props[j] = { key = key, delta = delta }
        end
        m.items[#m.items + 1] = item
        if index then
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
    if left == 0 and phase ~= 'categories' then return m end
  end
  return function()
    local ok, message, reason = pcall(step)
    if ok then return message, reason end
    return nil, message
  end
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
