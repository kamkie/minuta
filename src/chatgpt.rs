//! Sign in with ChatGPT for local clients. The plan applies only to Responses.
use crate::{
    i18n::tr,
    store::{self, Result},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};

const ISSUER: &str = "https://auth.openai.com";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const RESOURCE: &str = "https://api.openai.com/v1";
const DYNAMIC: &str = "dynamic_agent_client";
const PERMISSION: &str = "chatgpt.tokens.use.direct";
pub const USAGE: &str = "https://chatgpt.com/settings/usage";

// Minuta is single-instance. Serialize rotating refresh tokens, including concurrent
// model discovery and live analysis. Never hold this lock while waiting for a browser.
static SESSION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn invalid() -> String {
    tr(
        "Could not verify ChatGPT sign-in.",
        "Nie udało się potwierdzić logowania do ChatGPT.",
    )
    .into()
}
fn offline() -> String {
    tr(
        "Could not connect to ChatGPT.",
        "Nie udało się połączyć z ChatGPT.",
    )
    .into()
}
fn reconnect() -> String {
    tr(
        "Sign in to ChatGPT again or choose an API key.",
        "Zaloguj się ponownie do ChatGPT lub wybierz klucz API.",
    )
    .into()
}
fn storage_error() -> String {
    tr(
        "Could not access the protected ChatGPT profile.",
        "Nie można uzyskać dostępu do chronionego profilu ChatGPT.",
    )
    .into()
}
pub fn limit() -> String {
    tr(
        "ChatGPT usage limit reached. Manage usage or switch to an API key in Accounts.",
        "Osiągnięto limit ChatGPT. Sprawdź użycie lub wybierz klucz API w panelu Konta.",
    )
    .into()
}

fn client() -> Result<Client> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| offline())
}

// An OAuth token set can exceed the Windows generic credential blob limit.
fn protect(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().map_err(|_| storage_error())?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI reads input synchronously and returns a LocalAlloc buffer owned by us.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return Err(storage_error());
        }
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Profile {
    client_id: String,
    subject: String,
    email: String,
    tokens: Option<Tokens>,
    use_plan: bool,
    paused: bool,
}

#[derive(Serialize, Deserialize)]
struct Tokens {
    // One sign-in can rotate access tokens without changing the owner of a live meeting.
    #[serde(default)]
    login: Option<[u8; 32]>,
    access_token: String,
    refresh_token: String,
    scope: String,
    expires_at: i64,
}

impl Tokens {
    fn login(&self) -> [u8; 32] {
        self.login
            .unwrap_or_else(|| Sha256::digest(self.access_token.as_bytes()).into())
    }
}

