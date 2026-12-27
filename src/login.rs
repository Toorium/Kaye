//! Signing in with Roblox, so nobody has to make an API key. No interface code.
//!
//! Kaye opens Roblox's own page in the browser, where the password is typed and never seen
//! here. Roblox then sends the browser to a `kaye://` link, which Windows or macOS gives back
//! to Kaye. The code in it can only be traded in with a secret that Kaye made up for this one
//! sign-in (PKCE), so it's no use to another program that sees it.
//!
//! What Kaye keeps is a token that renews itself, in the system's secure store. Each works
//! once, so windows open side by side take turns and always use the newest.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::publish::{self, Servers, Trouble};

/// What links to Kaye start with. The installers and `association.rs` tell the system.
pub const SCHEME: &str = "kaye";
/// Where Roblox sends the browser after, as it's written on the app's page on Roblox.
const BACK: &str = "kaye://signed-in";
/// Kaye's app on Roblox, from https://create.roblox.com/dashboard/credentials. It isn't a
/// secret.
const APP: &str = "3642922326467136698";
/// Whether Roblox has reviewed that app. Until it has, only 10 people can ever sign in, so
/// nobody is offered it and an API key from Preferences is the way.
const REVIEWED: bool = crate::LATER;
/// Looking up who it is, uploading, and downloading what's theirs.
const SCOPES: &str = "openid profile asset:read asset:write legacy-asset:manage";

/// How long someone has to finish in the browser.
const PATIENCE: Duration = Duration::from_secs(15 * 60);
/// A token this close to its end is renewed first.
const MARGIN: Duration = Duration::from_secs(120);
/// The longest link that's looked at.
const LONGEST: usize = 8192;

fn app() -> String {
    #[cfg(feature = "devtools")]
    if let Ok(app) = std::env::var("KAYE_ROBLOX_APP") {
        return app;
    }
    if REVIEWED { APP.to_string() } else { String::new() }
}

/// Whether there's a way to sign in at all, or only API keys.
pub fn available() -> bool {
    cfg!(any(windows, target_os = "macos")) && !app().is_empty()
}

/// How Kaye gets in: signed in, with a key, both or neither. The key steps in for whatever
/// the sign-in isn't allowed to do.
#[derive(Clone, Debug, Default)]
pub struct Login {
    pub session: Option<Arc<Session>>,
    pub key: String,
}

impl PartialEq for Login {
    fn eq(&self, other: &Self) -> bool {
        let same = match (&self.session, &other.session) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same && self.key == other.key
    }
}

/// A header that lets a request in.
pub type Pass = (&'static str, String);

impl Login {
    pub fn with_key(key: &str) -> Self {
        Self { session: None, key: key.trim().to_string() }
    }

    pub fn is_empty(&self) -> bool {
        self.session.is_none() && self.key.is_empty()
    }

    /// Every way in there is, best first. It can ask Roblox for a new token. What the sign-in
    /// says it allows isn't gone by, since only Roblox knows what it takes.
    pub fn passes(&self) -> Vec<Result<Pass, Trouble>> {
        let session = self.session.iter().map(|s| s.token().map(|t| ("Authorization", format!("Bearer {t}"))));
        let key = Some(&self.key).filter(|k| !k.is_empty()).map(|k| Ok(("x-api-key", k.clone())));
        session.chain(key).collect()
    }

    /// Whoever is signed in, when that hasn't ended.
    pub fn signed_in(&self) -> Option<&Arc<Session>> {
        self.session.as_ref().filter(|s| !s.is_over())
    }
}

/// What's kept between launches.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Saved {
    user: u64,
    name: String,
    scope: String,
    refresh: String,
}

/// Where it's kept: the system's secure store, or a file for tests.
#[derive(Clone, Debug, PartialEq)]
pub enum Store {
    System,
    File(PathBuf),
}

impl Store {
    fn load(&self) -> Option<Saved> {
        let text = match self {
            Self::System => crate::secrets::load_sign_in()?,
            Self::File(path) => std::fs::read_to_string(path).ok()?,
        };
        serde_json::from_str(&text).ok()
    }

    fn save(&self, saved: Option<&Saved>) -> bool {
        let text = saved.and_then(|s| serde_json::to_string(s).ok()).unwrap_or_default();
        match self {
            Self::System => crate::secrets::save_sign_in(&text),
            Self::File(path) if text.is_empty() => std::fs::remove_file(path).is_ok(),
            Self::File(path) => std::fs::write(path, text).is_ok(),
        }
    }
}

/// Everything outside Kaye that signing in needs.
#[derive(Clone, Debug)]
pub struct Place {
    pub servers: Servers,
    pub app: String,
    pub store: Store,
    /// Where the link's answer is left for the window that's waiting.
    pub folder: PathBuf,
}

/// The real ones, or `None` when signing in isn't possible here.
pub fn place() -> Option<Place> {
    let folder = answers_folder()?;
    let store = if crate::settings::key_kept_securely() { Store::System } else { Store::File(folder.with_file_name("sign-in.json")) };
    available().then(|| Place { servers: publish::servers(), app: app(), store, folder })
}

