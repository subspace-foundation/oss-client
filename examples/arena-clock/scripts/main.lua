-- example.arena-clock: a HUD panel with the time spent in this arena and how
-- many other players are in view. A key (the first free of F9, F10 and F11)
-- hides and shows it. A zone offers it as optional, so a player can also turn
-- the whole pack off in the Packs menu (Esc, then P).
local KEY
local SHOWN = true
local ARENA
local SECONDS = 0

function on_load()
  for _, k in ipairs({ 'F9', 'F10', 'F11' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  print('Arena Clock: ' .. (KEY and (KEY .. ' hides and shows it') or 'no free key, so it stays shown'))
end

function on_arena_enter(name)
  ARENA = name
  SECONDS = 0
end

function on_arena_leave()
  ARENA = nil
end

function on_tick(dt)
  SECONDS = SECONDS + dt
end

function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == KEY and ev.down then
    SHOWN = not SHOWN
  end
end

-- 754 seconds as 12:34, an hour or more as 1:02:34.
local function clock(s)
  s = math.floor(s)
  local h, m, sec = math.floor(s / 3600), math.floor(s / 60) % 60, s % 60
  if h > 0 then
    return string.format('%d:%02d:%02d', h, m, sec)
  end
  return string.format('%d:%02d', m, sec)
end

-- Players in view, not counting yourself.
local function in_view()
  local me = oss.me()
  local n = 0
  for _, p in ipairs(oss.visible_players()) do
    if not (me and p.pid == me.pid) then
      n = n + 1
    end
  end
  return n
end

function on_draw_hud(ui)
  if not SHOWN then return end
  local w, h = 150, 52
  local x = math.floor((ui.width - w) / 2)
  ui.panel(x, 36, w, h, { title = ARENA or 'Arena Clock' })
  ui.text(x + 8, 52, 'Here ' .. clock(SECONDS))
  ui.text(x + 8, 68, in_view() .. ' in view')
end
