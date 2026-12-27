//! Publish to Roblox: sends an animation, model or picture up as a new asset with the Open Cloud Assets API, and
//! waits for the ID it gets. No interface code.
//!
//! Roblox says who a key belongs to and what it may do, so nobody has to type their own ID,
//! and a key that can't upload is caught before anything is sent. An upload answers with an
//! operation, which is asked about until Roblox is done with the file.

use std::time::Duration;

use serde_json::{Value, json};

use crate::login::{Login, Pass};

/// The most Roblox takes in one upload.
const MOST_BYTES: usize = 20 * 1024 * 1024;
/// How long Roblox can take over an upload before Kaye stops asking.
const PATIENCE: Duration = Duration::from_secs(90);
/// The longest name and description Roblox takes.
pub const NAME_LENGTH: usize = 50;
pub const DESCRIPTION_LENGTH: usize = 1000;

/// Where to reach Roblox. Tests point it at a stand-in.
#[derive(Clone, Debug)]
pub struct Servers {
    pub cloud: String,
    pub groups: String,
    /// How long to wait before asking about an upload again.
    pub pause: Duration,
}

impl Default for Servers {
    fn default() -> Self {
        Self { cloud: "https://apis.roblox.com".to_string(), groups: "https://groups.roblox.com".to_string(), pause: Duration::from_millis(1200) }
    }
}

/// Roblox itself, unless a test build is pointed at a stand-in.
pub fn servers() -> Servers {
    #[cfg(feature = "devtools")]
    if let Ok(url) = std::env::var("KAYE_ROBLOX_URL") {
        return Servers { cloud: url.clone(), groups: url, ..Servers::default() };
    }
    Servers::default()
}

/// Whose the published animation is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Creator {
    /// The one whose key it is.
    #[default]
    Me,
    Group(u64),
}

/// Who's publishing, with the groups they're in, highest role first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub user: u64,
    pub groups: Vec<Group>,
    /// Whether they can download too, which sending a model needs.
    pub downloads: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub id: u64,
    pub name: String,
}

/// What's being sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An animation, as a `.rbxm` file.
    Animation,
    /// A model, as a `.glb` file.
    Glb,
    Png,
    Jpeg,
}

