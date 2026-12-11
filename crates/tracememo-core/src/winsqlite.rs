use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use anyhow::{anyhow, Result};
use libloading::Library;

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;
const SQLITE_OPEN_NOMUTEX: c_int = 0x0000_8000;

const SQLITE_INTEGER: c_int = 1;
const SQLITE_TEXT: c_int = 3;
const SQLITE_BLOB: c_int = 4;

type FnOpenV2 = unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type FnCloseV2 = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnExec = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_void, *mut c_void, *mut *mut c_char) -> c_int;
type FnPrepareV2 = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int;
type FnStep = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnFinalize = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnColCount = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnColName = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;
type FnColType = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type FnColInt64 = unsafe extern "C" fn(*mut c_void, c_int) -> i64;
type FnColText = unsafe extern "C" fn(*mut c_void, c_int) -> *const u8;
type FnColBlob = unsafe extern "C" fn(*mut c_void, c_int) -> *const u8;
type FnColBytes = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

struct WinSqliteApi {
    _lib: Library,
    open_v2: FnOpenV2,
    close_v2: FnCloseV2,
    exec: FnExec,
    prepare_v2: FnPrepareV2,
    step: FnStep,
    finalize: FnFinalize,
    col_count: FnColCount,
    col_name: FnColName,
    col_type: FnColType,
    col_int64: FnColInt64,
    col_text: FnColText,
    col_blob: FnColBlob,
    col_bytes: FnColBytes,
}

static WIN_SQLITE: OnceLock<Result<WinSqliteApi, String>> = OnceLock::new();

fn api() -> Result<&'static WinSqliteApi> {
    WIN_SQLITE
        .get_or_init(|| unsafe {
            let lib = Library::new(r"C:\Windows\System32\winsqlite3.dll")
                .or_else(|_| Library::new("winsqlite3.dll"))
                .map_err(|e| format!("加载系统 winsqlite3.dll 失败: {e}"))?;
            Ok(WinSqliteApi {
                open_v2: *lib.get(b"sqlite3_open_v2\0").map_err(|e| e.to_string())?,
                close_v2: *lib.get(b"sqlite3_close_v2\0").map_err(|e| e.to_string())?,
                exec: *lib.get(b"sqlite3_exec\0").map_err(|e| e.to_string())?,
                prepare_v2: *lib.get(b"sqlite3_prepare_v2\0").map_err(|e| e.to_string())?,
                step: *lib.get(b"sqlite3_step\0").map_err(|e| e.to_string())?,
                finalize: *lib.get(b"sqlite3_finalize\0").map_err(|e| e.to_string())?,
                col_count: *lib.get(b"sqlite3_column_count\0").map_err(|e| e.to_string())?,
                col_name: *lib.get(b"sqlite3_column_name\0").map_err(|e| e.to_string())?,
                col_type: *lib.get(b"sqlite3_column_type\0").map_err(|e| e.to_string())?,
                col_int64: *lib.get(b"sqlite3_column_int64\0").map_err(|e| e.to_string())?,
                col_text: *lib.get(b"sqlite3_column_text\0").map_err(|e| e.to_string())?,
                col_blob: *lib.get(b"sqlite3_column_blob\0").map_err(|e| e.to_string())?,
                col_bytes: *lib.get(b"sqlite3_column_bytes\0").map_err(|e| e.to_string())?,
                _lib: lib,
            })
        })
        .as_ref()
        .map_err(|e| anyhow!(e.clone()))
}

#[derive(Debug, Clone)]
pub enum SqlVal {
    Null,
    Int(i64),
    Text(String),
    Blob(Vec<u8>),
}

impl SqlVal {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            Self::Text(s) => s.trim().parse::<i64>().ok(),
            _ => None,
        }
    }
}

pub fn query_sqlite_rows(db_path: &Path, sql: &str) -> Result<Vec<HashMap<String, SqlVal>>> {
    let mut rows = Vec::new();
    visit_sqlite_rows(db_path, sql, |row| {
        rows.push(row);
        Ok(())
    })?;
    Ok(rows)
}

