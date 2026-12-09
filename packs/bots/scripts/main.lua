-- foundation.bots: a window to see and run the arena's bots.
--
-- B opens it (when the chat line is empty; F7 or F6 when the pack may not
-- have a letter), and B closes it. Esc closes it too while the window holds
-- the keys; once they have gone back to the chat line Esc is the client's
-- (its menu), so the foot line then names B, and its buttons still work. Everyone in the arena sees the
-- list of bots. Players the zone lets manage bots also get the keys on the
-- foot line, each one a button too:
--
--   list:     A add a bot, X remove them all, a bot's Remove button
--   new bot:  1-8 ship, R behaviour (roam/idle), T team (then digits),
--             N name (then letters and digits), D deploy, Esc back
--
-- The zone decides everything (spec page bots): who may, how many, which
-- names. The window only asks, and shows the zone's answers on its status
-- line. While it is open the window holds the letter keys for a moment;
-- after four idle seconds they go back to the chat line, and a click on any
-- key below takes them again.

local LIST_REQ, ADD_REQ, REMOVE_REQ, REMOVE_ALL_REQ = 0x01, 0x02, 0x03, 0x04
local LIST, RESULT = 0x10, 0x11
local LINE_H = 12
local COLUMNS = 40

local SHIPS = { 'Warbird', 'Javelin', 'Spider', 'Leviathan', 'Terrier', 'Weasel', 'Lancaster', 'Shark' }
local DOES = { 'idle', 'roam' }
local STATES = { 'joining', 'playing', 'leaving' }

