#[test]
fn error_messages_do_not_contain_credentials() {
    // Invalid TOML should not leak credentials in error
    let result = eggress_embed::EggressConfig::from_toml_str("not valid {{{");
    assert!(result.is_err());
    let err_msg = result.err().unwrap().to_string();
    assert!(
        !err_msg.contains("secret_user"),
        "error should not contain username"
    );
    assert!(
        !err_msg.contains("super_secret_password_123"),
        "error should not contain password"
    );
}

#[test]
fn error_category_labels() {
    let config_err = eggress_embed::EggressConfig::from_toml_str("bad");
    assert!(config_err.is_err());
    match config_err.err().unwrap() {
        eggress_embed::EggressError::Config(_) => {}
        other => panic!("expected Config error, got: {other}"),
    }
}

#[test]
fn startup_error_category() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[listeners]]
name = "bad"
bind = "not-a-valid-address"
protocols = ["http"]
"#,
    )
    .unwrap();

    let result = eggress_embed::EggressService::new(config).start_blocking();
    assert!(result.is_err());
    match result.err().unwrap() {
        eggress_embed::EggressError::Startup(_) => {}
        other => panic!("expected Startup error, got: {other}"),
    }
}

#[test]
fn unsupported_feature_error_category() {
    let err = eggress_embed::EggressError::UnsupportedFeature {
        feature: "masque".to_string(),
        message: "not yet implemented".to_string(),
    };
    assert_eq!(err.category(), "unsupported_feature");
    assert!(err.to_string().contains("masque"));
}

#[test]
fn to_redacted_toml_hides_listener_password() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[listeners]]
name = "socks"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[listeners.auth]
type = "password"
username = "admin"
password = "super_secret_123"
"#,
    )
    .unwrap();

    let redacted = config.to_redacted_toml().unwrap();
    assert!(
        !redacted.contains("super_secret_123"),
        "redacted TOML should not contain password"
    );
    assert!(
        redacted.contains("****"),
        "redacted TOML should contain placeholder"
    );
    // Username is not a secret, should remain
    assert!(
        redacted.contains("admin"),
        "redacted TOML should still contain username"
    );
}

#[test]
fn to_redacted_toml_hides_password_env() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[listeners]]
name = "socks"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[listeners.auth]
type = "password"
username = "admin"
password = "super_secret_value"
"#,
    )
    .unwrap();

    let redacted = config.to_redacted_toml().unwrap();
    assert!(
        !redacted.contains("super_secret_value"),
        "redacted TOML should not contain plaintext password"
    );
    assert!(redacted.contains("****"));
}

#[test]
fn to_redacted_toml_hides_upstream_uri_credentials() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[upstreams]]
id = "up1"
uri = "socks5://myuser:my_password_42@10.0.0.1:1080"
"#,
    )
    .unwrap();

    let redacted = config.to_redacted_toml().unwrap();
    assert!(
        !redacted.contains("my_password_42"),
        "redacted TOML should not contain URI password"
    );
    assert!(
        !redacted.contains("myuser"),
        "redacted TOML should not contain URI username"
    );
    assert!(redacted.contains("****@"));
    assert!(redacted.contains("10.0.0.1:1080"));
}

#[test]
fn to_redacted_toml_hides_previously_unlisted_scheme_credentials() {
    // Regression: the old embed-local scheme whitelist omitted `socks4a`,
    // `httponly`, the `shadowsocks` long form, `ssr`, `ssh`, `h3`/`quic`,
    // and `+`-composite schemes. Redaction now funnels through the canonical
    // tolerant redactor, so any `scheme://` userinfo is stripped regardless
    // of scheme. (`ssh`/`h3`/`quic` upstreams need opt-in features to
    // validate, so this default-feature test uses `socks4a`/`httponly`,
    // which the old whitelist also omitted.)
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[upstreams]]
id = "up-socks4a"
uri = "socks4a://s4user:s4pass@10.0.0.1:1080"

[[upstreams]]
id = "up-httponly"
uri = "httponly://huser:hpass@10.0.0.2:8080"
"#,
    )
    .unwrap();

    let redacted = config.to_redacted_toml().unwrap();
    for secret in ["s4user", "s4pass", "huser", "hpass"] {
        assert!(
            !redacted.contains(secret),
            "redacted TOML leaked {secret:?}: {redacted}"
        );
    }
    assert!(redacted.contains("socks4a://****@10.0.0.1:1080"));
    assert!(redacted.contains("httponly://****@10.0.0.2:8080"));
}

