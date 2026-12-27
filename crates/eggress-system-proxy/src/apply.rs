use std::fmt;
use std::path::PathBuf;

use crate::command_runner::CommandRunner;
use crate::inspection::{detect_platform, inspect_system_proxy_with_runner, SystemProxySettings};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatibilityProxyKind {
    Http,
    Socks5,
}

/// A structured system command. Programs and arguments are kept separate so
/// that callers can pass them directly to `Command::new(program).args(args)`
/// without relying on shell-style splitting, which would mishandle names
/// containing spaces (e.g. Windows registry keys, macOS network services).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
}

impl Command {
    pub fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
        }
    }
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.program)?;
        for arg in &self.args {
            write!(f, " {arg}")?;
        }
        Ok(())
    }
}

/// Plan for applying system proxy settings.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ApplyPlan {
    /// Platform target.
    pub platform: String,
    /// Network service or scope (e.g., "*Wi-Fi" on macOS).
    pub service: Option<String>,
    /// HTTP proxy to set.
    pub http_proxy: Option<String>,
    /// HTTPS proxy to set.
    pub https_proxy: Option<String>,
    /// SOCKS proxy to set.
    pub socks_proxy: Option<String>,
    /// No-proxy/bypass list.
    pub no_proxy: Option<String>,
    /// Commands that would be executed.
    pub commands: Vec<Command>,
    /// Previous settings captured for rollback.
    pub previous_settings: Option<SystemProxySettings>,
}

/// Rollback state saved before applying proxy changes.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RollbackState {
    /// Timestamp of when the rollback was created.
    pub timestamp: String,
    /// Platform target.
    pub platform: String,
    /// Network service or scope.
    pub service: Option<String>,
    /// Previous HTTP proxy.
    pub http_proxy: Option<String>,
    /// Previous HTTPS proxy.
    pub https_proxy: Option<String>,
    /// Previous SOCKS proxy.
    pub socks_proxy: Option<String>,
    /// Previous no-proxy/bypass list.
    pub no_proxy: Option<String>,
    /// Original ProxyEnable flag on Windows (true = enabled, false = disabled).
    #[serde(default)]
    pub proxy_enabled: Option<bool>,
}

/// In-memory rollback guard for compatibility `--sys`.
pub struct AppliedProxy {
    rollback: Option<RollbackState>,
}

impl AppliedProxy {
    pub fn restore(&mut self) -> Result<(), String> {
        let Some(rollback) = self.rollback.take() else {
            return Ok(());
        };
        let runner = crate::command_runner::RealCommandRunner;
        restore_with_runner(&rollback, &runner)
    }

    pub fn restore_with_runner(&mut self, runner: &dyn CommandRunner) -> Result<(), String> {
        let Some(rollback) = self.rollback.take() else {
            return Ok(());
        };
        restore_with_runner(&rollback, runner)
    }
}

impl Drop for AppliedProxy {
    fn drop(&mut self) {
        // Best-effort restore on drop; explicit `restore()` remains the
        // supported path. Log failures instead of swallowing them silently.
        if self.rollback.is_some() {
            if let Err(e) = self.restore() {
                tracing::warn!("system proxy restore on drop failed: {e}");
            }
        }
    }
}

/// Apply the compatibility system proxy using the platform backend and keep
/// all rollback state in memory. This is deliberately separate from native
/// `eggress system-proxy` inspection and from user-authored configuration.
pub fn apply_compatibility_proxy(
    kind: CompatibilityProxyKind,
    address: std::net::SocketAddr,
) -> Result<AppliedProxy, String> {
    let runner = crate::command_runner::RealCommandRunner;
    apply_compatibility_proxy_with_runner(kind, address, &runner)
}

