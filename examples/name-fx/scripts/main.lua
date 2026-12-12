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
-- * The full effect on the 8 labels nearest the middle of the screen, a
--   glow alone on the next 16, nothing on the rest (the spec's budget); at
--   most 24 live particles per name; an effect fades out over half a second
--   when its label goes. The client's own caps (512 particles, 8 bursts a
--   second, the area cap) hold beneath that.
--
-- It is cheap on purpose. A timer step (12.5 a second) does all the work:
-- it builds each name's few shapes and starts a burst, and the hooks draw
-- once after it (lua-client-api 0.14, "When draw hooks run"). Every shape
-- follows its ship (`follow`), so the client places it every frame, and
-- the client runs the flicker, twinkle, spin, orbit and fades (`pulse`,
-- `spin`, `ease`) between steps. The pack has no `on_tick`, and its under
-- hook reads no game state, so nothing runs on the ticks between steps.
-- The HUD measures the labels every other step, and the step reads where
-- the ships are only when it starts a burst.

local HELLO, ALL, SET = 0x01, 0x11, 0x12
local MAX_ENTRIES = 150

local STEP = 0.08                  -- seconds between runs
local MEASURE_EVERY = 2            -- steps between label measurements
local FULL, GLOWS = 8, 16          -- labels with the full effect, then a glow
local PER_NAME = 24                -- live particles per name
local FADE = 0.5                   -- seconds to fade out
local BURSTS_PER_SEC = 7           -- under the client's 8, for the whole pack

local IMG = {
  glow = 'assets/img/glow.png', spark = 'assets/img/spark.png',
  halo = 'assets/img/halo.png', flames = 'assets/img/flames.png',
  star = 'assets/img/star.png', puff = 'assets/img/puff.png',
  flake = 'assets/img/flake.png', arc = 'assets/img/arc.png',
}

local CLOCK = 0        -- seconds, a step at a time
local MEASURE = true   -- the HUD measures the labels after this step
local STEPS = 0        -- steps so far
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

local SHAPES, COLOR, halo, burst_one -- below

