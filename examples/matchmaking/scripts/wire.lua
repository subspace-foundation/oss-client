-- The matchmaking page's DATA messages (spec page `matchmaking` 0.2.0).
-- `wire.decode` reads any message into the shape the page's `decode`
-- operation gives; `wire.encode` writes the client's messages from that
-- shape. Every message fits in one 472-byte frame, so nothing is streamed.
local wire = {}

wire.MAX = 472

local NAMES = {
  [0x01] = 'status_req', [0x02] = 'join', [0x03] = 'leave', [0x04] = 'sub_accept',
  [0x05] = 'ready', [0x06] = 'group',
  [0x11] = 'queues', [0x12] = 'match_state', [0x13] = 'match_end', [0x14] = 'sub_offer',
  [0x15] = 'result', [0x16] = 'group_state',
}
local TYPES = {}
for t, name in pairs(NAMES) do TYPES[name] = t end

local OPS = { 'invite', 'accept', 'decline', 'leave', 'disband' }
local PHASES = { 'arriving', 'ready_check', 'countdown', 'playing' }
local STATES = { [0] = 'none', [1] = 'searching', [2] = 'playing' }
local ACTIONS = { 'join', 'leave', 'sub', 'ready', 'group' }

local function index_of(list, v)
  for i, x in ipairs(list) do
    if x == v then return i end
  end
end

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
  local function u32()
    need(4)
    local a, b, c, d = p:byte(pos, pos + 3)
    pos = pos + 4
    return a + 256 * b + 65536 * c + 16777216 * d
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
  local function unless(v, none)
    if v ~= none then return v end
  end

  local m = { msg = NAMES[t] }
  if t == 0x01 then
    return m
  elseif t == 0x02 or t == 0x03 then
    m.req = u16()
    m.queue = str(t == 0x02 and 1 or 0, 16)
  elseif t == 0x04 then
    m.req = u16()
    m.match_id = u32()
  elseif t == 0x05 then
    m.req = u16()
    local r = u8()
    check(r <= 1)
    m.ready = r == 1
  elseif t == 0x06 then
    m.req = u16()
    m.op = OPS[u8()]
    check(m.op)
    local named = m.op == 'invite' or m.op == 'accept' or m.op == 'decline'
    m.name = str(named and 1 or 0, named and 20 or 0)
  elseif t == 0x11 then
    local count = u8()
    check(count <= 8)
    m.queues = {}
    local seen = {}
    for i = 1, count do
      local q = {}
      q.name = str(1, 16)
      check(not seen[q.name])
      seen[q.name] = true
      q.description = str(0, 32)
      local flags = u8()
      q.solo, q.groups = bit(flags, 0), bit(flags, 1)
      q.queued = u16()
      q.est_wait = unless(u16(), 0xFFFF)
      q.state = STATES[u8()]
      check(q.state)
      q.wait = u16()
      m.queues[i] = q
    end
    -- A 0.1.0 server's QUEUES ends here; a 0.2.0 server's has `hold`.
    if pos <= size then m.hold = u16() end
  elseif t == 0x12 then
    m.match_id = u32()
    m.match_type = str(1, 16)
    m.phase = PHASES[u8()]
    check(m.phase)
    m.ticks_left = unless(u32(), 0xFFFFFFFF)
    local count = u8()
    check(count >= 2 and count <= 4)
    m.teams = {}
    local freqs, slots = {}, 0
    for i = 1, count do
      local team = {}
      team.freq = u16()
      check(not freqs[team.freq])
      freqs[team.freq] = true
      team.score = u16()
      team.rating = unless(u16(), 0xFFFF)
      local pct = u8()
      check(pct <= 100 or pct == 255)
      team.win_pct = unless(pct, 255)
      local n = u8()
      check(n >= 1 and n <= 8)
      slots = slots + n
      check(slots <= 16)
      team.slots = {}
      for j = 1, n do
        local s = {}
        s.name = str(0, 20)
        s.ship = u8()
        check(s.ship <= 8)
        s.lives = unless(u8(), 255)
        local flags = u8()
        s.ready, s.lagged_out, s.sub_wanted = bit(flags, 0), bit(flags, 1), bit(flags, 2)
        s.lagouts = u8()
        s.rating = unless(u16(), 0xFFFF)
        team.slots[j] = s
      end
      m.teams[i] = team
    end
  elseif t == 0x13 then
    m.match_id = u32()
    m.winner = unless(u16(), 0xFFFF)
    m.reason = u8()
    local lo = u32()
    m.game_id = unless(lo + u32() * 4294967296, 0)
    local count = u8()
    check(count <= 16)
    m.changes = {}
    for i = 1, count do
      local c = {}
      c.name = str(1, 20)
      c.freq = u16()
      c.change = u16()
      if c.change >= 32768 then c.change = c.change - 65536 end
      m.changes[i] = c
    end
  elseif t == 0x14 then
    m.match_id = u32()
    m.match_type = str(1, 16)
    m.freq = u16()
    local ship = u8()
    check(ship <= 8)
    m.ship = unless(ship, 8)
    m.expires = unless(u32(), 0xFFFFFFFF)
  elseif t == 0x15 then
    m.req = u16()
    m.action = ACTIONS[u8()]
    check(m.action)
    m.status = u8()
    m.message = str(0, 255)
  elseif t == 0x16 then
    local count = u8()
    check(count <= 8)
    m.members = {}
    local seen = {}
    for i = 1, count do
      local name = str(1, 20)
      check(not seen[name])
      seen[name] = true
      m.members[i] = name
    end
    m.invite_from = unless(str(0, 20), '')
    m.invite_ticks = unless(u32(), 0xFFFFFFFF)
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

local function le(n, bytes)
  local out = {}
  for i = 1, bytes do
    out[i] = string.char(n % 256)
    n = math.floor(n / 256)
  end
  return table.concat(out)
end

local function str8(s, min, max)
  if type(s) ~= 'string' or #s < min or #s > max or not utf8ok(s) then return nil end
  return string.char(#s) .. s
end

-- The bytes of one of the client's messages, from the shape `decode` gives,
-- or nil and 'malformed' for one the page would refuse. The pack sends only
-- these; the server's messages are the server's to write.
function wire.encode(m)
  local t = TYPES[m.msg]
  if not t or t >= 0x11 then return nil, 'malformed' end
  if t == 0x01 then return string.char(t) end
  if not whole(m.req, 0xFFFF) then return nil, 'malformed' end
  local head = string.char(t) .. le(m.req, 2)
  if t == 0x02 or t == 0x03 then
    local q = str8(m.queue or '', t == 0x02 and 1 or 0, 16)
    if not q then return nil, 'malformed' end
    return head .. q
  elseif t == 0x04 then
    if not whole(m.match_id, 0xFFFFFFFF) then return nil, 'malformed' end
    return head .. le(m.match_id, 4)
  elseif t == 0x05 then
    if type(m.ready) ~= 'boolean' then return nil, 'malformed' end
    return head .. string.char(m.ready and 1 or 0)
  else
    local op = index_of(OPS, m.op)
    if not op then return nil, 'malformed' end
    local named = op <= 3
    local name = str8(m.name or '', named and 1 or 0, named and 20 or 0)
    if not name then return nil, 'malformed' end
    return head .. string.char(op) .. name
  end
end

return wire
