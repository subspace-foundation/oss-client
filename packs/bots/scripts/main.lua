-- foundation.bots: a window to see and run the arena's bots (spec page
-- bots, 0.4.0).
--
-- B opens it (when the chat line is empty; F7 or F6 when the pack may not
-- have a letter), and B closes it. Esc closes it too while the window holds
-- the keys; once they have gone back to the chat line Esc is the client's
-- (its menu), so the foot line then names B, and its buttons still work. Everyone in the arena sees the
-- list of bots. Players the zone lets manage bots also get the keys on the
-- foot line, each one a button too:
--
--   list:     A add a bot, M match sizes, X remove them all, a bot's Set
--             (team and priority) and Remove buttons
--   new bot:  1-8 ship, R behaviour (idle, roam, chase, patrol, guard),
--             T team, P priority, S skill, H senses, N name, W route
--             (patrol), G region (guard), D deploy, Esc back
--   set:      T team, P priority, S skill, H senses, D apply, Esc back
--   match:    T team, S size (0 removes it), D apply, Esc back
--
-- A field's key starts typing it and the same key ends it. Packs get only
-- letters, digits, Backspace and Esc: a route is typed as numbers with N
-- between them (x N y N x N y ...), and a region's letters are lower case
-- unless the window's Caps button is on (map regions are matched exactly).
--
-- A bot's skill is how well it plays: the arena's own level (the zone's
-- choice), or easy, normal, hard or expert. S steps through them. The zone
-- may hold an arena to a highest level; the list shows each bot's as the
-- zone has it ("arena" for the arena's level, and for every bot of a zone
-- that does not send skills).
--
-- Its senses are how fast and how far it takes in the arena: the arena's
-- own (the zone's choice), human (a player's: a little late, a moment to
-- react, about a screen around it) or machine (the bot at its fastest). H
-- steps through them, without machine where the zone does not allow it.
-- The list shows each bot's as the zone has them, when the zone sends them.
--
-- The zone decides everything (spec page bots): who may, how many, which
-- names. The window only asks, and shows the zone's answers on its status
-- line. While it is open the window holds the letter keys for a moment;
-- after four idle seconds they go back to the chat line, and a click on any
-- key below takes them again.

local LIST_REQ, ADD_REQ, REMOVE_REQ, REMOVE_ALL_REQ, SET_REQ, MATCH_REQ = 0x01, 0x02, 0x03, 0x04, 0x05, 0x06
local LIST, RESULT = 0x10, 0x11
local LINE_H = 12
local COLUMNS = 61
local MAX_WAYPOINTS, MAX_TILE, MAX_REGION, MAX_MATCH = 16, 1023, 32, 16

local SHIPS = { 'Warbird', 'Javelin', 'Spider', 'Leviathan', 'Terrier', 'Weasel', 'Lancaster', 'Shark' }
local DOES = { 'idle', 'roam', 'chase', 'patrol', 'guard' }
local STATES = { 'joining', 'playing', 'leaving', 'waiting' }
-- Skills by their byte, from 0: 0 is the arena's own level.
local SKILLS = { [0] = 'arena', 'easy', 'normal', 'hard', 'expert' }
local TELL_SKILL = {
  [0] = "arena plays at this arena's own level.",
  'easy is slow to react and misses often.',
  'normal plays like an average pilot.',
  'hard reacts fast and aims well.',
  'expert is as good as the zone makes them.',
}
-- Senses by their byte, from 0: 0 is the arena's own.
local SENSES = { [0] = 'arena', 'human', 'machine' }
local TELL_SENSES = {
  [0] = "Senses: this arena's own.",
  'Senses: human, a little late and about a screen around it.',
  'Senses: machine, at its fastest and seeing all the zone sends.',
}
local MARKS = { joining = '>', playing = '+', leaving = '<', waiting = '-' }
local SAY_STATE = {
  joining = 'joining: on its way into the arena',
  leaving = 'stepping aside: a pilot needs its place',
  waiting = 'waiting: out of the arena until its team has room',
}
local TELL = {
  idle = 'idle sits still in its ship.',
  roam = 'roam flies about the arena and fires.',
  chase = 'chase flies at the nearest enemy.',
  patrol = 'patrol flies its route round and round.',
  guard = 'guard keeps to its region and fights there.',
}

