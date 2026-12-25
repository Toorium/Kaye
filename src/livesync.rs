//! Live Sync: shows Kaye's pose on the same rig in an open Roblox Studio. No interface code.
//!
//! It goes through the MCP server that's built into Studio, which is a small program that
//! takes lines of JSON. No AI has any part in it. Studio gets a few lines of Luau that set each
//! joint's `Transform`, which is what an animation does too: it isn't saved with the place,
//! and adds nothing to Studio's undo list. Studio does forget its Redo with every call though,
//! even an empty one, so nothing is sent while the pose stays the same.
//!
//! Everything happens on threads of its own, and only the newest pose is ever sent, so Kaye
//! never waits for Studio.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::math::Xf;
use crate::scene::{BoneId, BoneLink, RigId, Scene};

/// Poses on their way at once. Studio answers each in a few hundredths of a second, so
/// waiting for every answer would make playing jerky.
const AHEAD: usize = 4;
/// How long Studio gets for the calls that look around and set up.
const PATIENCE: Duration = Duration::from_secs(20);
/// Studio takes the pose off by itself after hearing nothing for a while, in case Kaye
/// crashed. So a pose that's held still is sent again now and then.
const KEEP_ALIVE: Duration = Duration::from_secs(120);
const GIVE_UP: u32 = 300;
/// How much of a rig has to be in a model for the model to be offered.
const ENOUGH: f32 = 0.6;

/// A rig to look for in Studio.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub rig: RigId,
    pub name: String,
    pub joints: Vec<(BoneId, String)>,
}

/// Every rig that has joints an animation can move.
pub fn wanted(scene: &Scene) -> Vec<Wanted> {
    let rigs = (0..scene.rigs.len()).filter(|r| !scene.rigs[*r].removed && !scene.rigs[*r].kind.is_single());
    rigs.filter_map(|rig| {
        let mut seen = HashSet::new();
        let joints: Vec<_> = scene.joints(rig).into_iter().map(|b| (b, joint_name(scene, b))).filter(|(_, name)| seen.insert(name.clone())).collect();
        (!joints.is_empty()).then(|| Wanted { rig, name: scene.rigs[rig].name.clone(), joints })
    }).collect()
}

/// A name that's the same here and in Studio.
fn joint_name(scene: &Scene, bone: BoneId) -> String {
    match scene.bones[bone].link {
        BoneLink::Joint { part0, part1, .. } => format!("{}>{}", scene.parts[part0].name, scene.parts[part1].name),
        _ => scene.bones[bone].name.clone(),
    }
}

/// A model in Studio that looks like one of the rigs.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub studio: String,
    /// The place it's in, as Studio's window calls it.
    pub place: String,
    /// Where it is, such as `Workspace.Arena.Rig`.
    pub path: String,
    pub name: String,
    id: String,
    has: usize,
}

/// The models one rig could be, best first.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub rig: RigId,
    pub name: String,
    pub found: Vec<Found>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Finding Studio and the rigs in it.
    Looking,
    /// Several models fit, and someone has to say which. `choose` goes on from here.
    Choosing(Vec<Match>),
    /// Showing these rigs.
    Live(Vec<RigId>),
    Failed(Problem),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// There's no Studio on this computer, or it's too old.
    NoStudio,
    /// It's there, but no place is open, or the setting for it is off.
    NotOpen,
    NoRig,
    /// Studio or the rig went away.
    Lost,
}

impl Problem {
    pub fn text(self) -> &'static str {
        match self {
            Self::NoStudio => "Kaye can't find Roblox Studio on this computer.",
            Self::NotOpen => "Open your place in Roblox Studio, then turn on Assistant > ... > Manage MCP Servers > Enable Studio as MCP server.",
            Self::NoRig => "Your rig isn't in the open place. Drag it from the Workspace into Studio first.",
            Self::Lost => "Live Sync ended, because the rig or Studio went away.",
        }
    }
}

/// The two ends of the line to Studio's MCP server.
pub struct Line {
    pub from: Box<dyn BufRead + Send>,
    pub to: Box<dyn Write + Send>,
    pub program: Option<std::process::Child>,
}

