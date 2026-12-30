-- Asks the program for jobs, measures and sends the results. Counterpart: rust/examples/bench
local addon, ns = ...

local WIDTH, HEIGHT = 256, 384
local TOP = 60 -- pixels; the program looks for the picture there
local EVERY = 2 -- seconds between questions for a job

local link, screen, window, label
local job, frames, start, button, toggle
local off, waiting, since = false, false, 0

local function Percent(list, p)
    return list[math.max(1, math.ceil(#list * p / 100))]
end

local function Finish(problem)
    local result = { id = job.id, problem = problem }
    if not problem then
        local seconds = GetTime() - start
        table.sort(frames)
        result.fps = #frames / seconds
        result.frame50, result.frame99, result.frame100 = Percent(frames, 50), Percent(frames, 99), Percent(frames, 100)
        local stats = screen:Stats()
        for key, value in pairs(stats) do
            result[key] = value - job.before[key]
        end
    end
    job = nil
    screen:Stop()
    window:Hide()
    link:SetState(0, 0)
    return result
end

local Next

local function Run(new)
    if type(new) ~= "table" or not new.id then
        return
    end
    job, frames, start, button, toggle = new, {}, GetTime(), 0, GetTime()
    job.before = {}
    for key, value in pairs(screen:Stats()) do
        job.before[key] = value
    end
    local _, height = GetPhysicalScreenSize()
    window:SetScale(768 / height)
    window:SetSize(WIDTH * job.scale, HEIGHT * job.scale)
    window:Show()
    label:SetText("GnomeLink measures. /glb stop ends it.")
    if job.rate > 0 then
        screen:SetRate(job.rate)
        screen:Start()
    end
end

function Next(result)
    waiting = true
    link:Ask("job", result or {}, function(new)
        waiting = false
        Run(new)
    end, function()
        waiting = false
    end)
end

local main = CreateFrame("Frame")
main:RegisterEvent("ADDON_LOADED")
main:RegisterEvent("PLAYER_REGEN_DISABLED")
main:SetScript("OnEvent", function(_, event, name)
    if event == "PLAYER_REGEN_DISABLED" then
        if job then
            Next(Finish("combat"))
        end
    elseif name == addon then
        GnomeLinkBenchDB = GnomeLinkBenchDB or {}
        link = ns.GnomeLink.New("GLBE", { data = "GnomeLinkBench_Data", saved = GnomeLinkBenchDB })
        window = CreateFrame("Frame", nil, UIParent)
        window:SetFrameStrata("FULLSCREEN_DIALOG")
        window:SetIgnoreParentScale(true)
        window:SetPoint("TOPLEFT", UIParent, "TOPLEFT", 0, -TOP)
        window:Hide()
        label = window:CreateFontString(nil, "OVERLAY", "GameFontHighlight")
        label:SetPoint("TOPLEFT", window, "BOTTOMLEFT", 4, -4)
        screen = link:Screen(window, { width = WIDTH, height = HEIGHT })
        main:SetScript("OnUpdate", function(_, elapsed)
            if not job then
                since = since + elapsed
                if since > EVERY and not waiting and not off and not InCombatLockdown() then
                    since = 0
                    Next()
                end
                return
            end
            frames[#frames + 1] = elapsed * 1000
            local now = GetTime()
            if now - toggle > 0.5 then
                toggle, button = now, button + 1
            end
            link:SetState(1, button)
            if now - start >= job.secs then
                Next(Finish())
            end
        end)
    end
end)

SLASH_GNOMELINKBENCH1 = "/glb"
SlashCmdList.GNOMELINKBENCH = function(command)
    off = command == "stop"
    link:SetShown(not off)
    if off and job then
        Finish("stopped")
    end
    waiting = false
    print("GnomeLinkBench is " .. (off and "off" or "on") .. ".")
end
