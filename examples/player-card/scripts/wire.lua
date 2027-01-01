-- The player card page's DATA messages (spec page `player-card` 0.1.0).
-- `wire.decode` reads any message into the shape the page's `decode`
-- operation gives; `wire.encode` writes any message from that shape and
-- refuses what `decode` would refuse. Every message fits in one 472-byte
-- frame.
local wire = {}

wire.MAX = 472

local NAMES = { [0x01] = 'card_req', [0x11] = 'card', [0x12] = 'card_none' }
local TYPES = {}
for t, name in pairs(NAMES) do TYPES[name] = t end

local REASONS = { [0] = 'not_here', [1] = 'hidden', [2] = 'rate' }
local REASON_CODES = {}
for code, name in pairs(REASONS) do REASON_CODES[name] = code end

-- Not in 16 bits, or no rating yet.
local NONE = 0xFFFF

local function check(ok)
  if not ok then error('malformed', 0) end
end

-- Invalid UTF-8 (overlong forms and surrogates included) is malformed.
local function utf8ok(s)
  if not s:find('[\128-\255]') then return true end
  local i = 1
  while i <= #s do
    local a, b = s:byte(i, i + 1)
    if a < 128 then
      i = i + 1
    else
      if not (a >= 194 and a <= 244 and b and b >= 128 and b <= 191) then return false end
      if (a == 224 and b < 160) or (a == 237 and b >= 160)
        or (a == 240 and b < 144) or (a == 244 and b >= 144) then
        return false
      end
      local width = a < 224 and 2 or (a < 240 and 3 or 4)
      for j = 2, width - 1 do
        local c = s:byte(i + j)
        if not (c and c >= 128 and c <= 191) then return false end
      end
      i = i + width
    end
  end
  return true
end

local function bit(n, b)
  return math.floor(n / 2 ^ b) % 2 == 1
end

-- Reads one message, raising 'truncated' or 'malformed' at the first field
-- that fails, in wire order.
local function read(p, t)
  local pos, size = 2, #p
  local function need(n)
    if pos + n - 1 > size then error('truncated', 0) end
  end
  local function u8()
    need(1)
    local a = p:byte(pos)
    pos = pos + 1
    return a
  end
  local function u16()
    need(2)
    local a, b = p:byte(pos, pos + 1)
    pos = pos + 2
    return a + 256 * b
  end
  local function str(min, max)
    local n = u8()
    need(n)
    check(n >= min and n <= max)
    local s = p:sub(pos, pos + n - 1)
    pos = pos + n
    check(utf8ok(s))
    return s
  end

  local m = { msg = NAMES[t], req = u16(), pid = u16() }
  if t == 0x12 then
    m.reason = REASONS[u8()]
    check(m.reason)
  elseif t == 0x11 then
    m.name = str(1, 20)
    local flags = u8()
    m.own, m.hidden = bit(flags, 0), bit(flags, 1)
    local titles = u8()
    check(titles <= 8)
    m.titles = {}
    for i = 1, titles do m.titles[i] = str(1, 24) end
    local rows = u8()
    check(rows <= 8)
    m.stats = {}
    local seen = {}
    for i = 1, rows do
      local game_type = str(1, 16)
      check(not seen[game_type])
      seen[game_type] = true
      local row = { game_type = game_type }
      local rating = u16()
      if rating ~= NONE then row.rating = rating end
      row.wins, row.losses, row.matches = u16(), u16(), u16()
      local rank = u16()
      if rank ~= 0 then row.rank = rank end
      m.stats[i] = row
    end
  end
  return m
end

-- The message in `payload`, or nil and the page's error name.
function wire.decode(payload)
  if #payload == 0 then return nil, 'truncated' end
  local t = payload:byte(1)
  if not NAMES[t] then return nil, 'unknown_msg' end
  if #payload > wire.MAX then return nil, 'malformed' end
  local ok, m = pcall(read, payload, t)
  if ok then return m end
  if m == 'truncated' or m == 'malformed' then return nil, m end
  error(m, 0)
end

-- Whether a message type is one the server sends.
function wire.from_server(m)
  return TYPES[m.msg] >= 0x11
end

local function whole(n, max)
  return type(n) == 'number' and n >= 0 and n <= max and n == math.floor(n)
end

local function le16(n)
  return string.char(n % 256, math.floor(n / 256))
end

local function str8(s, min, max)
  if type(s) ~= 'string' or #s < min or #s > max or not utf8ok(s) then
    error('malformed', 0)
  end
  return string.char(#s) .. s
end

local function u16(n, max)
  check(whole(n, max or 0xFFFF))
  return le16(n)
end

local function write(m)
  local t = TYPES[m.msg]
  check(t)
  local out = { string.char(t), u16(m.req), u16(m.pid) }
  if t == 0x12 then
    local code = REASON_CODES[m.reason]
    check(code)
    out[#out + 1] = string.char(code)
  elseif t == 0x11 then
    out[#out + 1] = str8(m.name, 1, 20)
    check(type(m.own) == 'boolean' and type(m.hidden) == 'boolean')
    out[#out + 1] = string.char((m.own and 1 or 0) + (m.hidden and 2 or 0))
    local titles, stats = m.titles or {}, m.stats or {}
    check(type(titles) == 'table' and type(stats) == 'table')
    check(#titles <= 8 and #stats <= 8)
    out[#out + 1] = string.char(#titles)
    for _, title in ipairs(titles) do out[#out + 1] = str8(title, 1, 24) end
    out[#out + 1] = string.char(#stats)
    local seen = {}
    for _, row in ipairs(stats) do
      check(type(row) == 'table')
      check(not seen[row.game_type])
      out[#out + 1] = str8(row.game_type, 1, 16)
      seen[row.game_type] = true
      out[#out + 1] = row.rating == nil and le16(NONE) or u16(row.rating, NONE - 1)
      out[#out + 1] = u16(row.wins) .. u16(row.losses) .. u16(row.matches)
      -- Rank 0 is "unranked", which the decoded shape gives as no rank,
      -- as it gives 0xFFFF as no rating: neither is a number there.
      check(row.rank ~= 0)
      out[#out + 1] = row.rank == nil and le16(0) or u16(row.rank)
    end
  end
  local bytes = table.concat(out)
  check(#bytes <= wire.MAX)
  return bytes
end

-- The bytes of a message, from the shape `decode` gives, or nil and
-- 'malformed' for one the page would refuse. The pack sends only CARD_REQ;
-- the others are here so the vectors check the whole page.
function wire.encode(m)
  if type(m) ~= 'table' then return nil, 'malformed' end
  local ok, bytes = pcall(write, m)
  if ok then return bytes end
  if bytes == 'malformed' then return nil, bytes end
  error(bytes, 0)
end

return wire