impl Profile {
    fn path(root: &Path, account: &str) -> Result<PathBuf> {
        if !matches!(account, "work" | "personal") {
            return Err(storage_error());
        }
        Ok(root
            .parent()
            .ok_or_else(storage_error)?
            .join(format!("chatgpt-{account}.dat")))
    }
    fn read(root: &Path, account: &str) -> Result<Self> {
        match fs::read(Self::path(root, account)?) {
            Ok(data) => {
                serde_json::from_slice(&protect(&data, false)?).map_err(|_| storage_error())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err(storage_error()),
        }
    }
    fn save(&self, root: &Path, account: &str) -> Result<()> {
        let bytes = serde_json::to_vec(self).map_err(|_| storage_error())?;
        store::replace(&Self::path(root, account)?, protect(&bytes, true)?)
    }
    fn allowed(&self) -> bool {
        self.tokens
            .as_ref()
            .is_some_and(|t| t.scope.split_whitespace().any(|s| s == PERMISSION))
    }
    fn status(&self) -> Value {
        json!({"email":self.email,"registered":!self.client_id.is_empty(),"connected":self.tokens.is_some(),
            "allowed":self.allowed(),"plan":self.use_plan,"paused":self.paused})
    }
}

pub fn status(root: &Path, account: &str) -> Value {
    Profile::read(root, account)
        .map(|p| p.status())
        .unwrap_or_else(|_| json!({"error":storage_error()}))
}

pub async fn select(root: &Path, account: &str, plan: bool) -> Result<()> {
    let _guard = SESSION.lock().await;
    let mut profile = Profile::read(root, account)?;
    if plan && !profile.allowed() {
        return Err(reconnect());
    }
    profile.use_plan = plan;
    profile.paused = false;
    profile.save(root, account)
}

pub async fn pause(root: &Path, account: &str, token: &str) -> Result<()> {
    let _guard = SESSION.lock().await;
    let mut profile = Profile::read(root, account)?;
    if profile.use_plan
        && profile
            .tokens
            .as_ref()
            .is_some_and(|t| t.access_token == token)
    {
        profile.paused = true;
        profile.save(root, account)?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct Grant {
    access_token: String,
    refresh_token: Option<String>,
    token_type: String,
    expires_in: i64,
    scope: Option<String>,
    id_token: Option<String>,
}
impl Grant {
    fn tokens(self, previous: Option<&Tokens>) -> Result<Tokens> {
        if self.access_token.is_empty()
            || !self.token_type.eq_ignore_ascii_case("bearer")
            || self.expires_in <= 0
        {
            return Err(invalid());
        }
        let scope = self
            .scope
            .or_else(|| previous.map(|t| t.scope.clone()))
            .ok_or_else(invalid)?;
        Ok(Tokens {
            login: previous.map(Tokens::login),
            access_token: self.access_token,
            refresh_token: self
                .refresh_token
                .or_else(|| previous.map(|t| t.refresh_token.clone()))
                .unwrap_or_default(),
            scope,
            expires_at: Utc::now()
                .timestamp()
                .checked_add(self.expires_in)
                .ok_or_else(invalid)?,
        })
    }
}

async fn exchange(client: &Client, form: &[(&str, &str)]) -> Result<reqwest::Response> {
    client
        .post(TOKEN)
        .form(form)
        .send()
        .await
        .map_err(|_| offline())
}

fn expired(error: &Value) -> bool {
    matches!(
        error["error"]
            .as_str()
            .or_else(|| error["error"]["code"].as_str()),
        Some(
            "invalid_grant"
                | "invalid_refresh_token"
                | "token_expired"
                | "refresh_token_expired"
                | "refresh_token_invalidated"
                | "refresh_token_reused"
        )
    )
}

/// None means the user chose API billing. A broken or expired plan is never a key.
pub async fn access(root: &Path, account: &str, discovery: bool) -> Result<Option<String>> {
    Ok(credentials(root, account, discovery)
        .await?
        .map(|(key, _)| key))
}

pub async fn credentials(
    root: &Path,
    account: &str,
    discovery: bool,
) -> Result<Option<(String, [u8; 32])>> {
    let _guard = SESSION.lock().await;
    let mut profile = Profile::read(root, account)?;
    if !profile.use_plan {
        return Ok(None);
    }
    if profile.paused && !discovery {
        return Err(limit());
    }
    if !profile.allowed() {
        return Err(reconnect());
    }
    let tokens = profile.tokens.as_ref().ok_or_else(reconnect)?;
    if tokens.expires_at > Utc::now().timestamp() + 90 {
        return Ok(Some((tokens.access_token.clone(), tokens.login())));
    }
    if tokens.refresh_token.is_empty() {
        profile.tokens = None;
        profile.save(root, account)?;
        return Err(reconnect());
    }
    let response = exchange(
        &client()?,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &tokens.refresh_token),
            ("client_id", &profile.client_id),
            ("resource", RESOURCE),
        ],
    )
    .await?;
    if !response.status().is_success() {
        if expired(&response.json().await.unwrap_or(Value::Null)) {
            profile.tokens = None;
            profile.save(root, account)?;
            return Err(reconnect());
        }
        return Err(offline());
    }
    let grant: Grant = response.json().await.map_err(|_| invalid())?;
    profile.tokens = Some(grant.tokens(Some(tokens))?);
    profile.save(root, account)?;
    if !profile.allowed() {
        return Err(reconnect());
    }
    Ok(profile.tokens.map(|t| (t.access_token.clone(), t.login())))
}

async fn revoke(profile: &Profile) -> Result<()> {
    let Some(token) = profile
        .tokens
        .as_ref()
        .map(|t| &t.refresh_token)
        .filter(|s| !s.is_empty())
    else {
        return Ok(());
    };
    let http = client()?;
    let metadata: Value = http
        .get(format!("{ISSUER}/.well-known/openid-configuration"))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| offline())?
        .json()
        .await
        .map_err(|_| invalid())?;
    let url = Url::parse(
        metadata["revocation_endpoint"]
            .as_str()
            .ok_or_else(invalid)?,
    )
    .map_err(|_| invalid())?;
    if url.origin() != Url::parse(ISSUER).unwrap().origin() {
        return Err(invalid());
    }
    for attempt in 0..2 {
        let r = http
            .post(url.clone())
            .form(&[
                ("token", token.as_str()),
                ("token_type_hint", "refresh_token"),
                ("client_id", &profile.client_id),
            ])
            .send()
            .await;
        if let Ok(resp) = r {
            if resp.status() == 200 {
                return Ok(());
            }
            if !resp.status().is_server_error() {
                break;
            }
        }
        if attempt == 0 {
            tokio::time::sleep(Duration::from_secs(1)).await
        }
    }
    Err(offline())
}