fn answers_folder() -> Option<PathBuf> {
    Some(crate::settings::data_folder()?.join("Signing In"))
}

/// Someone who's signed in.
#[derive(Debug)]
pub struct Session {
    pub user: u64,
    pub name: String,
    scope: String,
    place: Place,
    now: Mutex<Now>,
    over: AtomicBool,
}

#[derive(Debug, Default)]
struct Now {
    token: String,
    until: Option<Instant>,
    /// Only when the store wouldn't take it, so it lasts until Kaye closes.
    unsaved: Option<Saved>,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
    #[serde(default)]
    scope: String,
}

impl Session {
    /// Whoever was signed in last time.
    pub fn load(place: Place) -> Option<Arc<Self>> {
        let saved = place.store.load()?;
        Some(Arc::new(Self { user: saved.user, name: saved.name, scope: saved.scope, place, now: Mutex::default(), over: AtomicBool::new(false) }))
    }

    /// What Roblox said the sign-in allows, for telling someone why it was refused.
    pub fn allows(&self) -> &str {
        &self.scope
    }

    /// Roblox ended it, or it was ended in another window.
    pub fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }

    /// A token that's good for a while yet, which takes a trip to Roblox every 15 minutes.
    fn token(&self) -> Result<String, Trouble> {
        let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        if self.is_over() {
            return Err(Trouble::SignIn);
        }
        if now.until.is_some_and(|until| until > Instant::now() + MARGIN) {
            return Ok(now.token.clone());
        }
        // Another window may be at this too, and each token only works once.
        let _turn = turn(&self.place.folder);
        let end = |trouble| {
            self.over.store(true, Ordering::Relaxed);
            Err(trouble)
        };
        let Some(saved) = now.unsaved.take().or_else(|| self.place.store.load()).filter(|s| s.user == self.user) else {
            return end(Trouble::SignIn);
        };
        let tokens = match trade(&self.place, &[("grant_type", "refresh_token"), ("refresh_token", &saved.refresh)]) {
            Ok(tokens) => tokens,
            Err(Trouble::SignIn) => {
                self.place.store.save(None);
                return end(Trouble::SignIn);
            }
            Err(trouble) => {
                now.unsaved = (self.place.store.load().as_ref() != Some(&saved)).then_some(saved);
                return Err(trouble);
            }
        };
        let saved = Saved { refresh: tokens.refresh_token, ..saved };
        now.unsaved = (!self.place.store.save(Some(&saved))).then_some(saved);
        now.token = tokens.access_token;
        now.until = Some(Instant::now() + Duration::from_secs(tokens.expires_in));
        Ok(now.token.clone())
    }

    /// Forgets the sign-in here, and tells Roblox it's over. That last part can fail, which
    /// leaves a token nobody has.
    pub fn sign_out(&self) {
        let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        let _turn = turn(&self.place.folder);
        self.over.store(true, Ordering::Relaxed);
        let mine = |s: &Saved| s.user == self.user;
        let stored = self.place.store.load().filter(mine);
        if stored.is_some() {
            self.place.store.save(None);
        }
        if let Some(saved) = now.unsaved.take().or(stored) {
            let url = format!("{}/oauth/v1/token/revoke", self.place.servers.cloud);
            let _ = publish::read(publish::agent().post(url).send_form([("token", saved.refresh.as_str()), ("client_id", &self.place.app)]));
        }
    }
}

/// Holds up other windows until it's dropped. Without a file to hold there's no waiting.
fn turn(folder: &Path) -> Option<std::fs::File> {
    std::fs::create_dir_all(folder).ok()?;
    let file = std::fs::File::create(folder.join("turn")).ok()?;
    file.lock().ok()?;
    Some(file)
}

/// Gets tokens for a code or an older token.
fn trade(place: &Place, form: &[(&str, &str)]) -> Result<Tokens, Trouble> {
    let form = form.iter().copied().chain([("client_id", place.app.as_str())]);
    let answer = publish::read(publish::agent().post(format!("{}/oauth/v1/token", place.servers.cloud)).send_form(form))?;
    match answer.status {
        200..300 => serde_json::from_value(answer.body).map_err(|_| Trouble::Unclear),
        400 | 401 if answer.body["error"] == "invalid_grant" => Err(Trouble::SignIn),
        429 | 500.. => Err(Trouble::Offline),
        _ => Err(answer.accepted().err().unwrap_or(Trouble::Unclear)),
    }
}

/// A sign-in that's under way in the browser.
pub struct SigningIn {
    /// Roblox's page for it.
    pub page: String,
    place: Place,
    state: String,
    verifier: String,
}

