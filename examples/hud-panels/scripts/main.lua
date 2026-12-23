-- example.hud-panels: the HUD slots API (lua-client-api 0.18.0) in one small
-- pack, to copy from.
--
-- Two panels at the top right, the client's own boxes: your kills and deaths
-- in this arena, and the flags in the arena by who holds them. The player can
-- move, resize, hide and reset them in the client's HUD layout editor, like
-- the game's own parts, so the pack draws each one where `ui.slot` says,
-- every frame, and measures its text to keep it inside.
--
-- It also asks to draw the energy number itself, coloured by how much is
-- left. It may not get that slot: the player may have pinned it or turned
-- "Let packs change my HUD" off, a pack the zone requires, the player's HUD
-- style or a pack that loads earlier may have it, or the zone's HUD_POLICY
-- may keep packs off it. `on_hud_slot` says when it is ours.

local PACK = 'example.hud-panels'
local KILLS, DEATHS = 0, 0
local OWN_ENERGY = false

-- The panels' slot names are `<pack id>:<name>`.
local SCORE = PACK .. ':score'
local FLAGS = PACK .. ':flags'

-- Text is 12 units tall; the box's border is 2 units inside the rect.
local PAD, LINE = 8, 14

function on_load()
  -- Two boxed panels stacked at the top right, below the energy number and
  -- the status lines; the client keeps them clear of the rest of the HUD
  -- where it can. The player can make them wider, and the flags panel
  -- taller, within these limits.
  oss.hud_panel('score', {
    w = 112, h = 36, min_w = 96, max_w = 200,
    place = { anchor = 'tr', dx = -8, dy = 96 },
    frame = 'box',
  })
  oss.hud_panel('flags', {
    w = 112, h = 50, min_w = 96, max_w = 200, max_h = 80,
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
---@return oss.HudSlot?
local function shown(ui, name)
  local s = ui.slot(name)
  if s and s.shown then return s end
end

-- Line `n` of a panel: the label on the left and the value on the right,
-- each drawn only if it fits inside the panel.
---@param ui oss.Draw
---@param s oss.HudSlot
---@param n integer
---@param label string
---@param value integer
---@param color oss.Color?
local function line(ui, s, n, label, value, color)
  local y = s.y + 6 + (n - 1) * LINE
  if y + 12 > s.y + s.h - 2 then return end
  local inner = s.w - 2 * PAD
  local v = tostring(value)
  local vw = ui.text_width(v)
  if vw > inner then return end
  if ui.text_width(label) + PAD + vw <= inner then
    ui.text(s.x + PAD, y, label, { color = color })
  end
  ui.text(s.x + s.w - PAD, y, v, { color = color, align = 'right' })
end

---@param ui oss.Draw
function on_draw_hud(ui)
  local s = shown(ui, SCORE)
  if s then
    line(ui, s, 1, 'Kills', KILLS, 'green')
    line(ui, s, 2, 'Deaths', DEATHS, 'red')
  end

  local f = shown(ui, FLAGS)
  if f then
    local ours, theirs, free = flag_counts()
    line(ui, f, 1, 'Ours', ours, 'yellow')
    line(ui, f, 2, 'Theirs', theirs)
    line(ui, f, 3, 'Free', free)
  end

  -- The energy number, drawn only while the slot is ours and shown, and
  -- only inside its rect.
  if OWN_ENERGY then
    local e = ui.slot('energy_number')
    local me = oss.me()
    if e and e.shown and e.by == 'you' and me and me.energy then
      local v = tostring(me.energy)
      if ui.text_width(v) <= e.w and e.h >= 12 then
        local color = me.energy < 300 and 'red' or 'yellow'
        ui.text(e.x + e.w, e.y, v, { color = color, align = 'right' })
      end
    end
  end
end
