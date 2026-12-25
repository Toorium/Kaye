//! Signing in with Roblox, against a stand-in. Nothing here goes on the internet or in the
//! system's store of passwords.

#[path = "support/roblox.rs"]
mod roblox;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use kaye::login::{self, Login, Place, Session, SigningIn, Store};
use kaye::publish::{self, Creator, Kind, Servers, Trouble, Upload};
use roblox::{Request, USER, finished, good_day, serve};
use serde_json::{Value, json};

/// Roblox's side of it, where each refresh token works once, as on the real one.
struct Desk {
    place: Place,
    seen: Arc<Mutex<Vec<Request>>>,
    /// How long tokens last, in seconds.
    lasts: Arc<Mutex<u64>>,
    down: Arc<AtomicBool>,
}

fn fields(request: &Request) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(&request.body).into_owned();
    text.split('&').filter_map(|p| p.split_once('=')).map(|(n, v)| (n.to_string(), v.replace("%3A", ":").replace("%2F", "/"))).collect()
}

fn field(request: &Request, name: &str) -> String {
    fields(request).into_iter().find(|(n, _)| n == name).map(|(_, v)| v).unwrap_or_default()
}

fn desk(name: &str) -> Desk {
    let folder = std::env::temp_dir().join(format!("kaye-login-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let seen: Arc<Mutex<Vec<Request>>> = Arc::default();
    let lasts = Arc::new(Mutex::new(899));
    let down = Arc::new(AtomicBool::new(false));
    let good: Mutex<Vec<String>> = Mutex::new(vec!["code-1".to_string()]);
    let (kept, long, off) = (seen.clone(), lasts.clone(), down.clone());
    let others = good_day(0, Arc::default());
    let made = Mutex::new(0);
    // Roblox may not list what it allows the way it was asked for.
    let scope = if name.starts_with("unlisted") { "openid profile" } else { "openid profile asset:read asset:write legacy-asset:manage" };
    let refuses = name == "unlisted-refused";
    let url = serve(0, move |request| {
        kept.lock().unwrap().push(request.clone());
        if off.load(Ordering::Relaxed) {
            return (503, Value::Null);
        }
        match request.path.as_str() {
            "/oauth/v1/token" => {
                let used = if field(request, "grant_type") == "refresh_token" { field(request, "refresh_token") } else { field(request, "code") };
                let mut good = good.lock().unwrap();
                let Some(at) = good.iter().position(|g| *g == used) else { return (400, json!({ "error": "invalid_grant", "error_description": "The token is invalid" })) };
                good.remove(at);
                let mut made = made.lock().unwrap();
                *made += 1;
                good.push(format!("refresh-{made}"));
                (200, json!({ "access_token": format!("access-{made}"), "refresh_token": format!("refresh-{made}"), "token_type": "Bearer", "expires_in": *long.lock().unwrap(), "scope": scope }))
            }
            "/oauth/v1/token/revoke" => {
                good.lock().unwrap().retain(|g| *g != field(request, "token"));
                (200, Value::Null)
            }
            "/oauth/v1/userinfo" => (200, json!({ "sub": USER.to_string(), "preferred_username": "Someone" })),
            "/assets/v1/assets" if refuses && request.header("x-api-key").is_empty() => (403, json!({ "message": "Not this creator." })),
            _ => others(request),
        }
    });
    let servers = Servers { cloud: url.clone(), groups: url, pause: Duration::from_millis(1) };
    Desk { place: Place { servers, app: "4321".to_string(), store: Store::File(folder.join("sign-in.json")), folder: folder.join("Signing In") }, seen, lasts, down }
}

fn in_page(page: &str, name: &str) -> String {
    page.split(['?', '&']).find_map(|p| p.strip_prefix(&format!("{name}="))).unwrap().to_string()
}

impl Desk {
    /// Goes through it, with the browser coming back with `answer` and the right state.
    fn sign_in(&self, answer: &str) -> Result<Arc<Session>, Trouble> {
        let signing = SigningIn::start(self.place.clone()).unwrap();
        let link = format!("kaye://signed-in/?{answer}&state={}", in_page(&signing.page, "state"));
        let folder = self.place.folder.clone();
        let browser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            login::receive_in(&folder, &link)
        });
        let answer = signing.finish(&AtomicBool::new(false)).unwrap();
        assert!(browser.join().unwrap());
        answer
    }

    fn files(&self) -> Vec<PathBuf> {
        std::fs::read_dir(&self.place.folder).unwrap().flatten().map(|f| f.path()).filter(|p| !p.ends_with("turn")).collect()
    }

    fn asked_for_tokens(&self) -> usize {
        self.seen.lock().unwrap().iter().filter(|r| r.path == "/oauth/v1/token").count()
    }
}

