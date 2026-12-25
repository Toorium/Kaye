--!strict
-- Made by Kaye. Plays what this model's animations do to its lights, effects and transparency:
-- switching effects on and off, letting out bursts, and every setting with keys. Call it from a
-- LocalScript, along with the animation:
--
--     local EffectPlayer = require(model.EffectPlayer)
--     EffectPlayer:Follow(track)     -- keeps in step with an AnimationTrack as it plays
--     EffectPlayer:Play("Intro")     -- or plays by itself, one by name or the first
--     EffectPlayer:Stop()            -- puts everything back as it was
--     EffectPlayer.Ended:Wait()      -- once one finishes or is stopped

local RunService = game:GetService("RunService")

type Column = { Target: number, Property: string, Kind: string, Width: number }
type Clip = {
	Name: string,
	Looping: boolean,
	Fps: number,
	Count: number,
	Columns: { Column },
	Fixed: { { Column: Column, Values: { number } } },
	Bursts: { { Target: number, Frame: number, Count: number } },
	Data: { string },
}

local clips: { Clip } = --[[CLIPS]]

local EffectPlayer = {}
local ended = Instance.new("BindableEvent")
EffectPlayer.Ended = ended.Event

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

local function target(index: number): any
	return (script:WaitForChild(`Target{index}`) :: ObjectValue).Value
end

local function value(kind: string, n: { number }): any
	if kind == "Switch" then
		return n[1] > 0.5
	elseif kind == "Color" then
		return Color3.new(n[1], n[2], n[3])
	elseif kind == "Vector" then
		return Vector3.new(n[1], n[2], n[3])
	elseif kind == "Range" then
		return NumberRange.new(math.min(n[1], n[2]), math.max(n[1], n[2]))
	elseif kind == "Pair" then
		return Vector2.new(n[1], n[2])
	elseif kind == "Place" then
		return CFrame.new(n[1], n[2], n[3], n[4], n[5], n[6], n[7])
	end
	return n[1]
end

local function find(name: string?): Clip
	for _, clip in clips do
		if clip.Name == name then
			return clip
		end
	end
	assert(not name, `This model has no effects for an animation called "{name}"`)
	return assert(clips[1], "This model has no animated effects")
end

function EffectPlayer.Stop(_self: any?)
	if giveBack then
		local finish = giveBack
		giveBack = nil
		finish()
		ended:Fire()
	end
end

-- `time` says how far in it is, in seconds, or nothing once it's over.
local function start(clip: Clip, time: () -> number?)
	EffectPlayer:Stop()
	local data = read(clip)
	local stride = 0
	for _, column in clip.Columns do
		stride += column.Width
	end
	local was: { { Of: any, Property: string, Value: any } } = {}
	local function keep(column: Column): any
		local of = target(column.Target)
		if of then
			table.insert(was, { Of = of, Property = column.Property, Value = of[column.Property] })
		end
		return of
	end
	local targets = {}
	for i, column in clip.Columns do
		targets[i] = keep(column)
	end
	for _, fixed in clip.Fixed do
		local of = keep(fixed.Column)
		if of then
			of[fixed.Column.Property] = value(fixed.Column.Kind, fixed.Values)
		end
	end
	local emitters = {}
	for i, burst in clip.Bursts do
		emitters[i] = target(burst.Target)
	end

	local last = -1
	local shown: { [number]: any } = {}
	local function step()
		local at = time()
		if not at then
			EffectPlayer:Stop()
			return
		end
		local position = math.clamp(at * clip.Fps, 0, clip.Count - 1)
		local frame = math.floor(position)
		-- Every burst since the last step, which can be on either side of where it goes round.
		for i, burst in clip.Bursts do
			local passed = if position >= last
				then burst.Frame > last and burst.Frame <= position
				else burst.Frame > last or burst.Frame <= position
			if passed and emitters[i] then
				emitters[i]:Emit(burst.Count)
			end
		end
		last = position
		local from = frame * stride
		local to = math.min(frame + 1, clip.Count - 1) * stride
		local offset = 0
		for i, column in clip.Columns do
			local part = if column.Kind == "Switch" then 0 else position - frame
			local numbers = table.create(column.Width)
			for k = 1, column.Width do
				local a, b = data[from + offset + k], data[to + offset + k]
				numbers[k] = a + (b - a) * part
			end
			offset += column.Width
			local now = value(column.Kind, numbers)
			if targets[i] and shown[i] ~= now then
				shown[i] = now
				targets[i][column.Property] = now
			end
		end
	end

	local running = RunService.Heartbeat:Connect(step)
	giveBack = function()
		running:Disconnect()
		for _, one in was do
			one.Of[one.Property] = one.Value
		end
	end
	step()
end

function EffectPlayer.Play(_self: any?, name: string?)
	local clip = find(name)
	local length = (clip.Count - 1) / clip.Fps
	local started = os.clock()
	start(clip, function()
		local at = os.clock() - started
		if clip.Looping and length > 0 then
			return at % length
		end
		return if at <= length then at else nil
	end)
end

-- Goes by the animation called `name`, or the one called what the track is, or the first.
function EffectPlayer.Follow(_self: any?, track: AnimationTrack, name: string?)
	local clip = nil
	for _, other in clips do
		if other.Name == (name or track.Name) then
			clip = other
		end
	end
	start(clip or find(name), function()
		return if track.IsPlaying then track.TimePosition else nil
	end)
end

return EffectPlayer