/// Starts the program that Studio keeps for this.
pub fn open_line() -> Result<Line, Problem> {
    let mut command = command().ok_or(Problem::NoStudio)?;
    let mut program = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| Problem::NoStudio)?;
    let (from, to) = (program.stdout.take().ok_or(Problem::NoStudio)?, program.stdin.take().ok_or(Problem::NoStudio)?);
    Ok(Line { from: Box::new(BufReader::new(from)), to: Box::new(to), program: Some(program) })
}

/// As https://create.roblox.com/docs/studio/mcp says to start it.
#[cfg(windows)]
fn command() -> Option<Command> {
    use std::os::windows::process::CommandExt;
    /// So no console window comes up.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let file = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Roblox").join("mcp.bat");
    file.is_file().then(|| {
        let mut command = Command::new("cmd.exe");
        command.arg("/c").arg(file).creation_flags(CREATE_NO_WINDOW);
        command
    })
}

#[cfg(not(windows))]
fn command() -> Option<Command> {
    let file = std::path::Path::new("/Applications/RobloxStudio.app/Contents/MacOS/StudioMCP");
    file.is_file().then(|| Command::new(file))
}

struct Shared {
    now: Mutex<Now>,
    changed: Condvar,
}

struct Now {
    state: State,
    chosen: Option<Vec<(RigId, Found)>>,
    /// The newest pose of every rig, which is taken when it's sent.
    pose: Option<Vec<(RigId, String)>>,
    stop: bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Live Sync while it's on. Dropping it puts the rigs back.
pub struct LiveSync {
    pub wanted: Vec<Wanted>,
    shared: Arc<Shared>,
    last: Option<Vec<(RigId, String)>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl LiveSync {
    pub fn start(wanted: Vec<Wanted>, open: impl FnOnce() -> Result<Line, Problem> + Send + 'static, wake: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Shared { now: Mutex::new(Now { state: State::Looking, chosen: None, pose: None, stop: false }), changed: Condvar::new() });
        let (theirs, rigs) = (shared.clone(), wanted.clone());
        let worker = std::thread::spawn(move || {
            if let Err(problem) = work(&theirs, &rigs, open, &wake) {
                theirs.lock().state = State::Failed(problem);
            }
            wake();
        });
        Self { wanted, shared, last: None, worker: Some(worker) }
    }

    pub fn state(&self) -> State {
        self.shared.lock().state.clone()
    }

    /// Answers `State::Choosing`. Rigs left out aren't shown.
    pub fn choose(&self, chosen: Vec<(RigId, Found)>) {
        let mut now = self.shared.lock();
        (now.chosen, now.state) = (Some(chosen), State::Looking);
        drop(now);
        self.shared.changed.notify_all();
    }

    /// Shows the scene as it is now, if that's any different.
    pub fn show(&mut self, scene: &Scene) {
        let State::Live(rigs) = self.state() else { return };
        let poses: Vec<_> = self.wanted.iter().filter(|w| rigs.contains(&w.rig)).map(|w| (w.rig, pose(w.joints.iter().map(|(b, _)| scene.bones[*b].output())))).collect();
        if self.last.as_ref() != Some(&poses) {
            self.last = Some(poses.clone());
            self.shared.lock().pose = Some(poses);
            self.shared.changed.notify_all();
        }
    }
}

impl Drop for LiveSync {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.changed.notify_all();
        // Only waited for when there's something to put back, and that has a limit of its own.
        if matches!(self.state(), State::Live(_)) && let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Seven numbers for each joint: where, then how it's turned.
fn pose(joints: impl Iterator<Item = Xf>) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for xf in joints {
        let turn = xf.rot.normalize();
        for (number, places) in xf.pos.to_array().into_iter().map(|n| (n, 1e4)).chain(turn.to_array().into_iter().map(|n| (n, 1e5))) {
            // Anything broken would stop the whole rig over there. Adding zero makes a -0 the
            // same as 0, or a pose that's held could look like a new one.
            let number = if number.is_finite() { (number * places).round() / places + 0.0 } else { 0.0 };
            let _ = write!(text, "{number},");
        }
    }
    text.pop();
    text
}

/// The line to Studio, from the thread that sends. Answers come in on another.
struct Client {
    to: Box<dyn Write + Send>,
    answers: Receiver<(u64, Value)>,
    next: u64,
}

impl Client {
    fn send(&mut self, method: &str, params: Value) -> Result<u64, Problem> {
        self.next += 1;
        self.write(&json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params }))?;
        Ok(self.next)
    }

