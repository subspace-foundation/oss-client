-- foundation.name-fx: animated effects on other players' names (spec page
-- name-effects 0.1.0), a cosmetic pack for API 2.
--
-- The zone says who wears which effect, in DATA on this pack: ALL (every
-- effect worn in the arena) and SET (changes). When the pack starts in an
-- arena it sends HELLO, so it hears the table even when it was downloaded
-- or turned on after the player entered.
--
-- Effects: 1 flames, 2 sparkles, 3 smoke, 4 electric arcs, 5 frost and
-- 6 stars and a comet in orbit. An id this pack doesn't know is a plain name.
--
-- What it draws, and where:
-- * Only round the name labels the client draws (`visible_players()`
--   `label`), so a player the client doesn't show on screen gets nothing.
-- * Only on the under layer, beneath ships, shots and names: an effect can
--   never cover a ship or a name.
-- * The full effect on the 4 labels nearest the middle of the screen, a
--   glow alone on the next 8, nothing on the rest (the spec allows 8 and
--   16); at most 24 live particles per name; an effect fades out over half
--   a second when its label goes. The client's own caps (512 particles, 8 bursts a second,
--   the area cap) hold beneath that.
--
-- It is cheap on purpose, because the client runs the draw hooks on every
-- tick. A timer step (25 a second) does the work: it measures the labels,
-- builds each name's few shapes and starts the bursts. The under hook only
-- places those shapes at each ship; the client runs the flicker, twinkle
-- and spin (`pulse`, `spin`) every frame.

local HELLO, ALL, SET = 0x01, 0x11, 0x12
local MAX_ENTRIES = 150

local STEP = 0.04                  -- seconds between runs
-- The spec allows 8 full and 16 glows; the client re-runs the under hook
-- on every tick, so the pack keeps to fewer to stay well inside a pack's
-- CPU time.
local FULL, GLOWS = 4, 8           -- labels with the full effect, then a glow
local PER_NAME = 24                -- live particles per name
local FADE = 0.5                   -- seconds to fade out
local BURSTS_PER_SEC = 7           -- under the client's 8, for the whole pack

local IMG = {
  glow = 'assets/img/glow.png', spark = 'assets/img/spark.png',
  halo = 'assets/img/halo.png', flame = 'assets/img/flame.png',
  star = 'assets/img/star.png', puff = 'assets/img/puff.png',
  flake = 'assets/img/flake.png', arc = 'assets/img/arc.png',
}

local CLOCK = 0        -- seconds, a step at a time
local T = 0            -- seconds, every tick (for the orbits)
local MEASURE = true   -- the HUD measures the labels after each step
local WORN = {}       -- pid -> effect id, from the zone
local SEEN = {}       -- pid -> { fx, dx, dy, w, h, tier, x, y, fade, live, next }
local LABELS = {}     -- pid -> { dx, dy, w, h, tier }: labels the HUD measured
local BUDGET = 0      -- bursts the pack may start now
local TURN = 0        -- round robin over names for bursts
local TIMER
local ASKED = false    -- HELLO sent in this arena

-- ---- the zone's messages ---------------------------------------------------

