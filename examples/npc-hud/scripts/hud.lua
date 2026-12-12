-- What the pack draws on the HUD. Every position comes from place.lua.

local look = require('look')

local M = {}

local FONT = 'assets/fonts/display.png'
local ADV = 11                 -- the display font's advance at scale 1
local INK = '#E8ECF4'
local MUTED = '#8A93A6'
local DIM = '#151A24'
local FRAME = '#3A4458'
local GOLD = '#E8C040'
local XP = '#F5C84A'
local SHIELD = '#8FB8FF'
local ROMAN = { 'I', 'II', 'III', 'IV', 'V', 'VI', 'VII', 'VIII' }

local function display(ui, x, y, text, opts)
  opts = opts or {}
  opts.font = FONT
  opts.font_advance = opts.font_advance or ADV
  ui.text(x, y, text, opts)
end

local function clock_text(secs)
  secs = math.max(0, math.floor(secs + 0.5))
  return string.format('%d:%02d', math.floor(secs / 60), secs % 60)
end

-- Splits `text` into lines no wider than `w` in the client's font.
local function wrap(ui, text, w)
  local lines, line = {}, ''
  for word in text:gmatch('%S+') do
    local try = line == '' and word or (line .. ' ' .. word)
    if line ~= '' and ui.text_width(try) > w then
      lines[#lines + 1] = line
      line = word
    else
      line = try
    end
  end
  if line ~= '' then lines[#lines + 1] = line end
  return lines
end

local function with_commas(n)
  local s = tostring(math.floor(n))
  local out = s:reverse():gsub('(%d%d%d)', '%1,'):reverse()
  return (out:gsub('^,', ''))
end

-- ---- health bars ---------------------------------------------------------------------

-- A health bar at (x, y), w by h: the fill, the trail, notches and the shield.
local function bar(ui, S, u, x, y, w, h, key)
  local style = S.look.bar_style
  local col = u.defeated and '#5A5A5A' or look.attitude(S.look, u.attitude)
  local frac = u.hp / u.hp_max
  if style == 'thin' then
    y, h = y + h - 4, 4
  end
  ui.rect(x, y, w, h, { color = DIM, fill = true, alpha = 0.9 })
  if u.trail > frac then
    ui.rect(x + w * frac, y, w * (u.trail - frac), h, { color = '#FFFFFF', fill = true, alpha = 0.85 })
  end
  if style == 'segmented' then
    local n = 20
    local seg = w / n
    for k = 0, n - 1 do
      local f = math.max(0, math.min(1, frac * n - k))
      if f > 0 then
        ui.rect(x + k * seg + 1, y, (seg - 2) * f, h, { color = col, fill = true })
      end
    end
  else
    ui.rect(x, y, w * frac, h, { color = col, fill = true, key = key, ease = 0.15 })
  end
  for _, n in ipairs(u.notches or {}) do
    local nx = x + math.floor(w * n / 65535)
    ui.line(nx, y - 1, nx, y + h + 1, { color = '#FFFFFF', alpha = 0.8 })
  end
  if u.shielded then
    ui.rect(x - 1, y - 1, w + 2, h + 2, { color = SHIELD, pulse = { rate = 1.5, alpha = 0.4 } })
    ui.rect(x, y, w * frac, h, { color = SHIELD, fill = true, alpha = 0.25, blend = 'add' })
  end
  if u.enraged then
    ui.rect(x - 2, y - 2, w + 4, h + 4, { color = '#FF3030', pulse = { rate = 3, alpha = 0.3 } })
  end
  ui.rect(x - 1, y - 1, w + 2, h + 2, { color = u.elite and (S.look.elite or GOLD) or FRAME, alpha = 0.9 })
end

local function enrage_left(S, u)
  if not u.enrage_s then return nil end
  return u.enrage_s - (S.clock - u.at)
end

-- The boss bar: name, title, level, phase pips, the enrage clock and the bar.
local function boss_bar(ui, S, u, x, y, w)
  ui.rect(x - 6, y - 2, w + 12, 38, { color = '#0A0E16', fill = true, alpha = 0.72 })
  local head = u.name:upper()
  display(ui, x, y + 2, head, { color = INK })
  local hx = x + ui.text_width(head, { font = FONT, font_advance = ADV }) + 8
  if u.title ~= '' then
    ui.text(hx, y + 2, '- ' .. u.title, { color = MUTED })
    hx = hx + ui.text_width('- ' .. u.title) + 8
  end
  if u.level > 0 then ui.text(hx, y + 2, 'Lv ' .. u.level, { color = INK }) end
  -- right side: the enrage clock, then the phase pips
  local rx = x + w
  if u.phases > 0 then
    for k = u.phases, 1, -1 do
      local t = ROMAN[k]
      local tw = ui.text_width(t)
      rx = rx - tw
      local cur = k == u.phase
      ui.text(rx, y + 2, t, { color = cur and '#FF5A5A' or MUTED, alpha = k < u.phase and 0.5 or 1 })
      rx = rx - 6
    end
  end
  local left = enrage_left(S, u)
  if u.enraged then
    local t = 'ENRAGED'
    rx = rx - ui.text_width(t) - 6
    ui.text(rx, y + 2, t, { color = '#FF3030', key = 'enr', pulse = { rate = 2, alpha = 0.4 } })
  elseif left then
    local t = clock_text(left)
    rx = rx - ui.text_width(t) - 6
    ui.text(rx, y + 2, t, { color = left <= 60 and '#FF7A4A' or GOLD })
  end
  -- below the display font's 16-pixel glyphs
  bar(ui, S, u, x, y + 20, w, 10, 'bossfill')
  if u.defeated then
    ui.text(x + w / 2, y + 19, 'DEFEATED', { color = INK, align = 'center' })
  end
end

-- A compact bar (prominence 3): name and level over a thin bar.
local function compact_bar(ui, S, u, x, y, w)
  ui.rect(x - 4, y - 2, w + 8, 24, { color = '#0A0E16', fill = true, alpha = 0.65 })
  ui.text(x, y, u.name:upper(), { color = INK })
  if u.level > 0 then ui.text(x + w, y, 'Lv ' .. u.level, { color = MUTED, align = 'right' }) end
  bar(ui, S, u, x, y + 13, w, 6, 'cf' .. u.id)
end

-- The units that get a bar at the top: the boss (the first engaged unit at
-- prominence 4) and the compact ones, in id order.
local function top_units(S)
  local ids = {}
  for id, u in pairs(S.units) do
    if u.prominence >= 3 and (u.engaged or (u.defeated and u.prominence >= 4)) then
      ids[#ids + 1] = id
    end
  end
  table.sort(ids)
  local boss, rest = nil, {}
  for _, id in ipairs(ids) do
    local u = S.units[id]
    if u.prominence >= 4 and not boss then boss = u else rest[#rest + 1] = u end
  end
  return boss, rest
end

-- ---- banners, state and toasts -------------------------------------------------------

local function banner(ui, S, place, boss_box)
  local b = S.banner
  if not b then return end
  local cx, top = place.banner(ui)
  local age = S.clock - b.at
  local gone = age > b.ms / 1000
  if b.style == 'boss' then
    -- the name large, then it shrinks into the boss bar
    local u
    for _, v in pairs(S.units) do
      if v.prominence >= 4 and v.name:upper() == b.text:upper() then u = v end
    end
    local x, y, scale, alpha = cx, top, 3, 1
    if gone and boss_box then
      x, y, scale, alpha = boss_box.x + 40, boss_box.y, 0.6, 0
    elseif gone then
      alpha = 0
    end
    local text = b.text:upper()
    local w = ui.text_width(text, { font = FONT, font_advance = ADV })
    display(ui, x, y - 18, 'B O S S', {
      color = '#FF5A5A', align = 'center', key = 'bk', ease = 0.4, alpha = alpha,
      from = { alpha = 0 },
    })
    display(ui, x - w / 2, y, text, {
      color = INK, scale = scale, pivot = { 0.5, 0 }, key = 'bn', ease = 0.45, alpha = alpha,
      from = { alpha = 0, scale = 5 },
    })
    if u and u.title ~= '' then
      ui.text(x, y + 54, u.title, {
        color = MUTED, align = 'center', key = 'bt', ease = 0.4, alpha = alpha, from = { alpha = 0 },
      })
    end
    return
  end
  local colors = { info = INK, win = '#5EF0A0', alert = '#FF7A4A', quest = GOLD }
  local alpha = gone and 0 or 1
  if b.style == 'quest' then
    display(ui, cx, top - 16, 'Q U E S T', { color = GOLD, align = 'center', key = 'qk', ease = 0.3, alpha = alpha, from = { alpha = 0 } })
  end
  display(ui, cx, top, b.text, {
    color = colors[b.style] or INK, align = 'center', scale = 1.6, pivot = { 0.5, 0 },
    key = 'bn', ease = 0.3, alpha = alpha, from = { alpha = 0, y = top - 12 },
  })
end

local function state_line(ui, S, place)
  local st = S.state
  if not st then return end
  local rx, top = place.quest(ui)
  local y = top - 46
  local parts = {}
  if st.round > 0 then parts[#parts + 1] = 'ROUND ' .. st.round end
  if st.timer then
    local ms = st.timer.ms
    if st.timer.running then
      local d = (S.clock - st.at) * 1000
      ms = st.timer.up and ms + d or math.max(0, ms - d)
    end
    parts[#parts + 1] = clock_text(ms / 1000)
  end
  for _, row in ipairs(st.scores) do parts[#parts + 1] = 'F' .. row.freq .. ' ' .. row.score end
  ui.text(rx, y, table.concat(parts, '   '), { color = INK, align = 'right' })
  if st.objective ~= '' then ui.text(rx, y + 13, st.objective, { color = MUTED, align = 'right' }) end
  for k, p in ipairs(S.points) do
    local t = (p.delta > 0 and '+' or '') .. p.delta
    ui.text(rx + 6, y, t, {
      color = '#5EF0A0', key = 'pt' .. k, ease = 0.8, alpha = 0, from = { alpha = 1, y = y + 8 },
    })
  end
  local tr = S.track
  if tr then
    local w = 180
    local x = rx - w
    ui.rect(x, y + 28, w, 4, { color = DIM, fill = true })
    ui.rect(x, y + 28, w * tr.progress / 65535, 4, { color = '#7FD0FF', fill = true })
    for _, s in ipairs(tr.stops) do
      local sx = x + w * s / 65535
      ui.line(sx, y + 26, sx, y + 34, { color = INK })
    end
  end
end

-- ---- XP --------------------------------------------------------------------------------

local function xp_bar(ui, S, place)
  local p = S.progress
  if not (p and S.look.xp_bar) then return end
  local x, y, w = place.xp(ui)
  local lv = 'Lv ' .. p.level
  ui.text(x - 8, y - 2, lv, { color = XP, align = 'right' })
  ui.rect(x, y, w, 5, { color = DIM, fill = true, alpha = 0.9 })
  local frac = p.xp_next > 0 and p.xp / p.xp_next or 1
  ui.rect(x, y, w * frac, 5, { color = XP, fill = true, key = 'xpfill', ease = 0.5 })
  ui.rect(x - 1, y - 1, w + 2, 7, { color = FRAME, alpha = 0.8 })
  local t = p.xp_next > 0 and (with_commas(p.xp) .. ' / ' .. with_commas(p.xp_next) .. ' XP') or 'MAX'
  ui.text(x + w + 8, y - 2, t, { color = MUTED })
  local f = S.xp_float
  if f then
    local fx, fy = place.floater(ui)
    ui.text(fx, fy - 20, '+' .. with_commas(f.gain) .. ' XP', {
      color = XP, align = 'right', key = 'xpf' .. f.seq, ease = 1.2,
      alpha = S.clock - f.at > 1.2 and 0 or 1, from = { y = fy, alpha = 0 },
    })
  end
  local tt = S.toast
  if tt then
    local cx, ty = place.toast(ui)
    local alpha = S.clock - tt.at > 2.8 and 0 or 1
    ui.rect(cx - 100, ty, 200, 74, { color = '#120E04', fill = true, alpha = alpha * 0.85, key = 'lvbg', ease = 0.3, from = { alpha = 0 } })
    ui.rect(cx - 100, ty, 200, 74, { color = XP, key = 'lvframe', ease = 0.3, alpha = alpha, from = { alpha = 0 } })
    display(ui, cx, ty + 8, 'L E V E L   U P', { color = XP, align = 'center', key = 'lvt', ease = 0.3, alpha = alpha, from = { alpha = 0 } })
    display(ui, cx, ty + 26, tostring(tt.level), {
      color = '#FFFFFF', align = 'center', scale = 3, pivot = { 0.5, 0 }, key = 'lvn', ease = 0.3,
      alpha = alpha, from = { alpha = 0, scale = 6 },
    })
  end
end

-- ---- loot ------------------------------------------------------------------------------

local function item_name(id)
  return (id:gsub('[-_]', ' '):gsub('(%a)(%w*)', function(a, b) return a:upper() .. b end))
end

local function loot_window(ui, S, place)
  local l = S.loot
  if not l then return end
  local x, y, w = place.loot(ui)
  local title = l.name .. ' defeated - your share ' .. math.floor(l.share / 100 + 0.5) .. '%'
  local rows = #l.rows
  -- the title bar, the clock line, the rows and a margin
  local h = 26 + 22 + rows * 18 + 10
  local cx, cy, cw = ui.window('loot', x, y, w, h, { title = title, closable = true, draggable = true })
  if not cx then return end
  ui.text(cx + cw - 4, cy + 2, clock_text(15 - (S.clock - l.at)), { color = MUTED, align = 'right' })
  local yy = cy + 4
  for _, r in ipairs(l.rows) do
    yy = yy + 18
    local label, value, note, vcol
    if r.kind == 'points' then
      label, value, vcol = 'Points', '+' .. with_commas(r.amount), XP
    elseif r.kind == 'credits' then
      label, value, vcol = 'Credits', '+' .. with_commas(r.amount), XP
    elseif r.kind == 'xp' then
      label, value, vcol = 'Experience', '+' .. with_commas(r.amount) .. ' XP', XP
    else
      label = item_name(r.item)
      if r.amount > 1 then label = label .. ' x' .. r.amount end
      if r.roll then
        value = r.won and ('WON - rolled ' .. r.roll) or ('rolled ' .. r.roll)
        note = 'needs ' .. r.need .. ' or less'
        vcol = r.won and '#5EF0A0' or MUTED
      else
        value, vcol = r.won and 'WON' or '', '#5EF0A0'
      end
    end
    ui.text(cx + 4, yy, label, { color = INK })
    ui.text(cx + math.floor(cw * 0.36), yy, value, { color = vcol })
    if note then ui.text(cx + math.floor(cw * 0.68), yy, note, { color = MUTED }) end
  end
end

-- ---- dialogue --------------------------------------------------------------------------

local function dialog_window(ui, S, place)
  local d = S.dialog
  if not d then return end
  local u = S.units[d.unit]
  local x, y, w = place.dialog(ui)
  local inner = w - 16
  local lines = wrap(ui, d.text, inner - 34)
  local text_h = math.max(32, #lines * 13 + 10)
  local n = math.max(1, #d.options)
  local list_h = n * 18 + 4
  local h = text_h + 10 + list_h + 18
  local title = u and u.name or 'Dialogue'
  local cx, cy, cw = ui.window('dialog', x, y, w, h, { title = title, closable = true, draggable = true })
  if not cx then return end
  -- the speaker's line in a panel (a panel on screen also lets keys 1-6 reach the pack)
  ui.panel(cx, cy, cw, text_h)
  local initial = (u and u.name or '?'):sub(1, 1):upper()
  local col = u and look.attitude(S.look, u.attitude) or INK
  ui.rect(cx + 6, cy + 6, 22, 22, { color = col, alpha = 0.9 })
  display(ui, cx + 12, cy + 12, initial, { color = col })
  for k, line in ipairs(lines) do
    ui.text(cx + 36, cy + 5 + (k - 1) * 13, line, { color = INK })
  end
  local rows = {}
  if #d.options == 0 then
    rows[1] = { text = '1  Close', color = INK }
  end
  for k, o in ipairs(d.options) do
    local t = k .. '  ' .. o.text
    if not o.enabled and o.reason then t = t .. '  [' .. o.reason .. ']' end
    rows[k] = { text = t, color = o.enabled and INK or MUTED }
  end
  ui.list('dialog-options', cx, cy + text_h + 6, cw, list_h, rows, { selected = d.picked })
  ui.text(cx, cy + text_h + 10 + list_h, 'Keys 1-' .. n .. ' or click to answer', { color = MUTED })
end

-- ---- quest -----------------------------------------------------------------------------

local function quest_tracker(ui, S, place)
  local q = S.quest
  if not q then return end
  local rx, y = place.quest(ui)
  display(ui, rx, y, q.name, { color = GOLD, align = 'right' })
  y = y + 16
  if q.stage ~= '' then
    ui.text(rx, y, q.stage, { color = INK, align = 'right' })
    y = y + 14
  end
  for _, g in ipairs(q.goals) do
    local t = g.text or '???'
    if g.count then t = t .. '  ' .. g.count .. '/' .. g.of end
    if g.optional then t = t .. ' (optional)' end
    local box = g.done and '[x] ' or '[ ] '
    ui.text(rx, y, box .. t, { color = g.done and '#5EF0A0' or (g.text and INK or MUTED), align = 'right', alpha = g.done and 0.8 or 1 })
    y = y + 13
  end
  for _, t in ipairs(q.timers) do
    local ms = t.ms
    if t.running then
      local d = (S.clock - q.at) * 1000
      ms = t.up and ms + d or math.max(0, ms - d)
    end
    local label = t.label ~= '' and (t.label .. '  ') or ''
    ui.text(rx, y, label .. clock_text(ms / 1000), { color = (not t.up and ms < 30000) and '#FF7A4A' or GOLD, align = 'right' })
    y = y + 13
  end
end

-- ---- all of it -------------------------------------------------------------------------

function M.draw(ui, S, place)
  local boss, rest = top_units(S)
  local boss_box
  local under
  if boss then
    local x, y, w = place.boss(ui, S.look)
    boss_bar(ui, S, boss, x, y, w)
    boss_box = { x = x, y = y }
    under = y + 38
  end
  for k, u in ipairs(rest) do
    if k > 4 then break end
    local x, y, w = place.compact(ui, S.look, k, under)
    compact_bar(ui, S, u, x, y, w)
  end
  banner(ui, S, place, boss_box)
  state_line(ui, S, place)
  quest_tracker(ui, S, place)
  xp_bar(ui, S, place)
  loot_window(ui, S, place)
  dialog_window(ui, S, place)
  if S.hint then
    local cx, ty = place.toast(ui)
    ui.text(cx, ty + 90, S.hint.text, { color = MUTED, align = 'center' })
  end
end

return M
