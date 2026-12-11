pub mod demo;
pub mod discovery;
pub mod exporter;
pub mod key_store;
pub mod media;
pub mod monitor_db;
pub mod parser;
pub mod sqlcipher;
pub mod types;
pub mod wcdb_ffi;
pub mod winsqlite;

pub use exporter::*;
pub use monitor_db::*;
pub use types::*;

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use crate::discovery::{discover_accounts_in_root, discover_xwechat_roots};
    use crate::key_store::DpapiKeyVault;
    use crate::wcdb_ffi::WcdbConnection;

    #[test]
    fn test_live_account_discovery_and_sqlcipher_probe() {
        let app_data = dirs::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("HuiTrail");
        let vault = DpapiKeyVault::new(&app_data).expect("open vault");
        let roots = discover_xwechat_roots();
        let mut accounts = Vec::new();
        for r in &roots {
            accounts.extend(discover_accounts_in_root(r, &vault));
        }
        println!("Discovered {} accounts:", accounts.len());
        for (i, a) in accounts.iter().enumerate() {
            println!("  [{i}] {} (wxid={:?}, nick={:?})", a.directory_name, a.wxid, a.nickname);
        }
        let saved_keys = vault.all_saved_keys();
        println!("Saved keys in DPAPI vault: {}", saved_keys.len());
        for acc in &accounts {
            for k in &saved_keys {
                let p = PathBuf::from(&acc.account_root);
                match WcdbConnection::open(PathBuf::from("resources").as_path(), &p, k) {
                    Ok(conn) => {
                        let sessions = conn.fetch_sessions().expect("fetch sessions");
                        println!("MATCHED ACCOUNT {} -> {} sessions!", acc.directory_name, sessions.len());
                        let mut checked_msgs = 0usize;
                        let mut decrypted_imgs = 0usize;
                        for s in sessions.iter().filter(|s| s.is_group).take(5).chain(sessions.iter().filter(|s| !s.is_group).take(3)) {
                            let msgs = conn.fetch_messages_bounded(&s.username, 30).unwrap_or_default();
                            for m in &msgs {
                                let txt = m.parsed.searchable_text();
                                assert!(
                                    !txt.chars().any(|c| c == '\u{FFFD}' || (c < ' ' && c != '\n' && c != '\t')),
                                    "Binary/control chars leaked into UI bubble: {:?}",
                                    txt
                                );
                                if matches!(m.parsed, crate::ParsedMessageBody::Image { .. } | crate::ParsedMessageBody::Sticker { .. }) && decrypted_imgs < 8 {
                                    if let Some(img_bytes) = conn.load_message_media_bytes(m, true) {
                                        println!("    [IMG OK] session={} local_id={} bytes={} head={:02X?}", s.display_name, m.local_id, img_bytes.len(), &img_bytes[..4.min(img_bytes.len())]);
                                        decrypted_imgs += 1;
                                    } else {
                                        println!("    [IMG MISS] session={} local_id={} parsed={:?}", s.display_name, m.local_id, m.parsed);
                                    }
                                }
                                checked_msgs += 1;
                            }
                        }
                        println!("Verified {checked_msgs} real messages and decrypted {decrypted_imgs} real local images!");
                        if let Some(grp) = sessions.iter().find(|s| s.is_group) {
                            let members = conn.fetch_group_members(&grp.username).expect("fetch group members");
                            let with_wx_alias = members.iter().filter(|m| !m.wechat_id.is_empty()).count();
                            println!("  Group [{}] members={}, with_wechat_id(alias)={}", grp.display_name, members.len(), with_wx_alias);
                        }
                        return;
                    }
                    Err(e) => println!("  Key probe on {}: {e}", acc.directory_name),
                }
            }
        }
    }
}
