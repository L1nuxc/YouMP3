use crate::db::MusicDb;
use crate::models::Track;
use crate::utils::now_ms;
use anyhow::{anyhow, Result};
use base64::Engine;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use rand::RngCore;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const STATE_TTL_MS: i64 = 5 * 60 * 1000;

static SAFE_DOC_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[^a-zA-Z0-9_-]").unwrap());
static JS_PAIR_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"["']?([a-zA-Z0-9_]+)["']?\s*:\s*(?:"([^"]*)"|'([^']*)'|([^,}\s]+))"#).unwrap()
});

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirebaseConfig {
    pub api_key: String,
    pub auth_domain: String,
    pub project_id: String,
    #[serde(default)]
    pub storage_bucket: String,
    #[serde(default)]
    pub messaging_sender_id: String,
    #[serde(default)]
    pub app_id: String,
}

impl Default for FirebaseConfig {
    fn default() -> Self {
        Self {
            api_key: "AIzaSyBU7VUpsaSvjcpfEq1aPrnc9Og7G31EJAs".into(),
            auth_domain: "yoump3-sync-eec2c.firebaseapp.com".into(),
            project_id: "yoump3-sync-eec2c".into(),
            storage_bucket: "yoump3-sync-eec2c.firebasestorage.app".into(),
            messaging_sender_id: "997800534925".into(),
            app_id: "1:997800534925:web:7a6096ff434241f90153c4".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirebaseSession {
    #[serde(default)]
    pub project_id: String,
    pub uid: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub photo_url: String,
    pub id_token: String,
    pub refresh_token: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicUser {
    pub uid: String,
    pub email: String,
    pub display_name: String,
    #[serde(rename = "photoURL")]
    pub photo_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthPublicState {
    pub configured: bool,
    pub project_id: String,
    pub signed_in: bool,
    pub user: Option<PublicUser>,
    pub status: String,
    pub last_synced_at: Option<i64>,
    pub error: String,
}

pub fn safe_doc_id(raw: &str) -> String {
    let replaced = SAFE_DOC_RE.replace_all(raw, "_");
    replaced.chars().take(160).collect()
}

pub fn parse_firebase_config(input: &Value) -> Result<FirebaseConfig> {
    let obj_val = if let Some(s) = input.as_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err(anyhow!("Вставьте firebaseConfig"));
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            v
        } else {
            let start = trimmed.find('{');
            let end = trimmed.rfind('}');
            let (Some(st), Some(en)) = (start, end) else {
                return Err(anyhow!("Не удалось распознать объект firebaseConfig"));
            };
            if en <= st {
                return Err(anyhow!("Не удалось распознать объект firebaseConfig"));
            }
            let body = &trimmed[st..=en];
            let mut map = Map::new();
            for caps in JS_PAIR_RE.captures_iter(body) {
                let key = caps[1].to_string();
                let val = caps
                    .get(2)
                    .or_else(|| caps.get(3))
                    .or_else(|| caps.get(4))
                    .map(|m| m.as_str().trim())
                    .unwrap_or("");
                let jv = if val == "true" {
                    Value::Bool(true)
                } else if val == "false" {
                    Value::Bool(false)
                } else if let Ok(n) = val.parse::<i64>() {
                    Value::Number(n.into())
                } else {
                    Value::String(val.to_string())
                };
                map.insert(key, jv);
            }
            Value::Object(map)
        }
    } else {
        input.clone()
    };

    let Some(obj) = obj_val.as_object() else {
        return Err(anyhow!("Ожидается объект firebaseConfig"));
    };
    let get_req = |k: &str| -> Result<String> {
        let s = obj
            .get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if s.is_empty() {
            return Err(anyhow!("В конфиге отсутствует обязательное поле: {k}"));
        }
        Ok(s)
    };
    let get_opt = |k: &str| -> String {
        obj.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };

    Ok(FirebaseConfig {
        api_key: get_req("apiKey")?,
        auth_domain: get_req("authDomain")?,
        project_id: get_req("projectId")?,
        storage_bucket: get_opt("storageBucket"),
        messaging_sender_id: get_opt("messagingSenderId"),
        app_id: get_opt("appId"),
    })
}

// --- Firestore REST Value Encoding / Decoding ---
pub fn to_firestore_value(val: &Value) -> Value {
    match val {
        Value::Null => json!({ "nullValue": null }),
        Value::Bool(b) => json!({ "booleanValue": b }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                json!({ "integerValue": i.to_string() })
            } else if let Some(u) = n.as_u64() {
                json!({ "integerValue": u.to_string() })
            } else {
                let f = n.as_f64().unwrap_or(0.0);
                json!({ "doubleValue": if f.is_finite() { f } else { 0.0 } })
            }
        }
        Value::String(s) => json!({ "stringValue": s }),
        Value::Array(arr) => {
            let values: Vec<Value> = arr.iter().map(to_firestore_value).collect();
            json!({ "arrayValue": { "values": values } })
        }
        Value::Object(map) => {
            let mut fields = Map::new();
            for (k, v) in map {
                fields.insert(k.clone(), to_firestore_value(v));
            }
            json!({ "mapValue": { "fields": fields } })
        }
    }
}

pub fn from_firestore_value(fv: &Value) -> Value {
    let Some(obj) = fv.as_object() else {
        return Value::Null;
    };
    if obj.contains_key("nullValue") {
        return Value::Null;
    }
    if let Some(b) = obj.get("booleanValue").and_then(|v| v.as_bool()) {
        return Value::Bool(b);
    }
    if let Some(s) = obj.get("integerValue") {
        if let Some(n) = s.as_str().and_then(|t| t.parse::<i64>().ok()).or_else(|| s.as_i64()) {
            return Value::Number(n.into());
        }
    }
    if let Some(d) = obj.get("doubleValue").and_then(|v| v.as_f64()) {
        if let Some(num) = serde_json::Number::from_f64(d) {
            return Value::Number(num);
        }
    }
    if let Some(s) = obj.get("stringValue").and_then(|v| v.as_str()) {
        return Value::String(s.to_string());
    }
    if let Some(arr_obj) = obj.get("arrayValue").and_then(|v| v.as_object()) {
        let vals = arr_obj
            .get("values")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().map(from_firestore_value).collect())
            .unwrap_or_default();
        return Value::Array(vals);
    }
    if let Some(map_obj) = obj.get("mapValue").and_then(|v| v.as_object()) {
        let mut out = Map::new();
        if let Some(fields) = map_obj.get("fields").and_then(|v| v.as_object()) {
            for (k, v) in fields {
                out.insert(k.clone(), from_firestore_value(v));
            }
        }
        return Value::Object(out);
    }
    Value::Null
}

pub fn to_firestore_doc(data: &Value) -> Value {
    let mut fields = Map::new();
    if let Some(obj) = data.as_object() {
        for (k, v) in obj {
            fields.insert(k.clone(), to_firestore_value(v));
        }
    }
    json!({ "fields": fields })
}

pub fn from_firestore_doc(doc: &Value) -> Option<Map<String, Value>> {
    let fields = doc.get("fields")?.as_object()?;
    let mut out = Map::new();
    for (k, v) in fields {
        out.insert(k.clone(), from_firestore_value(v));
    }
    if let Some(name) = doc.get("name").and_then(|v| v.as_str()) {
        if let Some(last) = name.rsplit('/').next() {
            out.insert("_docId".into(), Value::String(last.to_string()));
        }
    }
    Some(out)
}

fn sync_safe_url(url: &str) -> String {
    let s = url.trim();
    if s.starts_with("https://") || s.starts_with("http://") {
        s.chars().take(2048).collect()
    } else {
        String::new()
    }
}

// Older Firestore rules only allow four source names. Restore catalog
// provenance from the provider-qualified ID when reading these documents.
fn cloud_source(id: &str, doc: &Map<String, Value>) -> String {
    if id.starts_with("ym:") { return "yandex".into(); }
    if id.starts_with("it:") { return "itunes".into(); }
    doc.get("source").and_then(Value::as_str).unwrap_or("deezer").into()
}

fn compact_track(t: &Track) -> Value {
    let src = match t.source.as_str() {
        "deezer" | "youtube" | "soundcloud" | "local" => t.source.as_str(),
        _ => "deezer",
    };
    json!({
        "id": t.id,
        "title": t.title.chars().take(300).collect::<String>(),
        "artist": t.artist.chars().take(300).collect::<String>(),
        "artistId": t.artist_id.max(0),
        "album": t.album.chars().take(300).collect::<String>(),
        "albumId": t.album_id.max(0),
        "durationSec": t.duration_sec.max(0.0),
        "coverUrl": sync_safe_url(&t.cover_url),
        "source": src,
        "sourceUrl": sync_safe_url(&t.source_url),
    })
}

fn read_json_safe<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_json_safe<T: Serialize>(path: &Path, val: &T) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(val) {
        let _ = std::fs::write(path, text);
    }
}