local key          -- the key that opens the window
local open = false
local held = false -- whether we hold the letter keys now
local view = 'list' -- 'list', 'add', 'set', 'match' or 'confirm'
local editing      -- nil or the field being typed: 'team', 'prio', 'name', 'route', 'region', 'size'
local manage, max, bots, matches, loaded = false, 0, {}, {}, false
-- From a 0.4.0 LIST: the arena's default senses, whether it allows machine,
-- and whether the zone sent each bot's senses.
local machine_default, no_machine, senses_shown = false, false, false
local draft = { ship = 1, does = 2, team = '0', prio = 5, skill = 0, senses = 0, name = '', route = {}, region = '' }
local num = ''      -- the route number being typed
local caps = false  -- region letters in upper case
-- The set form; `was` is the senses it opened with, sent only if changed.
local setting = { name = '', team = '0', prio = 5, skill = 0, senses = 0, was = 0 }
local match = { team = '0', size = '' }            -- the match form
local status, status_color, status_until = nil, 'yellow', 0
local clock = 0
local asked -- the name we last asked to add, for the status line

-- The status line; also printed, for the client's log and headless runs.
local function say(text, color, seconds)
  status, status_color, status_until = text, color or 'yellow', clock + (seconds or 5)
  print('Bots: ' .. text)
end

local function u16(n)
  return string.char(n % 256, math.floor(n / 256) % 256)
end

local function name_field(s, i)
  local n = s:byte(i)
  if not n then return nil, i end
  local name = s:sub(i + 1, i + n)
  if #name ~= n then return nil, i end
  return name, i + 1 + n
end

