fn main() {
    println!("cargo::rerun-if-env-changed=ADDERALL_BUNDLE");
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("offline.zip");
    if let Some(path) = std::env::var_os("ADDERALL_BUNDLE") {
        println!("cargo::rerun-if-changed={}", std::path::Path::new(&path).display());
        std::fs::copy(path, output).expect("copy offline bundle");
    } else { std::fs::write(output, []).expect("create empty development bundle"); }
}
