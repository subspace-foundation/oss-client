-- Must FAIL the language server check: scripts/luals-check.sh expects
-- problems here, so a check that finds nothing (stubs not loaded, settings
-- ignored) fails the job instead of passing it.

function on_draw_hud(ui)
  ui.circle(10, 10, 5) -- no such drawing function
  ui.text(0, 0, 'x', { align = 7 }) -- align is a string
end

function on_load()
  oss.sond('sounds/ping.wav') -- misspelt
  osss.send('x') -- no such global
end
