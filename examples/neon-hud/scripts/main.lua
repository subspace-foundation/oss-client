-- foundation.neon-hud: a showcase of pack graphics (API 2).
--
-- * A kill feed at the right: glass rows that slide in, glow and fade.
-- * A streak banner from your second kill in a row: big display text that
--   pops in over a pulsing glow, with a burst of sparks and a tone.
-- * An energy ring round your own ship that spins, cyan when full and pink
--   when low.
-- * Stat cards at the left (kills, deaths, streak) whose numbers pop when
--   they change, and sparks in the world where your kill died.
--
-- Everything moving between hook runs (sliding, fading, spinning, pulsing,
-- particles) is run by the client from `key`, `ease`, `from`, `spin`,
-- `pulse`, `follow` and `oss.burst`.
--
-- It is cheap on purpose. There is no `on_tick`: a timer step (4 a second)
-- keeps the clock, drops old feed rows and reads your energy. The draw hooks
-- read no game state the client changes on its own, and the ring follows
-- your ship, so the client runs them only after a step or an event, not on
-- every tick. A key (the first free of F9, F10 and F11) plays
-- a pretend kill, to see it all without a fight.

local FONT = 'assets/fonts/display.png'
local ADV = 11            -- display font advance at scale 1 (cells are 12)

local CYAN = '#5ef2ff'
local PINK = '#ff4fa3'
local GOLD = '#ffc94d'
local GLASS = '#0a1020c8'
local DIM = '#9aa6d0'

local FEED_ROWS = 5
local FEED_LIFE = 6       -- seconds a row stays
local FADE = 0.45         -- seconds a row or banner takes to fade out
local BANNER_LIFE = 2.6
local STEP = 0.25         -- seconds between timer steps

local KEY
local CLOCK = 0
local FEED = {}           -- newest first: { id, killer, killed, mine, died, born }
local NEXT_ID = 0
local KILLS, DEATHS, STREAK = 0, 0, 0
local BANNER              -- { id, title, sub, born }
local MAX_ENERGY, SHIP = 1, nil
local FAKE = 0
local BANNER_PENDING     -- the streak whose sparks the next draw starts
local RING               -- your ship's ring: { pid, f }, from the last step
local step               -- the timer step (below)

local FAKE_NAMES = { 'Vortex', 'Ember', 'Kestrel', 'Nova', 'Halcyon', 'Quill', 'Rook', 'Siren' }

