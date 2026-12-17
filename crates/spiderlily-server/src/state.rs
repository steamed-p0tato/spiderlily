//! Multi-tenant state: in-memory engines + sessions, JSON/JSONL on disk.
//!
//! Disk layout under `--data-dir` (default `./data/`):
//! ```text
//! data/
//!   tenants.json                  { api_key_sha256_hex -> TenantRecord }
//!   packs/<tenant_id>.json        persisted active rule pack per tenant
//!   escalations/<tenant_id>.jsonl  append-only log of missed queries
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use spiderlily_core::{Engine, RulePack, SessionMemory};

/// Sessions idle longer than this are dropped from the cache.
const SESSION_TTL_SECS: u64 = 30 * 60;
/// Upper bound on cached sessions per tenant (oldest-idle evicted first).
const SESSION_CAP: usize = 10_000;

/// What `tenants.json` stores per API-key hash (the raw key is never stored).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TenantRecord {
    pub tenant_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_url: Option<String>,
    /// Per-domain escalation routes: rule domain -> upstream base URL.
    /// Empty (the default) disables domain routing.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub routes: HashMap<String, String>,
    /// Catch-all escalation upstream when no domain route matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_route: Option<String>,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct TenantsFile {
    #[serde(default)]
    tenants: HashMap<String, TenantRecord>,
}

/// One escalation-log line in `escalations/<tenant_id>.jsonl`.
#[derive(Debug, Serialize)]
pub struct EscalationEntry<'a> {
    pub timestamp: u64,
    pub tenant_id: &'a str,
    pub query: &'a str,
    pub confidence: f32,
    pub escalated: bool,
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// SHA-256 hex of an API key (lookup key; raw keys never touch disk).
pub fn hash_key(raw: &str) -> String {
    use sha2::{Digest, Sha256};
    hex_encode(&Sha256::digest(raw.as_bytes()))
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from_digit((b >> 4) as u32, 16).unwrap_or('0'));
        s.push(char::from_digit((b & 0xf) as u32, 16).unwrap_or('0'));
    }
    s
}

/// Generate `sl_live_<64 hex chars>` from OS randomness.
pub fn generate_api_key() -> String {
    use rand::RngCore;
    let mut buf = [0u8; 32];
    rand::rng().fill_bytes(&mut buf);
    format!("sl_live_{}", hex_encode(&buf))
}

struct CachedSession {
    session: SessionMemory,
    last_access: Instant,
}

/// Live per-tenant state: hot-swappable engine, bounded session cache,
/// and atomic counters.
pub struct Tenant {
    pub id: String,
    pub name: String,
    pub upstream_url: RwLock<Option<String>>,
    /// Per-domain escalation routes (domain -> upstream base URL).
    routes: RwLock<HashMap<String, String>>,
    /// Catch-all escalation upstream when no domain route matches.
    default_route: RwLock<Option<String>>,
    engine: RwLock<Arc<Engine>>,
    sessions: Mutex<HashMap<String, CachedSession>>,
    pub hits: AtomicU64,
    pub escalations: AtomicU64,
    pub safety_overrides: AtomicU64,
}

impl Tenant {
    fn new(
        id: String,
        name: String,
        upstream_url: Option<String>,
        routes: HashMap<String, String>,
        default_route: Option<String>,
        engine: Engine,
    ) -> Self {
        Self {
            id,
            name,
            upstream_url: RwLock::new(upstream_url),
            routes: RwLock::new(routes),
            default_route: RwLock::new(default_route),
            engine: RwLock::new(Arc::new(engine)),
            sessions: Mutex::new(HashMap::new()),
            hits: AtomicU64::new(0),
            escalations: AtomicU64::new(0),
            safety_overrides: AtomicU64::new(0),
        }
    }

    /// Cheap snapshot of the current engine for a request.
    pub fn engine(&self) -> Arc<Engine> {
        self.engine.read().expect("engine lock").clone()
    }

    /// True when at least one per-domain escalation route is configured.
    /// The chat path only pays for the candidate-domain probe in this case.
    pub fn has_domain_routes(&self) -> bool {
        !self.routes.read().expect("routes lock").is_empty()
    }

    /// Deterministic escalation route for `domain` (the best-match rule's
    /// domain, or `None` when nothing matched): domain route first, then the
    /// tenant default route, then the legacy per-tenant upstream URL.
    /// Per-request `X-Upstream-URL` headers override all of these (handled in
    /// the route layer).
    pub fn resolve_route(&self, domain: Option<&str>) -> Option<String> {
        if let Some(d) = domain {
            // Keys are stored lowercased (see route validation); match that.
            let key = d.trim().to_lowercase();
            if let Some(url) = self.routes.read().expect("routes lock").get(&key) {
                return Some(url.clone());
            }
        }
        if let Some(url) = self.default_route.read().expect("default route lock").clone() {
            return Some(url);
        }
        self.upstream_url.read().expect("upstream lock").clone()
    }

