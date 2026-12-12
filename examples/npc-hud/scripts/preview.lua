-- A preview from made-up messages, to see the pack without a zone: a boss
-- fight with a mini-boss, an elite, a quest giver to talk to, telegraphs,
-- hits, a level-up and a loot roll. The messages are the decoded tables a
-- zone's bytes would give, handed to the pack's own handlers.

local M = {}

local QUEUE         -- { at, msg } in time order, or nil when not running
local START = 0
local ME = 0          -- the player's pid, for the title
local X, Y = 8192, 8192

local function unit(id, o)
  local m = {
    msg = 'unit', id = id, op = 'set', pid = nil, x = X + o.dx, y = Y + o.dy,
    prominence = o.prominence, attitude = o.attitude or 'hostile', level = o.level or 1,
    marker = o.marker or 'none', flags = o.flags or {}, hp = o.hp or 1000,
    hp_max = o.hp_max or 1000, phase = o.phase or 0, phases = o.phases or 0,
    enrage_s = o.enrage_s, notches = o.notches or {}, name = o.name, title = o.title or '',
  }
  return m
end

local function vesper(hp, phase, flags, enrage)
  return unit(41, {
    dx = -260, dy = -110, prominence = 4, level = 20, flags = flags, hp = hp, hp_max = 12000,
    phase = phase, phases = 3, enrage_s = enrage, notches = { 21845, 43690 },
    name = 'Vesper', title = 'The Rift Warden',
  })
end

local function hit(kind, amount, dx, dy)
  return { msg = 'hit', unit = 41, part = 1, kind = kind, amount = amount, x = X + dx, y = Y + dy }
end

-- The rotation (0-39) from (x, y) toward (tx, ty).
local function atan2(y, x)
  if x > 0 then return math.atan(y / x) end
  if x < 0 then return math.atan(y / x) + (y >= 0 and math.pi or -math.pi) end
  return y > 0 and math.pi / 2 or y < 0 and -math.pi / 2 or 0
end

local function toward(x, y, tx, ty)
  local a = atan2(tx - x, -(ty - y))
  return math.floor((a / (2 * math.pi) * 40 + 40.5)) % 40
end

local DIALOG = {
  [1] = {
    text = "Pilot. The Rift is stirring again and my lantern barge won't sail alone. You look like you can fly.",
    options = {
      { text = "What's in the Rift?", enabled = true },
      { text = "I'll run the lantern.", enabled = false, reason = 'Lv 9+' },
      { text = 'Show me your wares.', enabled = true },
      { text = 'Goodbye.', enabled = true },
    },
    next = { 2, nil, 3, false },
  },
  [2] = {
    text = 'Old wrecks, older engines, and the Warden. Vesper guards the gate. Keep off her lanes.',
    options = { { text = 'Back.', enabled = true }, { text = 'Goodbye.', enabled = true } },
    next = { 1, false },
  },
  [3] = {
    text = 'Shop opens when the zone has one. Come back with credits.',
    options = {},
    next = {},
  },
}

local function dialog_msg(node)
  local d = DIALOG[node]
  return { msg = 'dialog', unit = 12, node = node, text = d.text, options = d.options }
end

