-- The pack's look: the [[setting]] values in manifest.toml (pack-format
-- "Look"), read with `oss.look()` where the client has it. A client without
-- it still gets the zone's choices: they are in the pack's settings as
-- `look.<key>`, in their text form, and are read here the same way.
-- Anything missing or not valid is the default below, which matches the
-- manifest's.

local M = {}

local LOOK_FN = 'look'

M.DEFAULTS = {
  bar_style = 'solid',            -- solid | segmented | thin
  hostile = '#FF5A5A',
  neutral = '#F2C94C',
  friendly = '#5EF0A0',
  elite = '#E8C040',
  numbers = true,                 -- damage numbers
  tags = true,                    -- name tags
  xp_bar = true,
  music = true,
  bar_anchor = { anchor = 'tc', dx = 0, dy = 0 },
}

local KINDS = {
  bar_style = 'choice', hostile = 'color', neutral = 'color', friendly = 'color',
  elite = 'color', numbers = 'bool', tags = 'bool', xp_bar = 'bool', music = 'bool',
  bar_anchor = 'anchor',
}
local CHOICES = { bar_style = { solid = true, segmented = true, thin = true } }
local ANCHORS = {
  tl = true, tc = true, tr = true, ml = true, mc = true, mr = true,
  bl = true, bc = true, br = true,
}

local function color(v)
  if type(v) ~= 'string' then return nil end
  if v:match('^#%x%x%x%x%x%x$') or v:match('^#%x%x%x%x%x%x%x%x$') then return v:upper() end
  return nil
end

local function offset(v)
  local n = tonumber(v)
  if not n or n ~= math.floor(n) or n < -200 or n > 200 then return nil end
  return n
end

-- One value, from `oss.look()` (a Lua value) or a text form.
local function read(key, v)
  local kind = KINDS[key]
  if kind == 'color' then return color(v) end
  if kind == 'bool' then
    if type(v) == 'boolean' then return v end
    if v == '1' then return true elseif v == '0' then return false end
    return nil
  end
  if kind == 'choice' then
    if type(v) == 'string' and CHOICES[key][v] then return v end
    return nil
  end
  if kind == 'anchor' then
    if type(v) == 'table' then
      local a, dx, dy = v.anchor, offset(v.dx or 0), offset(v.dy or 0)
      if ANCHORS[a] and dx and dy then return { anchor = a, dx = dx, dy = dy } end
      return nil
    end
    if type(v) ~= 'string' then return nil end
    local a, dx, dy = v:match('^(%l%l),(-?%d+),(-?%d+)$')
    if not a then a, dx, dy = v:match('^(%l%l)$'), '0', '0' end
    dx, dy = offset(dx), offset(dy)
    if ANCHORS[a] and dx and dy then return { anchor = a, dx = dx, dy = dy } end
    return nil
  end
  return nil
end

-- The look now: a table with every key of DEFAULTS.
function M.current()
  local out = {}
  for k, v in pairs(M.DEFAULTS) do out[k] = v end
  local from
  -- `oss.look` is newer than the editor stubs, so it is read by name
  local look_fn = oss[LOOK_FN]
  if type(look_fn) == 'function' then
    from = look_fn()
  elseif type(oss.settings) == 'function' then
    local s = oss.settings()
    if type(s) == 'table' then
      from = {}
      for k in pairs(KINDS) do from[k] = s['look.' .. k] end
    end
  end
  if type(from) == 'table' then
    for k in pairs(KINDS) do
      local v = read(k, from[k])
      if v ~= nil then out[k] = v end
    end
  end
  return out
end

-- Whether the client resolves the look itself (and calls `on_look`).
function M.client_has_look() return type(oss[LOOK_FN]) == 'function' end

-- The colour of an attitude.
function M.attitude(look, a)
  return look[a] or look.hostile
end

return M
