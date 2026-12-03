//! System-proxy bridging: apply/restore the OS proxy from Python.

use std::sync::Mutex;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

#[pyclass]
pub(crate) struct PyAppliedSystemProxy {
    inner: Mutex<Option<eggress_system_proxy::AppliedProxy>>,
}

#[pymethods]
impl PyAppliedSystemProxy {
    fn restore(&self, py: Python<'_>) -> PyResult<()> {
        let outcome = py.detach(|| {
            // Take while detached, then release the guard before restoring OS state.
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| "system proxy lock poisoned")?;
            let applied = inner.take();
            drop(inner);
            Ok::<_, &str>(applied.map(|mut applied| applied.restore()))
        });
        match outcome {
            Err(error) => Err(PyValueError::new_err(error)),
            Ok(Some(Err(error))) => Err(PyValueError::new_err(error)),
            Ok(Some(Ok(()))) | Ok(None) => Ok(()),
        }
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
        self.restore(py)?;
        Ok(false)
    }
}

#[pyfunction]
pub(crate) fn apply_system_proxy(
    py: Python<'_>,
    kind: &str,
    address: &str,
) -> PyResult<PyAppliedSystemProxy> {
    let kind = match kind {
        "http" => eggress_system_proxy::CompatibilityProxyKind::Http,
        "socks5" => eggress_system_proxy::CompatibilityProxyKind::Socks5,
        other => {
            return Err(PyValueError::new_err(format!(
                "unknown proxy kind: {other}"
            )))
        }
    };
    let address = address
        .parse()
        .map_err(|e| PyValueError::new_err(format!("invalid proxy address: {e}")))?;
    let inner = py
        .detach(|| eggress_system_proxy::apply_compatibility_proxy(kind, address))
        .map_err(PyValueError::new_err)?;
    Ok(PyAppliedSystemProxy {
        inner: Mutex::new(Some(inner)),
    })
}
