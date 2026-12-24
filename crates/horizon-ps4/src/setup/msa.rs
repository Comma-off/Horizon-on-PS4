//! Microsoft sign-in with a code (OAuth's device flow), since a console has no browser: the
//! player types a short code on a phone or a PC. Then Xbox Live, XSTS and the Minecraft services,
//! the ownership check and the profile, as Horizon's launcher does it
//! (docs/microsoft-account.md). Tokens never reach logs or messages.

use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SCOPE: &str = "XboxLive.signin offline_access";
pub const NOT_CONFIGURED: &str = "This build has no Microsoft sign-in.";
pub const SIGN_IN_AGAIN: &str = "Your Microsoft sign-in expired. Sign in again.";
pub const DOES_NOT_OWN: &str = "This account doesn't own Minecraft: Java Edition.";
/// The game uses one Minecraft token for a whole session, so one with less left is renewed.
const RENEW_BEFORE: u64 = 3600;

/// This port's own Azure app, "Horizon on PS4", on Mojang's allow list since 2026-12-22. A client
/// ID is public. Its variable differs from Horizon's on purpose: a fork may not sign players in as
/// Horizon (docs/forking.md), and a fork of this port sets its own.
const CLIENT_ID: &str = "856d5ce9-b28a-45c1-9ee1-7e4f1ced832f";

pub fn client_id() -> Option<&'static str> {
    let id = option_env!("HORIZON_PS4_MSA_CLIENT_ID").unwrap_or(CLIENT_ID).trim();
    (!id.is_empty()).then_some(id)
}

/// The services, or a mock in tests.
pub struct Endpoints {
    pub microsoft: String,
    pub xbox_user: String,
    pub xsts: String,
    pub minecraft: String,
}

impl Endpoints {
    pub fn live() -> Self {
        Self {
            microsoft: "https://login.microsoftonline.com/consumers/oauth2/v2.0".into(),
            xbox_user: "https://user.auth.xboxlive.com/user/authenticate".into(),
            xsts: "https://xsts.auth.xboxlive.com/xsts/authorize".into(),
            minecraft: "https://api.minecraftservices.com".into(),
        }
    }
}

/// What the player types, and where.
pub struct DeviceCode {
    pub user_code: String,
    pub verification_uri: String,
    interval: u64,
    expires_at: u64,
    device_code: String,
}

/// A signed-in player who owns the game. Kept in a file only the game's user can read: a console
/// has no keychain for homebrew.
#[derive(Clone, PartialEq)]
pub struct Account {
    pub name: String,
    /// Without dashes.
    pub uuid: String,
    xuid: Option<String>,
    refresh: String,
    token: String,
    expires_at: u64,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account").field("name", &self.name).finish_non_exhaustive()
    }
}

impl Account {
    pub fn save(&self, path: &Path) -> Result<(), String> {
        write_private(
            path,
            &json!({
                "name": self.name, "uuid": self.uuid, "xuid": self.xuid,
                "refresh_token": self.refresh, "minecraft_token": self.token,
                "minecraft_expires_at": self.expires_at,
            }),
        )
    }

    /// The saved account; none when there is none or the file is damaged.
    pub fn load(path: &Path) -> Option<Self> {
        let v: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        Some(Self {
            name: field(&v, "name")?,
            uuid: field(&v, "uuid")?,
            xuid: field(&v, "xuid"),
            refresh: field(&v, "refresh_token")?,
            token: field(&v, "minecraft_token")?,
            expires_at: v["minecraft_expires_at"].as_u64()?,
        })
    }

    /// Writes the file the game reads once at start (`--session-file`).
    pub fn write_session(&self, path: &Path) -> Result<(), String> {
        write_private(
            path,
            &json!({
                "name": self.name, "uuid": self.uuid, "xuid": self.xuid,
                "access_token": self.token, "user_type": "msa",
            }),
        )
    }

    pub fn needs_renewal(&self) -> bool {
        self.expires_at <= now() + RENEW_BEFORE
    }

    /// A new token for the same player, with the ownership asked again.
    pub fn renewed(&self, ep: &Endpoints, client_id: &str) -> Result<Self, String> {
        let (status, v) = post_form(
            &format!("{}/token", ep.microsoft),
            &[
                ("grant_type", "refresh_token"),
                ("client_id", client_id),
                ("refresh_token", &self.refresh),
                ("scope", SCOPE),
            ],
        )?;
        let account = finish(ep, microsoft_tokens(status, &v)?)?;
        if account.uuid != self.uuid {
            return Err(SIGN_IN_AGAIN.into());
        }
        Ok(account)
    }
}

struct Microsoft {
    access: String,
    refresh: String,
}