pub fn apply_compatibility_proxy_with_runner(
    kind: CompatibilityProxyKind,
    address: std::net::SocketAddr,
    runner: &dyn CommandRunner,
) -> Result<AppliedProxy, String> {
    // TOCTOU between inspect and apply is best-effort. Another process
    // may modify proxy settings between inspection and `execute_apply`; the
    // captured rollback reflects inspection-time values, mitigated by the
    // RAII `AppliedProxy` guard. Re-inspecting immediately before execute
    // would narrow the window but not eliminate it.
    let platform = detect_platform();
    let inspection = inspect_system_proxy_with_runner(runner);
    if !inspection.apply_supported {
        return Err(format!(
            "system proxy apply is unavailable on platform '{platform}'"
        ));
    }
    let settings = inspection
        .settings
        .ok_or_else(|| "unable to inspect current system proxy settings".to_string())?;
    let endpoint = address.to_string();
    let (http, https, socks) = match kind {
        CompatibilityProxyKind::Http => (Some(endpoint.clone()), Some(endpoint), None),
        CompatibilityProxyKind::Socks5 => (None, None, Some(endpoint)),
    };
    let plan = plan_apply(
        &platform,
        None,
        http.as_deref(),
        https.as_deref(),
        socks.as_deref(),
        None,
        Some(&settings),
    )?;
    let rollback = create_rollback(&platform, plan.service.as_deref(), &settings);
    apply_plan_with_rollback(&plan, &rollback, runner)?;
    Ok(AppliedProxy {
        rollback: Some(rollback),
    })
}

fn apply_plan_with_rollback(
    plan: &ApplyPlan,
    rollback: &RollbackState,
    runner: &dyn CommandRunner,
) -> Result<(), String> {
    if let Err(error) = execute_apply(plan, runner) {
        let rollback_error = restore_with_runner(rollback, runner).err();
        return Err(match rollback_error {
            Some(rollback_error) => format!("{error}; rollback failed: {rollback_error}"),
            None => error,
        });
    }
    Ok(())
}

fn truncated_stderr(stderr: &[u8]) -> String {
    const MAX_STDERR_CHARS: usize = 256;
    let text = String::from_utf8_lossy(stderr);
    let trimmed = text.trim();
    if trimmed.chars().count() <= MAX_STDERR_CHARS {
        return trimmed.to_string();
    }
    let mut truncated: String = trimmed.chars().take(MAX_STDERR_CHARS).collect();
    truncated.push_str("...");
    truncated
}

