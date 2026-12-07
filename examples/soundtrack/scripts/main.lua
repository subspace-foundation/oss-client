-- foundation.soundtrack: a showcase of pack sound and music (API 2).
--
-- * Music: two looping tracks in Ogg Vorbis, "Arena" and "Drift", which
--   rise in over a fade when the pack starts. Picking the other track
--   crossfades to it; turning music off fades it out. It plays under the
--   client's "Pack music" level, and not at all if the player has turned
--   off "Allow pack music".
-- * Your kills play a pluck whose `pitch` climbs with each kill in a row;
--   from the third, a fanfare plays under the key "streak", so a new one
--   replaces the last instead of stacking. Dying plays a low fall and
--   stops the fanfare (`oss.stop_sound`).
-- * Other players' kills on screen play a soft blip placed where the ship
--   died, so it is heard from that side. Picking up a flag plays a chime.
-- * A small window shows what is playing, with bars that move on the beat,
--   and has a music switch, the track list and an effects volume.
--
-- All the sounds and both tracks are made in code by scripts/example-tones.py
-- and scripts/example-music.py. A key (the first free of F9, F10 and F11)
-- plays a pretend run of events: three kills, a blip on each side, a flag
-- and a death.

local FONT = 'assets/fonts/display.png'
local ADV = 11
local DIM = '#9aa6d0'
local MAIN = '#7dffb2'
local ACCENT = '#ff5fa8'

local TRACKS = {
  { name = 'Arena', file = 'sounds/arena.ogg', bpm = 120 },
  { name = 'Drift', file = 'sounds/drift.ogg', bpm = 120 },
}

local KEY
local CLOCK = 0
local MUSIC = true
local TRACK = 1
local EFFECTS = 0.8
local COLLAPSED = false
local STREAK = 0
local FLAGS = 0
local PENDING               -- a music change refused for its budget, to try again
local LAST                  -- the last event, shown in the window: { text, colour, born }
local QUEUE = {}            -- the preview's events: { at, fn }

local function note(text, colour)
  LAST = { id = (LAST and LAST.id or 0) + 1, text = text, colour = colour, born = CLOCK }
end

local function start_music(fade, crossfade)
  local t = TRACKS[TRACK]
  return oss.music(t.file, { volume = 0.9, loop = true, fade = fade, crossfade = crossfade })
end

local function apply_music(fade, crossfade)
  if MUSIC then
    if not start_music(fade, crossfade) then PENDING = true end
  elseif not oss.music(nil, { fade = 1.5 }) then
    PENDING = true
  end
end