    /// Snapshot of the routing table for `GET /v1/routes`.
    pub fn route_table(&self) -> (HashMap<String, String>, Option<String>, Option<String>) {
        (
            self.routes.read().expect("routes lock").clone(),
            self.default_route.read().expect("default route lock").clone(),
            self.upstream_url.read().expect("upstream lock").clone(),
        )
    }

    /// Replace the routing table (validated by the caller).
    pub fn set_routes(&self, routes: HashMap<String, String>, default_route: Option<String>) {
        *self.routes.write().expect("routes lock") = routes;
        *self.default_route.write().expect("default route lock") = default_route;
    }

    /// Validate + compile first, then atomically swap the live engine.
    /// In-flight requests keep serving on the old `Arc<Engine>`.
    pub fn hot_swap(&self, engine: Engine) {
        *self.engine.write().expect("engine lock") = Arc::new(engine);
    }

    /// Check out a session (cloned) for `session_id`, pruning stale ones.
    /// Returns `None` when no `session_id` was given (one-shot turn).
    /// Write it back with [`Tenant::checkin`] when the turn is done.
    pub fn checkout(&self, session_id: Option<&str>) -> Option<(String, SessionMemory)> {
        let id = session_id?;
        let mut sessions = self.sessions.lock().expect("sessions lock");
        let now = Instant::now();
        sessions.retain(|_, s| now.duration_since(s.last_access).as_secs() < SESSION_TTL_SECS);
        if sessions.len() >= SESSION_CAP {
            // Evict the most-idle sessions down to 3/4 capacity.
            let mut ids: Vec<(String, Instant)> = sessions
                .iter()
                .map(|(k, v)| (k.clone(), v.last_access))
                .collect();
            ids.sort_by_key(|(_, t)| *t);
            let drop_n = sessions.len() - (SESSION_CAP * 3 / 4);
            for (k, _) in ids.into_iter().take(drop_n) {
                sessions.remove(&k);
            }
        }
        let entry = sessions.entry(id.to_string()).or_insert_with(|| CachedSession {
            session: SessionMemory::new(),
            last_access: now,
        });
        entry.last_access = now;
        Some((id.to_string(), entry.session.clone()))
    }

    /// Write a checked-out session back into the cache.
    pub fn checkin(&self, session_id: &str, session: SessionMemory) {
        let mut sessions = self.sessions.lock().expect("sessions lock");
        if let Some(entry) = sessions.get_mut(session_id) {
            entry.session = session;
            entry.last_access = Instant::now();
        }
    }
}

/// Shared server state.
pub struct AppState {
    pub data_dir: PathBuf,
    tenants: RwLock<HashMap<String, Arc<Tenant>>>,
    http: reqwest::Client,
}

impl AppState {
    pub fn tenant_by_key(&self, api_key: &str) -> Option<Arc<Tenant>> {
        let hash = hash_key(api_key.trim());
        self.tenants.read().expect("tenants lock").get(&hash).cloned()
    }

    pub fn tenant_count(&self) -> usize {
        self.tenants.read().expect("tenants lock").len()
    }

    fn tenants_path(&self) -> PathBuf {
        self.data_dir.join("tenants.json")
    }

    fn packs_dir(&self) -> PathBuf {
        self.data_dir.join("packs")
    }

    pub(crate) fn escalations_path(&self, tenant_id: &str) -> PathBuf {
        self.data_dir
            .join("escalations")
            .join(format!("{tenant_id}.jsonl"))
    }

    pub fn pack_path(&self, tenant_id: &str) -> PathBuf {
        // Back-compat alias: the JSON path (new code should use
        // [`AppState::pack_json_path`] / [`AppState::pack_lily_path`]).
        self.pack_json_path(tenant_id)
    }

    /// Persisted JSON pack path for a tenant.
    pub fn pack_json_path(&self, tenant_id: &str) -> PathBuf {
        self.packs_dir().join(format!("{tenant_id}.json"))
    }

    /// Persisted compiled (`.lily`) pack path for a tenant.
    pub fn pack_lily_path(&self, tenant_id: &str) -> PathBuf {
        self.packs_dir().join(format!("{tenant_id}.lily"))
    }

    /// The pack file actually on disk for a tenant, if any. A compiled
    /// `.lily` pack wins when both formats are present (a deploy removes the
    /// other format, so both only coexist via manual intervention).
    pub fn find_pack_file(&self, tenant_id: &str) -> Option<(PathBuf, bool)> {
        let lily = self.pack_lily_path(tenant_id);
        if lily.is_file() {
            return Some((lily, true));
        }
        let json = self.pack_json_path(tenant_id);
        if json.is_file() {
            return Some((json, false));
        }
        None
    }

