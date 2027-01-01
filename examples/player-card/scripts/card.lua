-- What the player card pack draws: one small window beside the selected
-- ship, or at the right edge of the screen when the ship is only on the
-- radar. Every size comes from `ui.text_width`, never from a font's glyph
-- width. Names, titles and game types are drawn as plain text.
local card = {}

local LH, BH, PAD, GAP, CHROME = 16, 18, 8, 6, 28
local MIN_W = 180

local NONE = {
  not_here = 'Not in this arena.',
  hidden = 'This pilot keeps their card hidden.',
  rate = 'Asked too often: Refresh in a moment.',
}

-- A count the zone could not fit in 16 bits is sent as 65535.
local function count(n)
  return n >= 0xFFFF and '65535+' or tostring(n)
end

local function stat_line(row)
  local parts = {
    row.rating and ('rating ' .. row.rating) or 'unrated',
    count(row.wins) .. '-' .. count(row.losses),
    count(row.matches) .. ' played',
  }
  if row.rank then parts[#parts + 1] = '#' .. count(row.rank) end
  return row.game_type .. ': ' .. table.concat(parts, ', ')
end

-- `words` joined with ", " into lines no wider than `max`, for the titles.
local function wrap(ui, words, max)
  local out, cur = {}, nil
  for _, w in ipairs(words) do
    local try = cur and (cur .. ', ' .. w) or w
    if cur and ui.text_width(try) > max then
      out[#out + 1] = cur .. ','
      cur = w
    else
      cur = try
    end
  end
  out[#out + 1] = cur
  return out
end

-- The selected player as the game shows them, or nil.
local function shown(pid)
  for _, p in ipairs(oss.visible_players()) do
    if p.pid == pid then return p end
  end
end

-- The card's title, lines and buttons, built before drawing so the window
-- can be sized to them.
-- `name` is the one PM and Add friend use (nil when it can't be used) and
-- `own` whether the card is the player's own.
local function content(ui, S, name, own)
  local a = S.answer
  local lines, buttons = {}, {}
  local function line(text, color) lines[#lines + 1] = { text = text, color = color or 'white' } end
  local title = name
  local room = ui.width - 8 - 2 * PAD
  if not a then
    line('Asking the zone...')
  elseif a.msg == 'card' then
    title = a.name
    if #a.titles > 0 then
      for _, l in ipairs(wrap(ui, a.titles, room)) do line(l, 'yellow') end
    end
    if #a.stats == 0 then line('No games played yet.') end
    for _, row in ipairs(a.stats) do line(stat_line(row)) end
    if own then
      line('This is your card.', 'green')
      -- The zone's hidden flag counts only with its own flag (the page).
      if a.own and a.hidden then line('Hidden from others: ?card on shows it.', 'red') end
    end
  else
    line(NONE[a.reason], a.reason == 'rate' and 'red' or 'white')
  end
  if S.note then line(S.note, 'green') end
  if name and not own then
    buttons[#buttons + 1] = { 'PM', 'card_pm' }
    local friend = S.friends[name:lower()]
    buttons[#buttons + 1] = { friend and 'Unfriend' or 'Add friend', 'card_friend' }
  end
  buttons[#buttons + 1] = { 'Refresh', 'card_refresh' }
  title = title or 'Player'
  if name and S.friends[name:lower()] and not own then title = title .. ' (friend)' end
  return title, lines, buttons
end

function card.draw(ui, S, name, own)
  local player = shown(S.pid)
  local title, lines, buttons = content(ui, S, name, own)

  local w = math.max(MIN_W, ui.text_width(title) + 48)
  for _, l in ipairs(lines) do w = math.max(w, ui.text_width(l.text) + 2 * PAD) end
  local bw = 0
  for _, b in ipairs(buttons) do bw = bw + ui.text_width(b[1]) + 16 + GAP end
  w = math.min(math.max(w, bw - GAP + 2 * PAD), ui.width - 8)
  local h = math.min(CHROME + PAD + #lines * LH + GAP + BH + PAD, ui.height - 8)

  -- Beside the ship's name when the ship is on screen; else at the right.
  local x, y = ui.width - w - 8, (ui.height - h) / 2
  local label = player and player.on_screen and player.label
  if label then
    x = label.x + label.w + 12
    if x + w > ui.width - 4 then x = label.x - w - 12 end
    y = label.y - h / 2
  end
  x = math.max(4, math.min(x, ui.width - w - 4))
  y = math.max(4, math.min(y, ui.height - h - 4))

  local cx, cy, cw = ui.window('card', x, y, w, h, { title = title, closable = true })
  if not cx then return end
  local tx = cx + PAD
  for i, l in ipairs(lines) do
    ui.text(tx, cy + PAD / 2 + (i - 1) * LH, l.text, { color = l.color })
  end
  local by = cy + PAD / 2 + #lines * LH + GAP
  local bx = tx
  for _, b in ipairs(buttons) do
    local width = ui.text_width(b[1]) + 16
    if bx + width > cx + cw then break end
    ui.button(bx, by, width, BH, b[1], { id = b[2] })
    bx = bx + width + GAP
  end
end

return card
