-- A very small WoW: only what GnomeLink uses. Everything unknown is an error.
local M, frames, textures = {}, {}, {}
clock, width, height, fps = 100, 1920, 1080, 60
for _, n in ipairs({ "SetFrameStrata", "SetIgnoreParentScale", "SetWordWrap", "SetAlpha", "SetTexCoord", "SetScale" }) do M[n] = function() end end
local function new(kind, parent)
  local f = setmetatable({ kind = kind, parent = parent, scripts = {}, shown = true, x = 0, y = 0 }, { __index = M })
  frames[#frames + 1] = f
  return f
end
function M.CreateTexture(s) local t = new("Texture", s) textures[#textures + 1] = t return t end
function M.CreateFontString(s) return new("FontString", s) end
function M.SetScript(s, n, f) s.scripts[n] = f end
function M.SetSize(s, w, h) s.w, s.h = w, h end
function M.SetPoint(s, _, _, _, x, y) s.x, s.y = x or 0, -(y or 0) end
function M.SetAllPoints() end
function M.SetText(s, t) s.text = t end
function M.SetFont(s, file) s.font = file if file:find("%.ttf$") then return font_load(file) end return true end
function M.GetStringWidth(s) return s.font:find("%.ttf$") and font_width(s.font, s.text) or 5 end
function M.SetColorTexture(s, r, g, b) s.r, s.g, s.b = r, g, b end
function M.SetDrawLayer(s, _, n) s.layer = n end
function M.Show(s) s.shown = true end
function M.Hide(s) s.shown = false end
function M.SetShown(s, on) s.shown = on and true or false end
function M.IsShown(s) return s.shown end
function M.IsVisible(s) return s.shown and (not s.parent or s.parent:IsVisible()) end
function M.SetTexture(s, file) s.picture = file and picture_load(file) or nil end
function M.IsObjectLoaded(s) return s.picture ~= nil and picture_ready(s.picture) end
function CreateFrame(_, _, parent) return new("Frame", parent) end
function M.RegisterEvent(s, event) s.events = s.events or {} s.events[event] = true end
function M.IsEventRegistered(s, event) return s.events ~= nil and s.events[event] == true end
function M.GetScript(s, n) return s.scripts[n] end
function M.UnregisterAllEvents(s) s.events = {} end
function fire(event, ...)
  for _, f in ipairs({ unpack(frames) }) do
    if f.events and f.events[event] then f.scripts.OnEvent(f, event, ...) end
  end
end
function InCombatLockdown() return false end
SlashCmdList = {}
UIParent = CreateFrame("Frame")
function GetPhysicalScreenSize() return width, height end
function GetTime() return clock end
time = function() return 1767000000 + clock end
Enum = { CompressionMethod = { Zlib = 1 } }
C_EncodingUtil = { CompressString = zip, DecompressString = unzip, SerializeJSON = to_json, DeserializeJSON = from_json }
function step(seconds)
  clock = clock + seconds
  for _, f in ipairs({ unpack(frames) }) do
    if f.scripts.OnUpdate and f:IsVisible() then f.scripts.OnUpdate(f, seconds) end
  end
end
-- What stands on the screen: small colored squares, and the picture in front. Layers 0 and 1 are behind a dark cover.
function squares()
  local out = {}
  for _, t in ipairs(textures) do
    if t.w == 2 and t:IsVisible() then
      local n = #out
      out[n + 1], out[n + 2] = t.parent.x + t.x, t.parent.y + t.y
      out[n + 3] = math.floor(t.r * 255 + 0.5) * 65536 + math.floor(t.g * 255 + 0.5) * 256 + math.floor(t.b * 255 + 0.5)
    end
  end
  return out
end
function front()
  local best
  for _, t in ipairs(textures) do
    if t.picture and (t.layer or 0) > 1 and t:IsVisible() and t:IsObjectLoaded() and (not best or t.layer > best.layer) then best = t end
  end
  return best and best.picture
end
