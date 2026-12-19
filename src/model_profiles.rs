use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

#[derive(Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ModelProfiles {
    pub common: Map<String, Value>,
    pub models: BTreeMap<PathBuf, Map<String, Value>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    routes: BTreeMap<PathBuf, BTreeMap<String, Map<String, Value>>>,
}

impl ModelProfiles {
    pub fn get(&self, path: &Path, alias: Option<&str>) -> Option<&Map<String, Value>> {
        let key = model_key(path);
        alias.and_then(|a| self.routes.get(&key)?.get(a)).or_else(|| self.models.get(&key))
    }

    pub fn set(&mut self, model: Option<(&Path, Option<&str>)>, options: Map<String, Value>) {
        if let Some((path, Some(alias))) = model {
            // An empty override must also mask a legacy file-wide profile for this alias.
            self.routes.entry(model_key(path)).or_default().insert(alias.to_owned(), options);
            return;
        }
        match model.map(|(p, _)| model_key(p)) {
            Some(path) if options.is_empty() => { self.models.remove(&path); }
            Some(path) => { self.models.insert(path, options); }
            None => self.common = options,
        }
    }

    pub fn resolve(&self, path: &Path, alias: Option<&str>, request: &Value) -> Value {
        let mut options = self.common.clone();
        if let Some(model) = self.get(path, alias) { options.extend(model.clone()); }
        if let Some(request) = request.as_object() {
            options.extend(request.iter().filter(|(_, value)| !value.is_null()).map(|(key, value)| (key.clone(), value.clone())));
        }
        Value::Object(options)
    }
}

fn model_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).or_else(|_| std::path::absolute(path)).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_profile_and_aliases_survive_reload() {
        let path = Path::new("shared.gguf");
        let mut profiles: ModelProfiles = serde_json::from_value(json!({
            "common": {"ctx": 512}, "models": {(model_key(path).to_str().unwrap()): {"ctx": 1024}}
        })).unwrap();
        profiles.set(Some((path, Some("text"))), Map::new());
        profiles.set(Some((path, Some("vision"))), serde_json::from_value(json!({"ctx": 2048})).unwrap());
        let saved: ModelProfiles = serde_json::from_slice(&serde_json::to_vec(&profiles).unwrap()).unwrap();
        for (alias, ctx) in [(None, 1024), (Some("other"), 1024), (Some("text"), 512), (Some("vision"), 2048)] {
            assert_eq!(saved.resolve(path, alias, &Value::Null)["ctx"], ctx);
            assert_eq!(saved.resolve(path, alias, &json!({"ctx": 4096}))["ctx"], 4096);
        }
    }
}
