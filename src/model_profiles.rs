use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

#[derive(Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ModelProfiles {
    pub common: Map<String, Value>,
    pub models: BTreeMap<PathBuf, Map<String, Value>>,
}

impl ModelProfiles {
    pub fn get(&self, path: &Path) -> Option<&Map<String, Value>> {
        self.models.get(&model_key(path))
    }

    pub fn set(&mut self, model: Option<&Path>, options: Map<String, Value>) {
        match model.map(model_key) {
            Some(path) if options.is_empty() => { self.models.remove(&path); }
            Some(path) => { self.models.insert(path, options); }
            None => self.common = options,
        }
    }

    pub fn resolve(&self, path: &Path, request: &Value) -> Value {
        let mut options = self.common.clone();
        if let Some(model) = self.get(path) { options.extend(model.clone()); }
        if let Some(request) = request.as_object() {
            options.extend(request.iter().filter(|(_, value)| !value.is_null()).map(|(key, value)| (key.clone(), value.clone())));
        }
        Value::Object(options)
    }
}

fn model_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).or_else(|_| std::path::absolute(path)).unwrap_or_else(|_| path.to_path_buf())
}