function on_load()
  for _, k in ipairs({ 'F9', 'F10', 'F11' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  print('Neon HUD: ' .. (KEY and (KEY .. ' plays a pretend kill') or 'no free key for the preview'))
  timer.every(STEP * 1000, step)
end

function on_arena_enter()
  FEED, BANNER = {}, nil
  KILLS, DEATHS, STREAK = 0, 0, 0
end

local function upper(s)
  return (s or '?'):upper()
end

local function streak_title(n)
  if n == 2 then return 'DOUBLE KILL' end
  if n == 3 then return 'TRIPLE KILL' end
  if n == 4 then return 'RAMPAGE' end
  if n == 5 then return 'UNSTOPPABLE' end
  return 'GODLIKE'
end

local function add_row(killer, killed, mine, died)
  NEXT_ID = NEXT_ID + 1
  table.insert(FEED, 1, {
    id = NEXT_ID, killer = upper(killer), killed = upper(killed),
    mine = mine, died = died, born = CLOCK,
  })
  while #FEED > FEED_ROWS + 2 do
    table.remove(FEED)
  end
end

-- Sparks from the banner's centre, in the HUD.
local function banner_sparks(cx, cy, n)
  oss.burst({
    x = cx, y = cy, image = 'assets/img/spark.png', count = math.min(16 + n * 8, 64),
    speed = { 160, 520 }, life = { 0.5, 1.2 }, scale = { 1.8, 0.2 },
    alpha = { 1, 0 }, color = PINK, blend = 'add', drag = 2.2,
  })
  oss.burst({
    x = cx, y = cy, image = 'assets/img/spark.png', count = 24,
    speed = { 80, 300 }, angle = { math.pi, 2 * math.pi }, life = { 0.4, 0.9 },
    scale = { 1.2, 0.1 }, color = CYAN, blend = 'add', drag = 1.5, gravity = 260,
  })
end

local function my_kill(killed_pid)
  KILLS = KILLS + 1
  STREAK = STREAK + 1
  if STREAK >= 2 then
    BANNER = {
      id = (BANNER and BANNER.id or 0) + 1,
      title = streak_title(STREAK), sub = STREAK .. ' IN A ROW', born = CLOCK,
    }
    BANNER_PENDING = STREAK
    oss.sound('sounds/streak.wav')
  else
    oss.sound('sounds/kill.wav', 0.7)
  end
  -- Sparks in the world where the kill died, if the client shows them; a
  -- pretend kill (no pid) bursts a little ahead of your own ship.
  local at
  for _, p in ipairs(oss.visible_players()) do
    if killed_pid and p.pid == killed_pid then
      at = p
    end
  end
  local me = oss.me()
  if not killed_pid and me and me.x then
    local a = (me.rotation or 0) * math.pi / 20
    at = { x = me.x + math.sin(a) * 120, y = me.y - math.cos(a) * 120 }
  end
  if at then
    oss.burst({
      layer = 'world', x = at.x, y = at.y, image = 'assets/img/spark.png', count = 40,
      speed = { 60, 340 }, life = { 0.4, 1.1 }, scale = { 2, 0.2 },
      color = CYAN, blend = 'add', drag = 1.8,
    })
    oss.burst({
      layer = 'world', x = at.x, y = at.y, image = 'assets/img/glow.png', count = 1,
      speed = 0, life = 0.5, scale = { 0.6, 2.4 }, alpha = { 0.9, 0 },
      color = PINK, blend = 'add',
    })
  end
end

function on_kill(ev)
  local me = oss.me()
  local mypid = me and me.pid
  local mine = mypid ~= nil and ev.killer.pid == mypid
  local died = mypid ~= nil and ev.killed.pid == mypid
  add_row(ev.killer.name, ev.killed.name, mine, died)
  if died then
    if STREAK >= 2 then
      oss.sound('sounds/ended.wav')
    end
    DEATHS = DEATHS + 1
    STREAK = 0
  elseif mine then
    my_kill(ev.killed.pid)
  end
end

function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == KEY and ev.down then
    FAKE = FAKE + 1
    local victim = FAKE_NAMES[(FAKE - 1) % #FAKE_NAMES + 1]
    local me = oss.me()
    if FAKE % 6 == 0 then
      add_row(victim, me and me.name or 'YOU', false, true)
      if STREAK >= 2 then oss.sound('sounds/ended.wav') end
      DEATHS, STREAK = DEATHS + 1, 0
    else
      local other = FAKE_NAMES[(FAKE + 3) % #FAKE_NAMES + 1]
      add_row(other, FAKE_NAMES[(FAKE + 5) % #FAKE_NAMES + 1], false, false)
      add_row(me and me.name or 'YOU', victim, true, false)
      my_kill(nil)
    end
  end
end

-- The timer step: the clock, the feed and banner running out, and the
-- energy the ring shows.
function step()
  CLOCK = CLOCK + STEP
  local keep = {}
  for _, row in ipairs(FEED) do
    if CLOCK - row.born < FEED_LIFE + FADE then
      keep[#keep + 1] = row
    end
  end
  FEED = keep
  if BANNER and CLOCK - BANNER.born > BANNER_LIFE + FADE then
    BANNER = nil
  end
  local me = oss.me()
  if me and me.ship ~= SHIP then
    SHIP, MAX_ENERGY = me.ship, 1
  end
  if me and me.energy then
    MAX_ENERGY = math.max(MAX_ENERGY, me.energy)
  end
  if me and me.pid and me.alive and me.ship and me.ship < 8 and me.energy then
    RING = { pid = me.pid, f = math.max(0, math.min(1, me.energy / MAX_ENERGY)) }
  else
    RING = nil
  end
end

-- Display-font text options, with more given in `extra`.
local function font(extra)
  local o = { font = FONT, font_advance = ADV }
  for k, v in pairs(extra or {}) do o[k] = v end
  return o
end

local function feed(ui)
  local right = ui.width - 16
  local y = 132
  for i, row in ipairs(FEED) do
    if i > FEED_ROWS then break end
    local age = CLOCK - row.born
    local a = age > FEED_LIFE and 0 or 1
    local k = 'feed' .. row.id
    -- Measured once: the names don't change.
    row.wk = row.wk or ui.text_width(row.killer, font())
    row.wd = row.wd or ui.text_width(row.killed, font())
    local wk, wd = row.wk, row.wd
    local w = wk + wd + 64
    local x = right - w
    local slide = { x = x + 80, alpha = 0 }
    local accent = row.mine and CYAN or (row.died and PINK or '#7f8bff')
    ui.rect(x, y, w, 26, { fill = true, color = GLASS, alpha = a, key = k .. 'bg', ease = 0.16, from = slide })
    ui.rect(x, y, 3, 26, {
      fill = true, color = accent, blend = 'add', alpha = a, key = k .. 'bar', ease = 0.16,
      from = slide,
    })
    if row.mine or row.died then
      ui.image('assets/img/streak.png', x - 20, y - 8, w + 40, 42, {
        tint = accent .. '55', blend = 'add', alpha = a, key = k .. 'glow', ease = 0.16,
        from = { x = x + 60, alpha = 0 },
      })
    end
    ui.text(x + 14, y + 5, row.killer, font({
      color = row.mine and CYAN or '#e8ecff', alpha = a, key = k .. 'k', ease = 0.16,
      from = slide,
    }))
    ui.text(x + 22 + wk, y + 5, '>', font({
      color = GOLD, alpha = a, key = k .. 'x', ease = 0.16, from = slide,
    }))
    ui.text(x + 40 + wk, y + 5, row.killed, font({
      color = row.died and PINK or DIM, alpha = a, key = k .. 'd', ease = 0.16, from = slide,
    }))
    y = y + 32
  end
end

local function banner(ui)
  if not BANNER then return end
  local age = CLOCK - BANNER.born
  local a = age > BANNER_LIFE and 0 or 1
  local cx, cy = math.floor(ui.width / 2), math.floor(ui.height * 0.22)
  local k = 'banner' .. BANNER.id
  if BANNER_PENDING then
    banner_sparks(cx, cy, BANNER_PENDING)
    BANNER_PENDING = nil
  end
  ui.image('assets/img/streak.png', cx - 300, cy - 58, 600, 116, {
    tint = PINK, blend = 'add', alpha = a * 0.85, key = k .. 'glow', ease = 0.25,
    from = { scale = 0.2, alpha = 0 }, pulse = { rate = 1.4, alpha = 0.45 },
  })
  ui.rect(cx - 260, cy + 34, 520, 2, {
    fill = true, color = CYAN, blend = 'add', alpha = a, key = k .. 'rule', ease = 0.3,
    from = { scale = 0, alpha = 0 },
  })
  -- The title twice: an additive pink copy a little larger behind it is its glow.
  ui.text(cx, cy - 28, BANNER.title, font({
    align = 'center', scale = 3.08, color = PINK, blend = 'add', alpha = a * 0.55,
    key = k .. 'halo', ease = 0.18, from = { scale = 6, alpha = 0 },
    pulse = { rate = 2.8, alpha = 0.25 },
  }))
  ui.text(cx, cy - 28, BANNER.title, font({
    align = 'center', scale = 3, color = '#ffffff', alpha = a, key = k .. 'title',
    ease = 0.14, from = { scale = 5, alpha = 0 },
  }))
  ui.text(cx, cy + 44, BANNER.sub, font({
    align = 'center', color = CYAN, alpha = a, key = k .. 'sub', ease = 0.25,
    from = { y = cy + 70, alpha = 0 },
  }))
end

-- The energy ring round your own ship, in the world: it follows the ship,
-- so the client places it every frame and the hook needn't run to move it.
function on_draw_world(g)
  if not RING then return end
  local f = RING.f
  local low = f < 0.3
  -- Pink at no energy to cyan at full.
  local r = math.floor(255 + (0x5e - 255) * f)
  local gr = math.floor(0x4f + (0xf2 - 0x4f) * f)
  local b = math.floor(0xa3 + (0xff - 0xa3) * f)
  local tint = string.format('#%02x%02x%02x', r, gr, b)
  local size = 76
  g.image('assets/img/ring.png', -size / 2, -size / 2, size, size, {
    tint = tint, blend = 'add', alpha = 0.25 + 0.45 * (1 - f), key = 'ring',
    follow = RING.pid, spin = low and 4 or 1,
    pulse = low and { rate = 3, scale = 1.15 } or nil,
  })
end

local function card(ui, x, y, label, value, accent, k)
  ui.rect(x, y, 104, 40, { fill = true, color = GLASS, key = k .. 'bg' })
  ui.rect(x, y, 104, 2, { fill = true, color = accent, blend = 'add', key = k .. 'top' })
  ui.image('assets/img/glow.png', x - 6, y - 14, 116, 28, {
    tint = accent .. '40', blend = 'add', key = k .. 'shine',
  })
  ui.text(x + 8, y + 7, label, font({ color = DIM, scale = 0.75, pivot = { 0, 0 }, key = k .. 'label' }))
  ui.text(x + 96, y + 13, tostring(value), font({
    align = 'right', color = accent, scale = 1.5, pivot = { 1, 0.5 },
    key = k .. 'v' .. value, ease = 0.2, from = { scale = 3.5, alpha = 0 },
  }))
end

local function cards(ui)
  local x, y = 44, math.floor(ui.height / 2) - 70
  card(ui, x, y, 'KILLS', KILLS, CYAN, 'ck')
  card(ui, x, y + 48, 'DEATHS', DEATHS, PINK, 'cd')
  card(ui, x, y + 96, 'STREAK', STREAK, GOLD, 'cs')
end

function on_draw_hud(ui)
  cards(ui)
  feed(ui)
  banner(ui)
end
