use std::process::Command;

fn eggress_bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eggress"));
    cmd.env("RUST_LOG", "error");
    cmd
}

#[test]
fn translate_socks5_direct() {
    let output = eggress_bin()
        .args(["pproxy", "translate", "--", "-l", "socks5://127.0.0.1:1080"])
        .output()
        .expect("failed to run eggress");
    assert!(
        output.status.success(),
        "translate failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("socks5"));
    assert!(stdout.contains("127.0.0.1:1080"));
    assert!(stdout.contains("version = 1"));
}

#[test]
fn translate_with_upstream() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "translate",
            "--",
            "-l",
            "socks5://127.0.0.1:1080",
            "-r",
            "http://proxy:8080",
        ])
        .output()
        .expect("failed to run eggress");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("pproxy-upstream-0"));
    assert!(stdout.contains("pproxy-chain"));
    assert!(stdout.contains("http://proxy:8080"));
}

#[test]
fn translate_with_scheduler() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "translate",
            "--",
            "-l",
            "socks5://127.0.0.1:1080",
            "-r",
            "http://proxy:8080",
            "-s",
            "rr",
        ])
        .output()
        .expect("failed to run eggress");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("round-robin"));
}

#[test]
fn translate_verbose_flag_warns() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "translate",
            "--",
            "-l",
            "socks5://127.0.0.1:1080",
            "-v",
        ])
        .output()
        .expect("failed to run eggress");
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("verbose-mode"));
}

#[test]
fn translate_unknown_flag_is_parse_error() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "translate",
            "--",
            "-l",
            "socks5://127.0.0.1:1080",
            "--bogus-flag",
        ])
        .output()
        .expect("failed to run eggress");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("bogus-flag"), "stderr: {stderr}");
}

#[test]
fn translate_invalid_alive_value_is_parse_error() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "translate",
            "--",
            "-l",
            "socks5://127.0.0.1:1080",
            "-a",
            "user:pass",
        ])
        .output()
        .expect("failed to run eggress");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("-a value 'user:pass' is not a valid integer"),
        "stderr: {stderr}"
    );
}

#[test]
fn translate_ssl_generates_tls_config() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "translate",
            "--",
            "-l",
            "socks5://127.0.0.1:1080",
            "--ssl",
            "cert.pem,key.pem",
        ])
        .output()
        .expect("failed to run eggress");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("cert.pem"));
}

#[test]
fn translate_block_generates_reject_rule() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "translate",
            "--",
            "-l",
            "socks5://127.0.0.1:1080",
            "-b",
            "{.*\\.example\\.com}",
        ])
        .output()
        .expect("failed to run eggress");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("pproxy-block-0"));
}

#[test]
fn check_compatible_tier() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "check",
            "--",
            "-l",
            "socks5://127.0.0.1:1080",
            "-r",
            "http://proxy:8080",
        ])
        .output()
        .expect("failed to run eggress");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("parity tier: Drop-in"));
}

#[test]
fn check_compatible_tier_for_shadowsocks() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "check",
            "--",
            "-l",
            "ss://aes-256-gcm:pass@proxy:8388",
        ])
        .output()
        .expect("failed to run eggress");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("parity tier: Compatible (with warnings)"));
}

#[test]
fn translate_no_local_listener_fails() {
    let output = eggress_bin()
        .args(["pproxy", "translate", "--"])
        .output()
        .expect("failed to run eggress");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no local listener"));
}

#[test]
fn translate_annotate_flag() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "translate",
            "--annotate",
            "--",
            "-l",
            "socks5://127.0.0.1:1080",
        ])
        .output()
        .expect("failed to run eggress");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("# Generated by eggress pproxy translate"));
}

#[test]
fn translate_annotate_redacts_credentials_but_keeps_toml_runnable() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "translate",
            "--annotate",
            "--",
            "-l",
            "http://admin:supersecret@127.0.0.1:1080",
            "-r",
            "socks5://bob:hunter2@upstream:1080",
        ])
        .output()
        .expect("failed to run eggress");
    assert!(
        output.status.success(),
        "translate failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let annotation = stdout
        .lines()
        .find(|line| line.starts_with("# pproxy arguments:"))
        .expect("annotate output must include the pproxy argument line");
    assert!(
        annotation.contains("http://****:****@127.0.0.1:1080"),
        "listener credentials must be redacted: {annotation}"
    );
    assert!(
        annotation.contains("socks5://****:****@upstream:1080"),
        "remote credentials must be redacted: {annotation}"
    );
    assert!(
        !annotation.contains("supersecret") && !annotation.contains("hunter2"),
        "annotated argv leaked credentials: {annotation}"
    );
    // Generated TOML keeps the real credentials so it stays runnable.
    assert!(
        stdout.contains("password = \"supersecret\""),
        "generated TOML lost listener credentials: {stdout}"
    );
    assert!(
        stdout.contains("socks5://bob:hunter2@upstream:1080"),
        "generated TOML lost upstream credentials: {stdout}"
    );
}

#[test]
fn translate_chain_of_two_upstreams() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "translate",
            "--",
            "-l",
            "socks5://127.0.0.1:1080",
            "-r",
            "http://proxy1:8080",
            "-r",
            "socks5://proxy2:1080",
        ])
        .output()
        .expect("failed to run eggress");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("pproxy-upstream-0"));
    assert!(stdout.contains("pproxy-upstream-1"));
    assert!(stdout.contains("first-available"));
}

// `check --json` redacts every display path, including `raw_args` and
// `chain_info[].raw`, so credentials never appear in the JSON output.
#[test]
fn check_json_redacts_parsed_uris_and_diagnostics() {
    let output = eggress_bin()
        .args([
            "pproxy",
            "check",
            "--json",
            "--",
            "-l",
            "socks5://alice:s3cr3t-listen@127.0.0.1:1080",
            "-r",
            "http://bob:hunter2-up@upstream:8080",
        ])
        .output()
        .expect("failed to run eggress");
    assert!(
        output.status.success(),
        "check --json failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let json: serde_json::Value =
        serde_json::from_str(&stdout).expect("check --json must be valid JSON");

    let parsed = &json["parsed_uris"];
    let parsed_display = format!("{} {}", parsed["listeners"], parsed["remotes"]);
    assert!(
        !parsed_display.contains("s3cr3t-listen") && !parsed_display.contains("hunter2-up"),
        "parsed_uris leaked credentials: {parsed_display}"
    );
    assert!(
        parsed["listeners"][0]
            .as_str()
            .unwrap()
            .contains("****:****@"),
        "listener display must be redacted: {parsed_display}"
    );
    assert!(
        parsed["remotes"][0]
            .as_str()
            .unwrap()
            .contains("****:****@"),
        "remote display must be redacted: {parsed_display}"
    );
    let diagnostics = json["diagnostics"].to_string();
    assert!(
        !diagnostics.contains("s3cr3t-listen") && !diagnostics.contains("hunter2-up"),
        "diagnostics leaked credentials: {diagnostics}"
    );
    let raw_args = json["raw_args"].to_string();
    assert!(
        !raw_args.contains("s3cr3t-listen") && !raw_args.contains("hunter2-up"),
        "raw_args leaked credentials: {raw_args}"
    );
    assert!(
        raw_args.contains("****:****@"),
        "raw_args must use redacted forms: {raw_args}"
    );
    let chain_info = json["parsed_uris"]["chain_info"].to_string();
    assert!(
        !chain_info.contains("s3cr3t-listen") && !chain_info.contains("hunter2-up"),
        "chain_info leaked credentials: {chain_info}"
    );
}
