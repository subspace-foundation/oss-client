-- The pack's entry script: scripts/main.lua runs when the pack loads. Every
-- function below is optional; delete the ones the pack does not use.
local KEY

-- Once, when the pack starts.
function on_load()
  -- A key the player already uses for flying or weapons is refused, so try
  -- a few.
  for _, k in ipairs({ 'F8', 'F9', 'F10' }) do
    if oss.bind_key(k) then
      KEY = k
      break
    end
  end
  print('My pack: ' .. (KEY and ('press ' .. KEY) or 'no free key'))
end

-- A key the pack bound, or a click on one of its buttons.
function on_ui_event(ev)
  if ev.kind == 'key' and ev.key == KEY and ev.down then
    print('My pack: ' .. KEY .. ' pressed')
    -- oss.send(string.char(1)) would send the zone one byte of DATA.
  end
end

-- Bytes of DATA the zone sent this pack.
function on_ext(payload)
  print('My pack: the zone sent ' .. #payload .. ' byte(s)')
end