pub async fn sign_out(root: &Path, account: &str) -> Result<()> {
    let _guard = SESSION.lock().await;
    let mut profile = Profile::read(root, account)?;
    let revoked = revoke(&profile).await;
    profile.tokens = None;
    profile.paused = false;
    profile.save(root, account)?;
    revoked.map_err(|_| {
        tr(
            "Signed out locally. Check app access in ChatGPT settings to confirm disconnection.",
            "Wylogowano lokalnie. Sprawdź dostęp aplikacji w ustawieniach ChatGPT.",
        )
        .into()
    })
}

fn random() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| invalid())?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub struct Login {
    listener: Option<std::net::TcpListener>,
    redirect: String,
    state: String,
    nonce: String,
    verifier: String,
    client_id: String,
    subject: String,
    pub url: Url,
}

impl Login {
    pub fn begin(root: &Path, account: &str, new_account: bool) -> Result<Self> {
        let saved = if new_account {
            Profile::default()
        } else {
            Profile::read(root, account)?
        };
        let path = root
            .parent()
            .ok_or_else(storage_error)?
            .join("chatgpt-host");
        let host = match fs::read_to_string(&path) {
            Ok(host) => uuid::Uuid::parse_str(&host).map_err(|_| storage_error())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let host = uuid::Uuid::new_v4();
                store::replace(&path, host.to_string())?;
                host
            }
            Err(_) => return Err(storage_error()),
        };
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|_| offline())?;
        listener.set_nonblocking(true).map_err(|_| offline())?;
        let redirect = format!(
            "http://{}/auth/callback",
            listener.local_addr().map_err(|_| offline())?
        );
        let (state, nonce, verifier) = (random()?, random()?, random()?);
        let mut url = Url::parse("https://auth.openai.com/api/accounts/authorize").unwrap();
        {
            let mut query = url.query_pairs_mut();
            if saved.client_id.is_empty() {
                query
                    .append_pair("client_id", DYNAMIC)
                    .append_pair("agent_name_hint", "Minuta");
            } else {
                query.append_pair("client_id", &saved.client_id);
                if saved.tokens.is_some() && !saved.allowed() {
                    query.append_pair("prompt", "consent");
                }
            }
            query
                .append_pair("ext_agent_host_id", &host.urn().to_string())
                .append_pair("redirect_uri", &redirect)
                .append_pair("response_type", "code")
                .append_pair(
                    "scope",
                    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
                )
                .append_pair("resource", RESOURCE)
                .append_pair("state", &state)
                .append_pair("nonce", &nonce)
                .append_pair("code_challenge_method", "S256")
                .append_pair(
                    "code_challenge",
                    &URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier)),
                );
        }
        Ok(Self {
            listener: Some(listener),
            redirect,
            state,
            nonce,
            verifier,
            client_id: saved.client_id,
            subject: saved.subject,
            url,
        })
    }

    fn callback(&self, line: &str) -> Option<Result<(String, String)>> {
        let target = line.strip_prefix("GET ")?.split_once(' ')?.0;
        let query = target.strip_prefix("/auth/callback?")?;
        let mut url = Url::parse(&self.redirect).ok()?;
        url.set_query(Some(query));
        let mut fields = std::collections::HashMap::new();
        for (k, v) in url.query_pairs() {
            if fields.insert(k, v).is_some() {
                return None;
            }
        }
        if fields.get("state")? != &self.state {
            return None;
        }
        if fields.contains_key("error") {
            return Some(Err(tr(
                "ChatGPT sign-in cancelled.",
                "Anulowano logowanie do ChatGPT.",
            )
            .into()));
        }
        let client = fields
            .get("client_id")
            .map_or(self.client_id.as_str(), |v| v.as_ref());
        if client.is_empty()
            || client == DYNAMIC
            || (!self.client_id.is_empty() && client != self.client_id)
        {
            return Some(Err(invalid()));
        }
        Some(
            fields
                .get("code")
                .filter(|c| !c.is_empty())
                .map(|code| (code.to_string(), client.to_owned()))
                .ok_or_else(invalid),
        )
    }

    async fn receive(&mut self) -> Result<(String, String)> {
        let listener = TcpListener::from_std(self.listener.take().ok_or_else(offline)?)
            .map_err(|_| offline())?;
        loop {
            let (mut stream, _) = listener.accept().await.map_err(|_| offline())?;
            let mut line = String::new();
            let mut read = BufReader::new((&mut stream).take(16384));
            if !matches!(
                timeout(Duration::from_secs(2), read.read_line(&mut line)).await,
                Ok(Ok(_))
            ) || !line.ends_with('\n')
            {
                continue;
            }
            let Some(result) = self.callback(&line) else {
                continue;
            };
            let message = tr(
                "Return to Minuta to check sign-in. You can close this tab.",
                "Wróć do Minuty, aby sprawdzić logowanie. Możesz zamknąć tę kartę.",
            );
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{message}",
                message.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            return result;
        }
    }

    pub async fn finish(mut self, root: &Path, account: &str) -> Result<()> {
        let (code, client_id) = timeout(Duration::from_secs(300), self.receive())
            .await
            .map_err(|_| {
                tr(
                    "ChatGPT sign-in timed out.",
                    "Upłynął czas logowania do ChatGPT.",
                )
            })??;
        let http = client()?;
        let response = exchange(
            &http,
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("client_id", &client_id),
                ("redirect_uri", &self.redirect),
                ("code_verifier", &self.verifier),
                ("resource", RESOURCE),
            ],
        )
        .await?;
        let grant: Grant = response
            .error_for_status()
            .map_err(|_| invalid())?
            .json()
            .await
            .map_err(|_| invalid())?;
        let keys: JwkSet = http
            .get(format!("{ISSUER}/.well-known/jwks.json"))
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|_| offline())?
            .json()
            .await
            .map_err(|_| invalid())?;
        let identity = verify(
            grant.id_token.as_deref().ok_or_else(invalid)?,
            &keys,
            &client_id,
            &self.nonce,
            &self.subject,
        )?;
        let profile = Profile {
            client_id,
            subject: identity.sub,
            email: identity.email,
            tokens: Some(grant.tokens(None)?),
            use_plan: true,
            paused: false,
        };
        let _guard = SESSION.lock().await;
        profile.save(root, account)?;
        if !profile.allowed() {
            return Err(tr(
                "Signed in. Enable ChatGPT plan usage or select an API key.",
                "Zalogowano. Włącz użycie planu ChatGPT lub wybierz klucz API.",
            )
            .into());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Identity {
    sub: String,
    #[serde(default)]
    email: String,
    nonce: String,
    azp: Option<String>,
}
fn verify(
    token: &str,
    keys: &JwkSet,
    client: &str,
    nonce: &str,
    subject: &str,
) -> Result<Identity> {
    let header = decode_header(token).map_err(|_| invalid())?;
    let kid = header.kid.filter(|s| !s.is_empty()).ok_or_else(invalid)?;
    let jwk = keys.find(&kid).ok_or_else(invalid)?;
    let key = DecodingKey::from_jwk(jwk).map_err(|_| invalid())?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_issuer(&[ISSUER]);
    validation.set_audience(&[client]);
    validation.set_required_spec_claims(&["iss", "aud", "exp", "sub"]);
    validation.leeway = 0;
    let identity = decode::<Identity>(token, &key, &validation)
        .map_err(|_| invalid())?
        .claims;
    if identity.nonce != nonce
        || identity.sub.is_empty()
        || (!subject.is_empty() && identity.sub != subject)
        || identity.azp.as_deref().is_some_and(|s| s != client)
    {
        return Err(invalid());
    }
    Ok(identity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn registration_uses_pkce_and_pins_returning_client() {
        let temp = tempfile::tempdir().unwrap();
        let root = &temp.path().join("Spotkania");
        let login = Login::begin(root, "work", false).unwrap();
        let query = login.url.query_pairs().collect::<HashMap<_, _>>();
        assert_eq!(query["client_id"], DYNAMIC);
        assert_eq!(query["agent_name_hint"], "Minuta");
        assert_eq!(
            query["code_challenge"],
            URL_SAFE_NO_PAD.encode(Sha256::digest(&login.verifier))
        );
        assert!(query["redirect_uri"].starts_with("http://127.0.0.1:"));
        assert_eq!(query["redirect_uri"], login.redirect);
        assert!(
            login
                .callback("GET /auth/callback?state=bad&code=x HTTP/1.1")
                .is_none()
        );
        let reply = |l: &Login, params: &str| {
            l.callback(&format!(
                "GET /auth/callback?state={}&{params} HTTP/1.1",
                l.state
            ))
            .unwrap()
        };
        assert!(reply(&login, "code=x").is_err());
        assert!(reply(&login, "error=access_denied").is_err());
        assert_eq!(
            reply(&login, "code=x&client_id=client").unwrap(),
            ("x".into(), "client".into())
        );
        Profile {
            client_id: "client".into(),
            subject: "person".into(),
            ..Default::default()
        }
        .save(root, "work")
        .unwrap();
        let next = Login::begin(root, "work", false).unwrap();
        let params = next.url.query_pairs().collect::<HashMap<_, _>>();
        assert_eq!(query["ext_agent_host_id"], params["ext_agent_host_id"]);
        assert_ne!(query["nonce"], params["nonce"]);
        assert_eq!(params["client_id"], "client");
        assert!(!params.contains_key("agent_name_hint"));
        assert!(reply(&next, "code=x&client_id=wrong").is_err());
        assert_eq!(reply(&next, "code=x").unwrap().1, "client");
    }

    #[tokio::test]
    async fn loopback_accepts_only_matching_callback() {
        let temp = tempfile::tempdir().unwrap();
        let mut login = Login::begin(&temp.path().join("Spotkania"), "personal", false).unwrap();
        let url = format!(
            "{}?code=test%2Bcode&client_id=issued&state={}",
            login.redirect, login.state
        );
        let browser = async {
            let client = Client::builder().no_proxy().build().unwrap();
            let r = client.get(url).send().await.unwrap();
            assert!(r.status().is_success());
            assert!(!r.text().await.unwrap().contains("test+code"));
        };
        let (r, ()) = timeout(Duration::from_secs(5), async {
            tokio::join!(login.receive(), browser)
        })
        .await
        .unwrap();
        assert_eq!(r.unwrap(), ("test+code".into(), "issued".into()));
    }

    #[test]
    fn refresh_rotates_credentials_and_honors_scope_changes() {
        let old = Tokens {
            login: None,
            access_token: "old".into(),
            refresh_token: "previous".into(),
            scope: PERMISSION.into(),
            expires_at: 0,
        };
        let grant: Grant = serde_json::from_value(json!({
            "access_token":"new","token_type":"Bearer","expires_in":3600,"refresh_token":"rotated"
        }))
        .unwrap();
        let latest = grant.tokens(Some(&old)).unwrap();
        assert_eq!(latest.login(), old.login());
        assert_ne!(latest.access_token, old.access_token);
        assert_eq!(latest.scope, PERMISSION);
        assert_eq!(latest.refresh_token, "rotated");
        let grant: Grant = serde_json::from_value(json!({
            "access_token":"newer","token_type":"Bearer","expires_in":3600,"scope":"openid"
        }))
        .unwrap();
        let tokens = grant.tokens(Some(&latest)).unwrap();
        assert_eq!(tokens.refresh_token, "rotated");
        assert_eq!(tokens.scope, "openid");
        assert!(expired(&json!({"error":"invalid_grant"})));
        assert!(!expired(&json!({"error":"temporarily_unavailable"})));
    }

    #[test]
    fn validates_signed_identity_before_activating_plan() {
        use jsonwebtoken::{EncodingKey, Header, encode};
        use rsa::{pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
        let key = rsa::PrivateKey::new(&mut rand::rng(), 2048).unwrap();
        let jwks = serde_json::from_value(
            json!({"keys":[{"kty":"RSA","kid":"test","alg":"RS256","use":"sig",
          "n":URL_SAFE_NO_PAD.encode(key.n().to_be_bytes()),"e":"AQAB"}]}),
        )
        .unwrap();
        let mut h = Header::new(Algorithm::RS256);
        h.kid = Some("test".into());
        let nonce = random().unwrap();
        let different_nonce = random().unwrap();
        let encode_claims = |iss: &str, exp: i64| {
            encode(
                &h,
                &json!({"iss":iss,"sub":"alice","nonce":nonce,"aud":"client","exp":exp}),
                &EncodingKey::from_rsa_der(key.to_pkcs1_der().unwrap().as_bytes()),
            )
            .unwrap()
        };
        let exp = Utc::now().timestamp() + 300;
        let token = encode_claims(ISSUER, exp);
        assert!(verify(&token, &jwks, "client", &nonce, "alice").is_ok());
        assert!(verify(&token, &jwks, "wrong", &nonce, "").is_err());
        assert!(verify(&token, &jwks, "client", &different_nonce, "").is_err());
        assert!(verify(&token, &jwks, "client", &nonce, "bob").is_err());
        assert!(verify(&encode_claims("other", exp), &jwks, "client", &nonce, "").is_err());
        assert!(verify(&encode_claims(ISSUER, 1), &jwks, "client", &nonce, "").is_err());
        assert!(verify(&format!("{token}a"), &jwks, "client", &nonce, "").is_err());
    }

    #[tokio::test]
    async fn profile_is_protected_and_paid_fallback_requires_selection() {
        let temp = tempfile::tempdir().unwrap();
        let root = &temp.path().join("Spotkania");
        let mut p = Profile {
            use_plan: true,
            client_id: "issued".into(),
            subject: "alice".into(),
            tokens: Some(Tokens {
                login: None,
                access_token: "private-access-token".into(),
                refresh_token: String::new(),
                expires_at: Utc::now().timestamp() + 1200,
                scope: PERMISSION.into(),
            }),
            ..Default::default()
        };
        p.save(root, "personal").unwrap();
        let file = Profile::path(root, "personal").unwrap();
        assert!(
            !String::from_utf8_lossy(&fs::read(&file).unwrap()).contains("private-access-token")
        );
        assert!(
            !status(root, "personal")
                .to_string()
                .contains("private-access-token")
        );
        assert!(access(root, "work", false).await.unwrap().is_none());
        assert_eq!(
            access(root, "personal", false).await.unwrap().unwrap(),
            "private-access-token"
        );
        pause(root, "personal", "private-access-token")
            .await
            .unwrap();
        assert!(access(root, "personal", false).await.is_err());
        select(root, "personal", false).await.unwrap();
        assert!(access(root, "personal", false).await.unwrap().is_none());
        select(root, "personal", true).await.unwrap();
        sign_out(root, "personal").await.unwrap();
        assert!(access(root, "personal", false).await.is_err());
        assert!(select(root, "personal", true).await.is_err());
        assert_eq!(Profile::read(root, "personal").unwrap().client_id, "issued");
        p.tokens.as_mut().unwrap().expires_at = 0;
        p.save(root, "personal").unwrap();
        assert!(access(root, "personal", false).await.is_err());
        assert_eq!(status(root, "personal")["connected"], false);
        p.tokens.as_mut().unwrap().scope = "openid".into();
        p.save(root, "personal").unwrap();
        assert!(access(root, "personal", false).await.is_err());
        fs::write(file, b"corrupt").unwrap();
        assert!(access(root, "personal", false).await.is_err());
    }
}
