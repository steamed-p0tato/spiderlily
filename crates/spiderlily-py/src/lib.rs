//! Python extension module (`spiderlily._spiderlily`): thin PyO3 wrappers over
//! `spiderlily-core`. No matching/scoring logic lives here — every turn
//! delegates to [`spiderlily_core::Engine::respond`].
//!
//! `Engine.respond` releases the GIL during matching (`allow_threads`), so
//! multi-threaded Python apps scale across cores. Per-call `threshold`
//! overrides clone the engine first (exactly like the server's per-request
//! override), leaving the stored engine untouched.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use spiderlily_core::{is_lily_bytes as core_is_lily_bytes, Engine as CoreEngine, SessionMemory, SAFETY_PRIORITY_MIN};

fn core_err(e: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(e.to_string())
}

/// Per-session state: captured slots, carried topic, turn history.
#[pyclass]
pub struct Session {
    inner: Mutex<SessionMemory>,
}

#[pymethods]
impl Session {
    #[new]
    fn new() -> Self {
        Self { inner: Mutex::new(SessionMemory::new()) }
    }

    /// Read-only snapshot of captured slots (`name -> value`).
    #[getter]
    fn slots<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let inner = self.inner.lock().map_err(|_| core_err("session lock poisoned"))?;
        let dict = PyDict::new(py);
        for (k, v) in &inner.slots {
            dict.set_item(k, v)?;
        }
        Ok(dict)
    }

    /// Clear slots, topic, and history (same as constructing a new `Session`).
    fn reset(&self) -> PyResult<()> {
        let mut inner = self.inner.lock().map_err(|_| core_err("session lock poisoned"))?;
        *inner = SessionMemory::new();
        Ok(())
    }

    /// Set a session slot directly (T7: lets clients inject a tool result
    /// as `tool_result_<tool>` so context-gated branch rules can fire).
    fn set_slot(&self, name: &str, value: &str) -> PyResult<()> {
        let mut inner = self.inner.lock().map_err(|_| core_err("session lock poisoned"))?;
        inner.slots.insert(name.to_string(), value.to_string());
        Ok(())
    }

    /// Number of recorded turns in this session.
    fn __len__(&self) -> PyResult<usize> {
        let inner = self.inner.lock().map_err(|_| core_err("session lock poisoned"))?;
        Ok(inner.turns.len())
    }

    fn __repr__(&self) -> PyResult<String> {
        let inner = self.inner.lock().map_err(|_| core_err("session lock poisoned"))?;
        Ok(format!("Session(slots={}, turns={})", inner.slots.len(), inner.turns.len()))
    }
}

/// Python-facing tool call value (`{"id", "name", "arguments"}`).
#[derive(Clone)]
struct ToolCallValue {
    id: String,
    name: String,
    arguments: BTreeMap<String, String>,
}

fn tool_call_dict<'py>(py: Python<'py>, tc: &ToolCallValue) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("id", &tc.id)?;
    dict.set_item("name", &tc.name)?;
    let args = PyDict::new(py);
    for (k, v) in &tc.arguments {
        args.set_item(k, v)?;
    }
    dict.set_item("arguments", args)?;
    Ok(dict)
}

/// The outcome of one turn (read-only snapshot; sessions mutate separately).
#[pyclass]
pub struct Response {
    #[pyo3(get)]
    reply: Option<String>,
    #[pyo3(get)]
    confidence: f32,
    #[pyo3(get)]
    rule_id: Option<String>,
    #[pyo3(get)]
    escalate: bool,
    #[pyo3(get)]
    latency_us: u128,
    #[pyo3(get)]
    domain: Option<String>,
    #[pyo3(get)]
    is_safety: bool,
    tool_call: Option<ToolCallValue>,
}

#[pymethods]
impl Response {
    /// Deterministic tool call emitted by a winning rule:
    /// ``{"id": ..., "name": ..., "arguments": {...}}`` or ``None``.
    #[getter]
    fn tool_call<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyDict>>> {
        match &self.tool_call {
            Some(tc) => Ok(Some(tool_call_dict(py, tc)?)),
            None => Ok(None),
        }
    }