    /// Persist raw pack bytes in the matching format and remove the stale
    /// file of the other format, so restarts load exactly what was deployed.
    pub async fn persist_pack(&self, tenant_id: &str, is_lily: bool, bytes: &[u8]) -> Result<(), String> {
        let (keep, drop_other) = if is_lily {
            (self.pack_lily_path(tenant_id), self.pack_json_path(tenant_id))
        } else {
            (self.pack_json_path(tenant_id), self.pack_lily_path(tenant_id))
        };
        tokio::fs::write(&keep, bytes)
            .await
            .map_err(|e| format!("cannot persist pack to {}: {e}", keep.display()))?;
        // Best effort: a missing file is the common case.
        if drop_other.is_file() {
            let _ = tokio::fs::remove_file(&drop_other).await;
        }
        Ok(())
    }

    /// Load `tenants.json` + every persisted pack. Warns and skips tenants
    /// whose pack fails to compile instead of refusing to boot.
    pub async fn load(data_dir: &Path) -> Result<Arc<Self>, String> {
        tokio::fs::create_dir_all(data_dir.join("packs"))
            .await
            .map_err(|e| format!("cannot create packs dir: {e}"))?;
        tokio::fs::create_dir_all(data_dir.join("escalations"))
            .await
            .map_err(|e| format!("cannot create escalations dir: {e}"))?;
        let path = data_dir.join("tenants.json");
        let file: TenantsFile = match tokio::fs::read(&path).await {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("cannot parse {}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => TenantsFile::default(),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let mut tenants = HashMap::new();
        for (key_hash, record) in file.tenants {
            let packs = data_dir.join("packs");
            let lily = packs.join(format!("{}.lily", record.tenant_id));
            let json = packs.join(format!("{}.json", record.tenant_id));
            // Compiled packs win when both formats are present.
            let pack = if lily.is_file() { lily } else { json };
            let pack_bytes = match tokio::fs::read(&pack).await {
                Ok(b) => b,
                Err(e) => {
                    eprintln!(
                        "warning: skipping tenant {} ({}): cannot read pack {}: {e}",
                        record.tenant_id,
                        record.name,
                        pack.display()
                    );
                    continue;
                }
            };
            // Sniff the format: `LILY` magic loads as compiled binary,
            // anything else parses as JSON.
            let engine = if spiderlily_core::is_lily_bytes(&pack_bytes) {
                Engine::from_lily_bytes(&pack_bytes)
            } else {
                match std::str::from_utf8(&pack_bytes) {
                    Ok(text) => Engine::from_pack_json(text),
                    Err(_) => Err(spiderlily_core::EngineError::Parse(
                        "pack is not valid UTF-8 JSON".to_string(),
                    )),
                }
            };
            match engine {
                Ok(engine) => {
                    tenants.insert(
                        key_hash,
                        Arc::new(Tenant::new(
                            record.tenant_id,
                            record.name,
                            record.upstream_url,
                            record.routes,
                            record.default_route,
                            engine,
                        )),
                    );
                }
                Err(e) => {
                    eprintln!(
                        "warning: skipping tenant {} ({}): bad pack: {e}",
                        record.tenant_id, record.name
                    );
                }
            }
        }
        Ok(Arc::new(Self {
            data_dir: data_dir.to_path_buf(),
            tenants: RwLock::new(tenants),
            http: reqwest::Client::new(),
        }))
    }

    pub fn http_client(&self) -> reqwest::Client {
        self.http.clone()
    }

    /// Persist a new tenant record and return the raw API key (shown once).
    pub async fn create_tenant(
        self: &Arc<Self>,
        name: &str,
        upstream_url: Option<String>,
        routes: HashMap<String, String>,
        default_route: Option<String>,
    ) -> Result<(String, String), String> {
        let tenant_id = format!("tn_{}", &hex_encode(&rand_id())[..8]);
        let api_key = generate_api_key();
        let key_hash = hash_key(&api_key);
        let record = TenantRecord {
            tenant_id: tenant_id.clone(),
            name: name.to_string(),
            upstream_url: upstream_url.clone(),
            routes: routes.clone(),
            default_route: default_route.clone(),
            created_at: unix_now(),
        };
        // Insert a placeholder pack so the tenant exists immediately; the
        // operator deploys a real pack via PUT /v1/packs.
        let placeholder = RulePack {
            version: 1,
            rules: vec![spiderlily_core::Rule {
                id: "hello".to_string(),
                domain: "greeting".to_string(),
                priority: 0,
                topic: None,
                no_repeat: false,
                triggers: spiderlily_core::Triggers {
                    keywords: vec!["hello".to_string(), "hi".to_string()],
                    ..Default::default()
                },
                required_context: None,
                slot_extractors: vec![],
                responses: vec!["Hello! Deploy a rule pack to customize me.".to_string()],
                confidence_weight: 1.0,
                memory_writes: vec![],
                tool_call: None,
            }],
        };
        let engine =
            Engine::from_pack(placeholder).map_err(|e| format!("cannot build placeholder pack: {e}"))?;
        {
            let mut tenants = self.tenants.write().expect("tenants lock");
            if tenants.contains_key(&key_hash) {
                return Err("key hash collision; try again".to_string());
            }
            tenants.insert(
                key_hash.clone(),
                Arc::new(Tenant::new(tenant_id.clone(), name.to_string(), upstream_url, routes, default_route, engine)),
            );
        }
        // Persisted under the write lock above is released first: file I/O
        // must not hold the in-memory lock across await points.
        let mut file = self.read_tenants_file().await?;
        file.tenants.insert(key_hash, record);
        let text = serde_json::to_string_pretty(&file).map_err(|e| format!("cannot serialize tenants: {e}"))?;
        tokio::fs::write(self.tenants_path(), text)
            .await
            .map_err(|e| format!("cannot write tenants file: {e}"))?;
        // Persist the placeholder pack so boot reloads the tenant.
        let pack_json = serde_json::to_string_pretty(&placeholder_pack_json())
            .map_err(|e| format!("cannot serialize placeholder pack: {e}"))?;
        tokio::fs::write(self.pack_json_path(&tenant_id), pack_json)
            .await
            .map_err(|e| format!("cannot write pack file: {e}"))?;
        Ok((tenant_id, api_key))
    }

    /// Replace a tenant's escalation routing table and persist `tenants.json`.
    /// Returns the tenant, or an error when the id is unknown.
    pub async fn set_tenant_routes(
        self: &Arc<Self>,
        tenant_id: &str,
        routes: HashMap<String, String>,
        default_route: Option<String>,
    ) -> Result<Arc<Tenant>, String> {
        let tenant = self
            .tenants
            .read()
            .expect("tenants lock")
            .values()
            .find(|t| t.id == tenant_id)
            .cloned()
            .ok_or_else(|| format!("unknown tenant: {tenant_id}"))?;
        tenant.set_routes(routes.clone(), default_route.clone());
        // Re-read + patch under no in-memory lock across the awaits.
        let mut file = self.read_tenants_file().await?;
        match file.tenants.values_mut().find(|r| r.tenant_id == tenant_id) {
            Some(record) => {
                record.routes = routes;
                record.default_route = default_route;
            }
            None => return Err(format!("unknown tenant: {tenant_id}")),
        }
        let text = serde_json::to_string_pretty(&file).map_err(|e| format!("cannot serialize tenants: {e}"))?;
        tokio::fs::write(self.tenants_path(), text)
            .await
            .map_err(|e| format!("cannot write tenants file: {e}"))?;
        Ok(tenant)
    }

    async fn read_tenants_file(&self) -> Result<TenantsFile, String> {
        match tokio::fs::read(&self.tenants_path()).await {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("cannot parse tenants file: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(TenantsFile::default()),
            Err(e) => Err(format!("cannot read tenants file: {e}")),
        }
    }

    /// Append one escalation-log line (best effort; logs errors to stderr).
    pub async fn log_escalation(&self, tenant_id: &str, query: &str, confidence: f32) {
        let entry = EscalationEntry {
            timestamp: unix_now(),
            tenant_id,
            query,
            confidence,
            escalated: true,
        };
        let mut line = serde_json::to_string(&entry).unwrap_or_default();
        line.push('\n');
        if let Err(e) = self.append_escalation(tenant_id, line.as_bytes()).await {
            eprintln!("warning: cannot append escalation log for {tenant_id}: {e}");
        }
    }

    async fn append_escalation(&self, tenant_id: &str, line: &[u8]) -> Result<(), String> {
        use tokio::io::AsyncWriteExt;
        let path = self.escalations_path(tenant_id);
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .await
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        file.write_all(line).await.map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        // Dropping a tokio File does not guarantee buffered writes land; the
        // escalation log is read immediately after a response in tests and by
        // log tailers, so the flush must complete before this returns.
        file.flush().await.map_err(|e| format!("cannot flush {}: {e}", path.display()))?;
        Ok(())
    }
}

fn rand_id() -> [u8; 16] {
    use rand::RngCore;
    let mut buf = [0u8; 16];
    rand::rng().fill_bytes(&mut buf);
    buf
}

fn placeholder_pack_json() -> serde_json::Value {
    serde_json::json!({
        "version": 1,
        "rules": [
            {
                "id": "hello",
                "domain": "greeting",
                "triggers": { "keywords": ["hello", "hi"] },
                "responses": ["Hello! Deploy a rule pack to customize me."]
            }
        ]
    })
}