-- Reads a message by the spec's rules, checked in its order: the message
-- ({ msg = 'hello' }, or { msg = 'all' or 'set', entries = { { pid =,
-- effect = }, ... } }), or nil and 'truncated', 'unknown_msg' or
-- 'malformed'. A global, so the tests can run the spec's vectors through it.
function decode(payload)
  local kind = payload:byte(1)
  if not kind then
    return nil, 'truncated'
  end
  if kind == HELLO then
    return { msg = 'hello' }
  end
  if kind ~= ALL and kind ~= SET then
    return nil, 'unknown_msg'
  end
  local all = kind == ALL
  local count = payload:byte(2)
  if not count then
    return nil, 'truncated'
  end
  if count > MAX_ENTRIES or (not all and count == 0) then
    return nil, 'malformed'
  end
  if #payload < 2 + 3 * count then
    return nil, 'truncated'
  end
  local out, seen = {}, {}
  for i = 0, count - 1 do
    local lo, hi, effect = payload:byte(3 + 3 * i, 5 + 3 * i)
    local pid = lo + hi * 256
    if pid == 0xFFFF or seen[pid] or (all and effect == 0) then
      return nil, 'malformed'
    end
    seen[pid] = true
    out[#out + 1] = { pid = pid, effect = effect }
  end
  return { msg = all and 'all' or 'set', entries = out }
end

-- ALL replaces the table and SET changes it; anything else, or a message
-- that breaks the rules, is ignored.
function on_ext(payload)
  local m = decode(payload)
  if not m or m.msg == 'hello' then
    return
  end
  if m.msg == 'all' then
    WORN = {}
  end
  for _, e in ipairs(m.entries) do
    WORN[e.pid] = e.effect ~= 0 and e.effect or nil
  end
end

-- ---- a step: fades and the burst budget ----------------------------------------

local SHAPES, COLOR, halo, orbit, burst_one -- below

-- The work of a step: fades, the burst budget, which names get what, their
-- shapes for the next runs of the under hook, and a burst.
local function step()
  CLOCK = CLOCK + STEP
  if not ASKED and oss.arena_name() then
    ASKED = true
    oss.send(string.char(HELLO))
  end
  MEASURE = true
  BUDGET = math.min(BURSTS_PER_SEC, BUDGET + STEP * BURSTS_PER_SEC)
  -- A label measured since the last step holds its effect up; one that has
  -- gone fades out, at its ship while the client draws that, else where it
  -- was last drawn.
  for pid, s in pairs(SEEN) do
    if not (LABELS[pid] and WORN[pid]) then
      s.fade = s.fade - STEP / FADE
      if s.fade <= 0 then
        SEEN[pid] = nil
      end
    end
  end
  for pid, l in pairs(LABELS) do
    if WORN[pid] then
      local s = SEEN[pid]
      if not s then
        s = { fade = 0, live = {}, next = CLOCK }
        SEEN[pid] = s
      end
      s.fade = math.min(1, s.fade + STEP / FADE)
      s.fx, s.dx, s.dy, s.w, s.h, s.tier = WORN[pid], l.dx, l.dy, l.w, l.h, l.tier
    end
  end
  for pid, s in pairs(SEEN) do
    s.ops = {}
    local k = pid % 97 / 97
    if s.tier == 2 and SHAPES[s.fx] then
      SHAPES[s.fx](s.ops, pid .. ':', s, s.fade, k)
    elseif COLOR[s.fx] then
      halo(s.ops, pid .. ':', s, COLOR[s.fx], s.fade * 0.4, 8, 1)
    end
  end
  burst_one()
end

local function run()
  if not TIMER then
    TIMER = timer.every(STEP * 1000, step)
  end
end

-- The steps run from the start, and the first in an arena asks the zone for
-- the table, in case the pack started after the zone sent it (a host may not
-- know the arena yet in `on_load`). The zone answers at most one HELLO a
-- second, and a second ALL only repeats the first.
function on_load()
  ASKED = false
  run()
end

function on_arena_enter()
  WORN, SEEN, LABELS = {}, {}, {}
  ASKED = true
  oss.send(string.char(HELLO))
  run()
end

function on_arena_leave()
  WORN, SEEN, LABELS = {}, {}, {}
  ASKED = false
  if TIMER then
    timer.cancel(TIMER)
    TIMER = nil
  end
end

-- ---- where each label is -----------------------------------------------------

-- The HUD context knows where a world pixel is drawn; the under layer is in
-- world pixels. So each label's box is measured here, relative to its ship,
-- in world pixels, and the under layer adds the ship's place.
function on_draw_hud(ui)
  if not MEASURE then
    return
  end
  MEASURE = false
  if next(WORN) == nil then
    LABELS = {}
    return
  end
  local cx, cy = ui.width / 2, ui.height / 2
  local ranked = {}
  for _, p in ipairs(oss.visible_players()) do
    local l = p.label
    if l and p.on_screen and p.pid and WORN[p.pid] then
      local hx, hy = ui.from_world(p.x, p.y)
      local zoom = (ui.from_world(p.x + 64, p.y) - hx) / 64
      if zoom > 0 then
        local mx, my = l.x + l.w / 2 - cx, l.y + l.h / 2 - cy
        ranked[#ranked + 1] = {
          pid = p.pid, d = mx * mx + my * my,
          dx = (l.x - hx) / zoom, dy = (l.y - hy) / zoom, w = l.w / zoom, h = l.h / zoom,
        }
      end
    end
  end
  table.sort(ranked, function(a, b) return a.d < b.d end)
  LABELS = {}
  for i, r in ipairs(ranked) do
    if i > FULL + GLOWS then
      break
    end
    r.tier = i <= FULL and 2 or 1
    LABELS[r.pid] = r
  end
end

-- ---- particles, within the budgets -------------------------------------------

local function live(s)
  local n, keep = 0, {}
  for _, b in ipairs(s.live) do
    if b.till > CLOCK then
      n = n + b.n
      keep[#keep + 1] = b
    end
  end
  s.live = keep
  return n
end

-- Starts `spec` for name `s` if the pack's burst budget and the name's
-- particle budget allow, with no more particles than the name has room for.
local function burst(s, spec)
  local n = math.min(spec.count, PER_NAME - live(s))
  if BUDGET < 1 or n < 1 then
    return false
  end
  spec.count = n
  spec.layer = 'under'
  if oss.burst(spec) then
    BUDGET = BUDGET - 1
    s.live[#s.live + 1] = { till = CLOCK + spec.life[2], n = n }
    return true
  end
  return false
end

-- A number in [0, 1) from three numbers, the same each time: for places
-- that hold still for a while and then move on.
local function hash(a, b, c)
  local h = math.sin(a * 12.9898 + b * 78.233 + c * 37.719) * 43758.5453
  return h - math.floor(h)
end

local BURSTS = {
  [1] = function(b, k) -- embers rising from the flames
    return { x = b.x + b.w * hash(k, CLOCK, 1), y = b.y + b.h * 0.3, image = IMG.spark,
      count = 6, speed = { 25, 60 }, angle = { -2.1, -1.0 }, life = { 0.5, 1.0 },
      scale = { 1.3, 0.3 }, color = '#ffb347', blend = 'add', gravity = -40 }
  end,
  [2] = function(b, k) -- glints
    return { x = b.x + b.w * hash(k, CLOCK, 2), y = b.y + b.h * hash(k, CLOCK, 3),
      image = IMG.spark, count = 5, speed = { 10, 30 }, life = { 0.3, 0.7 },
      scale = { 1.4, 0 }, color = '#fff3b0', blend = 'add' }
  end,
  [3] = function(b, k) -- puffs rising off the name
    return { x = b.x + b.w * hash(k, CLOCK, 4), y = b.y + b.h * 0.4, image = IMG.puff,
      count = 3, speed = { 8, 20 }, angle = { -2.0, -1.1 }, life = { 1.2, 1.8 },
      scale = { 0.3, 1.0 }, alpha = { 0.4, 0 }, color = '#8d939e', drag = 0.4 }
  end,
  [4] = function(b, k) -- sparks off the arcs
    local left = hash(k, CLOCK, 5) < 0.5
    return { x = left and b.x - 2 or b.x + b.w + 2, y = b.y + b.h / 2, image = IMG.spark,
      count = 6, speed = { 80, 160 }, life = { 0.1, 0.25 }, scale = { 1, 0.2 },
      color = '#bff4ff', blend = 'add', drag = 3 }
  end,
  [5] = function(b, k) -- snow motes
    return { x = b.x + b.w * hash(k, CLOCK, 6), y = b.y, image = IMG.spark,
      count = 4, speed = { 4, 14 }, life = { 0.8, 1.4 }, scale = { 0.9, 0.4 },
      color = '#e8f8ff', blend = 'add', gravity = 25 }
  end,
  [6] = function(b, k) -- stardust off the comet
    local a = -CLOCK * 1.1 + k
    return { x = b.x + b.w / 2 + math.cos(a) * (b.w / 2 + 12),
      y = b.y + b.h / 2 + math.sin(a) * (b.h / 2 + 9), image = IMG.spark,
      count = 3, speed = { 5, 20 }, life = { 0.3, 0.6 }, scale = { 1, 0 },
      color = '#cfe9ff', blend = 'add' }
  end,
}

-- ---- the effects -------------------------------------------------------------

-- Each name's shapes are built once a step, in the label's own space (0, 0
-- is its top left), as { image, x, y, w, h, options }. `key` names a shape
-- from one run to the next, so the client keeps its pulse and spin going.
COLOR = { '#ff6a20', '#ffd75e', '#6f7682', '#3fb8ff', '#8fd3ff', '#b48cff' }

local function img(ops, key, path, x, y, w, h, o)
  o.key = key
  ops[#ops + 1] = { path, x, y, w, h, o }
end

function halo(ops, key, b, color, a, pad, rate)
  img(ops, key .. 'h', IMG.halo, -pad, -pad * 0.6, b.w + pad * 2, b.h + pad * 1.2,
    { tint = color, blend = 'add', alpha = a, pulse = { rate = rate or 1.5, alpha = a * 0.5 } })
end

SHAPES = {}

SHAPES[1] = function(ops, key, b, a) -- flames
  halo(ops, key, b, '#ff6a20', a * 0.6, 10, 3.3)
  local n = math.max(2, math.min(3, math.floor(b.w / 16)))
  local base = b.h * 0.7
  for i = 0, n - 1 do
    local x = (i + 0.5) * b.w / n
    img(ops, key .. 'f' .. i, IMG.flame, x - 6, base - 22, 12, 22, {
      tint = i % 2 == 0 and '#ff6a24' or '#ffa040', blend = 'add', alpha = a * 0.95,
      pivot = { 0.5, 1 }, pulse = { rate = 2.7 + i * 0.9, scale = 0.55 },
    })
  end
end

SHAPES[2] = function(ops, key, b, a, k) -- sparkles
  halo(ops, key, b, '#ffd75e', a * 0.35, 8, 0.8)
  for i = 0, 2 do
    -- Each star twinkles in a spot for a while, then moves to another.
    local period = 1.6 + 0.4 * i
    local spot = math.floor(CLOCK / period + i * 0.37 + k)
    local x = -6 + (b.w + 12) * hash(k, spot, i)
    local y = -6 + (b.h + 12) * hash(spot, i, k)
    local sz = 9 + 5 * hash(i, k, spot)
    img(ops, key .. 's' .. i .. ':' .. spot, IMG.star, x - sz / 2, y - sz / 2, sz, sz, {
      tint = i % 2 == 0 and '#fff6c8' or '#ffd75e', blend = 'add', alpha = a,
      spin = 1.5,
      pulse = { rate = 1 / period * 2, alpha = 0, scale = 0.4 },
    })
  end
end

SHAPES[3] = function(ops, key, b, a) -- smoke
  for i = 0, 1 do
    local x = b.w * (i + 0.5) / 2
    img(ops, key .. 'p' .. i, IMG.puff, x - 12, -10 - i * 3, 24, 24, {
      tint = '#9aa0aa', alpha = a * 0.5, spin = 0.3 + i * 0.15,
      pulse = { rate = 0.4 + i * 0.13, alpha = a * 0.1, scale = 1.35 },
    })
  end
end

SHAPES[4] = function(ops, key, b, a, k) -- electric arcs
  halo(ops, key, b, '#3fb8ff', a * 0.55, 8, 7.5)
  -- Two arcs along the label, each flicking to another of the four frames
  -- every step.
  local f = math.floor(CLOCK / STEP + 0.5)
  for i, y in ipairs({ -6, b.h - 6 }) do
    local frame = math.floor(hash(f, i, k) * 4) % 4
    img(ops, key .. 'a' .. i, IMG.arc, -4, y, b.w + 8, 12, {
      src = { 0, frame * 16, 96, 16 }, tint = '#9feeff', blend = 'add',
      alpha = a * (i == 1 and 1 or 0.7),
    })
  end
end

SHAPES[5] = function(ops, key, b, a) -- frost
  halo(ops, key, b, '#8fd3ff', a * 0.5, 9, 0.5)
  for i, x in ipairs({ -6, b.w + 6 }) do
    img(ops, key .. 'x' .. i, IMG.flake, x - 8, b.h / 2 - 8, 16, 16, {
      tint = '#e6f7ff', blend = 'add', alpha = a * 0.9, spin = i == 1 and 0.5 or -0.5,
      pulse = { rate = 0.7, scale = 0.8 },
    })
  end
end

SHAPES[6] = function(ops, key, b, a, k) -- stars and a comet in orbit
  halo(ops, key, b, '#b48cff', a * 0.3, 8, 0.6)
  -- The orbits move every frame, so the under hook places them (`orbit`);
  -- here are their options.
  b.orbit = {
    { tint = '#fff3c4', blend = 'add', alpha = a, spin = 3, key = key .. 'o1' },
    { tint = '#fff3c4', blend = 'add', alpha = a, spin = 3, key = key .. 'o2' },
    { tint = '#9fd8ff', blend = 'add', alpha = a, key = key .. 'c' },
  }
end

-- The orbiting stars and the comet, placed from the tick clock.
function orbit(g, s, x, y, k)
  local cx, cy = x + s.w / 2, y + s.h / 2
  local rx, ry = s.w / 2 + 12, s.h / 2 + 9
  for i = 1, 2 do
    local th = T * 1.6 + i * math.pi + k
    g.image(IMG.star, cx + math.cos(th) * rx - 5, cy + math.sin(th) * ry - 5, 10, 10, s.orbit[i])
  end
  local phi = -T * 1.1 + k
  g.image(IMG.glow, cx + math.cos(phi) * rx - 6, cy + math.sin(phi) * ry - 6, 12, 12, s.orbit[3])
end

-- One burst a step, round the names with the full effect in turn, where
-- each was last drawn.
function burst_one()
  if BUDGET < 1 then
    return
  end
  local full = {}
  for pid, s in pairs(SEEN) do
    if s.tier == 2 and LABELS[pid] and s.x then
      full[#full + 1] = pid
    end
  end
  if #full == 0 then
    return
  end
  table.sort(full)
  TURN = TURN % #full + 1
  local pid = full[TURN]
  local s = SEEN[pid]
  local make = BURSTS[s.fx]
  if make and s.next <= CLOCK then
    local b = { x = s.x, y = s.y, w = s.w, h = s.h }
    if burst(s, make(b, pid % 97 / 97)) then
      s.next = CLOCK + 0.12
    end
  end
end

function on_tick(dt)
  T = T + dt
end

-- Runs on every tick: it only places each name's shapes at its ship.
function on_draw_under(g)
  if next(SEEN) == nil then
    return
  end
  for _, p in ipairs(oss.visible_players()) do
    local s = p.pid and SEEN[p.pid]
    if s and p.on_screen then
      s.x, s.y = p.x + s.dx, p.y + s.dy
    end
  end
  for pid, s in pairs(SEEN) do
    local x, y, ops = s.x, s.y, s.ops
    if x and ops then
      for i = 1, #ops do
        local o = ops[i]
        g.image(o[1], x + o[2], y + o[3], o[4], o[5], o[6])
      end
      if s.orbit and s.tier == 2 and s.fx == 6 then
        orbit(g, s, x, y, pid % 97 / 97)
      end
    end
  end
end
