//! ChatGPT plan OAuth for a local, single-account public client.
//! <https://developers.openai.com/siwc/token-sharing-open-source/sign-in>
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::PathBuf,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};
use uuid::Uuid;

const AUTH: &str = "https://auth.openai.com";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const RESOURCE: &str = "https://api.openai.com/v1";
const LOGIN: &str = "Run `bashcrab auth login chatgpt` to connect a ChatGPT plan.";
const DYNAMIC: &str = "dynamic_agent_client";

pub(crate) fn client() -> Result<Client> {
    Ok(Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()?)
}

#[derive(Serialize, Deserialize, Default)]
struct Account {
    host: String,
    client_id: Option<String>,
    subject: Option<String>,
    session: Option<Session>,
}
#[derive(Serialize, Deserialize)]
struct Session {
    access: String,
    refresh: Option<String>,
    expires: i64,
    scope: String,
}
impl Session {
    fn allowed(&self) -> bool {
        ["chatgpt.tokens.use.direct", "resource.invoke"]
            .iter()
            .all(|s| self.scope.split_ascii_whitespace().any(|v| v == *s))
    }
}
#[derive(Deserialize)]
struct Grant {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    expires_in: i64,
    scope: Option<String>,
}
impl Grant {
    fn session(self, previous: Option<Session>) -> Result<Session> {
        ensure!(
            !self.access_token.is_empty() && self.expires_in > 0,
            "Invalid ChatGPT token response"
        );
        let (scope, refresh) = previous.map(|p| (p.scope, p.refresh)).unwrap_or_default();
        Ok(Session {
            access: self.access_token,
            refresh: self.refresh_token.or(refresh),
            scope: self.scope.unwrap_or(scope),
            expires: chrono::Utc::now()
                .timestamp()
                .saturating_add(self.expires_in),
        })
    }
}

// Serialize refresh across processes. A lock on the replaced file would be lost on rename.
struct Store {
    dir: PathBuf,
    _lock: File,
}
impl Store {
    fn directory() -> Result<PathBuf> {
        let dir = dirs::config_dir()
            .filter(|d| d.is_absolute())
            .context("No private configuration directory")?
            .join("bashcrab/chatgpt");
        Ok(dir)
    }
    async fn open() -> Result<Self> {
        Self::at(Self::directory()?).await
    }
    async fn at(dir: PathBuf) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        Self::check_dir(&dir)?;
        let lock = File::options()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .mode(0o600)
            .open(dir.join("lock"))?;
        for _ in 0..350 {
            match lock.try_lock() {
                Ok(()) => return Ok(Self { dir, _lock: lock }),
                Err(std::fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(100)).await
                }
                Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }
        bail!("Another Bashcrab process is signing in or refreshing ChatGPT. Try again.")
    }
    fn check_dir(dir: &std::path::Path) -> Result<()> {
        let meta = dir.symlink_metadata()?;
        ensure!(
            meta.is_dir()
                && meta.mode() & 0o077 == 0
                && meta.uid() == nix::unistd::geteuid().as_raw(),
            "ChatGPT directory must be private and owned by you"
        );
        Ok(())
    }
    fn read(&self) -> Result<Account> {
        Self::snapshot(&self.dir)
    }

    // Atomic replacement lets status read a consistent snapshot during a login.
    fn snapshot(dir: &std::path::Path) -> Result<Account> {
        let path = dir.join("account.json");
        match path.symlink_metadata() {
            Ok(m) => ensure!(
                m.is_file() && m.mode() & 0o077 == 0,
                "ChatGPT credentials must be a private file"
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Account {
                    host: Uuid::new_v4().urn().to_string(),
                    ..Default::default()
                })
            }
            Err(e) => return Err(e.into()),
        }
        serde_json::from_slice(&fs::read(path)?)
            .map_err(|_| anyhow!("Invalid ChatGPT credentials file"))
    }
    fn save(&self, a: &Account) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        file.write_all(&serde_json::to_vec(a)?)?;
        file.as_file().sync_all()?;
        file.persist(self.dir.join("account.json"))?;
        Ok(())
    }
}

