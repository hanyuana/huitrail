use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::process::Command;
use tracememo_memory::{
    CognitiveMemoryStore, EpisodicEvidence, MemoryFactKind, SemanticFact,
};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MagpieModelInfo {
    pub id: String,
    pub display_name: String,
    pub provider: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MagpieStatus {
    pub installed: bool,
    pub binary_path: Option<String>,
    pub running: bool,
    pub gateway_url: String,
    pub models: Vec<MagpieModelInfo>,
    pub recommended_model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskWechatResponse {
    pub answer: String,
    pub model_used: String,
    pub auto_started_gateway: bool,
    pub evidences: Vec<EpisodicEvidence>,
    pub recalled_facts: Vec<SemanticFact>,
    pub newly_extracted_facts: Vec<SemanticFact>,
}

pub struct MagpieGatewayClient {
    http: Client,
}

impl Default for MagpieGatewayClient {
    fn default() -> Self {
        Self::new()
    }
}

impl MagpieGatewayClient {
    pub fn new() -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(180))
            .no_proxy()
            .build()
            .unwrap_or_else(|_| Client::new());
        Self { http }
    }

    pub fn locate_magpie_binary() -> Option<PathBuf> {
        let mut candidates = vec![
            PathBuf::from(r"C:\Program Files\Magpie\magpie.com"),
        ];
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".local").join("bin").join("magpie.exe"));
            candidates.push(home.join("AppData").join("Local").join("magpie").join("magpie.com"));
        }
        if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
            return Some(found);
        }
        std::env::var_os("PATH").and_then(|paths| {
            for dir in std::env::split_paths(&paths) {
                for name in ["magpie.com", "magpie.exe", "magpie"] {
                    let p = dir.join(name);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
            None
        })
    }

    pub async fn inspect_status(&self) -> MagpieStatus {
        let bin = Self::locate_magpie_binary();
        let mut gateway_url = "http://127.0.0.1:3425".to_string();
        let mut running = false;

        if let Some(ref b) = bin {
            if let Ok(out) = run_magpie_cmd(b, &["status", "--json"]).await {
                if let Ok(v) = serde_json::from_str::<Value>(&out) {
                    if let Some(u) = v.get("url").and_then(Value::as_str) {
                        if !u.trim().is_empty() {
                            gateway_url = u.trim_end_matches('/').to_string();
                        }
                    }
                    running = v.get("running").and_then(Value::as_bool).unwrap_or(false);
                }
            }
        }

        let mut models = Vec::new();
        if let Ok(resp) = self
            .http
            .get(format!("{gateway_url}/v1/models"))
            .timeout(Duration::from_millis(1500))
            .send()
            .await
        {
            if resp.status().is_success() {
                running = true;
                if let Ok(v) = resp.json::<Value>().await {
                    if let Some(arr) = v.get("data").and_then(Value::as_array) {
                        for item in arr {
                            if let Some(id) = item.get("id").and_then(Value::as_str) {
                                models.push(parse_model_id(id, None));
                            }
                        }
                    }
                }
            }
        }

        if models.is_empty() {
            if let Some(ref b) = bin {
                if let Ok(out) = run_magpie_cmd(b, &["models"]).await {
                    models = parse_cli_models_output(&out);
                }
            }
        }

        let recommended_model = pick_recommended_model(&models);
        MagpieStatus {
            installed: bin.is_some(),
            binary_path: bin.map(|p| p.to_string_lossy().to_string()),
            running,
            gateway_url,
            models,
            recommended_model,
        }
    }

    pub async fn ensure_gateway_running(&self) -> Result<(MagpieStatus, bool)> {
        let status = self.inspect_status().await;
        if status.running {
            return Ok((status, false));
        }
        let bin = Self::locate_magpie_binary()
            .ok_or_else(|| anyhow!("本机未检测到 Magpie，请把 Magpie 加入 PATH"))?;

        let mut cmd = Command::new(&bin);
        cmd.arg("serve")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.spawn().context("后台启动 `magpie serve` 失败")?;

        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(350)).await;
            let refreshed = self.inspect_status().await;
            if refreshed.running {
                return Ok((refreshed, true));
            }
        }
        Err(anyhow!("已启动 `magpie serve`，但等待本地网关就绪超时"))
    }

    pub async fn ask_with_memory(
        &self,
        memory: &CognitiveMemoryStore,
        question: &str,
        preferred_model: Option<&str>,
        extract_long_term: bool,
    ) -> Result<AskWechatResponse> {
        let (status, auto_started) = self.ensure_gateway_running().await?;
        let model = preferred_model
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| status.recommended_model.clone())
            .ok_or_else(|| anyhow!("Magpie 网关中暂无可用模型，请先在 Magpie 中配置任意账号或模型"))?;

        let recalled_facts = memory.recall_relevant_facts(question, 6).unwrap_or_default();
        let evidences = memory.search_episodic_evidence(question, 6).unwrap_or_default();
        let history = memory.working.recent();

        let facts_ctx = if recalled_facts.is_empty() {
            "（暂无相关长期语义记忆）".to_string()
        } else {
            recalled_facts
                .iter()
                .map(|f| format!("- [{} | {}] {} (来源: {})", f.kind.as_str(), f.subject, f.fact, f.source_session_name))
                .collect::<Vec<_>>()
                .join("\n")
        };

        let evidence_ctx = if evidences.is_empty() {
            "（未检索到匹配的微信聊天分块）".to_string()
        } else {
            evidences
                .iter()
                .map(|e| format!("### 会话《{}》(session_id={})\n{}", e.session_name, e.session_id, e.transcript))
                .collect::<Vec<_>>()
                .join("\n\n")
        };

        let mut messages_payload = vec![json!({
            "role": "system",
            "content": "你是 HuiTrail（会迹）本地微信知识与长期记忆助手。请严格依据提供的【长期语义记忆】和【微信原话证据】使用简体中文回答，并在关键结论后附上证据标注（格式如：[来源：会话名 #消息ID]）。若证据不足请如实说明，绝不编造。"
        })];
        for turn in history.iter().rev().take(6).rev() {
            messages_payload.push(json!({ "role": turn.role, "content": turn.content }));
        }
        messages_payload.push(json!({
            "role": "user",
            "content": format!("【长期语义记忆】\n{facts_ctx}\n\n【微信原话证据】\n{evidence_ctx}\n\n【用户问题】\n{question}")
        }));

        let answer = self
            .chat_completion(&status.gateway_url, &model, messages_payload, 0.2)
            .await?;

        memory.working.push("user", question);
        memory.working.push("assistant", &answer);

        let mut newly_extracted_facts = Vec::new();
        if extract_long_term && !evidences.is_empty() {
            if let Ok(extracted) = self
                .extract_facts_to_store(&status.gateway_url, &model, memory, &evidences)
                .await
            {
                newly_extracted_facts = extracted;
            }
        }

        Ok(AskWechatResponse {
            answer,
            model_used: model,
            auto_started_gateway: auto_started,
            evidences,
            recalled_facts,
            newly_extracted_facts,
        })
    }

    /// 专用于群聊深度总结、车源情报分析与视频口播撰稿的直连大模型接口（不混入跨群碎片检索，避免串群和死板套话）
    pub async fn complete_direct(
        &self,
        system_prompt: &str,
        user_prompt: &str,
        preferred_model: Option<&str>,
        temperature: f64,
    ) -> Result<(String, String)> {
        let (status, _) = self.ensure_gateway_running().await?;
        let model = preferred_model
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| status.recommended_model.clone())
            .ok_or_else(|| anyhow!("Magpie 网关中暂无可用模型，请先在 Magpie 中配置模型"))?;

        let messages_payload = vec![
            json!({
                "role": "system",
                "content": system_prompt,
            }),
            json!({
                "role": "user",
                "content": user_prompt,
            }),
        ];
        let content = self
            .chat_completion(&status.gateway_url, &model, messages_payload, temperature)
            .await?;
        Ok((content, model))
    }

    async fn chat_completion(
        &self,
        gateway_url: &str,
        model: &str,
        messages: Vec<Value>,
        temperature: f64,
    ) -> Result<String> {
        let resp = self
            .http
            .post(format!("{gateway_url}/v1/chat/completions"))
            .header("Authorization", "Bearer magpie-local")
            .json(&json!({
                "model": model,
                "messages": messages,
                "temperature": temperature,
                "stream": false
            }))
            .send()
            .await
            .context("请求本地 Magpie 网关失败")?;

        let status = resp.status();
        let body: Value = resp.json().await.context("解析 Magpie 响应 JSON 失败")?;
        if !status.is_success() {
            let err_msg = body
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("未知网关错误");
            return Err(anyhow!("Magpie 模型调用返回 {status}: {err_msg}"));
        }
        body.pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .ok_or_else(|| anyhow!("Magpie 响应缺少 choices[0].message.content"))
    }

    async fn extract_facts_to_store(
        &self,
        gateway_url: &str,
        model: &str,
        memory: &CognitiveMemoryStore,
        evidences: &[EpisodicEvidence],
    ) -> Result<Vec<SemanticFact>> {
        let snippet = evidences
            .iter()
            .take(3)
            .map(|e| format!("session_id={} | session_name={}\n{}", e.session_id, e.session_name, e.transcript))
            .collect::<Vec<_>>()
            .join("\n---\n");

        let prompt = format!(
            "请从以下微信对话证据中提炼最多 3 条值得长期记住的高价值事实（如人物偏好禁忌、会议时间地点承诺、技术决策），仅输出纯 JSON 数组，每项包含字段：kind (\"personProfile\"|\"commitment\"|\"decision\"|\"importantFact\"), subject, fact, sourceSessionId, sourceSessionName, sourceLocalId (整数), importance (0.5~1.0)。若无则返回 []。\n\n{snippet}"
        );
        let raw = self
            .chat_completion(
                gateway_url,
                model,
                vec![json!({ "role": "user", "content": prompt })],
                0.1,
            )
            .await?;

        let start = raw.find('[').unwrap_or(0);
        let end = raw.rfind(']').map(|i| i + 1).unwrap_or(raw.len());
        let arr: Vec<Value> = serde_json::from_str(&raw[start..end]).unwrap_or_default();
        for item in arr {
            let subject = item.get("subject").and_then(Value::as_str).unwrap_or_default();
            let fact = item.get("fact").and_then(Value::as_str).unwrap_or_default();
            if subject.is_empty() || fact.is_empty() {
                continue;
            }
            let kind = MemoryFactKind::from_str(item.get("kind").and_then(Value::as_str).unwrap_or("importantFact"));
            let sid = item.get("sourceSessionId").and_then(Value::as_str).unwrap_or_default();
            let sname = item.get("sourceSessionName").and_then(Value::as_str).unwrap_or_default();
            let lid = item.get("sourceLocalId").and_then(Value::as_i64).unwrap_or(0);
            let imp = item.get("importance").and_then(Value::as_f64).unwrap_or(0.8);
            let _ = memory.upsert_fact(kind, subject, fact, sid, sname, lid, imp);
        }
        memory.recall_relevant_facts("", 3)
    }
}

