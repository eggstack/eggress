//! Listener-free outbound API: connector and stream classes.
//!
//! `PyOutboundConnector` builds chains natively (no TOML round trip) and
//! `PyOutboundStream` bridges async I/O onto the shared runtime with
//! loop-affinity and idempotent close semantics.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyString};
use tokio::io::{split, AsyncReadExt, AsyncWriteExt, ReadHalf};
use tokio::sync::{mpsc, oneshot, watch};

use super::errors::{ConnectionClosedError, ConnectionError};
use super::runtime::outbound_runtime;

/// Python-accessible outbound connector for direct proxy chain connections.
///
/// This wraps the Rust `OutboundConnector` and provides a Python interface
/// for making outbound TCP connections through a configured proxy chain
/// without starting a listener service.
///
/// The returned stream owns the Tokio runtime needed by the Rust transport,
/// so it remains usable after the connector is dropped. Blocking methods
/// release the Python GIL while they wait for network I/O.
#[pyclass]
pub(crate) struct PyOutboundConnector {
    inner: eggress_embed::outbound::OutboundConnector,
}

enum WriteCommand {
    Data(Vec<u8>),
    Barrier(oneshot::Sender<Result<(), String>>),
    Eof(oneshot::Sender<Result<(), String>>),
}

struct WritePumpStatus {
    terminal_error: Option<String>,
    closed: bool,
    eof: bool,
}

/// Private write-pump failure without any PyO3 dependency.
///
/// The deterministic gated-transport tests exercise the `*_impl` helpers
/// through this type so `cargo test -p eggress-python` links without
/// libpython (the `extension-module` feature disables libpython linking and
/// the linker garbage-collects the PyO3-only wrappers when tests never call
/// them). Production maps each variant to its established exception class
/// with the exact pre-existing message.
#[derive(Debug, PartialEq, Eq)]
enum PumpError {
    Closed(String),
    Failed(String),
}

impl PumpError {
    fn into_pyerr(self) -> PyErr {
        match self {
            PumpError::Closed(message) => ConnectionClosedError::new_err(message),
            PumpError::Failed(message) => ConnectionError::new_err(message),
        }
    }
}

struct WritePump {
    sender: Mutex<Option<mpsc::Sender<WriteCommand>>>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    status: Arc<Mutex<WritePumpStatus>>,
    submit_lock: Mutex<()>,
}

impl WritePump {
    fn new(
        runtime: &tokio::runtime::Runtime,
        stream: eggress_core::BoxStream,
    ) -> (ReadHalf<eggress_core::BoxStream>, Self) {
        let (read_half, mut write_half) = split(stream);
        // Bounded queue applies backpressure: a fast Python producer against a
        // slow socket gets `write buffer full` instead of unbounded growth.
        // `std::Mutex` guards below are never held across `.await`; the async
        // pump copies the payload/sender out of the critical section first.
        let (sender, mut receiver) = mpsc::channel::<WriteCommand>(1024);
        let status = Arc::new(Mutex::new(WritePumpStatus {
            terminal_error: None,
            closed: false,
            eof: false,
        }));
        let task_status = Arc::clone(&status);
        let task = runtime.spawn(async move {
            while let Some(command) = receiver.recv().await {
                match command {
                    WriteCommand::Data(data) => {
                        if let Err(error) = write_half.write_all(&data).await {
                            let message = bounded_error(error.to_string());
                            if let Ok(mut state) = task_status.lock() {
                                state.terminal_error = Some(message.clone());
                                state.closed = true;
                            }
                            while let Ok(command) = receiver.try_recv() {
                                match command {
                                    WriteCommand::Barrier(waiter) | WriteCommand::Eof(waiter) => {
                                        let _ = waiter.send(Err(message.clone()));
                                    }
                                    WriteCommand::Data(_) => {}
                                }
                            }
                            break;
                        }
                    }
                    WriteCommand::Barrier(waiter) => {
                        let result = task_status
                            .lock()
                            .ok()
                            .and_then(|state| state.terminal_error.clone())
                            .map_or(Ok(()), Err);
                        let _ = waiter.send(result);
                    }
                    WriteCommand::Eof(waiter) => {
                        let prior_error = task_status
                            .lock()
                            .ok()
                            .and_then(|state| state.terminal_error.clone());
                        let result = if let Some(error) = prior_error {
                            Err(error)
                        } else {
                            match write_half.shutdown().await {
                                Ok(()) => {
                                    if let Ok(mut state) = task_status.lock() {
                                        state.eof = true;
                                    }
                                    Ok(())
                                }
                                Err(error) => {
                                    let message = bounded_error(error.to_string());
                                    if let Ok(mut state) = task_status.lock() {
                                        state.terminal_error = Some(message.clone());
                                        state.closed = true;
                                    }
                                    Err(message)
                                }
                            }
                        };
                        let _ = waiter.send(result);
                    }
                }
            }
        });
        (
            read_half,
            Self {
                sender: Mutex::new(Some(sender)),
                task: Mutex::new(Some(task)),
                status,
                submit_lock: Mutex::new(()),
            },
        )
    }