struct SyncInner {
    config: FirebaseConfig,
    session: Option<FirebaseSession>,
    pending_states: HashMap<String, i64>,
    status: String,
    last_synced_at: Option<i64>,
    last_error: String,
    push_generation: u64,
    stopped: bool,
}

pub struct FirebaseSync {
    config_path: PathBuf,
    session_path: PathBuf,
    db: Arc<MusicDb>,
    client: Client,
    inner: Mutex<SyncInner>,
    sync_lock: tokio::sync::Mutex<()>,
    cancelled: tokio::sync::watch::Sender<bool>,
}

impl FirebaseSync {
    pub fn credentials(downloads_dir: &Path) -> (FirebaseConfig, Option<FirebaseSession>) {
        let config_path = downloads_dir.join("firebase-config.json");
        let session_path = downloads_dir.join("firebase-session.json");
        let config = std::env::var("YOUMP3_FIREBASE_CONFIG")
            .ok()
            .and_then(|raw| parse_firebase_config(&Value::String(raw)).ok())
            .or_else(|| read_json_safe::<FirebaseConfig>(&config_path))
            .unwrap_or_default();
        let session = read_json_safe::<FirebaseSession>(&session_path).filter(|s| {
            !s.uid.is_empty() && !s.refresh_token.is_empty()
                && (s.project_id.is_empty() || s.project_id == config.project_id)
        });
        (config, session)
    }

    pub fn new(downloads_dir: &Path, db: Arc<MusicDb>, client: Client,
        config: FirebaseConfig, session: Option<FirebaseSession>) -> Arc<Self> {
        let config_path = downloads_dir.join("firebase-config.json");
        let session_path = downloads_dir.join("firebase-session.json");
        let last_synced_at = db
            .get_sync_meta("lastSyncedAt")
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|&v| v > 0);

        let arc = Arc::new(Self {
            config_path,
            session_path,
            db,
            client,
            inner: Mutex::new(SyncInner {
                config,
                session,
                pending_states: HashMap::new(),
                status: "idle".to_string(),
                last_synced_at,
                last_error: String::new(),
                push_generation: 0,
                stopped: false,
            }),
            sync_lock: tokio::sync::Mutex::new(()),
            cancelled: tokio::sync::watch::channel(false).0,
        });

