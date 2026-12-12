-- game-hud DATA messages, 0.1.0 to 0.3.0 (spec page `game-hud`).
--
-- `decode(payload)` returns the message as the spec's `decode` operation
-- gives it (a table, with `nil` where the spec says `null`), or `nil` and
-- one of the spec's error codes: `truncated`, `unknown_msg` or `malformed`.
-- A field that breaks its own range is `malformed` as soon as it is read;
-- the rules between fields are checked once the message is read.

local M = {}

local NONE = 0xFFFF

local PHASES = { [0] = 'none', 'warmup', 'playing', 'over' }
local STYLES = { [0] = 'info', 'win', 'alert', 'boss', 'quest' }
local KINDS = { [0] = 'remove', 'object', 'zone', 'waypoint' }
local STATES = { [0] = 'idle', 'moving', 'contested', 'returning' }
local ATTITUDES = { [0] = 'hostile', 'neutral', 'friendly' }
local MARKS = { [0] = 'none', 'offer', 'turn_in', 'shop' }
local UNIT_FLAGS = { 'engaged', 'shielded', 'enraged', 'defeated', 'you_are_target', 'elite' }
local HITS = { [0] = 'hit', 'weak_point', 'blocked', 'kill' }
local SHAPES = { [0] = 'cancel', 'line', 'cone', 'circle', 'ring', 'lane' }
local REASONS = { [0] = 'none', 'kill', 'quest', 'dialogue', 'other' }
local LOOT = { [0] = 'points', 'credits', 'item', 'xp' }

M.UNIT_FLAGS = UNIT_FLAGS

-- Whether the bytes are valid UTF-8 (the sandbox has no utf8 library).
local function utf8_ok(t)
  local i, n = 1, #t
  while i <= n do
    local c = t:byte(i)
    local more, low, high = 0, 0x80, 0xBF
    if c < 0x80 then
      more = 0
    elseif c >= 0xC2 and c <= 0xDF then
      more = 1
    elseif c >= 0xE0 and c <= 0xEF then
      more = 2
      if c == 0xE0 then low = 0xA0 elseif c == 0xED then high = 0x9F end
    elseif c >= 0xF0 and c <= 0xF4 then
      more = 3
      if c == 0xF0 then low = 0x90 elseif c == 0xF4 then high = 0x8F end
    else
      return false
    end
    if i + more > n then return false end
    for k = 1, more do
      local b = t:byte(i + k)
      if k == 1 then
        if b < low or b > high then return false end
      elseif b < 0x80 or b > 0xBF then
        return false
      end
    end
    i = i + more + 1
  end
  return true
end
M.utf8_ok = utf8_ok

-- A reader over one payload. Each read raises `truncated` when the bytes
-- run out; `bad()` raises `malformed`. `decode` turns both into returns.
local TRUNC, BAD = {}, {}