    fn submit(&self, data: &[u8]) -> PyResult<usize> {
        self.submit_impl(data).map_err(PumpError::into_pyerr)
    }

    /// Queue-only enqueue without waiting for transport completion.
    ///
    /// Private Rust detail (no PyO3): the async adapter's `_submit_write`
    /// path and the synchronous `submit_and_wait_impl` both build on this.
    /// The deterministic gated test exercises exactly this helper.
    fn submit_impl(&self, data: &[u8]) -> Result<usize, PumpError> {
        let _submit_guard = self
            .submit_lock
            .lock()
            .map_err(|_| PumpError::Failed("outbound write lock poisoned".to_string()))?;
        let sender = {
            let state = self
                .status
                .lock()
                .map_err(|_| PumpError::Failed("outbound write state poisoned".to_string()))?;
            if let Some(error) = &state.terminal_error {
                return Err(PumpError::Failed(format!("write failed: {error}")));
            }
            if state.closed || state.eof {
                return Err(PumpError::Closed("outbound stream is closed".to_string()));
            }
            self.sender
                .lock()
                .map_err(|_| PumpError::Failed("outbound write lock poisoned".to_string()))?
                .clone()
                .ok_or_else(|| PumpError::Closed("outbound stream is closed".to_string()))?
        };
        let len = data.len();
        if let Err(e) = sender.try_send(WriteCommand::Data(data.to_vec())) {
            use tokio::sync::mpsc::error::TrySendError;
            match e {
                TrySendError::Full(_) => {
                    return Err(PumpError::Failed(
                        "write failed: write buffer full".to_string(),
                    ));
                }
                TrySendError::Closed(_) => {
                    if let Ok(mut state) = self.status.lock() {
                        state.terminal_error = Some("write pump stopped".to_string());
                        state.closed = true;
                    }
                    return Err(PumpError::Failed(
                        "write failed: write pump stopped".to_string(),
                    ));
                }
            }
        }
        Ok(len)
    }

    fn submit_and_wait(&self, runtime: &tokio::runtime::Runtime, data: &[u8]) -> PyResult<usize> {
        self.submit_and_wait_impl(runtime, data)
            .map_err(PumpError::into_pyerr)
    }

    /// Synchronous completion semantics: enqueue, then wait for the
    /// ordered transport write to complete. Native `PyOutboundStream.write()`
    /// delegates (through `submit_and_wait`) to exactly this helper; the async
    /// adapter uses queue-only `submit_impl()` instead. Private Rust detail,
    /// never exposed via PyO3.
    fn submit_and_wait_impl(
        &self,
        runtime: &tokio::runtime::Runtime,
        data: &[u8],
    ) -> Result<usize, PumpError> {
        let len = self.submit_impl(data)?;
        self.barrier_impl(runtime, false)?;
        Ok(len)
    }

    fn barrier(&self, runtime: &tokio::runtime::Runtime, eof: bool) -> PyResult<()> {
        self.barrier_impl(runtime, eof)
            .map_err(PumpError::into_pyerr)
    }