    fn write(&mut self, message: &Value) -> Result<(), Problem> {
        writeln!(self.to, "{message}").and_then(|()| self.to.flush()).map_err(|_| Problem::Lost)
    }

    fn ask(&mut self, method: &str, params: Value) -> Result<Value, Problem> {
        let id = self.send(method, params)?;
        let until = Instant::now() + PATIENCE;
        loop {
            match self.answers.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok((answered, answer)) if answered == id => return Ok(answer),
                Ok(_) => {}
                Err(_) => return Err(Problem::Lost),
            }
        }
    }

    fn run(studio: &str, code: &str) -> Value {
        json!({ "name": "execute_luau", "arguments": { "studio_id": studio, "datamodel_type": "Edit", "code": code } })
    }

    /// What some Luau returned, or `None` if it failed.
    fn luau(&mut self, studio: &str, code: &str) -> Result<Option<String>, Problem> {
        self.ask("tools/call", Self::run(studio, code)).map(|a| words(&a))
    }
}

/// The text of a tool's answer, unless it's an error.
fn words(answer: &Value) -> Option<String> {
    let result = answer.get("result").filter(|r| r["isError"] != true)?;
    Some(result["content"].as_array()?.iter().filter_map(|c| c["text"].as_str()).collect())
}

fn listen(mut from: Box<dyn BufRead + Send>, answers: &Sender<(u64, Value)>) {
    let mut line = String::new();
    while from.read_line(&mut line).is_ok_and(|n| n > 0) {
        if let Ok(message) = serde_json::from_str::<Value>(&line)
            && let Some(id) = message["id"].as_u64().filter(|_| message.get("method").is_none())
            && answers.send((id, message)).is_err()
        {
            return;
        }
        line.clear();
    }
}

fn work(shared: &Shared, wanted: &[Wanted], open: impl FnOnce() -> Result<Line, Problem>, wake: &dyn Fn()) -> Result<(), Problem> {
    let Line { from, to, program } = open()?;
    let (tx, answers) = channel();
    std::thread::spawn(move || listen(from, &tx));
    let mut client = Client { to, answers, next: 0 };
    let outcome = converse(shared, wanted, &mut client, wake);
    // It ends by itself once nothing more can come.
    drop(client);
    if let Some(mut program) = program {
        let started = Instant::now();
        while matches!(program.try_wait(), Ok(None)) && started.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = program.kill();
        let _ = program.wait();
    }
    outcome
}

