//! Compatibility `Connection` object: state machine plus connection counters.
//!
//! Isolated from the native service/outbound classes; connection accounting
//! (`PY_CONNECTION_*`) lives here with its only consumer.

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, TryLockError};

use pyo3::prelude::*;
use pyo3::types::{PyDict, PySequence};

use super::errors::{ConnectionError, UnsupportedFeatureError};

pub(crate) static PY_CONNECTION_LIVE_COUNT: AtomicUsize = AtomicUsize::new(0);
pub(crate) static PY_CONNECTION_TOTAL_CREATED: AtomicUsize = AtomicUsize::new(0);

const STATE_CREATED: u8 = 0;
const STATE_CONNECTING: u8 = 1;
const STATE_CONNECTED: u8 = 2;
const STATE_CLOSING: u8 = 3;
const STATE_CLOSED: u8 = 4;
const STATE_FAILED: u8 = 5;

#[pyclass]
pub(crate) struct PyConnection {
    state: Arc<AtomicU8>,
    handle: Mutex<Option<eggress_embed::EggressHandle>>,
    config_toml: String,
    redacted_config_toml: String,
    bound_addr: Option<String>,
    remote_addr: Option<String>,
    peername: Option<String>,
    sockname: Option<String>,
    error: Option<String>,
}

#[pymethods]
impl PyConnection {
    #[new]
    #[pyo3(signature = (uris, /, *args))]
    fn new(py: Python<'_>, uris: &Bound<'_, PySequence>, args: Vec<String>) -> PyResult<Self> {
        let mut uri_values: Vec<String> = Vec::new();
        for i in 0..uris.len()? {
            uri_values.push(uris.get_item(i)?.extract::<String>()?);
        }

        if uri_values.is_empty() && args.is_empty() {
            return Err(ConnectionError::new_err(
                "at least one URI argument is required",
            ));
        }

        // Positional URI arguments mean -l first plus -r for the rest;
        // normalize them to flags so strict invocation validation distinguishes
        // supported pproxy flags from positional parser violations. Reject
        // flag-like tokens before prefixing so they cannot be misparsed as
        // pproxy options.
        let mut pproxy_argv: Vec<String> = Vec::new();
        for (index, uri) in uri_values.iter().enumerate() {
            if uri.starts_with('-') {
                return Err(ConnectionError::new_err(format!(
                    "argument parse error: expected a proxy URI at position {index}"
                )));
            }
            pproxy_argv.push(if index == 0 { "-l" } else { "-r" }.to_string());
            pproxy_argv.push(uri.clone());
        }
        pproxy_argv.extend(args);

        let parsed = eggress_pproxy_compat::PproxyArgs::parse(&pproxy_argv)
            .map_err(|e| ConnectionError::new_err(format!("argument parse error: {e}")))?;
        eggress_pproxy_compat::validate_invocation(&parsed)
            .map_err(|e| ConnectionError::new_err(format!("argument parse error: {e}")))?;

        // Typed native translation: intermediates -> TOML (display) + RuntimeConfig
        // (startup) in one build, no TOML serialize/parse round trip for startup.
        let combined = py
            .detach(|| eggress_pproxy_compat::translate_pproxy_args_to_native(&parsed))
            .map_err(|e| ConnectionError::new_err(format!("translation failed: {e}")))?;

        if combined.has_unsupported() {
            let features: Vec<_> = combined.unsupported().iter().map(|u| u.feature).collect();
            return Err(UnsupportedFeatureError::new_err(format!(
                "unsupported features: {}",
                features.join(", ")
            )));
        }

        let output_toml = combined.toml.clone();
        let config =
            eggress_embed::EggressConfig::from_compiled(combined.runtime, output_toml.clone());
        let redacted_config_toml = config.to_redacted_toml().map_err(|e| {
            ConnectionError::new_err(format!("failed to redact connection config: {e}"))
        })?;
        let service = eggress_embed::EggressService::new(config);
        let handle = py
            .detach(|| service.start_blocking())
            .map_err(|e| ConnectionError::new_err(format!("startup failed: {e}")))?;

        let addrs = handle.bound_addresses();
        let bound = addrs.listeners.first().map(|l| l.addr.to_string());

        PY_CONNECTION_TOTAL_CREATED.fetch_add(1, Ordering::Relaxed);
        PY_CONNECTION_LIVE_COUNT.fetch_add(1, Ordering::Relaxed);

        Ok(Self {
            state: Arc::new(AtomicU8::new(STATE_CONNECTED)),
            handle: Mutex::new(Some(handle)),
            config_toml: output_toml,
            redacted_config_toml,
            bound_addr: bound,
            remote_addr: None,
            peername: None,
            sockname: None,
            error: None,
        })
    }

    #[getter]
    fn state(&self) -> &str {
        match self.state.load(Ordering::Acquire) {
            STATE_CREATED => "created",
            STATE_CONNECTING => "connecting",
            STATE_CONNECTED => "connected",
            STATE_CLOSING => "closing",
            STATE_CLOSED => "closed",
            STATE_FAILED => "failed",
            _ => "unknown",
        }
    }

