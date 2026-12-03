-- example.voice-menu: the Voice Menu pack from the client pack API page.
-- A key opens the menu, a digit or a click asks the zone for a clip, and the
-- zone's PLAY message plays it.
--
-- The page's example binds F3. A client refuses a key the player uses for
-- flying or weapons, and F3 fires rockets in the default key table, so this
-- falls back to the first free key of F8, F9 and F10.
local OPEN, N = false, 3
local MSG_REQ, MSG_PLAY = 0x01, 0x02
local CLIPS = { 'sounds/clip1.wav', 'sounds/clip2.wav', 'sounds/clip3.wav' }
local KEY

function on_load()
  for _, k in ipairs({ 'F3', 'F8', 'F9', 'F10' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  print('Voice Menu: ' .. (KEY and ('press ' .. KEY) or 'no free key to open it'))
end

local function request(id)
  if id >= 1 and id <= N then oss.send(string.char(MSG_REQ, id)) end
end

function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == KEY and ev.down then
    OPEN = not OPEN
  elseif OPEN and ev.kind == 'key' and ev.down and ev.key >= '1' and ev.key <= '3' then
    request(tonumber(ev.key))
  elseif ev.kind == 'click' and ev.id and ev.id:find('^clip:') then
    request(tonumber(ev.id:sub(6)))
  end
end

function on_draw_hud(ui)
  if not OPEN then return end
  ui.panel(20, 80, 240, 120, { title = 'Voice' })
  for i = 1, N do
    ui.button(28, 88 + i * 28, 200, 24, i .. '  clip ' .. i, { id = 'clip:' .. i })
  end
end

function on_ext(payload)
  if #payload >= 2 and payload:byte(1) == MSG_PLAY then
    local clip = CLIPS[payload:byte(2)]
    if clip then oss.sound(clip, 1.0) end
  end
end
