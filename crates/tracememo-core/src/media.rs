use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use aes::cipher::{BlockDecrypt, KeyInit};
use aes::Aes128;
use chrono::{Datelike, Local, TimeZone};
use md5::{Digest as _, Md5};

const V2_DAT_MAGIC: [u8; 6] = [0x07, 0x08, 0x56, 0x32, 0x08, 0x07];

#[derive(Debug, Clone)]
pub struct V4ImageCipher {
    pub xor_key: u8,
    pub aes_key: Option<[u8; 16]>,
}

impl V4ImageCipher {
    /// 自动从本机微信 `kvcomm/*.statistic` 与样本 `_t.dat` 推导并验证图片密钥（无需内存扫描）
    pub fn auto_derive(account_root: &Path, wxid: &str) -> Option<Self> {
        let attach_root = account_root.join("msg").join("attach");
        let (sample_cipher, voted_xor) = sample_v2_template(&attach_root);
        let codes = collect_kvcomm_codes(account_root);
        let clean_wxid = normalize_v4_wxid(wxid, account_root);

        if let Some(block16) = sample_cipher {
            for &code in &codes {
                let candidate_xor = (code & 0xFF) as u8;
                if let Some(vx) = voted_xor {
                    if candidate_xor != vx {
                        continue;
                    }
                }
                let mut md5 = Md5::new();
                md5.update(format!("{code}{clean_wxid}").as_bytes());
                let digest_hex = hex::encode(md5.finalize());
                let mut key16 = [0u8; 16];
                key16.copy_from_slice(&digest_hex.as_bytes()[..16]);
                if verify_aes_block(&key16, &block16) {
                    return Some(Self {
                        xor_key: candidate_xor,
                        aes_key: Some(key16),
                    });
                }
            }
        }

        voted_xor.map(|xor_key| Self { xor_key, aes_key: None })
    }
}

fn normalize_v4_wxid(wxid: &str, account_root: &Path) -> String {
    let raw = if !wxid.trim().is_empty() {
        wxid.trim().to_string()
    } else {
        account_root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    if let Some(idx) = raw.rfind('_') {
        let suffix = &raw[idx + 1..];
        if suffix.len() == 4 && suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return raw[..idx].to_string();
        }
    }
    raw
}

fn collect_kvcomm_codes(account_root: &Path) -> Vec<u32> {
    let mut dirs = Vec::new();
    for env_key in ["APPDATA", "LOCALAPPDATA"] {
        if let Ok(base) = std::env::var(env_key) {
            let tx = PathBuf::from(base).join("Tencent");
            if let Ok(entries) = fs::read_dir(tx.join("xwechat")) {
                for e in entries.flatten() {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.starts_with("net") {
                        dirs.push(e.path().join("kvcomm"));
                    }
                }
            }
            dirs.push(tx.join("xwechat_files").join("app_data").join("net").join("kvcomm"));
        }
    }
    let mut cur = Some(account_root);
    for _ in 0..4 {
        let Some(p) = cur else { break };
        dirs.push(p.join("net").join("kvcomm"));
        cur = p.parent();
    }

    let mut codes = HashSet::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if !fname.ends_with(".statistic") {
                continue;
            }
            for token in fname.trim_end_matches(".statistic").split('_') {
                if let Ok(n) = token.parse::<u32>() {
                    if n > 0 {
                        codes.insert(n);
                        break;
                    }
                }
            }
        }
    }
    codes.into_iter().collect()
}

fn sample_v2_template(attach_root: &Path) -> (Option<[u8; 16]>, Option<u8>) {
    let mut samples = Vec::new();
    collect_sample_dats(attach_root, &mut samples, 28, 0);
    let mut cipher_block = None;
    let mut votes: HashMap<u8, usize> = HashMap::new();
    for p in samples {
        let Ok(bytes) = fs::read(&p) else { continue };
        if bytes.len() >= 32 && bytes[..6] == V2_DAT_MAGIC {
            if cipher_block.is_none() {
                let mut blk = [0u8; 16];
                blk.copy_from_slice(&bytes[15..31]);
                cipher_block = Some(blk);
            }
            let x = bytes[bytes.len() - 2];
            let y = bytes[bytes.len() - 1];
            let k = x ^ 0xFF;
            if k == (y ^ 0xD9) {
                *votes.entry(k).or_insert(0) += 1;
            }
        }
    }
    let best_xor = votes.into_iter().max_by_key(|(_, c)| *c).map(|(k, _)| k);
    (cipher_block, best_xor)
}

fn collect_sample_dats(dir: &Path, out: &mut Vec<PathBuf>, max: usize, depth: usize) {
    if out.len() >= max || depth > 5 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        if out.len() >= max {
            break;
        }
        let p = e.path();
        if p.is_dir() {
            collect_sample_dats(&p, out, max, depth + 1);
        } else if p
            .file_name()
            .and_then(|s| s.to_str())
            .map(|n| n.ends_with("_t.dat") || n.ends_with("_t_W.dat"))
            .unwrap_or(false)
        {
            out.push(p);
        }
    }
}

