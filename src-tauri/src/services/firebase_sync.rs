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
    pub pending: i64,
    pub retry_at: i64,
    pub metrics: [u64; 4],
    pub triggers: [u64; 4],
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
        if let Some(n) = s
            .as_str()
            .and_then(|t| t.parse::<i64>().ok())
            .or_else(|| s.as_i64())
        {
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

// Restore catalog provenance from provider-qualified IDs when reading legacy
// Firestore documents. Never default an unknown record to "deezer".
fn cloud_source(id: &str, doc: &Map<String, Value>) -> String {
    if id.starts_with("ym:") {
        return "yandex".into();
    }
    if id.starts_with("it:") {
        return "itunes".into();
    }
    if id.starts_with("yt:") {
        return "youtube".into();
    }
    if id.starts_with("sc:") {
        return "soundcloud".into();
    }
    if id.starts_with("dz:") {
        return "deezer".into();
    }
    doc.get("source")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .into()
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
    hidden: bool,
    metrics: [u64; 4],
    triggers: [u64; 4],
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
            !s.uid.is_empty()
                && !s.refresh_token.is_empty()
                && (s.project_id.is_empty() || s.project_id == config.project_id)
        });
        (config, session)
    }

    pub fn new(
        downloads_dir: &Path,
        db: Arc<MusicDb>,
        client: Client,
        config: FirebaseConfig,
        session: Option<FirebaseSession>,
    ) -> Arc<Self> {
        let config_path = downloads_dir.join("firebase-config.json");
        let session_path = downloads_dir.join("firebase-session.json");
        let last_synced_at = db
            .get_sync_meta("lastSyncedAt")
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|&v| v > 0);

        let error = db.get_sync_meta("cloudError").unwrap_or_default();
        let arc = Arc::new(Self {
            config_path,
            session_path,
            db,
            client,
            inner: Mutex::new(SyncInner {
                config,
                session,
                pending_states: HashMap::new(),
                status: if error.is_empty() { "idle" } else { "error" }.into(),
                last_synced_at,
                last_error: error,
                push_generation: 0,
                stopped: false,
                hidden: false,
                metrics: [0; 4],
                triggers: [0; 4],
            }),
            sync_lock: tokio::sync::Mutex::new(()),
            cancelled: tokio::sync::watch::channel(false).0,
        });

        arc
    }

    pub fn activate(self: &Arc<Self>, immediate: bool) {
        if !self.get_state().signed_in {
            return;
        }
        self.start_periodic_pull();
        if immediate {
            let me = self.clone();
            tokio::spawn(async move {
                me.sync_for(0).await;
            });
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
            pending: if g.session.is_some() {
                self.db.cloud_count()
            } else {
                0
            },
            retry_at: self.retry_at(),
            metrics: g.metrics,
            triggers: g.triggers,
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

    pub async fn verify_google_login(
        &self,
        payload: &Value,
    ) -> Result<FirebaseSession, (u16, String)> {
        let state = payload.get("state").and_then(|v| v.as_str()).unwrap_or("");
        if !self.consume_auth_state(state) {
            return Err((403, "Недействительный или истёкший токен входа".into()));
        }
        let uid = payload.get("uid").and_then(|v| v.as_str()).unwrap_or("");
        let id_token = payload
            .get("idToken")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let refresh_token = payload
            .get("refreshToken")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if uid.is_empty() || id_token.is_empty() || refresh_token.is_empty() {
            return Err((400, "Неполные данные авторизации Google".into()));
        }
        let config = self.inner.lock().config.clone();
        let url = format!(
            "https://identitytoolkit.googleapis.com/v1/accounts:lookup?key={}",
            urlencoding::encode(&config.api_key)
        );
        let response = self
            .client
            .post(url)
            .json(&json!({"idToken": id_token}))
            .timeout(Duration::from_secs(12))
            .send()
            .await
            .map_err(|_| (503, "Не удалось проверить вход в Google".into()))?;
        if !response.status().is_success() {
            return Err((403, "Firebase не подтвердил вход".into()));
        }
        let account: Value = response
            .json()
            .await
            .map_err(|_| (502, "Некорректный ответ Firebase".into()))?;
        if account.pointer("/users/0/localId").and_then(Value::as_str) != Some(uid) {
            return Err((403, "Аккаунт не совпадает с сессией Google".into()));
        }
        let expires_in = payload
            .get("expiresIn")
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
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
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(e.into());
            }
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
                let _ = me.sync_for(1).await;
            }
        });
    }

    pub fn set_hidden(&self, hidden: bool) {
        self.inner.lock().hidden = hidden;
    }
    fn start_periodic_pull(self: &Arc<Self>) {
        let me = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let interval = if me.inner.lock().hidden { 1200 } else { 300 };
                let mut cancel = me.cancelled.subscribe();
                if *cancel.borrow() {
                    break;
                }
                tokio::select! {_=cancel.changed()=>break,_=tokio::time::sleep(Duration::from_secs(interval))=>{}}
                let active = {
                    let g = me.inner.lock();
                    !g.stopped && !g.config.project_id.is_empty() && g.session.is_some()
                };
                if !active {
                    break;
                }
                let _ = me.sync_for(2).await;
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
            .and_then(|v| {
                v.as_str()
                    .and_then(|s| s.parse::<i64>().ok())
                    .or_else(|| v.as_i64())
            })
            .unwrap_or(3600);
        if new_id.is_empty()
            || data.get("user_id").and_then(Value::as_str) != Some(sess.uid.as_str())
        {
            return Err(anyhow!("Не удалось подтвердить владельца сессии"));
        }
        {
            let mut g = self.inner.lock();
            if g.stopped {
                return Err(anyhow!("Сессия закрыта"));
            }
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
        #[cfg(test)]
        let base = if g.config.project_id == "fixture"
            && g.config.auth_domain.starts_with("http://127.0.0.1:")
        {
            base.replace("https://firestore.googleapis.com", &g.config.auth_domain)
        } else {
            base
        };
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
        {
            let mut g = self.inner.lock();
            g.metrics[0] += 1;
            g.metrics[3] += body
                .as_ref()
                .map(|x| x.to_string().len() as u64)
                .unwrap_or(0);
        }
        let res = req.send().await?;
        if res.status().as_u16() == 401 && !retried {
            if let Some(s) = self.inner.lock().session.as_mut() {
                s.expires_at = 0;
            }
            return Box::pin(self.firestore_request(method, url, body, true)).await;
        }
        if res.status().as_u16() == 404
            && method == reqwest::Method::GET
            && url.ends_with("/syncV2/head")
        {
            self.inner.lock().metrics[1] += 1;
            return Ok(None);
        }
        if !res.status().is_success() {
            let st = res.status().as_u16();
            let wait = res
                .headers()
                .get("retry-after")
                .and_then(|x| x.to_str().ok())
                .and_then(|x| x.parse::<i64>().ok())
                .unwrap_or(0)
                .clamp(0, 86400);
            if st == 409 {
                return Err(anyhow!("409"));
            }
            let daily = st == 429
                && res
                    .text()
                    .await
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains("per day");
            return Err(anyhow!("{st} {}", if daily { 86400 } else { wait }));
        }
        let bytes = res.bytes().await?;
        let data: Value = serde_json::from_slice(&bytes)?;
        let mut g = self.inner.lock();
        g.metrics[3] += bytes.len() as u64;
        if url.ends_with(":runQuery") {
            g.metrics[1] += data.as_array().map_or(1, |a| a.len().max(1)) as u64;
        } else if method == reqwest::Method::GET {
            g.metrics[1] += data["documents"].as_array().map_or(1, |a| a.len().max(1)) as u64;
        } else {
            g.metrics[2] += 2;
        }
        Ok(Some(data))
    }
    fn retry_at(&self) -> i64 {
        self.db
            .get_sync_meta("retryAt")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }
    async fn list_collection(&self, collection: &str) -> Result<Vec<Map<String, Value>>> {
        let since = self
            .db
            .get_sync_meta("legacySince")
            .and_then(|x| x.parse::<i64>().ok())
            .unwrap_or_default();
        if since > 0 {
            // Previous clients have no revision. Limit compatibility reads to one daily page per collection.
            let field = if collection == "history" {
                "playedAt"
            } else {
                "updatedAt"
            };
            let url = format!(
                "{}:runQuery",
                self.doc_base_url("", None)?.trim_end_matches('/')
            );
            let key = format!("legacyCursor:{collection}");
            let mut query = json!({"from":[{"collectionId":collection}],
                "where":{"fieldFilter":{"field":{"fieldPath":field},"op":"GREATER_THAN","value":{"integerValue":since.to_string()}}},
                "orderBy":[{"field":{"fieldPath":field},"direction":"ASCENDING"},{"field":{"fieldPath":"__name__"},"direction":"ASCENDING"}],
                "limit":100});
            if let Some(raw) = self.db.get_sync_meta(&key).filter(|x| !x.is_empty()) {
                query["startAt"] = serde_json::from_str(&raw)?;
            }
            let result = self
                .firestore_request(
                    reqwest::Method::POST,
                    &url,
                    Some(json!({"structuredQuery":query})),
                    false,
                )
                .await?
                .ok_or_else(|| anyhow!("query"))?;
            let mut docs = vec![];
            for row in result.as_array().ok_or_else(|| anyhow!("query"))? {
                if let Some(doc) = row.get("document") {
                    docs.push(from_firestore_doc(doc).ok_or_else(|| anyhow!("document"))?);
                    self.db.set_sync_meta(&format!("next:{key}"),&json!({"values":[doc["fields"][field],{"referenceValue":doc["name"]}],"before":false}).to_string());
                }
            }
            return Ok(docs);
        }
        let (mut docs, mut page_token, complete) = self.db.legacy_pages(collection)?;
        if complete {
            return Ok(docs);
        }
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
            let start = docs.len();
            if let Some(arr) = res.get("documents").and_then(|v| v.as_array()) {
                for raw in arr {
                    docs.push(from_firestore_doc(raw).ok_or_else(|| anyhow!("document"))?);
                }
            }
            page_token = res
                .get("nextPageToken")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            self.db
                .save_legacy_page(collection, &page_token, &docs[start..])?;
            if page_token.is_empty() {
                break;
            }
        }
        Ok(docs)
    }

    pub async fn sync_now(&self) -> AuthPublicState {
        self.sync_for(3).await
    }
    async fn sync_for(&self, reason: usize) -> AuthPublicState {
        let can_sync = {
            let g = self.inner.lock();
            !g.stopped && !g.config.project_id.is_empty() && g.session.is_some()
        };
        if !can_sync {
            return self.get_state();
        }
        if self.retry_at() > now_ms() {
            return self.get_state();
        }
        let _guard = match self.sync_lock.try_lock() {
            Ok(g) => g,
            Err(_) if reason == 1 => {
                let g = self.sync_lock.lock().await;
                if self.db.cloud_count() == 0 || self.retry_at() > now_ms() {
                    return self.get_state();
                }
                g
            }
            Err(_) => return self.get_state(),
        };
        let mut cancelled = self.cancelled.subscribe();
        if *cancelled.borrow() {
            return self.get_state();
        }
        {
            let mut g = self.inner.lock();
            g.triggers[reason] += 1;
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
                self.db.set_sync_meta("retryAt", "0");
                self.db.set_sync_meta("cloudError", "");
                self.db.set_sync_meta("failures", "0");
                self.db.set_sync_meta("lastSyncedAt", &now.to_string());
                let mut g = self.inner.lock();
                g.last_synced_at = Some(now);
                g.status = if self.db.cloud_count() > 0 {
                    "idle"
                } else {
                    "synced"
                }
                .to_string();
                g.last_error.clear();
            }
            Err(err) => {
                let raw = err.to_string();
                let mut parts = raw.split_whitespace();
                let code = parts.next().unwrap_or("");
                let wait = parts
                    .next()
                    .and_then(|x| x.parse::<i64>().ok())
                    .unwrap_or(0);
                let failures = self
                    .db
                    .get_sync_meta("failures")
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(0)
                    .min(9);
                let delay = (30_i64 << failures).max(wait).max(match code {
                    "429" => 3600,
                    "403" | "401" => 900,
                    _ => 0,
                }) + i64::from(rand::random::<u8>() % 30);
                self.db
                    .set_sync_meta("retryAt", &(now_ms() + delay * 1000).to_string());
                self.db
                    .set_sync_meta("failures", &(failures + 1).to_string());
                let offline = err.is::<reqwest::Error>();
                let msg = match code {
                    "429" => "Лимит облака исчерпан. Изменения сохранены на этом устройстве.",
                    "401" => "Войдите в Google повторно.",
                    "403" => "Нет доступа к облаку. Проверьте права аккаунта.",
                    x if x.starts_with('5') => "Облако временно недоступно.",
                    _ if offline => "Нет соединения. Изменения сохранены локально.",
                    _ => "Не удалось завершить синхронизацию. Изменения сохранены локально.",
                };
                self.db.set_sync_meta("cloudError", msg);
                let mut g = self.inner.lock();
                g.last_error = msg.into();
                g.status = if offline { "offline" } else { "error" }.into();
            }
        }
        self.get_state()
    }

    async fn import_legacy(&self) -> Result<()> {
        let now = now_ms();
        let history = if self.db.get_sync_meta("historyCleared").is_some() {
            vec![]
        } else {
            self.list_collection("history").await?
        };
        let tombstones: HashMap<String, i64> = self
            .db
            .get_tombstones()
            .into_iter()
            .map(|t| (t.entity_key, t.deleted_at))
            .collect();

        // 2. Pull remote collections in parallel
        let (remote_favs, remote_pls, remote_albums, remote_artists, remote_dislikes) = tokio::try_join!(
            self.list_collection("favorites"),
            self.list_collection("playlists"),
            self.list_collection("savedAlbums"),
            self.list_collection("followedArtists"),
            self.list_collection("dislikes"),
        )?;
        let remote_lyrics_offsets = self.list_collection("lyricsOffsets").await?;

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
            let local_del = tombstones
                .get(&format!("favorites:{tid}"))
                .copied()
                .unwrap_or(0);
            let r_del = r.get("deletedAt").and_then(|v| v.as_i64());
            if let Some(del_at) = r_del {
                if del_at >= local_favs.get(tid).map(|t| t.added_at).unwrap_or(0)
                    && local_favs.contains_key(tid)
                {
                    self.db.set_favorite_at(tid, false, del_at);
                }
            } else if r
                .get("isFavorite")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
                && ts > local_del
                && !local_favs.contains_key(tid)
            {
                self.db.upsert_track(&Track {
                    id: tid.clone(),
                    source: cloud_source(tid, r),
                    title: r.get("title").and_then(|v| v.as_str()).unwrap_or("").into(),
                    artist: r
                        .get("artist")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .into(),
                    artist_id: r.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0),
                    album: r.get("album").and_then(|v| v.as_str()).unwrap_or("").into(),
                    album_id: r.get("albumId").and_then(|v| v.as_i64()).unwrap_or(0),
                    duration_sec: r.get("durationSec").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    cover_url: r
                        .get("coverUrl")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .into(),
                    source_url: r
                        .get("sourceUrl")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .into(),
                    added_at: r.get("addedAt").and_then(|v| v.as_i64()).unwrap_or(now),
                    ..Default::default()
                })?;
                self.db.set_favorite_at(tid, true, ts).ok_or_else(||anyhow!("favorite"))?;
                self.db.clear_tombstone("favorites", tid);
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
            let local_del = tombstones
                .get(&format!("playlists:{pid}"))
                .copied()
                .unwrap_or(0);
            let r_updated = r.get("updatedAt").and_then(|v| v.as_i64()).unwrap_or(0);
            if let Some(r_del) = r.get("deletedAt").and_then(|v| v.as_i64()) {
                if let Some(l) = &local {
                    if r_del >= l.updated_at {
                        self.db.delete_playlist(pid);
                    }
                }
                continue;
            }
            // A legacy playlist is a whole stale snapshot. Never replace a V2 playlist during compatibility reads.
            if local.is_some() && self.db.get_sync_meta("legacySince").is_some() {
                continue;
            }
            if local_del > r_updated {
                continue;
            }
            if local
                .as_ref()
                .map(|l| r_updated > l.updated_at)
                .unwrap_or(true)
            {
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
                                    title: t
                                        .get("title")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .into(),
                                    artist: t
                                        .get("artist")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .into(),
                                    artist_id: t
                                        .get("artistId")
                                        .and_then(|v| v.as_i64())
                                        .unwrap_or(0),
                                    album: t
                                        .get("album")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .into(),
                                    album_id: t
                                        .get("albumId")
                                        .and_then(|v| v.as_i64())
                                        .unwrap_or(0),
                                    duration_sec: t
                                        .get("durationSec")
                                        .and_then(|v| v.as_f64())
                                        .unwrap_or(0.0),
                                    cover_url: t
                                        .get("coverUrl")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .into(),
                                    source: cloud_source(&id, t.as_object()?),
                                    source_url: t
                                        .get("sourceUrl")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .into(),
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
                    let mut by_id: HashMap<_, _> =
                        tracks.into_iter().map(|t| (t.id.clone(), t)).collect();
                    tracks = ids
                        .iter()
                        .map(|id| {
                            let id = id
                                .as_str()
                                .ok_or_else(|| anyhow!("Некорректный ID трека"))?;
                            by_id
                                .remove(id)
                                .or_else(|| self.db.get_track(id))
                                .ok_or_else(|| {
                                    anyhow!("Не хватает данных трека в облачном плейлисте")
                                })
                        })
                        .collect::<Result<Vec<_>>>()?;
                } else if r
                    .get("tracks")
                    .and_then(Value::as_array)
                    .is_none_or(|a| a.len() != tracks.len())
                {
                    continue;
                }
                self.db.apply_synced_playlist(&crate::models::Playlist {
                    id: pid.clone(),
                    title: r
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("Плейлист")
                        .into(),
                    description: r
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .into(),
                    cover_url: r
                        .get("coverUrl")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .into(),
                    created_at: r
                        .get("createdAt")
                        .and_then(Value::as_i64)
                        .unwrap_or(r_updated),
                    updated_at: r_updated,
                    tracks,
                })?;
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
                .or_else(|| {
                    d.get("_docId")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse().ok())
                })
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
            } else if !local_artists.contains_key(&aid)
                && !tombstones.contains_key(&format!("followedArtists:{aid}"))
            {
                self.db.follow_artist(
                    aid,
                    r.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("pictureUrl").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("followedAt").and_then(|v| v.as_i64()),
                )?;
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
                .or_else(|| {
                    d.get("_docId")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse().ok())
                })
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
            } else if !local_albums.contains_key(&aid)
                && !tombstones.contains_key(&format!("savedAlbums:{aid}"))
            {
                self.db.save_album(
                    aid,
                    r.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("artist").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0),
                    r.get("coverUrl").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("releaseDate").and_then(|v| v.as_str()).unwrap_or(""),
                    r.get("savedAt").and_then(|v| v.as_i64()),
                )?;
                if let Some(items) = r.get("tracks").and_then(Value::as_array) {
                    let tracks = items
                        .iter()
                        .map(|x| serde_json::from_value::<Track>(x.clone()))
                        .collect::<Result<Vec<_>, _>>()?;
                    self.db.set_album_tracks(aid, &tracks);
                }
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
            } else if !local_dislikes.contains_key(key)
                && !tombstones.contains_key(&format!("dislikes:{key}"))
            {
                let kind = r.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                let aid = r.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0);
                if kind == "artist" && aid > 0 {
                    self.db.dislike_artist(
                        aid,
                        r.get("artist").and_then(|v| v.as_str()).unwrap_or(""),
                    )?;
                } else if let Some(tid) = r.get("trackId").and_then(|v| v.as_str()) {
                    if !tid.is_empty() {
                        self.db.dislike_track(
                            tid,
                            r.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                            r.get("artist").and_then(|v| v.as_str()).unwrap_or(""),
                            aid,
                        )?;
                    }
                }
            }
        }

        for d in remote_lyrics_offsets {
            if let (Some(id), Some(offset), Some(at)) = (
                d.get("trackId").and_then(Value::as_str),
                d.get("offsetMs").and_then(Value::as_i64),
                d.get("updatedAt").and_then(Value::as_i64),
            ) {
                if self.db.get_lyrics_offset(id).is_none_or(|(_, ts)| ts < at) {
                    self.db.set_lyrics_offset(id, offset, Some(at));
                }
            }
        }
        for d in history {
            let Some(id) = d.get("trackId").and_then(Value::as_str) else {
                continue;
            };
            let Some(at) = d.get("playedAt").and_then(Value::as_i64) else {
                continue;
            };
            let mut raw = Value::Object(d.clone());
            for (camel, snake) in [
                ("artistId", "artist_id"),
                ("albumId", "album_id"),
                ("coverUrl", "cover_url"),
                ("durationSec", "duration_sec"),
            ] {
                if let Some(val) = d.get(camel) {
                    raw[snake] = val.clone();
                }
            }
            raw["id"] = json!(id);
            raw["source"] = json!(cloud_source(id, &d));
            let track: Track = serde_json::from_value(raw)?;
            self.db.import_play(
                &track,
                at,
                d.get("outcome")
                    .and_then(Value::as_str)
                    .unwrap_or("started"),
            )?;
        }
        Ok(())
    }
    async fn run_sync_inner(&self) -> Result<i64> {
        let url = self.doc_base_url("syncV2", Some("head"))?;
        let (root, path) = url
            .split_once("/documents/")
            .ok_or_else(|| anyhow!("path"))?;
        let project = root.split_once("/v1/").unwrap().1;
        let name = format!("{project}/documents/{path}");
        let mut conflicts = 0;
        loop {
            let head = self
                .firestore_request(reqwest::Method::GET, &url, None, false)
                .await?;
            let mut rev = match head {
                None => 0,
                Some(h) => h["fields"]["rev"]["integerValue"]
                    .as_str()
                    .ok_or_else(|| anyhow!("head"))?
                    .parse::<i64>()?,
            };
            let cursor = self.db.revision()?;
            anyhow::ensure!(cursor <= rev, "gap");

            for i in cursor + 1..=rev {
                let link = self.doc_base_url("syncV2", Some(&i.to_string()))?;
                let doc = self
                    .firestore_request(reqwest::Method::GET, &link, None, false)
                    .await?
                    .ok_or_else(|| anyhow!("gap"))?;
                let events: Vec<Value> = serde_json::from_str(
                    doc["fields"]["data"]["stringValue"]
                        .as_str()
                        .ok_or_else(|| anyhow!("data"))?,
                )?;
                self.db.cloud_apply(i, &events)?;
            }
            let now = now_ms();
            let since = self
                .db
                .get_sync_meta("legacySince")
                .and_then(|x| x.parse::<i64>().ok())
                .unwrap_or_default();
            if since == 0 {
                if rev == 0 {
                    self.import_legacy().await?;
                }
                self.db.finish_legacy(now)?;
            } else if now - since < 30 * 86400000_i64
                && self
                    .db
                    .get_sync_meta("legacyCheck")
                    .and_then(|x| x.parse::<i64>().ok())
                    .is_none_or(|last| now - last >= 86400000)
            {
                self.import_legacy().await?;
                self.db.finish_legacy(now)?;
            }
            loop {
                let batch = self.db.cloud_batch()?;
                if batch.is_empty() {
                    return Ok(now_ms());
                }
                let next = rev + 1;
                let data = serde_json::to_string(&batch)?;
                let body = json!({"writes":[
                    {"update":{"name":format!("{}/{next}",name.trim_end_matches("/head")),"fields":{"data":{"stringValue":data}}},"currentDocument":{"exists":false}},
                    {"update":{"name":name,"fields":{"rev":{"integerValue":next.to_string()}}}}
                ]});
                match self
                    .firestore_request(
                        reqwest::Method::POST,
                        &format!("{root}/documents:commit"),
                        Some(body),
                        false,
                    )
                    .await
                {
                    Ok(Some(_)) => {
                        self.db.cloud_apply(next, &batch)?;
                        rev = next;
                    }
                    Err(e) if e.to_string() == "409" && conflicts < 4 => {
                        conflicts += 1;
                        break;
                    }
                    Err(e) => return Err(e),
                    _ => return Err(anyhow!("commit")),
                }
            }
        }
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
#[cfg(test)]
mod transport_tests {
    use super::*;
    use axum::{
        body::Bytes,
        http::{StatusCode, Uri},
        Json, Router,
    };
    use std::sync::atomic::{AtomicU16, Ordering};
    #[tokio::test]
    async fn cloud_roundtrip() -> Result<()> {
        let docs = Arc::new(Mutex::new(HashMap::<String, Value>::new()));
        let failure = Arc::new(AtomicU16::new(0));
        let mode = failure.clone();
        let app = Router::new().fallback(move |uri: Uri, body: Bytes| {
            let docs = docs.clone();
            let mode = mode.clone();
            async move {
                let mut map = docs.lock();
                let code = mode.load(Ordering::SeqCst);
                if code > 0 && (code != 503 || !body.is_empty()) {
                    return (
                        StatusCode::from_u16(code).unwrap(),
                        Json(json!({"error":"private test"})),
                    );
                }
                if !body.is_empty() {
                    let data: Value = serde_json::from_slice(&body).unwrap();
                    let writes = data["writes"].as_array().unwrap();
                    assert_eq!(writes.len(), 2);
                    for write in writes {
                        let doc = &write["update"];
                        let key = doc["name"].as_str().unwrap().rsplit('/').next().unwrap();
                        map.insert(key.into(), doc.clone());
                    }
                    return (StatusCode::OK, Json(json!({})));
                }
                if !uri.path().contains("/syncV2/") {
                    return (StatusCode::OK, Json(json!({})));
                }
                match map.get(uri.path().rsplit('/').next().unwrap()) {
                    Some(doc) => (StatusCode::OK, Json(doc.clone())),
                    None => (StatusCode::NOT_FOUND, Json(json!({}))),
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let open = |name: &str| -> Result<Arc<FirebaseSync>> {
            let path = dir.join(name);
            let db = Arc::new(MusicDb::open(&path, "listener")?);
            let config = FirebaseConfig {
                auth_domain: format!("http://{addr}"),
                project_id: "fixture".into(),
                ..Default::default()
            };
            let session = serde_json::from_value(
                json!({"uid":"test","refreshToken":"test","idToken":"test","expiresAt":now_ms()+3600000}),
            )?;
            Ok(FirebaseSync::new(
                &path,
                db,
                Client::builder().no_proxy().build()?,
                config,
                Some(session),
            ))
        };
        let a = open("a")?;
        let b = open("b")?;
        for i in 1..=200 {
            let track = Track {
                id: format!("dz:{i}"),
                title: "test".into(),
                artist_id: i,
                source: "deezer".into(),
                ..Default::default()
            };
            a.db.upsert_track(&track)?;
            a.db.set_favorite(&track.id, true);
            if i <= 30 {
                a.db.import_play(&track, i, "played")?;
            }
        }
        let init = a.sync_now().await;
        assert_eq!(init.status, "synced", "{}", init.error);
        for _ in 0..12 {
            a.sync_now().await;
        }
        let idle = a.get_state();
        println!("initial {:?} after idle {:?}", init.metrics, idle.metrics);
        assert_eq!(idle.metrics[0] - init.metrics[0], 12);
        assert_eq!(idle.metrics[2], init.metrics[2]);
        assert_eq!(b.sync_now().await.status, "synced");
        assert_eq!(b.db.get_history(100).len(), 30);
        let profile =
            |sync: &FirebaseSync| crate::server::music_routes::build_user_profile(&sync.db);
        assert_eq!(profile(&a).recent_track_ids, profile(&b).recent_track_ids);
        assert_eq!(profile(&a).liked_track_ids, profile(&b).liked_track_ids);
        a.db.set_favorite("dz:10", false);
        for code in [429, 403, 503] {
            failure.store(code, Ordering::SeqCst);
            let failed = a.sync_now().await;
            assert_eq!(failed.status, "error");
            assert_eq!(failed.pending, 1);
            assert!(!failed.error.contains("private"));
            assert!(failed.retry_at > now_ms());
            assert_eq!(a.sync_now().await.metrics, failed.metrics);
            a.db.set_sync_meta("retryAt", "0");
        }
        failure.store(0, Ordering::SeqCst);
        assert_eq!(a.sync_now().await.pending, 0);
        b.sync_now().await;
        assert_eq!(b.db.get_favorites().len(), 199);
        task.abort();
        drop(a);
        drop(b);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn cloud_source_maps_all_prefixes_and_never_defaults_unknown_to_deezer() {
        let empty = serde_json::Map::new();
        assert_eq!(cloud_source("ym:123", &empty), "yandex");
        assert_eq!(cloud_source("it:456", &empty), "itunes");
        assert_eq!(cloud_source("yt:dQw4w9WgXcQ", &empty), "youtube");
        assert_eq!(cloud_source("sc:987654", &empty), "soundcloud");
        assert_eq!(cloud_source("dz:777", &empty), "deezer");
        assert_eq!(cloud_source("custom:999", &empty), "unknown");
        let mut with_src = serde_json::Map::new();
        with_src.insert("source".into(), json!("soundcloud"));
        assert_eq!(cloud_source("custom:999", &with_src), "soundcloud");
    }
}
