use std::fs;
use std::path::{Path, PathBuf};

use aes::Aes256;
use anyhow::{anyhow, Result};
use cbc::Decryptor;
use cipher::block_padding::NoPadding;
use cipher::{BlockDecryptMut, KeyIvInit};
use hmac::{Hmac, Mac};
use pbkdf2::pbkdf2_hmac;
use sha2::Sha512;

type Aes256CbcDec = Decryptor<Aes256>;
type HmacSha512 = Hmac<Sha512>;

const PAGE_SIZE: usize = 4096;
const SALT_SIZE: usize = 16;
const IV_SIZE: usize = 16;
const HMAC_SIZE: usize = 64;
const RESERVE_SIZE: usize = IV_SIZE + HMAC_SIZE; // 80 bytes
const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";

#[derive(Clone, Copy)]
pub struct DerivedSqlCipherKeys {
    pub enc_key: [u8; 32],
    pub mac_key: [u8; 32],
}

/// 自动推导并通过 Page 1 的 512-bit HMAC 验证该 `.db` 文件对应的 SQLCipher 4 子密钥
pub fn derive_and_verify_db_keys(hex_key: &str, page1: &[u8]) -> Option<DerivedSqlCipherKeys> {
    if page1.len() < PAGE_SIZE {
        return None;
    }
    let clean = hex_key.trim().trim_start_matches("0x");
    let raw_key = hex::decode(clean).ok()?;
    if raw_key.len() != 32 {
        return None;
    }
    let salt = &page1[..SALT_SIZE];

    // 候选 1：标准 WeChat 4.x SQLCipher 4 (32 字节主密钥 + 256,000 次 PBKDF2-HMAC-SHA512)
    let mut k1 = [0u8; 32];
    pbkdf2_hmac::<Sha512>(&raw_key, salt, 256_000, &mut k1);
    if let Some(verified) = check_enc_key_on_page1(k1, salt, page1) {
        return Some(verified);
    }

    // 候选 2：输入直接提供了该库的 32 字节 raw enc_key
    let mut k2 = [0u8; 32];
    k2.copy_from_slice(&raw_key);
    if let Some(verified) = check_enc_key_on_page1(k2, salt, page1) {
        return Some(verified);
    }

    // 候选 3：64 字节 ASCII hex 字符串作为密码短语
    let mut k3 = [0u8; 32];
    pbkdf2_hmac::<Sha512>(clean.as_bytes(), salt, 256_000, &mut k3);
    check_enc_key_on_page1(k3, salt, page1)
}

fn check_enc_key_on_page1(
    enc_key: [u8; 32],
    salt: &[u8],
    page1: &[u8],
) -> Option<DerivedSqlCipherKeys> {
    let mut mac_salt = [0u8; SALT_SIZE];
    for i in 0..SALT_SIZE {
        mac_salt[i] = salt[i] ^ 0x3a;
    }
    let mut mac_key = [0u8; 32];
    pbkdf2_hmac::<Sha512>(&enc_key, &mac_salt, 2, &mut mac_key);

    if verify_page_hmac(&mac_key, page1, 1) {
        Some(DerivedSqlCipherKeys { enc_key, mac_key })
    } else {
        None
    }
}

fn verify_page_hmac(mac_key: &[u8; 32], page: &[u8], page_no: u32) -> bool {
    if page.len() != PAGE_SIZE {
        return false;
    }
    let start = if page_no == 1 { SALT_SIZE } else { 0 };
    let hmac_offset = PAGE_SIZE - HMAC_SIZE;
    let Ok(mut mac) = HmacSha512::new_from_slice(mac_key) else {
        return false;
    };
    mac.update(&page[start..hmac_offset]);
    mac.update(&page_no.to_le_bytes());
    mac.verify_slice(&page[hmac_offset..PAGE_SIZE]).is_ok()
}

fn decrypt_single_page(enc_key: &[u8; 32], src_page: &[u8], page_no: u32, dst_page: &mut [u8]) -> Result<()> {
    if src_page.iter().all(|&b| b == 0) {
        dst_page.fill(0);
        return Ok(());
    }
    let iv_offset = PAGE_SIZE - RESERVE_SIZE;
    let iv = &src_page[iv_offset..iv_offset + IV_SIZE];

    if page_no == 1 {
        dst_page[..SALT_SIZE].copy_from_slice(SQLITE_MAGIC);
        dst_page[SALT_SIZE..iv_offset].copy_from_slice(&src_page[SALT_SIZE..iv_offset]);
        Aes256CbcDec::new(enc_key.into(), iv.into())
            .decrypt_padded_mut::<NoPadding>(&mut dst_page[SALT_SIZE..iv_offset])
            .map_err(|_| anyhow!("Page 1 AES-256-CBC 解密失败"))?;
        dst_page[iv_offset..PAGE_SIZE].fill(0);
    } else {
        dst_page[..iv_offset].copy_from_slice(&src_page[..iv_offset]);
        Aes256CbcDec::new(enc_key.into(), iv.into())
            .decrypt_padded_mut::<NoPadding>(&mut dst_page[..iv_offset])
            .map_err(|_| anyhow!("Page {page_no} AES-256-CBC 解密失败"))?;
        dst_page[iv_offset..PAGE_SIZE].fill(0);
    }
    Ok(())
}

