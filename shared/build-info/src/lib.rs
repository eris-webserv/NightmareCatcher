use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BuildInfo {
    pub code: String,
    pub flags: Vec<String>,
}

impl BuildInfo {
    pub fn new(code: impl Into<String>, flags: &[&str]) -> Self {
        Self { code: code.into(), flags: flags.iter().map(|flag| (*flag).into()).collect() }
    }

    pub fn has(&self, flag: &str) -> bool { self.flags.iter().any(|value| value == flag) }

    pub fn print(&self) {
        println!("{}", serde_json::json!({ "code": self.code, "flags": self.flags, "version": self.to_string() }));
    }
}

impl std::fmt::Display for BuildInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "v{}[{}]", self.code, self.flags.join(","))
    }
}

#[macro_export]
macro_rules! flags {
    ($($feature:literal),* $(,)?) => {
        &[$(#[cfg(feature = $feature)] $feature),*]
    };
}