fn converse(shared: &Shared, wanted: &[Wanted], client: &mut Client, wake: &dyn Fn()) -> Result<(), Problem> {
    client.ask("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "Kaye", "version": env!("CARGO_PKG_VERSION") } })).map_err(|_| Problem::NoStudio)?;
    client.write(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))?;
    let set = |state| {
        shared.lock().state = state;
        wake();
    };

    let matches = look(client, wanted)?;
    let chosen = match settle(&matches) {
        Some(chosen) => chosen,
        None => {
            set(State::Choosing(matches));
            let mut now = shared.lock();
            loop {
                if now.stop {
                    return Ok(());
                }
                if let Some(chosen) = now.chosen.take() {
                    break chosen;
                }
                now = shared.changed.wait(now).unwrap_or_else(PoisonError::into_inner);
            }
        }
    };
    if chosen.is_empty() {
        return Err(Problem::NoRig);
    }

    // Each open place gets its own rigs.
    let session = format!("{}-{:x}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_nanos()));
    let mut places: Vec<(String, Vec<RigId>)> = Vec::new();
    for (rig, found) in &chosen {
        match places.iter_mut().find(|(studio, _)| *studio == found.studio) {
            Some((_, rigs)) => rigs.push(*rig),
            None => places.push((found.studio.clone(), vec![*rig])),
        }
    }
    let mut ready = true;
    for (studio, rigs) in &places {
        let targets: Vec<Value> = rigs.iter().filter_map(|rig| {
            let found = &chosen.iter().find(|(r, _)| r == rig)?.1;
            let joints: Vec<&str> = wanted.iter().find(|w| w.rig == *rig)?.joints.iter().map(|(_, name)| name.as_str()).collect();
            Some(json!({ "id": found.id, "joints": joints }))
        }).collect();
        let code = format!("local SESSION, GIVE_UP, TARGETS = {}, {GIVE_UP}, {}\n{SET_UP}", luau_text(&session), luau_text(&json!(targets).to_string()));
        ready &= client.luau(studio, &code)?.as_deref() == Some("ready");
    }
    let outcome = if ready && !shared.lock().stop {
        set(State::Live(chosen.iter().map(|(rig, _)| *rig).collect()));
        show_all(shared, client, &places, &session)
    } else {
        Err(Problem::Lost)
    };
    // Puts every rig back, whichever way it ended.
    let ids: Vec<_> = places.iter().filter_map(|(studio, _)| client.send("tools/call", Client::run(studio, &format!("local k = _G.KayeLiveSync if k then k.stop({}) end return 'stopped'", luau_text(&session)))).ok()).collect();
    let until = Instant::now() + Duration::from_millis(1500);
    let mut left: HashSet<u64> = ids.into_iter().collect();
    while !left.is_empty() {
        match client.answers.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok((id, _)) => left.remove(&id),
            Err(_) => break,
        };
    }
    outcome
}

/// Finds each rig in every place that's open.
fn look(client: &mut Client, wanted: &[Wanted]) -> Result<Vec<Match>, Problem> {
    #[derive(Deserialize)]
    struct Studio {
        id: String,
        #[serde(default)]
        name: String,
    }
    #[derive(Deserialize)]
    struct Seen {
        rig: usize,
        id: String,
        path: String,
        name: String,
        has: usize,
    }
    let listed = client.ask("tools/call", json!({ "name": "list_roblox_studios", "arguments": {} }))?;
    let studios: Vec<Studio> = words(&listed).and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| serde_json::from_value(v["studios"].clone()).ok()).unwrap_or_default();
    let names: Vec<Vec<&str>> = wanted.iter().map(|w| w.joints.iter().map(|(_, n)| n.as_str()).collect()).collect();
    let code = format!("local WANTED, ENOUGH = {}, {ENOUGH}\n{LOOK}", luau_text(&json!(names).to_string()));
    let mut matches: Vec<Match> = wanted.iter().map(|w| Match { rig: w.rig, name: w.name.clone(), found: Vec::new() }).collect();
    let mut answered = false;
    for studio in studios {
        // One on its start page has no place to look in.
        let Some(text) = client.luau(&studio.id, &code)? else { continue };
        answered = true;
        for seen in serde_json::from_str::<Vec<Seen>>(&text).unwrap_or_default() {
            if let Some(entry) = matches.get_mut(seen.rig) {
                entry.found.push(Found { studio: studio.id.clone(), place: studio.name.clone(), path: seen.path, name: seen.name, id: seen.id, has: seen.has });
            }
        }
    }
    if !answered {
        return Err(Problem::NotOpen);
    }
    for entry in &mut matches {
        let name = entry.name.clone();
        entry.found.sort_by_key(|f| (std::cmp::Reverse(f.has), f.name != name));
    }
    matches.retain(|m| !m.found.is_empty());
    if matches.is_empty() { Err(Problem::NoRig) } else { Ok(matches) }
}

/// Which model each rig is, when there's no doubt about any of them.
fn settle(matches: &[Match]) -> Option<Vec<(RigId, Found)>> {
    let mut chosen: Vec<(RigId, Found)> = Vec::new();
    for entry in matches {
        let best = entry.found.first()?;
        let rank = |f: &Found| (f.has, f.name == entry.name);
        let unsure = entry.found.get(1).is_some_and(|next| rank(next) == rank(best));
        let taken = chosen.iter().any(|(_, f)| (&f.studio, &f.id) == (&best.studio, &best.id));
        if unsure || taken {
            return None;
        }
        chosen.push((entry.rig, best.clone()));
    }
    Some(chosen)
}

