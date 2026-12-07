//! Native service lifecycle: config, service, and handle classes.

use std::sync::Mutex;
use std::time::Duration;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};

use super::errors::{map_error, EggressError};

#[pyclass]
pub(crate) struct PyEggressConfig {
    pub(crate) inner: eggress_embed::EggressConfig,
}

#[pymethods]
impl PyEggressConfig {
    #[staticmethod]
    fn from_toml(py: Python<'_>, toml_str: &str) -> PyResult<Self> {
        let config = py
            .detach(|| eggress_embed::EggressConfig::from_toml_str(toml_str))
            .map_err(|e| map_error(py, e))?;
        Ok(Self { inner: config })
    }

    #[staticmethod]
    fn from_file(py: Python<'_>, path: &str) -> PyResult<Self> {
        let config = py
            .detach(|| eggress_embed::EggressConfig::from_toml_file(path))
            .map_err(|e| map_error(py, e))?;
        Ok(Self { inner: config })
    }

    fn redacted_toml(&self, py: Python<'_>) -> PyResult<String> {
        py.detach(|| self.inner.to_redacted_toml())
            .map_err(|e| map_error(py, e))
    }
}

#[pyclass]
pub(crate) struct PyEggressService {
    pub(crate) inner: Mutex<Option<eggress_embed::EggressService>>,
}

#[pymethods]
impl PyEggressService {
    #[new]
    fn new(_py: Python<'_>, config: &PyEggressConfig) -> Self {
        Self {
            inner: Mutex::new(Some(eggress_embed::EggressService::new(
                config.inner.clone(),
            ))),
        }
    }

    #[staticmethod]
    fn from_toml(py: Python<'_>, toml_str: &str) -> PyResult<Self> {
        let svc = py
            .detach(|| eggress_embed::EggressService::from_toml_str(toml_str))
            .map_err(|e| map_error(py, e))?;
        Ok(Self {
            inner: Mutex::new(Some(svc)),
        })
    }

    #[staticmethod]
    fn from_file(py: Python<'_>, path: &str) -> PyResult<Self> {
        let svc = py
            .detach(|| eggress_embed::EggressService::from_toml_file(path))
            .map_err(|e| map_error(py, e))?;
        Ok(Self {
            inner: Mutex::new(Some(svc)),
        })
    }

    fn start(&self, py: Python<'_>) -> PyResult<PyEggressHandle> {
        let outcome = py
            .detach(|| {
                // Take only while detached; the helper releases the lock before
                // blocking startup.
                let svc = self.take_service()?;
                Ok::<_, ()>(svc.map(eggress_embed::EggressService::start_blocking))
            })
            .map_err(|_| EggressError::new_err("service lock poisoned"))?;
        let handle = outcome
            .ok_or_else(|| EggressError::new_err("service already started"))?
            .map_err(|e| map_error(py, e))?;
        Ok(PyEggressHandle {
            inner: Mutex::new(Some(handle)),
        })
    }

    /// Start with the compatibility-only runtime hooks parsed from pproxy
    /// arguments. Native Eggress service startup never uses this path.
    ///
    /// Only `--auth` reuse and `--sys` reach the supervisor as typed hooks;
    /// `-d`/`-v` log policy is resolved by the caller via
    /// `default_log_level()`/`init_pproxy_logging` before startup.
    fn start_with_compatibility_options(
        &self,
        py: Python<'_>,
        auth_timeout_seconds: u64,
        system_proxy: bool,
    ) -> PyResult<PyEggressHandle> {
        let hooks = eggress_runtime::CompatibilityRuntimeHooks::from_facade(
            Duration::from_secs(auth_timeout_seconds),
            system_proxy,
            eggress_runtime::ssh_insecure_acknowledged(),
        );
        let outcome = py
            .detach(|| {
                // Take only while detached; the helper releases the lock before
                // blocking startup.
                let svc = self.take_service()?;
                Ok::<_, ()>(svc.map(|svc| svc.start_blocking_with_compatibility_hooks(hooks)))
            })
            .map_err(|_| EggressError::new_err("service lock poisoned"))?;
        let handle = outcome
            .ok_or_else(|| EggressError::new_err("service already started"))?
            .map_err(|e| map_error(py, e))?;
        Ok(PyEggressHandle {
            inner: Mutex::new(Some(handle)),
        })
    }
}

/// Plain `impl`, deliberately outside the `#[pymethods]` block above so this
/// stays a Rust-only helper instead of a Python method.
impl PyEggressService {
    /// Lock and take the service out of its slot.
    ///
    /// Callers run this only inside `py.detach`, and the guard is dropped
    /// before the caller blocks on startup. `Err(())` means the mutex was
    /// poisoned; `Ok(None)` means another caller already took the service.
    fn take_service(&self) -> Result<Option<eggress_embed::EggressService>, ()> {
        let mut inner = self.inner.lock().map_err(|_| ())?;
        let svc = inner.take();
        drop(inner);
        Ok(svc)
    }
}

#[pyclass]
pub(crate) struct PyEggressHandle {
    pub(crate) inner: Mutex<Option<eggress_embed::EggressHandle>>,
}

