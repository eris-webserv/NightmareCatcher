fn main() {
	match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
		Ok("linux") => println!("cargo::rustc-link-arg-bins=-Wl,-rpath,$ORIGIN"),
		Ok("windows") => {
			static_vcruntime::metabuild();
			winresource::WindowsResource::new().set_icon("ui/icon.ico").compile().expect("could not embed the exe icon");
		}
		_ => {}
	}
}
