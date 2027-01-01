-- example.player-card: the reference pack for the player card page (spec
-- page `player-card` 0.1.0). Click a ship and a small card opens at the
-- right of the screen: the pilot's name, the titles the zone shows, and per
-- game type their rating and record. The card has a PM button, which starts
-- a private message in the chat line, and Add friend, which keeps the name
-- on this machine. Friends on screen are ringed in green. The player can
-- drag the card anywhere, and it opens there from then on.
--
-- The zone owns the card: the pack asks for the selected player's card
-- once per selection (or when the player clicks Refresh) and shows the
-- answer. Friends are kept with `oss.save` and never sent.
local wire = require('wire')
local card = require('card')

local S = {
  -- The selected player's pid, and the card the pack asked for.
  pid = nil,
  req = nil,
  -- The zone's answer for that pid: a decoded CARD or CARD_NONE.
  answer = nil,
  -- A closed card stays closed until the selection changes.
  closed = false,
  -- Friends by lower-case name; names compare case-blind, as in chat.
  friends = {},
  note = nil,
  -- Where the player dropped the card ({x, y}), or nil for the default.
  place = nil,
}

-- The card's place, kept with `oss.save` so it lasts through reloads.
local PLACE_X, PLACE_Y = 'card_x', 'card_y'

local function load_place()
  local x, y = oss.load(PLACE_X), oss.load(PLACE_Y)
  S.place = (type(x) == 'number' and type(y) == 'number') and { x = x, y = y } or nil
end

local function save_place(x, y)
  x, y = math.floor(x + 0.5), math.floor(y + 0.5)
  S.place = { x = x, y = y }
  oss.save(PLACE_X, x)
  oss.save(PLACE_Y, y)
end

-- Friends are one saved string of names separated by new lines: 16 KiB
-- holds about 780 names of 20 bytes.
local KEY = 'friends'

local function load_friends()
  local saved = oss.load(KEY)
  S.friends = {}
  if type(saved) ~= 'string' then return end
  -- A plain find, not a pattern: the sandbox runs patterns only on strings
  -- of up to 2 KiB, and the list grows to 16.
  local at = 1
  while at <= #saved do
    local stop = saved:find('\n', at, true) or #saved + 1
    local name = saved:sub(at, stop - 1)
    if name ~= '' then S.friends[name:lower()] = name end
    at = stop + 1
  end
end

local function save_friends()
  local names = {}
  for _, name in pairs(S.friends) do names[#names + 1] = name end
  table.sort(names, function(a, b) return a:lower() < b:lower() end)
  if #names == 0 then return oss.save(KEY, nil) end
  return oss.save(KEY, table.concat(names, '\n'))
end

local next_req = 0

-- Asks the zone for the selected player's card.
local function ask()
  if not S.pid then return end
  next_req = (next_req + 1) % 65536
  S.req, S.answer, S.note = next_req, nil, nil
  local bytes = wire.encode({ msg = 'card_req', req = S.req, pid = S.pid })
  if bytes then oss.send(bytes) end
end

function on_load()
  load_friends()
  load_place()
end

function on_arena_enter()
  S.pid, S.req, S.answer, S.closed = oss.selected(), nil, nil, false
  ask()
end

function on_arena_leave()
  S.pid, S.req, S.answer = nil, nil, nil
end

function on_ext(payload)
  local m = wire.decode(payload)
  -- A malformed or unknown message, one the server should not send, or an
  -- answer to an earlier request is dropped: what the zone sends cannot
  -- stop the pack.
  if not m or not wire.from_server(m) then return end
  if m.req ~= S.req or m.pid ~= S.pid then return end
  S.answer = m
end

-- Whether a name can go in the chat line and the friends list: no control
-- character (a new line would split the saved list).
local function plain(name)
  return type(name) == 'string' and name ~= '' and not name:find('[%c\127]')
end

-- The selected player's name: the one the game shows, which it shows while
-- the ship is selected; else the card's, if it is plain.
local function name_of(pid)
  for _, p in ipairs(oss.visible_players()) do
    if p.pid == pid and plain(p.name) then return p.name end
  end
  if S.answer and S.answer.msg == 'card' and plain(S.answer.name) then return S.answer.name end
end

-- Whether a name can start a private message: the chat line reads
-- `:name:` up to the first colon, and `:#name:` as a squad.
local function messageable(name)
  return name ~= nil and not name:find(':', 1, true) and name:sub(1, 1) ~= '#'
end

-- Whether the selected player is this player: the game says so before the
-- zone answers, and the card says so too.
local function own(pid)
  local me = oss.me()
  return (me and me.pid == pid) or (S.answer and S.answer.msg == 'card' and S.answer.own)
end

local function click(id)
  if id == 'card_refresh' then
    ask()
  elseif own(S.pid) then
    return
  elseif id == 'card_pm' then
    local name = name_of(S.pid)
    if messageable(name) then oss.chat_input(':' .. name .. ':') end
  elseif id == 'card_friend' then
    local name = name_of(S.pid)
    if not name then return end
    local key = name:lower()
    if S.friends[key] then
      S.friends[key] = nil
      save_friends()
      S.note = name .. ' is no longer a friend.'
    else
      S.friends[key] = name
      if save_friends() then
        S.note = name .. ' is a friend now.'
      else
        S.friends[key] = nil
        S.note = 'Your friends list is full.'
      end
    end
  end
end

function on_ui_event(ev)
  if ev.kind == 'select' then
    S.pid, S.closed = ev.pid, false
    if S.pid then
      ask()
    else
      S.req, S.answer = nil, nil
    end
  elseif ev.kind == 'click' then
    click(ev.id or '')
  elseif ev.kind == 'close' and ev.id == 'card' then
    S.closed = true
  elseif ev.kind == 'move' and ev.id == 'card' then
    save_place(ev.x, ev.y)
  end
end

function on_draw_hud(ui)
  if S.pid and not S.closed then
    local name = name_of(S.pid)
    card.draw(ui, S, name, own(S.pid), messageable(name))
  end
end

-- A green ring around each friend's ship the game draws. The ring follows
-- the ship, so the client places it every frame.
function on_draw_world(g)
  if next(S.friends) == nil then return end
  local me = oss.me()
  for _, p in ipairs(oss.visible_players()) do
    if p.on_screen and p.name and S.friends[p.name:lower()]
      and not (me and me.pid == p.pid) then
      g.rect(-20, -20, 40, 40, { follow = p.pid, color = 'green' })
    end
  end
end
