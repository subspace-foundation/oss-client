-- foundation.fireworks: a showcase of pack graphics (API 2).
--
-- * Every kill the client shows sends up a firework where the ship died: a
--   rocket climbs with a glowing tail, bursts into stars and sparks that
--   fall under gravity, a shock ring grows and fades, and a callout in big
--   display letters rises out of it. Your own kills burst gold.
-- * A shield bubble on the under layer, round your ship and your team's
--   ships on screen: it pulses and turns slowly, and a ship and its name
--   drawn over it stay clear.
-- * Light trails behind the ships on screen, fading out behind them.
--
-- Rockets, rings and callouts are elements the client moves every frame
-- from `ease` and `from`; stars and sparks are `oss.burst` particles; the
-- bubble follows its ship (`follow`). A key (the first free of F9,
-- F10 and F11) sends up a show of five rockets round your ship, to see it
-- without a fight.

local FONT = 'assets/fonts/display.png'
local ADV = 11

local COLOURS = { '#ffd25e', '#ff5fa8', '#5ef2ff', '#9bff6a', '#b48cff' }
local GOLD = '#ffd25e'
local MINE = '#5ef2ff'

local CLIMB = 0.7           -- seconds a rocket climbs
local RISE = 230            -- world pixels it climbs
local AFTER = 1.6           -- seconds the ring and callout last
local TRAIL = 16            -- points kept per ship's trail
local MAX_TRAILS = 12       -- ships with trails, nearest first

local KEY
local CLOCK = 0
local ROCKETS = {}          -- { id, x, y, colour, label, born, burst }
local NEXT_ID = 0
local QUEUE = {}            -- rockets of a preview show waiting to go: { at, ... }
local TRAILS = {}           -- pid -> list of { x, y }, newest last
local SHOWS = 0