function on_load()
  local m = oss.load('music')
  if m ~= nil then MUSIC = m == 1 end
  local t = tonumber(oss.load('track'))
  if t and TRACKS[t] then TRACK = t end
  EFFECTS = tonumber(oss.load('effects')) or EFFECTS
  for _, k in ipairs({ 'F9', 'F10', 'F11' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  if MUSIC then apply_music(2.5, 0) end
  print('Soundtrack: ' .. (KEY and (KEY .. ' plays a pretend run of events') or 'no free key for the preview'))
end

local function play(file, opts)
  opts.volume = (opts.volume or 1) * EFFECTS
  return oss.sound(file, opts)
end

local function my_kill()
  STREAK = STREAK + 1
  -- Up a whole tone for each kill in a row, to an octave.
  local pitch = math.min(2, 2 ^ ((STREAK - 1) * 2 / 12))
  play('sounds/kill.wav', { pitch = pitch })
  if STREAK >= 3 then
    play('sounds/streak.wav', { key = 'streak', volume = 0.9 })
    note(STREAK .. ' IN A ROW', ACCENT)
  else
    note('KILL  PITCH ' .. string.format('%.2f', pitch), MAIN)
  end
end

local function my_death()
  oss.stop_sound('streak')
  play('sounds/death.wav', {})
  STREAK = 0
  note('DOWN', '#ff7a5e')
end

local function blip(x, y, side)
  play('sounds/blip.wav', { x = x, y = y, volume = 0.9 })
  note('KILL ' .. side, DIM)
end

function on_kill(ev)
  local me = oss.me()
  local mypid = me and me.pid
  if mypid and ev.killed.pid == mypid then
    my_death()
  elseif mypid and ev.killer.pid == mypid then
    my_kill()
  else
    for _, p in ipairs(oss.visible_players()) do
      if p.pid == ev.killed.pid and p.on_screen and me and me.x then
        blip(p.x, p.y, p.x < me.x and 'ON THE LEFT' or 'ON THE RIGHT')
      end
    end
  end
end

local function preview()
  local me = oss.me()
  local x, y = me and me.x or 8192, me and me.y or 8192
  local steps = {
    { 0.0, my_kill }, { 0.7, my_kill }, { 1.4, my_kill },
    { 2.4, function() blip(x - 500, y, 'ON THE LEFT') end },
    { 3.0, function() blip(x + 500, y, 'ON THE RIGHT') end },
    { 3.8, function()
      play('sounds/flag.wav', {})
      note('FLAG', '#ffd84d')
    end },
    { 4.8, my_death },
  }
  for _, s in ipairs(steps) do
    QUEUE[#QUEUE + 1] = { at = CLOCK + s[1], fn = s[2] }
  end
end

function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == KEY and ev.down then
    preview()
  elseif ev.kind == 'collapse' and ev.id == 'soundtrack' then
    COLLAPSED = ev.value
  elseif ev.kind == 'change' and ev.id == 'music' then
    MUSIC = ev.value
    oss.save('music', MUSIC and 1 or 0)
    apply_music(2, 0)
  elseif ev.kind == 'pick' and ev.id == 'tracks' and ev.index ~= TRACK then
    TRACK = ev.index
    oss.save('track', TRACK)
    if MUSIC then apply_music(2, 3) end
  elseif ev.kind == 'change' and ev.id == 'effects' then
    EFFECTS = ev.value
    oss.save('effects', EFFECTS)
  end
end

function on_tick(dt)
  CLOCK = CLOCK + dt
  local waiting = {}
  for _, q in ipairs(QUEUE) do
    if CLOCK >= q.at then q.fn() else waiting[#waiting + 1] = q end
  end
  QUEUE = waiting
  -- A music change refused for its budget (2 a second) is tried again.
  if PENDING then
    PENDING = nil
    apply_music(2, 3)
  end
  local me = oss.me()
  local f = me and me.flags or 0
  if f > FLAGS then
    play('sounds/flag.wav', {})
    note('FLAG', '#ffd84d')
  end
  FLAGS = f
end

local function font(extra)
  local o = { font = FONT, font_advance = ADV }
  for k, v in pairs(extra or {}) do o[k] = v end
  return o
end

-- Bars that move on the beat: each pulses at a multiple of the track's
-- beat, so the client keeps them in time between hook runs.
local function bars(ui, x, y, w, h)
  local n = 12
  local bw = math.floor(w / n) - 3
  local beat = TRACKS[TRACK].bpm / 60
  for i = 1, n do
    local rate = beat * ({ 1, 2, 0.5, 1, 4, 2, 1, 0.5, 2, 1, 4, 1 })[i]
    local tall = h * (0.35 + 0.65 * ((i * 7) % 5) / 4)
    ui.image('assets/img/bar.png', x + (i - 1) * (bw + 3), y + h - tall, bw, tall, {
      tint = i % 3 == 0 and ACCENT or MAIN, blend = 'add', alpha = MUSIC and 0.9 or 0.15,
      key = 'bar' .. i .. (MUSIC and 'on' or 'off') .. TRACK,
      pivot = { 0.5, 1 }, pulse = MUSIC and { rate = rate, scale = 0.35, alpha = 0.4 } or nil,
    })
  end
end

function on_draw_hud(ui)
  local x, y, w = ui.window('soundtrack', ui.width - 300, ui.height - 330, 270, 210, {
    title = 'Soundtrack', draggable = true, collapsible = true, collapsed = COLLAPSED, color = MAIN,
  })
  if not x then return end
  local pad = 10
  local cx, cy, cw = x + pad, y + pad, w - 2 * pad
  ui.text(cx, cy, MUSIC and 'NOW PLAYING' or 'MUSIC OFF', font({ color = DIM, scale = 0.75, pivot = { 0, 0 } }))
  ui.text(cx, cy + 12, MUSIC and TRACKS[TRACK].name:upper() or '-', font({
    color = MAIN, scale = 1.5, pivot = { 0, 0 }, key = 'title' .. TRACK .. tostring(MUSIC),
    ease = 0.3, from = { x = cx + 30, alpha = 0 },
  }))
  bars(ui, cx + cw - 110, cy, 110, 36)
  cy = cy + 46
  local _, h = ui.toggle('music', cx, cy, 'Music', MUSIC, { color = MAIN })
  cy = cy + h + 6
  local rows = {}
  for i, t in ipairs(TRACKS) do rows[i] = { text = t.name, color = MAIN } end
  ui.list('tracks', cx, cy, cw, 38, rows, { selected = TRACK, color = MAIN })
  cy = cy + 44
  ui.text(cx, cy + 2, 'EFFECTS', font({ color = DIM, scale = 0.75, pivot = { 0, 0 } }))
  _, h = ui.slider('effects', cx + 80, cy, cw - 80, EFFECTS, { min = 0, max = 1, color = MAIN })
  cy = cy + math.max(h, 14) + 8
  if LAST and CLOCK - LAST.born < 2.5 then
    ui.text(cx, cy, LAST.text, font({
      color = LAST.colour, pivot = { 0, 0 }, key = 'ev' .. LAST.id, ease = 0.2, from = { x = cx - 20, alpha = 0 },
    }))
  end
end
