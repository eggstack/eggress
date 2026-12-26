#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Treat the input as TOML, parse it, and compile any accepted config.
    // Neither step may panic, loop unboundedly, or allocate without bound.

    let text = match std::str::from_utf8(data) {
        Ok(s) => s,
        Err(_) => return,
    };

    let config: Result<eggress_config::model::ConfigFile, _> = toml::from_str(text);
    if let Ok(config) = config {
        let _ = eggress_config::compile::compile_config(&config);
    }
});
