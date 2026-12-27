//! Translation regression tests.
//!
//! Cases live in one table: parse a pproxy argument list, translate it, then
//! assert on the generated TOML, warnings and unsupported-feature list. Each
//! row expands to its own `#[test]`, so the per-case names and granularity
//! survive the table.

use super::*;
use crate::args::PproxyArgs;

/// One `#[test]` per translation case.
///
/// A row is `name: [args...] => |output| { assertions }`. The generated test
/// parses the arguments and translates them; the name between the bars binds
/// the translation result for the row body. Rows name their own binding
/// because `macro_rules!` hygiene keeps a `let` written inside this macro
/// invisible to the call-site tokens of the body.
macro_rules! translation_cases {
    ($(
        $(#[$attr:meta])*
        $name:ident: [$($arg:expr),* $(,)?] => |$output:ident| $body:block
    )+) => {
        $(
            $(#[$attr])*
            #[test]
            fn $name() {
                let args = PproxyArgs::parse(&[$($arg.into()),*])
                    .expect("pproxy argument list should parse");
                let $output = translate_pproxy_args(&args)
                    .expect("pproxy argument list should translate");
                $body
            }
        )+
    };
}

/// One `#[test]` per case whose translation must fail.
///
/// Same rows as [`translation_cases!`], with the name between the bars
/// binding the `translate_pproxy_args` result instead of a translation.
macro_rules! translation_error_cases {
    ($(
        $(#[$attr:meta])*
        $name:ident: [$($arg:expr),* $(,)?] => |$result:ident| $body:block
    )+) => {
        $(
            $(#[$attr])*
            #[test]
            fn $name() {
                let args = PproxyArgs::parse(&[$($arg.into()),*])
                    .expect("pproxy argument list should parse");
                let $result = translate_pproxy_args(&args);
                $body
            }
        )+
    };
}

translation_cases! {
    test_translate_socks5_direct: ["-l", "socks5://127.0.0.1:1080"] => |output| {
        assert!(output.toml.contains("socks5"));
        assert!(output.toml.contains("127.0.0.1:1080"));
        assert!(!output.has_unsupported());
        assert!(output.toml.contains("pproxy-default"));
        assert!(output.toml.contains("direct = true"));
    }
    test_translate_http_direct: ["-l", "http://0.0.0.0:8080"] => |output| {
        assert!(output.toml.contains("http"));
        assert!(output.toml.contains("0.0.0.0:8080"));
    }
    test_translate_socks5_through_http_upstream: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "http://proxy:8080",
    ] => |output| {
        assert!(output.toml.contains("pproxy-upstream-0"));
        assert!(output.toml.contains("pproxy-chain"));
        assert!(output.toml.contains("http://proxy:8080"));
    }
    test_translate_explicit_tls_upstream_uses_scheme_suffix: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5+tls://proxy:1080",
    ] => |output| {
        assert!(output.toml.contains("socks5+tls://proxy:1080"));
        assert!(!output.toml.contains("proxy:1080+tls"));
    }
    test_translate_ipv6_upstream_brackets_host: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5://[::1]:1080",
    ] => |output| {
        assert!(output.toml.contains("socks5://[::1]:1080"));
    }
    test_translate_trojan_password_only_upstream: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "trojan://secret@proxy:443",
    ] => |output| {
        assert!(output.toml.contains("trojan://secret@proxy:443"));
        assert!(!output.toml.contains("trojan://:secret@proxy:443"));
    }
    test_translate_chain: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "http://proxy1:8080",
        "-r",
        "socks5://proxy2:1080",
    ] => |output| {
        assert!(output.toml.contains("pproxy-upstream-0"));
        assert!(output.toml.contains("pproxy-upstream-1"));
        assert!(output.toml.contains("first-available"));
    }
    test_translate_auth_credentials_redacted: [
        "-l",
        "socks5://user:secret@127.0.0.1:1080",
    ] => |output| {
        // Auth should be present
        assert!(output.toml.contains("password"));
        // Warning about plaintext creds
        assert!(output
            .warnings()
            .iter()
            .any(|w| w.category == "credential-in-toml"));
    }
    #[cfg(feature = "ssh")]
    test_translate_ssh_fragment_credentials_to_native_uri: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "ssh://host/#login:password",
    ] => |output| {
        assert!(output.toml.contains("ssh://login:password@host:22"));
        assert!(!output.toml.contains("#login:password"));
        assert!(!output
            .unsupported()
            .iter()
            .any(|unsupported| unsupported.feature == "ssh-upstream"));
    }
    test_translate_shadowsocks_listener_supported: [
        "-l",
        "ss://aes-256-gcm:secret@proxy:8388",
    ] => |output| {
        assert!(
            !output
                .unsupported()
                .iter()
                .any(|u| u.feature == "shadowsocks-listener"),
            "shadowsocks listener should be supported"
        );
    }
    test_translate_daemon_feature_state: [
        "-l",
        "socks5://127.0.0.1:1080",
        "--daemon",
    ] => |output| {
        #[cfg(feature = "daemon")]
        assert!(!output.has_unsupported());
        #[cfg(not(feature = "daemon"))]
        assert!(output.has_unsupported());
    }
    test_valid_toml_roundtrip: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "http://proxy:8080",
    ] => |output| {
        // Should be valid TOML
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        assert_eq!(parsed["version"].as_integer(), Some(1));
        let listeners = parsed["listeners"].as_array().unwrap();
        assert_eq!(listeners.len(), 1);
        let upstreams = parsed["upstreams"].as_array().unwrap();
        assert_eq!(upstreams.len(), 1);
    }
    test_verbose_flag_emits_warning: ["-l", "socks5://127.0.0.1:1080", "-v"] => |output| {
        assert!(output
            .warnings()
            .iter()
            .any(|w| w.category == "verbose-mode"));
    }
    test_debug_flag_emits_compatible_warning: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-d",
    ] => |output| {
        assert!(output.warnings().iter().any(|w| w.category == "debug-mode"));
        assert_eq!(
            crate::classify_aggregate_tier(&output.warnings(), &[]),
            crate::ManifestTier::CompatibleWithWarning
        );
    }
    test_scheduler_flag_maps_to_toml: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "http://proxy:8080",
        "-s",
        "rr",
    ] => |output| {
        assert!(output.toml.contains("round-robin"));
    }
    test_alive_flag_emits_warning: ["-l", "socks5://127.0.0.1:1080", "-a", "10"] => |output| {
        assert!(output
            .warnings()
            .iter()
            .any(|w| w.category == "alive-check"));
    }
    test_ssl_flag_generates_tls_config: [
        "-l",
        "socks5://127.0.0.1:1080",
        "--ssl",
        "cert.pem,key.pem",
    ] => |output| {
        assert!(output.toml.contains("cert.pem"));
        assert!(output.toml.contains("key.pem"));
        assert!(!output
            .unsupported()
            .iter()
            .any(|u| u.feature == "ssl-listener"));
    }
    test_ssl_cert_only_generates_tls_config: [
        "-l",
        "socks5://127.0.0.1:1080",
        "--ssl",
        "cert.pem",
    ] => |output| {
        assert!(output.toml.contains("cert.pem"));
        assert!(!output.has_unsupported());
    }
    test_ssl_flag_applies_to_all_listeners: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-l",
        "http://127.0.0.1:8080",
        "--ssl",
        "cert.pem,key.pem",
    ] => |output| {
        assert!(!output.has_unsupported());
        let listener_count = output.toml.matches("[[listeners]]").count();
        assert_eq!(
            listener_count, 2,
            "expected 2 listeners, got: {}",
            output.toml
        );
        let tls_block_count = output.toml.matches("[listeners.tls]").count();
        assert_eq!(
            tls_block_count, 2,
            "expected 2 [listeners.tls] blocks (one per listener), got: {}",
            output.toml
        );
    }
    test_block_flag_generates_reject_rule: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-b",
        "{.*\\.example\\.com}",
    ] => |output| {
        assert!(output.toml.contains("pproxy-block-0"));
        assert!(output.toml.contains("reject"));
        assert!(output.toml.contains(".*\\.example\\.com"));
        assert!(!output.has_unsupported());
    }
    test_block_flag_toml_roundtrip: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-b",
        "{.*\\.blocked\\.com}",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let rules = parsed["rules"].as_array().unwrap();
        let block_rule = rules
            .iter()
            .find(|r| {
                r["id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("pproxy-block-0-pattern="))
            })
            .unwrap();
        assert_eq!(
            block_rule["host_regex"].as_str(),
            Some("^(?:.*\\.blocked\\.com)")
        );
        assert_eq!(block_rule["reject"].as_str(), Some("blocked"));
    }
    test_translate_ssr_listener_supported: [
        "-l",
        "ssr://aes-256-ctr:secret@proxy:8388",
    ] => |output| {
        assert!(!output.has_unsupported());
        assert!(output.toml.contains("protocols = [\"ssr\"]"));
    }
    test_translate_ssr_upstream_supported: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "ssr://aes-256-ctr:secret@proxy:8388",
    ] => |output| {
        assert!(!output.has_unsupported());
        assert!(output.toml.contains("ssr://"));
    }
    test_translate_legacy_cipher_feature_state: [
        "-l",
        "ss://aes-128-ctr:secret@proxy:8388",
    ] => |output| {
        #[cfg(feature = "legacy-crypto")]
        assert!(!output.has_unsupported());
        #[cfg(not(feature = "legacy-crypto"))]
        assert!(output.has_unsupported());
        #[cfg(not(feature = "legacy-crypto"))]
        assert!(output
            .unsupported()
            .iter()
            .any(|u| u.feature == "legacy-cipher"));
    }
    test_unknown_flags_emitted_as_warnings: [
        "-l",
        "socks5://127.0.0.1:1080",
        "--totally-unknown",
    ] => |output| {
        assert!(output
            .warnings()
            .iter()
            .any(|w| w.category == "unknown-flag" && w.message.contains("--totally-unknown")));
    }
    test_scheduler_default_first_available: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "http://proxy:8080",
    ] => |output| {
        assert!(output.toml.contains("first-available"));
    }
    test_scheduler_default_first_available_for_multiple_remotes: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "http://proxy1:8080",
        "-r",
        "socks5://proxy2:1080",
    ] => |output| {
        assert!(output.toml.contains("first-available"));
    }
    test_translate_ul_generates_standalone_udp: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-ul",
        ":1081",
    ] => |output| {
        assert!(!output.has_unsupported());
        assert!(output.toml.contains("standalone_pproxy_udp"));
        assert!(output.toml.contains("0.0.0.0:1081"));
    }
    test_translate_ur_generates_upstream: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-ul",
        ":1081",
        "-ur",
        "socks5://proxy:1080",
    ] => |output| {
        assert!(!output.has_unsupported());
        assert!(output.toml.contains("pproxy-udp-upstream-0"));
        assert!(output.toml.contains("pproxy-udp-chain"));
        assert!(output.toml.contains("socks5://proxy:1080"));
        assert!(output.toml.contains("transport = \"udp\""));
    }
    test_translate_ul_and_ur_together: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "http://tcp-proxy:8080",
        "-ul",
        ":1081",
        "-ur",
        "socks5://udp-proxy:1080",
    ] => |output| {
        assert!(!output.has_unsupported());
        // TCP upstream group
        assert!(output.toml.contains("pproxy-upstream-0"));
        assert!(output.toml.contains("pproxy-chain"));
        // UDP upstream group
        assert!(output.toml.contains("pproxy-udp-upstream-0"));
        assert!(output.toml.contains("pproxy-udp-chain"));
        // UDP listener config
        assert!(output.toml.contains("standalone_pproxy_udp"));
        // Two rules: default (any) and UDP
        assert!(output.toml.contains("pproxy-default"));
        assert!(output.toml.contains("pproxy-udp-default"));
    }
    test_ul_without_listen_adds_default_socks5: ["-ul", ":1081"] => |output| {
        // Should have added a default SOCKS5 listener
        assert!(output.toml.contains("pproxy-local-0"));
        assert!(output.toml.contains("socks5"));
        assert!(output.toml.contains("standalone_pproxy_udp"));
        assert!(output
            .warnings()
            .iter()
            .any(|w| w.category == "ul-no-listener"));
    }
    test_ul_no_tcp_direct_warning_when_ur_present: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-ul",
        ":1081",
        "-ur",
        "socks5://proxy:1080",
    ] => |output| {
        // No direct-mode warning when UDP upstream is specified
        assert!(!output
            .warnings()
            .iter()
            .any(|w| w.category == "direct-mode"));
    }
    test_valid_toml_roundtrip_with_udp: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-ul",
        ":1081",
        "-ur",
        "socks5://proxy:1080",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        assert_eq!(parsed["version"].as_integer(), Some(1));
        let listeners = parsed["listeners"].as_array().unwrap();
        assert_eq!(listeners.len(), 1);
        let udp = &listeners[0]["udp"];
        assert_eq!(udp["mode"].as_str(), Some("standalone_pproxy_udp"));
        assert_eq!(udp["bind"].as_str(), Some("0.0.0.0:1081"));
        let upstreams = parsed["upstreams"].as_array().unwrap();
        assert_eq!(upstreams.len(), 1);
        let groups = parsed["upstream_groups"].as_array().unwrap();
        assert!(groups
            .iter()
            .any(|g| g["id"].as_str() == Some("pproxy-udp-chain")));
        let rules = parsed["rules"].as_array().unwrap();
        assert!(rules
            .iter()
            .any(|r| r["id"].as_str() == Some("pproxy-udp-default")));
    }
    test_translate_socks5_backward_emits_reverse_client: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5+in://user:pass@acceptor:1080",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let clients = parsed["reverse_clients"].as_array().unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0]["server_addr"].as_str(), Some("acceptor:1080"));
        assert_eq!(clients[0]["auth_username"].as_str(), Some("user"));
        assert_eq!(clients[0]["auth_password"].as_str(), Some("pass"));
        // Should NOT appear in regular upstreams
        assert!(
            parsed.get("upstreams").is_none()
                || parsed["upstreams"].as_array().is_none_or(std::vec::Vec::is_empty)
        );
    }
    test_translate_bind_listener_emits_reverse_server: [
        "-l",
        "bind://0.0.0.0:8080",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let servers = parsed["reverse_servers"].as_array().unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0]["control_bind"].as_str(), Some("0.0.0.0:8080"));
        assert_eq!(servers[0]["external_bind"].as_str(), Some("0.0.0.0:8080"));
        // Should NOT appear in regular listeners
        let listeners = parsed["listeners"].as_array().unwrap();
        assert!(listeners.is_empty());
    }
    test_translate_backward_listener_emits_reverse_server: [
        "-l",
        "backward://0.0.0.0:8080",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let servers = parsed["reverse_servers"].as_array().unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0]["control_bind"].as_str(), Some("0.0.0.0:8080"));
        assert_eq!(servers[0]["external_bind"].as_str(), Some("0.0.0.0:8080"));
    }
    test_translate_backward_with_parallel_connections: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5+in+in://acceptor:1080",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let clients = parsed["reverse_clients"].as_array().unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0]["parallel_connections"].as_integer(), Some(2));
    }
    test_translate_backward_with_jump_chain: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5+in://a:1__http://b:2",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let clients = parsed["reverse_clients"].as_array().unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!(
            clients[0]["server_uri"].as_str(),
            Some("socks5://a:1__http://b:2")
        );
        assert_eq!(clients[0]["pproxy_compat"].as_bool(), Some(true));
    }
    test_translate_backward_tls_unsupported: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5+in+ssl://acceptor:1080",
    ] => |output| {
        assert!(output.has_unsupported());
        assert!(
            output
                .unsupported()
                .iter()
                .any(|u| u.feature == "backward-tls"),
            "expected backward-tls unsupported, got: {:?}",
            output.unsupported()
        );
    }
    test_translate_reverse_server_with_auth: [
        "-l",
        "bind://user:pass@0.0.0.0:8080",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let servers = parsed["reverse_servers"].as_array().unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0]["auth_username"].as_str(), Some("user"));
        assert_eq!(servers[0]["auth_password"].as_str(), Some("pass"));
        // Credential warning emitted
        assert!(output
            .warnings()
            .iter()
            .any(|w| w.category == "credential-in-toml"));
    }
    test_translate_backward_no_parallel_when_single: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5+in://acceptor:1080",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let clients = parsed["reverse_clients"].as_array().unwrap();
        assert_eq!(clients.len(), 1);
        // parallel_connections should not be present for single +in
        assert!(clients[0].get("parallel_connections").is_none());
    }
    test_translate_backward_toml_parses: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5+in+in://user:pass@acceptor:1080",
    ] => |output| {
        // Verify TOML is valid
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        assert_eq!(parsed["version"].as_integer(), Some(1));
        // Verify structure matches eggress ConfigFile expectations
        let clients = parsed["reverse_clients"].as_array().unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0]["id"].as_str(), Some("pproxy-reverse-client-0"));
        assert_eq!(clients[0]["server_addr"].as_str(), Some("acceptor:1080"));
        assert_eq!(clients[0]["auth_username"].as_str(), Some("user"));
        assert_eq!(clients[0]["auth_password"].as_str(), Some("pass"));
        assert_eq!(clients[0]["parallel_connections"].as_integer(), Some(2));
    }
    test_pac_flag_emits_warning: [
        "-l",
        "socks5://127.0.0.1:1080",
        "--pac",
        "/proxy.pac",
    ] => |output| {
        assert!(output
            .warnings()
            .iter()
            .any(|w| w.category == "pac-serving"));
    }
    test_test_flag_emits_warning: [
        "-l",
        "socks5://127.0.0.1:1080",
        "--test",
        "http://example.com",
    ] => |output| {
        assert!(output.warnings().iter().any(|w| w.category == "test-mode"));
    }
    test_test_flag_warning_redacts_credentials: [
        "-l",
        "socks5://127.0.0.1:1080",
        "--test",
        "http://user:pass@example.com",
    ] => |output| {
        let warning = output
            .warnings()
            .into_iter()
            .find(|w| w.category == "test-mode")
            .expect("test-mode warning");
        assert!(warning.message.contains("****@example.com"), "{}", warning.message);
        assert!(!warning.message.contains("user"), "{}", warning.message);
        assert!(!warning.message.contains("pass"), "{}", warning.message);
    }
    test_sys_flag_emits_warning: ["-l", "socks5://127.0.0.1:1080", "--sys"] => |output| {
        assert!(!output.has_unsupported());
        assert!(output
            .warnings()
            .iter()
            .any(|w| w.category == "system-proxy"));
    }
    test_log_flag_emits_warning: [
        "-l",
        "socks5://127.0.0.1:1080",
        "--log",
        "access.log",
    ] => |output| {
        assert!(output.warnings().iter().any(|w| w.category == "log-file"));
    }
    test_reuse_flag_sets_reuse_port: ["-l", "socks5://127.0.0.1:1080", "--reuse"] => |output| {
        assert!(output.toml.contains("reuse_port = true"));
    }
    test_alive_flag_includes_interval_in_message: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-a",
        "15",
    ] => |output| {
        let alive_warnings = output.warnings();
        let alive_warn = alive_warnings
            .iter()
            .find(|w| w.category == "alive-check")
            .unwrap();
        assert!(alive_warn.message.contains("15"));
    }
    test_get_flag_emits_warning: [
        "-l",
        "socks5://127.0.0.1:1080",
        "--get",
        "/index.html,body.txt",
    ] => |output| {
        assert!(output
            .warnings()
            .iter()
            .any(|w| w.category == "get-static-content"));
    }
    test_translate_two_hop_chain_one_upstream: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5://a:1080__http://b:80",
    ] => |output| {
        assert!(!output.has_unsupported());
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let upstreams = parsed["upstreams"].as_array().unwrap();
        assert_eq!(upstreams.len(), 1);
        // Chain URI should contain __ separator
        let uri = upstreams[0]["uri"].as_str().unwrap();
        assert!(uri.contains("__"), "expected __ in chain URI, got: {uri}");
        // Verify it parses as a valid eggress chain
        assert!(uri.starts_with("socks5://"));
        assert!(uri.ends_with("http://b:80"));
        // Group should be first-available (single upstream)
        let groups = parsed["upstream_groups"].as_array().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0]["scheduler"].as_str(), Some("first-available"));
    }
    test_translate_three_hop_chain: [
        "-l",
        "http://127.0.0.1:8080",
        "-r",
        "socks5://a:1080__http://b:80__socks5://c:1080",
    ] => |output| {
        assert!(!output.has_unsupported());
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let upstreams = parsed["upstreams"].as_array().unwrap();
        assert_eq!(upstreams.len(), 1);
        let uri = upstreams[0]["uri"].as_str().unwrap();
        let hop_count = uri.split("__").count();
        assert_eq!(hop_count, 3, "expected 3 hops in chain URI: {uri}");
    }
    test_translate_two_r_flags_two_upstreams: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5://a:1080",
        "-r",
        "http://b:80",
    ] => |output| {
        assert!(!output.has_unsupported());
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let upstreams = parsed["upstreams"].as_array().unwrap();
        assert_eq!(upstreams.len(), 2);
        // Two separate upstreams, not a chain
        assert!(!upstreams[0]["uri"].as_str().unwrap().contains("__"));
        assert!(!upstreams[1]["uri"].as_str().unwrap().contains("__"));
        // Group should preserve pproxy's first-available declaration order.
        let groups = parsed["upstream_groups"].as_array().unwrap();
        assert_eq!(groups[0]["scheduler"].as_str(), Some("first-available"));
    }
    test_per_remote_rules_preserve_order_and_direct_fallback: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "http://a:80?rule=alpha",
        "-r",
        "socks5://b:1080?rule=beta",
        "-r",
        "http://c:80",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let groups = parsed["upstream_groups"].as_array().unwrap();
        assert_eq!(groups[0]["id"].as_str(), Some("pproxy-route-0"));
        assert_eq!(groups[1]["id"].as_str(), Some("pproxy-route-1"));
        assert_eq!(groups[2]["id"].as_str(), Some("pproxy-chain"));
        assert_eq!(groups[2]["members"][0].as_str(), Some("pproxy-upstream-2"));

        let rules = parsed["rules"].as_array().unwrap();
        assert!(rules[0]["id"]
            .as_str()
            .unwrap()
            .starts_with("pproxy-route-0-inline:0-pattern="));
        assert!(rules[1]["id"]
            .as_str()
            .unwrap()
            .starts_with("pproxy-route-1-inline:1-pattern="));
        assert_eq!(rules[2]["id"].as_str(), Some("pproxy-default"));
        assert!(rules[0]["match"]["any_of"].as_array().unwrap().len() == 2);

        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), &output.toml).unwrap();
        eggress_config::load_and_validate(file.path().to_str().unwrap()).unwrap();
    }
    test_explicit_round_robin_only_changes_unruled_group: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "http://a:80",
        "-r",
        "http://b:80",
        "-s",
        "rr",
    ] => |output| {
        assert!(output.toml.contains("scheduler = \"round-robin\""));
    }
    test_translate_chain_with_creds_preserved: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5://user:pass@a:1080__http://b:80",
    ] => |output| {
        assert!(!output.has_unsupported());
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let upstreams = parsed["upstreams"].as_array().unwrap();
        let uri = upstreams[0]["uri"].as_str().unwrap();
        // Credentials should be preserved in the config URI
        assert!(
            uri.contains("user:pass@"),
            "expected credentials in URI, got: {uri}"
        );
    }
    test_translate_chain_with_tls_hop: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5+tls://a:1080__http://b:80",
    ] => |output| {
        assert!(!output.has_unsupported());
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let upstreams = parsed["upstreams"].as_array().unwrap();
        let uri = upstreams[0]["uri"].as_str().unwrap();
        assert!(
            uri.starts_with("socks5+tls://"),
            "expected TLS modifier in first hop, got: {uri}"
        );
    }
    test_translate_chain_ssh_hop_unsupported: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5://a:1080__ssh://b:22",
    ] => |output| {
        #[cfg(feature = "ssh")]
        assert!(!output.has_unsupported());
        #[cfg(not(feature = "ssh"))]
        {
            assert!(output.has_unsupported());
            assert!(output
                .unsupported()
                .iter()
                .any(|u| u.feature == "ssh-upstream" || u.feature == "chain-unsupported-hop"));
        }
    }
    test_translate_chain_ssr_hop_supported: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5://a:1080__ssr://b:8388",
    ] => |output| {
        assert!(!output.has_unsupported());
        assert!(output.toml.contains("__ssr://"));
    }
    test_translate_chain_valid_toml_roundtrip: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "socks5://a:1080__http://b:80",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        assert_eq!(parsed["version"].as_integer(), Some(1));
        let listeners = parsed["listeners"].as_array().unwrap();
        assert_eq!(listeners.len(), 1);
        let upstreams = parsed["upstreams"].as_array().unwrap();
        assert_eq!(upstreams.len(), 1);
        let rules = parsed["rules"].as_array().unwrap();
        assert!(rules
            .iter()
            .any(|r| r["id"].as_str() == Some("pproxy-default")));
    }
    test_alive_flag_generates_health_config: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "http://proxy:8080",
        "-a",
        "10",
    ] => |output| {
        assert!(output.toml.contains("[upstreams.health]"));
        assert!(output.toml.contains("interval = \"10s\""));
    }
    test_alive_zero_disables_health_config: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "http://proxy:8080",
        "-a",
        "0",
    ] => |output| {
        assert!(!output.toml.contains("[upstreams.health]"));
        assert!(!output
            .warnings()
            .iter()
            .any(|w| w.category == "alive-check"));
    }
    test_alive_negative_disables_health_config: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "http://proxy:8080",
        "-a",
        "-5",
    ] => |output| {
        assert!(!output.toml.contains("[upstreams.health]"));
        assert!(!output
            .warnings()
            .iter()
            .any(|w| w.category == "alive-check"));
    }
    test_pac_flag_generates_admin_pac_config: [
        "-l",
        "socks5://127.0.0.1:1080",
        "--pac",
        "/proxy.pac",
    ] => |output| {
        assert!(output.toml.contains("[admin.pac]"));
    }
    test_pac_proxy_uses_first_listener_bind: [
        "-l",
        "socks5://127.0.0.1:1080",
        "--pac",
        "/proxy.pac",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        let proxy = parsed["admin"]["pac"]["proxy"].as_str().unwrap();
        assert!(
            proxy.contains("127.0.0.1:1080"),
            "PAC proxy must reference the listener bind, got: {proxy}"
        );
        assert!(
            !proxy.contains("{}"),
            "PAC proxy must not be a literal placeholder, got: {proxy}"
        );
        assert!(
            !proxy.starts_with("PROXY "),
            "PAC proxy is the bare directive (renderer adds PROXY prefix), got: {proxy}"
        );
    }
    test_translate_trojan_listener_supported: [
        "-l",
        "trojan://my-secret@0.0.0.0:443",
        "--ssl",
        "cert.pem,key.pem",
    ] => |output| {
        assert!(
            !output
                .unsupported()
                .iter()
                .any(|u| u.feature == "trojan-listener"),
            "trojan listener should be supported now"
        );
        assert!(output.toml.contains("[listeners.trojan]"));
        assert!(output.toml.contains("password = \"my-secret\""));
        assert!(output.toml.contains("[listeners.tls]"));
    }
    test_translate_trojan_listener_toml_roundtrip: [
        "-l",
        "trojan://pass123@0.0.0.0:443",
        "--ssl",
        "cert.pem,key.pem",
    ] => |output| {
        let parsed: toml::Value = toml::from_str(&output.toml).unwrap();
        assert_eq!(parsed["version"].as_integer(), Some(1));
        let listeners = parsed["listeners"].as_array().unwrap();
        assert_eq!(listeners.len(), 1);
        assert_eq!(
            listeners[0]["protocols"].as_array().unwrap()[0].as_str(),
            Some("trojan")
        );
        assert_eq!(listeners[0]["trojan"]["password"].as_str(), Some("pass123"));
        assert!(
            listeners[0]["tls"].is_table(),
            "configured TLS should be present for trojan"
        );
    }
    test_translate_trojan_listener_without_tls_is_unsupported: [
        "-l",
        "trojan://my-secret@0.0.0.0:443",
    ] => |output| {
        assert!(output.toml.contains("[listeners.trojan]"));
        assert!(output.toml.contains("password = \"my-secret\""));
        assert!(output
            .unsupported()
            .iter()
            .any(|u| u.feature == "trojan-tls-config"));
        assert!(!output.toml.contains("/path/to/cert.pem"));
    }
    test_translate_trojan_upstream_still_works: [
        "-l",
        "socks5://127.0.0.1:1080",
        "-r",
        "trojan://secret@proxy.example:443",
    ] => |output| {
        assert!(
            !output.has_unsupported(),
            "trojan upstream should remain supported: {:?}",
            output.unsupported()
        );
        assert!(output.toml.contains("trojan://secret@proxy.example:443"));
    }
}