    /// Ordered completion barrier for writes submitted before the call.
    /// Private Rust detail (no PyO3); the deterministic gated test exercises
    /// exactly this helper for the queue-only async path.
    fn barrier_impl(&self, runtime: &tokio::runtime::Runtime, eof: bool) -> Result<(), PumpError> {
        let _submit_guard = self
            .submit_lock
            .lock()
            .map_err(|_| PumpError::Failed("outbound write lock poisoned".to_string()))?;
        let (waiter, receiver) = oneshot::channel();
        {
            let state = self
                .status
                .lock()
                .map_err(|_| PumpError::Failed("outbound write state poisoned".to_string()))?;
            if let Some(error) = &state.terminal_error {
                return Err(PumpError::Failed(format!(
                    "{} failed: {error}",
                    if eof { "write_eof" } else { "drain" }
                )));
            }
            if state.closed {
                return Err(PumpError::Closed("outbound stream is closed".to_string()));
            }
            if eof && state.eof {
                return Ok(());
            }
            let sender = self
                .sender
                .lock()
                .map_err(|_| PumpError::Failed("outbound write lock poisoned".to_string()))?
                .clone()
                .ok_or_else(|| PumpError::Closed("outbound stream is closed".to_string()))?;
            let command = if eof {
                WriteCommand::Eof(waiter)
            } else {
                WriteCommand::Barrier(waiter)
            };
            if let Err(error) = sender.try_send(command) {
                use tokio::sync::mpsc::error::TrySendError;
                let operation = if eof { "write_eof" } else { "drain" };
                return match error {
                    TrySendError::Full(_) => Err(PumpError::Failed(format!(
                        "{operation} failed: write buffer full"
                    ))),
                    TrySendError::Closed(_) => {
                        if let Ok(mut state) = self.status.lock() {
                            state.terminal_error = Some("write pump stopped".to_string());
                            state.closed = true;
                        }
                        Err(PumpError::Failed(format!(
                            "{operation} failed: write pump stopped"
                        )))
                    }
                };
            }
        }
        let result = runtime.block_on(receiver);
        match result {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(PumpError::Failed(format!(
                "{} failed: {error}",
                if eof { "write_eof" } else { "drain" }
            ))),
            Err(_) => Err(PumpError::Failed(format!(
                "{} failed: write pump stopped",
                if eof { "write_eof" } else { "drain" }
            ))),
        }
    }

    fn close_impl(&self) -> Result<(), ()> {
        if let Ok(mut state) = self.status.lock() {
            state.closed = true;
        } else {
            return Err(());
        }
        if let Ok(mut sender) = self.sender.lock() {
            sender.take();
        }
        if let Ok(task) = self.task.lock() {
            if let Some(task) = task.as_ref() {
                task.abort();
            }
        }
        Ok(())
    }

    fn wait_closed(&self, runtime: &tokio::runtime::Runtime) -> PyResult<()> {
        let task = self
            .task
            .lock()
            .map_err(|_| ConnectionError::new_err("outbound write lock poisoned"))?
            .take();
        if let Some(task) = task {
            let _ = runtime.block_on(task);
        }
        Ok(())
    }
}

impl Drop for WritePump {
    fn drop(&mut self) {
        if let Ok(mut state) = self.status.lock() {
            state.closed = true;
        }
        if let Ok(mut sender) = self.sender.lock() {
            sender.take();
        }
        if let Ok(mut task) = self.task.lock() {
            if let Some(task) = task.take() {
                task.abort();
            }
        }
    }
}

fn bounded_error(message: String) -> String {
    const MAX_ERROR_LEN: usize = 512;
    if message.len() <= MAX_ERROR_LEN {
        message
    } else {
        let mut bounded: String = message.chars().take(MAX_ERROR_LEN - 1).collect();
        bounded.push('…');
        bounded
    }
}

/// A connected native outbound stream.
///
/// This deliberately exposes a small socket/asyncio-stream compatible surface
/// instead of a file descriptor. Advanced transports (TLS, WebSocket, H2,
/// and multi-hop chains) do not necessarily have a meaningful OS socket after
/// the first hop. `recv`/`sendall` aliases are provided for pproxy programs;
/// `read`/`write` are the canonical APIs.
#[pyclass]
pub(crate) struct PyOutboundStream {
    runtime: Arc<tokio::runtime::Runtime>,
    // This slot is held only while taking or returning the read half, never
    // across detach or an await. Keep the GIL-free read gate separate.
    read_state: Mutex<Option<ReadHalf<eggress_core::BoxStream>>>,
    read_gate: tokio::sync::Mutex<()>,
    closed_tx: watch::Sender<bool>,
    write_pump: WritePump,
    peer_addr: Option<String>,
    local_addr: Option<String>,
    hop_count: usize,
}

#[derive(Clone, Copy)]
enum ReadOperation {
    Read(Option<usize>),
    ReadExactly(usize),
}

#[derive(Debug)]
enum ReadFailure {
    Closed,
    Io(std::io::Error),
    Poisoned,
}

#[derive(Debug)]
enum CloseFailure {
    ReadPoisoned,
    WritePoisoned,
}

impl ReadFailure {
    fn into_pyerr(self, operation: &str) -> PyErr {
        match self {
            Self::Closed => ConnectionClosedError::new_err("outbound stream is closed"),
            Self::Io(error) => ConnectionError::new_err(format!("{operation} failed: {error}")),
            Self::Poisoned => ConnectionError::new_err("outbound read lock poisoned"),
        }
    }
}

