-- foundation.voice-menu: quick voice lines from the keyboard.
--
-- V opens the menu (when the chat line is empty); letters walk it: V G H
-- says "Hi!" to everyone, V D B "Defend the base!" to the team. Backspace
-- goes up a level, Esc closes it, and four idle seconds close it too. At
-- the top, a digit picks the voice. The phrases are the pack's phrase table
-- (assets/voice/phrases.txt, spec page voice-menu); the zone sends the line
-- as the player's own chat, so everyone reads it, and clients holding the
-- pack play its clip. A message that starts with v still types: a key that
-- leads nowhere in the menu (a letter with no line or menu, a space, a
-- punctuation mark) hands everything typed since V to the chat line. Only
-- a word whose letters spell a whole line's keys says that line.

local SAY_REQ, NACK, SAY = 0x04, 0x03, 0x05
local PHRASES = 'assets/voice/phrases.txt'
local LINE_H = 12

local menus, phrases, voices = {}, {}, {} -- by code; voices in file order
local order = {} -- every menu and phrase code, in file order
local open, path = false, ''
local typed = '' -- every key since the menu opened, as the chat line would have it
local key -- the menu key we hold
local voice = 1
local clock = 0
local silenced_until, notice, notice_until = 0, nil, 0

local function split(line)
  local f = {}
  for field in (line .. '\t'):gmatch('([^\t]*)\t') do f[#f + 1] = field end
  return f
end

local function load_table()
  local text = oss.read(PHRASES)
  if not text then
    print('Voice Menu: no ' .. PHRASES .. ' in the pack')
    return
  end
  -- Line by line with a plain find: the sandbox keeps patterns to short
  -- subjects, and the table is longer than that.
  local at = 1
  while at <= #text do
    local nl = text:find('\n', at, true) or (#text + 1)
    local line = text:sub(at, nl - 1):gsub('\r$', '')
    at = nl + 1
    if line:sub(1, 1) ~= '#' and line:find('[^ ]') then
      local f = split(line)
      if f[1] == 'voice' and #f == 3 then
        voices[#voices + 1] = { id = tonumber(f[2]), name = f[3] }
      elseif f[1] == 'menu' and #f == 3 then
        menus[f[2]] = f[3]
        order[#order + 1] = f[2]
      elseif f[1] == 'say' and #f == 5 then
        phrases[f[2]] = { scope = f[3], label = f[4] }
        order[#order + 1] = f[2]
      end
    end
  end
end

local function has_voice(id)
  for _, v in ipairs(voices) do
    if v.id == id then return v end
  end
end

function on_load()
  load_table()
  local saved = oss.load('voice')
  if type(saved) == 'number' and has_voice(saved) then
    voice = saved
  elseif voices[1] then
    voice = voices[1].id
  end
  for _, k in ipairs({ 'V', 'F8', 'F9', 'F10' }) do
    if oss.bind_menu_key(k) then
      key = k
      break
    end
  end
  print('Voice Menu: ' .. (key and ('press ' .. key) or 'no free key to open it'))
end

local function close()
  open, path, typed = false, '', ''
  oss.release_keys()
end

-- The player was writing a message: give the chat line what they typed.
local function hand_back(text)
  open, path, typed = false, '', ''
  oss.chat_input(text)
end

local function say(code)
  oss.send(string.char(SAY_REQ, voice, #code) .. code)
end

-- The menu key (with no menu open) opens the menu and takes the letters.
local function open_menu()
  if oss.capture_keys() then
    open, path = true, ''
    typed = #key == 1 and key:lower() or ''
  end
end

local function letter(l)
  local code = path .. l
  if phrases[code] then
    close()
    say(code)
  elseif menus[code] then
    path = code
    typed = typed .. l
  elseif #key == 1 then
    -- Not a voice line: the player was typing a message.
    hand_back(typed .. l)
  end
end

function on_ui_event(ev)
  if ev.kind == 'release' then
    -- A space or a punctuation mark: the player is writing, and that key
    -- follows what we hand back.
    if ev.reason == 'typing' and open and typed ~= '' then
      hand_back(typed)
    end
    open, path, typed = false, '', ''
    return
  end
  if ev.kind ~= 'key' or not ev.down then return end
  if not open then
    if ev.key == key then open_menu() end
    return
  end
  local k = ev.key
  if k == 'Esc' then
    open, path, typed = false, '', ''
  elseif k == 'Backspace' then
    if path == '' then
      close()
    else
      path = path:sub(1, -2)
      typed = typed:sub(1, -2)
    end
  elseif k:match('^%u$') then
    letter(k:lower())
  elseif k:match('^%d$') then
    local v = path == '' and has_voice(tonumber(k))
    if v then
      voice = v.id
      oss.save('voice', voice)
      typed = typed .. k
    elseif #key == 1 then
      hand_back(typed .. k)
    end
  end
end

function on_ext(payload)
  local t = payload:byte(1)
  if t == SAY and #payload >= 6 then
    local v, n = payload:byte(5), payload:byte(6)
    local code = payload:sub(7, 6 + n)
    if #code == n then
      oss.sound('sounds/voice' .. v .. '/' .. code .. '.wav', 1.0)
    end
  elseif t == NACK and #payload >= 2 then
    local reason = payload:byte(2)
    if reason == 4 and #payload >= 4 then
      silenced_until = clock + payload:byte(3) + payload:byte(4) * 256
    elseif reason == 5 then
      notice, notice_until = 'Voice lines are off here.', clock + 3
    end
  end
end

function on_tick(dt)
  clock = clock + dt
end

-- Who hears the lines at this level, once a menu is chosen.
local function audience()
  if path == '' then return '' end
  for _, code in ipairs(order) do
    local p = phrases[code]
    if p and code:sub(1, #path) == path then
      return p.scope == 'team' and '  (team)' or '  (everyone)'
    end
  end
  return ''
end

-- The rows of the open menu: { colour, text }.
local function rows()
  local head = (key and #key == 1) and key or 'V'
  for i = 1, #path do head = head .. ' ' .. path:sub(i, i):upper() end
  local out = { { 'yellow', head .. audience() } }
  -- This level's sub-menus first, then its lines, each in table order.
  for pass = 1, 2 do
    for _, code in ipairs(order) do
      if #code == #path + 1 and code:sub(1, #path) == path then
        local l = code:sub(-1):upper()
        if pass == 1 and menus[code] then
          out[#out + 1] = { 'white', l .. '  ' .. menus[code] .. ' >' }
        elseif pass == 2 and phrases[code] then
          out[#out + 1] = { 'white', l .. '  ' .. phrases[code].label }
        end
      end
    end
  end
  if path == '' and #voices > 1 then
    local v = has_voice(voice)
    out[#out + 1] = { 'green', '1-' .. #voices .. '  Voice: ' .. (v and v.name or '?') }
  end
  local left = silenced_until - clock
  if left > 0 then
    out[#out + 1] = { 'yellow', 'Silenced - ' .. math.ceil(left) .. 's' }
  end
  return out
end

-- A box at the left, above the chat log.
local function box(ui, list)
  local w = 0
  for _, r in ipairs(list) do w = math.max(w, ui.text_width(r[2])) end
  local h = #list * LINE_H + 4
  w = w + 8
  local x, top = 8, math.max(4, ui.height - 120 - h)
  ui.panel(x, top, w, h)
  for i, r in ipairs(list) do
    ui.text(x + 4, top + 2 + (i - 1) * LINE_H, r[2], { color = r[1] })
  end
end

function on_draw_hud(ui)
  if open then
    box(ui, rows())
  elseif notice and clock < notice_until then
    box(ui, { { 'yellow', notice } })
  end
end
