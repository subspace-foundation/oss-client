-- foundation.compact-hud: a HUD style, and a starting point for one.
--
-- A style says where every piece of the HUD goes (the [[hud_slot]] tables of
-- manifest.toml) and draws the places it draws itself. This one fills every
-- place the layout offers (draft H3) and draws one of them: the energy bar, as
-- a row of segments with its number under it, in the slot's own rect.
--
-- The layout is not in this client yet, so nothing calls on_hud_slot: every
-- slot is held until it does, and the tests call the hook directly to check the
-- fall-back. See examples/README.md, "How to make a HUD style".

-- The energy a stock ship holds, in the points `oss.me()` counts. A ship that
-- has bought energy upgrades holds more, up to the zone's maximum; `oss.me()`
-- does not carry the ship's own maximum yet, so the bar reads full above it.
local MAX_ENERGY = 1000

-- The bar: how many segments it is made of, and the height of the bar and of
-- the number's row under it. The slot's rect is the band the client's gauge
-- occupies, and the number sits under the bar inside it. `GAP` is the space
-- between two segments, half of it at each end of the row.
local SEGMENTS = 24
local BAR_H = 6
local NUM_H = 12
local GAP = 2

-- Every slot this style holds, until the layout gives one to another pack.
local held = {
  radar = true,
  chat = true,
  items = true,
  weapons = true,
  stat_box = true,
  energy = true,
  energy_bar = true,
}

-- Said once, so a pack that takes the radar back and loses it again does not
-- say it a second time.
local SAID = false

-- The layout gives a slot to this style or to another pack: `ev.slot` names
-- it, `ev.held` says whether this style holds it now, and `ev.by` names the
-- pack that holds it when this one does not.
function on_hud_slot(ev)
  held[ev.slot] = ev.held
  if ev.slot == 'radar' and not ev.held and not SAID then
    SAID = true
    -- A pack cannot post to chat from here (`oss.chat_input` only works while
    -- it handles the player's own key or click), so this goes to the pack's
    -- log: the Packs menu's Console page, or `--pack-watch`.
    print('Compact HUD: ' .. (ev.by or 'another pack') .. ' holds the radar; this style draws none.')
  end
end

-- The energy bar's slot: its centre x, the y under it, and half its width.
-- `ui.ref` is newer than the editor stubs, so it is read by name, and without
-- it the place this client draws the bar is used.
local function bar_rect(ui)
  local cx, y, half
  local ref = ui.ref
  if type(ref) == 'function' then
    local ok, rx, ry, rh = pcall(ref, 'energy_below')
    if ok and type(rx) == 'number' and type(ry) == 'number' then
      cx, y = rx, ry
      if type(rh) == 'number' and rh > 0 then half = rh end
    end
  end
  if not cx then cx, y = math.floor(ui.width / 2), 28 end
  if not half then
    half = math.max(120, math.min(240, math.floor(ui.width / 2) - 170))
  end
  return cx, y, half
end

function on_draw_hud(ui)
  if not held.energy_bar then return end
  local me = oss.me()
  local energy = me and me.energy or 0
  local frac = math.max(0, math.min(1, energy / MAX_ENERGY))
  local cx, y, half = bar_rect(ui)
  local w = half * 2
  local seg = w / SEGMENTS
  local x0 = cx - w / 2
  local top = y - BAR_H - NUM_H
  local lit = math.floor(frac * SEGMENTS)
  local level = frac > 0.5 and 'green' or frac > 0.25 and 'yellow' or 'red'
  for i = 0, SEGMENTS - 1 do
    ui.rect(x0 + i * seg + GAP / 2, top, seg - GAP, BAR_H, {
      color = i < lit and level or '#2A2A32',
      fill = true,
    })
  end
  ui.text(cx, top + BAR_H + 2, tostring(math.floor(energy)), {
    color = 'white',
    align = 'center',
  })
end