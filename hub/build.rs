fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        static_vcruntime::metabuild();
        winresource::WindowsResource::new().set_icon("../client/ui/icon.ico").compile().expect("could not embed the exe icon");
    }
}
