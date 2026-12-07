-- foundation.control-deck: a showcase of pack widgets (API 2).
--
-- A window, "Control Deck", sets up a small HUD of your own:
-- * a reticle round your ship, which turns slowly, with your callsign over it;
-- * a compass strip at the top of the screen that turns with your ship;
-- * a speed bar under your ship.
--
-- The window has every kind of widget: toggles turn each part on and off,
-- sliders set the reticle's size and the glow, a list picks the colour
-- theme, a text field sets the callsign, and buttons save and reset. The
-- player can drag the window, collapse it to its title bar and close it.
-- The pack holds every value and draws the widgets with it; what is saved
-- with `oss.save` comes back next time. A key (the first free of F9, F10
-- and F11) opens and closes the window.

local FONT = 'assets/fonts/display.png'
local ADV = 11

local THEMES = {
  { name = 'Neon', main = '#5ef2ff', accent = '#ff5fa8' },
  { name = 'Ember', main = '#ffa04d', accent = '#ffe066' },
  { name = 'Mint', main = '#7dffb2', accent = '#5ec8ff' },
  { name = 'Violet', main = '#b48cff', accent = '#ff8ce0' },
  { name = 'Mono', main = '#f0f0f0', accent = '#9aa6d0' },
}

local DEFAULTS = {
  reticle = true, compass = true, speed = true, size = 1, glow = 0.6, theme = 1,
  callsign = '',
}

local S = {}                -- the settings, as the window shows them
local OPEN = true
local COLLAPSED = false
local KEY
local SAVED_AT              -- when Save was last pressed, for its flash

local function load_settings()
  for k, v in pairs(DEFAULTS) do S[k] = v end
  local function bool(k)
    local v = oss.load(k)
    if v ~= nil then S[k] = v == 1 end
  end
  bool('reticle')
  bool('compass')
  bool('speed')
  S.size = tonumber(oss.load('size')) or S.size
  S.glow = tonumber(oss.load('glow')) or S.glow
  local t = tonumber(oss.load('theme'))
  if t and THEMES[t] then S.theme = t end
  S.callsign = oss.load('callsign') or S.callsign
end

local function save_settings()
  oss.save('reticle', S.reticle and 1 or 0)
  oss.save('compass', S.compass and 1 or 0)
  oss.save('speed', S.speed and 1 or 0)
  oss.save('size', S.size)
  oss.save('glow', S.glow)
  oss.save('theme', S.theme)
  oss.save('callsign', S.callsign)
end