    #[getter]
    fn closed(&self) -> bool {
        matches!(
            self.state.load(Ordering::Acquire),
            STATE_CLOSED | STATE_FAILED
        )
    }

    #[getter]
    fn config(&self) -> &str {
        &self.config_toml
    }

    /// Credential-redacted TOML for display and logging.
    ///
    /// `config` remains the unredacted translation output.
    #[getter]
    fn redacted_config(&self) -> &str {
        &self.redacted_config_toml
    }

    #[getter]
    fn peername(&self) -> Option<&str> {
        self.peername.as_deref()
    }

    #[getter]
    fn sockname(&self) -> Option<&str> {
        self.sockname.as_deref().or(self.bound_addr.as_deref())
    }

    #[getter]
    fn extra_info(&self, py: Python<'_>) -> PyResult<Py<PyDict>> {
        let dict = PyDict::new(py);
        dict.set_item("state", self.state())?;
        if let Some(ref addr) = self.bound_addr {
            dict.set_item("bound_addr", addr)?;
        }
        if let Some(ref addr) = self.remote_addr {
            dict.set_item("remote_addr", addr)?;
        }
        if let Some(ref err) = self.error {
            dict.set_item("error", err)?;
        }
        Ok(dict.into())
    }

    fn close(&self, py: Python<'_>) -> PyResult<()> {
        if !begin_close(&self.state) {
            return Ok(());
        }
        let result = py.detach(|| {
            // Acquire the handle lock only inside detach; never wait for it with the GIL held.
            let handle = {
                let mut slot = self
                    .handle
                    .lock()
                    .map_err(|_| "connection handle lock poisoned".to_owned())?;
                slot.take()
            };
            if let Some(handle) = handle {
                handle
                    .shutdown_blocking()
                    .map_err(|error| error.to_string())
            } else {
                Ok(())
            }
        });
        if let Err(error) = result {
            return Err(ConnectionError::new_err(format!("shutdown error: {error}")));
        }
        self.state.store(STATE_CLOSED, Ordering::Release);
        let _ = PY_CONNECTION_LIVE_COUNT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_sub(1));
        Ok(())
    }

    fn wait_closed(&self, py: Python<'_>) -> PyResult<()> {
        let current = self.state.load(Ordering::Acquire);
        if current == STATE_CLOSED || current == STATE_FAILED {
            return Ok(());
        }
        self.close(py)?;
        Ok(())
    }

    fn __enter__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    fn __exit__(
        &self,
        py: Python<'_>,
        _exc_type: &Bound<'_, PyAny>,
        _exc_value: &Bound<'_, PyAny>,
        _traceback: &Bound<'_, PyAny>,
    ) -> PyResult<bool> {
        self.close(py)?;
        Ok(false)
    }

    fn __del__(&self) {
        if !begin_close(&self.state) {
            return;
        }
        eprintln!(
            "Warning: Connection object was not properly closed. Calling close() in __del__."
        );
        // Finalization must not wait for the lifecycle lock; try_lock is non-blocking.
        let handle = match self.handle.try_lock() {
            Ok(mut slot) => slot.take(),
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().take(),
            Err(TryLockError::WouldBlock) => None,
        };
        if let Some(handle) = handle {
            match tokio::runtime::Handle::try_current() {
                Ok(runtime) => {
                    runtime.spawn(async move {
                        if let Err(error) = handle.shutdown().await {
                            eprintln!("shutdown error in __del__: {error}");
                        }
                    });
                }
                Err(error) => {
                    // No runtime available: do not spawn a thread during
                    // interpreter finalization (UB-prone). Drop the handle so
                    // the runtime can reap it; log the deferred shutdown.
                    eprintln!(
                        "could not schedule shutdown in __del__: {error}; \
                         dropping handle to be reaped by runtime"
                    );
                    drop(handle);
                }
            }
        }
        self.state.store(STATE_CLOSED, Ordering::Release);
        // Guard against underflow on double-close paths.
        let _ = PY_CONNECTION_LIVE_COUNT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_sub(1));
    }

    fn __repr__(&self) -> String {
        format!(
            "Connection(state='{}', bound='{}')",
            self.state(),
            self.bound_addr.as_deref().unwrap_or("None")
        )
    }

    #[staticmethod]
    fn connection_stats(py: Python<'_>) -> PyResult<Py<PyDict>> {
        let dict = PyDict::new(py);
        dict.set_item("live", PY_CONNECTION_LIVE_COUNT.load(Ordering::Relaxed))?;
        dict.set_item(
            "total_created",
            PY_CONNECTION_TOTAL_CREATED.load(Ordering::Relaxed),
        )?;
        Ok(dict.into())
    }

    #[staticmethod]
    fn reset_connection_stats() {
        PY_CONNECTION_LIVE_COUNT.store(0, Ordering::Relaxed);
        PY_CONNECTION_TOTAL_CREATED.store(0, Ordering::Relaxed);
    }
}

pub(crate) fn begin_close(state: &AtomicU8) -> bool {
    loop {
        let current = state.load(Ordering::Acquire);
        if current == STATE_CLOSED || current == STATE_FAILED || current == STATE_CLOSING {
            return false;
        }
        match state.compare_exchange(current, STATE_CLOSING, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(_) => continue,
        }
    }
}
