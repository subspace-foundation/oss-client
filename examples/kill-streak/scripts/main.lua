-- example.kill-streak: counts kills without dying, from on_kill alone.
-- Your second, third and later kills in a row show a banner and play a
-- rising tone. Ending someone else's streak of 3 or more says so. Anyone
-- typing !streak in public or team chat shows the arena's current streaks
-- for a few seconds (on_chat).
local STREAK = {}   -- pid -> kills since that player last died
local NAMES = {}    -- pid -> name, for the streak table
local BANNER, BANNER_LEFT = nil, 0
local TABLE_LEFT = 0
local CLOCK = 0

local function banner(text, secs)
  BANNER, BANNER_LEFT = text, secs or 3
end

local function my_pid()
  local me = oss.me()
  return me and me.pid
end

local function streak_name(n)
  if n == 2 then return 'Double kill!' end
  if n == 3 then return 'Triple kill!' end
  return n .. ' kills in a row!'
end

function on_kill(ev)
  local killer, killed = ev.killer, ev.killed
  NAMES[killer.pid] = killer.name
  NAMES[killed.pid] = killed.name
  local ended = STREAK[killed.pid] or 0
  STREAK[killed.pid] = 0
  if killer.pid == killed.pid then
    return
  end
  local n = (STREAK[killer.pid] or 0) + 1
  STREAK[killer.pid] = n
  local me = my_pid()
  if me and killer.pid == me then
    if ended >= 3 then
      banner('You ended ' .. (killed.name or '?') .. "'s streak of " .. ended)
    elseif n >= 2 then
      banner(streak_name(n))
    end
    if n >= 2 then
      oss.sound('sounds/streak' .. math.min(n, 4) .. '.wav')
    end
  elseif me and killed.pid == me and ended >= 2 then
    banner('Your streak of ' .. ended .. ' is over', 2)
  end
end

function on_chat(ev)
  if (ev.kind == 'public' or ev.kind == 'team') and ev.text:lower() == '!streak' then
    TABLE_LEFT = 5
  end
end

function on_arena_enter()
  STREAK, NAMES = {}, {}
end

function on_tick(dt)
  CLOCK = CLOCK + dt
  BANNER_LEFT = math.max(0, BANNER_LEFT - dt)
  TABLE_LEFT = math.max(0, TABLE_LEFT - dt)
end

-- The players on a streak of 2 or more, longest first.
local function leaders()
  local list = {}
  for pid, n in pairs(STREAK) do
    if n >= 2 then
      list[#list + 1] = { name = NAMES[pid] or ('#' .. pid), n = n }
    end
  end
  table.sort(list, function(a, b) return a.n > b.n or (a.n == b.n and a.name < b.name) end)
  return list
end

function on_draw_hud(ui)
  if BANNER_LEFT > 0 and BANNER then
    local w = #BANNER * 8 + 24
    ui.panel(math.floor((ui.width - w) / 2), 96, w, 28)
    ui.text(math.floor((ui.width - #BANNER * 8) / 2), 106, BANNER)
  end
  if TABLE_LEFT > 0 then
    local list = leaders()
    local rows = math.min(#list, 8)
    local x = 16
    ui.panel(x, 140, 200, 24 + math.max(rows, 1) * 14, { title = 'Streaks' })
    if rows == 0 then
      ui.text(x + 8, 160, 'Nobody is on a streak')
    end
    for i = 1, rows do
      ui.text(x + 8, 146 + i * 14, list[i].name .. '  ' .. list[i].n)
    end
  end
end
