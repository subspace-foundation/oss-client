-- example.hud-panels: the HUD slots API (lua-client-api 0.18.0) in one small
-- pack, to copy from.
--
-- Two panels at the top right, the client's own boxes: your kills and deaths
-- in this arena, and the flags in the arena by who holds them. The player can
-- move, resize, hide and reset them in the client's HUD layout editor, like
-- the game's own parts, so the pack draws each one where `ui.slot` says,
-- every frame.
--
-- It also asks to draw the energy number itself, coloured by how much is
-- left. The player, a pack the zone requires or the player's HUD
-- style can have that slot instead; `on_hud_slot` says when it is ours.

local PACK = 'example.hud-panels'
local KILLS, DEATHS = 0, 0
local OWN_ENERGY = false

-- The panels' slot names are `<pack id>:<name>`.
local SCORE = PACK .. ':score'
local FLAGS = PACK .. ':flags'

function on_load()
  -- Two boxed panels stacked at the top right, below the energy number and
  -- the status lines; the client keeps them clear of the rest of the HUD
  -- where it can. The player can resize the flags panel, within these limits.
  oss.hud_panel('score', {
    w = 120, h = 36,
    place = { anchor = 'tr', dx = -8, dy = 96 },
    frame = 'box',
  })
  oss.hud_panel('flags', {
    w = 120, h = 36, min_w = 90, max_w = 240, min_h = 36, max_h = 60,
    place = { anchor = 'tr', dx = -8, dy = 136 },
    frame = 'box',
  })
  -- `true` when the slot is ours now. Otherwise the request stays, and
  -- `on_hud_slot` says if the slot comes to us later.
  OWN_ENERGY = oss.hud_take('energy_number', { draw = 'own' })
end

---@param name string
---@param ev oss.HudSlotEvent
function on_hud_slot(name, ev)
  if name == 'energy_number' then
    OWN_ENERGY = ev.kind == 'got'
  end
end

function on_arena_enter()
  KILLS, DEATHS = 0, 0
end

---@param ev oss.KillEvent
function on_kill(ev)
  local me = oss.me()
  if not me then return end
  if ev.killer.pid == me.pid and ev.killed.pid ~= me.pid then
    KILLS = KILLS + 1
  end
  if ev.killed.pid == me.pid then
    DEATHS = DEATHS + 1
  end
end

-- Flags held by your team, by other teams, and by nobody.
local function flag_counts()
  local me = oss.me()
  local ours, theirs, free = 0, 0, 0
  for _, f in ipairs(oss.flags()) do
    if f.freq == nil then
      free = free + 1
    elseif me and f.freq == me.freq then
      ours = ours + 1
    else
      theirs = theirs + 1
    end
  end
  return ours, theirs, free
end

-- A panel's slot, or nil when it is hidden: draw nothing then.
---@param ui oss.Draw
---@param name string
local function shown(ui, name)
  local s = ui.slot(name)
  if s and s.shown then return s end
end

---@param ui oss.Draw
function on_draw_hud(ui)
  -- Inside each panel's rect, clear of the box's 2-unit border.
  local s = shown(ui, SCORE)
  if s then
    ui.text(s.x + 8, s.y + 6, 'Kills  ' .. KILLS, { color = 'green' })
    ui.text(s.x + 8, s.y + 20, 'Deaths ' .. DEATHS, { color = 'red' })
  end

  local f = shown(ui, FLAGS)
  if f then
    local ours, theirs, free = flag_counts()
    ui.text(f.x + 8, f.y + 6, 'Flags: ' .. ours .. ' ours', { color = 'yellow' })
    ui.text(f.x + 8, f.y + 20, theirs .. ' theirs, ' .. free .. ' free')
  end

  -- The energy number, drawn only while the slot is ours and shown, and
  -- only inside its rect.
  if OWN_ENERGY then
    local e = ui.slot('energy_number')
    local me = oss.me()
    if e and e.shown and e.by == 'you' and me and me.energy then
      local color = me.energy < 300 and 'red' or 'yellow'
      ui.text(e.x + e.w, e.y, tostring(me.energy), { color = color, align = 'right' })
    end
  end
end
