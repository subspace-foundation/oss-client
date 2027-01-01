-- What the player card pack draws: one small window of a fixed width, at
-- the right edge of the screen until the player drags it somewhere else.
-- The pack always asks for the same place, so the client keeps the one the
-- player dropped it at, in each zone, across selections and restarts, and the card
-- doesn't jump about as its contents change. Lines wrap to the card's
-- width; only its height follows them. Every size comes from
-- `ui.text_width`, never from a font's glyph width. Names, titles and game
-- types are drawn as plain text.
local card = {}

local LH, BH, PAD, GAP, CHROME = 16, 18, 8, 6, 28
-- The card's width, whatever it shows: a usual stat row fits on one line,
-- and a 20-character name with "(friend)" in the title.
local W = 320

local NONE = {
  not_here = 'Not in this arena.',
  hidden = 'This pilot keeps their card hidden.',
  rate = 'Asked too often: Refresh in a moment.',
}

-- A count the zone could not fit in 16 bits is sent as 65535.
local function count(n)
  return n >= 0xFFFF and '65535+' or tostring(n)
end

-- A stat row as the parts of one line, to be joined with ", ".
local function stat_parts(row)
  local parts = {
    row.game_type .. ': ' .. (row.rating and ('rating ' .. row.rating) or 'unrated'),
    count(row.wins) .. '-' .. count(row.losses),
    count(row.matches) .. ' played',
  }
  if row.rank then parts[#parts + 1] = '#' .. count(row.rank) end
  return parts
end

-- `parts` joined with `sep` into lines no wider than `max`, breaking only
-- between parts (a part wider than `max` gets a line of its own). A line
-- broken after a part keeps the separator's comma, so a line that more
-- parts follow keeps room for it.
local function wrap(ui, parts, sep, max)
  local out, cur = {}, nil
  local tail = sep:gsub(' $', '')
  for i, p in ipairs(parts) do
    local try = cur and (cur .. sep .. p) or p
    local room_for = i < #parts and tail or ''
    if cur and ui.text_width(try .. room_for) > max then
      out[#out + 1] = cur .. tail
      cur = p
    else
      cur = try
    end
  end
  out[#out + 1] = cur
  return out
end

-- The words of a short sentence, for wrapping a message line.
local function words(text)
  local out = {}
  for w in text:gmatch('%S+') do out[#out + 1] = w end
  return out
end

-- The card's title, lines and buttons, built before drawing so the window
-- can be sized to them.
-- `name` is the one PM and Add friend use (nil when it can't be used),
-- `own` whether the card is the player's own, and `pm` whether the name can
-- start a private message.
local function content(ui, S, name, own, pm)
  local a = S.answer
  local lines, buttons = {}, {}
  local room = math.min(W, ui.width - 8) - 2 * PAD
  local function add(l, color) lines[#lines + 1] = { text = l, color = color or 'white' } end
  -- A line of the pack's own words, wrapped at spaces.
  local function line(text, color)
    for _, l in ipairs(wrap(ui, words(text), ' ', room)) do add(l, color) end
  end
  local title = name
  if not a then
    line('Asking the zone...')
  elseif a.msg == 'card' then
    title = a.name
    if #a.titles > 0 then
      for _, l in ipairs(wrap(ui, a.titles, ', ', room)) do add(l, 'yellow') end
    end
    if #a.stats == 0 then line('No games played yet.') end
    for _, row in ipairs(a.stats) do
      for _, l in ipairs(wrap(ui, stat_parts(row), ', ', room)) do add(l) end
    end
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
    if pm then buttons[#buttons + 1] = { 'PM', 'card_pm' } end
    local friend = S.friends[name:lower()]
    buttons[#buttons + 1] = { friend and 'Unfriend' or 'Add friend', 'card_friend' }
  end
  buttons[#buttons + 1] = { 'Refresh', 'card_refresh' }
  title = title or 'Player'
  if name and S.friends[name:lower()] and not own then title = title .. ' (friend)' end
  return title, lines, buttons
end

-- The default place's top, as a share of the HUD's height: below the top
-- right, clear of the radar at the bottom.
local TOP = 0.3

-- Whole pixels, so the place asked for is the same every frame.
local function place(ui)
  return math.max(4, math.floor(ui.width - W - 8)), math.floor(ui.height * TOP)
end

function card.draw(ui, S, name, own, pm)
  local title, lines, buttons = content(ui, S, name, own, pm)

  local w = math.min(W, ui.width - 8)
  local h = math.min(CHROME + PAD + #lines * LH + GAP + BH + PAD, ui.height - 8)

  -- Always the same place: the client draws the window where the player
  -- dropped it instead, and keeps it on screen, while the pack asks for
  -- this one. Resizing the game's window while it runs moves the right
  -- edge, so the pack asks for a new place and the client forgets the drop.
  local x, y = place(ui)
  local cx, cy, cw = ui.window('card', x, y, w, h,
    { title = title, closable = true, draggable = true })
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