fn run_checked(
    runner: &dyn CommandRunner,
    command: &Command,
    failure_prefix: &str,
) -> Result<(), String> {
    let args: Vec<&str> = command.args.iter().map(String::as_str).collect();
    let output = runner
        .run(&command.program, &args)
        .map_err(|error| format!("{failure_prefix} '{command}': {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let status = output.status;
    let stderr = truncated_stderr(&output.stderr);
    let detail = if stderr.is_empty() {
        format!("command exited with {status}")
    } else {
        format!("command exited with {status}: {stderr}")
    };
    Err(format!("{failure_prefix} '{command}': {detail}"))
}

fn restore_with_runner(rollback: &RollbackState, runner: &dyn CommandRunner) -> Result<(), String> {
    for command in generate_revert_commands(rollback) {
        run_checked(runner, &command, "failed to restore")?;
    }
    Ok(())
}

impl RollbackState {
    /// Save rollback state to a JSON file.
    pub fn save(&self, path: &PathBuf) -> Result<(), String> {
        use std::io::Write;

        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("failed to serialize rollback state: {e}"))?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(path)
            .and_then(|mut file| file.write_all(json.as_bytes()))
            .map_err(|e| format!("failed to write rollback file: {e}"))
    }

    /// Load rollback state from a JSON file.
    pub fn load(path: &PathBuf) -> Result<Self, String> {
        let json = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read rollback file: {e}"))?;
        serde_json::from_str(&json).map_err(|e| format!("failed to parse rollback file: {e}"))
    }
}

/// Create an apply plan without executing it (dry-run).
pub fn plan_apply(
    platform: &str,
    service: Option<&str>,
    http_proxy: Option<&str>,
    https_proxy: Option<&str>,
    socks_proxy: Option<&str>,
    no_proxy: Option<&str>,
    current_settings: Option<&SystemProxySettings>,
) -> Result<ApplyPlan, String> {
    let commands = match platform {
        "macos" => {
            let svc = service.unwrap_or("*Wi-Fi");
            crate::backends::macos::generate_macos_apply_commands(
                svc,
                http_proxy,
                https_proxy,
                socks_proxy,
                no_proxy,
            )
        }
        "windows" => crate::backends::windows::generate_windows_apply_commands(
            http_proxy,
            https_proxy,
            socks_proxy,
            no_proxy,
        ),
        "linux" => crate::backends::linux::generate_gnome_apply_commands(
            http_proxy,
            https_proxy,
            socks_proxy,
            no_proxy,
        )?,
        _ => Vec::new(),
    };

    Ok(ApplyPlan {
        platform: platform.to_string(),
        service: service.map(std::string::ToString::to_string),
        http_proxy: http_proxy.map(std::string::ToString::to_string),
        https_proxy: https_proxy.map(std::string::ToString::to_string),
        socks_proxy: socks_proxy.map(std::string::ToString::to_string),
        no_proxy: no_proxy.map(std::string::ToString::to_string),
        commands,
        previous_settings: current_settings.cloned(),
    })
}

/// Create a rollback state from current settings.
pub fn create_rollback(
    platform: &str,
    service: Option<&str>,
    settings: &SystemProxySettings,
) -> RollbackState {
    let proxy_enabled = settings.raw.get("ProxyEnable").map(|v| v == "1");
    RollbackState {
        timestamp: chrono_timestamp(),
        platform: platform.to_string(),
        service: service.map(std::string::ToString::to_string),
        http_proxy: settings.http_proxy.clone(),
        https_proxy: settings.https_proxy.clone(),
        socks_proxy: settings.socks_proxy.clone(),
        no_proxy: settings.no_proxy.clone(),
        proxy_enabled,
    }
}

/// Execute an apply plan using the provided command runner.
pub fn execute_apply(plan: &ApplyPlan, runner: &dyn CommandRunner) -> Result<Vec<Command>, String> {
    let mut executed = Vec::new();
    for cmd in &plan.commands {
        run_checked(runner, cmd, "failed to execute")?;
        executed.push(cmd.clone());
    }
    Ok(executed)
}

/// Generate revert commands from rollback state.
pub fn generate_revert_commands(rollback: &RollbackState) -> Vec<Command> {
    match rollback.platform.as_str() {
        "macos" => {
            let svc = rollback.service.as_deref().unwrap_or("*Wi-Fi");
            let mut commands = crate::backends::macos::generate_macos_disable_commands(svc);
            if let Some(ref http) = rollback.http_proxy {
                if !http.is_empty() {
                    commands.push(Command::new(
                        "networksetup",
                        vec!["-setwebproxy".into(), svc.into(), "on".into()],
                    ));
                    let (host, port) = crate::backends::macos::split_host_port(http);
                    let mut args = vec!["-setwebproxyservers".into(), svc.into(), host];
                    if !port.is_empty() {
                        args.push(port);
                    }
                    commands.push(Command::new("networksetup", args));
                }
            }
            if let Some(ref https) = rollback.https_proxy {
                if !https.is_empty() {
                    commands.push(Command::new(
                        "networksetup",
                        vec!["-setsecurewebproxy".into(), svc.into(), "on".into()],
                    ));
                    let (host, port) = crate::backends::macos::split_host_port(https);
                    let mut args = vec!["-setsecurewebproxyservers".into(), svc.into(), host];
                    if !port.is_empty() {
                        args.push(port);
                    }
                    commands.push(Command::new("networksetup", args));
                }
            }
            if let Some(ref socks) = rollback.socks_proxy {
                if !socks.is_empty() {
                    commands.push(Command::new(
                        "networksetup",
                        vec!["-setsocksfirewallproxy".into(), svc.into(), "on".into()],
                    ));
                    let (host, port) = crate::backends::macos::split_host_port(socks);
                    let mut args = vec!["-setsocksfirewallproxyserver".into(), svc.into(), host];
                    if !port.is_empty() {
                        args.push(port);
                    }
                    commands.push(Command::new("networksetup", args));
                }
            }
            if let Some(ref no_proxy) = rollback.no_proxy {
                if !no_proxy.is_empty() {
                    commands.push(Command::new(
                        "networksetup",
                        vec![
                            "-setwebproxybypassdomains".into(),
                            svc.into(),
                            no_proxy.clone(),
                        ],
                    ));
                }
            }
            commands
        }
        "windows" => {
            let mut commands = crate::backends::windows::generate_windows_disable_commands();
            let mut parts = Vec::new();
            if let Some(ref http) = rollback.http_proxy {
                parts.push(format!("http={http}"));
            }
            if let Some(ref https) = rollback.https_proxy {
                parts.push(format!("https={https}"));
            }
            if let Some(ref socks) = rollback.socks_proxy {
                parts.push(format!("socks={socks}"));
            }
            if !parts.is_empty() {
                let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
                let proxy_value = parts.join(";");
                commands.push(Command::new(
                    "reg",
                    vec![
                        "add".into(),
                        key.into(),
                        "/v".into(),
                        "ProxyServer".into(),
                        "/t".into(),
                        "REG_SZ".into(),
                        "/d".into(),
                        proxy_value,
                        "/f".into(),
                    ],
                ));
                if rollback.proxy_enabled.unwrap_or(true) {
                    commands.push(Command::new(
                        "reg",
                        vec![
                            "add".into(),
                            key.into(),
                            "/v".into(),
                            "ProxyEnable".into(),
                            "/t".into(),
                            "REG_DWORD".into(),
                            "/d".into(),
                            "1".into(),
                            "/f".into(),
                        ],
                    ));
                }
            }
            if let Some(ref no_proxy) = rollback.no_proxy {
                if !no_proxy.is_empty() {
                    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
                    commands.push(Command::new(
                        "reg",
                        vec![
                            "add".into(),
                            key.into(),
                            "/v".into(),
                            "ProxyOverride".into(),
                            "/t".into(),
                            "REG_SZ".into(),
                            "/d".into(),
                            no_proxy.clone(),
                            "/f".into(),
                        ],
                    ));
                }
            }
            commands
        }
        "linux" => {
            let mut commands = crate::backends::linux::generate_gnome_disable_commands();
            let has_any = rollback.http_proxy.is_some()
                || rollback.https_proxy.is_some()
                || rollback.socks_proxy.is_some()
                || rollback.no_proxy.is_some();
            if has_any {
                // Revert must not fail when stored rollback values are stale;
                // fall back to disable-only rather than aborting restore.
                if let Ok(restore) = crate::backends::linux::generate_gnome_apply_commands(
                    rollback.http_proxy.as_deref(),
                    rollback.https_proxy.as_deref(),
                    rollback.socks_proxy.as_deref(),
                    rollback.no_proxy.as_deref(),
                ) {
                    commands.extend(restore);
                }
            }
            commands
        }
        _ => Vec::new(),
    }
}

fn chrono_timestamp() -> String {
    // Nanosecond precision avoids rollback filename collisions within one second.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{now}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::command_runner::MockCommandRunner;
    use std::collections::HashMap;

    #[test]
    fn plan_apply_macos_produces_commands() {
        let plan = plan_apply(
            "macos",
            Some("*Wi-Fi"),
            Some("proxy:8080"),
            Some("proxy:8443"),
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(plan.platform, "macos");
        assert!(plan
            .commands
            .iter()
            .any(|c| c.to_string().contains("networksetup")));
    }

    #[test]
    fn plan_apply_windows_produces_commands() {
        let plan = plan_apply("windows", None, Some("proxy:8080"), None, None, None, None).unwrap();
        assert_eq!(plan.platform, "windows");
        assert!(plan
            .commands
            .iter()
            .any(|c| c.to_string().contains("reg add")));
    }

    #[test]
    fn plan_apply_linux_produces_commands() {
        let plan = plan_apply("linux", None, Some("proxy:8080"), None, None, None, None).unwrap();
        assert_eq!(plan.platform, "linux");
        assert!(plan
            .commands
            .iter()
            .any(|c| c.to_string().contains("gsettings")));
    }

    #[cfg(unix)]
    #[test]
    fn execute_apply_preserves_spaces_in_args() {
        use std::os::unix::process::ExitStatusExt;
        let runner = MockCommandRunner::new().add_always(
            "networksetup",
            Ok(std::process::Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
            }),
        );

        let plan = ApplyPlan {
            platform: "macos".to_string(),
            service: Some("USB 10/100/1000 LAN".to_string()),
            http_proxy: Some("proxy:8080".to_string()),
            https_proxy: None,
            socks_proxy: None,
            no_proxy: None,
            commands: vec![Command::new(
                "networksetup",
                vec![
                    "-setwebproxy".into(),
                    "USB 10/100/1000 LAN".into(),
                    "on".into(),
                ],
            )],
            previous_settings: None,
        };

        let _ = execute_apply(&plan, &runner).unwrap();
        let calls = runner.calls();
        assert_eq!(calls[0].0, "networksetup");
        assert_eq!(
            calls[0].1,
            vec!["-setwebproxy", "USB 10/100/1000 LAN", "on"]
        );
    }

    #[test]
    fn rollback_state_save_and_load() {
        let state = RollbackState {
            timestamp: "12345".to_string(),
            platform: "macos".to_string(),
            service: Some("*Wi-Fi".to_string()),
            http_proxy: Some("old-proxy:8080".to_string()),
            https_proxy: None,
            socks_proxy: None,
            no_proxy: None,
            proxy_enabled: None,
        };

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollback.json");
        state.save(&path).unwrap();

        let loaded = RollbackState::load(&path).unwrap();
        assert_eq!(loaded.platform, "macos");
        assert_eq!(loaded.http_proxy.as_deref(), Some("old-proxy:8080"));
    }

    #[cfg(unix)]
    #[test]
    fn rollback_state_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let state = RollbackState {
            timestamp: "12345".to_string(),
            platform: "linux".to_string(),
            service: None,
            http_proxy: Some("http://user:secret@proxy:8080".to_string()),
            https_proxy: None,
            socks_proxy: None,
            no_proxy: None,
            proxy_enabled: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollback.json");

        state.save(&path).unwrap();

        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn create_rollback_from_settings() {
        let settings = SystemProxySettings {
            source: "test".to_string(),
            http_proxy: Some("http://proxy:8080".to_string()),
            https_proxy: None,
            socks_proxy: None,
            no_proxy: None,
            raw: HashMap::new(),
        };
        let rollback = create_rollback("macos", Some("*Wi-Fi"), &settings);
        assert_eq!(rollback.http_proxy.as_deref(), Some("http://proxy:8080"));
        assert_eq!(rollback.platform, "macos");
    }

    #[cfg(unix)]
    #[test]
    fn execute_apply_reports_nonzero_exit_and_stderr() {
        use std::os::unix::process::ExitStatusExt;
        let runner = MockCommandRunner::new().add_always(
            "networksetup",
            Ok(std::process::Output {
                status: std::process::ExitStatus::from_raw(1 << 8),
                stdout: Vec::new(),
                stderr: b"permission denied\n".to_vec(),
            }),
        );
        let plan = ApplyPlan {
            platform: "macos".to_string(),
            service: Some("*Wi-Fi".to_string()),
            http_proxy: Some("proxy:8080".to_string()),
            https_proxy: None,
            socks_proxy: None,
            no_proxy: None,
            commands: vec![Command::new(
                "networksetup",
                vec!["-setwebproxy".into(), "*Wi-Fi".into(), "on".into()],
            )],
            previous_settings: None,
        };

        let error = execute_apply(&plan, &runner).unwrap_err();
        assert!(
            error.starts_with("failed to execute 'networksetup -setwebproxy *Wi-Fi on'"),
            "{error}"
        );
        assert!(error.contains("exit status: 1"), "{error}");
        assert!(error.contains("permission denied"), "{error}");
        assert_eq!(runner.calls().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn restore_reports_nonzero_exit_with_char_safe_truncated_stderr() {
        use std::os::unix::process::ExitStatusExt;
        let runner = MockCommandRunner::new().add_always(
            "networksetup",
            Ok(std::process::Output {
                status: std::process::ExitStatus::from_raw(1 << 8),
                stdout: Vec::new(),
                stderr: "é".repeat(300).into_bytes(),
            }),
        );
        let rollback = RollbackState {
            timestamp: "12345".to_string(),
            platform: "macos".to_string(),
            service: Some("*Wi-Fi".to_string()),
            http_proxy: None,
            https_proxy: None,
            socks_proxy: None,
            no_proxy: None,
            proxy_enabled: None,
        };

        let error = restore_with_runner(&rollback, &runner).unwrap_err();
        assert!(
            error.starts_with("failed to restore 'networksetup"),
            "{error}"
        );
        assert!(error.contains("exit status: 1"), "{error}");
        assert!(error.contains(&"é".repeat(256)), "{error}");
        assert!(!error.contains(&"é".repeat(257)), "{error}");
        assert!(error.contains("..."), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn apply_failure_attempts_rollback() {
        use std::os::unix::process::ExitStatusExt;
        let failing = || std::process::Output {
            status: std::process::ExitStatus::from_raw(1 << 8),
            stdout: Vec::new(),
            stderr: b"boom\n".to_vec(),
        };
        let succeeding = || std::process::Output {
            status: std::process::ExitStatus::from_raw(0),
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        let plan = ApplyPlan {
            platform: "macos".to_string(),
            service: Some("*Wi-Fi".to_string()),
            http_proxy: Some("proxy:8080".to_string()),
            https_proxy: None,
            socks_proxy: None,
            no_proxy: None,
            commands: vec![Command::new("fake-apply", vec!["x".into()])],
            previous_settings: None,
        };
        let rollback = RollbackState {
            timestamp: "12345".to_string(),
            platform: "macos".to_string(),
            service: Some("*Wi-Fi".to_string()),
            http_proxy: None,
            https_proxy: None,
            socks_proxy: None,
            no_proxy: None,
            proxy_enabled: None,
        };

        let runner = MockCommandRunner::new()
            .add_always("fake-apply", Ok(failing()))
            .add_always("networksetup", Ok(succeeding()));
        let error = apply_plan_with_rollback(&plan, &rollback, &runner).unwrap_err();
        assert!(
            error.contains("failed to execute 'fake-apply x'"),
            "{error}"
        );
        assert!(error.contains("boom"), "{error}");
        assert!(!error.contains("rollback failed"), "{error}");
        let calls = runner.calls();
        assert!(calls.iter().any(|(program, _)| program == "fake-apply"));
        assert!(calls.iter().any(|(program, _)| program == "networksetup"));

        let runner = MockCommandRunner::new()
            .add_always("fake-apply", Ok(failing()))
            .add_always("networksetup", Ok(failing()));
        let error = apply_plan_with_rollback(&plan, &rollback, &runner).unwrap_err();
        assert!(error.contains("rollback failed"), "{error}");
        assert!(error.contains("failed to restore"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn execute_apply_runs_commands() {
        use std::os::unix::process::ExitStatusExt;
        let runner = MockCommandRunner::new().add_always(
            "networksetup",
            Ok(std::process::Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
            }),
        );

        let plan = ApplyPlan {
            platform: "macos".to_string(),
            service: Some("*Wi-Fi".to_string()),
            http_proxy: Some("proxy:8080".to_string()),
            https_proxy: None,
            socks_proxy: None,
            no_proxy: None,
            commands: vec![Command::new(
                "networksetup",
                vec!["-setwebproxy".into(), "*Wi-Fi".into(), "on".into()],
            )],
            previous_settings: None,
        };

        let executed = execute_apply(&plan, &runner).unwrap();
        assert_eq!(executed.len(), 1);
        let calls = runner.calls();
        assert_eq!(calls[0].0, "networksetup");
        assert_eq!(calls[0].1, vec!["-setwebproxy", "*Wi-Fi", "on"]);
    }

    #[test]
    fn revert_commands_macos() {
        let rollback = RollbackState {
            timestamp: "12345".to_string(),
            platform: "macos".to_string(),
            service: Some("*Wi-Fi".to_string()),
            http_proxy: Some("proxy:8080".to_string()),
            https_proxy: None,
            socks_proxy: None,
            no_proxy: None,
            proxy_enabled: None,
        };
        let commands = generate_revert_commands(&rollback);
        assert!(commands.iter().any(|c| c.to_string().contains("off")));
        assert!(commands
            .iter()
            .any(|c| c.to_string().contains("setwebproxy")));
        let restore = commands
            .iter()
            .find(|c| c.args.first().map(String::as_str) == Some("-setwebproxyservers"))
            .expect("restore server command");
        assert_eq!(
            restore.args,
            vec!["-setwebproxyservers", "*Wi-Fi", "proxy", "8080"]
        );
    }

    #[test]
    fn revert_commands_macos_split_ipv6_and_schemeless() {
        let rollback = RollbackState {
            timestamp: "12345".to_string(),
            platform: "macos".to_string(),
            service: Some("*Wi-Fi".to_string()),
            http_proxy: Some("http://[::1]:8080".to_string()),
            https_proxy: Some("proxy.example".to_string()),
            socks_proxy: Some("socks.local:1080".to_string()),
            no_proxy: None,
            proxy_enabled: None,
        };
        let commands = generate_revert_commands(&rollback);
        let find = |flag: &str| {
            commands
                .iter()
                .find(|c| c.args.first().map(String::as_str) == Some(flag))
                .unwrap()
                .args
                .clone()
        };
        assert_eq!(
            find("-setwebproxyservers"),
            vec!["-setwebproxyservers", "*Wi-Fi", "::1", "8080"]
        );
        assert_eq!(
            find("-setsecurewebproxyservers"),
            vec!["-setsecurewebproxyservers", "*Wi-Fi", "proxy.example"]
        );
        assert_eq!(
            find("-setsocksfirewallproxyserver"),
            vec![
                "-setsocksfirewallproxyserver",
                "*Wi-Fi",
                "socks.local",
                "1080"
            ]
        );
    }

    #[test]
    fn revert_commands_restore_no_proxy_on_all_platforms() {
        let macos = RollbackState {
            timestamp: "12345".to_string(),
            platform: "macos".to_string(),
            service: Some("*Wi-Fi".to_string()),
            http_proxy: None,
            https_proxy: None,
            socks_proxy: None,
            no_proxy: Some("localhost,*.local".to_string()),
            proxy_enabled: None,
        };
        let macos_commands = generate_revert_commands(&macos);
        let bypass = macos_commands
            .iter()
            .find(|c| c.args.first().map(String::as_str) == Some("-setwebproxybypassdomains"))
            .expect("macOS no_proxy restore command");
        assert_eq!(
            bypass.args,
            vec!["-setwebproxybypassdomains", "*Wi-Fi", "localhost,*.local"]
        );

        let windows = RollbackState {
            timestamp: "12345".to_string(),
            platform: "windows".to_string(),
            service: None,
            http_proxy: None,
            https_proxy: None,
            socks_proxy: None,
            no_proxy: Some("localhost;*.local".to_string()),
            proxy_enabled: None,
        };
        let windows_commands = generate_revert_commands(&windows);
        let override_cmd = windows_commands
            .iter()
            .find(|c| c.args.iter().any(|a| a == "ProxyOverride"))
            .expect("Windows ProxyOverride restore command");
        assert_eq!(override_cmd.program, "reg");
        assert_eq!(
            override_cmd.args,
            vec![
                "add",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
                "/v",
                "ProxyOverride",
                "/t",
                "REG_SZ",
                "/d",
                "localhost;*.local",
                "/f"
            ]
        );

        let linux = RollbackState {
            timestamp: "12345".to_string(),
            platform: "linux".to_string(),
            service: None,
            http_proxy: None,
            https_proxy: None,
            socks_proxy: None,
            no_proxy: Some("localhost,*.local".to_string()),
            proxy_enabled: None,
        };
        let linux_commands = generate_revert_commands(&linux);
        let ignore = linux_commands
            .iter()
            .find(|c| c.args.iter().any(|a| a == "ignore-hosts"))
            .expect("Linux ignore-hosts restore command");
        assert_eq!(
            ignore.args,
            vec![
                "set",
                "org.gnome.system.proxy",
                "ignore-hosts",
                "['localhost', '*.local']"
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn applied_proxy_restore_is_idempotent() {
        use std::os::unix::process::ExitStatusExt;
        let runner = MockCommandRunner::new().add_always(
            "networksetup",
            Ok(std::process::Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
            }),
        );
        let rollback = RollbackState {
            timestamp: "12345".to_string(),
            platform: "macos".to_string(),
            service: Some("*Wi-Fi".to_string()),
            http_proxy: None,
            https_proxy: None,
            socks_proxy: None,
            no_proxy: None,
            proxy_enabled: None,
        };
        let mut applied = AppliedProxy {
            rollback: Some(rollback),
        };
        applied.restore_with_runner(&runner).unwrap();
        applied.restore_with_runner(&runner).unwrap();
        assert!(!runner.calls().is_empty());
    }
}