async fn perform_read(
    stream: &mut ReadHalf<eggress_core::BoxStream>,
    operation: ReadOperation,
) -> std::io::Result<Vec<u8>> {
    match operation {
        ReadOperation::Read(Some(len)) => {
            let mut data = vec![0_u8; len];
            let count = stream.read(&mut data).await?;
            data.truncate(count);
            Ok(data)
        }
        ReadOperation::Read(None) => {
            let mut data = Vec::new();
            let mut limited = stream.take(PyOutboundStream::MAX_READ_LEN as u64);
            limited.read_to_end(&mut data).await?;
            Ok(data)
        }
        ReadOperation::ReadExactly(len) => {
            let mut data = vec![0_u8; len];
            stream.read_exact(&mut data).await?;
            Ok(data)
        }
    }
}

impl PyOutboundStream {
    /// Called only after the binding has detached from Python. The async gate
    /// serializes readers without making a contending Python thread wait on a
    /// std mutex while attached.
    fn read_impl(&self, operation: ReadOperation) -> Result<Vec<u8>, ReadFailure> {
        self.runtime.block_on(async {
            let _read_guard = self.read_gate.lock().await;
            let mut closed = self.closed_tx.subscribe();
            if *closed.borrow() {
                return Err(ReadFailure::Closed);
            }

            // Take ownership under a short critical section, then release the
            // std guard before awaiting transport I/O or observing close.
            let mut stream = self
                .read_state
                .lock()
                .map_err(|_| ReadFailure::Poisoned)?
                .take()
                .ok_or(ReadFailure::Closed)?;

            let result = tokio::select! {
                biased;
                _ = closed.changed() => Err(ReadFailure::Closed),
                result = perform_read(&mut stream, operation) => {
                    result.map_err(ReadFailure::Io)
                }
            };

            if *closed.borrow() {
                return Err(ReadFailure::Closed);
            }
            let mut slot = self.read_state.lock().map_err(|_| ReadFailure::Poisoned)?;
            if *closed.borrow() {
                return Err(ReadFailure::Closed);
            }
            *slot = Some(stream);
            result
        })
    }

    /// Set the cancellation signal before touching the read slot, so a
    /// pending read is woken even while its half is taken out of the slot.
    fn close_impl(&self) -> Result<(), CloseFailure> {
        self.closed_tx.send_replace(true);
        self.read_state
            .lock()
            .map_err(|_| CloseFailure::ReadPoisoned)?
            .take();
        self.write_pump
            .close_impl()
            .map_err(|_| CloseFailure::WritePoisoned)?;
        Ok(())
    }

    fn write_blocking(&self, py: Python<'_>, data: &[u8]) -> PyResult<usize> {
        // Delegate to the exact synchronous-completion helper exercised by the
        // deterministic gated-transport tests. The owned copy keeps the borrow
        // valid across GIL release; `submit()` copies again into the queue.
        let owned = data.to_vec();
        let runtime = self.runtime.clone();
        py.detach(|| self.write_pump.submit_and_wait(&runtime, &owned))
    }

    fn closed_inner(&self) -> bool {
        self.write_pump
            .status
            .lock()
            .map(|state| state.closed || state.terminal_error.is_some())
            .unwrap_or(true)
    }

    fn close_inner(&self) -> PyResult<()> {
        self.close_impl().map_err(|failure| match failure {
            CloseFailure::ReadPoisoned => ConnectionError::new_err("outbound read lock poisoned"),
            CloseFailure::WritePoisoned => {
                ConnectionError::new_err("outbound write state poisoned")
            }
        })
    }
}

impl Drop for PyOutboundStream {
    fn drop(&mut self) {
        // The write pump aborts its Tokio task without waiting. Dropping the
        // read half likewise never blocks interpreter finalization.
        if let Ok(mut state) = self.read_state.try_lock() {
            state.take();
        }
    }
}

#[pymethods]
impl PyOutboundStream {
    #[getter]
    fn closed(&self) -> bool {
        self.closed_inner()
    }

    fn is_closing(&self) -> bool {
        self.closed_inner()
    }

    #[getter]
    fn peername(&self) -> Option<&str> {
        self.peer_addr.as_deref()
    }

    #[getter]
    fn sockname(&self) -> Option<&str> {
        self.local_addr.as_deref()
    }