function on_load()
  load_settings()
  for _, k in ipairs({ 'F9', 'F10', 'F11' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  print('Control Deck: ' .. (KEY and (KEY .. ' opens and closes the window') or 'no free key'))
end

local CLOCK = 0
function on_tick(dt)
  CLOCK = CLOCK + dt
end

function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == KEY and ev.down then
    OPEN = not OPEN
  elseif ev.kind == 'close' and ev.id == 'deck' then
    OPEN = false
  elseif ev.kind == 'collapse' and ev.id == 'deck' then
    COLLAPSED = ev.value
  elseif ev.kind == 'change' then
    if ev.id == 'reticle' or ev.id == 'compass' or ev.id == 'speed' then
      S[ev.id] = ev.value
    elseif ev.id == 'size' or ev.id == 'glow' then
      S[ev.id] = ev.value
    elseif ev.id == 'callsign' then
      S.callsign = ev.value
    end
  elseif ev.kind == 'submit' and ev.id == 'callsign' then
    S.callsign = ev.value
  elseif ev.kind == 'pick' and ev.id == 'theme' then
    S.theme = ev.index
  elseif ev.kind == 'click' and ev.id == 'save' then
    save_settings()
    SAVED_AT = CLOCK
  elseif ev.kind == 'click' and ev.id == 'reset' then
    for k, v in pairs(DEFAULTS) do S[k] = v end
  end
end

local function font(extra)
  local o = { font = FONT, font_advance = ADV }
  for k, v in pairs(extra or {}) do o[k] = v end
  return o
end

local function theme()
  return THEMES[S.theme] or THEMES[1]
end

-- The window and its widgets, laid out by the sizes they return.
local function deck(ui)
  if not OPEN then return end
  local t = theme()
  local x, y, w = ui.window('deck', 40, 150, 290, 360, {
    title = 'Control Deck', draggable = true, closable = true, collapsible = true,
    collapsed = COLLAPSED, color = t.main,
  })
  if not x then return end
  local pad = 10
  local cx, cy, cw = x + pad, y + pad, w - 2 * pad
  ui.text(cx, cy, 'SHOW', font({ color = t.accent, scale = 0.75, pivot = { 0, 0 } }))
  cy = cy + 14
  for _, item in ipairs({ { 'reticle', 'Reticle' }, { 'compass', 'Compass' }, { 'speed', 'Speed bar' } }) do
    local _, h = ui.toggle(item[1], cx, cy, item[2], S[item[1]], { color = t.main })
    cy = cy + h + 4
  end
  cy = cy + 4
  ui.text(cx, cy, 'RETICLE SIZE', font({ color = t.accent, scale = 0.75, pivot = { 0, 0 } }))
  local _, h = ui.slider('size', cx + 120, cy - 2, cw - 120, S.size, {
    min = 0.6, max = 1.6, step = 0.05, color = t.main,
  })
  cy = cy + math.max(h, 14) + 6
  ui.text(cx, cy, 'GLOW', font({ color = t.accent, scale = 0.75, pivot = { 0, 0 } }))
  _, h = ui.slider('glow', cx + 120, cy - 2, cw - 120, S.glow, { min = 0, max = 1, color = t.main })
  cy = cy + math.max(h, 14) + 8
  ui.text(cx, cy, 'CALLSIGN', font({ color = t.accent, scale = 0.75, pivot = { 0, 0 } }))
  cy = cy + 14
  _, h = ui.input('callsign', cx, cy, cw, S.callsign, {
    max = 16, placeholder = 'Type a callsign', color = t.main,
  })
  cy = cy + h + 8
  ui.text(cx, cy, 'THEME', font({ color = t.accent, scale = 0.75, pivot = { 0, 0 } }))
  cy = cy + 14
  local rows = {}
  for i, th in ipairs(THEMES) do
    rows[i] = { text = th.name, color = th.main }
  end
  local list_h = math.min(5, #rows) * 16 + 4
  ui.list('theme', cx, cy, cw, list_h, rows, { selected = S.theme, color = t.main })
  cy = cy + list_h + 8
  local bw = math.floor((cw - 8) / 2)
  ui.button(cx, cy, bw, 22, 'Save', { id = 'save' })
  ui.button(cx + bw + 8, cy, bw, 22, 'Reset', { id = 'reset' })
  if SAVED_AT and CLOCK - SAVED_AT < 1.5 then
    ui.text(cx + bw / 2, cy - 14, 'SAVED', font({
      align = 'center', color = t.accent, scale = 0.75, key = 'saved' .. SAVED_AT,
      ease = 0.3, from = { y = cy, alpha = 0 },
    }))
  end
end

local function reticle(ui, me, sx, sy)
  local t = theme()
  local size = 72 * S.size
  ui.image('assets/img/glow.png', sx - size, sy - size, size * 2, size * 2, {
    tint = t.main, blend = 'add', alpha = 0.35 * S.glow, key = 'rglow',
  })
  ui.image('assets/img/reticle.png', sx - size / 2, sy - size / 2, size, size, {
    tint = t.main, blend = 'add', alpha = 0.85, key = 'reticle', spin = 0.6,
  })
  ui.image('assets/img/reticle.png', sx - size * 0.35, sy - size * 0.35, size * 0.7, size * 0.7, {
    tint = t.accent, blend = 'add', alpha = 0.5, key = 'reticle2', spin = -1.1,
  })
  local name = S.callsign ~= '' and S.callsign or (me.name or '')
  ui.text(sx, sy - size / 2 - 22, name:upper(), font({
    align = 'center', color = t.main, key = 'call', ease = 0.2,
  }))
end

local function compass(ui, me)
  local t = theme()
  local cx = math.floor(ui.width / 2)
  local y = 92
  local w = 360
  ui.rect(cx - w / 2, y, w, 26, { fill = true, color = '#0a1020b0' })
  ui.rect(cx - w / 2, y + 25, w, 1, { fill = true, color = t.main, alpha = 0.6 })
  -- Rotation 0 points up (north); each of the 40 steps is 9 degrees.
  local heading = (me.rotation or 0) * 9
  local marks = { [0] = 'N', [90] = 'E', [180] = 'S', [270] = 'W' }
  for d = 0, 345, 15 do
    local off = ((d - heading + 540) % 360) - 180
    local x = cx + off * 2
    if math.abs(off) < 85 then
      local fade = 1 - math.abs(off) / 85
      if marks[d] then
        ui.text(x, y + 6, marks[d], font({ align = 'center', color = d == 0 and t.accent or t.main, alpha = fade }))
      else
        ui.rect(x, y + (d % 45 == 0 and 8 or 13), 1, d % 45 == 0 and 12 or 7, {
          fill = true, color = t.main, alpha = fade,
        })
      end
    end
  end
  ui.image('assets/img/arrow.png', cx - 6, y + 27, 12, 12, { tint = t.accent })
  ui.text(cx, y - 14, string.format('%03d', heading), font({ align = 'center', color = t.main, scale = 0.75 }))
end

local function speed(ui, me, sx, sy)
  local t = theme()
  local v = math.sqrt((me.vx or 0) ^ 2 + (me.vy or 0) ^ 2)
  local f = math.min(1, v / 600)
  local w = 90
  local y = sy + 72 * S.size / 2 + 12
  ui.rect(sx - w / 2, y, w, 6, { fill = true, color = '#0a1020c0' })
  ui.image('assets/img/bar.png', sx - w / 2, y, math.max(2, w * f), 6, {
    tint = f > 0.8 and t.accent or t.main, key = 'speed', ease = 0.15,
  })
  ui.text(sx, y + 9, math.floor(v) .. '', font({ align = 'center', color = t.main, scale = 0.75 }))
end

function on_draw_hud(ui)
  local me = oss.me()
  if me and me.x and me.ship and me.ship < 8 and me.alive ~= false then
    local sx, sy = ui.from_world(me.x, me.y)
    if S.reticle then reticle(ui, me, sx, sy) end
    if S.speed then speed(ui, me, sx, sy) end
    if S.compass then compass(ui, me) end
  end
  deck(ui)
end
