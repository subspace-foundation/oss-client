-- The HUD, which every style shares, and the window in the chosen style
-- (`S.style`): `view_classic.lua` or `view_modern.lua`.
local kit = require('kit')
local styles = { classic = require('view_classic'), modern = require('view_modern') }
local view = {}
local signed, credits, signed_credits = kit.signed, kit.credits, kit.signed_credits
view.styles = styles
view.NAMES = { classic = 'Classic', modern = 'Modern' }

-- `ui.ref(name)` (lua-client-api 0.16.0): where a part of the client's own
-- HUD is, or nil where the client hasn't it or doesn't say. It is newer
-- than the editor stubs, so it is read by name.
local REF = 'ref'
local function ref(ui, name)
  local f = ui[REF]
  if type(f) ~= 'function' then return nil end
  local ok, x, y = pcall(f, name)
  if ok and type(x) == 'number' and type(y) == 'number' then return x, y end
  return nil
end

-- Where the credits hang from: the radar's right edge, and just above the
-- line of text over the radar. Read each run, since the HUD moves.
-- A client with `ui.ref` (lua-client-api 0.16.0) says where that text is;
-- otherwise it is where the client draws it: the radar is a square
-- `floor(width / 24) * 4` across, 6 in from the bottom right corner, with
-- its text line 16 above it.
local function above_radar(ui)
  local top
  local _, y = ref(ui, 'radar_text')
  if y then top = y end
  top = top or ui.height - math.floor(ui.width / 24) * 4 - 6 - 16
  return ui.width - 6, top - 4
end

-- The client's weapon and toggle column down the right edge (guns, bombs,
-- stealth, cloak, x-radar, antiwarp): its left edge and its bottom. From
-- `ui.ref("weapons_bottom")` where the client has it; otherwise as the
-- client lays it out: 26 wide, six rows of 25 from its top.
local function weapon_column(ui)
  local x, y = ref(ui, 'weapons_bottom')
  if x then return x, y end
  local top = math.floor(ui.height * 0.57 + 1 - 100) - 20
  return ui.width - 26, top + 6 * 25
end

-- Where the credits line sits, by the look's `credits_at`: the place it
-- hangs from, `x, y`, how it aligns there, and which way the lines after it
-- (a reward, a notice) stack, -1 up or 1 down. From `ui.ref` where the
-- client has it; otherwise from the client's own layout (`game/hud.rs`).
local function anchor(ui, at)
  if at == 'top_right' then
    -- Under the energy number at the top right, 24 high.
    return ui.width - 4, 28, 'right', 1
  elseif at == 'under_energy' then
    local x, y = ref(ui, 'energy_below')
    if x then return x, y + 4, 'center', 1 end
    -- The energy bar's frame is 28 high, centred at the top.
    return ui.width / 2, 32, 'center', 1
  end
  -- Above the radar: on the line over the text above it, at its right edge.
  local right, base = above_radar(ui)
  return right, base + 4 - 14, 'right', -1
end

-- The HUD, quiet: no panels. The credits are one line of the client's own
-- text ("1,000 cr"), where the look puts it; a trade's change, a reward and
-- a notice sit beside it and fade.
local function quiet(ui, S)
  local look = S.look or {}
  local inv = S.inventory
  local L = kit.canvas(ui, 0, 0, 1)
  local x0, y0, align, dir = anchor(ui, look.credits_at)
  local column_x, column_bottom = weapon_column(ui)
  -- Line n from the credits (0), and its x: clear of the weapon column on
  -- the right where a right-aligned line is beside it.
  local function line(n)
    local y = y0 + dir * 14 * n
    local x = x0
    if align == 'right' and y < column_bottom + 2 and y + 12 > column_bottom - 150 then
      x = math.min(x, column_x - 4)
    end
    return x, y
  end
  if look.credits_at ~= 'off' then
    local x, y = line(0)
    local text = (inv and credits(inv.money) or '---') .. ' cr'
    L.text(x, y, text, 1, 'white', 300, {
      align = align, key = 'wallet' .. (S.money_serial or 0), ease = 0.4, from = { alpha = 0.25 },
    })
    if S.money_delta then
      -- Beside the number: left of it, or right of it when it is centred.
      local width = ui.text_width(text)
      local dx = align == 'right' and -(width + 10) or width / 2 + 10
      L.text(x + dx, y, signed(S.money_delta), 1, S.money_delta > 0 and 'green' or 'red', 80, {
        align = align == 'right' and 'right' or 'left',
        key = 'delta' .. S.money_serial, alpha = 0, ease = 1.35, from = { alpha = 1 },
      })
    end
    -- A reward in credits rises from them and fades out over 1.5 s.
    local toast = S.toast
    if toast and toast.money ~= 0 then
      local parts = { signed_credits(toast.money) .. ' cr' }
      if toast.label then parts[2] = toast.label end
      local x2, y2 = line(1)
      L.text(x2, y2, table.concat(parts, '  '), 1, toast.money > 0 and 'yellow' or 'red', 300, {
        align = align, key = 'reward' .. toast.serial, alpha = 0, ease = 1.5, from = { alpha = 1, y = y },
      })
    end
  end
  -- A notice, with the window closed: two quiet lines, fading at the end.
  if S.notice and not S.open and look.notices ~= false then
    local alpha = S.fading and 0 or 1
    local first = look.credits_at == 'off' and 0 or 2
    local nx, ny = line(dir < 0 and first + 1 or first)
    L.text(nx, ny, S.notice, 1, S.error and 'red' or 'green', 300, {
      align = align, key = 'notice' .. S.notice_serial, alpha = alpha, ease = 0.5,
    })
    if S.detail then
      local dx, dy = line(dir < 0 and first or first + 1)
      L.text(dx, dy, S.detail, 1, 'white', 300, {
        align = align, key = 'detail' .. S.notice_serial, alpha = alpha, ease = 0.5,
      })
    end
  end
  -- No letter was free for the shop's menu key: then, and only then, a
  -- quiet Shop button, just past the credits line.
  if not S.keys.open and not S.open then
    local bx, by = line(look.credits_at == 'off' and 0 or 1)
    if align == 'center' then bx = bx - 28 elseif align == 'right' then bx = bx - 56 end
    ui.button(bx, by - 1, 56, 14, 'Shop', { id = 'open' })
  end