local function build()
  local q = {}
  local function at(t, m) q[#q + 1] = { at = t, msg = m } end
  local engaged = { 'engaged', 'you_are_target' }
  at(0, unit(12, {
    dx = -230, dy = 150, prominence = 1, attitude = 'friendly', level = 15, marker = 'offer',
    name = 'Quartermaster Ilse',
  }))
  at(0, unit(44, { dx = 250, dy = 170, prominence = 1, attitude = 'friendly', level = 6, name = 'Medic Drone' }))
  at(0, unit(42, {
    dx = -360, dy = 30, prominence = 2, level = 9, flags = { 'elite' }, hp = 2600, hp_max = 3000,
    name = 'Rift Sentinel',
  }))
  at(0, unit(43, {
    dx = 280, dy = -150, prominence = 3, level = 12, flags = { 'engaged' }, hp = 5200, hp_max = 8000,
    name = 'Foundry Overseer',
  }))
  at(0, unit(45, { dx = 120, dy = 60, prominence = 0, level = 4, name = 'Scrap Drone' }))
  at(0, vesper(12000, 1, engaged, 95))
  at(0, {
    msg = 'progress', track = 'main', level = 7, xp = 1240, xp_next = 2300, gain = 0,
    reason = 'none', level_up = false,
  })
  at(0, {
    msg = 'quest', op = 'set', name = 'The Lantern Run', stage = 'Hold the buoy while the barge restarts.',
    goals = {
      { text = 'Reach the halfway buoy', done = true, hidden = false, optional = false },
      { text = 'Hold the buoy', done = false, hidden = false, optional = false, count = 18, of = 30 },
      { done = false, hidden = true, optional = true },
    },
    timers = { { ms = 252000, running = true, up = false, label = 'Time left' } },
  })
  at(0, { msg = 'title', pid = ME, title = 'Lanternkeeper' })
  at(0.2, { msg = 'banner', style = 'boss', freq = nil, ms = 2500, text = 'Vesper' })
  -- a lane at the player, and a safe circle beside it
  local vx, vy = X - 260, Y - 110
  at(1.0, {
    msg = 'telegraph', id = 1, shape = 'lane', safe = false, unit = 41, x = vx, y = vy,
    rotation = toward(vx, vy, X, Y), size = 520, size2 = 110, ms = 1800, hold_ms = 400,
  })
  at(1.0, {
    msg = 'telegraph', id = 2, shape = 'circle', safe = true, unit = 41, x = X + 190, y = Y + 40,
    rotation = 0, size = 90, size2 = 0, ms = 1800, hold_ms = 400,
  })
  local hp = 12000
  for k = 0, 9 do
    local t = 1.4 + k * 0.35
    local weak = k % 3 == 2
    local amount = weak and 360 or 120 + (k * 37) % 90
    hp = hp - amount
    at(t, hit(weak and 'weak_point' or 'hit', amount, -270 + (k % 3) * 12, -98 + (k % 2) * 10))
    at(t, vesper(hp, 1, engaged, 95 - math.floor(t)))
  end
  at(3.2, { msg = 'hit', unit = 41, part = 0, kind = 'blocked', amount = 0, x = X - 248, y = Y - 122 })
  at(4.0, vesper(7900, 2, { 'engaged', 'shielded', 'you_are_target' }, 91))
  at(4.0, { msg = 'banner', style = 'boss', freq = nil, ms = 1800, text = 'Vesper' })
  at(4.6, {
    msg = 'telegraph', id = 3, shape = 'cone', safe = false, unit = 41, x = vx, y = vy,
    rotation = toward(vx, vy, X - 100, Y), size = 480, size2 = 60, ms = 1500, hold_ms = 300,
  })
  at(4.8, {
    msg = 'telegraph', id = 4, shape = 'ring', safe = false, unit = 43, x = X + 280, y = Y - 150,
    rotation = 0, size = 220, size2 = 140, ms = 2000, hold_ms = 300,
  })
  at(6.0, vesper(7900, 2, engaged, 89))
  at(6.2, dialog_msg(1))
  at(6.3, { msg = 'banner', style = 'quest', freq = nil, ms = 2200, text = 'The Lantern Run' })
  hp = 7900
  for k = 0, 7 do
    local t = 7.0 + k * 0.3
    hp = hp - 900 - k * 40
    at(t, hit(k % 2 == 0 and 'weak_point' or 'hit', 900 + k * 40, -266, -100))
    at(t, vesper(math.max(1, hp), 3, { 'engaged', 'enraged', 'you_are_target' }, 0))
  end
  at(9.6, hit('kill', 820, -260, -110))
  at(9.6, vesper(0, 3, { 'defeated' }, nil))
  at(9.8, {
    msg = 'progress', track = 'main', level = 8, xp = 120, xp_next = 2650, gain = 620,
    reason = 'kill', level_up = true,
  })
  at(10.0, {
    msg = 'loot', unit = 41, share = 3100, name = 'Vesper', rows = {
      { kind = 'points', amount = 155, won = true },
      { kind = 'credits', amount = 150, won = true },
      { kind = 'item', amount = 1, item = 'rift-shard', roll = 23, need = 35, won = true },
      { kind = 'item', amount = 1, item = 'wardens-lens', roll = 88, need = 5, won = false },
      { kind = 'xp', amount = 620, won = true },
    },
  })
  at(12.6, { msg = 'unit', id = 41, op = 'remove' })
  at(30, { msg = 'end' })
  return q
end

function M.running() return QUEUE ~= nil end

function M.start(clock, handle, here)
  M.stop()
  local x, y = here()
  X, Y = math.floor(x or 8192), math.floor(y or 8192)
  local me = oss.me()
  ME = me and me.pid or 0
  START = clock
  QUEUE = build()
  M.step(clock, handle)
end

function M.stop() QUEUE = nil end

function M.step(clock, handle)
  if not QUEUE then return end
  local t = clock - START
  while QUEUE and QUEUE[1] and QUEUE[1].at <= t do
    local m = table.remove(QUEUE, 1).msg
    if m.msg == 'end' then
      QUEUE = nil
      for _, id in ipairs({ 12, 41, 42, 43, 44, 45 }) do handle({ msg = 'unit', id = id, op = 'remove' }) end
      handle({ msg = 'quest', op = 'clear' })
      handle({ msg = 'title', pid = ME, title = nil })
      handle({ msg = 'preview_end' })
    else
      handle(m, true)
    end
  end
end

-- T in the preview opens Ilse's dialogue.
function M.talk(unit_id, handle)
  if unit_id == 12 then handle(dialog_msg(1), true) end
end

-- An answer in the preview: the next node, or the end.
function M.pick(_, node, option, handle)
  local d = DIALOG[node]
  local nxt = d and d.next[option + 1]
  if nxt then
    handle(dialog_msg(nxt), true)
  else
    handle({ msg = 'dialog', unit = 12, op = 'close' }, true)
  end
end

return M