fn random() -> String {
    URL_SAFE_NO_PAD.encode(
        [
            Uuid::new_v4().as_bytes().as_slice(),
            Uuid::new_v4().as_bytes().as_slice(),
        ]
        .concat(),
    )
}
fn authorize(a: &Account, redirect: &str, state: &str, nonce: &str, verifier: &str) -> Url {
    let mut url = Url::parse("https://auth.openai.com/api/accounts/authorize").unwrap();
    url.query_pairs_mut().extend_pairs([
        ("client_id", a.client_id.as_deref().unwrap_or(DYNAMIC)),
        ("ext_agent_host_id", &a.host),
        ("response_type", "code"),
        ("redirect_uri", redirect),
        ("resource", RESOURCE),
        (
            "scope",
            "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
        ),
        ("state", state),
        ("nonce", nonce),
        ("code_challenge_method", "S256"),
        (
            "code_challenge",
            &URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
        ),
    ]);
    if a.client_id.is_none() {
        url.query_pairs_mut()
            .append_pair("agent_name_hint", "Bashcrab");
    }
    url
}

fn parse_callback(target: &str, state: &str, registered: Option<&str>) -> Result<(String, String)> {
    ensure!(target.starts_with("/auth/callback?"), "Unexpected callback");
    let url = Url::parse(&format!("http://127.0.0.1{target}"))
        .map_err(|_| anyhow!("Invalid callback"))?;
    let param = |key: &str| -> Result<Option<String>> {
        let mut values = url.query_pairs().filter(|(k, _)| k == key);
        let first = values.next().map(|(_, v)| v.into_owned());
        ensure!(values.next().is_none(), "Duplicate callback parameter");
        Ok(first)
    };
    ensure!(
        param("state")?.as_deref() == Some(state),
        "Invalid ChatGPT sign-in state"
    );
    ensure!(
        param("error")?.is_none(),
        "ChatGPT sign-in was declined or failed"
    );
    let issued = param("client_id")?
        .or_else(|| registered.map(str::to_owned))
        .context("Missing ChatGPT client registration")?;
    ensure!(
        !issued.is_empty() && issued != DYNAMIC && registered.is_none_or(|id| id == issued),
        "Unexpected ChatGPT registration"
    );
    Ok((
        issued,
        param("code")?
            .filter(|v| !v.is_empty())
            .context("Missing sign-in code")?,
    ))
}

async fn callback(
    listener: TcpListener,
    state: &str,
    id: Option<&str>,
) -> Result<(String, String)> {
    loop {
        let (mut socket, _) = listener.accept().await?;
        let mut line = String::new();
        let mut reader = BufReader::new((&mut socket).take(16384));
        let Ok(Ok(_)) = timeout(Duration::from_secs(3), reader.read_line(&mut line)).await else {
            continue;
        };
        let Some(target) = line
            .strip_prefix("GET ")
            .and_then(|s| s.split_once(' '))
            .map(|(s, _)| s)
        else {
            continue;
        };
        if !target.starts_with("/auth/callback?") {
            continue;
        }
        let result = parse_callback(target, state, id);
        let reply = concat!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n",
            "Cache-Control: no-store\r\nConnection: close\r\n\r\n",
            "Return to Bashcrab in your terminal to check sign-in."
        );
        let _ = socket.write_all(reply.as_bytes()).await;
        return result;
    }
}

async fn exchange(http: &Client, params: &[(&str, &str)]) -> Result<Grant> {
    let res = http
        .post(TOKEN)
        .form(params)
        .send()
        .await
        .map_err(|_| anyhow!("ChatGPT token endpoint unavailable"))?;
    ensure!(
        res.status().is_success(),
        "ChatGPT authorization failed ({}). {LOGIN}",
        res.status()
    );
    res.json()
        .await
        .map_err(|_| anyhow!("Invalid ChatGPT grant"))
}

