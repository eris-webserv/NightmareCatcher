use cef::*;

use crate::stock_page;

pub const POST: &str = "nc.post";

wrap_v8_handler! {
	struct Post { frame: Frame }
	impl V8Handler {
		fn execute(&self, _name: Option<&CefString>, _object: Option<&mut V8Value>, arguments: Option<&[Option<V8Value>]>,
			retval: Option<&mut Option<V8Value>>, _exception: Option<&mut CefString>) -> i32 {
			let text = arguments.and_then(|a| a.first()).and_then(Option::as_ref).filter(|v| v.is_string() != 0)
				.map(|v| CefString::from(&v.string_value()).to_string());
			if let Some(text) = text.filter(|t| t.len() <= 1 << 22)
				&& let Some(mut message) = process_message_create(Some(&POST.into()))
				&& let Some(args) = message.argument_list()
			{
				args.set_string(0, Some(&text.as_str().into()));
				self.frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
			}
			if let Some(retval) = retval {
				*retval = v8_value_create_undefined();
			}
			1
		}
	}
}

wrap_render_process_handler! {
	struct Renderer {}
	impl RenderProcessHandler {
		fn on_context_created(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, context: Option<&mut V8Context>) {
			let (Some(frame), Some(context)) = (frame, context) else { return };
			if !stock_page(frame) {
				return;
			}
			// webview2 gives every page window.chrome.webview natively; cef doesn't
			let Some(global) = context.global() else { return };
			let attr = V8Propertyattribute::default();
			let mut chrome = global.value_bykey(Some(&"chrome".into())).filter(|v| v.is_object() != 0)
				.or_else(|| v8_value_create_object(None, None));
			let (Some(chrome), Some(mut webview)) = (chrome.as_mut(), v8_value_create_object(None, None)) else { return };
			let mut handler = Post::new(frame.clone());
			if let Some(mut post) = v8_value_create_function(Some(&"postMessage".into()), Some(&mut handler)) {
				webview.set_value_bykey(Some(&"postMessage".into()), Some(&mut post), attr);
			}
			chrome.set_value_bykey(Some(&"webview".into()), Some(&mut webview), attr);
			global.set_value_bykey(Some(&"chrome".into()), Some(chrome), attr);
		}
	}
}

wrap_browser_process_handler! {
	struct BrowserProcess {}
	impl BrowserProcessHandler {
		fn on_already_running_app_relaunch(&self, _command_line: Option<&mut CommandLine>, _current_directory: Option<&CefString>) -> i32 { 1 }
		#[cfg(target_os = "macos")]
		fn on_schedule_message_pump_work(&self, delay_ms: i64) { crate::mac::schedule(delay_ms) }
	}
}

wrap_app! {
	pub struct Bridge { debug_port: u16, software: bool, adapter_luid: Option<String> }
	impl App {
		fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) {
			if let Some(registrar) = registrar {
				registrar.add_custom_scheme(Some(&"byond".into()),
					*SchemeOptions::CORS_ENABLED.as_ref() as i32 | *SchemeOptions::FETCH_ENABLED.as_ref() as i32 | *SchemeOptions::SECURE.as_ref() as i32);
			}
		}
		fn on_before_command_line_processing(&self, _process: Option<&CefString>, command_line: Option<&mut CommandLine>) {
			let Some(command_line) = command_line else { return };
			command_line.append_switch(Some(&"disable-extensions".into()));
			command_line.append_switch(Some(&"disable-ipc-flooding-protection".into()));
			command_line.append_switch_with_value(Some(&"autoplay-policy".into()), Some(&"no-user-gesture-required".into()));
			if crate::clipboard::hosted() {
				command_line.append_switch(Some(&"nc-host-clipboard".into()));
			}
			// ad-hoc signed builds would ask for "Chromium Safe Storage" keychain access on every rebuild
			#[cfg(target_os = "macos")]
			command_line.append_switch(Some(&"use-mock-keychain".into()));
			// chrome clones its .app at startup and spawns a detached helper to delete the clone later. that helper
			// doesn't get the main-bundle-path switch, so inside BYOLD.app it crashes looking for the framework
			#[cfg(target_os = "macos")]
			command_line.append_switch_with_value(Some(&"disable-features".into()), Some(&"MacAppCodeSignClone".into()));
			if self.debug_port != 0 {
				command_line.append_switch_with_value(Some(&"remote-debugging-address".into()), Some(&"127.0.0.1".into()));
			}
			if self.software {
				command_line.append_switch(Some(&"disable-gpu".into()));
			}
			// keeps CEF's GPU process on the same adapter as ours, or OpenSharedHandle fails on two-GPU laptops
			if let Some(luid) = &self.adapter_luid {
				command_line.append_switch_with_value(Some(&"use-adapter-luid".into()), Some(&luid.as_str().into()));
			}
		}
		fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
			Some(BrowserProcess::new())
		}
		fn render_process_handler(&self) -> Option<RenderProcessHandler> {
			Some(Renderer::new())
		}
	}
}
