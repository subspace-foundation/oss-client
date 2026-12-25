-- foundation.compact-hud: a HUD style, and a starting point for one.
--
-- A style says where the pieces of the HUD go and draws the ones it draws
-- itself, with the HUD slots API (lua-client-api 0.18.0). This one gathers
-- the HUD into the corners and along the bottom:
--
--   * the radar at the bottom left, with the chat above it;
--   * the items and the weapons as two rows along the bottom, weapons on top;
--   * the player list at the top right, the energy number beside it, and
--     the status lines and timed effects under the list;
--   * the energy bar at the top centre, drawn by the style itself: a row of
--     segments with the number under it, inside the slot's rect.
--
-- Where a slot goes can depend on another slot's size (the chat sits on the
-- radar, which the player can resize), so those places are worked out from
-- `ui.slot` as the HUD is drawn, and asked for again only when one changes.
--
-- The player always comes first: a slot they pin is theirs, and
-- `on_hud_slot` says when the style loses one or gets it back. See
-- examples/README.md, "How to make a HUD style".

-- The request last made, as text, per slot, so a slot is asked for again
-- only when its request changes.
local asked = {}

-- Losing the radar is said once a run.
local said_radar = false

-- The most energy seen since the ship last changed: a fresh ship starts
-- full, so this is its maximum.
local peak = 0
local ship = nil

-- The bar: segments and the gap between two of them, the bar's height, and
-- the space kept between the style's slots and the screen's edges.
local SEGMENTS = 20
local GAP = 2
local BAR_H = 8
local MARGIN = 4

-- Why a slot is not the style's, in words, for the log.
local WHO = {
  player = 'you pinned it',
  player_off = '"Let packs change my HUD" is off',
  zone_pack = 'a pack the zone requires has it',
  style = 'your HUD style has it',
  earlier = 'a pack that loads earlier has it',
  zone_rule = 'the zone keeps packs off it',
}

-- What the style does when a slot goes: only the radar is said, since the
-- player may look for it in this style's corner. Losing the energy bar
-- needs nothing more: `bar` draws only while `ui.slot` says the bar is the
-- style's. With no
-- `why`, there are no slots to have (`oss-pack run`, or a client without
-- the HUD slots API), and there is nothing to say.
---@param name string
---@param why string?
local function lost(name, why)
  if name == 'radar' and why and not said_radar then
    said_radar = true
    -- A style cannot write in chat (it has no `oss.chat_input`), so this
    -- goes to the pack's log: the Packs menu's Console page.
    print('Compact HUD: the radar is not in this style\'s corner: '
      .. (WHO[why] or why) .. '.')
  end
end

-- Asks for a slot; when the answer is no, says why as for a loss.
---@param name string
---@param how oss.HudTake
local function take(name, how)
  local ok, why = oss.hud_take(name, how)
  if not ok then lost(name, why) end
end

-- Asks for `name` with `how`, unless that is already the request.
---@param name string
---@param how oss.HudTake
local function ask(name, how)
  local p, size = how.place, how.size
  local key = string.format('%s %s %d %d %s %s', how.draw or 'classic',
    p and p.anchor or '-', p and p.dx or 0, p and p.dy or 0,
    size and size.half or '-', tostring(how.row))
  if asked[name] == key then return end
  asked[name] = key
  take(name, how)
end

-- A look anchor at the top right, `dx` in from the right and `dy` down.
local function top_right(dx, dy)
  return { anchor = 'tr', dx = -dx, dy = dy }
end

function on_load()
  -- The bar is the style's to draw; the client draws nothing there while
  -- the style has it. The other slots the client draws, where the style
  -- puts them.
  ask('energy_bar', { draw = 'own' })
  ask('radar', { place = { anchor = 'bl', dx = MARGIN, dy = -MARGIN } })
  ask('items', { place = { anchor = 'bc', dy = -MARGIN }, row = true })
  ask('stat_box', { place = top_right(MARGIN, MARGIN) })
end

---@param name string
---@param ev oss.HudSlotEvent
function on_hud_slot(name, ev)
  if ev.kind == 'lost' then lost(name, ev.why) end
end

-- The energy bar's least half width: the slot's own least.
local BAR_HALF_MIN = 80

-- Whether the style has `slot` where it put it: shown, and its own. A slot
-- the player pinned, or another pack holds, may be anywhere (the classic
-- column, the top of the screen), so nothing is placed against it.
---@param slot oss.HudSlot?
---@return boolean
local function mine(slot)
  return slot ~= nil and slot.shown and slot.by == 'you'
end