async fn run_magpie_cmd(bin: &PathBuf, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = tokio::time::timeout(Duration::from_secs(4), cmd.output()).await??;
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn parse_model_id(id: &str, display_hint: Option<&str>) -> MagpieModelInfo {
    let (provider, short) = id.split_once('/').unwrap_or(("magpie", id));
    MagpieModelInfo {
        id: id.to_string(),
        display_name: display_hint
            .filter(|s| !s.is_empty())
            .unwrap_or(short)
            .to_string(),
        provider: provider.to_string(),
    }
}

fn parse_cli_models_output(text: &str) -> Vec<MagpieModelInfo> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(first_tok) = trimmed.split_whitespace().next() else {
            continue;
        };
        if first_tok.contains('/') && !first_tok.starts_with("http") {
            let rest = trimmed[first_tok.len()..].trim();
            let label = rest.split("  ").next().unwrap_or("").trim();
            out.push(parse_model_id(first_tok, Some(label)));
        }
    }
    out
}

fn pick_recommended_model(models: &[MagpieModelInfo]) -> Option<String> {
    // 优先选择逻辑与文笔俱佳的主力模型，避开过于简略的 lite 模型
    for kw in [
        "sonnet",
        "carbon",
        "neon",
        "gpt-6",
        "deepseek-v4",
        "gemini-3.8-flash",
        "gemini-3-flash",
        "flash",
        "gpt",
    ] {
        if let Some(m) = models.iter().find(|m| {
            let low = m.id.to_lowercase();
            low.contains(kw) && !low.contains("lite") && !low.contains("image")
        }) {
            return Some(m.id.clone());
        }
    }
    models.first().map(|m| m.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracememo_core::key_store::DpapiKeyVault;

    #[tokio::test]
    async fn test_magpie_local_discovery_and_dpapi_vault() {
        let tmp_dir = std::env::temp_dir().join(format!("tm_vault_{}", std::process::id()));
        let vault = DpapiKeyVault::new(&tmp_dir).expect("init dpapi vault");
        let fake_acc = std::path::Path::new(r"C:\xwechat_files\wxid_test_1234");
        let sample_key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        vault.save_key(fake_acc, sample_key).expect("dpapi seal");
        assert!(vault.has_key(fake_acc));
        let unsealed = vault.load_key(fake_acc).expect("dpapi unseal").unwrap();
        assert_eq!(unsealed, sample_key);
        let _ = std::fs::remove_dir_all(&tmp_dir);

        let client = MagpieGatewayClient::new();
        let status = client.inspect_status().await;
        assert!(status.gateway_url.starts_with("http"));
        if status.installed {
            assert!(!status.models.is_empty(), "should discover local Magpie models");
        }
    }
}