#[derive(Deserialize)]
struct Identity {
    sub: String,
    nonce: String,
}
fn verify(token: &str, keys: &JwkSet, id: &str, nonce: &str) -> Result<String> {
    let kid = decode_header(token)?
        .kid
        .context("Missing signing key ID")?;
    let key = DecodingKey::from_jwk(keys.find(&kid).context("Unknown signing key")?)?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_audience(&[id]);
    validation.set_issuer(&[AUTH]);
    validation.set_required_spec_claims(&["iss", "exp", "aud", "sub"]);
    validation.leeway = 0;
    let claims = decode::<Identity>(token, &key, &validation)?.claims;
    ensure!(
        claims.nonce == nonce && !claims.sub.is_empty(),
        "Invalid ChatGPT identity"
    );
    Ok(claims.sub)
}

pub async fn login() -> Result<()> {
    let store = Store::open().await?;
    let mut a = store.read()?;
    store.save(&a)?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let redirect = format!("http://{}/auth/callback", listener.local_addr()?);
    let (state, nonce, verifier) = (random(), random(), random());
    let url = authorize(&a, &redirect, &state, &nonce, &verifier);
    eprintln!("Continue with ChatGPT in your browser. Requests use plan allowance or available credits. Credentials are stored locally in {} (owner only).",store.dir.display());
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if !std::process::Command::new(opener)
        .arg(url.as_str())
        .status()
        .is_ok_and(|s| s.success())
    {
        eprintln!("Open this temporary link in a browser on this computer:\n{url}");
    }
    let (id, code) = timeout(
        Duration::from_secs(180),
        callback(listener, &state, a.client_id.as_deref()),
    )
    .await
    .context("ChatGPT sign-in timed out")??;
    a.client_id = Some(id.clone());
    store.save(&a)?;
    let http = client()?;
    let grant = exchange(
        &http,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &id),
            ("redirect_uri", &redirect),
            ("code", &code),
            ("code_verifier", &verifier),
            ("resource", RESOURCE),
        ],
    )
    .await?;
    let keys = http
        .get("https://auth.openai.com/.well-known/jwks.json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let subject = verify(
        grant.id_token.as_deref().context("Missing ID token")?,
        &keys,
        &id,
        &nonce,
    )
    .map_err(|_| anyhow!("Could not verify ChatGPT identity"))?;
    ensure!(
        a.subject.as_ref().is_none_or(|s| s == &subject),
        "ChatGPT account changed"
    );
    a.subject = Some(subject);
    a.session = Some(grant.session(None)?);
    store.save(&a)?;
    require_access(&a)?;
    eprintln!("ChatGPT plan access granted.");
    Ok(())
}
fn require_access(a: &Account) -> Result<&Session> {
    let session = a.session.as_ref().context(LOGIN)?;
    ensure!(
        session.allowed(),
        "Signed in without ChatGPT plan permission. Enable plan usage in ChatGPT settings. {LOGIN}"
    );
    Ok(session)
}
pub fn status() -> Result<&'static str> {
    // A status check must not create credentials or a lock directory.
    let dir = Store::directory()?;
    if !dir.try_exists()? {
        return Ok("signed out");
    }
    Store::check_dir(&dir)?;
    let a = Store::snapshot(&dir)?;
    Ok(match a.session {
        None => "signed out",
        Some(s) if !s.allowed() => "signed in without plan permission",
        Some(s) if s.expires <= chrono::Utc::now().timestamp() && s.refresh.is_none() => {
            "expired, sign in again"
        }
        Some(_) => "plan permission granted",
    })
}

pub async fn logout() -> Result<()> {
    let store = Store::open().await?;
    let mut a = store.read()?;
    let Some(session) = a.session.take() else {
        println!("ChatGPT already signed out.");
        return Ok(());
    };
    let mut revoked = false;
    if let (Some(refresh), Some(id)) = (session.refresh, a.client_id.as_ref()) {
        let http = client()?;
        for attempt in 0..2 {
            let res = http
                .post("https://auth.openai.com/api/accounts/oauth/revoke")
                .form(&[
                    ("token", refresh.as_str()),
                    ("token_type_hint", "refresh_token"),
                    ("client_id", id),
                ])
                .send()
                .await;
            match res {
                Ok(r) if r.status().is_success() => {
                    revoked = true;
                    break;
                }
                Ok(r) if r.status().is_client_error() => break,
                _ if attempt == 0 => tokio::time::sleep(Duration::from_secs(1)).await,
                _ => break,
            }
        }
    }
    store.save(&a)?;
    println!("Signed out of ChatGPT locally.");
    if !revoked {
        eprintln!("Remote revocation unconfirmed. Disconnect Bashcrab in ChatGPT settings.")
    }
    Ok(())
}