translation_error_cases! {
    test_no_local_listener_error: [] => |result| {
        assert!(result.is_err());
    }
    test_rulefile_missing_file_fails_translation: [
        "-l",
        "socks5://127.0.0.1:1080",
        "--rulefile",
        "/nonexistent/rules.txt",
    ] => |result| {
        let error = result.unwrap_err();
        assert!(error
            .to_string()
            .contains("failed to load pproxy rule file"));
    }
}

#[test]
fn test_scheduler_flag_all_values() {
    for (input, expected) in &[
        ("fa", "first-available"),
        ("first_available", "first-available"),
        ("rr", "round-robin"),
        ("round_robin", "round-robin"),
        ("rc", "random"),
        ("random_choice", "random"),
        ("lc", "least-connections"),
        ("least_connection", "least-connections"),
    ] {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-r".into(),
            "http://proxy:8080".into(),
            "-s".into(),
            input.to_string(),
        ])
        .unwrap();
        let output = translate_pproxy_args(&args).unwrap();
        assert!(
            output.toml.contains(expected),
            "expected '{}' for scheduler input '{}', got:\n{}",
            expected,
            input,
            output.toml
        );
    }
}

#[test]
fn test_rulefile_generates_block_rules() {
    use std::io::Write;
    let dir = std::env::temp_dir().join("eggress_test_rulefile");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("rules.txt");
    let mut f = std::fs::File::create(&path).unwrap();
    writeln!(
        f,
        "# comment\n.*\\.blocked\\.com -> reject\nother\\.com -> http://proxy:8080"
    )
    .unwrap();

    let args = PproxyArgs::parse(&[
        "-l".into(),
        "socks5://127.0.0.1:1080".into(),
        "--rulefile".into(),
        path.to_str().unwrap().into(),
    ])
    .unwrap();
    let output = translate_pproxy_args(&args).unwrap();
    assert!(output.toml.contains("pproxy-block-0"));
    assert!(output.toml.contains(".*\\.blocked\\.com"));
    // Complex rule should emit a warning
    assert!(output
        .warnings()
        .iter()
        .any(|w| w.category == "rulefile-partial"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_ul_address_formats() {
    // Test various -ul address formats
    for (input, expected_bind) in &[
        (":1081", "0.0.0.0:1081"),
        ("0.0.0.0:1081", "0.0.0.0:1081"),
        ("127.0.0.1:1081", "127.0.0.1:1081"),
        ("1081", "0.0.0.0:1081"),
        ("socks5://:1081", "0.0.0.0:1081"),
        ("socks5://[::1]:1081", "[::1]:1081"),
        ("socks5://user:pass@[::1]:1081?ignored=true", "[::1]:1081"),
    ] {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-ul".into(),
            input.to_string(),
        ])
        .unwrap();
        let output = translate_pproxy_args(&args).unwrap();
        assert!(
            output.toml.contains(expected_bind),
            "expected bind '{}' for -ul input '{}', got:\n{}",
            expected_bind,
            input,
            output.toml
        );
    }
}

#[test]
fn udp_remote_errors_redact_credentials() {
    // Regression: the raw `-ur` value used to be interpolated into the
    // error, leaking socks5/ss credentials into user-visible diagnostics.
    for (remote, expected_redacted) in [
        (
            "socks5://user:pass@127.0.0.1:notaport",
            "socks5://****:****@127.0.0.1:notaport",
        ),
        ("socks5://user:p@ss@[::1", "socks5://****:****@[::1"),
        ("tunnel://user:pass@{bad}", "tunnel://****:****@{bad}"),
        ("socks5://user:p[a@host:1:2", "socks5://****:****@host:1:2"),
    ] {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-ul".into(),
            ":1081".into(),
            "-ur".into(),
            remote.into(),
        ])
        .unwrap();
        let error = translate_pproxy_args(&args).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains(expected_redacted),
            "expected redacted remote in '{message}'"
        );
        assert!(
            !message.contains("pass"),
            "error leaked a password: {message}"
        );
        assert!(
            !message.contains("user:"),
            "error leaked a username: {message}"
        );
    }
}