end

-- The client's item column (bursts, repels, decoys, thors, bricks, rockets,
-- portals) down the left edge: its bottom right corner. From
-- `ui.ref("specials_bottom")` where the client has it; otherwise as the
-- client lays it out: 26 wide, seven rows of 25 from its top.
local function item_column(ui)
  local x, y = ref(ui, 'specials_bottom')
  if x then return x, y end
  local top = math.floor(ui.height * 0.57 + 1 - 100) - 20
  return 26, top + 7 * 25
end

-- The hull's abilities, one row each, continuing the client's item column
-- under its own items; a click uses one. Where the client has item rows
-- (lua-client-api 0.20.0), they are its own: its item frame and count tab,
-- following the column wherever the player puts it, and dimmed with the
-- seconds left while an ability cools down. Otherwise a look-alike: the
-- item's picture in an outline, its count, and the seconds left, drawn only
-- while the client draws its item column, so not while the player is dead
-- or spectating.
local ITEM_ROW = 'item_row'

-- Whether the player is in a ship and alive (`oss.me()`), so the client's
-- item column is on the HUD.
local function flying()
  local me = oss.me and oss.me()
  return me ~= nil and me.ship < 8 and me.alive ~= false
end
local function ability_rows(ui, S)
  local inv = S.inventory
  local abilities = inv and inv.ready and inv.counts and inv.abilities
  if not abilities then return end
  local item_row = ui[ITEM_ROW]
  if type(item_row) ~= 'function' and not flying() then return end
  local right, bottom = item_column(ui)
  for i, item in ipairs(abilities) do
    local count = math.min(inv.counts[item.item_id] or 0, 9999)
    local deadline = S.cooldowns[item.item_id]
    local left = deadline and (deadline - S.clock) / 100
    if not (left and left > 0) then left = nil end
    local id = 'use:' .. item.item_id
    if type(item_row) == 'function' then
      item_row(kit.icon(item), { count = count, cooldown = left, id = id })
    else
      local x, y = right - 26, bottom + (i - 1) * 25
      if y + 24 > ui.height then return end
      local cell = kit.art(item)
      local alpha = left and 0.5 or 1
      ui.rect(x, y, 26, 24, { color = '#9aafad' })
      if cell then
        ui.image('assets/equipment.png', x + 3, y + 2, 20, 20, { src = { cell * 128, 0, 128, 128 }, alpha = alpha })
      end
      local tab = left and tostring(math.ceil(left)) or tostring(count)
      ui.text(x + 28, y + 6, tab, { color = left and 'yellow' or 'white' })
      ui.button(x, y, 26, 24, '', { id = id, alpha = 0 })
    end
  end
end

function view.draw(ui, S)
  quiet(ui, S)
  ability_rows(ui, S)
  if not S.open then return end
  local style = styles[S.style] or styles.classic
  S.pages = style.pages
  -- The player's choice of style, offered while the zone doesn't lock it.
  style.draw(ui, S, not S.style_locked and ('Style: ' .. view.NAMES[S.style]) or nil)
end

return view