local function reader(p)
  local r = { i = 1, len = #p }
  local function need(n)
    if r.i + n - 1 > #p then error(TRUNC, 0) end
  end
  function r.u8()
    need(1)
    local v = p:byte(r.i)
    r.i = r.i + 1
    return v
  end
  function r.u16()
    need(2)
    local a, b = p:byte(r.i, r.i + 1)
    r.i = r.i + 2
    return a + b * 256
  end
  function r.u32()
    need(4)
    local a, b, c, d = p:byte(r.i, r.i + 3)
    r.i = r.i + 4
    return a + b * 256 + c * 65536 + d * 16777216
  end
  function r.i16()
    local v = r.u16()
    return v >= 32768 and v - 65536 or v
  end
  function r.i32()
    local v = r.u32()
    return v >= 2147483648 and v - 4294967296 or v
  end
  -- Text of `n` bytes, which must be valid UTF-8.
  function r.text(n)
    need(n)
    local t = p:sub(r.i, r.i + n - 1)
    r.i = r.i + n
    if not utf8_ok(t) then error(BAD, 0) end
    return t
  end
  return r
end

local function bad() error(BAD, 0) end
local function check(ok) if not ok then error(BAD, 0) end end
local function opt(v) if v == NONE then return nil end return v end
local function freq(v, none_ok)
  if v == NONE and none_ok then return nil end
  check(v <= 9999)
  return v
end
local function bits(flags, n)
  -- whether `flags` uses only its low `n` bits
  return flags < 2 ^ n
end
local function bit(flags, k) return math.floor(flags / 2 ^ k) % 2 == 1 end
local function xy(v)
  check(v <= 16383)
  return v
end

-- ---- 0.1.0 and 0.2.0 --------------------------------------------------------

local function state(r)
  local phase = r.u8()
  check(phase <= 3)
  local round = r.u16()
  local ms = r.u32()
  local flags = r.u8()
  check(bits(flags, 3))
  local timer = bit(flags, 0)
  if not timer then check(flags == 0 and ms == 0) end
  local len = r.u8()
  check(len <= 64)
  local objective = r.text(len)
  local count = r.u8()
  check(count <= 8)
  local scores, seen = {}, {}
  for k = 1, count do
    local f = r.u16()
    check(f <= 9999 and not seen[f])
    seen[f] = true
    scores[k] = { freq = f, score = r.i32() }
  end
  for k = 2, count do
    local a, b = scores[k - 1], scores[k]
    check(a.score > b.score or (a.score == b.score and a.freq < b.freq))
  end
  return {
    msg = 'state', phase = PHASES[phase], round = round,
    timer = timer and { ms = ms, running = bit(flags, 1), up = bit(flags, 2) } or nil,
    objective = objective, scores = scores,
  }
end

local function banner(r)
  local style = r.u8()
  check(style <= 4)
  local f = freq(r.u16(), true)
  local ms = r.u16()
  check(ms >= 100 and ms <= 60000)
  local len = r.u8()
  check(len >= 1 and len <= 64)
  return { msg = 'banner', style = STYLES[style], freq = f, ms = ms, text = r.text(len) }
end

local function point(r)
  local f = r.u16()
  check(f <= 9999)
  local delta = r.i16()
  check(delta ~= 0)
  return { msg = 'point', freq = f, delta = delta, pid = opt(r.u16()) }
end

local function marker(r)
  local id = r.u8()
  check(id <= 15)
  local kind = r.u8()
  check(kind <= 3)
  if kind == 0 then return { msg = 'marker', id = id, kind = 'remove' } end
  local f = freq(r.u16(), true)
  local x, y = xy(r.u16()), xy(r.u16())
  local st = r.u8()
  check(st <= 3)
  local radius = xy(r.u16())
  return {
    msg = 'marker', id = id, kind = KINDS[kind], freq = f, x = x, y = y,
    state = STATES[st], radius = radius,
  }
end

local function track(r)
  local progress = r.u16()
  local f = r.u16()
  local st = r.u8()
  if st == 255 then return { msg = 'track', state = 'none' } end
  check(st <= 3)
  f = freq(f, true)
  local pushers, reached, stops = r.u8(), r.u8(), r.u8()
  check(stops <= 16 and reached <= stops)
  local list = {}
  for k = 1, stops do
    list[k] = r.u16()
    if k > 1 then check(list[k] > list[k - 1]) end
  end
  return {
    msg = 'track', progress = progress, freq = f, state = STATES[st],
    pushers = pushers, reached = reached, stops = list,
  }
end

-- ---- 0.3.0 -------------------------------------------------------------------

local function unit(r)
  local id = r.u16()
  check(id ~= NONE)
  local op = r.u8()
  check(op <= 1)
  if op == 0 then return { msg = 'unit', id = id, op = 'remove' } end
  local pid = opt(r.u16())
  local x, y = xy(r.u16()), xy(r.u16())
  local prominence = r.u8()
  check(prominence <= 4)
  local attitude = r.u8()
  check(attitude <= 2)
  local level = r.u8()
  check(level <= 99)
  local mark = r.u8()
  check(mark <= 3)
  local flags = r.u8()
  check(bits(flags, 6))
  local hp, hp_max = r.u32(), r.u32()
  check(hp_max >= 1)
  local phase, phases = r.u8(), r.u8()
  check(phases <= 8)
  local enrage = opt(r.u16())
  local notches = r.u8()
  check(notches <= 7)
  local marks = {}
  for k = 1, notches do
    marks[k] = r.u16()
    if k > 1 then check(marks[k] > marks[k - 1]) end
  end
  local name_len = r.u8()
  check(name_len >= 1 and name_len <= 32)
  local name = r.text(name_len)
  local title_len = r.u8()
  check(title_len <= 32)
  local title = r.text(title_len)
  if pid then check(x == 0 and y == 0) end
  check(hp <= hp_max)
  check(phase <= phases and (phase == 0) == (phases == 0))
  local names = {}
  for k, n in ipairs(UNIT_FLAGS) do
    if bit(flags, k - 1) then names[#names + 1] = n end
  end
  return {
    msg = 'unit', id = id, op = 'set', pid = pid, x = x, y = y,
    prominence = prominence, attitude = ATTITUDES[attitude], level = level,
    marker = MARKS[mark], flags = names, hp = hp, hp_max = hp_max,
    phase = phase, phases = phases, enrage_s = enrage, notches = marks,
    name = name, title = title,
  }
end

local function hit(r)
  local u = r.u16()
  check(u ~= NONE)
  local part = r.u8()
  check(part <= 15)
  local kind = r.u8()
  check(kind <= 3)
  local amount = r.u32()
  check((amount == 0) == (kind == 2))
  local x, y = xy(r.u16()), xy(r.u16())
  return { msg = 'hit', unit = u, part = part, kind = HITS[kind], amount = amount, x = x, y = y }
end

local function telegraph(r)
  local id = r.u8()
  check(id <= 15)
  local shape = r.u8()
  check(shape <= 5)
  if shape == 0 then
    -- still 19 bytes long, but the rest is unchecked
    if r.len < 19 then error(TRUNC, 0) end
    return { msg = 'telegraph', id = id, shape = 'cancel' }
  end
  local flags = r.u8()
  check(bits(flags, 1))
  local u = opt(r.u16())
  local x, y = xy(r.u16()), xy(r.u16())
  local rot = r.u8()
  check(rot <= 39)
  local size = r.u16()
  check(size >= 1 and size <= 4096)
  local size2 = r.u16()
  local s = SHAPES[shape]
  if s == 'line' or s == 'lane' then
    check(size2 >= 1 and size2 <= 1024)
  elseif s == 'cone' then
    check(size2 >= 1 and size2 <= 360)
  elseif s == 'ring' then
    check(size2 >= 1 and size2 < size)
  else
    check(size2 == 0)
  end
  local ms = r.u16()
  check(ms <= 10000)
  local hold = r.u16()
  check(hold <= 10000)
  return {
    msg = 'telegraph', id = id, shape = s, safe = flags == 1, unit = u,
    x = x, y = y, rotation = rot, size = size, size2 = size2, ms = ms, hold_ms = hold,
  }
end

local function progress(r)
  local len = r.u8()
  check(len >= 1 and len <= 16)
  local trk = r.text(len)
  local level = r.u8()
  check(level >= 1 and level <= 99)
  local xp, nxt, gain = r.u32(), r.u32(), r.u32()
  local reason = r.u8()
  check(reason <= 4)
  local flags = r.u8()
  check(bits(flags, 1))
  if nxt == 0 then check(xp == 0) else check(xp < nxt) end
  if gain == 0 then check(reason == 0 and flags == 0) else check(reason ~= 0) end
  return {
    msg = 'progress', track = trk, level = level, xp = xp, xp_next = nxt,
    gain = gain, reason = REASONS[reason], level_up = flags == 1,
  }
end

local function loot(r)
  local u = opt(r.u16())
  local share = r.u16()
  check(share <= 10000)
  local len = r.u8()
  check(len >= 1 and len <= 32)
  local name = r.text(len)
  local count = r.u8()
  check(count <= 8)
  local rows = {}
  for k = 1, count do
    local kind = r.u8()
    check(kind <= 3)
    local amount = r.u32()
    check(amount >= 1)
    local il = r.u8()
    if kind == 2 then check(il >= 1 and il <= 32) else check(il == 0) end
    local item = r.text(il)
    local roll, need, flags = r.u8(), r.u8(), r.u8()
    check(bits(flags, 1))
    local won = flags == 1
    if roll == 0xFF or need == 0xFF then
      check(roll == 0xFF and need == 0xFF)
      roll, need = nil, nil
    else
      check(roll <= 100 and need <= 100)
      check(won == (roll <= need))
    end
    rows[k] = {
      kind = LOOT[kind], amount = amount, item = kind == 2 and item or nil,
      roll = roll, need = need, won = won,
    }
  end
  return { msg = 'loot', unit = u, share = share, name = name, rows = rows }
end

local function dialog(r)
  local u = r.u16()
  check(u ~= NONE)
  local node = r.u16()
  if node == NONE then return { msg = 'dialog', unit = u, op = 'close' } end
  local len = r.u16()
  check(len >= 1 and len <= 400)
  local text = r.text(len)
  local count = r.u8()
  check(count <= 6)
  local options = {}
  for k = 1, count do
    local ol = r.u8()
    check(ol >= 1 and ol <= 64)
    local t = r.text(ol)
    local flags = r.u8()
    check(bits(flags, 1))
    local rl = r.u8()
    check(rl <= 32)
    local enabled = flags == 1
    if enabled then check(rl == 0) end
    local reason = r.text(rl)
    options[k] = { text = t, enabled = enabled, reason = not enabled and reason or nil }
  end
  return { msg = 'dialog', unit = u, node = node, text = text, options = options }
end

local function pick(r)
  local u = r.u16()
  check(u ~= NONE)
  local node = r.u16()
  local option = r.u8()
  check(option <= 5 or option >= 0xFE)
  if option == 0xFE then
    check(node == NONE)
    return { msg = 'dialog_pick', unit = u, action = 'open' }
  end
  check(node ~= NONE)
  if option == 0xFF then
    return { msg = 'dialog_pick', unit = u, node = node, action = 'close' }
  end
  return { msg = 'dialog_pick', unit = u, node = node, action = 'pick', option = option }
end

local function quest(r)
  local op = r.u8()
  check(op <= 1)
  if op == 0 then return { msg = 'quest', op = 'clear' } end
  local nl = r.u8()
  check(nl >= 1 and nl <= 32)
  local name = r.text(nl)
  local sl = r.u8()
  check(sl <= 64)
  local stage = r.text(sl)
  local n = r.u8()
  check(n <= 5)
  local goals = {}
  for k = 1, n do
    local flags = r.u8()
    check(bits(flags, 4))
    local count, of = r.u16(), r.u16()
    local done, hidden = bit(flags, 0), bit(flags, 1)
    local counted = bit(flags, 3)
    if counted then check(of >= 1 and count <= of) else check(count == 0 and of == 0) end
    local tl = r.u8()
    check(tl <= 64)
    local text = r.text(tl)
    if hidden and not done then check(tl == 0) else check(tl >= 1) end
    goals[k] = {
      text = tl > 0 and text or nil, done = done, hidden = hidden,
      optional = bit(flags, 2), count = counted and count or nil, of = counted and of or nil,
    }
  end
  local t = r.u8()
  check(t <= 2)
  local timers = {}
  for k = 1, t do
    local ms = r.u32()
    local flags = r.u8()
    check(bits(flags, 2))
    local ll = r.u8()
    check(ll <= 32)
    timers[k] = { ms = ms, running = bit(flags, 0), up = bit(flags, 1), label = r.text(ll) }
  end
  return { msg = 'quest', op = 'set', name = name, stage = stage, goals = goals, timers = timers }
end

local function title(r)
  local pid = r.u16()
  check(pid ~= NONE)
  local len = r.u8()
  check(len <= 32)
  local t = r.text(len)
  return { msg = 'title', pid = pid, title = len > 0 and t or nil }
end

local BY_TYPE = {
  [0x01] = state, [0x02] = banner, [0x03] = point, [0x04] = marker, [0x05] = track,
  [0x06] = unit, [0x07] = hit, [0x08] = telegraph, [0x09] = progress, [0x0A] = loot,
  [0x0B] = dialog, [0x0C] = quest, [0x0D] = title, [0x81] = pick,
}

function M.decode(payload)
  if type(payload) ~= 'string' or #payload == 0 then return nil, 'truncated' end
  local f = BY_TYPE[payload:byte(1)]
  if not f then return nil, 'unknown_msg' end
  local r = reader(payload)
  r.i = 2
  local ok, v = pcall(f, r)
  if ok then return v end
  if v == TRUNC then return nil, 'truncated' end
  if v == BAD then return nil, 'malformed' end
  error(v, 0)
end

-- ---- encoding the one message a client sends --------------------------------

local function le16(v) return string.char(v % 256, math.floor(v / 256) % 256) end

M.OPEN, M.CLOSE = 0xFE, 0xFF

-- `DIALOG_PICK`: `option` 0-5, or M.OPEN (node nil) or M.CLOSE.
function M.pick(unit_id, node, option)
  return string.char(0x81) .. le16(unit_id) .. le16(node or NONE) .. string.char(option)
end

return M