    fn get_extra_info(
        &self,
        py: Python<'_>,
        name: &str,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        match name {
            "peername" => match self.peer_addr.as_ref() {
                Some(value) => Ok(PyString::new(py, value).into_any().unbind()),
                None => Ok(default.unwrap_or_else(|| py.None())),
            },
            "sockname" => match self.local_addr.as_ref() {
                Some(value) => Ok(PyString::new(py, value).into_any().unbind()),
                None => Ok(default.unwrap_or_else(|| py.None())),
            },
            "hop_count" => {
                let hop_count = self.hop_count.to_string();
                Ok(PyString::new(py, &hop_count).into_any().unbind())
            }
            _ => Ok(default.unwrap_or_else(|| py.None())),
        }
    }

    const MAX_READ_LEN: usize = 16 * 1024 * 1024;

    fn read(&self, py: Python<'_>, n: i64) -> PyResult<Vec<u8>> {
        if n < -1 {
            return Err(PyValueError::new_err(
                "read length must be -1 or non-negative",
            ));
        }
        let len = if n == -1 {
            None
        } else {
            let len = usize::try_from(n).map_err(|_| {
                PyValueError::new_err(format!(
                    "read length does not fit in usize on this platform (n={n})"
                ))
            })?;
            if len > Self::MAX_READ_LEN {
                return Err(PyValueError::new_err(format!(
                    "read length {len} exceeds maximum {}",
                    Self::MAX_READ_LEN
                )));
            }
            Some(len)
        };
        py.detach(|| self.read_impl(ReadOperation::Read(len)))
            .map_err(|failure| failure.into_pyerr("read"))
    }

    fn readexactly(&self, py: Python<'_>, n: usize) -> PyResult<Vec<u8>> {
        if n > Self::MAX_READ_LEN {
            return Err(PyValueError::new_err(format!(
                "readexactly length {n} exceeds maximum {}",
                Self::MAX_READ_LEN
            )));
        }
        py.detach(|| self.read_impl(ReadOperation::ReadExactly(n)))
            .map_err(|failure| failure.into_pyerr("readexactly"))
    }

    fn write(&self, py: Python<'_>, data: &[u8]) -> PyResult<usize> {
        self.write_blocking(py, data)
    }

    #[pyo3(name = "_submit_write")]
    fn submit_write(&self, data: &[u8]) -> PyResult<usize> {
        self.write_pump.submit(data)
    }

    fn sendall(&self, py: Python<'_>, data: &[u8]) -> PyResult<()> {
        self.write_blocking(py, data).map(|_| ())
    }

    fn drain(&self, py: Python<'_>) -> PyResult<()> {
        let runtime = self.runtime.clone();
        py.detach(|| self.write_pump.barrier(&runtime, false))
    }

    fn write_eof(&self, py: Python<'_>) -> PyResult<()> {
        let runtime = self.runtime.clone();
        py.detach(|| self.write_pump.barrier(&runtime, true))
    }

    fn close(&self) -> PyResult<()> {
        self.close_inner()
    }

    fn wait_closed(&self, py: Python<'_>) -> PyResult<()> {
        self.close_inner()?;
        let runtime = self.runtime.clone();
        py.detach(|| self.write_pump.wait_closed(&runtime))
    }

    fn __enter__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    fn __exit__(
        &self,
        _py: Python<'_>,
        _exc_type: &Bound<'_, PyAny>,
        _exc_value: &Bound<'_, PyAny>,
        _traceback: &Bound<'_, PyAny>,
    ) -> PyResult<bool> {
        self.close()?;
        Ok(false)
    }

    fn __del__(&self) {
        if !self.closed_inner() {
            eprintln!("Warning: outbound stream was not explicitly closed; cleaning up");
            let _ = self.close();
        }
    }

    fn __repr__(&self) -> String {
        format!(
            "OutboundStream(peername={:?}, hop_count={}, closed={})",
            self.peer_addr,
            self.hop_count,
            self.closed_inner()
        )
    }
}

#[pymethods]
impl PyOutboundConnector {
    /// Create a connector from a pproxy-style URI string.
    #[staticmethod]
    fn from_pproxy_uri(uri: &str) -> PyResult<Self> {
        let inner = eggress_embed::outbound::OutboundConnector::from_pproxy_uri(uri)
            .map_err(|e| ConnectionError::new_err(format!("failed to create connector: {e}")))?;
        Ok(Self { inner })
    }

    /// Create a connector from a TOML config string.
    #[staticmethod]
    fn from_toml(config_toml: &str) -> PyResult<Self> {
        let inner = eggress_embed::outbound::OutboundConnector::from_toml(config_toml)
            .map_err(|e| ConnectionError::new_err(format!("failed to create connector: {e}")))?;
        Ok(Self { inner })
    }