local key          -- the key that opens the window
local open = false
local held = false -- whether we hold the letter keys now
local view = 'list' -- 'list', 'add' or 'confirm'
local editing      -- nil, 'team' or 'name' (the add form's field being typed)
local manage, max, bots, loaded = false, 0, {}, false
local draft = { ship = 1, does = 2, team = '0', name = '' }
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

local function read_list(p)
  if #p < 4 then return end
  local flags, m, count = p:byte(2), p:byte(3), p:byte(4)
  local list, i = {}, 5
  for _ = 1, count do
    if #p < i + 5 then return end
    local state, ship, does = p:byte(i), p:byte(i + 1), p:byte(i + 2)
    local team = p:byte(i + 3) + p:byte(i + 4) * 256
    local name
    name, i = name_field(p, i + 5)
    if not name then return end
    list[#list + 1] = { state = STATES[state] or '?', ship = ship, does = DOES[does] or '?', team = team, name = name }
  end
  manage, max, bots, loaded = flags % 2 == 1, m, list, true
  if not manage and view ~= 'list' then view, editing = 'list', nil end
end

local ANSWERS = {
  [1] = { 'red', 'Only staff can change the bots here.' },
  [3] = { 'red', 'This arena has all the bots it takes.' },
  [4] = { 'red', 'Not a bot name: letters, digits, space _ - .' },
  [5] = { 'red', 'That name is taken.' },
  [6] = { 'red', 'No bot of that name here.' },
  [7] = { 'red', 'The zone cannot start bots right now.' },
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
  manage, max, bots, loaded = false, 0, {}, false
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

local function add()
  asked = draft.name
  oss.send(string.char(ADD_REQ, draft.ship, draft.does) .. u16(tonumber(draft.team) or 0)
    .. string.char(#draft.name) .. draft.name)
  view, editing = 'list', nil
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
  elseif a == 'all' then
    if #bots > 0 then view = 'confirm' end
  elseif a == 'yes' then
    oss.send(string.char(REMOVE_ALL_REQ))
    view = 'list'
  elseif a == 'ship' then
    draft.ship = draft.ship % 8 + 1
  elseif a == 'does' then
    draft.does = 3 - draft.does
  elseif a == 'team' or a == 'name' then
    -- The key starts typing that field, and the same key ends it.
    if editing == a then
      editing = nil
    else
      editing = a
      if a == 'team' then draft.team = '' end
    end
  elseif a == 'deploy' then
    add()
  elseif a:sub(1, 3) == 'rm:' then
    remove(a:sub(4))
  end
  if draft.team == '' and editing ~= 'team' then draft.team = '0' end
end

-- A key while the window holds the keyboard.
local function typed(k)
  if k == 'Esc' then
    if view == 'list' then close() else act('back') end
    return
  end
  if editing == 'team' then
    if k:match('^%d$') and #draft.team < 4 then
      draft.team = (draft.team == '0' and '' or draft.team) .. k
    elseif k == 'Backspace' then
      draft.team = draft.team:sub(1, -2)
    elseif k == 'T' then
      act('team')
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
    if k == 'A' then act('add') elseif k == 'X' then act('all') end
  elseif view == 'confirm' then
    if k == 'Y' then act('yes') elseif k == 'N' then act('back') end
  elseif view == 'add' then
    if k:match('^[1-8]$') then
      draft.ship = tonumber(k)
    elseif k == 'R' then
      act('does')
    elseif k == 'T' then
      act('team')
    elseif k == 'N' then
      act('name')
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

local function lines()
  local out = {}
  local function push(text, color, button) out[#out + 1] = { text, color or 'white', button } end
  if view == 'add' then
    push('-= New bot =-', 'green')
    push('')
    local cursor = math.floor(clock * 2) % 2 == 0 and '_' or ' '
    push('   Ship       ' .. draft.ship .. ' ' .. SHIPS[draft.ship], 'white')
    push('   Behaviour  ' .. DOES[draft.does], 'white')
    push('   Team       ' .. draft.team .. (editing == 'team' and cursor or ''), 'white')
    push('   Name       ' .. (draft.name == '' and editing ~= 'name' and '(the zone picks)' or
      draft.name .. (editing == 'name' and cursor or '')), 'white')
    push('')
    if editing == 'team' then
      push('Type the team (frequency), 0-9999.', 'green')
    elseif editing == 'name' then
      push('Type its name, up to 20 letters/digits.', 'green')
    elseif DOES[draft.does] == 'roam' then
      push('roam flies about the arena and fires.', 'green')
    else
      push('idle sits still in its ship.', 'green')
    end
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
  push('   ' .. pad('Name', 14) .. pad('Does', 6) .. pad('Ship', 10) .. 'Team', 'green')
  if not loaded then
    push('   Loading...', 'yellow')
  elseif #bots == 0 then
    push('   No bots yet.', 'yellow')
  end
  for _, b in ipairs(bots) do
    local mark = b.state == 'playing' and '+' or (b.state == 'joining' and '>' or '<')
    push(mark .. '  ' .. pad(b.name, 14) .. pad(b.does, 6) .. pad(SHIPS[b.ship] or '?', 10) .. 't' .. b.team,
      b.state == 'playing' and 'white' or 'yellow', manage and ('rm:' .. b.name) or nil)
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
    if editing then return { { esc('Done'), 'back' } } end
    return { { '1-8 Ship', 'ship' }, { 'R Does', 'does' }, { 'T Team', 'team' }, { 'N Name', 'name' },
      { 'D Deploy', 'deploy' }, { esc('Back'), 'back' } }
  elseif view == 'confirm' then
    return { { 'Y Yes', 'yes' }, { 'N No', 'back' } }
  end
  if manage then
    return { { 'A Add a bot', 'add' }, { 'X Remove all', 'all' }, { esc('Close'), 'close' } }
  end
  return { { esc('Close'), 'close' } }
end

function on_draw_hud(ui)
  if not open then return end
  local list, foot = lines(), keys()
  local w = ui.text_width(string.rep('M', COLUMNS)) + 12
  local rm_w = ui.text_width('Remove') + 8
  local has_rm = manage and view == 'list' and #bots > 0
  if has_rm then w = w + rm_w + 4 end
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
      ui.button(x + w - rm_w - 6, ty - 1, rm_w, LINE_H, 'Remove', { id = l[3] })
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
