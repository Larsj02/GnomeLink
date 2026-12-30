-- The smallest addon with a picture: the program gets your mouse position and draws a dot there.
-- Start the other side with: cargo run --release --example hello
local addon, ns = ...

local SIZE = 256

local window = CreateFrame("Frame", "GnomeLinkExampleWindow", UIParent)
window:SetSize(SIZE, SIZE)
window:SetPoint("RIGHT", -100, 0)
window:Hide()
window:RegisterEvent("ADDON_LOADED")
window:SetScript("OnEvent", function(self, _, name)
    if name ~= addon then
        return
    end
    self:UnregisterAllEvents()
    GnomeLinkExampleDB = GnomeLinkExampleDB or {}
    local link = ns.GnomeLink.New("GLEX", { data = "GnomeLinkExample_Data", saved = GnomeLinkExampleDB })
    local screen = link:Screen(self, { width = SIZE, height = SIZE })

    self:SetScript("OnUpdate", function()
        local x, y = GetCursorPosition()
        local scale = self:GetEffectiveScale()
        x, y = x / scale - self:GetLeft(), self:GetTop() - y / scale
        if x >= 0 and y >= 0 and x < SIZE and y < SIZE then
            link:SetState(x, y)
        end
    end)

    SLASH_GNOMELINKEXAMPLE1 = "/gnomelink"
    SlashCmdList.GNOMELINKEXAMPLE = function(text)
        if self:IsShown() then
            screen:Stop()
            return self:Hide()
        end
        link:Ask("hello", { name = text ~= "" and text or UnitName("player") }, function(answer)
            print("The program says: " .. answer)
            self:Show()
            screen:Start()
        end, function(reason)
            print("No answer: " .. reason)
        end)
    end
end)