impl Kind {
    fn asset(self) -> &'static str {
        match self {
            Self::Animation => "Animation",
            Self::Glb => "Model",
            Self::Png | Self::Jpeg => "Image",
        }
    }

    /// What the file is called, and its media type.
    fn file(self) -> (&'static str, &'static str) {
        match self {
            Self::Animation => ("animation.rbxm", "model/x-rbxm"),
            Self::Glb => ("model.glb", "model/gltf-binary"),
            Self::Png => ("picture.png", "image/png"),
            Self::Jpeg => ("picture.jpg", "image/jpeg"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Upload {
    pub name: String,
    pub description: String,
    pub creator: Creator,
    pub kind: Kind,
    pub file: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Published {
    pub id: u64,
    /// Roblox is still looking it over, so it may not play for others yet.
    pub in_review: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The key is wrong, switched off or expired.
    Key,
    /// The key or the sign-in came without uploading, so nothing was sent.
    Permission,
    /// Roblox turned it down when asked, and what it said about it.
    Denied(String),
    /// They can upload, but not get back what Roblox made of it.
    Download,
    /// They were signed in with Roblox and aren't anymore.
    SignIn,
    /// Signing in was called off on Roblox's page.
    NotAllowed,
    /// Nothing came back from the browser.
    TimedOut,
    /// Roblox couldn't be reached.
    Offline,
    /// Moderation turned it down.
    Rejected,
    /// It went up, but Roblox took too long to say what ID it has.
    Slow,
    /// The animation couldn't be made into a file.
    File(String),
    TooBig,
    /// It went up, but came out as something Kaye can't use, and how.
    Lost(String),
    /// Roblox's answer had nothing in it that Kaye knows.
    Unclear,
    /// Anything else, in Roblox's own words.
    Refused(String),
}

impl Trouble {
    pub fn text(&self) -> String {
        match self {
            Self::Key => "Roblox didn't accept the API key.".to_string(),
            Self::Permission if !crate::login::available() => "This API key doesn't include uploading. Make one that has assets with read and write.".to_string(),
            Self::Permission => "This connection to Roblox doesn't include uploading. Connect again and allow it.".to_string(),
            Self::Denied(why) => {
                let said = if why.is_empty() { "Roblox refused, without saying why".to_string() } else { format!("Roblox refused: {}", why.trim_end_matches('.')) };
                let then = if crate::login::available() { "If you signed in, connect again and select this account or group on Roblox's page" } else { "Check that your API key is allowed to do this for this account or group" };
                format!("{said}. {then}.")
            }
            Self::Download => "Kaye also has to download the model back, and Roblox refused that. Connect again, or use an API key that has legacy-asset with manage.".to_string(),
            Self::SignIn => "Your Roblox sign-in has ended. Sign in again.".to_string(),
            Self::NotAllowed => "Kaye wasn't allowed in on Roblox's page.".to_string(),
            Self::TimedOut => "Nothing came back from the browser. Try again.".to_string(),
            Self::Offline => "Roblox couldn't be reached.".to_string(),
            Self::Rejected => "Roblox's moderation turned it down.".to_string(),
            Self::Slow => "Roblox is taking long. It will show up on the Creator Dashboard.".to_string(),
            Self::File(why) => format!("It couldn't be exported: {why}"),
            Self::Lost(why) => format!("The model went up, but {why}."),
            Self::TooBig => "It's over 20 MB, the most Roblox takes.".to_string(),
            Self::Unclear => "Roblox's answer couldn't be read.".to_string(),
            Self::Refused(words) => format!("Roblox said: {words}"),
        }
    }
}

pub(crate) struct Answer {
    pub status: u16,
    pub body: Value,
}

impl Answer {
    /// The body if all went well, or else what went wrong.
    pub fn accepted(self) -> Result<Value, Trouble> {
        match self.status {
            200..300 => Ok(self.body),
            401 => Err(Trouble::Key),
            403 => Err(Trouble::Denied(words(&self.body).unwrap_or_default())),
            status => Err(Trouble::Refused(words(&self.body).unwrap_or_else(|| format!("error {status}")))),
        }
    }
}

/// What Roblox says went wrong, which its services each put somewhere else.
fn words(body: &Value) -> Option<String> {
    let spots = [body, &body["message"], &body["errors"][0]["message"], &body["error"]["message"], &body["error_description"], &body["error"], &body["title"]];
    spots.into_iter().filter_map(Value::as_str).map(str::trim).find(|text| !text.is_empty()).map(str::to_string)
}

/// An ID, which is a number in some answers and text in others.
pub(crate) fn id_in(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok()).filter(|id| *id > 0)
}

pub(crate) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_resolve(Some(Duration::from_secs(10)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_per_read(Some(Duration::from_secs(20)))
        // Roblox explains itself in the body of an error.
        .http_status_as_error(false)
        .build()
        .into()
}

pub(crate) fn read(answer: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Answer, Trouble> {
    let mut answer = answer.map_err(|_| Trouble::Offline)?;
    let text = answer.body_mut().read_to_string().map_err(|_| Trouble::Offline)?;
    let status = answer.status().as_u16();
    // A refusal can be plain text, which is still worth passing on. A whole web page isn't.
    let plain = || (status >= 400 && !text.trim_start().starts_with('<')).then(|| Value::from(text.trim().chars().take(300).collect::<String>()));
    let body = serde_json::from_str(&text).ok().or_else(plain).unwrap_or_default();
    Ok(Answer { status, body })
}

/// The first way in that works from `after` on, and which one it is.
fn pass(login: &Login, after: usize) -> Result<(usize, Pass), Trouble> {
    let mut first = None;
    for (way, pass) in login.passes().into_iter().enumerate().skip(after) {
        match pass {
            Ok(pass) => return Ok((way, pass)),
            Err(trouble) => first = first.or(Some(trouble)),
        }
    }
    Err(first.unwrap_or(Trouble::Permission))
}

/// Who it is. Fails when they can't upload.
pub fn account(servers: &Servers, login: &Login) -> Result<Account, Trouble> {
    let agent = agent();
    if let Some(session) = login.signed_in() {
        return Ok(Account { user: session.user, groups: groups(&agent, servers, session.user), downloads: true });
    }
    if login.key.is_empty() {
        return Err(Trouble::Permission);
    }
    let key = &login.key;
    let asked = json!({ "apiKey": key }).to_string();
    let answer = read(agent.post(format!("{}/api-keys/v1/introspect", servers.cloud)).header("Content-Type", "application/json").send(asked))?;
    if (400..500).contains(&answer.status) {
        return Err(Trouble::Key);
    }
    let about = answer.accepted()?;
    if about["enabled"] == false || about["expired"] == true {
        return Err(Trouble::Key);
    }
    let may = |operation: &str| {
        let scopes = about["scopes"].as_array().map(Vec::as_slice).unwrap_or_default();
        scopes.iter().filter(|s| matches!(s["name"].as_str(), Some("asset" | "assets"))).any(|s| s["operations"].as_array().is_some_and(|all| all.iter().any(|o| o == operation)))
    };
    // Reading as well, since the new ID can only be asked for with that.
    if !may("write") || !may("read") {
        return Err(Trouble::Permission);
    }
    let user = id_in(&about["authorizedUserId"]).ok_or(Trouble::Key)?;
    let downloads = about["scopes"].as_array().is_some_and(|all| all.iter().any(|s| s["name"].as_str().is_some_and(|n| n.contains("legacy-asset"))));
    Ok(Account { user, groups: groups(&agent, servers, user), downloads })
}

/// The groups someone is in, which anyone can look up. None at all if that fails, since
/// publishing to an account of one's own doesn't need them.
fn groups(agent: &ureq::Agent, servers: &Servers, user: u64) -> Vec<Group> {
    let answer = read(agent.get(format!("{}/v1/users/{user}/groups/roles", servers.groups)).call()).and_then(Answer::accepted);
    let listed = answer.ok().and_then(|body| body["data"].as_array().cloned()).unwrap_or_default();
    let mut ranked: Vec<(u64, Group)> = listed
        .iter()
        .filter_map(|entry| {
            let group = &entry["group"];
            Some((entry["role"]["rank"].as_u64().unwrap_or(0), Group { id: id_in(&group["id"])?, name: group["name"].as_str()?.to_string() }))
        })
        .collect();
    ranked.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
    ranked.into_iter().map(|(_, group)| group).collect()
}

/// Sends the animation up and waits for its ID. This makes a new asset every time, since
/// Roblox only lets models be replaced.
pub fn publish(servers: &Servers, login: &Login, user: u64, upload: &Upload) -> Result<Published, Trouble> {
    if upload.file.len() > MOST_BYTES {
        return Err(Trouble::TooBig);
    }
    let agent = agent();
    let creator = match upload.creator {
        Creator::Me => json!({ "userId": user.to_string() }),
        Creator::Group(id) => json!({ "groupId": id.to_string() }),
    };
    let request = json!({
        "assetType": upload.kind.asset(),
        "displayName": upload.name,
        "description": upload.description,
        "creationContext": { "creator": creator },
    });
    let (body, boundary) = form(&request.to_string(), upload.kind, &upload.file);
    let send = |(header, secret): Pass| {
        let sent = agent.post(format!("{}/assets/v1/assets", servers.cloud)).header(header, secret).header("Content-Type", format!("multipart/form-data; boundary={boundary}")).send(&body[..]);
        read(sent)?.accepted()
    };
    let (mut way, first) = pass(login, 0)?;
    let mut answer = send(first);
    // A key can be allowed what a sign-in isn't.
    if let Err(Trouble::Denied(why)) = &answer {
        let why = why.clone();
        answer = match pass(login, way + 1) {
            Ok((next, other)) => {
                way = next;
                send(other)
            }
            Err(_) => Err(Trouble::Denied(match login.signed_in() {
                Some(session) => format!("{} (this sign-in allows: {})", if why.is_empty() { "it gave no reason" } else { why.trim_end_matches('.') }, session.allows()),
                None => why,
            })),
        };
    }
    let mut operation = answer?;
    let path = operation["path"].as_str().map(str::to_string);
    let started = std::time::Instant::now();
    loop {
        if let Some(finished) = outcome(&operation) {
            return finished;
        }
        let Some(path) = path.as_deref().filter(|p| p.starts_with("operations/")) else {
            return Err(Trouble::Unclear);
        };
        if started.elapsed() > PATIENCE {
            return Err(Trouble::Slow);
        }
        std::thread::sleep(servers.pause);
        let asked = pass(login, way).and_then(|(_, (header, secret))| read(agent.get(format!("{}/assets/v1/{path}", servers.cloud)).header(header, secret).call()));
        // It's up already, so one lost answer or a busy moment only means asking again.
        operation = match asked {
            Ok(Answer { status: 429 | 500.., .. }) | Err(Trouble::Offline) => continue,
            other => other?.accepted()?,
        };
    }
}

/// How an upload went, once Roblox is done with it.
fn outcome(operation: &Value) -> Option<Result<Published, Trouble>> {
    // The docs call this one thing in one place and another in the next.
    let failed = [&operation["error"], &operation["status"]].into_iter().find(|e| e["code"].as_i64().unwrap_or(0) != 0 || words(e).is_some());
    let done = operation["done"] == true;
    if let Some(error) = failed.filter(|_| done) {
        return Some(Err(Trouble::Refused(words(error).unwrap_or_else(|| "the upload failed.".to_string()))));
    }
    let asset = &operation["response"];
    let from_path = || asset["path"].as_str()?.strip_prefix("assets/")?.split('/').next()?.parse().ok();
    let id = id_in(&asset["assetId"]).or_else(from_path);
    let state = asset["moderationResult"]["moderationState"].as_str().unwrap_or_default().to_ascii_lowercase();
    match id {
        _ if !done => None,
        _ if state.contains("reject") => Some(Err(Trouble::Rejected)),
        Some(id) => Some(Ok(Published { id, in_review: state.contains("review") })),
        None => Some(Err(Trouble::Unclear)),
    }
}

/// The two fields of an upload, as a form with a file in it, and what separates them.
fn form(request: &str, kind: Kind, file: &[u8]) -> (Vec<u8>, String) {
    // It can't be anything that's in the file itself.
    let holds = |mark: &str| file.windows(mark.len()).any(|w| w == mark.as_bytes()) || request.contains(mark);
    let boundary = (0u32..).map(|i| format!("KayeUpload{i:08}")).find(|mark| !holds(mark)).unwrap_or_default();
    let (name, media) = kind.file();
    let mut body = Vec::with_capacity(file.len() + request.len() + 400);
    body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"request\"\r\n\r\n{request}\r\n").bytes());
    body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"fileContent\"; filename=\"{name}\"\r\nContent-Type: {media}\r\n\r\n").bytes());
    body.extend(file);
    body.extend(format!("\r\n--{boundary}--\r\n").bytes());
    (body, boundary)
}