    /// Plain-dict snapshot (JSON-serializable). ``tool_call`` is included
    /// when present and omitted when ``None`` (backward compatible).
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let dict = PyDict::new(py);
        dict.set_item("reply", &self.reply)?;
        dict.set_item("confidence", self.confidence)?;
        dict.set_item("rule_id", &self.rule_id)?;
        dict.set_item("escalate", self.escalate)?;
        dict.set_item("latency_us", self.latency_us)?;
        dict.set_item("domain", &self.domain)?;
        dict.set_item("is_safety", self.is_safety)?;
        if let Some(tc) = &self.tool_call {
            dict.set_item("tool_call", tool_call_dict(py, tc)?)?;
        }
        Ok(dict)
    }

    fn __repr__(&self) -> String {
        format!(
            "Response(reply={:?}, confidence={:.3}, rule_id={:?}, escalate={}, latency_us={}, domain={:?}, is_safety={})",
            self.reply, self.confidence, self.rule_id, self.escalate, self.latency_us, self.domain, self.is_safety
        )
    }
}

fn to_response(engine: &CoreEngine, resp: spiderlily_core::Response) -> Response {
    let domain = resp
        .rule_id
        .as_deref()
        .and_then(|id| engine.rule_domain(id))
        .map(str::to_string);
    let is_safety = resp
        .rule_id
        .as_deref()
        .and_then(|id| engine.rule_priority(id))
        .is_some_and(|p| p >= SAFETY_PRIORITY_MIN);
    let tool_call = resp.tool_call.map(|tc| ToolCallValue {
        id: tc.id,
        name: tc.name,
        arguments: tc.arguments,
    });
    Response {
        reply: resp.reply,
        confidence: resp.confidence,
        rule_id: resp.rule_id,
        escalate: resp.escalate,
        latency_us: resp.latency_us,
        domain,
        is_safety,
        tool_call,
    }
}

/// Compiled rule pack: deterministic, microsecond, in-process inference.
#[pyclass]
pub struct Engine {
    inner: CoreEngine,
}

#[pymethods]
impl Engine {
    /// Load a pack from disk (`.lily` magic bytes select the binary decoder,
    /// anything else parses as JSON).
    #[staticmethod]
    fn from_file(path: PathBuf) -> PyResult<Self> {
        CoreEngine::from_file(&path).map(|inner| Self { inner }).map_err(core_err)
    }

    /// Compile a pack from a JSON string.
    #[staticmethod]
    fn from_json(json: &str) -> PyResult<Self> {
        CoreEngine::from_pack_json(json).map(|inner| Self { inner }).map_err(core_err)
    }

    /// Decode a compiled `.lily` payload from bytes.
    #[staticmethod]
    fn from_lily_bytes(data: Vec<u8>) -> PyResult<Self> {
        CoreEngine::from_lily_bytes(&data).map(|inner| Self { inner }).map_err(core_err)
    }

    /// Run one turn. Releases the GIL during matching. `threshold` (when
    /// given) applies to this call only via an engine clone, exactly like
    /// the server's per-request override.
    #[pyo3(signature = (text, session=None, threshold=None))]
    fn respond(
        &self,
        py: Python<'_>,
        text: &str,
        session: Option<Py<Session>>,
        threshold: Option<f32>,
    ) -> PyResult<Py<Response>> {
        if let Some(t) = threshold {
            if !t.is_finite() || !(0.0..=1.0).contains(&t) {
                return Err(PyValueError::new_err(format!(
                    "threshold must be within 0.0..=1.0, got {t}"
                )));
            }
        }
        // Materialize the effective engine first (cheap clone only when a
        // per-call threshold override is requested).
        let engine = match threshold {
            Some(t) => self.inner.clone().with_threshold(t),
            None => self.inner.clone(),
        };
        let resp = match session {
            Some(sess) => {
                // Swap the session out of the mutex so the GIL-released
                // closure owns `&mut SessionMemory` outright (no guard
                // crosses the thread boundary); restore it afterwards.
                let mut scratch = {
                    let bound = sess.bind(py);
                    let session_ref = bound.borrow_mut();
                    let mut guard = session_ref
                        .inner
                        .lock()
                        .map_err(|_| core_err("session lock poisoned"))?;
                    std::mem::take(&mut *guard)
                };
                let out = py.detach(|| engine.respond(&mut scratch, text));
                {
                    let bound = sess.bind(py);
                    let session_ref = bound.borrow_mut();
                    let mut guard = session_ref
                        .inner
                        .lock()
                        .map_err(|_| core_err("session lock poisoned"))?;
                    *guard = scratch;
                }
                out
            }
            None => py.detach(|| engine.respond(&mut SessionMemory::new(), text)),
        };
        Py::new(py, to_response(&engine, resp))
    }