-- The places that hang off another slot: the chat on the radar, the weapons
-- on the items, the energy number beside the player list, and the status
-- lines and the effects under the list. Each follows the other slot only
-- while that one is the style's (`mine`); otherwise it takes the corner or
-- the bottom edge itself.
---@param ui oss.Draw
local function follow(ui)
  local items = ui.slot('items')
  local over = MARGIN
  if items and mine(items) then over = ui.height - items.y + MARGIN end
  ask('weapons', { place = { anchor = 'bc', dy = -over }, row = true })

  -- The chat sits on the radar while the radar is in this style's corner,
  -- above the line of text over it too (the clock and the map square, at
  -- `ui.ref('radar_text')`). It also stays above the two rows, since a
  -- long chat line runs past the chat's own width: so when another owner
  -- has moved the radar away, the chat moves down only that far. Rows the
  -- style does not hold are not its rows, and do not move the chat.
  local top = ui.height
  local radar = ui.slot('radar')
  if radar and mine(radar) then
    top = radar.y
    local _, text_y = ui.ref('radar_text')
    if text_y and text_y < top then top = text_y end
  end
  for _, row in ipairs({ ui.slot('items'), ui.slot('weapons') }) do
    if mine(row) and row.y < top then top = row.y end
  end
  ask('chat', { place = { anchor = 'bl', dx = MARGIN, dy = -(ui.height - top + MARGIN) } })

  -- The bar stays centred, and its half width is the room the top right
  -- leaves it, at most the slot's 240. Beside the list, the number takes
  -- some of that room; where what is left is less than the bar's least, as
  -- on a narrow screen, the number goes under the list, and the bar has
  -- the room up to the list.
  local list = ui.slot('stat_box')
  local number = ui.slot('energy_number')
  local left, below = MARGIN, MARGIN
  if list and mine(list) then
    left = ui.width - list.x + MARGIN
    below = list.y + list.h + MARGIN
  end
  -- A number the player pinned, or another pack holds, takes no room here.
  local ours = number ~= nil and mine(number)
  local centre = math.floor(ui.width / 2)
  local beside = false
  local half = (ui.width - left) - MARGIN - centre
  if number and ours then
    local room = half - number.w
    if room >= BAR_HALF_MIN then
      beside, half = true, room
    end
  end
  half = math.max(BAR_HALF_MIN, math.min(240, half))
  if beside then
    ask('energy_number', { place = top_right(left, MARGIN) })
    -- With the list somewhere else, the number has the corner, and the
    -- lines below go under it.
    if number and ours then below = math.max(below, MARGIN + number.h + MARGIN) end
  else
    ask('energy_number', { place = top_right(MARGIN, below) })
    if number and ours then below = below + number.h + MARGIN end
  end
  ask('energy_bar', { draw = 'own', size = { half = half } })
  ask('status', { place = top_right(MARGIN, below) })
  local status = ui.slot('status')
  if status and mine(status) then below = status.y + status.h + MARGIN end
  ask('effects', { place = top_right(MARGIN, below) })
end

-- The energy bar, inside the slot's rect: `SEGMENTS` segments lit up to
-- the energy, green over half, yellow over a quarter and red under, and
-- the number under them when the rect has room for it.
---@param ui oss.Draw
local function bar(ui)
  local s = ui.slot('energy_bar')
  if not (s and mine(s)) then return end
  local me = oss.me()
  if not (me and me.energy) then return end
  -- A new ship, or a death, starts the count again: the energy after
  -- respawning is the ship's full energy.
  if me.ship ~= ship or me.alive == false then ship, peak = me.ship, 0 end
  peak = math.max(peak, me.energy)
  local frac = peak > 0 and math.min(1, me.energy / peak) or 0

  local seg = math.floor(s.w / SEGMENTS)
  if seg <= GAP then return end
  local x0 = s.x + math.floor((s.w - seg * SEGMENTS) / 2)
  local lit = math.floor(frac * SEGMENTS + 0.5)
  local color = frac > 0.5 and 'green' or frac > 0.25 and 'yellow' or 'red'
  for i = 0, SEGMENTS - 1 do
    ui.rect(x0 + i * seg + GAP / 2, s.y + 2, seg - GAP, BAR_H, {
      color = i < lit and color or '#2A2F38',
      fill = true,
    })
  end
  if s.h >= 2 + BAR_H + 2 + 12 then
    ui.text(s.x + math.floor(s.w / 2), s.y + 2 + BAR_H + 2, tostring(me.energy), {
      color = color,
      align = 'center',
    })
  end
end

---@param ui oss.Draw
function on_draw_hud(ui)
  follow(ui)
  bar(ui)
end
