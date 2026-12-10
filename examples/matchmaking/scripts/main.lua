-- example.matchmaking: the reference pack for the matchmaking page (spec
-- page `matchmaking` 0.2.0). It shows what the zone's matchmaking module
-- sends: the queues, the player's group, the match card with its ready
-- check, sub offers and the end of a match with its rating changes. And it
-- sends the player's requests, which the zone runs exactly as the commands
-- (?next, ?cancel, ?ready, ?group, ?sub) a player without the pack types.
--
-- The server owns everything; the pack keeps only the latest of each
-- message, and counts the waits it was sent up or down between messages.
local wire = require('wire')
local view = require('view')

-- What the pack knows. Times (`at`) are the pack's clock, in seconds.
local S = {
  clock = 0,
  open = false,
  collapsed = false,
  key = nil,
  -- '0.1.0' or '0.2.0', from whether QUEUES carries `hold`; nil until the
  -- first QUEUES. A 0.1.0 zone ignores READY and GROUP, so the pack hides
  -- its ready and group controls there and points at the commands.
  version = nil,
  queues = nil,
  hold = nil,
  group = nil,
  match = nil,
  ended = nil,
  offer = nil,
  note = nil,
  invite = '',
}

local SOUNDS = {
  found = 'sounds/found.wav',
  go = 'sounds/go.wav',
  ended = 'sounds/end.wav',
}

local STATUS = {
  [1] = 'There is no such queue.',
  [2] = "That queue doesn't take you now.",
  [3] = "You're already searching there, or playing.",
  [4] = "You weren't searching there.",
  [5] = 'You must wait before searching again.',
  [6] = 'That slot was taken, or the offer withdrawn.',
  [7] = 'Too many requests: try again in a moment.',
  [8] = 'The zone refused.',
  [9] = "You're not in a ready check.",
  [10] = 'No such player, or no invite from them.',
}

local next_req = 0

local function tell(text, bad)
  S.note = { text = text, bad = bad, at = S.clock }
end

local function send(m)
  if m.msg ~= 'status_req' then
    next_req = (next_req + 1) % 65536
    m.req = next_req
  end
  local bytes = wire.encode(m)
  if not bytes then
    tell("That can't be sent: check the name.", true)
    return
  end
  if not oss.send(bytes) then tell(STATUS[7], true) end
end

local function play(name)
  oss.sound(SOUNDS[name], 0.8)
end

function on_load()
  for _, k in ipairs({ 'F9', 'F10', 'F8' }) do
    if oss.bind_key(k) then
      S.key = k
      break
    end
  end
end

-- The player's own name, read once when they enter an arena rather than
-- every frame.
local function learn_name()
  local me = oss.me()
  S.name = me and me.name or S.name
end

function on_arena_enter()
  learn_name()
  S.queues, S.hold, S.group, S.match, S.offer, S.version = nil, nil, nil, nil, nil, nil
  send({ msg = 'status_req' })
end

function on_arena_leave()
  S.queues, S.hold, S.group, S.match, S.offer, S.ended = nil, nil, nil, nil, nil, nil
end

-- The clock counts whole milliseconds, so the seconds it shows are exact.
local ms = 0

function on_tick(dt)
  ms = ms + math.floor(dt * 1000 + 0.5)
  S.clock = ms / 1000
  if S.offer and S.offer.expires and S.clock - S.offer.at >= S.offer.expires / 100 then
    S.offer = nil
  end
end

-- Whether the player's own name is in one of the match's slots.
local function mine(m)
  local name = S.name
  if not name then return false end
  for _, team in ipairs(m.teams) do
    for _, s in ipairs(team.slots) do
      if s.name == name then return true end
    end
  end
  return false
end

local handle = {}

function handle.queues(m)
  S.queues = { list = m.queues, at = S.clock }
  if m.hold ~= nil then
    S.version = '0.2.0'
    S.hold = { secs = m.hold, at = S.clock }
  else
    S.version = '0.1.0'
    S.hold, S.group = nil, nil
  end
end

function handle.group_state(m)
  S.version = S.version or '0.2.0'
  S.group = { members = m.members, from = m.invite_from, ticks = m.invite_ticks, at = S.clock }
end

function handle.match_state(m)
  local old = S.match and S.match.m
  if not old or old.match_id ~= m.match_id then
    S.ended = nil
    S.open, S.collapsed = true, false
    play('found')
  elseif old.phase ~= 'playing' and m.phase == 'playing' then
    play('go')
  end
  S.match = { m = m, at = S.clock }
  if mine(m) then S.offer = nil end
end

function handle.match_end(m)
  local cur = S.match and S.match.m
  S.ended = { m = m, match_type = cur and cur.match_id == m.match_id and cur.match_type }
  if cur and cur.match_id == m.match_id then S.match = nil end
  S.open, S.collapsed = true, false
  play('ended')
end

function handle.sub_offer(m)
  S.offer = { m = m, expires = m.expires, at = S.clock }
  S.open, S.collapsed = true, false
end

function handle.result(m)
  if m.status == 0 then
    if m.action == 'sub' then S.offer = nil end
    if m.message ~= '' then tell(m.message, false) end
    return
  end
  if m.action == 'sub' then S.offer = nil end
  tell(m.message ~= '' and m.message or STATUS[m.status] or STATUS[8], true)
end

function on_ext(payload)
  local m = wire.decode(payload)
  -- A malformed or unknown message, or one the server should not send, is
  -- dropped: what the zone sends cannot stop the pack.
  if not m or not wire.from_server(m) then return end
  handle[m.msg](m)
end

-- The player's requests, by button id.
local function request(id)
  local q = id:match('^join:(.+)$')
  if q then return send({ msg = 'join', queue = q }) end
  q = id:match('^leave:(.+)$')
  if q then return send({ msg = 'leave', queue = q }) end
  if id == 'leave_all' then return send({ msg = 'leave', queue = '' }) end
  if id == 'ready' or id == 'unready' then
    return send({ msg = 'ready', ready = id == 'ready' })
  end
  if id == 'sub' and S.offer then
    return send({ msg = 'sub_accept', match_id = S.offer.m.match_id })
  end
  if id == 'g_invite' then
    local name = S.invite:match('^%s*(.-)%s*$')
    if name ~= '' then
      send({ msg = 'group', op = 'invite', name = name })
      S.invite = ''
    end
    return
  end
  local op = id:match('^g_(%a+)$')
  if op == 'accept' or op == 'decline' then
    local from = S.group and S.group.from
    if from then send({ msg = 'group', op = op, name = from }) end
  elseif op == 'leave' or op == 'disband' then
    send({ msg = 'group', op = op, name = '' })
  end
  if id == 'close_end' then S.ended = nil end
  if id == 'open' then S.open, S.collapsed = true, false end
end

function on_ui_event(ev)
  if ev.kind == 'key' then
    if ev.key == S.key and ev.down then
      S.open = not S.open
      S.collapsed = false
    end
  elseif ev.kind == 'click' then
    request(ev.id or '')
  elseif ev.kind == 'close' and ev.id == 'mm' then
    S.open = false
  elseif ev.kind == 'collapse' and ev.id == 'mm' then
    S.collapsed = ev.value
  elseif ev.kind == 'change' and ev.id == 'invite' then
    S.invite = ev.value
  elseif ev.kind == 'submit' and ev.id == 'invite' then
    S.invite = ev.value
    request('g_invite')
  end
end

function on_draw_hud(ui)
  view.draw(ui, S)
end
