fn main() {
	match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
		Ok("linux") => println!("cargo::rustc-link-arg-bins=-Wl,-rpath,$ORIGIN"),
		Ok("windows") => {
			if !std::env::var("CARGO_CFG_TARGET_FEATURE").is_ok_and(|f| f.split(',').any(|f| f == "crt-static")) {
				static_vcruntime::metabuild();
			}
			winresource::WindowsResource::new().set_icon("ui/icon.ico").compile().expect("could not embed the exe icon");
		}
		_ => {}
	}
}
