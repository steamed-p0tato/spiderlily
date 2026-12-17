# spiderlily exploration notes (ast-grep, 16 Dec 2026)

## pub fns (all crates)
crates/spiderlily-cli/src/cloud.rs:75  pub fn forward_chat_blocking(base_url: &str, key: Option<&str>, input: &str) -> Result<String, String> { let client = cl
crates/spiderlily-cli/src/cloud.rs:105  pub fn login(url: &str, key: &str) -> i32 { let probe = match client() { Ok(c) => c, Err(e) => { eprintln!("error: {e}")
crates/spiderlily-cli/src/cloud.rs:143  pub fn deploy(pack_path: &str) -> i32 { let cfg = match load_config() { Ok(c) => c, Err(e) => { eprintln!("error: {e}");
crates/spiderlily-cli/src/cloud.rs:238  pub fn stats() -> i32 { let cfg = match load_config() { Ok(c) => c, Err(e) => { eprintln!("error: {e}"); return 1; } }; 
crates/spiderlily-cli/src/cloud.rs:292  pub fn dispatch(args: &[String]) -> Option<i32> { let (cmd, rest) = args.split_first()?; match cmd.as_str() { "login" =>
crates/spiderlily-core/src/normalizer.rs:66  pub fn vocab_len(&self) -> usize { self.words.len() }
crates/spiderlily-core/src/normalizer.rs:73  pub fn correct(&self, token: &str) -> Option<String> { if token.len() < 4 || !token.chars().all(|c| c.is_ascii_alphabeti
crates/spiderlily-core/src/normalizer.rs:123  pub fn normalize(input: &str, vocab: &HashSet<String>) -> Normalized { let index = TypoIndex::new(vocab.iter().map(Strin
crates/spiderlily-core/src/normalizer.rs:129  pub fn normalize_with_index(input: &str, index: &TypoIndex) -> Normalized { let basic = normalize_basic(input); let mut 
crates/spiderlily-core/src/normalizer.rs:150  pub fn normalize_basic(input: &str) -> Vec<String> { let lowered = strip_accents(&input.to_lowercase()); let raw_tokens 
crates/spiderlily-core/src/normalizer.rs:161  pub fn normalize_line(input: &str) -> String { normalize_basic(input).join(" ") }
crates/spiderlily-core/src/normalizer.rs:171  pub fn normalize_term(term: &str) -> String { let plain = term.is_ascii() && term.bytes().all(|b| b.is_ascii_lowercase()
crates/spiderlily-core/src/lib.rs:122  pub fn is_safety(&self) -> bool { self.priority >= SAFETY_PRIORITY_MIN }
crates/spiderlily-server/src/state.rs:57  pub fn unix_now() -> u64 { SystemTime::now() .duration_since(UNIX_EPOCH) .map(|d| d.as_secs()) .unwrap_or(0) }
crates/spiderlily-server/src/state.rs:65  pub fn hash_key(raw: &str) -> String { use sha2::{Digest, Sha256}; hex_encode(&Sha256::digest(raw.as_bytes())) }
crates/spiderlily-server/src/state.rs:80  pub fn generate_api_key() -> String { use rand::RngCore; let mut buf = [0u8; 32]; rand::rng().fill_bytes(&mut buf); form
crates/spiderlily-server/src/state.rs:133  pub fn engine(&self) -> Arc<Engine> { self.engine.read().expect("engine lock").clone() }
crates/spiderlily-server/src/state.rs:139  pub fn has_domain_routes(&self) -> bool { !self.routes.read().expect("routes lock").is_empty() }
crates/spiderlily-server/src/state.rs:148  pub fn resolve_route(&self, domain: Option<&str>) -> Option<String> { if let Some(d) = domain { // Keys are stored lower
crates/spiderlily-server/src/state.rs:163  pub fn route_table(&self) -> (HashMap<String, String>, Option<String>, Option<String>) { ( self.routes.read().expect("ro
crates/spiderlily-server/src/state.rs:186  pub fn checkout(&self, session_id: Option<&str>) -> Option<(String, SessionMemory)> { let id = session_id?; let mut sess
crates/spiderlily-server/src/state.rs:229  pub fn tenant_by_key(&self, api_key: &str) -> Option<Arc<Tenant>> { let hash = hash_key(api_key.trim()); self.tenants.re
crates/spiderlily-server/src/state.rs:234  pub fn tenant_count(&self) -> usize { self.tenants.read().expect("tenants lock").len() }
crates/spiderlily-server/src/state.rs:252  pub fn pack_path(&self, tenant_id: &str) -> PathBuf { // Back-compat alias: the JSON path (new code should use // [`AppS
crates/spiderlily-server/src/state.rs:259  pub fn pack_json_path(&self, tenant_id: &str) -> PathBuf { self.packs_dir().join(format!("{tenant_id}.json")) }
crates/spiderlily-server/src/state.rs:264  pub fn pack_lily_path(&self, tenant_id: &str) -> PathBuf { self.packs_dir().join(format!("{tenant_id}.lily")) }
crates/spiderlily-server/src/state.rs:271  pub fn find_pack_file(&self, tenant_id: &str) -> Option<(PathBuf, bool)> { let lily = self.pack_lily_path(tenant_id); if
crates/spiderlily-server/src/state.rs:377  pub fn http_client(&self) -> reqwest::Client { self.http.clone() }
crates/spiderlily-server/src/routes.rs:17  pub fn router(state: Arc<AppState>) -> Router { Router::new() .route("/health", get(health)) .route("/v1/respond", post(
crates/spiderlily-cli/src/tui.rs:85  pub fn parse_slash(input: &str) -> Option<Slash> { let rest = input.strip_prefix('/')?; let mut parts = rest.splitn(2, c
crates/spiderlily-cli/src/tui.rs:106  pub fn short_pack_label(label: &str, max_chars: usize) -> String { if label.chars().count() <= max_chars { return label.
crates/spiderlily-cli/src/tui.rs:126  pub fn welcome_lines(version: &str, pack_label: &str, rule_count: usize, load_ms: f64) -> Vec<Line<'static>> { let ver =
crates/spiderlily-cli/src/tui.rs:156  pub fn fmt_latency(us: u128) -> String { if us >= 1000 { format!("{:.1}ms", us as f64 / 1000.0) } else { format!("{us}µs
crates/spiderlily-cli/src/tui.rs:166  pub fn pill_line(resp: &Response, priority: Option<i32>) -> Line<'static> { let lat = fmt_latency(resp.latency_us); if r
crates/spiderlily-cli/src/tui.rs:193  pub fn wrap_line(line: &Line, width: usize) -> Vec<Line<'static>> { if width == 0 { return vec![Line::from("")]; } // Fl
crates/spiderlily-cli/src/tui.rs:303  pub fn status_right(turns: usize, escalated: usize, slots: usize, p50_us: Option<u128>) -> String { let p50 = match p50_
crates/spiderlily-cli/src/tui.rs:332  pub fn footer_line( pack_label: &str, rule_count: usize, threshold: f32, turns: usize, escalated: usize, slots: usize, p
crates/spiderlily-cli/src/tui.rs:380  pub fn slash_hints(input: &str) -> Vec<&'static str> { let prefix = input.strip_prefix('/').unwrap_or(input); KNOWN_COMM
crates/spiderlily-cli/src/tui.rs:415  pub fn new( engine: Engine, seed: Option<u64>, pack_label: String, pack_source: Option<String>, version: &'static str, l
crates/spiderlily-cli/src/tui.rs:997  pub fn run( engine: Engine, seed: Option<u64>, meta: PackMeta, load_ms: f64, upstream_url: Option<String>, upstream_key:
crates/spiderlily-core/src/engine.rs:125  pub fn new() -> Self { Self::default() }
crates/spiderlily-core/src/engine.rs:130  pub fn slot(&self, name: &str) -> Option<&str> { self.slots.get(name).map(String::as_str).filter(|v| !v.is_empty()) }
crates/spiderlily-core/src/engine.rs:261  pub fn is_lily_bytes(bytes: &[u8]) -> bool { bytes.len() >= 4 + 2 + 4 + 4 && &bytes[..LILY_MAGIC.len()] == LILY_MAGIC }
crates/spiderlily-core/src/engine.rs:408  pub fn from_pack(pack: RulePack) -> Result<Self, EngineError> { if pack.version != 1 { return Err(EngineError::Unsupport
crates/spiderlily-core/src/engine.rs:657  pub fn from_pack_json(json: &str) -> Result<Self, EngineError> { let pack: RulePack = serde_json::from_str(json).map_err
crates/spiderlily-core/src/engine.rs:663  pub fn with_threshold(mut self, threshold: f32) -> Self { self.threshold = threshold.clamp(0.0, 1.0); self }
crates/spiderlily-core/src/engine.rs:669  pub fn with_seed(mut self, seed: Option<u64>) -> Self { self.seed = seed; self }
crates/spiderlily-core/src/engine.rs:674  pub fn threshold(&self) -> f32 { self.threshold }
crates/spiderlily-core/src/engine.rs:678  pub fn rule_count(&self) -> usize { self.rules.len() }
crates/spiderlily-core/src/engine.rs:684  pub fn rules_summary(&self) -> Vec<(String, String)> { self.rules .iter() .map(|r| (r.rule.id.clone(), r.rule.domain.clo
crates/spiderlily-core/src/engine.rs:693  pub fn rule_priority(&self, id: &str) -> Option<i32> { self.rules.iter().find(|r| r.rule.id == id).map(|r| r.rule.priori
crates/spiderlily-core/src/engine.rs:700  pub fn rule_domain(&self, id: &str) -> Option<&str> { self.rules.iter().find(|r| r.rule.id == id).map(|r| r.rule.domain.
crates/spiderlily-core/src/engine.rs:713  pub fn candidate_domain(&self, session: &SessionMemory, input: &str) -> Option<String> { let probe = self.clone().with_t
crates/spiderlily-core/src/engine.rs:723  pub fn to_lily_bytes(&self) -> Result<Vec<u8>, EngineError> { // Mirror rules into the bincode-safe shadow type and keep
crates/spiderlily-core/src/engine.rs:777  pub fn from_lily_bytes(bytes: &[u8]) -> Result<Self, EngineError> { let bad = |msg: String| EngineError::Decode(msg); if
crates/spiderlily-core/src/engine.rs:901  pub fn save_lily(&self, path: &Path) -> Result<(), EngineError> { let bytes = self.to_lily_bytes()?; std::fs::write(path
crates/spiderlily-core/src/engine.rs:910  pub fn from_file(path: &Path) -> Result<Self, EngineError> { let bytes = std::fs::read(path).map_err(|e| EngineError::Io
crates/spiderlily-core/src/engine.rs:922  pub fn respond(&self, session: &mut SessionMemory, input: &str) -> Response { let started = Instant::now(); let normaliz
crates/spiderlily-core/src/engine.rs:1529  pub fn interpolate(template: &str, slots: &HashMap<String, String>) -> String { let mut out = String::with_capacity(temp
[59 matches]

## pub structs
crates/spiderlily-py/src/lib.rs:24  pub struct Session { inner: Mutex<SessionMemory>, }
crates/spiderlily-py/src/lib.rs:87  pub struct Response { #[pyo3(get)] reply: Option<String>, #[pyo3(get)] confidence: f32, #[pyo3(get)] rule_id: Option<Str
crates/spiderlily-py/src/lib.rs:172  pub struct Engine { inner: CoreEngine, }
crates/spiderlily-server/src/state.rs:26  pub struct TenantRecord { pub tenant_id: String, pub name: String, #[serde(default, skip_serializing_if = "Option::is_no
crates/spiderlily-server/src/state.rs:94  pub struct Tenant { pub id: String, pub name: String, pub upstream_url: RwLock<Option<String>>, /// Per-domain escalatio
crates/spiderlily-server/src/state.rs:222  pub struct AppState { pub data_dir: PathBuf, tenants: RwLock<HashMap<String, Arc<Tenant>>>, http: reqwest::Client, }
crates/spiderlily-core/src/lib.rs:34  pub struct RulePack { /// Pack format version. Only `1` is defined. #[serde(default = "default_version")] pub version: u
crates/spiderlily-core/src/lib.rs:68  pub struct ToolCallSpec { pub name: String, /// Argument templates, e.g. `{"order_id": "{order_id}"}`. #[serde(default, 
crates/spiderlily-core/src/lib.rs:81  pub struct Rule { /// Stable unique rule id, echoed as `Response.rule_id` (Phase 3). pub id: String, /// Coarse domain, 
crates/spiderlily-core/src/lib.rs:131  pub struct Triggers { /// Exact keywords matched against normalized word tokens. #[serde(default, skip_serializing_if = 
crates/spiderlily-core/src/lib.rs:155  pub struct RequiredContext { /// Session slots that must be present and non-empty. #[serde(default, skip_serializing_if 
crates/spiderlily-core/src/lib.rs:169  pub struct SlotExtractor { /// Slot name to fill, e.g. `user_name`. pub slot: String, /// Regex run against the normaliz
crates/spiderlily-core/src/normalizer.rs:15  pub struct Normalized { /// Normalized text: tokens joined by single spaces. pub text: String, /// Normalized tokens, in
crates/spiderlily-core/src/normalizer.rs:35  pub struct TypoIndex { /// Vocabulary words by index (deduplicated). words: Vec<String>, /// Word -> index, for exact-vo
crates/spiderlily-cli/src/tui.rs:63  pub struct PackMeta { pub label: String, /// Filesystem path the pack was loaded from, if any (`None` = built-in /// def
crates/spiderlily-cli/src/tui.rs:385  pub struct App { engine: Engine, seed: Option<u64>, pack_label: String, pack_source: Option<String>, upstream_url: Optio
crates/spiderlily-core/src/engine.rs:102  pub struct SessionMemory { /// Captured entity slots, e.g. `user_name -> "sam"`. pub slots: HashMap<String, String>, ///
crates/spiderlily-core/src/engine.rs:117  pub struct Turn { pub user: String, pub bot: Option<String>, pub rule_id: Option<String>, pub escalate: bool, }
crates/spiderlily-core/src/engine.rs:137  pub struct ToolCall { /// Deterministic id derived from rule, turn, input and arguments. pub id: String, /// Tool/functi
crates/spiderlily-core/src/engine.rs:148  pub struct Response { /// The rendered reply, or `None` when escalating. pub reply: Option<String>, /// Calibrated confi
crates/spiderlily-core/src/engine.rs:216  pub struct Engine { rules: Vec<CompiledRule>, phrase_automaton: Option<AhoCorasick>, /// Owner rule indices per unique a
[21 matches]

## pub enums
crates/spiderlily-core/src/lib.rs:186  pub enum MemoryWrite { /// Set a session slot to a literal/template value (interpolated first). SetSlot { slot: String, 
crates/spiderlily-cli/src/tui.rs:73  pub enum Slash { Help, Reset, Slots, Rules(Option<String>), Threshold(String), Load(String), Exit, Unknown(String), }
crates/spiderlily-core/src/engine.rs:39  pub enum EngineError { /// The pack JSON could not be parsed. Parse(String), /// `version` is not the supported format v
[3 matches]

## impl blocks
crates/spiderlily-core/src/normalizer.rs:47  impl TypoIndex { pub fn new<'a>(vocab: impl IntoIterator<Item = &'a str>) -> Self { let mut words: Vec<String> = Vec::ne
crates/spiderlily-py/src/lib.rs:29  impl Session { #[new] fn new() -> Self { Self { inner: Mutex::new(SessionMemory::new()) } } /// Read-only snapshot of ca
crates/spiderlily-py/src/lib.rs:106  impl Response { /// Deterministic tool call emitted by a winning rule: /// ``{"id": ..., "name": ..., "arguments": {...}
crates/spiderlily-py/src/lib.rs:177  impl Engine { /// Load a pack from disk (`.lily` magic bytes select the binary decoder, /// anything else parses as JSON
crates/spiderlily-server/src/state.rs:109  impl Tenant { fn new( id: String, name: String, upstream_url: Option<String>, routes: HashMap<String, String>, default_r
crates/spiderlily-server/src/state.rs:228  impl AppState { pub fn tenant_by_key(&self, api_key: &str) -> Option<Arc<Tenant>> { let hash = hash_key(api_key.trim());
crates/spiderlily-server/tests/integration.rs:48  impl TestServer { async fn boot(data_dir: PathBuf, upstream: Option<String>) -> Self { let state = AppState::load(&data_
crates/spiderlily-server/tests/integration.rs:252  impl MockUpstream { async fn start() -> Self { let hits = Arc::new(AtomicUsize::new(0)); let seen = Arc::new(std::sync::
crates/spiderlily-core/src/lib.rs:120  impl Rule { /// True if this rule is in the hard-override safety band. pub fn is_safety(&self) -> bool { self.priority >
crates/spiderlily-cli/src/main.rs:451  impl EvalCase { fn turns(&self) -> Vec<EvalTurn> { let mut out = Vec::new(); if let Some(input) = &self.input { out.push
crates/spiderlily-cli/src/tui.rs:414  impl App { pub fn new( engine: Engine, seed: Option<u64>, pack_label: String, pack_source: Option<String>, version: &'st
crates/spiderlily-core/src/engine.rs:124  impl SessionMemory { pub fn new() -> Self { Self::default() } /// Look up a slot (empty string counts as absent). pub fn
crates/spiderlily-core/src/engine.rs:190  impl CompiledRule { fn defined_trigger_count(&self) -> usize { self.trigger_count } }
crates/spiderlily-core/src/engine.rs:318  impl StoredRule { fn from_rule(rule: &Rule) -> Self { Self { id: rule.id.clone(), domain: rule.domain.clone(), priority:
crates/spiderlily-core/src/engine.rs:404  impl Engine { /// Compile a pack: reject duplicate ids and invalid regexes, build the /// aho-corasick automaton over al
crates/spiderlily-core/src/engine.rs:1204  impl Engine { fn finish_escalate( &self, session: &mut SessionMemory, input: &str, confidence: f32, started: Instant, ) 
[16 matches]

## Architecture summary (verified by build + 132 rust tests green, 16 Dec 2026)

SpiderLily = zero-LLM conversational rule engine. 4 crates, ~12k LOC.

### crates/spiderlily-core (the engine)
- lib.rs — pack schema: RulePack{version=1, rules}, Rule{id, domain, priority, triggers,
  required_context, slot_extractors, responses, memory_writes, tool_call}, Triggers{keywords,
  phrases, regex?, avoid?}, MemoryWrite enum (SetSlot/ClearSlot...). Rule::is_safety = priority
  >= SAFETY_PRIORITY_MIN band.
- normalizer.rs — deterministic text pipeline: lowercase, strip accents, punctuation spacing,
  contractions/slang expansion, numbers single-token; TypoIndex = vocab + Damerau-ish correction
  (only words >= 4 chars, never short/known tokens, ambiguous typos left alone).
- engine.rs — Engine::from_pack compiles rules: duplicate-id + regex validation, aho-corasick
  automaton over keywords/phrases. respond(session, input):
    normalize -> candidate match (automaton -> eval_all_of/term_present/phrase_in_text,
    avoid-terms, eval_context on required slots) -> confidence (priority_score + margin tiebreak)
    -> below threshold (default 0.35) => finish_escalate (no side effects)
    -> else finish_win: extract_slots (regex), apply_memory_writes, interpolate response,
       optionally emit deterministic ToolCall (id = fnv-derived, args interpolated from slots).
  Serialization: .lily binary = magic bytes + bincode shadow type (StoredRule), rejects old
  versions with recompile hint. SessionMemory{slots, turns}, Turn{user, bot, rule_id, escalate}.

### crates/spiderlily-cli (binary: lily)
- main.rs — arg parse; subcommand dispatch: compile (json -> .lily), cloud::* bypass, then
  flags (--rules --eval --prompt --threshold --seed --bench-qps --upstream-*); eval runs
  EvalCase jsonl suites; bench-qps = QPS benchmark.
- tui.rs — ratatui alt-screen TUI (App), slash commands /help /reset /slots /rules /threshold
  /load /exit; welcome panel, pills per response, latency fmt (us/ms), footer stats (p50).
- cloud.rs — login/deploy/stats against a remote pack host; forward_chat_blocking = upstream
  escalation passthrough.

### crates/spiderlily-server (axum)
- routes.rs: /health, /v1/respond, /v1/chat/completions (OpenAI-compatible), /v1/packs (PUT),
  /v1/routes (PUT/GET), /v1/stats. state.rs: multi-tenant AppState — tenants by hashed API key
  (sha256), per-tenant packs (.json/.lily under packs/), per-domain routes, session memory
  checkout/checkin, upstream escalation URL per tenant.

### crates/spiderlily-py (PyO3, excluded from workspace; build with maturin)
- src/lib.rs — pyo3 bindings: Engine (load .lily/json, respond), Session (Mutex<SessionMemory>),
  Response (reply/confidence/rule_id/escalate + tool_calls).
- python/spiderlily/ — SDK: cascade.py CascadeEngine (escalate to upstream OpenAI-compatible LLM)
  + LearningCascade (stores LLM answers as new deterministic rules -> live learning);
  finetune.py (offline: load escalation logs -> cluster queries -> LLM proposes rule patches ->
  validate shape -> apply -> eval gate, zero-regression commit); client.py (HTTP client to
  server); tui.py (Rich TUI, python -m spiderlily.tui).

### Data flow (one turn)
TUI/SDK -> Engine.respond -> (local hit: reply, microseconds) or escalate -> server
/v1/chat/completions -> upstream LLM -> LearningCascade/finetune turns escalations back into
rules -> repack -> redeploy .lily.

## Test gates (all green 16 Dec)
- cargo test --workspace: 132 rust tests (37 cli, 37 cli-integration? see below: 37+37+51+7)
- cargo build --workspace: clean (1 manifest warning, spiderlily-cli)
- python: .venv/bin/python -m pytest crates/spiderlily-py/tests -q

## cascade.py classes (ast-grep, line numbers)
- CascadeEngine (93): wraps core Engine; respond -> if escalate and upstream configured,
  POST /v1/chat/completions to upstream; UpstreamError on failure.
- LearningCascade (199): same, then converts the upstream answer into a Rule and persists it
  so repeats answer locally.
- finetune.py (68..): load escalation logs -> cluster_queries -> build_prompt -> request_patch
  (LLM) -> validate_patch_shape -> apply_patch -> run_eval + gate_decision (commit only when
  the missed query is fixed with zero regression).

## Setup as actually done (16 Dec, uv instead of python -m venv)
- .venv = uv venv .venv; uv pip install maturin rich pytest into it
- native module: cd crates/spiderlily-py && VIRTUAL_ENV=../../.venv ../../.venv/bin/python -m maturin develop --release
  (run from the crate dir; -m flag on a directory fails)
- smoke: Engine.from_file('examples/domain-support-50.json') -> rule_count 50,
  respond('where is my order') -> rule orders.track-order, conf 0.644, 27us,
  to_lily_bytes -> 57018 bytes. Python respond takes text first; Session is separate
  (e.respond(text, session)).
