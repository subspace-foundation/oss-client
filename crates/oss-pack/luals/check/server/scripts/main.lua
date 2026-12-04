-- Calls the whole server module API once, so the language server check in
-- CI (the `luals` job) sees every stub used the way the spec describes it.
-- Not a module: no server loads it.

local MSG = 1

on('player.enter', function(p)
  server.message(p.pid, 'Welcome, ' .. p.name .. ' (' .. p.ship .. '/' .. p.freq .. ')')
end)

on('player.leave', function(p)
  store.set('last', p.name)
end)

on('ext.data', function(p, payload)
  if payload:byte(1) == MSG then server.send('arena', string.char(MSG, p.pid % 256)) end
  server.send(p.pid, payload)
end)

on('player.kill', function(killer, killed, bounty, flags)
  server.arena_message(killer.name .. ' got ' .. killed.name .. ' for ' .. bounty .. '/' .. flags)
end)

on('chat.message', function(p, kind, text, freq)
  if kind == 'team' and freq then store.set('team' .. freq, p.name .. ': ' .. text) end
end)

on('ship_change.request', function(p, ship)
  return not (ship == 8 and store.get('locked') == p.name)
end)

on('freq_change.request', function(p, freq)
  if freq > 1 then return false end
  return nil
end)

on('module.unload', function()
  for _, p in ipairs(server.players()) do server.message(p.pid, 'Reloading') end
end)

timer.every(60000, function() store.set('tick', tostring(#server.players())) end)
