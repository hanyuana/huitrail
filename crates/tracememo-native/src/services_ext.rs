use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use crate::backend::{SharedCore, SourceMode};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 调用 Windows 10/11 系统内置离线 `Windows.Media.Ocr` (`zh-Hans-CN`) 识别本地解密图片文字（全程不联网、0 常驻内存）
pub fn run_windows_offline_ocr(image_path: &Path) -> Result<String> {
    if !image_path.is_file() {
        return Err(anyhow!("图片文件不存在"));
    }
    let escaped = image_path.to_string_lossy().replace('\'', "''");
    let ps_script = format!(
        "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
         Add-Type -AssemblyName System.Runtime.WindowsRuntime; \
         $asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {{ $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' }})[0]; \
         Function Await($WinRtTask, $ResultType) {{ $asTask = $asTaskGeneric.MakeGenericMethod($ResultType); $netTask = $asTask.Invoke($null, @($WinRtTask)); $netTask.Wait(-1) | Out-Null; $netTask.Result }}; \
         [Windows.Storage.StorageFile,Windows.Storage,ContentType=WindowsRuntime] | Out-Null; \
         [Windows.Graphics.Imaging.BitmapDecoder,Windows.Graphics,ContentType=WindowsRuntime] | Out-Null; \
         [Windows.Media.Ocr.OcrEngine,Windows.Foundation,ContentType=WindowsRuntime] | Out-Null; \
         $file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync('{escaped}')) ([Windows.Storage.StorageFile]); \
         $stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream]); \
         $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder]); \
         $bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap]); \
         $lang = New-Object Windows.Globalization.Language('zh-Hans-CN'); \
         $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($lang); \
         if (-not $engine) {{ $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages() }}; \
         $res = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult]); \
         ($res.Lines | ForEach-Object {{ $_.Text }}) -join \"`n\""
    );

    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &ps_script]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output()?;
    if !out.status.success() {
        return Err(anyhow!("系统离线 OCR 执行失败"));
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok(text)
}

pub struct LocalApiServer {
    pub bind_addr: String,
    stop_tx: Option<oneshot::Sender<()>>,
}

impl LocalApiServer {
    pub fn new(port: u16) -> Self {
        Self {
            bind_addr: format!("127.0.0.1:{port}"),
            stop_tx: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.stop_tx.is_some()
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }

    pub fn start(&mut self, rt: &tokio::runtime::Runtime, core: Arc<SharedCore>) -> Result<()> {
        if self.is_running() {
            return Ok(());
        }
        let addr = self.bind_addr.clone();
        let std_listener = std::net::TcpListener::bind(&addr)
            .map_err(|e| anyhow!("绑定本地端口 {addr} 失败: {e}"))?;
        std_listener.set_nonblocking(true)?;
        let (tx, mut rx) = oneshot::channel::<()>();
        self.stop_tx = Some(tx);

        rt.spawn(async move {
            let Ok(listener) = TcpListener::from_std(std_listener) else { return };
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    acc = listener.accept() => {
                        let Ok((mut stream, _)) = acc else { continue };
                        let core_cl = Arc::clone(&core);
                        tokio::spawn(async move {
                            let mut buf = vec![0u8; 4096];
                            let Ok(n) = stream.read(&mut buf).await else { return };
                            if n == 0 { return; }
                            let req_line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string();
                            let body = route_http_get(&req_line, &core_cl);
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes()).await;
                        });
                    }
                }
            }
        });
        Ok(())
    }
}

fn route_http_get(req_line: &str, core: &SharedCore) -> String {
    let raw_target = req_line.split_whitespace().nth(1).unwrap_or("/");
    let (path, query) = raw_target.split_once('?').unwrap_or((raw_target, ""));
    let param = |name: &str| -> Option<String> {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k == name {
                    return Some(percent_decode(v));
                }
            }
        }
        None
    };

    match path {
        "/api/status" => {
            let ws = core.ram.telemetry().process_working_set_bytes / 1048576;
            let st = core.warehouse.stats();
            serde_json::json!({
                "ok": true,
                "workingSetMb": ws,
                "warehouse": st,
                "endpoints": ["/api/status", "/api/sessions?q=", "/api/messages?session_id=&limit=200", "/api/group-members?chatroom_id=", "/api/search?q=", "/api/member-events"]
            }).to_string()
        }
        "/api/sessions" => {
            let q = param("q").unwrap_or_default().to_lowercase();
            let list: Vec<_> = match &*core.mode.read() {
                SourceMode::Live(conn) => conn.fetch_sessions().unwrap_or_default(),
                SourceMode::Disconnected => Vec::new(),
            }
            .into_iter()
            .filter(|s| q.is_empty() || s.display_name.to_lowercase().contains(&q) || s.username.to_lowercase().contains(&q))
            .take(200)
            .collect();
            serde_json::json!({ "count": list.len(), "sessions": list }).to_string()
        }
        "/api/messages" => {
            let sid = param("session_id").unwrap_or_default();
            let lim = param("limit").and_then(|s| s.parse::<usize>().ok()).unwrap_or(200).clamp(1, 5000);
            let msgs = match &*core.mode.read() {
                SourceMode::Live(conn) if !sid.is_empty() => conn.fetch_messages_bounded(&sid, lim).unwrap_or_default(),
                _ => Vec::new(),
            };
            serde_json::json!({ "sessionId": sid, "count": msgs.len(), "messages": msgs }).to_string()
        }
        "/api/group-members" => {
            let cid = param("chatroom_id").unwrap_or_default();
            let members = match &*core.mode.read() {
                SourceMode::Live(conn) if !cid.is_empty() => conn.fetch_group_members(&cid).unwrap_or_default(),
                _ => Vec::new(),
            };
            serde_json::json!({ "chatroomId": cid, "count": members.len(), "members": members }).to_string()
        }
        "/api/search" => {
            let q = param("q").unwrap_or_default();
            let hits = core.memory.search_episodic_evidence(&q, 30).unwrap_or_default();
            serde_json::json!({ "query": q, "count": hits.len(), "hits": hits }).to_string()
        }
        "/api/member-events" => {
            let evs = core.warehouse.list_member_events(100);
            serde_json::json!({ "count": evs.len(), "events": evs }).to_string()
        }
        _ => serde_json::json!({ "error": "unknown endpoint", "try": "/api/status" }).to_string(),
    }
}

fn percent_decode(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}
