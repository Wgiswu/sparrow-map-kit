//! 凭据管理（Windows 凭据管理器封装 + 测试用内存模式）。

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use smk_core::{AppError, ErrorCode};
use std::collections::HashMap;
use std::sync::Arc;

const SERVICE_NAME: &str = "SparrowMapKit";

/// 预定义凭据名称列表（见附录 E）。
pub const KNOWN_CREDENTIALS: &[&str] = &["tianditu", "amap_web", "cds", "earthdata"];

/// 凭据配置状态（永不返回明文）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct CredentialStatus {
    /// 凭据名称
    pub name: String,
    /// 是否已设置
    pub is_set: bool,
}

/// 凭据存储：默认读写系统凭据管理器；测试时可切换为内存存储。
#[derive(Clone, Debug)]
pub struct CredStore {
    in_memory: Option<Arc<RwLock<HashMap<String, String>>>>,
}

impl Default for CredStore {
    fn default() -> Self {
        Self::system()
    }
}

impl CredStore {
    /// 使用系统凭据管理器（Windows Credential Manager）。
    #[must_use]
    pub fn system() -> Self {
        Self { in_memory: None }
    }

    /// 使用纯内存存储（仅用于自动化测试，避免污染系统凭据库）。
    #[must_use]
    pub fn in_memory() -> Self {
        Self {
            in_memory: Some(Arc::new(RwLock::new(HashMap::new()))),
        }
    }

    /// 读取凭据明文（仅在内存中短暂停留，禁止写入日志或 spec）。
    #[must_use]
    pub fn get(&self, name: &str) -> Option<String> {
        if let Some(mem) = &self.in_memory {
            return mem.read().get(name).cloned();
        }
        let entry = keyring::Entry::new(SERVICE_NAME, name).ok()?;
        entry.get_password().ok().filter(|s| !s.is_empty())
    }

    /// 保存或更新凭据。
    pub fn set(&self, name: &str, secret: &str) -> Result<(), AppError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "凭据名称不能为空",
            ));
        }
        if secret.trim().is_empty() {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "凭据内容不能为空",
            ));
        }
        if let Some(mem) = &self.in_memory {
            mem.write().insert(name.to_owned(), secret.to_owned());
            return Ok(());
        }
        let entry = keyring::Entry::new(SERVICE_NAME, name)
            .map_err(|e| AppError::internal(format!("创建凭据项失败: {e}")))?;
        entry
            .set_password(secret)
            .map_err(|e| AppError::internal(format!("写入系统凭据失败: {e}")))?;
        Ok(())
    }

    /// 删除指定凭据。
    pub fn delete(&self, name: &str) -> Result<(), AppError> {
        if let Some(mem) = &self.in_memory {
            mem.write().remove(name);
            return Ok(());
        }
        let entry = keyring::Entry::new(SERVICE_NAME, name)
            .map_err(|e| AppError::internal(format!("创建凭据项失败: {e}")))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(AppError::internal(format!("删除系统凭据失败: {e}"))),
        }
    }

    /// 列出全部已知凭据的配置状态。
    #[must_use]
    pub fn status(&self) -> Vec<CredentialStatus> {
        KNOWN_CREDENTIALS
            .iter()
            .map(|&name| CredentialStatus {
                name: name.to_owned(),
                is_set: self.get(name).is_some(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_cred_roundtrip() {
        let store = CredStore::in_memory();
        assert_eq!(store.get("tianditu"), None);
        store.set("tianditu", "secret-tk").expect("set");
        assert_eq!(store.get("tianditu").as_deref(), Some("secret-tk"));
        assert!(
            store
                .status()
                .iter()
                .any(|s| s.name == "tianditu" && s.is_set)
        );
        store.delete("tianditu").expect("delete");
        assert_eq!(store.get("tianditu"), None);
    }
}
