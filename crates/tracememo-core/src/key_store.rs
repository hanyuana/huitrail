use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use base64::Engine;
use parking_lot::RwLock;

use crate::discovery::account_id_hash;

/// 本机数据库密钥保险箱：在 Windows 上通过系统 DPAPI (`CryptProtectData`) 加密存储，
/// 绑定当前登录 Windows 账户，无需用户手动记住或重复输入 64 位十六进制数据库密钥。
pub struct DpapiKeyVault {
    storage_file: PathBuf,
    cache: RwLock<HashMap<String, String>>,
}

impl DpapiKeyVault {
    pub fn new(app_data_dir: &Path) -> Result<Self> {
        fs::create_dir_all(app_data_dir)?;
        let storage_file = app_data_dir.join("db_keys.dpapi.json");
        let existing: HashMap<String, String> = if storage_file.is_file() {
            fs::read_to_string(&storage_file)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default()
        } else {
            HashMap::new()
        };
        Ok(Self {
            storage_file,
            cache: RwLock::new(existing),
        })
    }

    pub fn has_key(&self, account_root: &Path) -> bool {
        let id = account_id_hash(account_root);
        self.cache.read().contains_key(&id)
    }

    /// 返回保险箱中已保存的所有候选 64 位密钥（用于在多账号目录下通过 Page 1 HMAC 自动找回匹配密钥）
    pub fn all_saved_keys(&self) -> Vec<String> {
        let values: Vec<String> = self.cache.read().values().cloned().collect();
        let mut out = Vec::new();
        for encoded in values {
            if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(encoded) {
                if let Ok(plain) = unprotect_bytes(&raw) {
                    if let Ok(s) = String::from_utf8(plain) {
                        let k = s.trim().to_string();
                        if k.len() == 64 && !out.contains(&k) {
                            out.push(k);
                        }
                    }
                }
            }
        }
        out
    }

    pub fn load_key(&self, account_root: &Path) -> Result<Option<String>> {
        let id = account_id_hash(account_root);
        let Some(encoded) = self.cache.read().get(&id).cloned() else {
            return Ok(None);
        };
        let raw = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .context("解码密钥密文失败")?;
        let plain = unprotect_bytes(&raw)?;
        let key = String::from_utf8(plain)?.trim().to_string();
        Ok(Some(key))
    }

    pub fn save_key(&self, account_root: &Path, hex_key: &str) -> Result<()> {
        let normalized = hex_key.trim().trim_start_matches("0x").to_ascii_lowercase();
        if normalized.len() != 64 || !normalized.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(anyhow!("无效的微信数据库密钥格式（需为 64 位十六进制字符串）"));
        }
        let sealed = protect_bytes(normalized.as_bytes())?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(sealed);
        let id = account_id_hash(account_root);
        {
            let mut guard = self.cache.write();
            guard.insert(id, encoded);
            let serialized = serde_json::to_string_pretty(&*guard)?;
            fs::write(&self.storage_file, serialized)?;
        }
        Ok(())
    }
}

#[cfg(windows)]
fn protect_bytes(plain: &[u8]) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };

    // SAFETY: Valid input blob and output struct pointer; freed immediately via LocalFree.
    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            null(),
            null(),
            null_mut(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err(anyhow!("Windows DPAPI 加密失败"));
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
    let vec = slice.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as *mut _);
    }
    Ok(vec)
}

#[cfg(not(windows))]
fn protect_bytes(plain: &[u8]) -> Result<Vec<u8>> {
    Ok(plain.to_vec())
}

#[cfg(windows)]
fn unprotect_bytes(cipher: &[u8]) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cipher.len() as u32,
        pbData: cipher.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };

    // SAFETY: Valid input blob; output buffer owned and freed via LocalFree.
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            null_mut(),
            null(),
            null_mut(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err(anyhow!("Windows DPAPI 解密失败"));
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
    let vec = slice.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as *mut _);
    }
    Ok(vec)
}

#[cfg(not(windows))]
fn unprotect_bytes(cipher: &[u8]) -> Result<Vec<u8>> {
    Ok(cipher.to_vec())
}
