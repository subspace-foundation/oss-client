-- Calls the whole client pack API once, so the language server check in CI
-- (the `luals` job) sees every stub used the way the spec describes it.
-- Not a pack: it is never loaded by a client.
--
-- The hooks' parameters are typed with `---@param`, so their calls are
-- checked on every run: without it the language server takes their types
-- from the stubs' definitions of the hooks only on some runs.

local log = {}

function on_load()
  local bound = oss.bind_key('F8') or oss.bind_key('F9')
  log[#log + 1] = tostring(bound)
  oss.save('runs', (oss.load('runs') or 0) + 1)
  oss.save('note', nil)
  local id = timer.every(1000, function()
    oss.send(string.char(1))
  end)
  timer.after(50, function()
    timer.cancel(id)
  end)
end

function on_unload() log = {} end

---@param name string
function on_arena_enter(name) log[#log + 1] = name end

function on_arena_leave() log[#log + 1] = oss.arena_name() or '' end

---@param dt number
function on_tick(dt)
  local me = oss.me()
  if me and me.alive then
    log[#log + 1] = me.name .. me.ship .. me.freq .. me.pid .. me.x .. me.y .. dt
      .. tostring(me.rotation) .. tostring(me.energy) .. tostring(me.bounty)
      .. tostring(me.vx) .. tostring(me.vy)
  end
  for _, p in ipairs(oss.visible_players()) do
    if oss.is_wall(p.x, p.y) then log[#log + 1] = p.name .. p.pid .. p.ship .. p.freq end
  end
  for _, c in ipairs(oss.commands()) do
    log[#log + 1] = c.name .. c.args .. c.summary .. c.category .. c.help .. c.targets[1]
  end
end

---@param g oss.Draw
function on_draw_world(g)
  local x, y = g.from_world(10, 20)
  g.line(x, y, x + 16, y, { color = 'green' })
end

---@param ui oss.Draw
function on_draw_hud(ui)
  local w = ui.text_width('Hello')
  ui.panel(10, 10, w + 20, 60, { title = 'Check' })
  ui.text(ui.width / 2, 20, 'Hello', { color = 'yellow', align = 'center' })
  ui.button(20, 40, 80, 16, 'Go', { id = 'go' })
  ui.image('images/arrow.png', 0, 0)
  ui.image('images/arrow.png', 0, 0, 16, 16)
  ui.rect(0, 0, ui.width, ui.height * ui.scale, { color = 'red', fill = true })
  local hx, hy = ui.from_world(8192, 8192)
  ui.line(0, 0, hx, hy)
end

---@param ev oss.UiEvent
function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == 'F8' and ev.down then
    oss.sound('sounds/ping.wav')
    oss.sound('sounds/ping.wav', 0.5, 100, 200)
  elseif ev.kind == 'click' and ev.id == 'go' then
    oss.send('go')
  end
end

---@param payload string
function on_ext(payload) log[#log + 1] = payload end

---@param ev oss.KillEvent
function on_kill(ev)
  log[#log + 1] = ev.killer.name .. ev.killed.pid .. ev.bounty .. ev.flags
    .. ev.killer.ship .. ev.killed.freq
end

---@param ev oss.ChatEvent
function on_chat(ev)
  local from = ev.from and ev.from.name or ''
  if ev.kind == 'public' or ev.kind == 'arena' then log[#log + 1] = from .. ev.text end
end

function on_commands() log[#log + 1] = #oss.commands() end