fn bearer(login: &Login) -> Result<String, Trouble> {
    login.passes().into_iter().next().unwrap().map(|(name, value)| format!("{name}: {value}"))
}

fn as_login(session: &Arc<Session>) -> Login {
    Login { session: Some(session.clone()), key: String::new() }
}

#[test]
fn signing_in_proves_it_was_kaye_that_asked() {
    let desk = desk("proof");
    let session = desk.sign_in("code=code%2D1").unwrap();
    assert_eq!((session.user, session.name.as_str()), (USER, "Someone"));
    let seen = desk.seen.lock().unwrap().clone();
    let traded = &seen[0];
    assert_eq!((field(traded, "client_id"), field(traded, "redirect_uri")), ("4321".to_string(), "kaye://signed-in".to_string()));
    assert!(fields(traded).iter().all(|(n, _)| n != "client_secret"));
    assert_eq!(seen[1].header("authorization"), "Bearer access-1");
    assert!(desk.files().is_empty(), "nothing's left lying around");
    assert_eq!(bearer(&as_login(&session)).unwrap(), "Authorization: Bearer access-1");
}

#[test]
fn the_page_has_a_challenge_that_fits_the_proof() {
    let desk = desk("challenge");
    let signing = SigningIn::start(desk.place.clone()).unwrap();
    let page = signing.page.clone();
    assert!(page.contains("redirect_uri=kaye%3A%2F%2Fsigned-in") && page.contains("code_challenge_method=S256") && page.contains("legacy-asset%3Amanage"));
    let state = in_page(&page, "state");
    assert!(login::receive_in(&desk.place.folder, &format!("KAYE://signed-in?code=code-1&state={state}")));
    signing.finish(&AtomicBool::new(false)).unwrap().unwrap();
    let verifier = field(&desk.seen.lock().unwrap()[0], "code_verifier");
    assert_eq!(in_page(&page, "code_challenge"), URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes())));
}

#[test]
fn a_link_kaye_never_asked_for_does_nothing() {
    let desk = desk("stranger");
    let folder = &desk.place.folder;
    let signing = SigningIn::start(desk.place.clone()).unwrap();
    let before = desk.files();
    let made_up = "A".repeat(43);
    for link in [
        format!("kaye://signed-in?code=evil&state={made_up}"),
        "kaye://signed-in?code=evil&state=../sign-in.json".to_string(),
        "kaye://signed-in?code=evil&state=..%2Fsign-in.json".to_string(),
        "kaye://signed-in?code=evil".to_string(),
        "kaye:".to_string(),
        "C:/Walk.kaye".to_string(),
        format!("kaye://signed-in?state={}&code={}", in_page(&signing.page, "state"), "x".repeat(9000)),
    ] {
        assert!(!login::receive_in(folder, &link), "{link:.60}");
    }
    assert_eq!(desk.files(), before);
    assert_eq!(std::fs::read(&before[0]).unwrap(), b"");
    let stop = AtomicBool::new(true);
    assert!(signing.finish(&stop).is_none(), "called off");
    assert!(desk.files().is_empty());
}

#[test]
fn saying_no_on_roblox_is_said_back() {
    let desk = desk("no");
    assert_eq!(desk.sign_in("error=access_denied").unwrap_err(), Trouble::NotAllowed);
    assert_eq!(desk.sign_in("error=server_error&error_description=Try+later").unwrap_err(), Trouble::Refused("Try later".to_string()));
    assert!(Session::load(desk.place.clone()).is_none());
}

#[test]
fn it_lasts_past_closing_kaye_and_renews_itself() {
    let desk = desk("renew");
    drop(desk.sign_in("code=code-1").unwrap());
    let session = Session::load(desk.place.clone()).unwrap();
    assert_eq!((session.user, session.name.as_str()), (USER, "Someone"));
    let login = as_login(&session);
    assert_eq!(bearer(&login).unwrap(), "Authorization: Bearer access-2");
    assert_eq!(bearer(&login).unwrap(), "Authorization: Bearer access-2", "it's good for a while");
    assert_eq!(desk.asked_for_tokens(), 2);

    // A second window took the next token meanwhile, and the first goes on from there.
    *desk.lasts.lock().unwrap() = 1;
    let short = Session::load(desk.place.clone()).unwrap();
    assert_eq!(bearer(&as_login(&short)).unwrap(), "Authorization: Bearer access-3");
    let other = Session::load(desk.place.clone()).unwrap();
    assert_eq!(bearer(&as_login(&other)).unwrap(), "Authorization: Bearer access-4");
    assert_eq!(bearer(&as_login(&short)).unwrap(), "Authorization: Bearer access-5");
    assert!(!short.is_over() && !other.is_over());
}

