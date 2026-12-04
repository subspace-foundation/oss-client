-- example.zone-commands: the zone's commands in a panel on a key (the first
-- free of F10, F9 and F8), from oss.commands(). Digits or clicks pick a
-- category, then a command, to read its full help. It only shows commands:
-- running one is still the player's own ?name line in chat, where Tab
-- completes the name.
--
-- A pack cannot read typed letters (every key that types belongs to the
-- chat line), so the list is browsed by category and page rather than
-- searched here. Searching by name is the chat line's: type ? and the start
-- of a name.
local KEY
local OPEN = false
local VIEW = 'categories' -- 'categories', 'list' or 'help'
local CAT -- the category shown, '' for commands with none, nil for all
local PAGE = 1
local PICK -- the command whose help is shown
local ROWS = 8
local WIDTH = 52 -- characters on a row

function on_load()
  for _, k in ipairs({ 'F10', 'F9', 'F8' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  print('Zone Commands: ' .. (KEY and ('press ' .. KEY) or 'no free key to open it'))
end

-- The byte just past the first n characters of s, or nil if s is no longer
-- than that. The zone's text is UTF-8: a character starts at every byte that
-- is not a continuation byte (0x80-0xBF).
local function past(s, n)
  local chars = 0
  for i = 1, #s do
    local b = s:byte(i)
    if b < 0x80 or b >= 0xC0 then
      chars = chars + 1
      if chars == n + 1 then return i end
    end
  end
  return nil
end

local function cut(s)
  local at = past(s, WIDTH - 3)
  if at and past(s, WIDTH) then
    return s:sub(1, at - 1) .. '...'
  end
  return s
end

-- The categories in the list, in name order, with how many each holds.
local function categories(list)
  local counts, names = {}, {}
  for _, c in ipairs(list) do
    if not counts[c.category] then
      counts[c.category] = 0
      table.insert(names, c.category)
    end
    counts[c.category] = counts[c.category] + 1
  end
  table.sort(names)
  return names, counts
end

-- The commands in the category shown.
local function shown(list)
  if CAT == nil then
    return list
  end
  local out = {}
  for _, c in ipairs(list) do
    if c.category == CAT then
      table.insert(out, c)
    end
  end
  return out
end

-- What row `n` (1-8) of the current view leads to.
local function choose(n)
  local list = oss.commands()
  if VIEW == 'categories' then
    local names = categories(list)
    if n == 1 then
      CAT = nil
    elseif names[n - 1] ~= nil then
      CAT = names[n - 1]
    else
      return
    end
    VIEW, PAGE = 'list', 1
  elseif VIEW == 'list' then
    local c = shown(list)[(PAGE - 1) * ROWS + n]
    if c then
      PICK, VIEW = c.name, 'help'
    end
  end
end

-- 9 goes back a view; 0 turns the page.
local function back()
  if VIEW == 'help' then
    VIEW = 'list'
  elseif VIEW == 'list' then
    VIEW = 'categories'
  else
    OPEN = false
  end
end

local function next_page()
  if VIEW == 'list' then
    local pages = math.max(1, math.ceil(#shown(oss.commands()) / ROWS))
    PAGE = PAGE % pages + 1
  end
end

function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == KEY and ev.down then
    OPEN = not OPEN
    VIEW, PAGE = 'categories', 1
  elseif OPEN and ev.kind == 'key' and ev.down then
    local d = tonumber(ev.key)
    if d == 9 then
      back()
    elseif d == 0 then
      next_page()
    elseif d then
      choose(d)
    end
  elseif OPEN and ev.kind == 'click' and ev.id then
    if ev.id == 'back' then
      back()
    elseif ev.id == 'page' then
      next_page()
    elseif ev.id:find('^row:') then
      choose(tonumber(ev.id:sub(5)))
    end
  end
end

-- A new list from the zone: keep the view if it still makes sense.
function on_commands()
  local list = oss.commands()
  if VIEW == 'help' then
    local found = false
    for _, c in ipairs(list) do
      if c.name == PICK then found = true end
    end
    if not found then VIEW = 'list' end
  end
  local pages = math.max(1, math.ceil(#shown(list) / ROWS))
  if PAGE > pages then PAGE = 1 end
end

local function usage(c)
  return '?' .. c.name .. (c.args ~= '' and (' ' .. c.args) or '')
end

-- Text broken into rows at most WIDTH characters long, on spaces where it can.
local function wrap(text)
  local rows = {}
  for line in (text .. '\n'):gmatch('(.-)\n') do
    local limit = past(line, WIDTH)
    while limit do
      local at = line:sub(1, limit - 1):match('.*() ') or limit
      table.insert(rows, line:sub(1, at - 1))
      line = line:sub(at):gsub('^ ', '')
      limit = past(line, WIDTH)
    end
    table.insert(rows, line)
  end
  return rows
end

function on_draw_hud(ui)
  if not OPEN then return end
  local list = oss.commands()
  local w, h = 440, 300
  local x, y = math.floor((ui.width - w) / 2), 60
  ui.panel(x, y, w, h, { title = 'Zone Commands (' .. #list .. ')' })
  local row = y + 24
  local function line(text)
    ui.text(x + 10, row, text)
    row = row + 16
  end
  if #list == 0 then
    line('The zone has sent no commands.')
    line('A zone that supports command discovery lists')
    line('them here once you are in an arena.')
  elseif VIEW == 'categories' then
    local names, counts = categories(list)
    ui.button(x + 8, row - 4, w - 16, 20, '1  All (' .. #list .. ')', { id = 'row:1' })
    row = row + 22
    for i, name in ipairs(names) do
      if i > ROWS - 1 then break end
      local label = (name == '' and 'Other' or name) .. ' (' .. counts[name] .. ')'
      ui.button(x + 8, row - 4, w - 16, 20, (i + 1) .. '  ' .. cut(label), { id = 'row:' .. (i + 1) })
      row = row + 22
    end
  elseif VIEW == 'list' then
    local cmds = shown(list)
    local pages = math.max(1, math.ceil(#cmds / ROWS))
    line((CAT == nil and 'All' or (CAT == '' and 'Other' or CAT)) .. ', page ' .. PAGE .. ' of ' .. pages)
    for i = 1, ROWS do
      local c = cmds[(PAGE - 1) * ROWS + i]
      if not c then break end
      ui.button(x + 8, row - 4, w - 16, 24, i .. '  ' .. cut(usage(c) .. '  ' .. c.summary), { id = 'row:' .. i })
      row = row + 26
    end
  else
    for _, c in ipairs(list) do
      if c.name == PICK then
        line(cut(usage(c)))
        line(cut(c.summary))
        local how = table.concat(c.targets, ', '):gsub('none', 'public')
        line('Sent: ' .. how)
        row = row + 4
        for _, r in ipairs(wrap(c.help)) do
          if row > y + h - 44 then break end
          line(r)
        end
      end
    end
  end
  ui.button(x + 8, y + h - 28, 100, 20, '9  Back', { id = 'back' })
  if VIEW == 'list' then
    ui.button(x + w - 108, y + h - 28, 100, 20, '0  Next page', { id = 'page' })
  end
end