pub(crate) fn visit_sqlite_rows(
    db_path: &Path, sql: &str, mut visit: impl FnMut(HashMap<String, SqlVal>) -> Result<()>,
) -> Result<()> {
    let sqlite = api()?;
    let c_path = CString::new(db_path.to_string_lossy().as_bytes())?;
    let c_sql = CString::new(sql.as_bytes())?;

    unsafe {
        let mut db: *mut c_void = null_mut();
        let rc = (sqlite.open_v2)(c_path.as_ptr(), &mut db, SQLITE_OPEN_READONLY | SQLITE_OPEN_NOMUTEX, null());
        if rc != SQLITE_OK || db.is_null() {
            if !db.is_null() {
                let _ = (sqlite.close_v2)(db);
            }
            return Err(anyhow!("打开解密快照失败 (rc={rc})"));
        }

        struct DbGuard(*mut c_void, FnCloseV2);
        impl Drop for DbGuard {
            fn drop(&mut self) {
                unsafe { let _ = (self.1)(self.0); }
            }
        }
        let _db_guard = DbGuard(db, sqlite.close_v2);

        let mut stmt: *mut c_void = null_mut();
        let prc = (sqlite.prepare_v2)(db, c_sql.as_ptr(), -1, &mut stmt, null_mut());
        if prc != SQLITE_OK || stmt.is_null() {
            return Err(anyhow!("SQL 准备失败 (rc={prc}): {sql}"));
        }

        struct StmtGuard(*mut c_void, FnFinalize);
        impl Drop for StmtGuard {
            fn drop(&mut self) {
                unsafe { let _ = (self.1)(self.0); }
            }
        }
        let _stmt_guard = StmtGuard(stmt, sqlite.finalize);

        let ncols = (sqlite.col_count)(stmt);
        let mut col_names = Vec::with_capacity(ncols as usize);
        for i in 0..ncols {
            let p = (sqlite.col_name)(stmt, i);
            let name = if p.is_null() {
                format!("col_{i}")
            } else {
                CStr::from_ptr(p).to_string_lossy().to_lowercase()
            };
            col_names.push(name);
        }

        loop {
            match (sqlite.step)(stmt) {
                SQLITE_ROW => {}
                101 => return Ok(()), // SQLITE_DONE
                code => return Err(anyhow!("读取 SQLite 行失败 (rc={code})")),
            }
            let mut map = HashMap::with_capacity(ncols as usize);
            for i in 0..ncols {
                let val = match (sqlite.col_type)(stmt, i) {
                    SQLITE_INTEGER => SqlVal::Int((sqlite.col_int64)(stmt, i)),
                    SQLITE_TEXT => {
                        let p = (sqlite.col_text)(stmt, i);
                        let n = (sqlite.col_bytes)(stmt, i).max(0) as usize;
                        if p.is_null() || n == 0 {
                            SqlVal::Text(String::new())
                        } else {
                            let slice = std::slice::from_raw_parts(p, n);
                            SqlVal::Text(String::from_utf8_lossy(slice).to_string())
                        }
                    }
                    SQLITE_BLOB => {
                        let p = (sqlite.col_blob)(stmt, i);
                        let n = (sqlite.col_bytes)(stmt, i).max(0) as usize;
                        if p.is_null() || n == 0 {
                            SqlVal::Blob(Vec::new())
                        } else {
                            SqlVal::Blob(std::slice::from_raw_parts(p, n).to_vec())
                        }
                    }
                    _ => SqlVal::Null,
                };
                map.insert(col_names[i as usize].clone(), val);
            }
            visit(map)?;
        }
    }
}

pub fn exec_sqlite_rw(db_path: &Path, sql_batch: &str) -> Result<()> {
    let sqlite = api()?;
    if let Some(parent) = db_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let c_path = CString::new(db_path.to_string_lossy().as_bytes())?;
    let sanitized = sql_batch.replace('\0', "");
    let c_sql = CString::new(sanitized.as_bytes())?;

    unsafe {
        let mut db: *mut c_void = null_mut();
        let flags = SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_NOMUTEX;
        let rc = (sqlite.open_v2)(c_path.as_ptr(), &mut db, flags, null());
        if rc != SQLITE_OK || db.is_null() {
            if !db.is_null() {
                let _ = (sqlite.close_v2)(db);
            }
            return Err(anyhow!("打开归档库失败 (rc={rc}): {}", db_path.display()));
        }
        let erc = (sqlite.exec)(db, c_sql.as_ptr(), null(), null_mut(), null_mut());
        let _ = (sqlite.close_v2)(db);
        if erc != SQLITE_OK {
            return Err(anyhow!("执行归档 SQL 失败 (rc={erc})"));
        }
        Ok(())
    }
}