#[test]
fn to_redacted_toml_preserves_uri_without_credentials() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[upstreams]]
id = "up1"
uri = "socks5://10.0.0.1:1080"
"#,
    )
    .unwrap();

    let redacted = config.to_redacted_toml().unwrap();
    assert!(redacted.contains("socks5://10.0.0.1:1080"));
}

#[test]
fn to_redacted_toml_is_valid_toml() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[listeners]]
name = "socks"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[listeners.auth]
type = "password"
username = "admin"
password = "secret"

[[upstreams]]
id = "up1"
uri = "socks5://user:pass@10.0.0.1:1080"
"#,
    )
    .unwrap();

    let redacted = config.to_redacted_toml().unwrap();
    // Should parse without error
    let parsed: toml::Value = toml::from_str(&redacted).unwrap();
    assert_eq!(parsed["version"].as_integer(), Some(1));
}

#[cfg(feature = "pproxy-compat")]
#[test]
fn outbound_malformed_credentialed_chain_redacts_credentials() {
    let uri = "socks5://user_a:secret_a@127.0.0.1:1080__http://user_b:secret_b@127.0.0.1:8080__";
    let Err(err) = eggress_embed::outbound::OutboundConnector::from_pproxy_uri(uri) else {
        panic!("malformed chained input must fail")
    };
    let rendered = format!("{err:?} {err}");
    for secret in ["user_a", "secret_a", "user_b", "secret_b"] {
        assert!(
            !rendered.contains(secret),
            "outbound error leaked {secret:?}: {rendered}"
        );
    }
}

#[test]
fn to_redacted_toml_preserves_password_containing_at_sign() {
    // Regression: a raw '@' inside the password must not be treated as
    // the userinfo/host separator. The userinfo separator is the LAST
    // unbracketed '@' after the scheme.
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[upstreams]]
id = "up1"
uri = "socks5://admin:s3cret_p@ssw0rd@10.0.0.1:1080"
"#,
    )
    .unwrap();

    let redacted = config.to_redacted_toml().unwrap();
    assert!(
        !redacted.contains("s3cret_p"),
        "redacted TOML leaked password prefix: {redacted}"
    );
    assert!(
        !redacted.contains("ssw0rd"),
        "redacted TOML leaked password suffix: {redacted}"
    );
    assert!(
        !redacted.contains("admin"),
        "redacted TOML leaked username: {redacted}"
    );
    assert!(redacted.contains("****@10.0.0.1:1080"));
}

#[test]
fn to_redacted_toml_hides_reverse_auth_password_and_env() {
    let server = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[reverse_servers]]
id = "rev-server"
control_bind = "127.0.0.1:0"
external_bind = "127.0.0.1:0"
auth_username = "revuser"
auth_password = "reverse_secret_password"
"#,
    )
    .unwrap();
    let redacted = server.to_redacted_toml().unwrap();
    assert!(!redacted.contains("reverse_secret_password"), "{redacted}");
    assert!(redacted.contains("****"), "{redacted}");

    let env_name = "EGGRESS_EMBED_REVERSE_AUTH_PASSWORD_ENV";
    std::env::set_var(env_name, "env_secret_password");
    let client = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[reverse_clients]]
id = "rev-client"
server_addr = "127.0.0.1:8443"
auth_username = "revuser"
auth_password_env = "EGGRESS_EMBED_REVERSE_AUTH_PASSWORD_ENV"
default_target_host = "127.0.0.1"
default_target_port = 80
"#,
    )
    .unwrap();
    std::env::remove_var(env_name);
    let redacted = client.to_redacted_toml().unwrap();
    assert!(!redacted.contains(env_name), "{redacted}");
    assert!(!redacted.contains("env_secret_password"), "{redacted}");
    assert!(redacted.contains("****"), "{redacted}");
}

#[test]
fn to_redacted_toml_hides_ssr_auth_prefix() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[listeners]]
name = "ssr-in"
bind = "127.0.0.1:0"
protocols = ["ssr"]

[listeners.ssr]
auth_prefix = "ssr_secret_prefix"
"#,
    )
    .unwrap();
    let redacted = config.to_redacted_toml().unwrap();
    assert!(!redacted.contains("ssr_secret_prefix"), "{redacted}");
    assert!(redacted.contains("****"), "{redacted}");
}
