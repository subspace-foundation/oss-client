-- What the matchmaking pack draws: one window with the queues, the group,
-- the match card, a sub offer and the end of a match; and, while the window
-- is closed, one line at the top of the screen that opens it. Every size
-- comes from `ui.text_width` and what the widgets return, never from a
-- font's glyph width.
local view = {}

local W, LH, BH, PAD = 380, 16, 18, 10

local SHIPS = { [0] = 'Warbird', 'Javelin', 'Spider', 'Leviathan', 'Terrier', 'Weasel',
  'Lancaster', 'Shark', 'spectator' }
local PHASES = {
  arriving = 'Players arriving', ready_check = 'Ready check',
  countdown = 'Starting', playing = 'Playing',
}
local REASONS = {
  [1] = 'decided', [2] = 'the time limit ran out', [3] = 'a team forfeited', [4] = 'cancelled',
}

local function clock(secs)
  secs = math.max(0, math.floor(secs))
  if secs >= 3600 then
    return string.format('%d:%02d:%02d', math.floor(secs / 3600), math.floor(secs / 60) % 60, secs % 60)
  end
  return string.format('%d:%02d', math.floor(secs / 60), secs % 60)
end

-- Seconds left of a count the server sent `at`, or nil for none.
local function left(S, value, at, per_sec)
  if value == nil then return nil end
  return math.max(0, value / per_sec - (S.clock - at))
end

local function hold_left(S)
  local h = S.hold
  if not h or h.secs == 0 then return 0 end
  return left(S, h.secs, h.at, 1)
end

local function my_slot(m, name)
  for _, team in ipairs(m.teams) do
    for _, s in ipairs(team.slots) do
      if name and s.name == name then return team, s end
    end
  end
end

local function rating(r)
  return r and tostring(r) or '?'
end