#[test]
fn many_downloads_at_once_ask_for_one_token() {
    let desk = desk("crowd");
    drop(desk.sign_in("code=code-1").unwrap());
    let login = as_login(&Session::load(desk.place.clone()).unwrap());
    let all: Vec<_> = (0..12).map(|_| { let login = login.clone(); std::thread::spawn(move || bearer(&login).unwrap()) }).collect();
    assert!(all.into_iter().all(|t| t.join().unwrap().ends_with("access-2")));
    assert_eq!(desk.asked_for_tokens(), 2);
}

#[test]
fn being_offline_doesnt_sign_anyone_out() {
    let desk = desk("offline");
    drop(desk.sign_in("code=code-1").unwrap());
    let session = Session::load(desk.place.clone()).unwrap();
    desk.down.store(true, Ordering::Relaxed);
    assert_eq!(bearer(&as_login(&session)), Err(Trouble::Offline));
    assert!(!session.is_over());
    desk.down.store(false, Ordering::Relaxed);
    assert_eq!(bearer(&as_login(&session)).unwrap(), "Authorization: Bearer access-2");
}

#[test]
fn signing_out_ends_it_everywhere() {
    let desk = desk("out");
    let session = desk.sign_in("code=code-1").unwrap();
    let other = Session::load(desk.place.clone()).unwrap();
    session.sign_out();
    assert!(session.is_over() && Session::load(desk.place.clone()).is_none());
    assert_eq!(field(desk.seen.lock().unwrap().last().unwrap(), "token"), "refresh-1");
    assert_eq!(bearer(&as_login(&other)), Err(Trouble::SignIn));
    assert!(other.is_over(), "another window finds out when it next needs a token");
}

#[test]
fn one_that_roblox_ended_falls_back_on_the_key() {
    let desk = desk("ended");
    let session = desk.sign_in("code=code-1").unwrap();
    session.sign_out();
    let both = Login { session: Some(session), key: "my-key".to_string() };
    let ways = both.passes();
    assert_eq!(ways[0], Err(Trouble::SignIn));
    assert_eq!(ways[1], Ok(("x-api-key", "my-key".to_string())));
    assert!(publish::account(&desk.place.servers, &both).is_ok(), "the key says who it is");
}

#[test]
fn uploads_go_through_the_sign_in() {
    let desk = desk("upload");
    let login = Login { session: Some(desk.sign_in("code=code-1").unwrap()), key: "my-key".to_string() };
    let account = publish::account(&desk.place.servers, &login).unwrap();
    assert_eq!((account.user, account.groups.len()), (USER, 3));
    let upload = Upload { name: "Walk".into(), description: "Walk".into(), creator: Creator::Me, kind: Kind::Animation, file: b"file".to_vec() };
    let published = publish::publish(&desk.place.servers, &login, USER, &upload).unwrap();
    assert_eq!(published.id.to_string(), finished()["response"]["assetId"].as_str().unwrap());
    let seen = desk.seen.lock().unwrap();
    let ours: Vec<_> = seen.iter().filter(|r| r.path.starts_with("/assets/")).collect();
    assert!(ours.len() >= 2 && ours.iter().all(|r| r.header("authorization") == "Bearer access-1" && r.header("x-api-key").is_empty()));
    assert!(!seen.iter().any(|r| r.path.contains("introspect")));
}

#[test]
fn what_the_sign_in_lists_doesnt_stop_an_upload() {
    let upload = Upload { name: "Walk".into(), description: "Walk".into(), creator: Creator::Me, kind: Kind::Animation, file: b"file".to_vec() };
    let desk_a = desk("unlisted");
    let login = as_login(&desk_a.sign_in("code=code-1").unwrap());
    let account = publish::account(&desk_a.place.servers, &login).unwrap();
    assert!(account.downloads);
    assert!(publish::publish(&desk_a.place.servers, &login, USER, &upload).is_ok());
    // Roblox itself saying no is another thing, and then a key gets a turn.
    let desk_b = desk("unlisted-refused");
    let login = as_login(&desk_b.sign_in("code=code-1").unwrap());
    match publish::publish(&desk_b.place.servers, &login, USER, &upload) {
        Err(Trouble::Denied(why)) => assert!(why.starts_with("Not this creator (") && why.contains("openid profile"), "{why}"),
        other => panic!("{other:?}"),
    }
    let both = Login { key: "my-key".to_string(), ..login };
    assert!(publish::publish(&desk_b.place.servers, &both, USER, &upload).is_ok());
}