pub(crate) async fn token(http: &Client) -> Result<String> {
    let store = Store::open().await?;
    let mut a = store.read()?;
    let s = require_access(&a)?;
    if s.expires <= chrono::Utc::now().timestamp() + 60 {
        let grant = exchange(
            http,
            &[
                ("grant_type", "refresh_token"),
                ("client_id", a.client_id.as_deref().context(LOGIN)?),
                ("refresh_token", s.refresh.as_deref().context(LOGIN)?),
                ("resource", RESOURCE),
            ],
        )
        .await?;
        a.session = Some(grant.session(a.session.take())?);
        store.save(&a)?;
    }
    Ok(require_access(&a)?.access.clone())
}

pub(crate) async fn connected() -> Result<bool> {
    Ok(Store::open()
        .await?
        .read()?
        .session
        .is_some_and(|s| s.allowed()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registration_and_reauthorization() {
        let mut a = Account {
            host: "urn:uuid:test".into(),
            ..Default::default()
        };
        let params = |a: &Account| {
            authorize(
                a,
                "http://127.0.0.1:12345/auth/callback",
                "state",
                "nonce",
                "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
            )
            .query_pairs()
            .into_owned()
            .collect::<std::collections::HashMap<_, _>>()
        };
        let first = params(&a);
        assert_eq!(
            first["code_challenge"],
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(first["client_id"], DYNAMIC);
        assert_eq!(first["agent_name_hint"], "Bashcrab");
        a.client_id = Some("issued".into());
        let again = params(&a);
        assert_eq!(again["client_id"], "issued");
        assert!(!again.contains_key("agent_name_hint"));
        assert_eq!(again["ext_agent_host_id"], first["ext_agent_host_id"]);
    }
    #[test]
    fn callback_binds_state_and_registration() {
        let parse = |params: &str, id| parse_callback(&format!("/auth/callback?{params}"), "s", id);
        for bad in [
            "state=x&code=c&client_id=i",
            "state=s&code=c",
            "state=s&code=c&client_id=dynamic_agent_client",
            "state=s&error=access_denied&code=c&client_id=i",
            "state=s&state=x&code=c&client_id=i",
        ] {
            assert!(parse(bad, None).is_err());
        }
        assert!(parse("state=s&code=c&client_id=x", Some("i")).is_err());
        for result in [
            parse("state=s&code=c&client_id=i", None),
            parse("state=s&code=c", Some("i")),
        ] {
            assert_eq!(result.unwrap(), ("i".into(), "c".into()));
        }
    }
    #[test]
    fn scope_and_rotating_credentials() {
        let grant = |scope: Option<&str>, refresh: &str| Grant {
            access_token: "access".into(),
            refresh_token: Some(refresh.into()),
            expires_in: 300,
            scope: scope.map(str::to_owned),
            id_token: None,
        };
        assert!(!grant(Some("openid resource.invoke"), "r")
            .session(None)
            .unwrap()
            .allowed());
        let s = grant(Some("chatgpt.tokens.use.direct resource.invoke"), "a")
            .session(None)
            .unwrap();
        let refreshed = grant(None, "b").session(Some(s)).unwrap();
        assert!(refreshed.allowed());
        assert_eq!(refreshed.refresh.as_deref(), Some("b"));
        assert!(!grant(Some("openid"), "c")
            .session(Some(refreshed))
            .unwrap()
            .allowed());
    }
    #[tokio::test]
    async fn private_atomic_storage_and_exclusive_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("private");
        let store = Store::at(dir.clone()).await.unwrap();
        let a = store.read().unwrap();
        store.save(&a).unwrap();
        assert_eq!(
            fs::metadata(dir.join("account.json")).unwrap().mode() & 0o777,
            0o600
        );
        assert!(timeout(Duration::from_millis(30), Store::at(dir.clone()))
            .await
            .is_err());
        drop(store);
        assert_eq!(Store::at(dir).await.unwrap().read().unwrap().host, a.host);
    }
}