fn is_known_image_magic(b: &[u8]) -> bool {
    if b.len() < 4 {
        return false;
    }
    b.starts_with(&[0xFF, 0xD8, 0xFF])
        || b.starts_with(&[0x89, 0x50, 0x4E, 0x47])
        || b.starts_with(b"RIFF")
        || b.starts_with(b"GIF8")
        || b.starts_with(b"BM")
}

fn verify_aes_block(key16: &[u8; 16], cipher16: &[u8; 16]) -> bool {
    let Ok(cipher) = Aes128::new_from_slice(key16) else {
        return false;
    };
    let mut block = aes::Block::clone_from_slice(cipher16);
    cipher.decrypt_block(&mut block);
    let b = block.as_slice();
    is_known_image_magic(b) || b.starts_with(b"wxgf")
}

pub fn decrypt_wechat_dat_bytes(bytes: &[u8], cipher: &V4ImageCipher) -> Option<Vec<u8>> {
    if is_known_image_magic(bytes) {
        return Some(bytes.to_vec());
    }
    // WeChat 4.x V2 混合加密头 (\x07\x08V2\x08\x07)
    if bytes.len() >= 15 && bytes[..6] == V2_DAT_MAGIC {
        let aes_key = cipher.aes_key.as_ref()?;
        let aes_size = i32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]).max(0) as usize;
        let xor_size = i32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]).max(0) as usize;
        let payload = &bytes[15..];
        let rem = aes_size % 16;
        let aligned_aes = if aes_size == 0 { 0 } else { aes_size + (16 - rem) };
        if aligned_aes > payload.len() {
            return None;
        }

        let mut plain_head = Vec::with_capacity(aligned_aes);
        if aligned_aes > 0 {
            let aes128 = Aes128::new_from_slice(aes_key).ok()?;
            for chunk in payload[..aligned_aes].chunks_exact(16) {
                let mut blk = aes::Block::clone_from_slice(chunk);
                aes128.decrypt_block(&mut blk);
                plain_head.extend_from_slice(&blk);
            }
            // 移除 PKCS#7 padding
            let pad = *plain_head.last()? as usize;
            if pad == 0 || pad > 16 || pad > plain_head.len() {
                return None;
            }
            if !plain_head[plain_head.len() - pad..].iter().all(|&b| b as usize == pad) {
                return None;
            }
            plain_head.truncate(plain_head.len() - pad);
        }

        let remaining = &payload[aligned_aes..];
        if xor_size > remaining.len() {
            return None;
        }
        let raw_len = remaining.len() - xor_size;
        let mut out = Vec::with_capacity(plain_head.len() + remaining.len());
        out.extend_from_slice(&plain_head);
        out.extend_from_slice(&remaining[..raw_len]);
        for &b in &remaining[raw_len..] {
            out.push(b ^ cipher.xor_key);
        }

        let unwrapped = unwrap_wxgf_embedded(&out);
        if is_known_image_magic(unwrapped) {
            return Some(unwrapped.to_vec());
        }
        return None;
    }

    // 兼容旧版纯单字节 XOR .dat
    if bytes.len() >= 16 {
        let head4: [u8; 4] = [
            bytes[0] ^ cipher.xor_key,
            bytes[1] ^ cipher.xor_key,
            bytes[2] ^ cipher.xor_key,
            bytes[3] ^ cipher.xor_key,
        ];
        if is_known_image_magic(&head4) {
            return Some(bytes.iter().map(|&b| b ^ cipher.xor_key).collect());
        }
    }
    None
}

fn unwrap_wxgf_embedded(buf: &[u8]) -> &[u8] {
    if buf.len() < 20 || !buf.starts_with(b"wxgf") {
        return buf;
    }
    let scan_limit = buf.len().saturating_sub(8).min(4096);
    for i in 4..scan_limit {
        if buf[i..].starts_with(&[0xFF, 0xD8, 0xFF]) || buf[i..].starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
            return &buf[i..];
        }
    }
    buf
}

