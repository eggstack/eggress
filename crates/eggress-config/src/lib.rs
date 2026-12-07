pub mod compile;
pub mod error;
pub mod file;
pub mod model;
pub mod validate;

pub use compile::RuntimeConfig;
pub use error::{ConfigError, ConfigWarning};

pub fn load_and_validate(path: &str) -> Result<RuntimeConfig, ConfigError> {
    let contents = file::load_config_file(path)?;
    validate_and_compile_toml(&contents)
}

/// Parse a TOML config string and run the shared validation prefix.
///
/// Both in-memory compile entry points reject unsupported schema versions and
/// fold every validation error into one [`ConfigError::validation`] value
/// before compiling, so they agree by construction.
fn parse_and_validate(toml_str: &str) -> Result<model::ConfigFile, ConfigError> {
    let config: model::ConfigFile = toml::from_str(toml_str)?;
    if let Some(version) = config.version {
        if version != 1 {
            return Err(ConfigError::UnsupportedVersion(version));
        }
    }
    validate::validate_config(&config).map_err(|errors| {
        let messages: Vec<String> = errors
            .iter()
            .map(std::string::ToString::to_string)
            .collect();
        ConfigError::validation("config", &messages.join("; "))
    })?;
    Ok(config)
}

/// Parse, validate, and compile a TOML config string in memory.
///
/// This is the shared boundary for compatibility startup paths that produce
/// TOML in-process rather than reading a file on disk. The canonical config
/// validation boundary is identical to file-backed startup: parse, version
/// check, validate, compile.
pub fn validate_and_compile_toml(toml_str: &str) -> Result<RuntimeConfig, ConfigError> {
    let config = parse_and_validate(toml_str)?;
    compile::compile_config(&config)
}

/// Load, validate, and compile a config file, also returning security warnings.
///
/// Security warnings do not prevent the config from loading but indicate
/// potentially dangerous configurations that should be reviewed.
pub fn load_and_validate_with_warnings(
    path: &str,
) -> Result<(RuntimeConfig, Vec<ConfigWarning>), ConfigError> {
    let contents = file::load_config_file(path)?;
    validate_and_compile_toml_with_warnings(&contents)
}

/// Parse, validate, and compile a TOML config string in memory, also
/// returning security warnings.
///
/// This is the in-memory equivalent of [`load_and_validate_with_warnings`],
/// used by compatibility startup paths that produce TOML in-process.
pub fn validate_and_compile_toml_with_warnings(
    toml_str: &str,
) -> Result<(RuntimeConfig, Vec<ConfigWarning>), ConfigError> {
    let config = parse_and_validate(toml_str)?;
    let mut warnings = validate::validate_config_security(&config);
    if config.version.is_none() {
        warnings.push(ConfigWarning {
            path: "version".to_string(),
            message:
                "config version is omitted; add `version = 1` to make the schema contract explicit"
                    .to_string(),
        });
    }
    let rt = compile::compile_config(&config)?;
    Ok((rt, warnings))
}

#[cfg(test)]
mod tests;
