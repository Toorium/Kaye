--!strict
-- Made by Kaye. Plays this camera's animations on the player's screen, with their field of view
-- and effects. Call it from a LocalScript:
--
--     local CameraPlayer = require(workspace["Camera Rig"].CameraPlayer)
--     CameraPlayer:Play()            -- the first animation
--     CameraPlayer:Play("Intro")     -- one by name
--     CameraPlayer:Stop()            -- gives the camera back early
--     CameraPlayer.Ended:Wait()      -- once one finishes or is stopped
--
-- It plays from wherever the rig's RootPart is, so move that to move the whole shot.

local Lighting = game:GetService("Lighting")
local RunService = game:GetService("RunService")

local STEP = "KayeCamera"
local NUMBERS_FOR_SPOT = 7

type Column = { Class: string, Property: string, Width: number }
type Clip = {
	Name: string,
	Looping: boolean,
	Fps: number,
	Count: number,
	Columns: { Column },
	Fixed: { { Column: Column, Values: { number } } },
	-- Frames the picture cuts right after, rather than gliding on to the next.
	Cuts: { [number]: boolean },
	Data: { string },
}

local clips: { Clip } = --[[CLIPS]]

local CameraPlayer = {}
local ended = Instance.new("BindableEvent")
CameraPlayer.Ended = ended.Event

local rig = script.Parent
local rows: { [Clip]: { number } } = {}
local giveBack: (() -> ())? = nil

-- The numbers for every frame, one row after another.
local function read(clip: Clip): { number }
	local found = rows[clip]
	if not found then
		found = {}
		for _, name in clip.Data do
			local part = require(script:WaitForChild(name)) :: { number }
			table.move(part, 1, #part, #found + 1, found)
		end
		rows[clip] = found
	end
	return found
end

local function set(effects: { [string]: Instance }, camera: Camera, column: Column, a: number, b: number?, c: number?)
	if column.Class == "Camera" then
		camera.FieldOfView = a
		return
	end
	local effect = (if column.Class == "Lighting"
		then Lighting
		elseif column.Class == "Atmosphere" then Lighting:FindFirstChildOfClass("Atmosphere")
		else effects[column.Class]) :: any
	if not effect then
		return
	elseif column.Width == 3 then
		effect[column.Property] = Color3.new(a, b, c)
	elseif column.Property == "GlobalShadows" then
		effect.GlobalShadows = a > 0.5
	elseif column.Property == "TonemapperPreset" then
		effect.TonemapperPreset = if a > 0.5 then Enum.TonemapperPreset.Retro else Enum.TonemapperPreset.Default
	else
		effect[column.Property] = a
	end
end

function CameraPlayer.Stop(_self: any?)
	if giveBack then
		local finish = giveBack
		giveBack = nil
		finish()
		ended:Fire()
	end
end

function CameraPlayer.Play(_self: any?, name: string?)
	assert(RunService:IsClient(), "CameraPlayer:Play() moves a player's own camera, so call it from a LocalScript")
	local clip = clips[1]
	if name then
		for _, other in clips do
			if other.Name == name then
				clip = other
				break
			end
		end
		assert(clip and clip.Name == name, `This camera has no animation called "{name}"`)
	end
	assert(clip, "This camera has no animations")
	CameraPlayer:Stop()

	local data = read(clip)
	local stride = NUMBERS_FOR_SPOT
	for _, column in clip.Columns do
		stride += column.Width
	end
	local root = rig:WaitForChild("RootPart") :: BasePart
	-- Another may have started while this one waited.
	CameraPlayer:Stop()
	local camera = workspace.CurrentCamera
	local kind, subject, view, spot = camera.CameraType, camera.CameraSubject, camera.FieldOfView, camera.CFrame

	local effects: { [string]: Instance } = {}
	local folder = rig:FindFirstChild("Effects")
	if folder then
		for _, effect in folder:GetChildren() do
			local copy = effect:Clone()
			copy.Parent = Lighting
			effects[effect.ClassName] = copy
		end
	end
	-- The game's own light, which the animation can change but has to give back.
	local air = Lighting:FindFirstChildOfClass("Atmosphere")
	local lit: { { Of: any, Property: string, Was: any } } = {}
	local function keep(column: Column)
		local of: any = if column.Class == "Lighting" then Lighting elseif column.Class == "Atmosphere" then air else nil
		if of then
			table.insert(lit, { Of = of, Property = column.Property, Was = of[column.Property] })
		end
	end
	for _, column in clip.Columns do
		keep(column)
	end
	for _, fixed in clip.Fixed do
		keep(fixed.Column)
	end
	for _, fixed in clip.Fixed do
		set(effects, camera, fixed.Column, fixed.Values[1], fixed.Values[2], fixed.Values[3])
	end

	local function spotAt(at: number): CFrame
		return CFrame.new(data[at + 1], data[at + 2], data[at + 3], data[at + 4], data[at + 5], data[at + 6], data[at + 7])
	end

	local length = (clip.Count - 1) / clip.Fps
	local started = os.clock()
	local function step()
		local at = os.clock() - started
		if clip.Looping and length > 0 then
			at %= length
		elseif at >= length then
			CameraPlayer:Stop()
			return
		end
		local frame = math.floor(at * clip.Fps)
		local part = if clip.Cuts[frame] then 0 else at * clip.Fps - frame
		local from = frame * stride
		local to = math.min(frame + 1, clip.Count - 1) * stride
		camera.CameraType = Enum.CameraType.Scriptable
		camera.CFrame = root.CFrame * spotAt(from):Lerp(spotAt(to), part)
		local offset = NUMBERS_FOR_SPOT
		for _, column in clip.Columns do
			local function number(i: number): number
				local a, b = data[from + offset + i], data[to + offset + i]
				return a + (b - a) * part
			end
			if column.Width == 3 then
				set(effects, camera, column, number(1), number(2), number(3))
			else
				set(effects, camera, column, number(1))
			end
			offset += column.Width
		end
	end

	giveBack = function()
		RunService:UnbindFromRenderStep(STEP)
		for _, effect in effects do
			effect:Destroy()
		end
		for _, one in lit do
			one.Of[one.Property] = one.Was
		end
		camera.CameraType, camera.CameraSubject, camera.FieldOfView, camera.CFrame = kind, subject, view, spot
	end
	RunService:BindToRenderStep(STEP, Enum.RenderPriority.Camera.Value + 1, step)
	step()
end

return CameraPlayer
