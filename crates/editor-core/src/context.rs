//! Context keys: named values that `when` clauses test, such as `editorTextFocus`.

use std::collections::HashMap;

use serde_json::Value;

#[derive(Clone, Debug, Default)]
pub struct ContextKeys {
    values: HashMap<String, Value>,
}

impl ContextKeys {
    pub fn set(&mut self, key: &str, value: impl Into<Value>) {
        self.values.insert(key.to_string(), value.into());
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    /// Platform keys VS Code always defines.
    pub fn with_platform() -> Self {
        let mut keys = Self::default();

        keys.set("isWindows", cfg!(windows));

        keys.set("isMac", cfg!(target_os = "macos"));

        keys.set("isLinux", cfg!(target_os = "linux"));

        keys.set("isWeb", false);

        keys
    }
}
