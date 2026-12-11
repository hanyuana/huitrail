use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use aes::Aes128;
use cfb_mode::Decryptor;
use cipher::{AsyncStreamCipher, KeyIvInit};
use sha2::{Digest, Sha256};

use crate::key_store::DpapiKeyVault;
use crate::types::{LocalAccountIdentity, WechatAccountCandidate};

type Aes128CfbDec = Decryptor<Aes128>;

const CIPHER_KEY: &[u8; 16] = b"xwechat_crypt_ke";
const CIPHER_IV: &[u8; 16] = &[0u8; 16];
const FILE_PREFIX_BYTES: usize = 4;
const MAX_CONFIG_BYTES: u64 = 8 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 16 * 1024;

pub fn account_id_hash(account_root: &Path) -> String {
    let normalized = account_root
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase();
    let mut hasher = Sha256::new();
    hasher.update(normalized.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn discover_xwechat_roots() -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();

    // 1. 优先读取微信 4.x 官方配置文件 (%APPDATA%\Tencent\xwechat\config\*.ini)，毫秒级定位自定义缓存盘
    if let Some(roaming) = dirs::config_dir() {
        let cfg_dir = roaming.join("Tencent").join("xwechat").join("config");
        if let Ok(entries) = fs::read_dir(&cfg_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|s| s.to_str()) == Some("ini") {
                    if let Ok(txt) = fs::read_to_string(&p) {
                        let base = PathBuf::from(txt.trim());
                        for candidate in [base.join("xwechat_files"), base] {
                            if candidate.file_name().and_then(|s| s.to_str()).map(|s| s.eq_ignore_ascii_case("xwechat_files")).unwrap_or(false)
                                && candidate.is_dir()
                            {
                                let key = candidate.to_string_lossy().to_lowercase();
                                if seen.insert(key) {
                                    found.push(candidate);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(home) = dirs::home_dir() {
        for rel in [
            PathBuf::from("Documents").join("xwechat_files"),
            PathBuf::from("AppData")
                .join("Roaming")
                .join("Tencent")
                .join("xwechat_files"),
        ] {
            let candidate = home.join(rel);
            if candidate.is_dir() {
                let key = candidate.to_string_lossy().to_lowercase();
                if seen.insert(key) {
                    found.push(candidate);
                }
            }
        }
    }

    #[cfg(windows)]
    {
        let skipped: HashSet<&str> = [
            "$recycle.bin",
            "system volume information",
            "windows",
            "program files",
            "program files (x86)",
            "programdata",
            "recovery",
            "node_modules",
            "target",
        ]
        .into_iter()
        .collect();

        for code in b'C'..=b'Z' {
            let root = PathBuf::from(format!("{}:\\", code as char));
            if !root.exists() {
                continue;
            }
            let mut queue = VecDeque::new();
            queue.push_back((root, 0usize));
            let mut visited = 0usize;

            while let Some((dir, depth)) = queue.pop_front() {
                if depth >= 3 || visited >= 6_000 {
                    continue;
                }
                let Ok(entries) = fs::read_dir(&dir) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let Ok(ft) = entry.file_type() else {
                        continue;
                    };
                    if !ft.is_dir() || ft.is_symlink() {
                        continue;
                    }
                    visited += 1;
                    let name = entry.file_name().to_string_lossy().to_string();
                    let lowered = name.to_lowercase();
                    let full = entry.path();
                    if lowered == "xwechat_files" {
                        let key = full.to_string_lossy().to_lowercase();
                        if seen.insert(key) {
                            found.push(full);
                        }
                        continue;
                    }
                    if depth + 1 < 3 && !skipped.contains(lowered.as_str()) {
                        queue.push_back((full, depth + 1));
                    }
                    if visited >= 6_000 {
                        break;
                    }
                }
            }
        }
    }

    found
}

pub fn discover_accounts_in_root(
    input_path: &Path,
    vault: &DpapiKeyVault,
) -> Vec<WechatAccountCandidate> {
    if !input_path.exists() {
        return Vec::new();
    }

    let is_direct_account = input_path.join("db_storage").is_dir();
    let candidate_dirs: Vec<PathBuf> = if is_direct_account {
        vec![input_path.to_path_buf()]
    } else {
        fs::read_dir(input_path)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join("db_storage").is_dir())
            .collect()
    };

    let data_root = if is_direct_account {
        input_path.parent().unwrap_or(input_path)
    } else {
        input_path
    };
    let identity = read_local_account_identity(data_root);

    let mut out: Vec<WechatAccountCandidate> = candidate_dirs
        .into_iter()
        .map(|account_root| {
            let dir_name = account_root
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let matched_identity = identity.as_ref().filter(|id| {
                account_dir_matches_identity(&dir_name, &id.wxid)
            });

            let has_session_db = account_root
                .join("db_storage")
                .join("session")
                .join("session.db")
                .is_file()
                || account_root.join("db_storage").join("session.db").is_file();

            WechatAccountCandidate {
                id: account_id_hash(&account_root),
                has_saved_db_key: vault.has_key(&account_root),
                has_session_db,
                wxid: matched_identity
                    .map(|i| i.wxid.clone())
                    .or_else(|| derive_account_wxid(&dir_name)),
                nickname: matched_identity.and_then(|i| i.nickname.clone()),
                avatar: matched_identity.and_then(|i| i.avatar.clone()),
                account_root: account_root.to_string_lossy().to_string(),
                directory_name: dir_name,
            }
        })
        .collect();

    out.sort_by(|a, b| {
        let ta = latest_account_activity_ts(Path::new(&a.account_root));
        let tb = latest_account_activity_ts(Path::new(&b.account_root));
        b.has_session_db
            .cmp(&a.has_session_db)
            .then(tb.cmp(&ta))
            .then(a.directory_name.cmp(&b.directory_name))
    });
    out
}

fn latest_account_activity_ts(account_root: &Path) -> u64 {
    let candidates = [
        account_root.join("db_storage").join("session").join("session.db-wal"),
        account_root.join("db_storage").join("session").join("session.db"),
        account_root.to_path_buf(),
    ];
    candidates
        .iter()
        .filter_map(|p| fs::metadata(p).ok()?.modified().ok())
        .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs()))
        .max()
        .unwrap_or(0)
}

pub fn read_local_account_identity(data_root: &Path) -> Option<LocalAccountIdentity> {
    let config_file = data_root.join("all_users").join("config").join("global_config");
    let meta = fs::metadata(&config_file).ok()?;
    if !meta.is_file() || meta.len() <= FILE_PREFIX_BYTES as u64 || meta.len() > MAX_CONFIG_BYTES {
        return None;
    }

    let raw = fs::read(&config_file).ok()?;
    if raw.len() <= FILE_PREFIX_BYTES {
        return None;
    }

    let mut buf = raw[FILE_PREFIX_BYTES..].to_vec();
    Aes128CfbDec::new(CIPHER_KEY.into(), CIPHER_IV.into()).decrypt(&mut buf);

    let fields = collect_mmkv_fields(&buf);
    let wxid = fields.get("mmkv_key_user_name")?.clone();
    if wxid.len() < 3 || wxid.len() > 128 {
        return None;
    }
    if !wxid
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }

    Some(LocalAccountIdentity {
        wxid,
        nickname: fields.get("mmkv_key_nick_name").cloned(),
        avatar: fields
            .get("mmkv_key_head_img_url")
            .map(|u| u.replacen("http://", "https://", 1)),
    })
}

pub fn derive_account_wxid(dir_name: &str) -> Option<String> {
    let trimmed = dir_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.to_ascii_lowercase().starts_with("wxid_") {
        let parts: Vec<&str> = trimmed.split('_').collect();
        if parts.len() >= 2 {
            return Some(format!("{}_{}", parts[0], parts[1]));
        }
        return Some(trimmed.to_string());
    }
    if let Some((prefix, suffix)) = trimmed.rsplit_once('_') {
        if suffix.len() == 4 && suffix.chars().all(|c| c.is_ascii_alphanumeric()) && !prefix.is_empty() {
            return Some(prefix.to_string());
        }
    }
    Some(trimmed.to_string())
}

fn account_dir_matches_identity(dir_name: &str, wxid: &str) -> bool {
    let dir = dir_name.trim().to_ascii_lowercase();
    let id = wxid.trim().to_ascii_lowercase();
    if id.is_empty() {
        return false;
    }
    if dir == id {
        return true;
    }
    if let Some(rest) = dir.strip_prefix(&format!("{id}_")) {
        return rest.len() == 4 && rest.chars().all(|c| c.is_ascii_alphanumeric());
    }
    false
}

fn decode_var_uint(buf: &[u8], offset: usize) -> Option<(usize, usize)> {
    let mut value = 0usize;
    let mut shift = 0u32;
    let mut cursor = offset;
    while cursor < buf.len() && shift <= 28 {
        let byte = buf[cursor];
        value |= ((byte & 0x7f) as usize) << shift;
        cursor += 1;
        if (byte & 0x80) == 0 {
            return Some((value, cursor));
        }
        shift += 7;
    }
    None
}

fn collect_mmkv_fields(buf: &[u8]) -> HashMap<String, String> {
    let wanted = [
        "mmkv_key_user_name",
        "mmkv_key_nick_name",
        "mmkv_key_head_img_url",
    ];
    let mut out = HashMap::new();
    let mut offset = 0usize;

    while offset < buf.len() && out.len() < wanted.len() {
        let Some((key_len, key_start)) = decode_var_uint(buf, offset) else {
            offset += 1;
            continue;
        };
        if !(1..=128).contains(&key_len) || key_start + key_len > buf.len() {
            offset += 1;
            continue;
        }
        let key_bytes = &buf[key_start..key_start + key_len];
        let Ok(key_str) = std::str::from_utf8(key_bytes) else {
            offset += 1;
            continue;
        };
        if !key_str.starts_with("mmkv_key_") || !key_str.bytes().all(|b| (0x20..=0x7e).contains(&b))
        {
            offset += 1;
            continue;
        }
        let Some((val_len, val_start)) = decode_var_uint(buf, key_start + key_len) else {
            offset += 1;
            continue;
        };
        if !(1..=MAX_RECORD_BYTES).contains(&val_len) || val_start + val_len > buf.len() {
            offset += 1;
            continue;
        }
        let val_slice = &buf[val_start..val_start + val_len];
        if wanted.contains(&key_str) {
            if let Some((text_len, text_start)) = decode_var_uint(val_slice, 0) {
                if text_start + text_len == val_slice.len() {
                    if let Ok(text) = std::str::from_utf8(&val_slice[text_start..]) {
                        let cleaned = text.trim_end_matches('\0').trim();
                        if !cleaned.is_empty() {
                            out.insert(key_str.to_string(), cleaned.to_string());
                        }
                    }
                }
            }
        }
        offset = val_start + val_len;
    }

    out
}
