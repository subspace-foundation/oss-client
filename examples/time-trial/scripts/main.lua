-- foundation.time-trial: a race against the clock and against your own best
-- lap, drawn in the world.
--
-- Pack API 2: the gates are ring images on the world layer, each keyed, and
-- the client pulses the next one. The pack has no on_tick: a step 20 times
-- a second (a timer) reads the ship and checks the gates, and the draw hooks
-- run only after a step or an event. A step checks the whole way the ship
-- flew since the last one, so no gate is missed, and dates a crossing by
-- where along that way the ship passed closest to the gate's centre.
--
-- Gates are rings in the arena. Fly through gate 1 to start, then every gate
-- in order and back through gate 1: that is a lap, and the next one starts at
-- once. A course with a finish gate of its own ends there instead, and the
-- next lap starts at gate 1 again. An arena may have several courses: the one
-- whose START you fly through is the one you race. The panel at the top shows
-- the lap time and, at each gate, how far ahead (green) or behind (red) of
-- your best lap you are. Your best lap flies beside you as a ghost. Dying, changing ship or leaving the arena ends the
-- lap. Best times and the ghost are kept on your machine, per zone.
--
-- The courses come from, first to last: the player's own (the editor's), the
-- arena's own course that its owner placed on the map (the feature's pack
-- choices: feature.start, feature.gates and feature.finish) with the zone's
-- (its pack settings, which staff set up in game), and courses.lua by
-- arena name.
--
-- The editor key (F8, or F9 or F10 when the player has bound a game key to
-- it, since the client keeps those from packs) opens the course editor,
-- which takes the keyboard's letters while it is open: A puts a gate where
-- your ship is, D (or Backspace) takes the last one off, S then S again
-- saves the course for you alone (and prints it, ready for courses.lua),
-- and Esc or the editor key closes it unsaved. Saving resets your best lap
-- on that course, and the panel says so before the second S. A course needs
-- at least two gates: saving fewer drops your own, and the arena's, the
-- zone's or courses.lua's course is raced again. Flying and firing work as
-- usual. The client hands the letters back after four seconds without one,
-- as while you fly to the next gate's place: the editor stays open, and its
-- key takes them again (press it twice to close it then). Any other letter
-- or digit, or Space, hands what you typed since the letters were taken to
-- the chat line, as a message you started. With no key free the pack says
-- so once.
--
-- Zone staff also get Setup (F8, F9 or F10, the first the editor key did not
-- take), bound only once the zone allows them, so everyone else keeps those
-- keys: the same letters lay a course for everyone in the arena, saved in the
-- zone's settings for this pack. Setup edits the zone course you are at (the
-- one whose START is nearest), even while you race a course of your own, or
-- lays a new one; saving one of fewer than two gates removes it. A client or
-- a zone without pack settings just has no zone courses.
local COURSES = require('courses')

-- Pack settings (client API 0.9.0), or nil in a client without them. The
-- editor stubs do not list them yet.
---@diagnostic disable: undefined-field
local zone_settings, can_configure, configure = oss.settings, oss.can_configure, oss.configure
---@diagnostic enable: undefined-field

local GATE_IMG = 'assets/img/gate.png'
local ARROW_IMG = 'assets/img/ghost.png'
-- gate.png's ring is 60 of its 64-pixel half size: the box that puts the
-- ring at a gate's radius is this much bigger.
local RING_BOX = 64 / 60
local NEAR = 1600          -- world pixels from the ship: gates farther are not drawn
local FAR = 600            -- the next gate farther than this gets an arrow by the ship
local STEP = 0.05          -- seconds between steps (20 a second)
local SAMPLE = 0.125       -- seconds between ghost samples (8 a second)
local MAX_LAP = 300        -- a lap longer than this is not recorded
local ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/'

local KEYS = {}            -- 'edit' and 'setup' -> the key bound for each
-- Keys that do not type: a letter would catch chat messages that start
-- with it. Setup takes the first the editor key did not.
local F_KEYS = { 'F8', 'F9', 'F10' }
local captured = false     -- the editor holds the keyboard's letters
local typed = ''           -- the letters it took since then, for the chat line
local MAX_TYPED = 64       -- more is not a message being written
local confirm = false      -- S was pressed once: the next S saves
local arena                -- the arena's name, or nil
-- The arena's courses, each { name, gates = { {x, y, r}, ... }, finish =
-- {x, y, r} or nil, id = string or nil, credit = string or nil, own = bool,
-- fits = nil/true/false, and from saved data best (seconds or nil),
-- best_splits and ghost (the best lap's samples, 5 characters each, or nil) }.
local courses = {}
local course               -- the course raced, or (between laps) the nearest
local fits                 -- nil until checked against the map, then whether any course fits
local race_list            -- raceable()'s list, until the courses or their fit change

-- The lap in progress.
local running = false
local nextg = 1            -- the gate to fly through next
local lap = 0              -- seconds into the lap
local splits = {}          -- splits[i]: lap time at gate i (i >= 2)
local samples = {}         -- the ghost being recorded, one encoded sample each
local next_sample = 0      -- the lap time of the next ghost sample
local last_x, last_y       -- where the ship was at the last step
local last_ship
-- The player's ship at the last step, for the draw hooks (which then read
-- nothing the client changes between calls): pid, x and y, or nil.
local ship_pid, ship_x, ship_y

