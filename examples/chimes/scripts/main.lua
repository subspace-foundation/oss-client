-- example.chimes: short tones for things that happen in the game. Entering an
-- arena plays three rising notes; your own ship changing (spectator to a ship,
-- or one ship to another) plays two; a player coming into view plays a quiet
-- blip, at most once a second. The tones are made by scripts/example-tones.py.
-- In the client they play under "Pack sounds" in the volume settings.
local SHIP           -- your ship last tick, nil until known
local SEEN = {}      -- pids in view last tick
local QUIET = 0      -- seconds before the next blip may play
local CONTACT_GAP = 1.0

function on_load()
  print('Chimes: listening')
end

function on_arena_enter(name)
  oss.sound('sounds/arena.wav', 0.8)
  SHIP, SEEN = nil, {}
  -- Everyone already in view would blip at once on arrival: give it a moment.
  QUIET = 1.5
end

function on_tick(dt)
  QUIET = math.max(0, QUIET - dt)
  local me = oss.me()
  if me and me.ship ~= nil then
    if SHIP ~= nil and me.ship ~= SHIP then
      oss.sound('sounds/ship.wav', 0.8)
    end
    SHIP = me.ship
  end
  local now, arrived = {}, false
  for _, p in ipairs(oss.visible_players()) do
    if p.pid ~= nil and not (me and p.pid == me.pid) then
      now[p.pid] = true
      if not SEEN[p.pid] then arrived = true end
    end
  end
  SEEN = now
  if arrived and QUIET == 0 then
    oss.sound('sounds/contact.wav', 0.5)
    QUIET = CONTACT_GAP
  end
end