-- The work of a step: fades, the burst budget, which names get what, their
-- shapes for the next runs of the under hook, and a burst.
local function step()
  CLOCK = CLOCK + STEP
  if not ASKED and oss.arena_name() then
    ASKED = true
    oss.send(string.char(HELLO))
  end
  STEPS = STEPS + 1
  MEASURE = STEPS % MEASURE_EVERY == 0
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
    for _, o in ipairs(s.ops) do
      o[6].follow = pid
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
    return { x = b.x + b.w * hash(k, CLOCK, 1), y = b.y - FLAME_RISE * 0.5, image = IMG.spark,
      -- fewer on a short name, so its few pixels of fire aren't lost in sparks
      count = math.max(1, math.min(6, math.floor(b.w / 18))), speed = { 25, 60 },
      angle = { -2.1, -1.0 }, life = { 0.5, 1.0 },
      scale = { 0.8, 0.2 }, color = '#ffb347', blend = 'add', gravity = -40 }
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
  -- Glide to each step's values (the fades, the orbits) between steps.
  o.ease = o.ease or STEP
  ops[#ops + 1] = { path, x, y, w, h, o }
end

function halo(ops, key, b, color, a, pad, rate)
  img(ops, key .. 'h', IMG.halo, -pad, -pad * 0.6, b.w + pad * 2, b.h + pad * 1.2,
    { tint = color, blend = 'add', alpha = a, pulse = { rate = rate or 1.5, alpha = a * 0.5 } })
end

SHAPES = {}

-- Flames: a band of fire rising from the name, from `flames.png` (PixelLab
-- art: examples/name-fx.ART.md): its base on the letters' baseline, behind
-- them, and its tongues rising up through and round the letters to a little
-- above the capitals, tips and all. The band is drawn
-- pixel for pixel, never scaled: a name is filled with pieces of the strip,
-- its own two ends at the name's ends and, for a name longer than those, a
-- stretch of its middle repeated between them. Pieces meet where the flames
-- are low (FLAME_TALL), so the joins hide among the tongues.
--
-- So the fire never flickers in step, the band is drawn as narrow bands of
-- 8 to 16 pixels, also cut where the flames are low. Each band runs the 8
-- frames from its own frame and its own place in FLAME_HOLD; and a band away
-- from the name's ends may be drawn from the sheet's mirrored copy.
--
-- A shape's frame changes only when the pack draws, once a step, so a frame
-- is held a whole number of steps: mostly one, now and then two. FLAME_HOLD
-- is 13 holds long, not 8, so its longer holds fall on different frames each
-- time round: about 11 frames a second, with no steady beat.
local FLAME_W, FLAME_H, FLAME_FRAMES = 256, 23, 8 -- one frame; frames one under another
-- The sheet is 512 wide: the strip at x 0 to 255, and mirrored at 256 to 511.
local FLAME_HOLD = { 1, 1, 2, 1, 1, 1, 1, 2, 1, 1, 1, 1, 1 } -- steps each frame is held
local FLAME_CYCLE = 0 -- steps for all of FLAME_HOLD
for _, h in ipairs(FLAME_HOLD) do
  FLAME_CYCLE = FLAME_CYCLE + h
end
local FLAME_BAND = { 8, 16 } -- a narrow band's width
-- Where the band's bottom edge is, down from the label's top: under the font's row 9, the
-- letters' baseline (capitals and digits fill rows 1 to 9 of its 12, lowercase 4 to 9), so the
-- fire rises from the foot of the name and descenders hang below it. The band is drawn beneath
-- the name, so the letters stay in front of the fire.
local FLAME_BASE = 10
FLAME_RISE = FLAME_H - FLAME_BASE -- how far it reaches above the label (a global, for the embers)
-- How tall the flames stand at each column of the strip, 0 to 9: the mean
-- over the 8 frames of the flames' height there (from the base to the
-- topmost pixel), scaled from the strip's lowest column to its tallest
-- (measured from flames.png).
local FLAME_TALL = '0224444888776656655447888665667655555678887656776654567778765654456654899877656555565479877665566678888864577776675355666567889977666544567557788766655455666668887645778775655654588776455544566546688875443566665579887655665667767777888975576556688887433210'
local FLAME_L, FLAME_R = 115, 135 -- a long name keeps the strip up to x 115 and from x 135
local FLAME_MID = { 64, 140 }     -- repeated between them: the strip from x 64, 140 wide
local FLAME_OVER = 3              -- the band reaches this far past each end of the name

-- The flames at a cut between columns c - 1 and c of the strip.
local function cut_cost(c)
  return FLAME_TALL:byte(c) + FLAME_TALL:byte(c + 1) - 96
end