/// Sends poses until it's told to stop.
fn show_all(shared: &Shared, client: &mut Client, places: &[(String, Vec<RigId>)], session: &str) -> Result<(), Problem> {
    let mut under_way: HashSet<u64> = HashSet::new();
    let mut held: Vec<(RigId, String)> = Vec::new();
    let mut sent = Instant::now();
    let mut heard = Instant::now();
    loop {
        // Takes in answers, and waits for one when Studio has enough to do.
        loop {
            let full = under_way.len() >= AHEAD * places.len();
            let answer = client.answers.recv_timeout(if full { Duration::from_millis(50) } else { Duration::ZERO });
            match answer {
                Ok((id, answer)) => {
                    heard = Instant::now();
                    if under_way.remove(&id) && words(&answer).as_deref() != Some("shown") {
                        return Err(Problem::Lost);
                    }
                }
                Err(RecvTimeoutError::Timeout) if !full => break,
                // Studio can be busy with something else, and Kaye may be closing meanwhile.
                Err(RecvTimeoutError::Timeout) if shared.lock().stop => return Ok(()),
                Err(RecvTimeoutError::Timeout) if heard.elapsed() < PATIENCE => {}
                Err(_) => return Err(Problem::Lost),
            }
        }
        let pose = {
            let mut now = shared.lock();
            if now.stop {
                return Ok(());
            }
            if now.pose.is_none() {
                // Short while answers are still coming, so one that says it's over is seen.
                let wait = if under_way.is_empty() { KEEP_ALIVE.saturating_sub(sent.elapsed()) } else { Duration::from_millis(30) };
                now = shared.changed.wait_timeout(now, wait).unwrap_or_else(PoisonError::into_inner).0;
            }
            if now.stop {
                return Ok(());
            }
            now.pose.take()
        };
        match pose {
            Some(pose) => held = pose,
            None if sent.elapsed() < KEEP_ALIVE => continue,
            None => {}
        }
        for (studio, rigs) in places {
            let poses: Vec<&str> = rigs.iter().map(|rig| held.iter().find(|(r, _)| r == rig).map_or("", |(_, p)| p.as_str())).collect();
            let code = format!("local k = _G.KayeLiveSync return k and k.show({}, {}) or 'lost'", luau_text(session), luau_text(&poses.join(";")));
            under_way.insert(client.send("tools/call", Client::run(studio, &code))?);
        }
        sent = Instant::now();
        if under_way.len() == places.len() {
            heard = sent;
        }
    }
}

/// Text as Luau writes it, whatever is in it.
fn luau_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What both of the longer scripts start with: a joint's name as `joint_name` makes it.
macro_rules! naming {
    () => {
        r#"
local function nameOf(joint)
	local a, b
	if joint:IsA("Bone") then
		return joint.Name
	elseif joint:IsA("Motor6D") then
		a, b = joint.Part0, joint.Part1
	elseif joint:IsA("AnimationConstraint") then
		a, b = joint.Attachment0 and joint.Attachment0.Parent, joint.Attachment1 and joint.Attachment1.Parent
	end
	return a and b and a.Name .. ">" .. b.Name
end
"#
    };
}

