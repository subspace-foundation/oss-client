-- foundation.bots: a window to see and run the arena's bots (spec page
-- bots, 0.5.0).
--
-- B opens it (when the chat line is empty; F7 or F6 when the pack may not
-- have a letter), and B closes it. Esc closes it too while the window holds
-- the keys; once they have gone back to the chat line Esc is the client's
-- (its menu), so the foot line then names B, and its buttons still work. Everyone in the arena sees the
-- list of bots. Players the zone lets manage bots also get the keys on the
-- foot line, each one a button too:
--
--   list:     A add a bot, M team sizes, X remove them all, a bot's Set
--             (team and priority) and Remove buttons
--   new bot:  1-8 ship, R behaviour (idle, roam, chase, patrol, guard),
--             T team, P priority, S skill, H senses, N name, W route
--             (patrol), G region (guard), D deploy, Esc back
--   route:    (2.4.0) Y adds where you are (in a ship or spectating), a map square
--             adds its centre (G7: A-T then 1-20, as the radar names
--             squares), digits type a tile pair (x, Enter or Right, y,
--             Enter); Enter adds the waypoint, and Enter with nothing typed,
--             or W, ends the route. Backspace takes the last one back to
--             edit. The form shows where you are while you type it
--   set:      T team, P priority, S skill, H senses, D apply, Esc back
--   match:    T team, S size (0 removes it), D apply, Esc back
--
-- A team size (the page's match size) limits how many of a team's bots
-- join its pilots: they fill the places its pilots leave, highest priority
-- first, and the rest wait out of the arena. In an arena that fills teams
-- (0.5.0, LIST's fill_teams flag) the zone also adds bots of its own, fill
-- bots, for places still empty, and takes them away as pilots come;
-- otherwise the size only caps the team. The window cannot count a team's
-- pilots (it sees only the players the client draws), so it says only what
-- holds whatever their number: how the team's bots compare with its size,
-- and so at most how many play (2.4.2), and whether the zone fills the
-- rest (2.5.0).
--
-- The zone's fill bots (2.5.0) are listed last, with "zone" for their
-- priority. Only the zone changes them, so they have no Set or Remove, the
-- list's arrows pass them by, and Remove all leaves them. The count of bots
-- is of those players added, against the arena's limit, which leaves fill
-- bots out: they give way, so Add is never held back for them.
--
-- 2.3.0, from the keyboard alone (lua-client-api 0.17.0's editing capture:
-- Enter, Delete and the arrows):
--
--   list:   Up/Down pick a bot, Enter opens its Set, Delete removes it
--           (Y or Enter to confirm)
--   forms:  Up/Down move between fields, Left/Right step a choice (ship,
--           behaviour, priority, skill, senses), digits type into the
--           number field the arrows are on (team, size, route, priority),
--           Enter starts the name or region, Backspace erases, Delete
--           clears; Enter ends an edit, or else deploys or applies; Esc
--           undoes an edit, or else goes back
--
-- Esc always hands the keys back to the chat line (the client's rule), so
-- after an Esc that undid an edit or went back, the window's key takes them
-- again instead of closing the window.
--
-- A field's letter still starts typing it and the same letter ends it, so a
-- client without the editing capture (before 0.17.0) works with letters
-- alone: a route is typed as map squares and Y (a square's letter ends the
-- one before it), and a region's letters are lower case unless the window's
-- Caps button is on (map regions are matched exactly). The route needs no
-- comma or space, which a client takes as the start of a chat message.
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
-- The radar's map squares: 20 each way, columns A-T and rows 1-20.
local SQUARES = 20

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
local view = 'list' -- 'list', 'add', 'set', 'match', 'confirm' or 'remove'
local editing      -- nil or the field being typed: 'team', 'prio', 'name', 'route', 'region', 'size'
local at = 1       -- the form field the arrows are on, by its place in fields()
local sel = 1      -- the bot the list's arrows are on
local before       -- the value of the field being typed when the typing began, for Esc
local removing     -- the bot the remove view asks about
local soft = false -- the last release was an Esc inside the window: its key takes the keys back
local manage, max, bots, matches, loaded = false, 0, {}, {}, false
-- From a 0.4.0 LIST: the arena's default senses, whether it allows machine,
-- and whether the zone sent each bot's senses.
local machine_default, no_machine, senses_shown = false, false, false
-- From a 0.5.0 LIST: whether the arena fills teams, and how many of the last
-- entries are the zone's fill bots.
local fill_teams, fill = false, 0
-- A route is its waypoints in tiles, { x, y }, with `sq` the square's name
-- for one typed as a square.
local draft = { ship = 1, does = 2, team = '0', prio = 5, skill = 0, senses = 0, name = '', route = {}, region = '' }
-- The waypoint being typed, or nil: a square { col = 'G', row = '7' }, or a
-- tile pair { x = '12' } with `y` once Enter or Right has moved on to it.
local entry
local caps = false  -- region letters in upper case
-- The set form; `was` is the senses it opened with, sent only if changed.
local setting = { name = '', team = '0', prio = 5, skill = 0, senses = 0, was = 0 }
local match = { team = '0', size = '' }            -- the match form
local status, status_color, status_until = nil, 'yellow', 0
local clock = 0
local asked -- the name we last asked to add, for the status line
local asked_match -- the team and size we last asked for, for the result line

-- The status line; also printed, for the client's log and headless runs.
local function say(text, color, seconds)
  status, status_color, status_until = text, color or 'yellow', clock + (seconds or 5)
  print('Bots: ' .. text)
end

local function u16(n)
  return string.char(n % 256, math.floor(n / 256) % 256)
end

-- The bots players added: the list less the zone's fill bots, which come
-- last.
local function own()
  return #bots - fill
end

local function name_field(s, i)
  local n = s:byte(i)
  if not n then return nil, i end
  local name = s:sub(i + 1, i + n)
  if #name ~= n then return nil, i end
  return name, i + 1 + n
end

-- How team `team`'s bots compare with a size of `size`, from the count of
-- its bots alone, as the page's who_plays places them: at most `size` of
-- them play (fewer while pilots take places), whatever the states in the
-- last LIST say (a bot due back still shows waiting for a few seconds).
-- Only the bots players added count; in an arena that fills teams the zone
-- fills the places they and the pilots leave (2.5.0).
local function size_said(team, size)
  local n = 0
  for _, b in ipairs(bots) do
    if b.team == team and not b.fill then n = n + 1 end
  end
  local bots_ = n .. (n == 1 and ' bot' or ' bots')
  if n > size then
    return bots_ .. ', at most ' .. size .. (size == 1 and ' plays' or ' play')
  elseif n == size and n > 0 then
    return bots_ .. ', as many as its size'
  elseif fill_teams then
    return n == 0 and 'the zone fills it' or (bots_ .. ', the zone fills the rest')
  elseif n == 0 then
    return 'no bots'
  end
  return bots_ .. ', fewer than its size'
end

-- A size's line for the list, within the window's width.
local function size_line(team, size)
  return 'Team ' .. team .. ', size ' .. size .. ': ' .. size_said(team, size)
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
  local shown, f = false, 0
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
      -- 0.5.0: how many of the last entries are the zone's fill bots, in a
      -- byte after the senses. More than the list holds breaks the rules.
      i = i + 2
      if #p >= i then
        f = p:byte(i)
        if f > count then return end
        for k = count - f + 1, count do list[k].fill = true end
      end
    end
  end
  manage, max, bots, matches, loaded = flags % 2 == 1, m, list, sizes, true
  fill_teams, fill = math.floor(flags / 8) % 2 == 1, f
  machine_default, no_machine, senses_shown = math.floor(flags / 2) % 2 == 1, math.floor(flags / 4) % 2 == 1, shown
  if no_machine then
    if draft.senses == 2 then draft.senses = 0 end
    if setting.senses == 2 then setting.senses = setting.was end
  end
  if not manage and view ~= 'list' then view, editing = 'list', nil end
  if sel > own() then sel = math.max(1, own()) end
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
      local team, size = 0, 0
      if asked_match then team, size = asked_match[1], asked_match[2] end
      if size == 0 then
        say('Team ' .. team .. ' has no size now: all its bots can play.', 'green')
      else
        say('Team ' .. team .. "'s size is " .. size .. ' now: ' .. size_said(team, size), 'green')
      end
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
end

function on_arena_leave()
  open, held, view, editing = false, false, 'list', nil
  manage, max, bots, matches, loaded = false, 0, {}, {}, false
  fill_teams, fill = false, 0
end

function on_tick(dt)
  clock = clock + dt
end

local function hold()
  -- An editing capture: Enter, Delete and the arrows too. A client before
  -- lua-client-api 0.17.0 ignores the table and gives the letters only.
  if not held then held = oss.capture_keys({ edit = true }) end
  if held then soft = false end
end

local function close()
  open, view, editing = false, 'list', nil
  if held then oss.release_keys() end
  held, soft = false, false
end

local function open_window()
  open, view, editing, sel = true, 'list', nil, 1
  oss.send(string.char(LIST_REQ))
  hold()
end

-- The form's fields, in the order the arrows go through them.
local function fields()
  if view == 'add' then
    local f = { 'ship', 'does', 'team', 'prio', 'skill', 'senses', 'name' }
    if DOES[draft.does] == 'patrol' then f[#f + 1] = 'route' end
    if DOES[draft.does] == 'guard' then f[#f + 1] = 'region' end
    return f
  elseif view == 'set' then
    return { 'team', 'prio', 'skill', 'senses' }
  elseif view == 'match' then
    return { 'team', 'size' }
  end
  return {}
end

local function focused()
  return fields()[at]
end

local function go_to(name)
  for i, f in ipairs(fields()) do
    if f == name then at = i end
  end
end

-- Fields typed rather than stepped.
local TEXT = { team = true, name = true, route = true, region = true, size = true }

-- The map square (0-19) a tile is in, and the centre tile of a square.
local function square_of(t)
  return math.min(SQUARES - 1, math.floor(t * SQUARES / (MAX_TILE + 1)))
end

local function square_centre(i)
  return math.floor((i + 0.5) * (MAX_TILE + 1) / SQUARES)
end

-- A tile's square by name, as the radar shows it: K11.
local function square_name(x, y)
  return string.char(65 + square_of(x)) .. (square_of(y) + 1)
end

-- The waypoint the entry makes, or nil while it is not whole.
local function entry_point()
  if not entry then return nil end
  if entry.col then
    local row = tonumber(entry.row)
    if not row then return nil end
    return { square_centre(entry.col:byte() - 65), square_centre(row - 1), sq = entry.col .. row }
  end
  local x, y = tonumber(entry.x), tonumber(entry.y or '')
  if x and y then return { x, y } end
end

-- The route's waypoints, with the one being typed once it is whole.
local function waypoints()
  local w = {}
  for i, p in ipairs(draft.route) do w[i] = p end
  local e = entry_point()
  if e then w[#w + 1] = e end
  return w
end

-- The player's own position in tiles, or nil while the client has none.
local function where()
  local me = oss.me()
  if not me or not me.x or not me.y then return nil end
  local function tile(v) return math.max(0, math.min(MAX_TILE, math.floor(v / 16))) end
  return tile(me.x), tile(me.y)
end

local function add()
  local does = DOES[draft.does]
  local tail = ''
  if does == 'patrol' then
    local w = waypoints()
    if #w == 0 then
      return say('A patrol needs a waypoint: W, then Y or a map square such as G7.', 'red')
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
  local team = tonumber(match.team) or 0
  asked_match = { team, size }
  oss.send(string.char(MATCH_REQ) .. u16(team) .. string.char(size))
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

-- A choice field one step on (d = 1) or back (d = -1), round the ends.
local function step(f, d)
  local form_ = view == 'set' and setting or draft
  if f == 'ship' then
    draft.ship = (draft.ship - 1 + d) % 8 + 1
  elseif f == 'does' then
    draft.does = (draft.does - 1 + d) % #DOES + 1
    local n = #fields()
    if at > n then at = n end
  elseif f == 'prio' then
    form_.prio = (form_.prio - 1 + d) % 9 + 1
  elseif f == 'skill' then
    form_.skill = (form_.skill + d) % 5
  elseif f == 'senses' then
    local top = no_machine and 2 or 3
    form_.senses = (form_.senses + d) % top
  end
end

-- One action, from a key or a click on its button.
-- The value of a field as it was, for Esc to put back.
local function snapshot(f)
  local form_ = form()
  if f == 'team' then return form_.team end
  if f == 'prio' then return (view == 'set' and setting or draft).prio end
  if f == 'size' then return match.size end
  if f == 'name' then return draft.name end
  if f == 'region' then return draft.region end
  if f == 'route' then
    local r = {}
    for i, v in ipairs(draft.route) do r[i] = v end
    local e = entry and { col = entry.col, row = entry.row, x = entry.x, y = entry.y }
    return { r, e }
  end
end

local function restore(f, v)
  if f == 'team' then form().team = v
  elseif f == 'prio' then (view == 'set' and setting or draft).prio = v
  elseif f == 'size' then match.size = v
  elseif f == 'name' then draft.name = v
  elseif f == 'region' then draft.region = v
  elseif f == 'route' then draft.route, entry = v[1], v[2] end
end

-- Defined below, for act and the keys.
local commit, here, route_key

local function act(a)
  if a == 'close' then
    close()
  elseif a == 'back' then
    if editing then commit() else view = 'list' end
  elseif a == 'here' then
    if editing == 'route' then here() end
  elseif not manage then
    return
  elseif a == 'add' then
    view, editing, at = 'add', nil, 1
  elseif a == 'match' then
    view, editing, at = 'match', nil, 1
    match.size = ''
  elseif a:sub(1, 4) == 'set:' then
    for _, b in ipairs(bots) do
      if b.name == a:sub(5) and not b.fill then
        setting = { name = b.name, team = tostring(b.team), prio = b.prio, skill = b.skill, senses = b.senses,
          was = b.senses }
        view, editing, at = 'set', nil, 1
      end
    end
  elseif a == 'all' then
    if own() > 0 then view = 'confirm' end
  elseif a == 'yes' then
    oss.send(string.char(REMOVE_ALL_REQ))
    view = 'list'
  elseif a == 'rm_yes' then
    if removing then remove(removing) end
    view, removing = 'list', nil
  elseif a == 'ship' or a == 'does' or a == 'skill' or a == 'senses' then
    go_to(a)
    step(a, 1)
  elseif a == 'caps' then
    caps = not caps
  elseif a == 'team' or a == 'prio' or a == 'name' or a == 'route' or a == 'region' or a == 'size' then
    -- The key starts typing that field, and the same key ends it.
    go_to(a)
    if editing == a then
      commit()
    else
      editing = a
      before = snapshot(a)
      if a == 'team' then form().team = '' end
      if a == 'size' then match.size = '' end
      if a == 'route' then draft.route, entry = {}, nil end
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

-- Starts typing field f from the keyboard's arrows: as its letter does,
-- but keeping what is there (a number field is replaced by the first
-- digit, as its letter clears it).
local function begin(f, fresh)
  before = snapshot(f)
  editing = f
  if fresh and (f == 'team' or f == 'size') then
    if f == 'team' then form().team = '' else match.size = '' end
  end
end

-- Ends the typing, keeping what was typed.
function commit()
  if editing == 'route' then
    -- A whole waypoint is kept; a part of one (an x without its y) is not.
    local e = entry_point()
    if e then draft.route[#draft.route + 1] = e end
    entry = nil
  end
  editing, before = nil, nil
  for _, form_ in ipairs({ draft, setting, match }) do
    if form_.team == '' then form_.team = '0' end
  end
end

-- Ends the typing and puts the field back as it was.
local function undo()
  if before ~= nil then restore(editing, before) end
  editing, before = nil, nil
  for _, form_ in ipairs({ draft, setting, match }) do
    if form_.team == '' then form_.team = '0' end
  end
end

-- Whether a key starts typing the number field the arrows are on. Letters
-- never start a field (they stay the form's shortcuts): Enter starts the
-- name and the region.
local function starts(f, k)
  if f == 'route' then return k:match('^%d$') ~= nil or k == 'Y' end
  if f == 'team' or f == 'size' then return k:match('^%d$') ~= nil end
  return false
end

-- Fields Enter starts typing, rather than deploying.
local WORDS = { name = true, region = true, route = true }

-- Ends the waypoint being typed: a whole one joins the route. Says why
-- not, and returns false, when it is not whole.
local function add_entry()
  if not entry then return true end
  local e = entry_point()
  if not e then
    say(entry.col and 'Type the square\'s row, 1-20: G7.' or 'Finish the tile pair: x, Enter, y.', 'red')
    return false
  end
  draft.route[#draft.route + 1] = e
  entry = nil
  return true
end

-- Whether the route has room for one more waypoint; says so when not.
local function room()
  if #draft.route < MAX_WAYPOINTS then return true end
  say('A route holds up to ' .. MAX_WAYPOINTS .. ' waypoints.', 'red')
  return false
end

-- Adds the player's own position to the route.
function here()
  if not add_entry() or not room() then return end
  local x, y = where()
  if not x then return say('Your position is not known yet.', 'red') end
  draft.route[#draft.route + 1] = { x, y }
end

-- A digit onto a tile number. One that takes it past the map (four digits,
-- so pixels, as oss-bot --patrol takes) clears it and says what tile those
-- pixels are.
local function tile_digit(s, k)
  local v = tonumber(s .. k)
  if v <= MAX_TILE then return tostring(v) end
  say('Tiles go up to ' .. MAX_TILE .. ' (' .. v .. ' looks like pixels: tile ' .. math.floor(v / 16) .. ').', 'red')
  return ''
end

-- A key while the route is being typed.
function route_key(k)
  if k:match('^%d$') then
    if entry and entry.col then
      local v = tonumber(entry.row .. k)
      if v >= 1 and v <= SQUARES then
        entry.row = tostring(v)
      else
        say('Map squares go A-T and 1-' .. SQUARES .. ': G7.', 'red')
      end
    elseif entry then
      if entry.y then entry.y = tile_digit(entry.y, k) else entry.x = tile_digit(entry.x, k) end
      if entry.x == '' then entry = nil end
    elseif room() then
      entry = { x = tile_digit('', k) }
    end
  elseif k:match('^[A-T]$') then
    -- A square's letter; it ends the square or pair before it.
    if entry and entry.col and entry.row == '' then
      entry.col = k
    elseif add_entry() and room() then
      entry = { col = k, row = '' }
    end
  elseif k == 'Y' then
    here()
  elseif k == 'Right' then
    if entry and not entry.col and not entry.y then entry.y = '' end
  elseif k == 'Left' then
    if entry and entry.y == '' then entry.y = nil end
  elseif k == 'Enter' then
    if not entry then
      commit()
    elseif not entry.col and not entry.y then
      entry.y = ''
    else
      add_entry()
    end
  elseif k == 'Backspace' then
    if not entry then
      -- The last waypoint comes back to be typed again.
      local p = table.remove(draft.route)
      if p and p.sq then
        entry = { col = p.sq:sub(1, 1), row = p.sq:sub(2) }
      elseif p then
        entry = { x = tostring(p[1]), y = tostring(p[2]) }
      end
    elseif entry.col then
      if entry.row ~= '' then entry.row = entry.row:sub(1, -2) else entry = nil end
    elseif entry.y then
      if entry.y ~= '' then entry.y = entry.y:sub(1, -2) else entry.y = nil end
    else
      entry.x = entry.x:sub(1, -2)
      if entry.x == '' then entry = nil end
    end
  elseif k == 'W' then
    act('route')
  end
end

-- A key while the window holds the keyboard.
local function typed(k)
  if k == 'Esc' then
    -- The client hands the keys back after Esc; the window's key takes
    -- them again (soft).
    if editing then
      undo()
      soft = true
    elseif view == 'list' then
      close()
    else
      act('back')
      soft = true
    end
    return
  end
  if k == 'Enter' then
    if editing == 'route' then
      route_key(k)
    elseif editing then
      commit()
    elseif manage and view ~= 'list' and WORDS[focused()] then
      begin(focused(), false)
    elseif view == 'list' then
      if manage and bots[sel] then act('set:' .. bots[sel].name) end
    elseif view == 'confirm' then
      act('yes')
    elseif view == 'remove' then
      act('rm_yes')
    else
      act('deploy')
    end
    return
  end
  if k == 'Up' or k == 'Down' then
    local d = k == 'Up' and -1 or 1
    if view == 'list' then
      if own() > 0 then sel = (sel - 1 + d) % own() + 1 end
    else
      local n = #fields()
      if n > 0 then
        if editing then commit() end
        at = (at - 1 + d) % n + 1
      end
    end
    return
  end
  if (k == 'Left' or k == 'Right') and not editing then
    if manage and view ~= 'list' and focused() then step(focused(), k == 'Left' and -1 or 1) end
    return
  end
  if k == 'Delete' then
    if view == 'list' then
      if manage and bots[sel] and not bots[sel].fill then removing, view = bots[sel].name, 'remove' end
    elseif TEXT[focused()] then
      -- Clears the field, as typing it afresh.
      if editing ~= focused() then begin(focused(), false) end
      restore(editing, editing == 'route' and { {}, nil } or '')
    end
    return
  end
  if view == 'remove' then
    if k == 'Y' then act('rm_yes') elseif k == 'N' then act('back') end
    return
  end
  -- On a text field the arrows are on, typing edits it at once.
  if not editing and manage and view ~= 'list' and view ~= 'confirm' then
    local f = focused()
    if TEXT[f] and (starts(f, k) or k == 'Backspace') then
      begin(f, k ~= 'Backspace')
    elseif f == 'prio' and k:match('^[1-9]$') then
      (view == 'set' and setting or draft).prio = tonumber(k)
      return
    end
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
    route_key(k)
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
    -- After an Esc that undid an edit or went back, it takes the keys again.
    if open and soft and not held then hold() elseif open then close() else open_window() end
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

-- A waypoint as the form shows it: its square and its tiles, G7 (332,332).
local function point_text(p)
  return (p.sq or square_name(p[1], p[2])) .. ' (' .. p[1] .. ',' .. p[2] .. ')'
end

-- The route as the form shows it, in pieces to wrap: each waypoint, and the
-- one being typed as it is typed.
local function route_parts(cursor)
  local parts = {}
  for _, p in ipairs(draft.route) do parts[#parts + 1] = point_text(p) end
  if editing == 'route' then
    local typing = ''
    if entry and entry.col then
      typing = entry.col .. entry.row
    elseif entry then
      typing = entry.x .. (entry.y and ',' .. entry.y or '')
    end
    parts[#parts + 1] = typing .. cursor
  elseif entry_point() then
    parts[#parts + 1] = point_text(entry_point())
  end
  if #parts == 0 then parts[1] = '(none yet)' end
  return parts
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
  -- A form row; `f` is its field, marked > while the arrows are on it.
  local function field(name, value, f)
    local mark = focused() == f and ' > ' or '   '
    push(mark .. pad(name, 11) .. value .. (editing == f and cursor or ''), 'white')
  end
  if view == 'add' then
    local does = DOES[draft.does]
    push('-= New bot =-', 'green')
    push('')
    field('Ship', draft.ship .. ' ' .. SHIPS[draft.ship], 'ship')
    field('Behaviour', does, 'does')
    field('Team', draft.team, 'team')
    field('Priority', editing == 'prio' and '' or draft.prio, 'prio')
    field('Skill', SKILLS[draft.skill], 'skill')
    field('Senses', senses_text(draft.senses), 'senses')
    field('Name', draft.name == '' and editing ~= 'name' and '(the zone picks)' or draft.name, 'name')
    if does == 'patrol' then
      -- Wrapped to the window's width, under the field's name.
      local line = (focused() == 'route' and ' > ' or '   ') .. pad('Route', 11)
      local indent = string.rep(' ', 14)
      local first = true
      for _, part in ipairs(route_parts(cursor)) do
        if not first and #line + 2 + #part > COLUMNS then
          push(line, 'white')
          line, first = indent, true
        end
        line = line .. (first and '' or '  ') .. part
        first = false
      end
      push(line, 'white')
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
      local x, y = where()
      push(x and ('You: ' .. square_name(x, y) .. ' (tile ' .. x .. ',' .. y .. ')') or 'You: not known yet', 'yellow')
      push('Y = where you are  G7 = a map square  x Enter y = tiles', 'green')
      push('Enter adds it; Enter again, or W, ends the route (up to 16).', 'green')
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
    field('Skill', SKILLS[setting.skill], 'skill')
    field('Senses', senses_text(setting.senses), 'senses')
    push('')
    push(editing == 'prio' and 'Type its priority, 1-9: higher plays first.' or
      'A team short of room keeps its highest priorities.', 'green')
    push('A new skill or senses take effect when the bot next starts.', 'green')
    return out
  end
  if view == 'match' then
    push('-= Team size =-', 'green')
    push('')
    field('Team', match.team, 'team')
    field('Size', match.size == '' and editing ~= 'size' and '(not set)' or match.size, 'size')
    push('')
    push("Size S limits how many of team T's bots join its pilots:", 'green')
    push('they fill the places pilots leave, by priority, and the', 'green')
    if fill_teams then
      push('rest wait out of the arena. The zone fills places still', 'green')
      push('empty with bots of its own, and takes them away as pilots', 'green')
      push('come. S 0 removes the size.', 'green')
    else
      push('rest wait out of the arena. The zone adds no bots: A adds', 'green')
      push('them. S 0 removes the size.', 'green')
    end
    return out
  end
  if view == 'confirm' then
    push('-= Are you sure? =-', 'green')
    push('')
    push('Remove all ' .. own() .. (own() == 1 and ' bot' or ' bots') .. ' players added?', 'white')
    return out
  end
  if view == 'remove' then
    push('-= Are you sure? =-', 'green')
    push('')
    push('Remove ' .. (removing or '') .. ' from this arena?', 'white')
    return out
  end
  -- A public arena has no name to show.
  local arena = oss.arena_name()
  if arena == nil or arena == '' then
    push('-= Bots in this arena =-', 'green')
  else
    push('-= Bots in ' .. arena .. ' =-', 'green')
  end
  push('   ' .. pad('Name', 21) .. pad('Does', 7) .. pad('Ship', 10) .. pad('Team', 6) .. pad('Pri', 5)
    .. (senses_shown and pad('Skill', 7) .. 'Senses' or 'Skill'), 'green')
  if not loaded then
    push('   Loading...', 'yellow')
  elseif #bots == 0 then
    push('   No bots yet.', 'yellow')
  end
  local seen = {}
  for i, b in ipairs(bots) do
    seen[b.state] = true
    -- The arrows' bot is marked > after its state mark.
    -- A fill bot shows "zone" for its priority, in blue, with no buttons.
    local color = b.fill and 'blue' or (b.state == 'playing' and 'white' or 'yellow')
    push(MARKS[b.state] .. (manage and i == sel and not b.fill and '>' or ' ') .. ' ' .. pad(b.name, 21) .. pad(b.does, 7) .. pad(SHIPS[b.ship], 10)
      .. pad('t' .. b.team, 6) .. pad(b.fill and 'zone' or b.prio, 5)
      .. (senses_shown and pad(SKILLS[b.skill], 7) .. SENSES[b.senses] or SKILLS[b.skill]), color,
      manage and not b.fill and b.name or nil)
  end
  if fill > 0 then
    push("zone: the zone's own bot. It gives way to pilots and to bots", 'blue')
    push('      players add, and only the zone changes it.', 'blue')
  end
  -- What the marks of bots not playing mean, in words.
  for _, st in ipairs({ 'joining', 'leaving', 'waiting' }) do
    if seen[st] then push(MARKS[st] .. '  ' .. SAY_STATE[st], 'yellow') end
  end
  if #matches > 0 then
    push('Team sizes: pilots play first, then bots by priority', 'green')
    for _, m in ipairs(matches) do push(size_line(m.team, m.size), 'green') end
  end
  push('')
  push((loaded and (own() .. ' of ' .. max .. ' bots' .. (fill > 0 and (', ' .. fill .. " of the zone's") or '')) or '') ..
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
    if editing == 'route' then return { { 'Y Here', 'here' }, { esc('Done'), 'back' } } end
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
  elseif view == 'remove' then
    return { { 'Y Yes', 'rm_yes' }, { 'N No', 'back' } }
  end
  if manage then
    local k = { { 'A Add a bot', 'add' }, { 'M Team sizes', 'match' } }
    -- Remove all leaves the zone's fill bots, so it is offered only for bots
    -- players added.
    if own() > 0 then k[#k + 1] = { 'X Remove all', 'all' } end
    k[#k + 1] = { esc('Close'), 'close' }
    return k
  end
  return { { esc('Close'), 'close' } }
end

-- The key hint line at the window's foot: what the keyboard does here.
local function hint()
  if not held then
    if soft and key then return key .. ' takes the keys again.' end
    return nil
  end
  if editing == 'route' then return 'Enter add  Esc undo  Backspace erase  Del clear' end
  if editing then return 'Enter keep  Esc undo  Backspace erase  Del clear' end
  if view == 'confirm' or view == 'remove' then return 'Y or Enter yes  N or Esc no' end
  if view == 'list' then
    if manage and own() > 0 then return 'Up/Down pick  Enter set  Del remove  Esc close' end
    return 'Esc close'
  end
  local f = focused()
  if WORDS[f] then return 'Up/Down field  Enter edit  D deploy  Esc back' end
  local go = view == 'add' and 'Enter deploy' or 'Enter apply'
  local change = TEXT[f] and 'type digits' or 'Left/Right change'
  if f == 'prio' then change = '1-9 or Left/Right' end
  return 'Up/Down field  ' .. change .. '  ' .. go .. '  Esc back'
end

function on_draw_hud(ui)
  if not open then return end
  local list, foot = lines(), keys()
  local tip = hint()
  if tip then list[#list + 1] = { tip, 'green' } end
  -- As wide as its longest line (a list with senses is), so the Set and
  -- Remove buttons sit after a row rather than over it.
  local tw = ui.text_width(string.rep('M', COLUMNS))
  for _, l in ipairs(list) do tw = math.max(tw, ui.text_width(l[1])) end
  local w = tw + 12
  local rm_w = ui.text_width('Remove') + 8
  local set_w = ui.text_width('Set') + 8
  local has_rm = manage and view == 'list' and own() > 0
  if has_rm then w = w + rm_w + set_w + 8 end
  local bh = LINE_H + 4
  -- The foot buttons, in as many rows as the window's width needs.
  local rows, bx = { {} }, 0
  for _, k in ipairs(foot) do
    local bw = ui.text_width(k[1]) + 8
    if bx > 0 and bx + bw > w - 12 then
      rows[#rows + 1], bx = {}, 0
    end
    table.insert(rows[#rows], { k[1], k[2], bx, bw })
    bx = bx + bw + 4
  end
  local show_status = status and clock < status_until
  local h = #list * LINE_H + (show_status and LINE_H or 0) + #rows * (bh + 2) + 14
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
  for r, row in ipairs(rows) do
    for _, b in ipairs(row) do
      ui.button(x + 6 + b[3], fy + 4 + (r - 1) * (bh + 2), b[4], bh, b[1], { id = b[2] })
    end
  end
end