-- The rows of the window: each a list of lines and the buttons at its
-- right, built before drawing so the window can be sized to them. In a
-- match the match card and its Ready button come first and the queues fold
-- to one line, so what the player must act on is never what gets trimmed.
local function rows(S, name)
  local out = {}
  local function row(lines, buttons, extra)
    local r = extra or {}
    r.lines, r.buttons = lines, buttons or {}
    out[#out + 1] = r
    return r
  end
  local function line(text, color) return { text = text, color = color or 'white' } end

  local function hold()
    local h = hold_left(S)
    if h > 0 then
      row({ line('You can search again in ' .. clock(h) .. '.', 'red') })
    end
  end

  local function note()
    if S.note and S.clock - S.note.at < 8 then
      row({ line(S.note.text, S.note.bad and 'red' or 'green') })
    end
  end

  local function match_card()
    local cur = S.match
    if not cur then return end
    local m = cur.m
    local t = left(S, m.ticks_left, cur.at, 100)
    row({ line('Match ' .. m.match_id .. ': ' .. m.match_type, 'green'),
      line((PHASES[m.phase] or m.phase) .. (t and (', ' .. clock(t) .. ' left') or '')) })
    local team, slot = my_slot(m, name)
    if S.version == '0.2.0' and m.phase == 'ready_check' and slot then
      if slot.ready then
        row({ line("You're ready.", 'green') }, { { 'Not ready', 'unready' } })
      else
        row({ line('Say you are ready to start.', 'yellow') }, { { 'Ready', 'ready' } })
      end
    end
    note()
    for _, tm in ipairs(m.teams) do
      local parts = { 'Freq ' .. tm.freq, 'score ' .. tm.score, 'rating ' .. rating(tm.rating) }
      if tm.win_pct then parts[#parts + 1] = tm.win_pct .. '% to win' end
      row({ line(table.concat(parts, ', '), tm == team and 'yellow' or 'blue') })
      for _, s in ipairs(tm.slots) do
        local bits = { s.name ~= '' and s.name or '(open slot)', SHIPS[s.ship] }
        if s.lives then bits[#bits + 1] = s.lives .. (s.lives == 1 and ' life' or ' lives') end
        if s.ready and m.phase ~= 'playing' then bits[#bits + 1] = 'ready' end
        if s.lagged_out then bits[#bits + 1] = 'lagged out' end
        if s.lagouts > 0 then bits[#bits + 1] = s.lagouts .. 'x lag-out' end
        if s.sub_wanted then bits[#bits + 1] = 'needs a sub' end
        bits[#bits + 1] = rating(s.rating)
        local color = (s.lagged_out or s.sub_wanted) and 'red' or 'white'
        row({ line('  ' .. table.concat(bits, '  '), color) })
      end
    end
  end

  local function offer()
    local o = S.offer
    if not o then return end
    local m = o.m
    local t = left(S, m.expires, o.at, 100)
    row({ line('A ' .. m.match_type .. ' match needs a substitute on freq ' .. m.freq, 'green'),
      line((m.ship and ('in a ' .. SHIPS[m.ship]) or 'in any ship')
        .. (t and ('. ' .. clock(t) .. ' to take it') or '') .. '.') },
      { { 'Take it', 'sub' } })
  end

  local function ended()
    local e = S.ended
    if not e then return end
    local m = e.m
    local how
    if m.winner then
      how = 'freq ' .. m.winner .. ' won'
      local r = REASONS[m.reason]
      if r and m.reason ~= 1 then how = how .. ' (' .. r .. ')' end
    elseif m.reason == 4 then
      how = 'it was cancelled'
    else
      how = 'a draw' .. (REASONS[m.reason] and m.reason ~= 1 and (' (' .. REASONS[m.reason] .. ')') or '')
    end
    row({ line('Match ' .. m.match_id .. (e.match_type and (' (' .. e.match_type .. ')') or '')
      .. ' is over: ' .. how .. '.', 'green') }, { { 'Close', 'close_end' } })
    for _, c in ipairs(m.changes) do
      local sign = c.change > 0 and '+' or ''
      row({ line('  ' .. c.name .. '  ' .. sign .. c.change,
        c.change > 0 and 'green' or (c.change < 0 and 'red' or 'white')) })
    end
  end

  local function queues(folded)
    local q = S.queues
    if not q then return end
    if folded then
      local mine = {}
      for _, e in ipairs(q.list) do
        if e.state == 'searching' then
          mine[#mine + 1] = e.name .. ' ' .. clock(e.wait + S.clock - q.at)
        end
      end
      if #mine > 0 then
        row({ line('Also searching: ' .. table.concat(mine, ', '), 'yellow') },
          { { 'Leave all', 'leave_all' } })
      else
        row({ line(#q.list .. ' queue' .. (#q.list == 1 and '' or 's') .. ' (after this match)') })
      end
      return
    end
    row({ line('Queues', 'green') })
    if #q.list == 0 then row({ line('The zone has no queues open.') }) end
    local searching = false
    for _, e in ipairs(q.list) do
      local head = e.name .. (e.description ~= '' and ('  ' .. e.description) or '')
      local detail = e.queued .. ' searching, '
        .. (e.est_wait and ('about ' .. clock(e.est_wait)) or 'wait unknown')
      local color, buttons = 'white', {}
      if e.state == 'searching' then
        searching = true
        detail = detail .. '. You: ' .. clock(e.wait + S.clock - q.at)
        color = 'yellow'
        buttons = { { 'Leave', 'leave:' .. e.name } }
      elseif e.state == 'playing' then
        detail = detail .. '. You are playing'
        color = 'yellow'
      else
        buttons = { { 'Join', 'join:' .. e.name } }
      end
      if not e.solo and e.groups then detail = detail .. ' (groups only)' end
      if e.solo and not e.groups then detail = detail .. ' (solo only)' end
      row({ line(head, color), line(detail) }, buttons)
    end
    if searching then row({}, { { 'Leave all', 'leave_all' } }) end
  end

  local function group()
    if S.version == '0.1.0' then
      row({ line("This zone's matchmaking is older: use ?ready and ?group.") })
      return
    end
    if S.version ~= '0.2.0' then return end
    row({ line('Group', 'green') })
    local g = S.group
    local members = g and g.members or {}
    local leads = #members == 0 or members[1] == name
    if #members > 0 then
      local names = {}
      for i, n in ipairs(members) do names[i] = i == 1 and (n .. ' (leads)') or n end
      local buttons = { { 'Leave', 'g_leave' } }
      if leads then buttons[2] = { 'Disband', 'g_disband' } end
      row({ line(table.concat(names, ', '), 'yellow') }, buttons)
    end
    if leads then
      row({}, { { 'Invite', 'g_invite' } }, { input = true })
    end
    if g and g.from then
      local t = left(S, g.ticks, g.at, 100)
      row({ line(g.from .. ' invites you to their group'
        .. (t and (' (' .. clock(t) .. ')') or '') .. '.') },
        { { 'Accept', 'g_accept' }, { 'Decline', 'g_decline' } })
    end
  end

  if not S.version then
    row({ line('Asking the zone for its queues...') })
  end
  if S.match then
    match_card()
    offer()
    ended()
    group()
    queues(true)
  else
    hold()
    note()
    offer()
    ended()
    queues(false)
    group()
  end
  return out
end

-- The one line drawn while the window is closed, or nil for none.
local function strip(S)
  local m = S.match and S.match.m
  if m then
    local t = left(S, m.ticks_left, S.match.at, 100)
    return m.match_type .. ': ' .. (PHASES[m.phase] or m.phase)
      .. (t and (' ' .. clock(t)) or '')
  end
  if S.offer then return 'A ' .. S.offer.m.match_type .. ' match needs a sub' end
  if S.ended then return 'Match over' end
  local q = S.queues
  if q then
    local names = {}
    for _, e in ipairs(q.list) do
      if e.state == 'searching' then
        names[#names + 1] = e.name .. ' ' .. clock(e.wait + S.clock - q.at)
      end
    end
    if #names > 0 then return 'Searching: ' .. table.concat(names, ', ') end
  end
  if S.group and S.group.from then return S.group.from .. ' invites you to a group' end
  local hold = hold_left(S)
  if hold > 0 then return 'Search again in ' .. clock(hold) end
end

local function row_height(r)
  return math.max(#r.lines * LH, (#r.buttons > 0 or r.input) and (BH + 2) or 0) + 4
end

-- What the window's title bar and frame take beyond the content box; the
-- client's own, so only an allowance for sizing.
local CHROME = 28

function view.draw(ui, S)
  if not S.open then
    local text = strip(S)
    if not text then return end
    if S.key then text = text .. '  (' .. S.key .. ')' end
    local w = math.min(ui.text_width(text) + 16, ui.width - 8)
    ui.button((ui.width - w) / 2, 6, w, BH, text, { id = 'open' })
    return
  end
  local list = rows(S, S.name)
  local need = PAD + CHROME
  for _, r in ipairs(list) do need = need + row_height(r) end
  -- Never taller or wider than the HUD: what doesn't fit is trimmed from
  -- the end, the least urgent rows.
  local h = math.min(need, ui.height - 8)
  local w = math.min(W, ui.width - 8)
  local wy = math.max(4, math.min(120, ui.height - h - 4))
  local title = 'Matchmaking' .. (S.key and (' (' .. S.key .. ')') or '')
  local x, y, cw0, ch = ui.window('mm', ui.width - w - 20 > 4 and ui.width - w - 20 or 4, wy, w, h, {
    title = title, draggable = true, closable = true, collapsible = true,
    collapsed = S.collapsed,
  })
  if not x then return end
  local cx, cy, cw = x + PAD, y + PAD / 2, cw0 - 2 * PAD
  local bottom = math.min(y + ch, ui.height)
  for n, r in ipairs(list) do
    local rh = row_height(r)
    local last = n == #list
    -- keep one line for saying how much is left out
    if cy + rh > bottom - (last and 0 or LH) then
      ui.text(cx, cy, '(' .. (#list - n + 1) .. ' more: drag the window or close the end screen)',
        { color = 'white' })
      break
    end
    local right = cx + cw
    for i = #r.buttons, 1, -1 do
      local label, id = r.buttons[i][1], r.buttons[i][2]
      local bw = ui.text_width(label) + 16
      right = right - bw
      ui.button(right, cy, bw, BH, label, { id = id })
      right = right - 6
    end
    if r.input then
      ui.input('invite', cx, cy, math.max(40, right - cx), S.invite,
        { max = 20, placeholder = 'Name to invite' })
    end
    for i, l in ipairs(r.lines) do
      ui.text(cx, cy + (i - 1) * LH, l.text, { color = l.color })
    end
    cy = cy + rh
  end
end

return view