pub fn start(ep: &Endpoints, client_id: &str) -> Result<DeviceCode, String> {
    let (status, v) = post_form(
        &format!("{}/devicecode", ep.microsoft),
        &[("client_id", client_id), ("scope", SCOPE)],
    )?;
    let (200, Some(user_code), Some(device_code)) =
        (status, field(&v, "user_code"), field(&v, "device_code"))
    else {
        return Err(oauth_error(&v));
    };
    Ok(DeviceCode {
        user_code,
        device_code,
        verification_uri: field(&v, "verification_uri")
            .unwrap_or_else(|| "https://www.microsoft.com/link".into()),
        interval: v["interval"].as_u64().unwrap_or(5).clamp(1, 60),
        expires_at: now() + v["expires_in"].as_u64().unwrap_or(900).min(3600),
    })
}

/// Waits until the player has typed the code, then checks that they own the game.
pub fn wait(
    ep: &Endpoints,
    client_id: &str,
    code: &DeviceCode,
    cancel: &AtomicBool,
) -> Result<Account, String> {
    let mut interval = code.interval;
    loop {
        for _ in 0..interval * 10 {
            if cancel.load(Relaxed) {
                return Err("Sign-in cancelled.".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if now() > code.expires_at {
            return Err("The sign-in code expired. Start again.".into());
        }
        let polled = post_form(
            &format!("{}/token", ep.microsoft),
            &[
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("client_id", client_id),
                ("device_code", &code.device_code),
            ],
        );
        // No answer or a busy service: the player may still be typing (RFC 8628, 3.5).
        let Ok((status, v)) = polled else {
            interval = (interval * 2).min(60);
            continue;
        };
        match v["error"].as_str() {
            Some("authorization_pending") => interval = code.interval.max(interval),
            Some("slow_down") => interval = (interval + 5).min(60),
            _ if status == 429 || status >= 500 => interval = (interval * 2).min(60),
            _ => return finish(ep, microsoft_tokens(status, &v)?),
        }
    }
}

fn microsoft_tokens(status: u16, v: &Value) -> Result<Microsoft, String> {
    match (status, field(v, "access_token"), field(v, "refresh_token")) {
        (200, Some(access), Some(refresh)) => Ok(Microsoft { access, refresh }),
        _ => Err(oauth_error(v)),
    }
}

/// The codes this can meet, as sentences; any other text of the server's is not shown.
fn oauth_error(v: &Value) -> String {
    match v["error"].as_str() {
        Some("authorization_declined") => "Sign-in was declined in the browser.",
        Some("expired_token") => "The sign-in code expired. Start again.",
        Some("invalid_grant") => SIGN_IN_AGAIN,
        Some("invalid_client" | "unauthorized_client") => {
            "Microsoft refused this build's app registration."
        }
        _ => "Microsoft sign-in failed.",
    }
    .into()
}

/// Xbox Live, XSTS, Minecraft, ownership and profile.
fn finish(ep: &Endpoints, ms: Microsoft) -> Result<Account, String> {
    const XBOX: &str = "Xbox Live refused the sign-in.";
    const SERVICES: &str = "The Minecraft services refused the sign-in.";
    let (status, xbl) = post_json(
        &ep.xbox_user,
        &json!({
            "Properties": {
                "AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com",
                "RpsTicket": format!("d={}", ms.access),
            },
            "RelyingParty": "http://auth.xboxlive.com", "TokenType": "JWT",
        }),
    )?;
    let xbl = field(&xbl, "Token").filter(|_| status == 200).ok_or(XBOX)?;
    let (status, xsts) = post_json(
        &ep.xsts,
        &json!({
            "Properties": { "SandboxId": "RETAIL", "UserTokens": [xbl] },
            "RelyingParty": "rp://api.minecraftservices.com/", "TokenType": "JWT",
        }),
    )?;
    if let Some(code) = xsts["XErr"].as_u64() {
        return Err(match code {
            2148916233 => "This Microsoft account has no Xbox profile yet. Sign in once at \
                           xbox.com to create one, then try again."
                .into(),
            2148916235 => "Xbox Live is not available in your country or region.".into(),
            2148916236..=2148916238 => {
                "This account needs an adult's approval on xbox.com before it can play.".into()
            }
            _ => format!("Xbox Live refused the sign-in (error {code})."),
        });
    }
    let claims = &xsts["DisplayClaims"]["xui"][0];
    let (200, Some(token), Some(hash)) = (status, field(&xsts, "Token"), field(claims, "uhs"))
    else {
        return Err(XBOX.into());
    };
    let identity = format!("XBL3.0 x={hash};{token}");
    // `launcher/login` first: a new account's token from the other names no profile.
    let first = post_json(
        &format!("{}/launcher/login", ep.minecraft),
        &json!({ "xtoken": identity, "platform": "PC_LAUNCHER" }),
    );
    let (status, login) = match first {
        Ok((200, v)) if field(&v, "access_token").is_some() => (200, v),
        _ => post_json(
            &format!("{}/authentication/login_with_xbox", ep.minecraft),
            &json!({ "identityToken": identity }),
        )?,
    };
    let token = match (status, field(&login, "access_token")) {
        (200, Some(token)) => token,
        (403, _) => {
            return Err("Mojang hasn't approved this build's sign-in yet.".into());
        }
        (429, _) => {
            return Err("Too many sign-ins in a short time. Wait a minute and try again.".into());
        }
        _ => return Err(SERVICES.into()),
    };
    let lifetime = login["expires_in"].as_u64().unwrap_or(86_400).min(7 * 86_400);
    let expires_at = now() + lifetime;

    let (status, owned) = get(&format!("{}/entitlements/mcstore", ep.minecraft), &token)?;
    if status != 200 {
        return Err("Could not check which games this account owns.".into());
    }
    let owns = owned["items"].as_array().is_some_and(|items| {
        items
            .iter()
            .any(|i| matches!(i["name"].as_str(), Some("game_minecraft" | "product_minecraft")))
    });
    if !owns {
        return Err(DOES_NOT_OWN.into());
    }
    let (status, profile) = get(&format!("{}/minecraft/profile", ep.minecraft), &token)?;
    if status == 404 {
        return Err("This account has no Minecraft profile yet. Create one at minecraft.net, \
                    then sign in again."
            .into());
    }
    let (Some(uuid), Some(name)) = (field(&profile, "id"), field(&profile, "name")) else {
        return Err("Could not read the Minecraft profile.".into());
    };
    Ok(Account {
        name,
        uuid: uuid.replace('-', "").to_lowercase(),
        xuid: field(claims, "xid"),
        refresh: ms.refresh,
        token,
        expires_at,
    })
}

type Answer = Result<(u16, Value), String>;

fn request(method: &str, url: &str) -> ureq::Request {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .https_only(!cfg!(test))
        // A redirect would take the tokens elsewhere; none of these services sends one.
        .redirects(0)
        .user_agent(concat!("horizon-on-ps4/", env!("CARGO_PKG_VERSION")))
        .build()
        .request(method, url)
        .set("Accept", "application/json")
}

fn post_form(url: &str, fields: &[(&str, &str)]) -> Answer {
    answer(url, request("POST", url).send_form(fields))
}

fn post_json(url: &str, body: &Value) -> Answer {
    let sent = request("POST", url)
        .set("Content-Type", "application/json")
        .send_string(&body.to_string());
    answer(url, sent)
}

fn get(url: &str, token: &str) -> Answer {
    answer(url, request("GET", url).set("Authorization", &format!("Bearer {token}")).call())
}

/// The status and the JSON body (null when it isn't JSON). A failure names only the host.
fn answer(url: &str, result: Result<ureq::Response, ureq::Error>) -> Answer {
    let response = match result {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(ureq::Error::Transport(e)) => {
            let host = url.split('/').nth(2).unwrap_or("the server");
            return Err(format!("Could not reach {host} ({:?}).", e.kind()));
        }
    };
    let status = response.status();
    let body = response.into_string().unwrap_or_default();
    Ok((status, serde_json::from_str(&body).unwrap_or(Value::Null)))
}

fn field(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().map(str::to_owned)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Writes whole or not at all, readable by this user only.
fn write_private(path: &Path, value: &Value) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("Could not save {}: {e}", path.display());
    let new = path.with_extension("new");
    let _ = fs::remove_file(&new);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&new).map_err(failed)?;
    file.write_all(value.to_string().as_bytes()).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    fs::rename(&new, path).map_err(failed)
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::mock::{Server, folder};
    use super::*;

    pub fn endpoints(server: &Server) -> Endpoints {
        Endpoints {
            microsoft: format!("{}/ms", server.url),
            xbox_user: format!("{}/xbl", server.url),
            xsts: format!("{}/xsts", server.url),
            minecraft: format!("{}/mc", server.url),
        }
    }

    pub const TOKENS: &str = r#"{"access_token":"ms-a","refresh_token":"ms-r2"}"#;
    pub const OWNED: &str = r#"{"items":[{"name":"game_minecraft"}]}"#;
    const PROFILE: &str = r#"{"id":"0123456789ABCDEF0123456789ABCDEF","name":"Steve"}"#;

    pub fn services(server: &Server, owned: &str) {
        let code = r#"{"user_code":"ABCD","device_code":"dev","interval":1,"expires_in":900,"verification_uri":"https://microsoft.com/link"}"#;
        server.answer("/ms/devicecode", 200, code);
        server.answer("/xbl", 200, r#"{"Token":"xbl-t"}"#);
        let xsts = r#"{"Token":"xsts-t","DisplayClaims":{"xui":[{"uhs":"hash","xid":"42"}]}}"#;
        server.answer("/xsts", 200, xsts);
        server.answer("/mc/launcher/login", 200, r#"{"access_token":"mc-t","expires_in":86400}"#);
        server.answer("/mc/entitlements/mcstore", 200, owned);
        server.answer("/mc/minecraft/profile", 200, PROFILE);
    }

    fn sign_in(server: &Server) -> Result<Account, String> {
        let ep = endpoints(server);
        let code = start(&ep, "app").unwrap();
        assert_eq!(code.user_code, "ABCD");
        wait(&ep, "app", &code, &AtomicBool::new(false))
    }

    #[test]
    fn an_owner_signs_in_once_the_code_is_typed() {
        let (server, dir) = (Server::new(), folder("msa"));
        services(&server, OWNED);
        server.answer("/ms/token", 400, r#"{"error":"authorization_pending"}"#);
        server.answer("/ms/token", 200, TOKENS);
        let account = sign_in(&server).unwrap();
        assert_eq!(account.name, "Steve");
        assert!(!account.needs_renewal());
        let login = server.requests("/mc/launcher/login").remove(0);
        assert!(login.contains("XBL3.0 x=hash;xsts-t"), "{login}");

        let saved = dir.join("account.json");
        account.save(&saved).unwrap();
        assert_eq!(Account::load(&saved), Some(account.clone()));
        let session = dir.join("session.json");
        account.write_session(&session).unwrap();
        for file in [&saved, &session] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // What `horizon_client_render::auth::AuthSession::parse` asks for, and no refresh token.
        let session: Value = serde_json::from_slice(&fs::read(session).unwrap()).unwrap();
        assert_eq!(
            session,
            json!({"name": "Steve", "uuid": "0123456789abcdef0123456789abcdef", "xuid": "42",
                   "access_token": "mc-t", "user_type": "msa"})
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_account_without_the_game_is_refused() {
        let server = Server::new();
        services(&server, r#"{"items":[{"name":"game_minecraft_bedrock"}]}"#);
        server.answer("/ms/token", 200, TOKENS);
        assert_eq!(sign_in(&server).unwrap_err(), DOES_NOT_OWN);
    }

    #[test]
    fn renewal_keeps_the_player_and_takes_the_new_refresh_token() {
        let server = Server::new();
        services(&server, OWNED);
        server.answer("/ms/token", 200, TOKENS);
        let old = Account {
            name: "Old".into(),
            uuid: "0123456789abcdef0123456789abcdef".into(),
            xuid: None,
            refresh: "ms-r1".into(),
            token: "old".into(),
            expires_at: 0,
        };
        assert!(old.needs_renewal());
        let new = old.renewed(&endpoints(&server), "app").unwrap();
        assert_eq!((new.name.as_str(), new.refresh.as_str()), ("Steve", "ms-r2"));
        let other = Account { uuid: "f".repeat(32), ..old };
        assert_eq!(other.renewed(&endpoints(&server), "app").unwrap_err(), SIGN_IN_AGAIN);
    }

    #[test]
    fn an_unapproved_app_and_a_missing_xbox_profile_say_so() {
        let server = Server::new();
        let ms = || Microsoft { access: "a".into(), refresh: "r".into() };
        server.answer("/xbl", 200, r#"{"Token":"t"}"#);
        server.answer("/xsts", 401, r#"{"XErr":2148916233}"#);
        server.answer("/xsts", 200, r#"{"Token":"t","DisplayClaims":{"xui":[{"uhs":"h"}]}}"#);
        server.answer("/mc/authentication/login_with_xbox", 403, "");
        let error = finish(&endpoints(&server), ms()).unwrap_err();
        assert!(error.contains("no Xbox profile"), "{error}");
        let error = finish(&endpoints(&server), ms()).unwrap_err();
        assert!(error.contains("hasn't approved"), "{error}");
    }

    #[test]
    fn tokens_stay_out_of_debug_text() {
        let account = Account {
            name: "Steve".into(),
            uuid: "u".into(),
            xuid: None,
            refresh: "secret-r".into(),
            token: "secret-t".into(),
            expires_at: 0,
        };
        assert!(!format!("{account:?}").contains("secret"));
    }
}