impl SigningIn {
    pub fn start(place: Place) -> Result<Self, String> {
        let (state, verifier) = (random()?, random()?);
        let challenge = URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()));
        let scopes = SCOPES.replace(' ', "%20").replace(':', "%3A");
        let page = format!(
            "{}/oauth/v1/authorize?client_id={}&redirect_uri=kaye%3A%2F%2Fsigned-in&scope={scopes}&response_type=code&prompt=select_account%20consent&state={state}&code_challenge={challenge}&code_challenge_method=S256",
            place.servers.cloud, place.app
        );
        debug_assert_eq!(BACK, "kaye://signed-in");
        // An answer is only taken for a file that's here already, so a link on some web page
        // can't make Kaye write anything.
        clear_old(&place.folder);
        std::fs::create_dir_all(&place.folder).and_then(|()| std::fs::write(place.folder.join(&state), "")).map_err(|e| format!("Kaye couldn't get ready for the sign-in: {e}"))?;
        Ok(Self { page, place, state, verifier })
    }

    /// Waits for the browser to come back. `None` if it was called off.
    pub fn finish(self, stop: &AtomicBool) -> Option<Result<Arc<Session>, Trouble>> {
        let started = Instant::now();
        let answer = loop {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            if started.elapsed() > PATIENCE {
                return Some(Err(Trouble::TimedOut));
            }
            match std::fs::read_to_string(self.place.folder.join(&self.state)) {
                Ok(text) if !text.is_empty() => break text,
                _ => std::thread::sleep(Duration::from_millis(250)),
            }
        };
        Some(self.finish_with(&answer))
    }

    fn finish_with(&self, answer: &str) -> Result<Arc<Session>, Trouble> {
        let Some(code) = value(answer, "code") else {
            return Err(match value(answer, "error").as_deref() {
                Some("access_denied") | None => Trouble::NotAllowed,
                Some(error) => Trouble::Refused(value(answer, "error_description").unwrap_or_else(|| error.to_string())),
            });
        };
        let place = &self.place;
        let tokens = trade(place, &[("grant_type", "authorization_code"), ("code", &code), ("code_verifier", &self.verifier), ("redirect_uri", BACK)])?;
        let asked = publish::agent().get(format!("{}/oauth/v1/userinfo", place.servers.cloud)).header("Authorization", format!("Bearer {}", tokens.access_token)).call();
        let who = publish::read(asked)?.accepted()?;
        let user = publish::id_in(&who["sub"]).ok_or(Trouble::Unclear)?;
        let name = ["preferred_username", "nickname", "name"].iter().find_map(|n| who[*n].as_str()).unwrap_or("Roblox").to_string();
        let scope = if tokens.scope.is_empty() { SCOPES.to_string() } else { tokens.scope };
        let saved = Saved { user, name: name.clone(), scope: scope.clone(), refresh: tokens.refresh_token };
        let _turn = turn(&place.folder);
        let unsaved = (!place.store.save(Some(&saved))).then_some(saved);
        let now = Now { token: tokens.access_token, until: Some(Instant::now() + Duration::from_secs(tokens.expires_in)), unsaved };
        Ok(Arc::new(Session { user, name, scope, place: place.clone(), now: Mutex::new(now), over: AtomicBool::new(false) }))
    }
}

impl Drop for SigningIn {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.place.folder.join(&self.state));
    }
}

/// Files of sign-ins that never finished, such as when Kaye was closed in the middle.
fn clear_old(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let age = entry.metadata().and_then(|m| m.modified()).ok().and_then(|m| SystemTime::now().duration_since(m).ok());
        if age.is_some_and(|a| a > PATIENCE * 2) && is_state(&entry.file_name().to_string_lossy()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn random() -> Result<String, String> {
    let mut bytes = [0; 32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| "This computer can't make a safe random number.".to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Whether it's a name that `random` could have made, which is all that's ever used as a file.
fn is_state(text: &str) -> bool {
    text.len() == 43 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Whether the system handed Kaye a link and not a file.
pub fn is_link(text: &str) -> bool {
    text.get(..SCHEME.len() + 1).is_some_and(|start| start.eq_ignore_ascii_case("kaye:"))
}

/// Takes a `kaye://` link from the system to the window waiting for it. Anyone can make one,
/// so all it can do is answer a sign-in that Kaye itself started.
pub fn receive(link: &str) -> bool {
    answers_folder().is_some_and(|folder| receive_in(&folder, link))
}

pub fn receive_in(folder: &Path, link: &str) -> bool {
    if !is_link(link) || link.len() > LONGEST {
        return false;
    }
    let Some((_, answer)) = link.split_once('?') else { return false };
    let Some(state) = value(answer, "state").filter(|s| is_state(s)) else { return false };
    let waiting = folder.join(&state);
    if !waiting.is_file() {
        return false;
    }
    // Whole or not at all, since the other window can look at any moment.
    let whole = folder.join(format!("{state}.new"));
    std::fs::write(&whole, answer).and_then(|()| std::fs::rename(&whole, &waiting)).is_ok()
}

/// One of the values in the end of a link.
fn value(query: &str, name: &str) -> Option<String> {
    let query = query.split('#').next()?;
    let raw = query.split('&').find_map(|pair| pair.split_once('=').filter(|(n, _)| *n == name))?.1;
    let mut bytes = Vec::with_capacity(raw.len());
    let mut rest = raw.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'%' => u8::from_str_radix(&String::from_utf8(vec![rest.next()?, rest.next()?]).ok()?, 16).ok()?,
            b'+' => b' ',
            other => other,
        });
    }
    String::from_utf8(bytes).ok().filter(|v| !v.is_empty())
}