    /// Validate that a TOML config is usable for outbound connections.
    ///
    /// Returns the number of hops in the first upstream's chain.
    #[staticmethod]
    fn validate_config(config_toml: &str) -> PyResult<usize> {
        eggress_embed::outbound::OutboundConnector::validate_outbound_config(config_toml)
            .map_err(|e| ConnectionError::new_err(format!("config validation failed: {e}")))
    }

    /// Get the number of upstreams configured.
    fn upstream_count(&self) -> usize {
        self.inner.upstream_count()
    }

    /// Open a native outbound TCP stream. No local listener is created.
    #[pyo3(signature = (host, port, timeout=None))]
    fn connect_tcp(
        &self,
        py: Python<'_>,
        host: &str,
        port: u16,
        timeout: Option<f64>,
    ) -> PyResult<PyOutboundStream> {
        if host.is_empty() {
            return Err(PyValueError::new_err("host must not be empty"));
        }
        let timeout = timeout
            .map(|seconds| {
                if !seconds.is_finite() || seconds <= 0.0 {
                    Err(PyValueError::new_err("timeout must be finite and positive"))
                } else {
                    Ok(Duration::from_secs_f64(seconds))
                }
            })
            .transpose()?;
        let runtime = outbound_runtime().map_err(ConnectionError::new_err)?;
        let inner = &self.inner;
        let result = py.detach(|| {
            runtime.block_on(async {
                match timeout {
                    Some(timeout) => inner.connect_tcp_timeout(host, port, timeout).await,
                    None => inner.connect_tcp(host, port).await,
                }
            })
        });
        let (stream, info) = result
            .map_err(|e| ConnectionError::new_err(format!("outbound connect failed: {e}")))?;
        let (read_state, write_pump) = WritePump::new(&runtime, stream);
        let (closed_tx, _closed_rx) = watch::channel(false);
        Ok(PyOutboundStream {
            runtime,
            read_state: Mutex::new(Some(read_state)),
            read_gate: tokio::sync::Mutex::new(()),
            closed_tx,
            write_pump,
            peer_addr: info.peer_addr.map(|addr| addr.to_string()),
            local_addr: info.local_addr.map(|addr| addr.to_string()),
            hop_count: info.hop_count,
        })
    }