        arc
    }

    pub fn activate(self: &Arc<Self>, immediate: bool) {
        if !self.get_state().signed_in { return; }
        self.start_periodic_pull();
        if immediate {
            let me = self.clone();
            tokio::spawn(async move { me.sync_now().await; });
        }
    }

    pub fn get_state(&self) -> AuthPublicState {
        let g = self.inner.lock();
        AuthPublicState {
            configured: !g.config.api_key.is_empty() && !g.config.project_id.is_empty(),
            project_id: g.config.project_id.clone(),
            signed_in: g
                .session
                .as_ref()
                .map(|s| !s.uid.is_empty() && !s.refresh_token.is_empty())
                .unwrap_or(false),
            user: g.session.as_ref().map(|s| PublicUser {
                uid: s.uid.clone(),
                email: s.email.clone(),
                display_name: s.display_name.clone(),
                photo_url: s.photo_url.clone(),
            }),
            status: g.status.clone(),
            last_synced_at: g.last_synced_at,
            error: g.last_error.clone(),
        }
    }

    pub fn get_web_config(&self) -> Option<FirebaseConfig> {
        let g = self.inner.lock();
        if g.config.api_key.is_empty() || g.config.project_id.is_empty() {
            None
        } else {
            Some(g.config.clone())
        }
    }

    pub fn save_config(&self, input: &Value) -> Result<AuthPublicState> {
        let parsed = parse_firebase_config(input)?;
        {
            let mut g = self.inner.lock();
            if g.stopped || g.session.is_some() {
                return Err(anyhow!("Сначала выйдите из аккаунта"));
            }
            g.pending_states.clear();
            g.config = parsed.clone();
            g.last_error.clear();
        }
        write_json_safe(&self.config_path, &parsed);
        Ok(self.get_state())
    }

    pub fn create_auth_state(&self) -> String {
        let now = now_ms();
        let mut bytes = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut bytes);
        let nonce = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        let mut g = self.inner.lock();
        g.pending_states.retain(|_, &mut exp| exp > now);
        g.pending_states.insert(nonce.clone(), now + STATE_TTL_MS);
        nonce
    }

    fn consume_auth_state(&self, nonce: &str) -> bool {
        let mut g = self.inner.lock();
        g.pending_states
            .remove(nonce)
            .map(|exp| now_ms() < exp)
            .unwrap_or(false)
    }

    pub async fn verify_google_login(&self, payload: &Value) -> Result<FirebaseSession, (u16, String)> {
        let state = payload.get("state").and_then(|v| v.as_str()).unwrap_or("");
        if !self.consume_auth_state(state) {
            return Err((403, "Недействительный или истёкший токен входа".into()));
        }
        let uid = payload.get("uid").and_then(|v| v.as_str()).unwrap_or("");
        let id_token = payload.get("idToken").and_then(|v| v.as_str()).unwrap_or("");
        let refresh_token = payload
            .get("refreshToken")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if uid.is_empty() || id_token.is_empty() || refresh_token.is_empty() {
            return Err((400, "Неполные данные авторизации Google".into()));
        }
        let config = self.inner.lock().config.clone();
        let url = format!("https://identitytoolkit.googleapis.com/v1/accounts:lookup?key={}",
            urlencoding::encode(&config.api_key));
        let response = self.client.post(url).json(&json!({"idToken": id_token}))
            .timeout(Duration::from_secs(12)).send().await
            .map_err(|_| (503, "Не удалось проверить вход в Google".into()))?;
        if !response.status().is_success() {
            return Err((403, "Firebase не подтвердил вход".into()));
        }
        let account: Value = response.json().await.map_err(|_| (502, "Некорректный ответ Firebase".into()))?;
        if account.pointer("/users/0/localId").and_then(Value::as_str) != Some(uid) {
            return Err((403, "Аккаунт не совпадает с сессией Google".into()));
        }
        let expires_in = payload
            .get("expiresIn")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(3600)
            .max(60);
        let sess = FirebaseSession {
            project_id: config.project_id,
            uid: uid.to_string(),
            email: payload
                .get("email")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            display_name: payload
                .get("displayName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            photo_url: payload
                .get("photoURL")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            id_token: id_token.to_string(),
            refresh_token: refresh_token.to_string(),
            expires_at: now_ms() + expires_in * 1000,
        };
        Ok(sess)
    }

    // The old instance never acquires the incoming user's credentials. Token
    // refresh and session replacement share this lock, including the disk write.
    pub fn retire(&self, next: Option<&FirebaseSession>) -> Result<()> {
        let mut g = self.inner.lock();
        if let Some(session) = next {
            let tmp = self.session_path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec(session)?)?;
            std::fs::rename(tmp, &self.session_path)?;
        } else if let Err(e) = std::fs::remove_file(&self.session_path) {
            if e.kind() != std::io::ErrorKind::NotFound { return Err(e.into()); }
        }
        self.cancelled.send_replace(true);
        g.stopped = true;
        g.pending_states.clear();
        g.session = None;
        g.push_generation += 1;
        Ok(())
    }

    pub fn stop_timers(&self) {
        self.cancelled.send_replace(true);
        self.inner.lock().stopped = true;
    }

    pub fn schedule_push(self: &Arc<Self>) {
        let gen = {
            let mut g = self.inner.lock();
            if g.config.project_id.is_empty() || g.session.is_none() || g.stopped {
                return;
            }
            g.push_generation += 1;
            g.push_generation
        };
        let me = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(2500)).await;
            let should_run = {
                let g = me.inner.lock();
                !g.stopped && g.push_generation == gen && g.session.is_some()
            };
            if should_run {
                let _ = me.sync_now().await;
            }
        });
    }

    fn start_periodic_pull(self: &Arc<Self>) {
        let me = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let active = {
                    let g = me.inner.lock();
                    !g.stopped && !g.config.project_id.is_empty() && g.session.is_some()
                };
                if !active {
                    break;
                }
                let _ = me.sync_now().await;
            }
        });
    }

    async fn ensure_id_token(&self) -> Result<String> {
        let (api_key, sess) = {
            let g = self.inner.lock();
            let Some(s) = g.session.clone() else {
                return Err(anyhow!("Требуется вход через Google"));
            };
            if g.config.api_key.is_empty() || s.refresh_token.is_empty() {
                return Err(anyhow!("Требуется вход через Google"));
            }
            (g.config.api_key.clone(), s)
        };
        if !sess.id_token.is_empty() && now_ms() < sess.expires_at - 60_000 {
            return Ok(sess.id_token);
        }
        let url = format!(
            "https://securetoken.googleapis.com/v1/token?key={}",
            urlencoding::encode(&api_key)
        );
        let res = self
            .client
            .post(url)
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", sess.refresh_token.as_str()),
            ])
            .timeout(Duration::from_secs(12))
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(anyhow!("Не удалось обновить сессию Google"));
        }
        let data: Value = res.json().await?;
        let new_id = data
            .get("id_token")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let new_refresh = data
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .unwrap_or(&sess.refresh_token)
            .to_string();
        let exp_sec = data
            .get("expires_in")
            .and_then(|v| v.as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| v.as_i64()))
            .unwrap_or(3600);
        if new_id.is_empty() || data.get("user_id").and_then(Value::as_str) != Some(sess.uid.as_str()) {
            return Err(anyhow!("Не удалось подтвердить владельца сессии"));
        }
        {
            let mut g = self.inner.lock();
            if g.stopped { return Err(anyhow!("Сессия закрыта")); }
            if let Some(s) = g.session.as_mut() {
                s.id_token = new_id.clone();
                s.refresh_token = new_refresh;
                s.expires_at = now_ms() + exp_sec * 1000;
            }
            if let Some(s) = g.session.as_ref() {
                write_json_safe(&self.session_path, s);
            }
        }
        Ok(new_id)
    }

    fn doc_base_url(&self, collection: &str, doc_id: Option<&str>) -> Result<String> {
        let g = self.inner.lock();
        let uid = g
            .session
            .as_ref()
            .map(|s| s.uid.as_str())
            .ok_or_else(|| anyhow!("Not signed in"))?;
        let base = format!(
            "https://firestore.googleapis.com/v1/projects/{}/databases/(default)/documents/users/{}/{}",
            urlencoding::encode(&g.config.project_id),
            urlencoding::encode(uid),
            collection
        );
        Ok(match doc_id {
            Some(id) if !id.is_empty() => format!("{base}/{}", urlencoding::encode(id)),
            _ => base,
        })
    }

    async fn firestore_request(
        &self,
        method: reqwest::Method,
        url: &str,
        body: Option<Value>,
        retried: bool,
    ) -> Result<Option<Value>> {
        let token = self.ensure_id_token().await?;
        let mut req = self
            .client
            .request(method.clone(), url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .timeout(Duration::from_secs(15));
        if let Some(b) = &body {
            req = req.json(b);
        }
        let res = req.send().await?;
        if res.status().as_u16() == 401 && !retried {
            if let Some(s) = self.inner.lock().session.as_mut() {
                s.expires_at = 0;
            }
            return Box::pin(self.firestore_request(method, url, body, true)).await;
        }
        if res.status().as_u16() == 404 {
            return Ok(None);
        }
        if !res.status().is_success() {
            let st = res.status().as_u16();
            let text = res.text().await.unwrap_or_default();
            let clip: String = text.chars().take(160).collect();
            return Err(anyhow!("Firestore HTTP {st}: {clip}"));
        }
        Ok(Some(res.json::<Value>().await?))
    }

    async fn list_collection(&self, collection: &str) -> Result<Vec<Map<String, Value>>> {
        let mut docs = Vec::new();
        let mut page_token = String::new();
        loop {
            let base = self.doc_base_url(collection, None)?;
            let url = if page_token.is_empty() {
                format!("{base}?pageSize=200")
            } else {
                format!(
                    "{base}?pageSize=200&pageToken={}",
                    urlencoding::encode(&page_token)
                )
            };
            let Some(res) = self
                .firestore_request(reqwest::Method::GET, &url, None, false)
                .await?
            else {
                break;
            };
            if let Some(arr) = res.get("documents").and_then(|v| v.as_array()) {
                for raw in arr {
                    if let Some(parsed) = from_firestore_doc(raw) {
                        docs.push(parsed);
                    }
                }
            }
            page_token = res
                .get("nextPageToken")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if page_token.is_empty() {
                break;
            }
        }
        Ok(docs)
    }

    async fn put_doc(&self, collection: &str, doc_id: &str, payload: Value) -> Result<()> {
        let url = self.doc_base_url(collection, Some(doc_id))?;
        let _ = self
            .firestore_request(
                reqwest::Method::PATCH,
                &url,
                Some(to_firestore_doc(&payload)),
                false,
            )
            .await?;
        Ok(())
    }

    pub async fn sync_now(&self) -> AuthPublicState {
        let can_sync = {
            let g = self.inner.lock();
            !g.stopped && !g.config.project_id.is_empty() && g.session.is_some()
        };
        if !can_sync {
            return self.get_state();
        }
        let _guard = self.sync_lock.lock().await;
        let mut cancelled = self.cancelled.subscribe();
        if *cancelled.borrow() { return self.get_state(); }
        {
            let mut g = self.inner.lock();
            g.status = "syncing".to_string();
            g.last_error.clear();
        }
        let result = tokio::select! {
            biased;
            _ = cancelled.changed() => return self.get_state(),
            result = self.run_sync_inner() => result,
        };
        match result {
            Ok(now) => {
                self.db.set_sync_meta("lastSyncedAt", &now.to_string());
                let mut g = self.inner.lock();
                g.last_synced_at = Some(now);
                g.status = "synced".to_string();
                g.last_error.clear();
            }
            Err(err) => {
                let msg = err.to_string();
                let offline = msg.to_lowercase().contains("dns")
                    || msg.to_lowercase().contains("connect")
                    || msg.to_lowercase().contains("network")
                    || msg.to_lowercase().contains("timeout");
                let mut g = self.inner.lock();
                g.last_error = msg;
                g.status = if offline { "offline" } else { "error" }.to_string();
            }
        }
        self.get_state()
    }

    async fn run_sync_inner(&self) -> Result<i64> {
        let now = now_ms();
        let sess = self
            .inner
            .lock()
            .session
            .clone()
            .ok_or_else(|| anyhow!("Not signed in"))?;
        let tombstones: HashMap<String, i64> = self
            .db
            .get_tombstones()
            .into_iter()
            .map(|t| (t.entity_key, t.deleted_at))
            .collect();

        // 1. Update profile meta
        self.put_doc(
            "profile",
            "meta",
            json!({
                "schemaVersion": 1,
                "displayName": sess.display_name,
                "email": sess.email,
                "photoURL": sess.photo_url,
                "updatedAt": now,
                "lastDevice": "desktop-win",
            }),
        )
        .await?;

        // 2. Pull remote collections in parallel
        let (remote_favs, remote_pls, remote_albums, remote_artists, remote_dislikes) =
            tokio::try_join!(
                self.list_collection("favorites"),
                self.list_collection("playlists"),
                self.list_collection("savedAlbums"),
                self.list_collection("followedArtists"),
                self.list_collection("dislikes"),
            )?;
        let remote_lyrics_offsets = self
            .list_collection("lyricsOffsets")
            .await
            .unwrap_or_default();

        // --- Merge Favorites ---
        let local_favs: HashMap<String, Track> = self
            .db
            .get_favorites()
            .into_iter()
            .map(|t| (t.id.clone(), t))
            .collect();
        let mut remote_fav_map: HashMap<String, Map<String, Value>> = HashMap::new();
        for d in remote_favs {
            let tid = d
                .get("trackId")
                .or_else(|| d.get("_docId"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !tid.is_empty() {
                remote_fav_map.insert(tid, d);
            }
        }
        for (tid, r) in &remote_fav_map {
            let ts = r
                .get("updatedAt")
                .or_else(|| r.get("addedAt"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let local_del = tombstones.get(&format!("favorites:{tid}")).copied().unwrap_or(0);
            let r_del = r.get("deletedAt").and_then(|v| v.as_i64());
            if let Some(del_at) = r_del {
                if del_at >= local_favs.get(tid).map(|t| t.added_at).unwrap_or(0)
                    && local_favs.contains_key(tid)
                {
                    self.db.set_favorite_at(tid, false, del_at);
                }
            } else if r.get("isFavorite").and_then(|v| v.as_bool()).unwrap_or(false)
                && ts > local_del
                && !local_favs.contains_key(tid)
            {
                let _ = self.db.upsert_track(&Track {
                    id: tid.clone(),
                    source: cloud_source(tid, r),
                    title: r.get("title").and_then(|v| v.as_str()).unwrap_or("").into(),
                    artist: r.get("artist").and_then(|v| v.as_str()).unwrap_or("").into(),
                    artist_id: r.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0),
                    album: r.get("album").and_then(|v| v.as_str()).unwrap_or("").into(),
                    album_id: r.get("albumId").and_then(|v| v.as_i64()).unwrap_or(0),
                    duration_sec: r.get("durationSec").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    cover_url: r.get("coverUrl").and_then(|v| v.as_str()).unwrap_or("").into(),
                    source_url: r.get("sourceUrl").and_then(|v| v.as_str()).unwrap_or("").into(),
                    added_at: r.get("addedAt").and_then(|v| v.as_i64()).unwrap_or(now),
                    ..Default::default()
                });
                self.db.set_favorite_at(tid, true, ts);
                self.db.clear_tombstone("favorites", tid);
            }
        }
        for (tid, t) in &local_favs {
            let r = remote_fav_map.get(tid);
            let local_at = if t.added_at > 0 { t.added_at } else { now };
            let should_push = match r {
                None => true,
                Some(doc) => doc
                    .get("deletedAt")
                    .and_then(|v| v.as_i64())
                    .map(|d| local_at > d)
                    .unwrap_or(false),
            };
            if should_push {
                let c = compact_track(t);
                self
                    .put_doc(
                        "favorites",
                        &safe_doc_id(tid),
                        json!({
                            "trackId": c["id"],
                            "title": c["title"],
                            "artist": c["artist"],
                            "artistId": c["artistId"],
                            "album": c["album"],
                            "albumId": c["albumId"],
                            "durationSec": c["durationSec"],
                            "coverUrl": c["coverUrl"],
                            "source": c["source"],
                            "sourceUrl": c["sourceUrl"],
                            "isFavorite": true,
                            "addedAt": local_at,
                            "updatedAt": local_at,
                            "deletedAt": null,
                        }),
                    )
                    .await?;
            }
        }
        for tb in self.db.get_tombstones() {
            if tb.collection == "favorites" && !local_favs.contains_key(&tb.doc_id) {
                if let Some(r) = remote_fav_map.get(&tb.doc_id) {
                    if r.get("deletedAt").and_then(|v| v.as_i64()).is_none()
                        && tb.deleted_at > r.get("updatedAt").and_then(|v| v.as_i64()).unwrap_or(0)
                    {
                        let mut patched = r.clone();
                        patched.remove("_docId");
                        patched.insert("isFavorite".into(), Value::Bool(false));
                        patched.insert("updatedAt".into(), json!(tb.deleted_at));
                        patched.insert("deletedAt".into(), json!(tb.deleted_at));
                        self
                            .put_doc("favorites", &safe_doc_id(&tb.doc_id), Value::Object(patched))
                            .await?;
                    }
                }
            }
        }

        // --- Merge Playlists ---
        let local_pls: HashMap<String, crate::models::Playlist> = self
            .db
            .get_playlists()
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect();
        let mut remote_pl_map: HashMap<String, Map<String, Value>> = HashMap::new();
        for d in remote_pls {
            let pid = d
                .get("id")
                .or_else(|| d.get("_docId"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !pid.is_empty() {
                remote_pl_map.insert(pid, d);
            }
        }
        for (pid, r) in &remote_pl_map {
            let local = local_pls.get(pid).cloned();
            let local_del = tombstones.get(&format!("playlists:{pid}")).copied().unwrap_or(0);
            let r_updated = r.get("updatedAt").and_then(|v| v.as_i64()).unwrap_or(0);
            if let Some(r_del) = r.get("deletedAt").and_then(|v| v.as_i64()) {
                if let Some(l) = &local {
                    if r_del >= l.updated_at {
                        self.db.delete_playlist(pid);
                    }
                }
                continue;
            }
            if local_del > r_updated {
                continue;
            }
            if local.as_ref().map(|l| r_updated > l.updated_at).unwrap_or(true) {
                let tracks: Vec<Track> = r
                    .get("tracks")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|t| {
                                let id = t.get("id")?.as_str()?.to_string();
                                if id.is_empty() {
                                    return None;
                                }
                                Some(Track {
                                    id: id.clone(),
                                    title: t.get("title").and_then(|v| v.as_str()).unwrap_or("").into(),
                                    artist: t.get("artist").and_then(|v| v.as_str()).unwrap_or("").into(),
                                    artist_id: t.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0),
                                    album: t.get("album").and_then(|v| v.as_str()).unwrap_or("").into(),
                                    album_id: t.get("albumId").and_then(|v| v.as_i64()).unwrap_or(0),
                                    duration_sec: t.get("durationSec").and_then(|v| v.as_f64()).unwrap_or(0.0),
                                    cover_url: t.get("coverUrl").and_then(|v| v.as_str()).unwrap_or("").into(),
                                    source: cloud_source(&id, t.as_object()?),
                                    source_url: t.get("sourceUrl").and_then(|v| v.as_str()).unwrap_or("").into(),
                                    ..Default::default()
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let mut tracks = tracks;
                // Older clients may only send IDs. Do not erase a local list
                // when the metadata required to reconstruct it is missing.
                if let Some(ids) = r.get("trackIds").and_then(Value::as_array) {
                    let mut by_id: HashMap<_,_> = tracks.into_iter().map(|t| (t.id.clone(), t)).collect();
                    tracks = ids.iter().map(|id| {
                        let id = id.as_str().ok_or_else(|| anyhow!("Некорректный ID трека"))?;
                        by_id.remove(id).or_else(|| self.db.get_track(id))
                            .ok_or_else(|| anyhow!("Не хватает данных трека в облачном плейлисте"))
                    }).collect::<Result<Vec<_>>>()?;
                } else if r.get("tracks").and_then(Value::as_array).is_none_or(|a| a.len() != tracks.len()) {
                    continue;
                }
                self.db.apply_synced_playlist(&crate::models::Playlist {
                    id: pid.clone(),
                    title: r.get("title").and_then(Value::as_str).unwrap_or("Плейлист").into(),
                    description: r.get("description").and_then(Value::as_str).unwrap_or("").into(),
                    cover_url: r.get("coverUrl").and_then(Value::as_str).unwrap_or("").into(),
                    created_at: r.get("createdAt").and_then(Value::as_i64).unwrap_or(r_updated),
                    updated_at: r_updated, tracks,
                })?;
            }
        }
        for (pid, p) in &local_pls {
            let r_updated = remote_pl_map
                .get(pid)
                .and_then(|r| r.get("updatedAt"))
                .and_then(|v| v.as_i64())
                .unwrap_or(-1);
            if !remote_pl_map.contains_key(pid) || p.updated_at > r_updated {
                let compact_tracks: Vec<Value> = p.tracks.iter().map(compact_track).collect();
                let track_ids: Vec<String> = p.tracks.iter().map(|t| t.id.clone()).collect();
                self
                    .put_doc(
                        "playlists",
                        &safe_doc_id(pid),
                        json!({
                            "id": pid,
                            "title": p.title.chars().take(200).collect::<String>(),
                            "description": p.description.chars().take(1000).collect::<String>(),
                            "coverUrl": sync_safe_url(&p.cover_url),
                            "trackIds": track_ids,
                            "tracks": compact_tracks,
                            "createdAt": if p.created_at > 0 { p.created_at } else { now },
                            "updatedAt": if p.updated_at > 0 { p.updated_at } else { now },
                            "deletedAt": null,
                        }),
                    )
                    .await?;
            }
        }
        for tb in self.db.get_tombstones() {
            if tb.collection == "playlists" && !local_pls.contains_key(&tb.doc_id) {
                if let Some(r) = remote_pl_map.get(&tb.doc_id) {
                    if r.get("deletedAt").and_then(|v| v.as_i64()).is_none()
                        && tb.deleted_at > r.get("updatedAt").and_then(|v| v.as_i64()).unwrap_or(0)
                    {
                        self
                            .put_doc(
                                "playlists",
                                &safe_doc_id(&tb.doc_id),
                                json!({
                                    "id": tb.doc_id,
                                    "title": r.get("title").and_then(|v| v.as_str()).unwrap_or("Deleted").chars().take(200).collect::<String>(),
                                    "description": r.get("description").and_then(|v| v.as_str()).unwrap_or("").chars().take(1000).collect::<String>(),
                                    "coverUrl": r.get("coverUrl").and_then(|v| v.as_str()).unwrap_or("").chars().take(2048).collect::<String>(),
                                    "trackIds": [],
                                    "tracks": [],
                                    "createdAt": r.get("createdAt").and_then(|v| v.as_i64()).unwrap_or(tb.deleted_at),
                                    "updatedAt": tb.deleted_at,
                                    "deletedAt": tb.deleted_at,
                                }),
                            )
                            .await?;
                    }
                }
            }
        }

        // --- Merge Followed Artists ---
        let local_artists: HashMap<i64, crate::models::FollowedArtist> = self
            .db
            .get_followed_artists()
            .into_iter()
            .map(|a| (a.artist_id, a))
            .collect();
        let mut remote_artist_map: HashMap<i64, Map<String, Value>> = HashMap::new();
        for d in remote_artists {
            let aid = d
                .get("artistId")
                .and_then(|v| v.as_i64())
                .or_else(|| d.get("_docId").and_then(|v| v.as_str()).and_then(|s| s.parse().ok()))
                .unwrap_or(0);
            if aid > 0 {
                remote_artist_map.insert(aid, d);
            }
        }
        for (&aid, r) in &remote_artist_map {
            if r.get("deletedAt").and_then(|v| v.as_i64()).is_some() {
                if local_artists.contains_key(&aid) {
                    self.db.unfollow_artist(aid);
                }
            } else if !local_artists.contains_key(&aid) {
                let _ = self.db.follow_artist(
                    aid,
                    r.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("pictureUrl").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("followedAt").and_then(|v| v.as_i64()),
                );
            }
        }
        for (&aid, a) in &local_artists {
            if !remote_artist_map.contains_key(&aid) {
                let ts = if a.followed_at > 0 { a.followed_at } else { now };
                let _ = self
                    .put_doc(
                        "followedArtists",
                        &aid.to_string(),
                        json!({
                            "artistId": aid,
                            "name": a.name.chars().take(200).collect::<String>(),
                            "pictureUrl": sync_safe_url(&a.picture_url),
                            "followedAt": ts,
                            "updatedAt": ts,
                            "deletedAt": null,
                        }),
                    )
                    .await;
            }
        }

        // --- Merge Saved Albums ---
        let local_albums: HashMap<i64, crate::models::SavedAlbum> = self
            .db
            .get_saved_albums()
            .into_iter()
            .map(|a| (a.album_id, a))
            .collect();
        let mut remote_album_map: HashMap<i64, Map<String, Value>> = HashMap::new();
        for d in remote_albums {
            let aid = d
                .get("albumId")
                .and_then(|v| v.as_i64())
                .or_else(|| d.get("_docId").and_then(|v| v.as_str()).and_then(|s| s.parse().ok()))
                .unwrap_or(0);
            if aid > 0 {
                remote_album_map.insert(aid, d);
            }
        }
        for (&aid, r) in &remote_album_map {
            if r.get("deletedAt").and_then(|v| v.as_i64()).is_some() {
                if local_albums.contains_key(&aid) {
                    self.db.unsave_album(aid);
                }
            } else if !local_albums.contains_key(&aid) {
                let _ = self.db.save_album(
                    aid,
                    r.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("artist").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0),
                    r.get("coverUrl").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("releaseDate").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("savedAt").and_then(|v| v.as_i64()),
                );
            }
        }
        for (&aid, a) in &local_albums {
            if !remote_album_map.contains_key(&aid) {
                let alb_tracks: Vec<Value> = self
                    .db
                    .get_album_tracks(aid)
                    .into_iter()
                    .enumerate()
                    .map(|(idx, t)| {
                        let mut c = compact_track(&t);
                        if let Some(m) = c.as_object_mut() {
                            m.insert("discNumber".into(), json!(t.disc_number.unwrap_or(1)));
                            m.insert(
                                "trackPosition".into(),
                                json!(t.track_position.unwrap_or((idx + 1) as i64)),
                            );
                        }
                        c
                    })
                    .collect();
                let ts = if a.saved_at > 0 { a.saved_at } else { now };
                let _ = self
                    .put_doc(
                        "savedAlbums",
                        &aid.to_string(),
                        json!({
                            "albumId": aid,
                            "title": a.title.chars().take(300).collect::<String>(),
                            "artist": a.artist.chars().take(300).collect::<String>(),
                            "artistId": a.artist_id,
                            "coverUrl": sync_safe_url(&a.cover_url),
                            "releaseDate": a.release_date.chars().take(40).collect::<String>(),
                            "tracks": alb_tracks,
                            "savedAt": ts,
                            "updatedAt": ts,
                            "deletedAt": null,
                        }),
                    )
                    .await;
            }
        }

        // --- Merge Dislikes ---
        let local_dislikes: HashMap<String, crate::models::DislikedItem> = self
            .db
            .get_dislikes()
            .into_iter()
            .map(|d| (d.item_key.clone(), d))
            .collect();
        let mut remote_dislike_map: HashMap<String, Map<String, Value>> = HashMap::new();
        for d in remote_dislikes {
            let key = d
                .get("itemKey")
                .or_else(|| d.get("_docId"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !key.is_empty() {
                remote_dislike_map.insert(key, d);
            }
        }
        for (key, r) in &remote_dislike_map {
            if r.get("deletedAt").and_then(|v| v.as_i64()).is_some() {
                if local_dislikes.contains_key(key) {
                    self.db.remove_dislike(key);
                }
            } else if !local_dislikes.contains_key(key) {
                let kind = r.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                let aid = r.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0);
                if kind == "artist" && aid > 0 {
                    let _ = self
                        .db
                        .dislike_artist(aid, r.get("artist").and_then(|v| v.as_str()).unwrap_or(""));
                } else if let Some(tid) = r.get("trackId").and_then(|v| v.as_str()) {
                    if !tid.is_empty() {
                        let _ = self.db.dislike_track(
                            tid,
                            r.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                            r.get("artist").and_then(|v| v.as_str()).unwrap_or(""),
                            aid,
                        );
                    }
                }
            }
        }
        for (key, d) in &local_dislikes {
            if !remote_dislike_map.contains_key(key) {
                let ts = if d.created_at > 0 { d.created_at } else { now };
                let _ = self
                    .put_doc(
                        "dislikes",
                        &safe_doc_id(key),
                        json!({
                            "itemKey": key,
                            "kind": d.kind,
                            "trackId": d.track_id,
                            "artistId": d.artist_id,
                            "title": d.title.chars().take(300).collect::<String>(),
                            "artist": d.artist.chars().take(300).collect::<String>(),
                            "createdAt": ts,
                            "updatedAt": ts,
                            "deletedAt": null,
                        }),
                    )
                    .await;
            }
        }

        // --- Merge Lyrics Sync Offsets (LWW per track) ---
        let mut local_offsets: HashMap<String, (i64, i64)> = self
            .db
            .get_all_lyrics_offsets()
            .into_iter()
            .map(|(tid, ms, ts)| (tid, (ms, ts)))
            .collect();
        let mut remote_offset_map: HashMap<String, Map<String, Value>> = HashMap::new();
        for d in remote_lyrics_offsets {
            let tid = d
                .get("trackId")
                .or_else(|| d.get("_docId"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !tid.is_empty() {
                remote_offset_map.insert(tid, d);
            }
        }
        for (tid, r) in &remote_offset_map {
            let r_updated = r.get("updatedAt").and_then(|v| v.as_i64()).unwrap_or(0);
            let r_offset = r
                .get("offsetMs")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .clamp(-60000, 60000);
            let local_ts = local_offsets.get(tid).map(|&(_, ts)| ts).unwrap_or(-1);
            if r_updated > local_ts {
                let (saved_ms, saved_ts) = self.db.set_lyrics_offset(
                    tid,
                    r_offset,
                    if r_updated > 0 { Some(r_updated) } else { Some(now) },
                );
                local_offsets.insert(tid.clone(), (saved_ms, saved_ts));
            }
        }
        for (tid, &(offset_ms, updated_at)) in &local_offsets {
            let l_updated = if updated_at > 0 { updated_at } else { now };
            let r_updated = remote_offset_map
                .get(tid)
                .and_then(|r| r.get("updatedAt"))
                .and_then(|v| v.as_i64())
                .unwrap_or(-1);
            if !remote_offset_map.contains_key(tid) || l_updated > r_updated {
                let _ = self
                    .put_doc(
                        "lyricsOffsets",
                        &safe_doc_id(tid),
                        json!({
                            "trackId": tid.chars().take(160).collect::<String>(),
                            "offsetMs": offset_ms.clamp(-60000, 60000),
                            "updatedAt": l_updated,
                        }),
                    )
                    .await;
            }
        }

        // --- Push recent listening history (last 30) ---
        for h in self.db.get_history(30).into_iter().take(30) {
            if h.track.id.is_empty() || h.played_at <= 0 {
                continue;
            }
            let entry_id = safe_doc_id(&format!("{}_{}", h.played_at, h.track.id));
            let outcome = match h.outcome.as_str() {
                "started" | "early_skip" | "mid_skip" | "played" | "completed" => h.outcome.as_str(),
                _ => "started",
            };
            let _ = self
                .put_doc(
                    "history",
                    &entry_id,
                    json!({
                        "trackId": h.track.id.chars().take(160).collect::<String>(),
                        "title": h.track.title.chars().take(300).collect::<String>(),
                        "artist": h.track.artist.chars().take(300).collect::<String>(),
                        "artistId": h.track.artist_id.max(0),
                        "album": h.track.album.chars().take(300).collect::<String>(),
                        "albumId": h.track.album_id.max(0),
                        "coverUrl": sync_safe_url(&h.track.cover_url),
                        "durationSec": h.track.duration_sec.max(0.0),
                        "playedAt": h.played_at,
                        "outcome": outcome,
                    }),
                )
                .await;
        }

        Ok(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_firestore_roundtrip() {
        let orig = json!({
            "title": "Hello",
            "count": 42,
            "flag": true,
            "list": ["a", "b"],
            "empty": null
        });
        let doc = to_firestore_doc(&orig);
        let parsed = from_firestore_doc(&doc).unwrap();
        assert_eq!(parsed["title"], "Hello");
        assert_eq!(parsed["count"], 42);
        assert_eq!(parsed["flag"], true);
    }

    #[test]
    fn test_parse_js_snippet() {
        let snippet = r#"const firebaseConfig = { apiKey: "abc", authDomain: "a.firebaseapp.com", projectId: "p1" };"#;
        let cfg = parse_firebase_config(&Value::String(snippet.into())).unwrap();
        assert_eq!(cfg.api_key, "abc");
        assert_eq!(cfg.project_id, "p1");
    }
}