    /// Write this engine to `path` in compiled `.lily` format.
    fn save_lily(&self, path: PathBuf) -> PyResult<()> {
        self.inner.save_lily(&path).map_err(core_err)
    }

    /// Compiled `.lily` payload as bytes (round-trips via `from_lily_bytes`).
    fn to_lily_bytes(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let bytes = self.inner.to_lily_bytes().map_err(core_err)?;
        Ok(bytes.into_pyobject(py)?.into_any().unbind())
    }

    /// Number of compiled rules.
    #[getter]
    fn rule_count(&self) -> usize {
        self.inner.rule_count()
    }

    /// Priority of a rule id (`Some(i32)` when the id resolves). Used to
    /// detect SAFETY-band rules from Python.
    fn rule_priority(&self, rule_id: &str) -> Option<i32> {
        self.inner.rule_priority(rule_id)
    }

    /// Set the engine's abstention threshold in place.
    fn set_threshold(&mut self, value: f32) -> PyResult<()> {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(PyValueError::new_err(format!(
                "threshold must be within 0.0..=1.0, got {value}"
            )));
        }
        // Core only exposes a clone-based `with_threshold`; swap the inner engine.
        self.inner = self.inner.clone().with_threshold(value);
        Ok(())
    }

    /// The engine's current abstention threshold.
    #[getter]
    fn threshold(&self) -> f32 {
        self.inner.threshold()
    }


    /// `[{"id": ..., "domain": ...}, ...]` in pack order.
    fn rules_summary(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let rows: Vec<(String, String)> = self.inner.rules_summary();
        let out: Vec<Bound<'_, PyDict>> = rows
            .into_iter()
            .map(|(id, domain)| {
                let d = PyDict::new(py);
                d.set_item("id", id)?;
                d.set_item("domain", domain)?;
                Ok(d)
            })
            .collect::<PyResult<_>>()?;
        Ok(out.into_pyobject(py)?.into_any().unbind())
    }

    fn __repr__(&self) -> String {
        format!("Engine(rules={})", self.inner.rule_count())
    }
}

/// Load a pack from disk (alias for `Engine.from_file`).
#[pyfunction]
fn load(path: PathBuf) -> PyResult<Engine> {
    Engine::from_file(path)
}

/// Compile a JSON pack file to a `.lily` file (`from_file` + `save_lily`).
#[pyfunction]
fn compile(input: PathBuf, output: PathBuf) -> PyResult<()> {
    let engine = CoreEngine::from_file(&input).map_err(core_err)?;
    engine.save_lily(&output).map_err(core_err)
}

/// True when `data` start with the `.lily` magic header.
#[pyfunction]
fn is_lily_bytes(data: Vec<u8>) -> bool {
    core_is_lily_bytes(&data)
}

// SAFETY-band priority floor is re-exported to Python from `spiderlily_core`.

/// Native module: `spiderlily._spiderlily`.
#[pymodule]
fn _spiderlily(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Engine>()?;
    m.add_class::<Session>()?;
    m.add_class::<Response>()?;
    m.add_function(wrap_pyfunction!(load, m)?)?;
    m.add_function(wrap_pyfunction!(compile, m)?)?;
    m.add_function(wrap_pyfunction!(is_lily_bytes, m)?)?;
    m.add("SAFETY_PRIORITY_MIN", SAFETY_PRIORITY_MIN)?;
    Ok(())
}