function on_load()
  for _, k in ipairs({ 'F9', 'F10', 'F11' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  print('Fireworks: ' .. (KEY and (KEY .. ' sends up a show') or 'no free key for the preview'))
end

function on_arena_enter()
  ROCKETS, QUEUE, TRAILS = {}, {}, {}
end

local function font(extra)
  local o = { font = FONT, font_advance = ADV }
  for k, v in pairs(extra or {}) do o[k] = v end
  return o
end

local function launch(x, y, colour, label)
  NEXT_ID = NEXT_ID + 1
  ROCKETS[#ROCKETS + 1] = {
    id = NEXT_ID, x = x, y = y, colour = colour, label = label, born = CLOCK,
  }
  oss.sound('sounds/launch.wav', { volume = 0.6, x = x, y = y, pitch = 0.9 + (NEXT_ID % 5) * 0.06 })
end

-- The burst at the top of the climb: stars that fall, sparks that do not,
-- and a sound placed where it is.
local function burst(r)
  local x, y = r.x, r.y - RISE
  oss.burst({
    layer = 'world', x = x, y = y, image = 'assets/img/star.png', count = 36,
    speed = { 90, 320 }, life = { 0.9, 1.6 }, scale = { 0.9, 0.15 },
    alpha = { 1, 0 }, color = r.colour, blend = 'add', drag = 1.4, gravity = 120,
  })
  oss.burst({
    layer = 'world', x = x, y = y, image = 'assets/img/spark.png', count = 48,
    speed = { 200, 520 }, life = { 0.4, 0.9 }, scale = { 1.6, 0.1 },
    alpha = { 1, 0 }, color = '#ffffff', blend = 'add', drag = 3,
  })
  oss.sound('sounds/burst.wav', { volume = 0.8, x = x, y = y, pitch = 0.85 + (r.id % 4) * 0.1 })
end

function on_kill(ev)
  local me = oss.me()
  local mine = me and me.pid and ev.killer.pid == me.pid
  local at
  for _, p in ipairs(oss.visible_players()) do
    if p.pid == ev.killed.pid and p.on_screen then
      at = p
    end
  end
  -- A kill the client does not show on screen has no place to burst.
  if not at then return end
  local label = mine and 'NICE SHOT!' or ((ev.killed.name or '?'):upper() .. ' DOWN')
  launch(at.x, at.y, mine and GOLD or COLOURS[(ev.killed.pid or 0) % #COLOURS + 1], label)
end

local CALLS = { 'BOOM!', 'WOW!', 'KABOOM', 'NICE!', 'ENCORE' }

function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == KEY and ev.down then
    local me = oss.me()
    if not (me and me.x) then return end
    SHOWS = SHOWS + 1
    -- Four rockets fanned out round the ship, then a finale above it with
    -- the callout.
    for i = 1, 5 do
      local dx = ({ -300, 300, -150, 150, 0 })[i]
      local dy = ({ 40, 40, -30, -30, -60 })[i]
      QUEUE[#QUEUE + 1] = {
        at = CLOCK + (i - 1) * 0.3 + (i == 5 and 0.25 or 0),
        x = me.x + dx, y = me.y + 150 + dy,
        colour = COLOURS[(i + SHOWS) % #COLOURS + 1],
        label = i == 5 and CALLS[SHOWS % #CALLS + 1] or nil,
      }
    end
  end
end

local function sample_trails()
  local me = oss.me()
  local seen = {}
  local list = {}
  for _, p in ipairs(oss.visible_players()) do
    if p.on_screen and p.x then
      list[#list + 1] = p
    end
  end
  if me and me.x then
    table.sort(list, function(a, b)
      return (a.x - me.x) ^ 2 + (a.y - me.y) ^ 2 < (b.x - me.x) ^ 2 + (b.y - me.y) ^ 2
    end)
  end
  for i, p in ipairs(list) do
    if i > MAX_TRAILS then break end
    seen[p.pid] = true
    local t = TRAILS[p.pid] or {}
    local last = t[#t]
    -- A jump (a warp, a respawn) starts the trail again.
    if last and (p.x - last.x) ^ 2 + (p.y - last.y) ^ 2 > 400 ^ 2 then
      t = {}
    end
    -- A ship that has moved adds a point; one standing still lets its trail
    -- shrink away.
    last = t[#t]
    if not last or (p.x - last.x) ^ 2 + (p.y - last.y) ^ 2 > 36 then
      t[#t + 1] = { x = p.x, y = p.y }
    elseif #t > 0 then
      table.remove(t, 1)
    end
    while #t > TRAIL do table.remove(t, 1) end
    TRAILS[p.pid] = t
  end
  for pid in pairs(TRAILS) do
    if not seen[pid] then TRAILS[pid] = nil end
  end
end

function on_tick(dt)
  CLOCK = CLOCK + dt
  local waiting = {}
  for _, q in ipairs(QUEUE) do
    if CLOCK >= q.at then
      launch(q.x, q.y, q.colour, q.label)
    else
      waiting[#waiting + 1] = q
    end
  end
  QUEUE = waiting
  local keep = {}
  for _, r in ipairs(ROCKETS) do
    local age = CLOCK - r.born
    if age >= CLIMB and not r.burst then
      r.burst = true
      burst(r)
    end
    if age < CLIMB + AFTER + 0.5 then
      keep[#keep + 1] = r
    end
  end
  ROCKETS = keep
  sample_trails()
end

local function rocket(g, r)
  local age = CLOCK - r.born
  local k = 'r' .. r.id
  local top = r.y - RISE
  if age < CLIMB then
    -- The rocket's head eases from the ground to the top; its tail is a
    -- stretched glow behind it.
    g.image('assets/img/glow.png', r.x - 10, top - 10, 20, 20, {
      tint = '#ffffff', blend = 'add', key = k .. 'head', ease = CLIMB / 2.2,
      from = { y = r.y - 10 },
    })
    g.image('assets/img/glow.png', r.x - 6, top - 6, 12, 60, {
      tint = r.colour, blend = 'add', alpha = 0.8, key = k .. 'tail', ease = CLIMB / 2.2,
      from = { y = r.y - 6 }, pivot = { 0.5, 0 },
    })
    return
  end
  local a = age > CLIMB + AFTER * 0.6 and 0 or 1
  g.image('assets/img/glow.png', r.x - 90, top - 90, 180, 180, {
    tint = r.colour, blend = 'add', alpha = 0, key = k .. 'flash', ease = 0.35,
    from = { alpha = 1, scale = 0.4 },
  })
  g.image('assets/img/shock.png', r.x - 64, top - 64, 128, 128, {
    tint = r.colour, blend = 'add', alpha = 0, scale = 2.6, key = k .. 'ring', ease = 0.5,
    from = { alpha = 1, scale = 0.2 },
  })
  if not r.label then return end
  -- The callout: the colour's glow behind white letters, rising.
  g.text(r.x, top - 70, r.label, font({
    align = 'center', scale = 3.06, color = r.colour, blend = 'add', alpha = a * 0.6,
    key = k .. 'halo', ease = 0.25, from = { y = top - 20, scale = 0.5, alpha = 0 },
  }))
  g.text(r.x, top - 70, r.label, font({
    align = 'center', scale = 3, color = '#ffffff', alpha = a, key = k .. 'call',
    ease = 0.2, from = { y = top - 20, scale = 0.5, alpha = 0 },
  }))
end

local function trails(g)
  for pid, t in pairs(TRAILS) do
    local n = #t
    for i = 1, n - 1 do
      local p = t[i]
      local f = i / n
      local size = 10 + 16 * f
      g.image('assets/img/puff.png', p.x - size / 2, p.y - size / 2, size, size, {
        tint = '#7fd8ff', blend = 'add', alpha = 0.85 * f,
      })
    end
  end
end

function on_draw_world(g)
  trails(g)
  for _, r in ipairs(ROCKETS) do
    rocket(g, r)
  end
end

-- The shield bubble: under the ship and its name, so it never covers them.
-- It follows its ship (`follow`), so the client places it every frame.
function on_draw_under(g)
  local me = oss.me()
  if not (me and me.pid) then return end
  for _, p in ipairs(oss.visible_players()) do
    if p.on_screen and p.freq == me.freq and (p.pid ~= me.pid or me.alive ~= false) then
      local own = p.pid == me.pid
      local size = own and 84 or 64
      local tint = own and MINE or '#8fe8a0'
      g.image('assets/img/bubble.png', -size / 2, -size / 2, size, size, {
        tint = tint, blend = 'add', alpha = own and 0.75 or 0.45, follow = p.pid,
        key = 'bubble' .. p.pid, spin = 0.35, pulse = { rate = 0.8, alpha = 0.35, scale = 1.06 },
      })
      g.image('assets/img/glow.png', -size * 0.7, -size * 0.7, size * 1.4, size * 1.4, {
        tint = tint, blend = 'add', alpha = 0.18, key = 'aura' .. p.pid, follow = p.pid,
      })
    end
  end
end