/// 将加密的微信 `.db` 及其伴生 `.db-wal` 实时合并解密为标准 SQLite3 快照文件（带指纹增量缓存）
pub fn decrypt_db_with_wal_cached(
    enc_db_path: &Path,
    hex_key: &str,
    cache_dir: &Path,
) -> Result<PathBuf> {
    fs::create_dir_all(cache_dir)?;
    let wal_path = PathBuf::from(format!("{}-wal", enc_db_path.display()));
    let sig = file_fingerprint(enc_db_path, &wal_path);

    let stem = enc_db_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "db".to_string());
    let parent_tag = enc_db_path
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let out_sqlite = cache_dir.join(format!("{parent_tag}_{stem}.plain.sqlite"));
    let meta_sig_file = cache_dir.join(format!("{parent_tag}_{stem}.sig"));

    if out_sqlite.is_file() {
        if let Ok(old_sig) = fs::read_to_string(&meta_sig_file) {
            if old_sig.trim() == sig {
                return Ok(out_sqlite);
            }
        }
    }

    let mut reader = std::io::BufReader::with_capacity(64 * 1024, fs::File::open(enc_db_path)?);
    let file_len = reader.get_ref().metadata()?.len() as usize;
    if file_len < PAGE_SIZE {
        return Err(anyhow!("数据库文件过小: {}", enc_db_path.display()));
    }

    use std::io::{Read, Seek, SeekFrom, Write};
    let mut page1 = [0u8; PAGE_SIZE];
    reader.read_exact(&mut page1)?;
    let keys = derive_and_verify_db_keys(hex_key, &page1)
        .ok_or_else(|| anyhow!("数据库密钥与当前账号不匹配（Page 1 HMAC-SHA512 校验未通过）"))?;

    let page_count = file_len / PAGE_SIZE;
    let out_file = fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .open(&out_sqlite)?;

    {
        let mut writer = std::io::BufWriter::with_capacity(64 * 1024, &out_file);
        let mut dst_page = [0u8; PAGE_SIZE];
        decrypt_single_page(&keys.enc_key, &page1, 1, &mut dst_page)?;
        writer.write_all(&dst_page)?;

        let mut src_page = [0u8; PAGE_SIZE];
        for idx in 1..page_count {
            reader.read_exact(&mut src_page)?;
            decrypt_single_page(&keys.enc_key, &src_page, (idx + 1) as u32, &mut dst_page)?;
            writer.write_all(&dst_page)?;
        }
        writer.flush()?;
    }

    // 流式原地 Seek 覆盖合并 .db-wal 中尚未 checkpoint 的最新页，峰值内存仅 8KB
    let mut max_page_no = page_count as u32;
    if let Ok(wal_file) = fs::File::open(&wal_path) {
        max_page_no = apply_wal_frames_streaming(&keys, wal_file, &out_file, max_page_no)?;
    }

    {
        let mut header_patch = &out_file;
        header_patch.seek(SeekFrom::Start(18))?;
        header_patch.write_all(&[1u8, 1u8])?;
        header_patch.seek(SeekFrom::Start(28))?;
        header_patch.write_all(&max_page_no.to_be_bytes())?;
        header_patch.flush()?;
    }

    let _ = fs::write(&meta_sig_file, sig);
    Ok(out_sqlite)
}

fn apply_wal_frames_streaming(
    keys: &DerivedSqlCipherKeys,
    wal_file: fs::File,
    mut out_file: &fs::File,
    mut max_page_no: u32,
) -> Result<u32> {
    use std::io::{Read, Seek, SeekFrom, Write};
    const WAL_HDR: usize = 32;
    const FRAME_HDR: usize = 24;
    let mut reader = std::io::BufReader::with_capacity(64 * 1024, wal_file);
    let mut whdr = [0u8; WAL_HDR];
    if reader.read_exact(&mut whdr).is_err() {
        return Ok(max_page_no);
    }
    if u32::from_be_bytes([whdr[8], whdr[9], whdr[10], whdr[11]]) as usize != PAGE_SIZE {
        return Ok(max_page_no);
    }
    let wal_salts = [whdr[16], whdr[17], whdr[18], whdr[19], whdr[20], whdr[21], whdr[22], whdr[23]];
    let mut fhdr = [0u8; FRAME_HDR];
    let mut enc_page = [0u8; PAGE_SIZE];
    let mut plain_page = [0u8; PAGE_SIZE];

    while reader.read_exact(&mut fhdr).is_ok() && reader.read_exact(&mut enc_page).is_ok() {
        if fhdr[8..16] != wal_salts {
            continue;
        }
        let pg_no = u32::from_be_bytes([fhdr[0], fhdr[1], fhdr[2], fhdr[3]]);
        if pg_no == 0 || pg_no > 500_000 || !verify_page_hmac(&keys.mac_key, &enc_page, pg_no) {
            continue;
        }
        if decrypt_single_page(&keys.enc_key, &enc_page, pg_no, &mut plain_page).is_ok() {
            out_file.seek(SeekFrom::Start((pg_no as u64 - 1) * PAGE_SIZE as u64))?;
            out_file.write_all(&plain_page)?;
            if pg_no > max_page_no {
                max_page_no = pg_no;
            }
        }
    }
    Ok(max_page_no)
}

fn file_fingerprint(db: &Path, wal: &Path) -> String {
    let m1 = fs::metadata(db).ok();
    let m2 = fs::metadata(wal).ok();
    let l1 = m1.as_ref().map(|m| m.len()).unwrap_or(0);
    let t1 = m1.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    let l2 = m2.as_ref().map(|m| m.len()).unwrap_or(0);
    let t2 = m2.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{l1}:{t1}:{l2}:{t2}")
}