pub fn find_session_dat_candidates(
    account_root: &Path,
    session_id: &str,
    create_time: i64,
    keys: &[String],
    prefer_thumb: bool,
) -> Vec<PathBuf> {
    let mut md5 = Md5::new();
    md5.update(session_id.as_bytes());
    let sess_md5 = hex::encode(md5.finalize());

    let pref_month = Local
        .timestamp_opt(create_time, 0)
        .single()
        .map(|dt| format!("{:04}-{:02}", dt.year(), dt.month()))
        .unwrap_or_default();

    let suffixes: &[&str] = if prefer_thumb {
        &["_t.dat", "_t_W.dat", "_t_M.dat", "_b.dat", "_w.dat", "_c.dat", ".dat", "_W.dat", "_M.dat", "_h.dat", "_hd.dat"]
    } else {
        &["_hd.dat", "_h.dat", ".dat", "_W.dat", "_M.dat", "_t.dat", "_t_W.dat", "_b.dat"]
    };

    let mut out = Vec::new();
    // 1) cache/<YYYY-MM>/Message/<sess_md5>/Bubble
    let cache_root = account_root.join("cache");
    for month in list_months_prioritized(&cache_root, &pref_month) {
        let bubble = cache_root.join(&month).join("Message").join(&sess_md5).join("Bubble");
        if bubble.is_dir() {
            for k in keys {
                let stem = strip_dat_suffix(k);
                for sfx in &["_b.dat", "_w.dat", "_c.dat", "_t.dat"] {
                    let p = bubble.join(format!("{stem}{sfx}"));
                    if p.is_file() {
                        out.push(p);
                    }
                }
            }
        }
    }

    // 2) msg/attach/<sess_md5>/<YYYY-MM>/Img
    let sess_attach = account_root.join("msg").join("attach").join(&sess_md5);
    for month in list_months_prioritized(&sess_attach, &pref_month) {
        for sub in ["Img", "Image"] {
            let img_dir = sess_attach.join(&month).join(sub);
            if !img_dir.is_dir() {
                continue;
            }
            for k in keys {
                let stem = strip_dat_suffix(k);
                for sfx in suffixes {
                    let p = img_dir.join(format!("{stem}{sfx}"));
                    if p.is_file() {
                        out.push(p);
                    }
                }
            }
        }
    }
    out
}

pub fn find_cached_sticker_bytes(account_root: &Path, md5: &str) -> Option<Vec<u8>> {
    let clean = md5.trim().to_ascii_lowercase();
    if clean.len() < 4 {
        return None;
    }
    let prefix = &clean[..2];
    let cache_root = account_root.join("cache");
    for month in list_months_prioritized(&cache_root, "") {
        let p = cache_root.join(month).join("Emoticon").join(prefix).join(&clean);
        if let Ok(bytes) = fs::read(&p) {
            if is_known_image_magic(&bytes) {
                return Some(bytes);
            }
        }
    }
    None
}

pub fn strip_dat_suffix(raw: &str) -> String {
    let name = raw
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw)
        .to_ascii_lowercase();
    let no_dat = name.strip_suffix(".dat").unwrap_or(&name);
    for sfx in ["_thumb", ".thumb", "_hd", ".hd", "_h_m", "_h", ".h", "_t_w", "_t_m", "_t", ".t", "_w", "_m", "_b", "_c"] {
        if let Some(s) = no_dat.strip_suffix(sfx) {
            return s.to_string();
        }
    }
    no_dat.to_string()
}

fn list_months_prioritized(root: &Path, preferred: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut months: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            (n.len() == 7 && n.as_bytes()[4] == b'-' && e.path().is_dir()).then_some(n)
        })
        .collect();
    months.sort_by(|a, b| b.cmp(a));
    if !preferred.is_empty() {
        if let Some(pos) = months.iter().position(|m| m == preferred) {
            let m = months.remove(pos);
            months.insert(0, m);
        }
    }
    months
}


/// 在 `msg/video/<YYYY-MM>/` 下解析群聊视频的本地未加密 `.mp4` 原片路径与 `_thumb.jpg` 封面图路径
pub fn find_session_video_files(
    account_root: &Path,
    create_time: i64,
    keys: &[String],
) -> (Option<PathBuf>, Option<PathBuf>) {
    let pref_month = Local
        .timestamp_opt(create_time, 0)
        .single()
        .map(|dt| format!("{:04}-{:02}", dt.year(), dt.month()))
        .unwrap_or_default();

    let video_root = account_root.join("msg").join("video");
    let mut found_mp4: Option<PathBuf> = None;
    let mut found_thumb: Option<PathBuf> = None;

    for month in list_months_prioritized(&video_root, &pref_month) {
        let mdir = video_root.join(&month);
        if !mdir.is_dir() {
            continue;
        }
        for k in keys {
            let stem = strip_dat_suffix(k).trim_end_matches(".mp4").to_string();
            if stem.is_empty() {
                continue;
            }
            if found_mp4.is_none() {
                for sfx in ["_raw.mp4", ".mp4"] {
                    let p = mdir.join(format!("{stem}{sfx}"));
                    if p.is_file() && p.metadata().map(|m| m.len() > 8192).unwrap_or(false) {
                        found_mp4 = Some(p);
                        break;
                    }
                }
            }
            if found_thumb.is_none() {
                for tsfx in ["_thumb.jpg", ".jpg"] {
                    let tp = mdir.join(format!("{stem}{tsfx}"));
                    if tp.is_file() {
                        found_thumb = Some(tp);
                        break;
                    }
                }
            }
            if found_mp4.is_some() && found_thumb.is_some() {
                return (found_mp4, found_thumb);
            }
        }
    }
    (found_mp4, found_thumb)
}
