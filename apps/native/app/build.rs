fn main() {
    println!("cargo:rerun-if-changed=../packaging");
    println!("cargo:rerun-if-env-changed=RS3_VERSION");
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        let version = std::env::var("RS3_VERSION").unwrap_or("0.0.0".into());
        let numbers = version.split('-').next().unwrap_or_default().split('.').chain(["0"]).take(4).collect::<Vec<_>>().join(",");
        let macros = [format!("VERSION=\"{version}\""), format!("NUMBERS={numbers}")];
        embed_resource::compile("../packaging/windows/rs3-native.rc", macros).manifest_optional().unwrap();
    }
}