#[test]
fn udp_remote_error_redacts_percent_and_bracket_passwords() {
    for remote in [
        "socks5://user:p%40ss@127.0.0.1:0:1",
        "socks5://user:p[a]ss@127.0.0.1:0:1",
    ] {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-ul".into(),
            ":1081".into(),
            "-ur".into(),
            remote.into(),
        ])
        .unwrap();
        let message = translate_pproxy_args(&args).unwrap_err().to_string();
        assert!(!message.contains("p%40ss"), "leaked password: {message}");
        assert!(!message.contains("p[a]ss"), "leaked password: {message}");
        assert!(
            message.contains("****:****@127.0.0.1"),
            "expected redacted remote, got: {message}"
        );
    }
}

#[test]
fn compat_ir_debug_redacts_reverse_auth_password() {
    use super::model::{ReverseClientToml, ReverseServerToml};

    let server = ReverseServerToml {
        id: "rs".to_string(),
        control_bind: "0.0.0.0:9443".to_string(),
        external_bind: "0.0.0.0:9443".to_string(),
        auth_username: Some("tunnel".to_string()),
        auth_password: Some("s3cret-server".to_string()),
        pproxy_compat: true,
    };
    let debug = format!("{server:?}");
    assert!(debug.contains("auth_password: Some(****)"), "{debug}");
    assert!(!debug.contains("s3cret-server"), "{debug}");

    let client = ReverseClientToml {
        id: "rc".to_string(),
        server_addr: "proxy.example:9443".to_string(),
        server_uri: Some("socks5://tunnel:s3cret-client@proxy.example:9443".to_string()),
        auth_username: Some("tunnel".to_string()),
        auth_password: Some("s3cret-client".to_string()),
        parallel_connections: Some(2),
        pproxy_compat: true,
    };
    let debug = format!("{client:?}");
    assert!(debug.contains("auth_password: Some(****)"), "{debug}");
    assert!(!debug.contains("s3cret-client"), "{debug}");
    // Serialization still carries the real value (generated TOML must run).
    let json = serde_json::to_string(&client).unwrap();
    assert!(json.contains("s3cret-client"), "{json}");
}
