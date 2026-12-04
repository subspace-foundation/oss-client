---@meta
-- lua-sandbox 0.2.0
--
-- What every Open SubSpace script has besides the base library: timers.
-- Editor stubs for the Lua language server (LuaLS); the host provides the
-- real functions. See the Lua sandbox page of the extension spec.

---@class timer
timer = {}

--- Calls `fn` once, `ms` milliseconds of host time from now. `ms` is at
--- least 10. At most 8 timers are active at once per script.
---@param ms number
---@param fn fun()
---@return integer id
function timer.after(ms, fn) end

--- Calls `fn` every `ms` milliseconds of host time. `ms` is at least 10.
--- At most 8 timers are active at once per script.
---@param ms number
---@param fn fun()
---@return integer id
function timer.every(ms, fn) end

--- Stops a timer, and returns whether it was active.
---@param id integer
---@return boolean
function timer.cancel(id) end