-- A LIST that breaks the page's rules is dropped whole: the window keeps
-- the last good one.
local function read_list(p)
  if #p < 4 then return end
  local flags, m, count = p:byte(2), p:byte(3), p:byte(4)
  if m > 16 or count > 16 then return end
  local list, i = {}, 5
  for _ = 1, count do
    if #p < i + 6 then return end
    local state, ship, does = p:byte(i), p:byte(i + 1), p:byte(i + 2)
    local team = p:byte(i + 3) + p:byte(i + 4) * 256
    local prio = p:byte(i + 5)
    if not STATES[state] or ship < 1 or ship > 8 or not DOES[does] or team > 9999 or prio < 1 or prio > 9 then
      return
    end
    local name
    name, i = name_field(p, i + 6)
    -- A bot name is 1 to 20 bytes, each printable ASCII (0x20 to 0x7E).
    if not name or #name < 1 or #name > 20 or name:find('[^\32-\126]') then return end
    list[#list + 1] = { state = STATES[state], ship = ship, does = DOES[does], team = team, prio = prio, name = name,
      skill = 0, senses = 0 }
  end
  local n = p:byte(i)
  if not n or n > 8 then return end
  local sizes, last = {}, -1
  for k = 1, n do
    local at = i + 1 + (k - 1) * 3
    if #p < at + 2 then return end
    local team, size = p:byte(at) + p:byte(at + 1) * 256, p:byte(at + 2)
    if team > 9999 or team <= last or size < 1 or size > MAX_MATCH then return end
    sizes[#sizes + 1] = { team = team, size = size }
    last = team
  end
  -- 0.3.0: the skills, four bits a bot, after the match sizes. A zone that
  -- sends none (0.2.0) has every bot at the arena's level.
  i = i + 1 + n * 3
  local shown = false
  if count > 0 and #p >= i then
    if #p < i + math.floor((count - 1) / 2) then return end
    for k = 1, count do
      local byte = p:byte(i + math.floor((k - 1) / 2))
      local skill = k % 2 == 1 and byte % 16 or math.floor(byte / 16)
      if not SKILLS[skill] then return end
      list[k].skill = skill
    end
    -- 0.4.0: a bit a bot, 1 for machine senses, in a u16 after the skills.
    -- A zone that sends none shows no bot's senses.
    i = i + math.floor((count + 1) / 2)
    if #p >= i then
      if #p < i + 1 then return end
      local bits = p:byte(i) + p:byte(i + 1) * 256
      for k = 1, count do
        list[k].senses = math.floor(bits / 2 ^ (k - 1)) % 2 == 1 and 2 or 1
      end
      shown = true
    end
  end
  manage, max, bots, matches, loaded = flags % 2 == 1, m, list, sizes, true
  machine_default, no_machine, senses_shown = math.floor(flags / 2) % 2 == 1, math.floor(flags / 4) % 2 == 1, shown
  if no_machine then
    if draft.senses == 2 then draft.senses = 0 end
    if setting.senses == 2 then setting.senses = setting.was end
  end
  if not manage and view ~= 'list' then view, editing = 'list', nil end
end

local ANSWERS = {
  [1] = { 'red', 'Only staff can change the bots here.' },
  [3] = { 'red', 'This arena has all the bots it takes.' },
  [4] = { 'red', 'Not a bot name: letters, digits, space _ - .' },
  [5] = { 'red', 'That name is taken.' },
  [6] = { 'red', 'No bot of that name here.' },
  [7] = { 'red', 'The zone cannot start bots right now.' },
  [8] = { 'red', 'This map has no region of that name.' },
  [9] = { 'red', 'This arena has match sizes for 8 teams already.' },
  [10] = { 'red', 'That team is the spectators.' },
  [11] = { 'red', 'You have added as many bots as one player may.' },
}

local function read_result(p)
  if #p < 3 then return end
  local request, code = p:byte(2), p:byte(3)
  if code == 0 then
    if request == ADD_REQ then
      say(asked and asked ~= '' and ('Adding ' .. asked .. '...') or 'Adding a bot...', 'green')
    elseif request == REMOVE_REQ then
      say('Removed.', 'green')
    elseif request == REMOVE_ALL_REQ then
      say('All bots removed.', 'green')
    elseif request == SET_REQ then
      say('Changed.', 'green')
    elseif request == MATCH_REQ then
      say('Match size changed.', 'green')
    end
  elseif code == 2 then
    local s = #p >= 5 and (p:byte(4) + p:byte(5) * 256) or 0
    say('Too fast - wait ' .. s .. 's.', 'red', math.max(s, 3))
  else
    local a = ANSWERS[code] or { 'red', 'The zone said no (' .. code .. ').' }
    say(a[2], a[1])
  end
end

function on_ext(p)
  local t = p:byte(1)
  if t == LIST then
    read_list(p)
  elseif t == RESULT then
    read_result(p)
  end
end

function on_load()
  for _, k in ipairs({ 'B', 'F7', 'F6' }) do
    if oss.bind_menu_key(k) then
      key = k
      break
    end
  end
  print('Bots: ' .. (key and ('press ' .. key) or 'no free key to open the window'))
end

function on_arena_leave()
  open, held, view, editing = false, false, 'list', nil
  manage, max, bots, matches, loaded = false, 0, {}, {}, false
end

function on_tick(dt)
  clock = clock + dt
end

local function hold()
  if not held then held = oss.capture_keys() end
end

local function close()
  open, view, editing = false, 'list', nil
  if held then oss.release_keys() end
  held = false
end

local function open_window()
  open, view, editing = true, 'list', nil
  oss.send(string.char(LIST_REQ))
  hold()
end

-- The route's numbers, as typed: the one being typed counts once it has a
-- digit. Pairs make waypoints; an x without its y is left out.
local function waypoints()
  local n = {}
  for _, v in ipairs(draft.route) do n[#n + 1] = v end
  if num ~= '' then n[#n + 1] = tonumber(num) end
  local w = {}
  for k = 1, #n - 1, 2 do w[#w + 1] = { n[k], n[k + 1] } end
  return w, n
end

local function add()
  local does = DOES[draft.does]
  local tail = ''
  if does == 'patrol' then
    local w = waypoints()
    if #w == 0 then
      return say('A patrol needs a waypoint: W, then x N y.', 'red')
    end
    tail = string.char(#w)
    for _, p in ipairs(w) do tail = tail .. u16(p[1]) .. u16(p[2]) end
  elseif does == 'guard' then
    if draft.region == '' then
      return say('A guard needs a region: G, then its name.', 'red')
    end
    tail = string.char(#draft.region) .. draft.region
  end
  asked = draft.name
  -- Senses 0, the arena's own, is what a payload without the byte asks for.
  local senses = draft.senses ~= 0 and string.char(draft.senses) or ''
  oss.send(string.char(ADD_REQ, draft.ship, draft.does) .. u16(tonumber(draft.team) or 0)
    .. string.char(draft.prio, #draft.name) .. draft.name .. tail .. string.char(draft.skill) .. senses)
  view, editing = 'list', nil
end

local function set_bot()
  -- Senses go only when changed: without the byte the zone leaves them.
  local senses = setting.senses ~= setting.was and string.char(setting.senses) or ''
  oss.send(string.char(SET_REQ, #setting.name) .. setting.name .. u16(tonumber(setting.team) or 0)
    .. string.char(setting.prio, setting.skill) .. senses)
  view, editing = 'list', nil
end

local function set_match()
  local size = tonumber(match.size)
  if not size then
    return say('Type the size: S, then 1-16 (0 removes it).', 'red')
  end
  oss.send(string.char(MATCH_REQ) .. u16(tonumber(match.team) or 0) .. string.char(size))
  view, editing = 'list', nil
end

-- The form whose team field T types.
local function form()
  if view == 'set' then return setting elseif view == 'match' then return match end
  return draft
end

local function remove(name)
  oss.send(string.char(REMOVE_REQ, #name) .. name)
end

-- One action, from a key or a click on its button.
local function act(a)
  if a == 'close' then
    close()
  elseif a == 'back' then
    if editing then editing = nil else view = 'list' end
  elseif not manage then
    return
  elseif a == 'add' then
    view, editing = 'add', nil
  elseif a == 'match' then
    view, editing = 'match', nil
    match.size = ''
  elseif a:sub(1, 4) == 'set:' then
    for _, b in ipairs(bots) do
      if b.name == a:sub(5) then
        setting = { name = b.name, team = tostring(b.team), prio = b.prio, skill = b.skill, senses = b.senses,
          was = b.senses }
        view, editing = 'set', nil
      end
    end
  elseif a == 'all' then
    if #bots > 0 then view = 'confirm' end
  elseif a == 'yes' then
    oss.send(string.char(REMOVE_ALL_REQ))
    view = 'list'
  elseif a == 'ship' then
    draft.ship = draft.ship % 8 + 1
  elseif a == 'does' then
    draft.does = draft.does % #DOES + 1
  elseif a == 'skill' then
    local f = view == 'set' and setting or draft
    f.skill = (f.skill + 1) % 5
  elseif a == 'senses' then
    local f = view == 'set' and setting or draft
    f.senses = (f.senses + 1) % 3
    if f.senses == 2 and no_machine then f.senses = 0 end
  elseif a == 'caps' then
    caps = not caps
  elseif a == 'team' or a == 'prio' or a == 'name' or a == 'route' or a == 'region' or a == 'size' then
    -- The key starts typing that field, and the same key ends it.
    if editing == a then
      editing = nil
      if a == 'route' and num ~= '' then
        draft.route[#draft.route + 1] = tonumber(num)
        num = ''
      end
    else
      editing = a
      if a == 'team' then form().team = '' end
      if a == 'size' then match.size = '' end
      if a == 'route' then draft.route, num = {}, '' end
      if a == 'region' then draft.region = '' end
    end
  elseif a == 'deploy' then
    if view == 'set' then set_bot() elseif view == 'match' then set_match() else add() end
  elseif a:sub(1, 3) == 'rm:' then
    remove(a:sub(4))
  end
  for _, f in ipairs({ draft, setting, match }) do
    if f.team == '' and editing ~= 'team' then f.team = '0' end
  end
end

-- Digits onto a number field of at most `top`.
local function digit(s, k, top)
  local v = (s == '0' and '' or s) .. k
  if tonumber(v) > top then return s end
  return v
end

-- A key while the window holds the keyboard.
local function typed(k)
  if k == 'Esc' then
    if view == 'list' then close() else act('back') end
    return
  end
  if editing == 'team' then
    local f = form()
    if k:match('^%d$') then
      f.team = digit(f.team, k, 9999)
    elseif k == 'Backspace' then
      f.team = f.team:sub(1, -2)
    elseif k == 'T' then
      act('team')
    end
    return
  end
  if editing == 'prio' then
    -- One digit, 1-9, and it is set.
    if k:match('^[1-9]$') then
      (view == 'set' and setting or draft).prio = tonumber(k)
      editing = nil
    elseif k == 'P' then
      editing = nil
    end
    return
  end
  if editing == 'size' then
    if k:match('^%d$') then
      match.size = digit(match.size, k, MAX_MATCH)
    elseif k == 'Backspace' then
      match.size = match.size:sub(1, -2)
    elseif k == 'S' then
      act('size')
    end
    return
  end
  if editing == 'route' then
    local _, n = waypoints()
    if k:match('^%d$') then
      if num ~= '' or #n < MAX_WAYPOINTS * 2 then num = digit(num, k, MAX_TILE) end
    elseif k == 'N' then
      if num ~= '' and #n <= MAX_WAYPOINTS * 2 then
        draft.route[#draft.route + 1] = tonumber(num)
        num = ''
      end
    elseif k == 'Backspace' then
      if num ~= '' then
        num = num:sub(1, -2)
      elseif #draft.route > 0 then
        num = tostring(table.remove(draft.route))
      end
    elseif k == 'W' then
      act('route')
    end
    return
  end
  if editing == 'region' then
    if (k:match('^%u$') or k:match('^%d$')) and #draft.region < MAX_REGION then
      draft.region = draft.region .. (caps and k or k:lower())
    elseif k == 'Backspace' then
      draft.region = draft.region:sub(1, -2)
    end
    return
  end
  if editing == 'name' then
    if (k:match('^%u$') or k:match('^%d$')) and #draft.name < 20 then
      draft.name = draft.name .. (draft.name == '' and k or k:lower())
    elseif k == 'Backspace' then
      draft.name = draft.name:sub(1, -2)
    end
    return
  end
  if view == 'list' then
    if k == 'A' then act('add') elseif k == 'X' then act('all') elseif k == 'M' then act('match') end
  elseif view == 'set' then
    if k == 'T' then act('team') elseif k == 'P' then act('prio') elseif k == 'S' then act('skill')
    elseif k == 'H' then act('senses') elseif k == 'D' then act('deploy') end
  elseif view == 'match' then
    if k == 'T' then act('team') elseif k == 'S' then act('size') elseif k == 'D' then act('deploy') end
  elseif view == 'confirm' then
    if k == 'Y' then act('yes') elseif k == 'N' then act('back') end
  elseif view == 'add' then
    if k:match('^[1-8]$') then
      draft.ship = tonumber(k)
    elseif k == 'R' then
      act('does')
    elseif k == 'T' then
      act('team')
    elseif k == 'P' then
      act('prio')
    elseif k == 'S' then
      act('skill')
    elseif k == 'H' then
      act('senses')
    elseif k == 'N' then
      act('name')
    elseif k == 'W' and DOES[draft.does] == 'patrol' then
      act('route')
    elseif k == 'G' and DOES[draft.does] == 'guard' then
      act('region')
    elseif k == 'D' then
      act('deploy')
    end
  end
end

function on_ui_event(ev)
  if ev.kind == 'release' then
    -- Esc was already handled as a key; the window stays open on the
    -- other reasons, for the mouse.
    held = false
    return
  end
  if ev.kind == 'click' then
    if open then
      act(ev.id)
      if open then hold() end
    end
    return
  end
  if ev.kind ~= 'key' or not ev.down then return end
  if ev.key == key and not editing then
    -- The window's key opens it and closes it, held or not: after the idle
    -- seconds it used to take the keys back instead, so B closed it only on
    -- a second press.
    if open then close() else open_window() end
    return
  end
  if open and held then typed(ev.key) end
end

-- Drawing ------------------------------------------------------------------

local function pad(s, n)
  s = tostring(s)
  if #s > n then return s:sub(1, n) end
  return s .. string.rep(' ', n - #s)
end

local function route_text(cursor)
  local w, n = waypoints()
  local parts = {}
  for _, p in ipairs(w) do parts[#parts + 1] = p[1] .. ',' .. p[2] end
  local text = table.concat(parts, ' ')
  if #n % 2 == 1 then text = text .. (text == '' and '' or ' ') .. n[#n] .. ',' end
  if editing == 'route' then return text .. cursor end
  return text == '' and '(none yet)' or text
end

-- A senses value as the form shows it: the arena's own names what that is
-- when the zone has said (its flags, or each bot's senses).
local function senses_text(v)
  -- A 0.3.0 zone sends neither flag nor bits, and so says nothing.
  if v == 0 and (senses_shown or machine_default or no_machine) then return 'arena (' .. (machine_default and 'machine' or 'human') .. ')' end
  return SENSES[v]
end

local function lines()
  local out = {}
  local function push(text, color, button) out[#out + 1] = { text, color or 'white', button } end
  local cursor = math.floor(clock * 2) % 2 == 0 and '_' or ' '
  local function field(name, value, f)
    push('   ' .. pad(name, 11) .. value .. (f and editing == f and cursor or ''), 'white')
  end
  if view == 'add' then
    local does = DOES[draft.does]
    push('-= New bot =-', 'green')
    push('')
    field('Ship', draft.ship .. ' ' .. SHIPS[draft.ship])
    field('Behaviour', does)
    field('Team', draft.team, 'team')
    field('Priority', editing == 'prio' and '' or draft.prio, 'prio')
    field('Skill', SKILLS[draft.skill])
    field('Senses', senses_text(draft.senses))
    field('Name', draft.name == '' and editing ~= 'name' and '(the zone picks)' or draft.name, 'name')
    if does == 'patrol' then
      push('   ' .. pad('Route', 11) .. route_text(cursor), 'white')
    elseif does == 'guard' then
      field('Region', draft.region == '' and editing ~= 'region' and '(none yet)' or draft.region, 'region')
    end
    push('')
    if editing == 'team' then
      push('Type the team (frequency), 0-9999.', 'green')
    elseif editing == 'prio' then
      push('Type its priority, 1-9: higher plays first.', 'green')
    elseif editing == 'name' then
      push('Type its name, up to 20 letters/digits.', 'green')
    elseif editing == 'route' then
      push('Tiles 0-1023: x N y N x N y ... (up to 16).', 'green')
    elseif editing == 'region' then
      push('Type the map region, as the map names it.', 'green')
    else
      push(TELL[does], 'green')
      push(TELL_SKILL[draft.skill], 'green')
      push(TELL_SENSES[draft.senses], 'green')
    end
    return out
  end
  if view == 'set' then
    push('-= ' .. setting.name .. ' =-', 'green')
    push('')
    field('Team', setting.team, 'team')
    field('Priority', editing == 'prio' and '' or setting.prio, 'prio')
    field('Skill', SKILLS[setting.skill])
    field('Senses', senses_text(setting.senses))
    push('')
    push(editing == 'prio' and 'Type its priority, 1-9: higher plays first.' or
      'A team short of room keeps its highest priorities.', 'green')
    push('A new skill or senses take effect when the bot next starts.', 'green')
    return out
  end
  if view == 'match' then
    push('-= Match size =-', 'green')
    push('')
    field('Team', match.team, 'team')
    field('Size', match.size == '' and editing ~= 'size' and '(not set)' or match.size, 'size')
    push('')
    push('How many players a team fields, pilots and bots: 1-16, 0 removes it.', 'green')
    return out
  end
  if view == 'confirm' then
    push('-= Are you sure? =-', 'green')
    push('')
    push('Remove all ' .. #bots .. ' bots from this arena?', 'white')
    return out
  end
  -- A public arena has no name to show.
  local arena = oss.arena_name()
  if arena == nil or arena == '' then
    push('-= Bots in this arena =-', 'green')
  else
    push('-= Bots in ' .. arena .. ' =-', 'green')
  end
  push('   ' .. pad('Name', 21) .. pad('Does', 7) .. pad('Ship', 10) .. pad('Team', 6) .. pad('Pri', 4)
    .. (senses_shown and pad('Skill', 7) .. 'Senses' or 'Skill'), 'green')
  if not loaded then
    push('   Loading...', 'yellow')
  elseif #bots == 0 then
    push('   No bots yet.', 'yellow')
  end
  local seen = {}
  for _, b in ipairs(bots) do
    seen[b.state] = true
    push(MARKS[b.state] .. '  ' .. pad(b.name, 21) .. pad(b.does, 7) .. pad(SHIPS[b.ship], 10)
      .. pad('t' .. b.team, 6) .. pad(b.prio, 4)
      .. (senses_shown and pad(SKILLS[b.skill], 7) .. SENSES[b.senses] or SKILLS[b.skill]), b.state == 'playing' and 'white' or 'yellow', manage and b.name or nil)
  end
  -- What the marks of bots not playing mean, in words.
  for _, st in ipairs({ 'joining', 'leaving', 'waiting' }) do
    if seen[st] then push(MARKS[st] .. '  ' .. SAY_STATE[st], 'yellow') end
  end
  if #matches > 0 then
    local parts = {}
    for _, m in ipairs(matches) do parts[#parts + 1] = 't' .. m.team .. ' ' .. m.size end
    push('Match sizes: ' .. table.concat(parts, ', '), 'green')
  end
  push('')
  push((loaded and (#bots .. ' of ' .. max .. ' bots') or '') ..
    (loaded and not manage and '  (view only)' or ''), 'green')
  return out
end

-- A foot label for an Esc action: Esc reaches the window only while it
-- holds the keys, so without them the button is named without it (and Close
-- names the window's own key, which always closes it).
local function esc(what)
  if held then return 'Esc ' .. what end
  if what == 'Close' and key then return key .. ' Close' end
  return what
end

-- The foot line: { label, action }.
local function keys()
  if view == 'add' then
    if editing == 'region' then
      return { { caps and 'Caps on' or 'Caps off', 'caps' }, { esc('Done'), 'back' } }
    end
    if editing then return { { esc('Done'), 'back' } } end
    local k = { { '1-8 Ship', 'ship' }, { 'R Does', 'does' }, { 'T Team', 'team' }, { 'P Pri', 'prio' },
      { 'S Skill', 'skill' }, { 'H Senses', 'senses' }, { 'N Name', 'name' } }
    if DOES[draft.does] == 'patrol' then k[#k + 1] = { 'W Route', 'route' } end
    if DOES[draft.does] == 'guard' then k[#k + 1] = { 'G Region', 'region' } end
    k[#k + 1] = { 'D Deploy', 'deploy' }
    k[#k + 1] = { esc('Back'), 'back' }
    return k
  elseif view == 'set' then
    if editing then return { { esc('Done'), 'back' } } end
    return { { 'T Team', 'team' }, { 'P Pri', 'prio' }, { 'S Skill', 'skill' }, { 'H Senses', 'senses' },
      { 'D Apply', 'deploy' }, { esc('Back'), 'back' } }
  elseif view == 'match' then
    if editing then return { { esc('Done'), 'back' } } end
    return { { 'T Team', 'team' }, { 'S Size', 'size' }, { 'D Apply', 'deploy' }, { esc('Back'), 'back' } }
  elseif view == 'confirm' then
    return { { 'Y Yes', 'yes' }, { 'N No', 'back' } }
  end
  if manage then
    return { { 'A Add a bot', 'add' }, { 'M Match', 'match' }, { 'X Remove all', 'all' }, { esc('Close'), 'close' } }
  end
  return { { esc('Close'), 'close' } }
end

function on_draw_hud(ui)
  if not open then return end
  local list, foot = lines(), keys()
  local w = ui.text_width(string.rep('M', COLUMNS)) + 12
  local rm_w = ui.text_width('Remove') + 8
  local set_w = ui.text_width('Set') + 8
  local has_rm = manage and view == 'list' and #bots > 0
  if has_rm then w = w + rm_w + set_w + 8 end
  local bh = LINE_H + 4
  local show_status = status and clock < status_until
  local h = #list * LINE_H + (show_status and LINE_H or 0) + bh + 16
  local x = math.floor((ui.width - w) / 2)
  local y = math.floor(math.max(8, ui.height * 0.18))
  ui.panel(x, y, w, h)
  for i, l in ipairs(list) do
    local ty = y + 4 + (i - 1) * LINE_H
    if i == 1 then
      ui.text(x + w / 2, ty, l[1], { color = l[2], align = 'center' })
    else
      ui.text(x + 6, ty, l[1], { color = l[2] })
    end
    if l[3] then
      ui.button(x + w - rm_w - set_w - 10, ty - 1, set_w, LINE_H, 'Set', { id = 'set:' .. l[3] })
      ui.button(x + w - rm_w - 6, ty - 1, rm_w, LINE_H, 'Remove', { id = 'rm:' .. l[3] })
    end
  end
  local fy = y + 4 + #list * LINE_H
  if show_status then
    ui.text(x + 6, fy, status, { color = status_color })
    fy = fy + LINE_H
  end
  local bx = x + 6
  for _, k in ipairs(foot) do
    local bw = ui.text_width(k[1]) + 8
    ui.button(bx, fy + 4, bw, bh, k[1], { id = k[2] })
    bx = bx + bw + 4
  end
end
