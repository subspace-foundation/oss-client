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
  -- Actions (0.19.0)
  local declared = oss.action('boost', { label = 'Boost', group = 'Abilities', key = 'F10' })
  local boost_key = oss.action_key('boost')
  if not declared or boost_key == nil then oss.remove_action('boost') end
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
  -- API 2's game state.
  if me then log[#log + 1] = tostring(me.flags) end
  for _, p in ipairs(oss.visible_players()) do
    if p.on_screen and p.label then
      log[#log + 1] = tostring(p.rotation) .. p.label.x .. p.label.y .. p.label.w .. p.label.h
    end
  end
  for _, p in ipairs(oss.players()) do
    log[#log + 1] = p.pid .. p.name .. p.freq .. p.kills .. p.deaths .. p.points
  end
  for _, f in ipairs(oss.flags()) do log[#log + 1] = f.id .. f.x .. f.y .. tostring(f.freq) end
  for _, b in ipairs(oss.balls()) do log[#log + 1] = b.id .. b.x .. b.y .. tostring(b.carrier) end
  local s = oss.scores()
  for freq, score in pairs(s.teams) do log[#log + 1] = freq .. score .. tostring(s.timer) end
  local c = oss.game_clock()
  if c then log[#log + 1] = c.seconds .. tostring(c.up) .. tostring(c.running) end
  for _, t in ipairs(oss.arena_timers()) do
    log[#log + 1] = t.id .. t.label .. t.seconds .. t.total .. tostring(t.running) .. tostring(t.freq)
  end
end

---@param g oss.Draw
function on_draw_under(g)
  local x, y = g.from_world(10, 20)
  g.rect(x - 8, y - 8, 16, 16, { color = '#40c0ff60', fill = true, blend = 'add' })
  oss.burst({ x = x, y = y, count = 4, layer = 'under' })
end

---@param ev oss.GoalEvent
function on_goal(ev) log[#log + 1] = ev.freq .. tostring(ev.pid) end

---@param ev oss.FlagVictoryEvent
function on_flag_victory(ev) log[#log + 1] = ev.freq .. ev.points end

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
  -- API 2
  local iw, ih = ui.image_size('images/arrow.png')
  if iw and ih then
    ui.image('images/arrow.png', 0, 0, iw, ih, { src = { 0, 0, 8, 8 }, tint = '#ffcc00', rotate = 0.5, pivot = { 0.5, 0.5 } })
  end
  local fw = ui.text_width('42', { font = 'fonts/display.png', scale = 2 })
  ui.text(fw, 60, '42', { font = 'fonts/display.png', font_advance = 10, scale = 2, color = '#7dffb0' })
  ui.text(640, 150, 'DOUBLE KILL', { key = 'banner', ease = 0.2, from = { scale = 0.4, alpha = 0 }, blend = 'add' })
  ui.rect(0, 0, 10, 10, { fill = true, alpha = 0.5, spin = 1, pulse = { rate = 2, alpha = 0.2 }, key = 'r' })
  ui.line(0, 0, 10, 10, { width = 3, color = '#ff000080' })
  ui.panel(0, 0, 50, 50, { alpha = 0.8, scale = 1.5 })
  ui.button(0, 0, 50, 16, 'Ok', { id = 'ok', alpha = 0.9 })
  -- HUD slots (API 2)
  local bar = ui.slot('energy_bar')
  if bar and bar.shown and bar.by == 'you' then
    ui.rect(bar.x, bar.y, bar.w, bar.h, { color = 'green', fill = true })
  end
  local p = ui.slot('example.check:flags')
  if p and p.shown and p.frame == 'box' then ui.text(p.x + 4, p.y + 4, 'Flags') end
  -- Item rows (0.20.0)
  local rx, ry, rw, rh = ui.item_row('images/arrow.png', { count = 3, cooldown = 1.5, id = 'boost' })
  if rx and ry and rw and rh then ui.rect(rx, ry, rw, rh, { color = 'yellow' }) end
  ui.item_row('images/arrow.png')
end

---@param name string
---@param ev oss.HudSlotEvent
function on_hud_slot(name, ev)
  if ev.kind == 'lost' and ev.why == 'earlier' then
    log[#log + 1] = name
    local ok, why = oss.hud_take('energy_bar', { draw = 'own', size = { half = 100 } })
    oss.hud_take('items', { place = { anchor = 'bl', dx = 0, dy = -80 }, row = true, draw = 'classic' })
    oss.hud_take('chat', { size = { lines = 4, width = 320 } })
    oss.hud_take('radar', { draw = 'hidden', size = { side = 96 } })
    local added, full = oss.hud_panel('flags', {
      w = 96, h = 24, min_w = 64, min_h = 24, max_w = 200, max_h = 48,
      place = { anchor = 'tr', dx = -4, dy = 4 }, frame = 'box',
    })
    oss.hud_panel('score', { w = 80, h = 20, place = { anchor = 'tc' }, frame = 'none' })
    log[#log + 1] = tostring(ok) .. (why or '') .. tostring(added) .. (full or '')
      .. tostring(oss.hud_release('items'))
  end
end

---@param ev oss.UiEvent
function on_ui_event(ev)
  if ev.kind == 'action' and ev.id == 'boost' then
    log[#log + 1] = 'boost'
  elseif ev.kind == 'rebind' then
    log[#log + 1] = ev.id .. ' ' .. tostring(ev.key)
  elseif ev.kind == 'key' and ev.key == 'F8' and ev.down then
    oss.sound('sounds/ping.wav')
    oss.sound('sounds/ping.wav', 0.5, 100, 200)
    oss.sound('sounds/ping.wav', { volume = 0.5, x = 100, y = 200, pitch = 1.5, key = 'hum' })
    oss.stop_sound('hum')
    oss.music('sounds/theme.ogg', { volume = 0.5, loop = true, fade = 2, crossfade = 1 })
    oss.music(nil, { fade = 3 })
  elseif ev.kind == 'click' and ev.id == 'go' then
    oss.send('go')
    oss.burst({ x = 0, y = 0, count = 20, speed = { 50, 200 }, life = 0.5, color = 'yellow', blend = 'add', layer = 'world' })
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