-- The pieces of the strip that fill `w` pixels, left to right: { x in the
-- strip, width }. Widths are whole pixels and add up to `w`. A global, so
-- the tests can check it.
function flame_pieces(w)
  w = math.max(2, math.floor(w + 0.5))
  if w <= FLAME_L + FLAME_W - FLAME_R then
    -- The strip's two ends, cut where the flames are low; each end keeps at
    -- least a third of the name.
    local lo = math.max(1, w - (FLAME_W - 1), math.floor(w / 3))
    local hi = math.min(FLAME_W - 1, w - 1, w - math.floor(w / 3))
    local best, cost
    for a = lo, hi do
      local c = cut_cost(a) + cut_cost(FLAME_W - (w - a))
      if not best or c < cost or (c == cost and math.abs(a - w / 2) < math.abs(best - w / 2)) then
        best, cost = a, c
      end
    end
    return { { 0, best }, { FLAME_W - (w - best), w - best } }
  end
  local out = { { 0, FLAME_L } }
  local mid = w - FLAME_L - (FLAME_W - FLAME_R)
  while mid > 0 do
    local n = math.min(FLAME_MID[2], mid)
    out[#out + 1] = { FLAME_MID[1], n }
    mid = mid - n
  end
  out[#out + 1] = { FLAME_R, FLAME_W - FLAME_R }
  return out
end

-- The narrow bands that fill `w` pixels, left to right: { x in the strip,
-- width }, each within one of flame_pieces(w). A global, for the tests.
function flame_bands(w)
  local out = {}
  for _, piece in ipairs(flame_pieces(w)) do
    local sx, n, p = piece[1], piece[2], 0
    while n - p > FLAME_BAND[2] do
      -- The lowest cut 8 to 16 along that leaves at least 8.
      local best, cost
      for c = p + FLAME_BAND[1], math.min(p + FLAME_BAND[2], n - FLAME_BAND[1]) do
        local cc = cut_cost(sx + c)
        if not best or cc < cost then
          best, cost = c, cc
        end
      end
      out[#out + 1] = { sx + p, best - p }
      p = best
    end
    out[#out + 1] = { sx + p, n - p }
  end
  return out
end

-- The frame `t` steps in, each frame held as FLAME_HOLD says.
local function flame_frame(t)
  local held = math.floor(t / FLAME_CYCLE) * #FLAME_HOLD
  t = t % FLAME_CYCLE
  for _, h in ipairs(FLAME_HOLD) do
    t = t - h
    if t < 0 then
      break
    end
    held = held + 1
  end
  return held % FLAME_FRAMES
end

SHAPES[1] = function(ops, key, b, a, k)
  halo(ops, key, b, '#ff5a18', a * 0.3, 9, 1.3)
  local w = math.floor(b.w + 0.5) + 2 * FLAME_OVER
  local top = FLAME_BASE - FLAME_H
  local x = -FLAME_OVER
  local bands = flame_bands(w)
  for i, band in ipairs(bands) do
    local frame = flame_frame(STEPS + math.floor(FLAME_CYCLE * FLAME_FRAMES * hash(k, i, 2)))
    local sx = band[1]
    if i > 1 and i < #bands and hash(k, i, 3) < 0.5 then
      sx = 2 * FLAME_W - band[1] - band[2] -- the same columns, mirrored
    end
    img(ops, key .. 'f' .. i, IMG.flames, x, top, band[2], FLAME_H, {
      src = { sx, frame * FLAME_H, band[2], FLAME_H }, alpha = a,
    })
    x = x + band[2]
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
  -- Each step puts the two stars and the comet a little further round, and
  -- the client eases them there, so they glide.
  local cx, cy = b.w / 2, b.h / 2
  local rx, ry = b.w / 2 + 12, b.h / 2 + 9
  for i = 1, 2 do
    local th = CLOCK * 1.6 + i * math.pi + k
    img(ops, key .. 'o' .. i, IMG.star, cx + math.cos(th) * rx - 5, cy + math.sin(th) * ry - 5, 10, 10,
      { tint = '#fff3c4', blend = 'add', alpha = a, spin = 3 })
  end
  local phi = -CLOCK * 1.1 + k
  img(ops, key .. 'c', IMG.glow, cx + math.cos(phi) * rx - 6, cy + math.sin(phi) * ry - 6, 12, 12,
    { tint = '#9fd8ff', blend = 'add', alpha = a })
end

-- One burst a step, round the names with the full effect in turn, where
-- each was last drawn.
function burst_one()
  if BUDGET < 1 then
    return
  end
  local full = {}
  for pid, s in pairs(SEEN) do
    if s.tier == 2 and LABELS[pid] then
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
  if not (make and s.next <= CLOCK) then
    return
  end
  -- Where its ship is now: read only for the burst.
  local at
  for _, p in ipairs(oss.visible_players()) do
    if p.pid == pid and p.on_screen then
      at = p
      break
    end
  end
  if at then
    local b = { x = at.x + s.dx, y = at.y + s.dy, w = s.w, h = s.h }
    if burst(s, make(b, pid % 97 / 97)) then
      s.next = CLOCK + 0.12
    end
  end
end

-- Runs after each step: draws each name's shapes, which follow its ship.
function on_draw_under(g)
  for _, s in pairs(SEEN) do
    local ops = s.ops
    if ops then
      for i = 1, #ops do
        local o = ops[i]
        g.image(o[1], s.dx + o[2], s.dy + o[3], o[4], o[5], o[6])
      end
    end
  end
end
