-- Must FAIL the language server check: scripts/luals-check.sh expects a
-- problem on exactly the lines with a `bad:` comment and on no other, so a
-- check that finds nothing (stubs not loaded, settings ignored), or misses
-- part of it, fails the job instead of passing it.
--
-- The hooks' parameters are typed here with `---@param`. Without it the
-- language server takes a hook parameter's type from the stubs' definition
-- of the same global only on some runs (it has two definitions to choose
-- from and no fixed order), and the drawing lines below were then not
-- checked at all.

---@param ui oss.Draw
function on_draw_hud(ui)
  ui.circle(10, 10, 5) -- bad: no such drawing function
  ui.text(0, 0, 'x', { align = 7 }) -- bad: align is a string
  local s = ui.slot(7) -- bad: a slot's name is a string
  if s then ui.text(s.x, s.y, s.owner) end -- bad: no such field
end

---@param name string
---@param ev oss.HudSlotEvent
function on_hud_slot(name, ev)
  print(name, ev.reason) -- bad: no such field
  oss.hud_take('radar', { draw = 1 }) -- bad: draw is a string
  oss.hud_release(42) -- bad: a name is a string
  oss.hud_panel('flags', { w = '96', h = 24, place = { anchor = 'tr' } }) -- bad: w is a number
end

function on_load()
  oss.sond('sounds/ping.wav') -- bad: misspelt
  osss.send('x') -- bad: no such global
end