/// Finds the models that have most of a rig's joints. One that only holds such a model, like
/// a map, is left out.
const LOOK: &str = concat!(
    naming!(),
    r#"
local Http = game:GetService("HttpService")
local wanted = Http:JSONDecode(WANTED)
local rigsWith = {}
for rig, names in wanted do
	for _, name in names do
		rigsWith[name] = rigsWith[name] or {}
		table.insert(rigsWith[name], rig)
	end
end
local counts = {}
for i, joint in workspace:GetDescendants() do
	local name = nameOf(joint)
	for _, rig in name and rigsWith[name] or {} do
		local up = joint.Parent
		while up and up ~= workspace do
			if up:IsA("Model") then
				counts[up] = counts[up] or {}
				counts[up][rig] = counts[up][rig] or {}
				counts[up][rig][name] = true
			end
			up = up.Parent
		end
	end
	if i % 20000 == 0 then
		task.wait()
	end
end
local has = {}
for model, rigs in counts do
	has[model] = {}
	for rig, names in rigs do
		local n = 0
		for _ in names do
			n += 1
		end
		if n >= #wanted[rig] * ENOUGH then
			has[model][rig] = n
		end
	end
end
local found = {}
for model, rigs in has do
	for rig, n in rigs do
		local holds = false
		for other, others in has do
			if others[rig] and others[rig] >= n and other:IsDescendantOf(model) then
				holds = true
				break
			end
		end
		if not holds then
			table.insert(found, { rig = rig - 1, id = model:GetDebugId(), path = model:GetFullName(), name = model.Name, has = n })
		end
	end
end
table.sort(found, function(a, b) return a.path < b.path end)
return #found == 0 and "[]" or Http:JSONEncode(found)
"#
);

/// Leaves two functions behind in Studio: one shows a pose and the other puts everything back.
const SET_UP: &str = concat!(
    naming!(),
    r#"
if _G.KayeLiveSync then
	_G.KayeLiveSync.stop()
end
local wanted = {}
for i, target in game:GetService("HttpService"):JSONDecode(TARGETS) do
	wanted[target.id] = { index = i, names = target.joints }
end
local rigs, count = {}, 0
for _, model in workspace:GetDescendants() do
	local want = model:IsA("Model") and wanted[model:GetDebugId()]
	if want then
		local byName = {}
		for _, joint in model:GetDescendants() do
			local name = nameOf(joint)
			if name and not byName[name] then
				byName[name] = joint
			end
		end
		local rig = { model = model, joints = {}, before = {}, size = #want.names, animator = model:FindFirstChildWhichIsA("Animator", true) }
		for i, name in want.names do
			local joint = byName[name]
			if joint then
				rig.joints[i] = joint
				rig.before[joint] = joint.Transform
			end
		end
		if not rig.animator then
			-- Something has to tell Studio to move the parts. It isn't saved with the place.
			rig.own = Instance.new("AnimationController")
			rig.own.Name = "KayeLiveSync"
			rig.own.Archivable = false
			rig.animator = Instance.new("Animator")
			rig.animator.Parent = rig.own
			rig.own.Parent = model
		end
		rigs[want.index] = rig
		count += 1
	end
end

local sync = { heard = os.clock() }
function sync.show(session, poses)
	if session ~= SESSION then
		return "lost"
	end
	sync.heard = os.clock()
	for index, pose in string.split(poses, ";") do
		local rig = rigs[index]
		if not rig or not rig.model:IsDescendantOf(workspace) then
			return "lost"
		end
		local n = pose ~= "" and string.split(pose, ",") or {}
		for i = 1, #n // 7 do
			local joint, at = rig.joints[i], i * 7 - 6
			if joint and joint.Parent then
				joint.Transform = CFrame.new(
					tonumber(n[at]) :: number, tonumber(n[at + 1]) :: number, tonumber(n[at + 2]) :: number,
					tonumber(n[at + 3]) :: number, tonumber(n[at + 4]) :: number, tonumber(n[at + 5]) :: number, tonumber(n[at + 6]) :: number
				)
			end
		end
		if rig.animator.Parent then
			rig.animator:StepAnimations(0)
		end
	end
	return "shown"
end
function sync.stop(session)
	if session and session ~= SESSION or _G.KayeLiveSync ~= sync then
		return
	end
	_G.KayeLiveSync = nil
	for _, rig in rigs do
		for joint, transform in rig.before do
			if joint.Parent then
				joint.Transform = transform
			end
		end
		if rig.animator.Parent and rig.model:IsDescendantOf(workspace) then
			rig.animator:StepAnimations(0)
		end
		if rig.own then
			rig.own:Destroy()
		end
	end
end
_G.KayeLiveSync = sync
if count == 0 then
	sync.stop()
	return "gone"
end
task.spawn(function()
	while _G.KayeLiveSync == sync do
		if os.clock() - sync.heard > GIVE_UP then
			sync.stop()
		end
		task.wait(5)
	end
end)
return "ready"
"#
);
