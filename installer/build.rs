fn main() {
    println!("cargo::rerun-if-env-changed=ADDERALL_BUNDLE");
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("offline.zip");
    if let Some(path) = std::env::var_os("ADDERALL_BUNDLE") {
        println!("cargo::rerun-if-changed={}", std::path::Path::new(&path).display());
        std::fs::copy(path, output).expect("copy offline bundle");
    } else { std::fs::write(output, []).expect("create empty development bundle"); }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        if !std::env::var("CARGO_CFG_TARGET_FEATURE").is_ok_and(|f| f.split(',').any(|f| f == "crt-static")) {
            static_vcruntime::metabuild();
        }
        winresource::WindowsResource::new().set_icon("../client/ui/icon.ico").compile().expect("could not embed the exe icon");
    }
}