    /// Get connection metadata for a target host:port.
    ///
    /// Resolves the first hop endpoint and returns metadata about the
    /// configured chain without actually connecting.
    fn preview_connect(&self, py: Python<'_>, host: &str, port: u16) -> PyResult<Py<PyDict>> {
        let dict = PyDict::new(py);
        dict.set_item("target_host", host)?;
        dict.set_item("target_port", port)?;
        dict.set_item("hop_count", self.inner.hop_count())?;
        Ok(dict.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::task::{Context, Poll, Waker};
    use std::time::Duration;
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    /// Deterministic gate-controlled transport for write-completion proofs.
    ///
    /// The first `poll_write` attempt signals `write_polled`. While the gate is
    /// closed, `poll_write` stores the task waker through the normal waker path
    /// and returns `Poll::Pending`. After the gate opens, the pending write is
    /// allowed to complete. Satisfies the same `eggress_core::BoxStream` trait
    /// boundary used in production; production code has no special-casing.
    struct GatedState {
        gate_open: AtomicBool,
        signaled: AtomicBool,
        polled_count: AtomicUsize,
        write_polled_tx: Mutex<Option<mpsc::Sender<()>>>,
        waker: Mutex<Option<Waker>>,
        written: Mutex<Vec<u8>>,
    }

    struct GatedTransport {
        state: Arc<GatedState>,
    }

    impl GatedTransport {
        fn new() -> (Self, Arc<GatedState>, mpsc::Receiver<()>) {
            let (tx, rx) = mpsc::channel();
            let state = Arc::new(GatedState {
                gate_open: AtomicBool::new(false),
                signaled: AtomicBool::new(false),
                polled_count: AtomicUsize::new(0),
                write_polled_tx: Mutex::new(Some(tx)),
                waker: Mutex::new(None),
                written: Mutex::new(Vec::new()),
            });
            (
                Self {
                    state: Arc::clone(&state),
                },
                state,
                rx,
            )
        }
    }

    impl GatedState {
        fn open_gate(&self) {
            self.gate_open.store(true, Ordering::SeqCst);
            let waker = self.waker.lock().ok().and_then(|mut slot| slot.take());
            if let Some(waker) = waker {
                waker.wake();
            }
        }
    }

    impl AsyncRead for GatedTransport {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            // Write-completion tests never read; harmless EOF-style readiness.
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncWrite for GatedTransport {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            self.state.polled_count.fetch_add(1, Ordering::SeqCst);
            if !self.state.signaled.swap(true, Ordering::SeqCst) {
                let sender = self
                    .state
                    .write_polled_tx
                    .lock()
                    .ok()
                    .and_then(|mut slot| slot.take());
                if let Some(tx) = sender {
                    let _ = tx.send(());
                }
            }
            if self.state.gate_open.load(Ordering::SeqCst) {
                if let Ok(mut written) = self.state.written.lock() {
                    written.extend_from_slice(buf);
                }
                Poll::Ready(Ok(buf.len()))
            } else {
                if let Ok(mut slot) = self.state.waker.lock() {
                    *slot = Some(cx.waker().clone());
                }
                Poll::Pending
            }
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("test runtime builds")
    }

    fn gated_pump(
        runtime: &tokio::runtime::Runtime,
    ) -> (WritePump, Arc<GatedState>, mpsc::Receiver<()>) {
        let (transport, state, polled) = GatedTransport::new();
        let boxed: eggress_core::BoxStream = Box::new(transport);
        let (_read_half, pump) = WritePump::new(runtime, boxed);
        (pump, state, polled)
    }

    #[test]
    fn native_sync_write_waits_for_transport_completion() {
        let runtime = Arc::new(test_runtime());
        let (pump, gate, polled) = gated_pump(&runtime);
        let pump = Arc::new(pump);
        let (done_tx, done_rx) = mpsc::channel();

        let pump_for_thread = Arc::clone(&pump);
        let runtime_for_thread = Arc::clone(&runtime);
        std::thread::spawn(move || {
            // PyO3-free helper: native `write()` delegates through
            // `submit_and_wait` to exactly this `submit_and_wait_impl`.
            let result = pump_for_thread.submit_and_wait_impl(&runtime_for_thread, b"sync-bytes");
            let _ = done_tx.send(result.map(|len| len.to_string()));
        });

        // Deterministic sync point: the pump has reached transport poll_write.
        polled
            .recv_timeout(Duration::from_secs(5))
            .expect("transport poll_write must be reached");
        assert!(gate.polled_count.load(Ordering::SeqCst) >= 1);

        // While the gate stays closed, the synchronous completion result must
        // not be delivered. The short timeout is only a harness safety bound
        // after the poll_write sync point above.
        assert!(
            done_rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "sync write returned before transport completion"
        );

        gate.open_gate();
        let completed = done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("sync write must complete after gate opens");
        assert_eq!(
            completed.expect("sync write succeeds"),
            "sync-bytes".len().to_string()
        );
        assert_eq!(
            *gate.written.lock().expect("written lock"),
            b"sync-bytes".to_vec()
        );
    }

    struct PendingReadState {
        read_polled_tx: Mutex<Option<mpsc::Sender<()>>>,
        read_waker: Mutex<Option<Waker>>,
    }

    struct PendingReadTransport {
        state: Arc<PendingReadState>,
    }

    impl PendingReadTransport {
        fn new() -> (Self, Arc<PendingReadState>, mpsc::Receiver<()>) {
            let (tx, rx) = mpsc::channel();
            let state = Arc::new(PendingReadState {
                read_polled_tx: Mutex::new(Some(tx)),
                read_waker: Mutex::new(None),
            });
            (
                Self {
                    state: Arc::clone(&state),
                },
                state,
                rx,
            )
        }
    }

    impl AsyncRead for PendingReadTransport {
        fn poll_read(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            _buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if let Ok(mut sender) = self.state.read_polled_tx.lock() {
                if let Some(sender) = sender.take() {
                    let _ = sender.send(());
                }
            }
            if let Ok(mut waker) = self.state.read_waker.lock() {
                *waker = Some(cx.waker().clone());
            }
            Poll::Pending
        }
    }

    impl AsyncWrite for PendingReadTransport {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    fn pending_read_stream(
        runtime: Arc<tokio::runtime::Runtime>,
    ) -> (Arc<PyOutboundStream>, mpsc::Receiver<()>) {
        let (transport, _state, polled) = PendingReadTransport::new();
        let boxed: eggress_core::BoxStream = Box::new(transport);
        let (read_state, write_pump) = WritePump::new(&runtime, boxed);
        let (closed_tx, _closed_rx) = watch::channel(false);
        (
            Arc::new(PyOutboundStream {
                runtime,
                read_state: Mutex::new(Some(read_state)),
                read_gate: tokio::sync::Mutex::new(()),
                closed_tx,
                write_pump,
                peer_addr: None,
                local_addr: None,
                hop_count: 0,
            }),
            polled,
        )
    }

    fn spawn_pending_read(
        stream: Arc<PyOutboundStream>,
    ) -> mpsc::Receiver<Result<Vec<u8>, ReadFailure>> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = stream.read_impl(ReadOperation::Read(Some(1)));
            let _ = tx.send(result);
        });
        rx
    }

    #[test]
    fn close_interrupts_blocked_read() {
        let runtime = Arc::new(test_runtime());
        let (stream, read_polled) = pending_read_stream(runtime);
        let result_rx = spawn_pending_read(Arc::clone(&stream));
        read_polled
            .recv_timeout(Duration::from_secs(2))
            .expect("read transport must be polled before close");

        let close_started = std::time::Instant::now();
        stream.close_impl().expect("close succeeds");
        let close_elapsed = close_started.elapsed();
        assert!(
            close_elapsed < Duration::from_secs(1),
            "close should not wait for peer I/O: {close_elapsed:?}"
        );
        let read_started = std::time::Instant::now();
        let result = result_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("close must interrupt pending read promptly");
        let read_elapsed = read_started.elapsed();
        assert!(matches!(result, Err(ReadFailure::Closed)));
        eprintln!(
            "close_interrupts_blocked_read close={close_elapsed:?} read_unblock={read_elapsed:?}"
        );
    }

    #[test]
    fn close_is_idempotent_under_pending_read() {
        let runtime = Arc::new(test_runtime());
        let (stream, read_polled) = pending_read_stream(runtime);
        let result_rx = spawn_pending_read(Arc::clone(&stream));
        read_polled
            .recv_timeout(Duration::from_secs(2))
            .expect("read transport must be polled before close");

        stream.close_impl().expect("first close succeeds");
        stream.close_impl().expect("second close succeeds");
        let result = result_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("idempotent close must interrupt pending read");
        assert!(matches!(result, Err(ReadFailure::Closed)));
    }

    #[test]
    fn second_reader_observes_close_while_first_is_pending() {
        let runtime = Arc::new(test_runtime());
        let (stream, read_polled) = pending_read_stream(runtime);
        let first_rx = spawn_pending_read(Arc::clone(&stream));
        read_polled
            .recv_timeout(Duration::from_secs(2))
            .expect("first read transport must be polled");

        // This proves the second reader returns the closed error promptly
        // after close, while the first read was transport-pending. The start
        // signal is immediately before its call, so it does not assert exact
        // scheduler placement; the detached Tokio-gate acquisition is also
        // structurally visible in read_impl.
        let (second_started_tx, second_started_rx) = mpsc::channel();
        let (second_result_tx, second_result_rx) = mpsc::channel();
        let second_stream = Arc::clone(&stream);
        std::thread::spawn(move || {
            let _ = second_started_tx.send(());
            let result = second_stream.read_impl(ReadOperation::Read(Some(1)));
            let _ = second_result_tx.send(result);
        });
        second_started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("second reader thread must start");

        stream.close_impl().expect("close succeeds");
        assert!(matches!(
            first_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("first read unblocks"),
            Err(ReadFailure::Closed)
        ));
        assert!(matches!(
            second_result_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("second read observes close promptly"),
            Err(ReadFailure::Closed)
        ));
    }

    #[test]
    fn async_submit_returns_before_transport_completion() {
        let runtime = Arc::new(test_runtime());
        let (pump, gate, polled) = gated_pump(&runtime);
        let pump = Arc::new(pump);

        // Queue-only submission used by private `_submit_write` must return
        // the byte count without opening the transport gate.
        let submitted = pump
            .submit_impl(b"queued-bytes")
            .expect("submit returns len");
        assert_eq!(submitted, b"queued-bytes".len());

        let (barrier_tx, barrier_rx) = mpsc::channel();
        let pump_for_thread = Arc::clone(&pump);
        let runtime_for_thread = Arc::clone(&runtime);
        std::thread::spawn(move || {
            let result = pump_for_thread.barrier_impl(&runtime_for_thread, false);
            let _ = barrier_tx.send(result.is_ok());
        });

        // Wait until the pump has reached transport poll_write, then prove the
        // barrier stays pending while the gate is closed.
        polled
            .recv_timeout(Duration::from_secs(5))
            .expect("transport poll_write must be reached");
        assert!(
            barrier_rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "barrier completed before transport completion"
        );

        gate.open_gate();
        assert!(
            barrier_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("barrier must complete after gate opens"),
            "barrier must succeed after gate opens"
        );
        assert_eq!(
            *gate.written.lock().expect("written lock"),
            b"queued-bytes".to_vec()
        );
    }
}
