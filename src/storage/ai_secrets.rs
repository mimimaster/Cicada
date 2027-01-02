use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::storage::settings::{ensure_private_dir, set_private_file};

const AI_SECRETS_FILE: &str = "ai_secrets.json";

/// Stores per-domain access tokens outside `settings.json`.
/// On Unix, enforced with `0600` permissions; on Windows, relies on user-profile ACLs
/// until DPAPI protection is added in a follow-up phase.
#[derive(Debug, Clone, Default)]
pub struct AiSecrets {
    tokens: HashMap<String, String>,
}

impl AiSecrets {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(AI_SECRETS_FILE);
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let tokens = serde_json::from_str::<HashMap<String, String>>(&raw).unwrap_or_default();
        Self { tokens }
    }

    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        ensure_private_dir(data_dir)?;
        let path = data_dir.join(AI_SECRETS_FILE);
        let tmp = data_dir.join(format!("{AI_SECRETS_FILE}.tmp"));
        let json = serde_json::to_string_pretty(&self.tokens)
            .map_err(|_| "序列化凭证文件失败".to_string())?;
        fs::write(&tmp, json.as_bytes()).map_err(|_| "写入临时凭证文件失败".to_string())?;
        set_private_file(&tmp);
        fs::rename(&tmp, &path).map_err(|_| "保存凭证文件失败".to_string())?;
        set_private_file(&path);
        Ok(())
    }

    pub fn get(&self, domain_id: &str) -> Option<&str> {
        self.tokens
            .get(domain_id)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

    pub fn has(&self, domain_id: &str) -> bool {
        self.get(domain_id).is_some()
    }

    pub fn set(&mut self, domain_id: String, token: String) {
        let trimmed = token.trim().to_string();
        if trimmed.is_empty() {
            self.tokens.remove(&domain_id);
        } else {
            self.tokens.insert(domain_id, trimmed);
        }
    }

    pub fn remove(&mut self, domain_id: &str) {
        self.tokens.remove(domain_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_remove_secrets() {
        let dir = std::env::temp_dir().join(format!("cicada-ai-secrets-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut secrets = AiSecrets::default();
        secrets.set("dom-1".to_string(), "tok_test_value".to_string());
        secrets.save(&dir).expect("save");

        let loaded = AiSecrets::load(&dir);
        assert_eq!(loaded.get("dom-1"), Some("tok_test_value"));
        assert!(!loaded.has("dom-2"));

        let mut updated = loaded;
        updated.remove("dom-1");
        updated.save(&dir).expect("save remove");
        assert!(!AiSecrets::load(&dir).has("dom-1"));

        let _ = fs::remove_dir_all(&dir);
    }
}