-- Messages on the panel.
local delta, delta_left = nil, 0
local banner, banner_color, banner_left = nil, 'white', 0

-- The editor, and Setup (the editor for the zone's courses).
local editing = false
local setup = false
local setup_key            -- the zone settings key Setup saves to
local setup_name           -- the name Setup saves the course under
local draft = {}
local reload_due = false   -- the zone's courses changed during a lap

---------------------------------------------------------------- saved data

-- A course from an arena's list is saved under its id; a lone course (and the
-- player's own) under the arena alone, as before courses could be listed.
local function key(what, c)
  return what .. ':' .. (arena or '') .. ((c and c.id) and ('/' .. c.id) or '')
end

-- A number 0..4095 as two characters.
local function enc2(n)
  n = math.max(0, math.min(4095, math.floor(n + 0.5)))
  local hi, lo = math.floor(n / 64), n % 64
  return ALPHABET:sub(hi + 1, hi + 1) .. ALPHABET:sub(lo + 1, lo + 1)
end

local INDEX = {}
for i = 1, #ALPHABET do
  INDEX[ALPHABET:sub(i, i)] = i - 1
end

local function dec(s, i)
  return INDEX[s:sub(i, i)] or 0
end

-- The ghost is 5 characters a sample: x and y in 4-pixel steps, and the
-- rotation. Each sample is encoded as it is taken, and only the two samples a
-- frame needs are decoded, so no call does work in proportion to the lap.
local function encode_sample(x, y, rot)
  return enc2(x / 4) .. enc2(y / 4) .. ALPHABET:sub(rot + 1, rot + 1)
end

local function decode_sample(s, n)
  local i = (n - 1) * 5 + 1
  return (dec(s, i) * 64 + dec(s, i + 1)) * 4, (dec(s, i + 2) * 64 + dec(s, i + 3)) * 4,
    dec(s, i + 4) % 40
end

-- s split at every `sep`, with plain finds (patterns are capped in length).
local function split(s, sep)
  local out, i = {}, 1
  while s and i <= #s + 1 do
    local j = s:find(sep, i, true)
    if not j then
      out[#out + 1] = s:sub(i)
      break
    end
    out[#out + 1] = s:sub(i, j - 1)
    i = j + 1
  end
  return out
end

local function encode_splits(list, n)
  local out = {}
  for i = 2, n do
    out[#out + 1] = string.format('%.2f', list[i] or 0)
  end
  return table.concat(out, ',')
end

local function decode_splits(s)
  local list = {}
  if not s or s == '' then return list end
  for i, v in ipairs(split(s, ',')) do
    list[i + 1] = tonumber(v)
  end
  return list
end

local function encode_course(gates)
  local out = {}
  for _, g in ipairs(gates) do
    out[#out + 1] = string.format('%d,%d,%d', g[1], g[2], g[3])
  end
  return table.concat(out, ';')
end

local function decode_course(s)
  local gates = {}
  if not s or s == '' then return gates end
  for _, g in ipairs(split(s, ';')) do
    local v = split(g, ',')
    local x, y, r = tonumber(v[1]), tonumber(v[2]), tonumber(v[3])
    if x and y and r then gates[#gates + 1] = { x, y, r } end
  end
  return gates
end

-- A short checksum of s, six hex digits: a zone course's best lap is kept
-- under it, so moving its gates starts a new best.
local function checksum(s)
  local h = 5381
  for i = 1, #s do
    h = (h * 33 + s:byte(i)) % 16777216
  end
  return string.format('%06x', h)
end

-- A zone course as it is kept in the zone's settings (key "course.N"):
-- "v1|name|x,y,r;x,y,r;...|x,y,r", the last part the finish gate or empty.
-- The version comes first so a later one can change the rest; a value this
-- version does not read is skipped.
local function encode_zone(name, gates)
  return 'v1|' .. name .. '|' .. encode_course(gates) .. '|'
end

local function decode_zone(v)
  local parts = split(v, '|')
  if parts[1] ~= 'v1' or #parts < 3 then return nil end
  return decode_course(parts[3]), parts[2] ~= '' and parts[2] or nil, decode_course(parts[4])[1]
end

-- The number in a zone course key, or nil.
local function zone_number(k)
  if k:sub(1, 7) ~= 'course.' then return nil end
  return tonumber(k:sub(8))
end

-- A course from courses.lua (or the editor) as this pack keeps it.
local function make_course(c, id)
  local n = #c.gates + (c.finish and 1 or 0)
  if n < 2 then return nil end
  return {
    name = c.name or arena, gates = c.gates, finish = c.finish,
    id = id, credit = c.credit, own = c.own,
  }
end

-- The zone's courses for this arena, from its settings, by number.
local function zone_courses()
  local settings = zone_settings and zone_settings()
  local out = {}
  if not settings then return out end
  local keys = {}
  for k in pairs(settings) do
    if zone_number(k) then keys[#keys + 1] = k end
  end
  table.sort(keys, function(a, b) return zone_number(a) < zone_number(b) end)
  for _, k in ipairs(keys) do
    local gates, name, finish = decode_zone(settings[k])
    if gates then
      local c = make_course({ name = name or ('Course ' .. zone_number(k)), gates = gates, finish = finish },
        '@' .. k .. '#' .. checksum(settings[k]))
      if c then
        c.zone_key = k
        out[#out + 1] = c
      end
    end
  end
  return out
end

-- The arena's own course, placed on its map by the arena's owner (or the
-- zone's staff) through the feature's pack choices, which the zone writes to
-- this pack's settings as tiles "tx,ty" separated by ";" (pack-settings
-- 0.3.0): feature.start, the start line (its two end tiles); feature.gates,
-- the checkpoints in order, if any; feature.finish, the finish line, if the
-- lap does not end back through the start. A value not in that form is
-- skipped, never an error.
local CHECKPOINT_R = 80    -- a checkpoint tile's gate radius, in world pixels

-- A tile number 0..1023 written as the store writes it (no leading zeros).
local function tile_number(s)
  if s ~= '0' and not s:match('^[1-9]%d?%d?%d?$') then return nil end
  local n = tonumber(s)
  return n <= 1023 and n or nil
end

-- "tx,ty;tx,ty;..." as a list of { tx, ty }, or nil when not in that form.
local function tiles(v)
  if type(v) ~= 'string' or v == '' then return nil end
  local out = {}
  for part in (v .. ';'):gmatch('([^;]*);') do
    local a, b = part:match('^(%d+),(%d+)$')
    local x, y = a and tile_number(a), b and tile_number(b)
    if not x or not y then return nil end
    out[#out + 1] = { x, y }
  end
  return out
end

-- A tile's centre in world pixels.
local function centre(t) return 16 * t[1] + 8, 16 * t[2] + 8 end

-- A line of two tiles as a gate: centred between them, wide enough to span
-- both tiles.
local function line_gate(v)
  local t = tiles(v)
  if not t or #t ~= 2 then return nil end
  local ax, ay = centre(t[1])
  local bx, by = centre(t[2])
  local half = math.sqrt((bx - ax) ^ 2 + (by - ay) ^ 2) / 2
  return { math.floor((ax + bx) / 2 + 0.5), math.floor((ay + by) / 2 + 0.5), math.max(48, math.floor(half + 8 + 0.5)) }
end

local function arena_course()
  local settings = zone_settings and zone_settings()
  if not settings then return nil end
  local start = line_gate(settings['feature.start'])
  if not start then return nil end
  local gates = { start }
  for _, t in ipairs(tiles(settings['feature.gates']) or {}) do
    local x, y = centre(t)
    gates[#gates + 1] = { x, y, CHECKPOINT_R }
  end
  local finish = line_gate(settings['feature.finish'])
  local placed = table.concat({ settings['feature.start'], settings['feature.gates'] or '', settings['feature.finish'] or '' }, '|')
  return make_course({ name = "Arena course", gates = gates, finish = finish }, '@feature#' .. checksum(placed))
end

-- The courses for this arena: the player's own if they saved one, else the
-- arena's own (placed on its map) and the zone's from its settings, else
-- those in courses.lua. An arena's entry there
-- is one course ({ name, gates, ... }) or a list of them.
local function load_course()
  courses, course, fits, race_list = {}, nil, nil, nil
  reload_due = false
  if not arena then return end
  local own = decode_course(oss.load(key('course')))
  local zone = zone_courses()
  local placed = arena_course()
  if placed then table.insert(zone, 1, placed) end
  if #own >= 2 then
    courses[1] = make_course({ name = 'Your course', gates = own, own = true })
  elseif #zone > 0 then
    courses = zone
  else
    local entry = COURSES[arena] or COURSES[arena:lower()]
    if entry and entry.gates then
      courses[1] = make_course(entry)
    elseif entry then
      for i, c in ipairs(entry) do
        if type(c) == 'table' and c.gates then
          courses[#courses + 1] = make_course(c, c.name or tostring(i))
        end
      end
    end
  end
  for _, c in ipairs(courses) do
    c.best = oss.load(key('best', c))
    c.best_splits = decode_splits(oss.load(key('splits', c)))
    c.ghost = oss.load(key('ghost', c))
  end
  course = courses[1]
end

local function forget_best()
  oss.save(key('best'), nil)
  oss.save(key('splits'), nil)
  oss.save(key('ghost'), nil)
end

-- The courses that can be raced: on the map, as far as is known yet. The
-- list is kept until the courses or their fit change.
local function raceable()
  if not race_list then
    race_list = {}
    for _, c in ipairs(courses) do
      if c.fits ~= false then race_list[#race_list + 1] = c end
    end
  end
  return race_list
end

-- Gate i of a course; one past its last gate is its finish, if it has one.
local function gate(c, i)
  return c.gates[i] or (i == #c.gates + 1 and c.finish) or nil
end

-- The gate that ends a lap: the course's finish, or gate 1 again.
local function finish_index(c)
  return c.finish and #c.gates + 1 or 1
end

---------------------------------------------------------------- the lap

local function show(text, color, secs)
  banner, banner_color, banner_left = text, color or 'white', secs or 3
end

local function clock_text(s)
  if not s then return '-:--.--' end
  local m = math.floor(s / 60)
  return string.format('%d:%05.2f', m, s - m * 60)
end

local function signed(d)
  return (d < 0 and '-' or '+') .. string.format('%.2f', math.abs(d))
end

local function stop()
  running, nextg, lap = false, 1, 0
  splits, samples, next_sample = {}, {}, 0
  delta_left = 0
end

-- A lap that started `ago` seconds before this step.
local function start_lap(ago)
  running, nextg, lap = true, 2, ago
  splits, samples, next_sample = {}, {}, 0
end

-- The lap ends at lap time `t`, `lap - t` seconds before this step.
local function finish_lap(t)
  local n = #course.gates
  splits[n + 1] = t
  local best = course.best
  if not best or t < best then
    course.best = t
    course.best_splits = {}
    for i = 2, n + 1 do course.best_splits[i] = splits[i] end
    course.ghost = table.concat(samples)
    oss.save(key('best', course), t)
    oss.save(key('splits', course), encode_splits(course.best_splits, n + 1))
    if t <= MAX_LAP and not oss.save(key('ghost', course), course.ghost) then
      print('Time Trial: no room left to keep the ghost of this lap')
    end
    if best then
      show('New best  ' .. clock_text(t) .. '  ' .. signed(t - best), 'green', 4)
    else
      show('First lap  ' .. clock_text(t), 'green', 4)
    end
    oss.sound('sounds/best.wav')
  else
    show('Lap  ' .. clock_text(t) .. '  ' .. signed(t - best), 'red', 3)
    oss.sound('sounds/lap.wav')
  end
  if course.finish then
    stop() -- back to START for the next one
  else
    start_lap(lap - t)
  end
end

-- Whether the ship, flying from (ax, ay) to (bx, by) since the last step,
-- passed a gate at (cx, cy) of radius r: if it did, how far along (0 to 1)
-- it was closest to the centre, else nil. A ship within r that is still
-- closing on the centre at the end of the step has not passed it yet (the
-- next step dates it), unless it is right on the centre.
local function crossing(ax, ay, bx, by, cx, cy, r)
  local dx, dy = bx - ax, by - ay
  local len2 = dx * dx + dy * dy
  local t = 0
  if len2 > 0 then
    t = math.max(0, math.min(1, ((cx - ax) * dx + (cy - ay) * dy) / len2))
  end
  local px, py = ax + dx * t - cx, ay + dy * t - cy
  local d2 = px * px + py * py
  if d2 > r * r or (t >= 1 and d2 > 0) then return nil end
  return t
end

-- Between laps: the raceable course whose START is nearest (x, y).
local function nearest(x, y)
  local pick, d2 = nil, nil
  for _, c in ipairs(raceable()) do
    local g = c.gates[1]
    local d = (g[1] - x) ^ 2 + (g[2] - y) ^ 2
    if not d2 or d < d2 then pick, d2 = c, d end
  end
  return pick
end

-- Passes the gate due (between laps, any course's START) if the ship went
-- through it flying from (ax, ay) to (bx, by), which starts `from` of the
-- way through this step, and has not passed it already in this step (the
-- gates in `seen`): returns how far along that flight (0 to 1) it passed
-- closest to the centre, or nil.
local function pass_gate(ax, ay, bx, by, from, seen)
  if not running then
    -- Any course's START starts its lap.
    for _, c in ipairs(raceable()) do
      local g = c.gates[1]
      local k = not seen[g] and crossing(ax, ay, bx, by, g[1], g[2], g[3])
      if k then
        seen[g] = true
        course = c
        start_lap((1 - (from + (1 - from) * k)) * STEP)
        show('Go!', 'green', 1)
        oss.sound('sounds/start.wav')
        return k
      end
    end
    return nil
  end
  local g = gate(course, nextg)
  if not g or seen[g] then return nil end
  local k = crossing(ax, ay, bx, by, g[1], g[2], g[3])
  if not k then return nil end
  seen[g] = true
  -- The lap time when the ship passed closest to the gate's centre.
  local at = lap - (1 - (from + (1 - from) * k)) * STEP
  if nextg == finish_index(course) then
    finish_lap(at)
  else
    splits[nextg] = at
    if course.best_splits[nextg] then
      delta, delta_left = at - course.best_splits[nextg], 3
    end
    oss.sound('sounds/gate.wav')
    if course.finish then
      nextg = nextg + 1
    else
      nextg = nextg % #course.gates + 1
    end
  end
  return k
end

-- Every gate the ship passed since the last step counts, in order: after
-- each, the rest of the step's flight (from where it passed) is checked for
-- the next, so gates close enough together can all be passed in one step.
-- Each gate counts once a step: a lap's START is not its finish in the same
-- step, so rings that overlap where the ship is cannot run a lap of no time.
local function through_gate(x, y)
  local ax, ay, from, seen = last_x, last_y, 0, {}
  while true do
    local k = pass_gate(ax, ay, x, y, from, seen)
    if not k then break end
    ax, ay = ax + (x - ax) * k, ay + (y - ay) * k
    from = from + (1 - from) * k
  end
  if not running then course = nearest(x, y) or course end
end

local function check_fit()
  if fits ~= nil or #courses == 0 then return end
  for _, c in ipairs(courses) do
    if c.fits == nil then
      local all = {}
      for i = 1, #c.gates + (c.finish and 1 or 0) do all[i] = gate(c, i) end
      for _, g in ipairs(all) do
        local wall = oss.is_wall(g[1], g[2])
        -- No map yet (the game is loading it, or changing arena): try
        -- again next tick.
        if wall == nil then return end
        if wall then
          c.fits = false
          print('Time Trial: gate at ' .. g[1] .. ',' .. g[2] .. ' of '
            .. c.name .. ' is inside a wall; this course is for another map')
          break
        end
      end
      if c.fits == nil then c.fits = true end
    end
  end
  race_list = nil
  fits = #raceable() > 0
  if course and course.fits == false then course = raceable()[1] or course end
end

---------------------------------------------------------------- hooks

local step -- below

function on_load()
  timer.every(STEP * 1000, function() step() end)
  for _, k in ipairs(F_KEYS) do
    if oss.bind_key(k) then KEYS.edit = k break end
  end
  if not KEYS.edit then
    print('Time Trial: no key is free for the course editor (F8, F9 and F10 are all the game\'s)')
  end
end

-- Binds the Setup key once the zone lets this player set up its courses.
-- There is no unbinding: a player who loses the right keeps the key, which
-- then only says so.
local function bind_setup()
  if KEYS.setup or not can_configure or not can_configure() then return end
  for _, k in ipairs(F_KEYS) do
    if k ~= KEYS.edit and oss.bind_key(k) then
      KEYS.setup = k
      return
    end
  end
end

-- Whether the zone lets this player set up its courses.
local function may_setup()
  return KEYS.setup ~= nil and can_configure ~= nil and can_configure()
end

-- The zone course Setup edits: the raced one if it is the zone's, else the
-- zone course whose START is nearest the player (there may be a course of
-- their own raced instead), or nil for a new one.
local function setup_target()
  if course and course.zone_key then return course end
  local me = oss.me()
  local pick, d2 = nil, nil
  for _, c in ipairs(zone_courses()) do
    local g = c.gates[1]
    local d = (me and me.x) and ((g[1] - me.x) ^ 2 + (g[2] - me.y) ^ 2) or 0
    if not d2 or d < d2 then pick, d2 = c, d end
  end
  return pick
end

-- The first zone course key with no course.
local function free_zone_key()
  local settings = zone_settings() or {}
  local n = 1
  while settings['course.' .. n] do n = n + 1 end
  return 'course.' .. n
end

-- Says in the log which zone courses this arena has, if any.
local function report_zone_courses()
  local n = #zone_courses()
  if n > 0 then
    print('Time Trial: the zone has ' .. n .. ' course(s) here: ' .. (course and course.name or '?')
      .. ', ' .. (course and #course.gates or 0) .. ' gates')
  end
end

-- Closes the editor or Setup, unsaved, and hands the letters back.
local function close_editor()
  editing, setup, draft, confirm = false, false, {}, false
  if captured then oss.release_keys() end
  captured = false
end

-- Entering an arena with no course says so once, with the key that lays
-- one: the pack draws nothing else there. The banner shown is kept, so that
-- settings arriving just after can take it down (a course came) or add
-- Setup's key to it (the zone lets this player set courses up).
local no_course_text = nil

local function no_course_line()
  local text = KEYS.edit and ('No course here: ' .. KEYS.edit .. ' lays one')
    or 'No course here, and no key is free for the editor'
  if may_setup() then text = text .. ', ' .. KEYS.setup .. ' sets one for the zone' end
  return text
end

-- Whether the no-course banner is still on screen.
local function no_course_showing()
  return no_course_text ~= nil and banner == no_course_text and banner_left > 0
end

local function say_no_course()
  -- One still showing from the arena before goes first.
  if no_course_showing() then banner_left = 0 end
  no_course_text = nil
  if course then return end
  local text = no_course_line()
  show(text, 'yellow', 5)
  no_course_text = text
end

function on_arena_enter(name)
  arena = name
  stop()
  close_editor()
  last_x = nil
  bind_setup()
  load_course()
  -- The zone's settings may come before this hook or just after it (a
  -- connection's first arena, with the pack already on disk): on_settings
  -- then loads the course and takes the banner down.
  report_zone_courses()
  say_no_course()
end

function on_arena_leave()
  arena, course, courses, race_list = nil, nil, {}, nil
  close_editor()
  stop()
end

-- The zone's settings arrived or changed: its courses may have, and so may
-- whether this player may set them up.
function on_settings()
  bind_setup()
  if setup and not may_setup() then
    close_editor()
    show('Setup closed: the zone no longer allows it', 'red', 3)
  end
  if running then
    reload_due = true -- after this lap
  else
    load_course()
  end
  -- Settings that came after the arena entry: with a course now, the banner
  -- saying there is none goes; with none still, it says what the player may
  -- do now, for the time it had left. One that has gone is not shown again.
  if no_course_showing() then
    if course then
      banner_left = 0
    else
      banner = no_course_line()
      no_course_text = banner
    end
  end
  report_zone_courses()
end

function on_configured(ok, reason)
  if ok then
    show('Saved for the zone', 'green', 3)
    print('Time Trial: zone course saved')
  else
    show('Not saved: ' .. tostring(reason), 'red', 4)
    print('Time Trial: zone course not saved (' .. tostring(reason) .. ')')
  end
end

-- A step: the ship's place and the gates, 20 times a second.
function step()
  local dt = STEP
  -- A client that started the pack inside an arena without calling
  -- on_arena_enter (older clients did that) still gets its course.
  if not arena and oss.arena_name() then
    on_arena_enter(oss.arena_name())
  end
  banner_left = math.max(0, banner_left - dt)
  delta_left = math.max(0, delta_left - dt)
  if reload_due and not running then load_course() end
  check_fit()
  local me = oss.me()
  if not me or me.ship == 8 or not me.x or me.alive == false or me.ship ~= last_ship then
    if running then
      show('Lap over', 'red', 2)
    end
    stop()
    last_ship = me and me.ship
    last_x = nil
    ship_pid, ship_x, ship_y = nil, nil, nil
    return
  end
  ship_pid, ship_x, ship_y = me.pid, me.x, me.y
  if running then
    lap = lap + dt
    -- The ghost's samples are on a grid of SAMPLE seconds: each is placed
    -- between the last step's place and this one's.
    while next_sample <= lap and next_sample <= MAX_LAP do
      local f = 1
      if last_x then f = math.max(0, math.min(1, 1 - (lap - next_sample) / dt)) end
      local x = last_x and (last_x + (me.x - last_x) * f) or me.x
      local y = last_y and (last_y + (me.y - last_y) * f) or me.y
      samples[#samples + 1] = encode_sample(x, y, me.rotation or 0)
      next_sample = next_sample + SAMPLE
    end
  end
  if course and fits ~= false and not editing and not setup and last_x then
    through_gate(me.x, me.y)
  end
  last_x, last_y = me.x, me.y
end

-- Takes the keyboard's letters for the editor. The client refuses while the
-- player is writing a message (or another pack or a text field has them).
local function take_letters(k)
  captured, typed, confirm = oss.capture_keys(), '', false
  if not captured then show('Finish your message first, then ' .. k, 'yellow', 3) end
end

-- The player is writing a message, not editing: what the editor took goes
-- to the chat line (the client ends the capture), and the editor stays open.
local function hand_back(more)
  oss.chat_input(typed .. (more or ''))
  captured, typed, confirm = false, '', false
end

-- A key that types: a letter or a digit.
local function types(key)
  return #key == 1 and key:match('%w') ~= nil
end

function on_ui_event(ev)
  -- The client took the letters back: the editor stays open, and its key
  -- takes them again. Esc closed it before this arrives. On Space and the
  -- like the player is writing a message: it gets what was typed.
  if ev.kind == 'release' then
    if ev.reason == 'typing' and typed ~= '' then
      oss.chat_input(typed)
    end
    captured, typed, confirm = false, '', false
    return
  end
  if ev.kind ~= 'key' or not ev.down then return end
  local open = editing or setup
  if ev.key == 'Esc' and open then
    close_editor()
    return
  end
  if ev.key == KEYS.setup then
    if setup and not captured then
      take_letters(KEYS.setup)
      return
    end
    stop()
    if setup then
      close_editor()
      return
    end
    if not may_setup() then
      show('Only zone staff can set up courses here', 'red', 3)
      return
    end
    draft, confirm = {}, false
    editing, setup = false, true
    if not captured then take_letters(KEYS.setup) end
    local target = setup_target()
    if target then
      setup_key, setup_name = target.zone_key, target.name
      for i, g in ipairs(target.gates) do draft[i] = { g[1], g[2], g[3] } end
    else
      setup_key = free_zone_key()
      setup_name = 'Course ' .. zone_number(setup_key)
    end
    return
  end
  if ev.key == KEYS.edit then
    -- Open without the letters (the client took them back): take them
    -- again. Open with them: close, unsaved. Setup open: the editor instead.
    if editing and not captured then
      take_letters(KEYS.edit)
      return
    end
    if editing then
      close_editor()
      return
    end
    stop()
    editing, setup, draft, confirm = true, false, {}, false
    if course then
      for i, g in ipairs(course.gates) do draft[i] = { g[1], g[2], g[3] } end
    end
    if not captured then take_letters(KEYS.edit) end
    return
  end
  if not open or not captured then return end
  local me = oss.me()
  local command = ev.key == 'A' or ev.key == 'D' or ev.key == 'S' or ev.key == 'Backspace'
  if not command then
    if types(ev.key) then hand_back(ev.key:lower()) end
    return
  end
  if ev.key == 'Backspace' then
    typed = typed:sub(1, -2)
  elseif #typed < MAX_TYPED then
    typed = typed .. ev.key:lower()
  end
  if ev.key ~= 'S' then confirm = false end
  if ev.key == 'A' and me and me.x then
    draft[#draft + 1] = { math.floor(me.x), math.floor(me.y), #draft == 0 and 128 or 112 }
  elseif ev.key == 'D' or ev.key == 'Backspace' then
    draft[#draft] = nil
  elseif ev.key == 'S' and not confirm then
    confirm = true
    if setup then
      show(#draft < 2 and 'S again removes it from the zone' or 'S again saves it for the zone', 'yellow', 3)
    else
      show(#draft < 2 and 'S again drops your course' or 'S again saves: your best lap resets', 'yellow', 3)
    end
  elseif ev.key == 'S' and setup then
    setup, confirm = false, false
    if captured then oss.release_keys() end
    captured = false
    local held = (zone_settings() or {})[setup_key]
    if #draft < 2 and not held then
      show('Nothing to save', 'white', 2)
      return
    end
    local value = #draft >= 2 and encode_zone(setup_name, draft) or false
    local ok, why = configure({ [setup_key] = value })
    if ok then
      show(value and 'Saving for the zone...' or 'Removing from the zone...', 'yellow', 10)
    else
      show('Not saved: ' .. tostring(why), 'red', 4)
      print('Time Trial: zone course not saved (' .. tostring(why) .. ')')
    end
  elseif ev.key == 'S' then
    if #draft >= 2 then
      oss.save(key('course'), encode_course(draft))
      local lines = {}
      for _, g in ipairs(draft) do
        lines[#lines + 1] = string.format('{ %d, %d, %d }', g[1], g[2], g[3])
      end
      print('Time Trial: for courses.lua: ' .. (arena or 'arena') .. " = { name = '" .. (arena or '')
        .. "', gates = { " .. table.concat(lines, ', ') .. ' } },')
      show('Course saved: ' .. #draft .. ' gates', 'green', 3)
    else
      oss.save(key('course'), nil)
      show('Your own course dropped', 'green', 3)
    end
    forget_best()
    close_editor()
    load_course()
  end
end

---------------------------------------------------------------- drawing

-- Gate colours: hex, for the ring images' tint. Labels use colour names.
local TINT = { white = '#e8eef5', yellow = '#ffd84a', green = '#5be37a' }
local GHOST_TINT = '#6aa8ff'

-- The next gate swings in size and brightness; the client runs it.
local PULSE = { rate = 1, scale = 1.08, alpha = 0.55 }

-- Whether world point (x, y), with radius r, is near enough the ship to
-- draw. With no ship (spectating), everything is.
local function near(x, y, r)
  if not ship_x then return true end
  local d = NEAR + r
  return math.abs(x - ship_x) <= d and math.abs(y - ship_y) <= d
end

-- One gate's ring on the world layer, keyed so its pulse runs on.
local function ring(g, k, x, y, r, color, pulse)
  local h = r * RING_BOX
  g.image(GATE_IMG, x - h, y - h, 2 * h, 2 * h, {
    tint = TINT[color], key = k, pulse = pulse and PULSE or nil,
  })
end

-- A course's gates to draw, its finish (if it has one) last.
local function all_gates(c)
  if not c.finish then return c.gates end
  if not c.all then
    c.all = {}
    for i, g in ipairs(c.gates) do c.all[i] = g end
    c.all[#c.all + 1] = c.finish
  end
  return c.all
end

local function draw_gates(g, gates, next_i, label_all, has_finish)
  local n = #gates
  local after = next_i and (next_i % n + 1)
  if has_finish and next_i == n then after = nil end
  for i, gt in ipairs(gates) do
    local x, y, r = gt[1], gt[2], gt[3]
    if near(x, y, r) then
      local color = 'white'
      if i == next_i then
        color = 'yellow'
      elseif running and next_i and (i < next_i and i > 1) then
        color = 'green'
      end
      ring(g, 'gate' .. i, x, y, r, color, i == next_i)
      if label_all or i == next_i or i == 1 then
        local text = tostring(i - 1)
        if i == 1 then
          text = (running and not has_finish) and 'FINISH' or 'START'
        elseif has_finish and i == n then
          text = 'FINISH'
        end
        g.text(x, y - 6, text, { color = color, align = 'center' })
      end
    end
  end
  -- A faint guide from the next gate to the one after it, rim to rim.
  if next_i and after and after ~= next_i then
    local a, b = gates[next_i], gates[after]
    local dx, dy = b[1] - a[1], b[2] - a[2]
    local len = math.sqrt(dx * dx + dy * dy)
    if len > a[3] + b[3] then
      dx, dy = dx / len, dy / len
      g.line(a[1] + dx * a[3], a[2] + dy * a[3], b[1] - dx * b[3], b[2] - dy * b[3],
        { color = '#ffffff', alpha = 0.25, width = 2 })
    end
  end
end

-- Between laps in an arena with several courses: every START, named.
local function draw_starts(g)
  for i, c in ipairs(raceable()) do
    local gt = c.gates[1]
    local x, y, r = gt[1], gt[2], gt[3]
    if near(x, y, r) then
      local color = c == course and 'yellow' or 'white'
      ring(g, 'start' .. i, x, y, r, color, c == course)
      g.text(x, y - 12, 'START', { color = color, align = 'center' })
      g.text(x, y + 2, c.name, { color = color, align = 'center' })
    end
  end
end

-- Where the ghost was `t` seconds into its lap, between two samples.
local function ghost_at(t)
  local ghost = course and course.ghost
  if not ghost then return nil end
  local n = math.floor(#ghost / 5)
  local f = t / SAMPLE
  local i = math.floor(f)
  if i + 2 > n then return nil end
  local k = f - i
  local ax, ay, ra = decode_sample(ghost, i + 1)
  local bx, by, rb = decode_sample(ghost, i + 2)
  if rb - ra > 20 then rb = rb - 40 elseif ra - rb > 20 then rb = rb + 40 end
  return ax + (bx - ax) * k, ay + (by - ay) * k, (ra + (rb - ra) * k) % 40
end

-- The angle of (x, y) from the x axis, as atan2(y, x).
local function angle(x, y)
  if x > 0 then return math.atan(y / x) end
  if x < 0 then return math.atan(y / x) + (y >= 0 and math.pi or -math.pi) end
  if y > 0 then return math.pi / 2 end
  if y < 0 then return -math.pi / 2 end
  return 0
end

-- An arrow beside the ship toward the next gate, with how far it is, while
-- the gate is far: it follows the ship, so the client keeps it there.
local function gate_arrow(g, gt)
  local dx, dy = gt[1] - ship_x, gt[2] - ship_y
  local dist = math.sqrt(dx * dx + dy * dy)
  if dist <= FAR then return end
  dx, dy = dx / dist, dy / dist
  local ax, ay = dx * 90, dy * 90
  -- ghost.png points up; turn it clockwise toward (dx, dy).
  g.image(ARROW_IMG, ax - 12, ay - 12, 24, 24, {
    tint = TINT.yellow, rotate = angle(-dy, dx), follow = ship_pid, key = 'arrow',
  })
  g.text(dx * 122, dy * 122 - 6, string.format('%d', math.floor(dist / 16 + 0.5)), {
    color = 'yellow', align = 'center', follow = ship_pid, key = 'arrow_dist',
  })
end

-- The ghost's last drawn rotation, so it turns the short way.
local ghost_turn = 0

function on_draw_world(g)
  if not arena then return end
  if editing or setup then
    draw_gates(g, draft, nil, true, false)
  elseif course and fits ~= false then
    if running or #raceable() <= 1 then
      draw_gates(g, all_gates(course), nextg, false, course.finish ~= nil)
    else
      draw_starts(g)
    end
    local gt = gate(course, nextg)
    if gt and ship_pid then gate_arrow(g, gt) end
    if running then
      -- The ghost: an arrowhead pointing along its rotation (0 up, 9
      -- degrees a step), eased between steps by the client.
      local hx, hy, hr = ghost_at(lap)
      if hx and near(hx, hy, 0) then
        local turn = hr * 2 * math.pi / 40
        turn = turn + 2 * math.pi * math.floor((ghost_turn - turn) / (2 * math.pi) + 0.5)
        ghost_turn = turn
        g.image(ARROW_IMG, hx - 14, hy - 14, 28, 28, {
          tint = GHOST_TINT, alpha = 0.8, rotate = turn, key = 'ghost', ease = 0.08,
        })
      end
    end
  end
end

---------------------------------------------------------------- the HUD

local function panel(ui)
  local w = 200
  local x = math.floor((ui.width - w) / 2)
  local y = 44
  ui.panel(x, y, w, 64, { title = course and course.name or 'Time Trial' })
  local cx = x + w / 2
  if setup or editing then
    local title = setup and 'Zone setup: ' or 'Course editor: '
    ui.text(cx, y + 18, title .. #draft .. ' gates', { color = 'yellow', align = 'center' })
    ui.text(cx, y + 32, 'A add  D remove  S save', { align = 'center' })
    local k = setup and KEYS.setup or KEYS.edit
    if confirm then
      local what
      if #draft < 2 then
        what = setup and 'S again: remove it' or 'S again: drop yours'
      else
        what = setup and 'S again: save for all' or 'S again: save, best reset'
      end
      ui.text(cx, y + 46, what, { color = 'yellow', align = 'center' })
    elseif captured then
      ui.text(cx, y + 46, 'Esc or ' .. k .. ' cancels', { align = 'center' })
    else
      ui.text(cx, y + 46, k .. ' to go on editing', { color = 'yellow', align = 'center' })
    end
    return
  end
  -- With no course the panel isn't drawn: entering the arena said so.
  if not course then return end
  if fits == false then
    ui.text(cx, y + 24, 'This course is for', { color = 'red', align = 'center' })
    ui.text(cx, y + 40, 'another map', { color = 'red', align = 'center' })
    return
  end
  if running then
    ui.text(cx, y + 18, clock_text(lap), { color = 'yellow', align = 'center' })
    local label = nextg == finish_index(course) and 'finish'
      or ('gate ' .. (nextg - 1) .. '/' .. (#course.gates - 1))
    ui.text(x + 8, y + 34, label)
    if delta_left > 0 and delta then
      ui.text(x + w - 8, y + 34, signed(delta), { color = delta < 0 and 'green' or 'red', align = 'right' })
    end
  else
    local many = #raceable() > 1
    ui.text(cx, y + 18, many and 'Fly through a START' or 'Fly through START', { color = 'yellow', align = 'center' })
    if course.credit then
      ui.text(cx, y + 33, course.credit, { align = 'center' })
    end
  end
  ui.text(x + 8, y + 48, 'best ' .. clock_text(course.best))
end

function on_draw_hud(ui)
  if not arena then return end
  if course or editing or setup then panel(ui) end
  if banner_left > 0 and banner then
    local w = ui.text_width(banner) + 24
    local bx = math.floor((ui.width - w) / 2)
    ui.panel(bx, 116, w, 24)
    ui.text(ui.width / 2, 122, banner, { color = banner_color, align = 'center' })
  end
end