#[pymethods]
impl PyEggressHandle {
    fn bound_addresses(&self, py: Python<'_>) -> PyResult<Py<PyDict>> {
        let addrs = py
            .detach(|| {
                // Acquire only inside detach; never wait for this lock with the GIL held.
                let inner = self.inner.lock().map_err(|_| ())?;
                Ok::<_, ()>(
                    inner
                        .as_ref()
                        .map(eggress_embed::EggressHandle::bound_addresses),
                )
            })
            .map_err(|_| EggressError::new_err("handle lock poisoned"))?
            .ok_or_else(|| EggressError::new_err("handle consumed"))?;
        let dict = PyDict::new(py);
        for la in &addrs.listeners {
            dict.set_item(&la.name, la.addr.to_string())?;
        }
        if let Some(admin) = addrs.admin {
            dict.set_item("_admin", admin.to_string())?;
        }
        Ok(dict.into())
    }

    fn status(&self, py: Python<'_>) -> PyResult<Py<PyDict>> {
        let st = py
            .detach(|| {
                // Acquire only inside detach; never wait for this lock with the GIL held.
                let inner = self.inner.lock().map_err(|_| ())?;
                Ok::<_, ()>(inner.as_ref().map(eggress_embed::EggressHandle::status))
            })
            .map_err(|_| EggressError::new_err("handle lock poisoned"))?
            .ok_or_else(|| EggressError::new_err("handle consumed"))?;
        let dict = PyDict::new(py);
        dict.set_item("generation", st.generation)?;
        dict.set_item("readiness", st.readiness)?;
        dict.set_item("active_connections", st.active_connections)?;
        dict.set_item("uptime_secs", st.uptime_secs)?;
        dict.set_item("listener_count", st.listener_count)?;
        dict.set_item("udp_associations_active", st.udp_associations_active)?;
        dict.set_item("upstream_count", st.upstream_count)?;
        let py_listeners = PyList::empty(py);
        for ls in &st.listeners {
            let ldict = PyDict::new(py);
            ldict.set_item("name", &ls.name)?;
            ldict.set_item("bind", &ls.bind)?;
            ldict.set_item("local_addr", ls.local_addr.to_string())?;
            ldict.set_item("protocols", &ls.protocols)?;
            ldict.set_item("udp_enabled", ls.udp_enabled)?;
            py_listeners.append(ldict)?;
        }
        dict.set_item("listeners", py_listeners)?;
        Ok(dict.into())
    }

    fn metrics_text(&self, py: Python<'_>) -> PyResult<String> {
        let result = py
            .detach(|| {
                // Acquire only inside detach; never wait for this lock with the GIL held.
                let inner = self.inner.lock().map_err(|_| ())?;
                Ok::<_, ()>(
                    inner
                        .as_ref()
                        .map(eggress_embed::EggressHandle::metrics_text),
                )
            })
            .map_err(|_| EggressError::new_err("handle lock poisoned"))?;
        result
            .ok_or_else(|| EggressError::new_err("handle consumed"))?
            .map_err(|e| map_error(py, e))
    }

    fn reload_toml(&self, py: Python<'_>, toml_str: &str) -> PyResult<Py<PyDict>> {
        let outcome = py
            .detach(|| {
                // Acquire only inside detach; never wait for this lock with the GIL held.
                let inner = self.inner.lock().map_err(|_| ())?;
                Ok::<_, ()>(
                    inner
                        .as_ref()
                        .map(|handle| handle.reload_toml_str(toml_str)),
                )
            })
            .map_err(|_| EggressError::new_err("handle lock poisoned"))?
            .ok_or_else(|| EggressError::new_err("handle consumed"))?
            .map_err(|e| map_error(py, e))?;
        let dict = PyDict::new(py);
        match outcome {
            eggress_embed::ReloadOutcome::Applied {
                generation,
                upstreams,
            } => {
                dict.set_item("generation", generation)?;
                dict.set_item("upstreams", upstreams)?;
            }
        }
        Ok(dict.into())
    }

    fn shutdown(&self, py: Python<'_>) -> PyResult<()> {
        let outcome = py
            .detach(|| {
                // Take while detached, then drop the guard before blocking shutdown.
                let mut inner = self.inner.lock().map_err(|_| ())?;
                let handle = inner.take();
                drop(inner);
                Ok::<_, ()>(handle.map(eggress_embed::EggressHandle::shutdown_blocking))
            })
            .map_err(|_| EggressError::new_err("handle lock poisoned"))?;
        if let Some(result) = outcome {
            result.map_err(|e| map_error(py, e))?;
        }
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
        let outcome = py.detach(|| {
            // Take while detached, then drop the guard before blocking shutdown.
            let mut inner = self.inner.lock().map_err(|_| "handle lock poisoned")?;
            let handle = inner.take();
            drop(inner);
            Ok::<_, &str>(handle.map(eggress_embed::EggressHandle::shutdown_blocking))
        });
        match outcome {
            Err(error) => eprintln!("shutdown error in __exit__: {error}"),
            Ok(Some(Err(error))) => eprintln!("shutdown error in __exit__: {error}"),
            Ok(Some(Ok(()))) | Ok(None) => {}
        }
        Ok(false)
    }
}
