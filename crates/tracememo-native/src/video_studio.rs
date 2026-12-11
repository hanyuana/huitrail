use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use resvg::{tiny_skia, usvg};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoGenMode {
    GroupVideoAndI2V,
    RealPhotoMix,
    ComfyWanHybrid,
    CustomWorkflow,
    BlackboardDaily,
}

impl VideoGenMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::GroupVideoAndI2V => "原片直出 + 图生视频 I2V（群视频直接出，静态图自动调 ComfyUI 动起来）",
            Self::RealPhotoMix => "原片直出 + 极速实拍快切（群视频直接出，静态图多角度快切，约 8 秒出片）",
            Self::ComfyWanHybrid => "ComfyUI 动态战报片头 + 原片/实拍混剪",
            Self::CustomWorkflow => "自定义 ComfyUI 工作流（API JSON 模板直连渲染）",
            Self::BlackboardDaily => "黑板日报解读（真车实拍 · 极速推荐）",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoStudioConfig {
    pub comfy_url: String,
    pub mode: VideoGenMode,
    pub voice_id: String,
    pub voice_speed: f32,
    pub enable_voiceover: bool,
    pub portrait_9_16: bool,
    pub max_photos: usize,
    pub wan_frames: u32,
    pub wan_steps: u32,
    pub custom_workflow_path: String,
    #[serde(default)]
    pub v6_default_blackboard: bool,
}

impl Default for VideoStudioConfig {
    fn default() -> Self {
        Self {
            comfy_url: "http://127.0.0.1:8188".to_string(),
            mode: VideoGenMode::BlackboardDaily,
            v6_default_blackboard: true,
            voice_id: "zm_yunjian".to_string(),
            voice_speed: 1.12,
            enable_voiceover: true,
            portrait_9_16: true,
            max_photos: 3, // 默认精选 3 台/组（I2V 速度快且节奏紧凑）
            wan_frames: 49,
            wan_steps: 16,
            custom_workflow_path: String::new(),
        }
    }
}

impl VideoStudioConfig {
    pub fn load(app_data_dir: &Path) -> Self {
        let mut cfg: Self = fs::read_to_string(app_data_dir.join("video_studio_config.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if !cfg.v6_default_blackboard {
            cfg.mode = VideoGenMode::BlackboardDaily;
            cfg.v6_default_blackboard = true;
            cfg.save(app_data_dir);
        }
        cfg
    }

    pub fn save(&self, app_data_dir: &Path) {
        let _ = fs::create_dir_all(app_data_dir);
        if let Ok(j) = serde_json::to_string_pretty(self) {
            let _ = fs::write(app_data_dir.join("video_studio_config.json"), j);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ComfyProbeStatus {
    pub online: bool,
    pub gpu_name: String,
    pub vram_free_gb: f32,
    pub vram_total_gb: f32,
    pub diffusion_models: Vec<String>,
    pub has_wan21_ready: bool,
    pub has_wan21_i2v_ready: bool,
    pub kokoro_tts_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct StoryboardCarScene {
    pub listing_idx: usize,
    pub model_title: String,
    pub price_tag: String,
    pub spec_tags: Vec<String>,
    pub seller_clean: String,
    pub spoken: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct VideoStoryboardPlan {
    pub intro_headline: String,
    pub intro_sub: String,
    pub intro_spoken: String,
    pub wan_bg_prompt: String,
    pub scenes: Vec<StoryboardCarScene>,
    #[serde(default)]
    pub market_summary_spoken: String,
    #[serde(default)]
    pub market_highlights: Vec<String>,
}

pub type VideoStoryboard = VideoStoryboardPlan;

pub const KOKORO_VOICES: &[(&str, &str)] = &[
    ("zm_yunjian", "云健 · 激昂有力男声解说（推荐车源/快报）"),
    ("zf_xiaoxiao", "晓晓 · 温柔清亮女声主播"),
    ("zm_yunyang", "云扬 · 沉稳新闻播报男声"),
    ("zf_xiaobei", "晓北 · 元气活泼女声分享"),
    ("zm_yunxi", "云希 · 年轻阳光男声"),
    ("zf_xiaoyi", "晓伊 · 甜美亲切女声"),
];

/// 彻底清洗昵称、群名和文案中的 Emoji、花体数学字符与内部调试标签，杜绝任何 □ 豆腐块乱码上屏
pub fn clean_display_text(raw: &str) -> String {
    let mut s = raw.to_string();
    while let Some(pos) = s.find("[配") {
        if let Some(end) = s[pos..].find(']') {
            s.replace_range(pos..=pos + end, "");
        } else {
            break;
        }
    }
    let filtered: String = s
        .chars()
        .filter(|&c| {
            let u = c as u32;
            // 仅保留微软雅黑完美支持的 ASCII、常用标点与中日韩统一表意文字，剔除 Emoji/花体符号/PUA
            (0x20..=0x7E).contains(&u)
                || (0x3000..=0x303F).contains(&u)
                || (0x4E00..=0x9FFF).contains(&u)
                || (0xFF01..=0xFF5E).contains(&u)
                || matches!(c, '·' | '—' | '“' | '”' | '‘' | '’' | '…' | '¥')
        })
        .collect();
    filtered.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 剥离车商微信昵称中的招聘/微商前缀与手机号尾巴（如“AA”、“招销售、中介”、“专业收购”、长串电话号）
pub fn clean_seller_name(raw: &str) -> String {
    if raw.trim().starts_with("wxid_") {
        return "认证车商".to_string();
    }
    let mut s = clean_display_text(raw);
    for junk in [
        "招销售、中介", "招销售中介", "招销售", "招中介", "招代理", "诚招代理",
        "专业收购", "高价收车", "长期收车", "全国收车", "大量收车",
    ] {
        s = s.replace(junk, " ");
    }
    s = s.replace("精品二手车行", "精品车行");
    let trimmed = s.trim_start_matches(['A', 'a', '-', '_', '·', ' ']).trim();
    // 剔除连续 5 位及以上的手机号数字串
    let mut out = String::new();
    let mut digit_buf = String::new();
    for ch in trimmed.chars() {
        if ch.is_ascii_digit() {
            digit_buf.push(ch);
        } else {
            if digit_buf.len() < 5 {
                out.push_str(&digit_buf);
            }
            digit_buf.clear();
            out.push(ch);
        }
    }
    if digit_buf.len() < 5 {
        out.push_str(&digit_buf);
    }
    let compact = out
        .trim_matches(['-', '_', '·', '、', '，', ',', '/', ' '])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let has_cjk_or_alpha = compact.chars().any(|c| !c.is_ascii_digit() && !c.is_ascii_punctuation() && c != ' ');
    if compact.chars().count() < 2 || !has_cjk_or_alpha {
        "认证车商".to_string()
    } else {
        trunc_c(&compact, 10)
    }
}

/// 预处理送往双语 IPA 语音合成的文本（统一 〇->零，拆分紧邻字母的三位车系数字如 630GT -> 六三零 GT，保留英文原字母交由原生英语 IPA 发音！）
pub fn normalize_for_zh_tts(text: &str) -> String {
    let clean = clean_display_text(text).replace('〇', "零");
    let chars: Vec<char> = clean.chars().collect();
    let mut out = String::with_capacity(clean.len() + 16);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit()
            && i + 2 < chars.len()
            && chars[i + 1].is_ascii_digit()
            && chars[i + 2].is_ascii_digit()
            && (i + 3 >= chars.len() || !chars[i + 3].is_ascii_digit())
            && (i + 3 < chars.len() && chars[i + 3].is_ascii_alphabetic())
        {
            for k in 0..3 {
                out.push(digit_zh(chars[i + k]));
            }
            out.push(' ');
            i += 3;
            continue;
        }
        out.push(c);
        i += 1;
    }
    let _ = letter_zh('A');
    out
}

fn digit_zh(c: char) -> char {
    match c {
        '0' => '零', '1' => '一', '2' => '二', '3' => '三', '4' => '四',
        '5' => '五', '6' => '六', '7' => '七', '8' => '八', '9' => '九',
        _ => c,
    }
}

fn letter_zh(c: char) -> &'static str {
    match c.to_ascii_uppercase() {
        'A' => "诶", 'B' => "必", 'C' => "西", 'D' => "迪", 'E' => "衣",
        'F' => "艾弗", 'G' => "吉", 'H' => "艾尺", 'I' => "爱", 'J' => "杰",
        'K' => "凯", 'L' => "艾欧", 'M' => "艾姆", 'N' => "恩", 'O' => "欧",
        'P' => "批", 'Q' => "扣", 'R' => "阿尔", 'S' => "艾斯", 'T' => "替",
        'U' => "优", 'V' => "维", 'W' => "达不溜", 'X' => "艾克斯", 'Y' => "歪",
        'Z' => "泽", _ => "",
    }
}

pub fn locate_ffmpeg() -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join("ffmpeg.exe"))
            .find(|p| p.is_file())
    })
}

pub fn has_kokoro_tts() -> bool {
    std::env::var_os("HUITRAIL_KOKORO_DIR").map(PathBuf::from).is_some_and(|path|
        path.join("kokoro-v1.0.onnx").is_file() && path.join("voices-v1.0.bin").is_file())
}

pub async fn probe_comfy_status(comfy_url: &str) -> ComfyProbeStatus {
    let base = comfy_url.trim_end_matches('/');
    let mut st = ComfyProbeStatus {
        kokoro_tts_ready: has_kokoro_tts(),
        ..Default::default()
    };
    let Ok(http) = Client::builder().timeout(Duration::from_millis(2200)).no_proxy().build() else {
        return st;
    };
    if let Ok(resp) = http.get(format!("{base}/system_stats")).send().await {
        if resp.status().is_success() {
            st.online = true;
            if let Ok(v) = resp.json::<Value>().await {
                if let Some(dev) = v.pointer("/devices/0") {
                    st.gpu_name = dev.get("name").and_then(Value::as_str).unwrap_or("GPU").to_string();
                    st.vram_free_gb = dev.get("vram_free").and_then(Value::as_f64).unwrap_or(0.0) as f32 / 1_073_741_824.0;
                    st.vram_total_gb = dev.get("vram_total").and_then(Value::as_f64).unwrap_or(0.0) as f32 / 1_073_741_824.0;
                }
            }
        }
    }
    if st.online {
        if let Ok(resp) = http.get(format!("{base}/models/diffusion_models")).send().await {
            if let Ok(arr) = resp.json::<Vec<String>>().await {
                st.has_wan21_ready = arr.iter().any(|m| m.to_lowercase().contains("wan"));
                st.has_wan21_i2v_ready = arr.iter().any(|m| {
                    let low = m.to_lowercase();
                    low.contains("fun_inp") || low.contains("i2v")
                });
                st.diffusion_models = arr;
            }
        }
    }
    st
}

/// 一次性加载 Kokoro ONNX 模型批量合成所有分镜独立 WAV（1.2 秒内完成全部场景独立配音，用于精准声画对齐）
pub fn synthesize_batch_tts(segments: &[String], voice_id: &str, work_dir: &Path) -> Result<Vec<PathBuf>> {
    synthesize_tts(segments, voice_id, 1.07, work_dir, true)
}

pub(crate) fn synthesize_daily_voice(segments: &[String], work: &Path) -> Result<Vec<PathBuf>> {
    synthesize_tts(segments, "zm_yunjian", 1.08, work, true)
}

fn synthesize_tts(
    segments: &[String],
    voice_id: &str,
    voice_speed: f32,
    work_dir: &Path,
    allow_system_fallback: bool,
) -> Result<Vec<PathBuf>> {
    let norm_lines: Vec<String> = segments.iter().map(|s| normalize_for_zh_tts(s)).collect();
    let json_in = work_dir.join("tts_batch.json");
    fs::write(&json_in, serde_json::to_string(&norm_lines)?)?;

    let py = std::env::var_os("HUITRAIL_PYTHON").unwrap_or_else(|| "python.exe".into());
    let model_dir = std::env::var_os("HUITRAIL_KOKORO_DIR").map(PathBuf::from).unwrap_or_default();
    let model_path = model_dir.join("kokoro-v1.0.onnx");
    let voices_path = model_dir.join("voices-v1.0.bin");
    let model = model_path.display();
    let voices = voices_path.display();

    let mut out_wavs = Vec::with_capacity(segments.len());
    for i in 0..segments.len() {
        out_wavs.push(work_dir.join(format!("tts_seg_{i:02}.wav")));
    }

    if has_kokoro_tts() {
        let py_file = work_dir.join("run_kokoro_batch.py");
        let py_src = format!(
            r#"import json, re, sys
from pathlib import Path
import numpy as np
from misaki import zh
from kokoro_onnx import Kokoro
import soundfile as sf

IPA_WORDS = {{
    "MODEL Y": "mˈɑːdəl waɪ", "MODELY": "mˈɑːdəl waɪ",
    "MODEL 3": "mˈɑːdəl θɹˈiː", "MODEL3": "mˈɑːdəl θɹˈiː",
    "MODEL X": "mˈɑːdəl ˈɛks", "MODEL S": "mˈɑːdəl ˈɛs",
    "SUV": "ˌɛsjuːvˈiː", "MPV": "ˌɛmpiːvˈiː", "EV": "iːvˈiː",
    "PRO": "pɹˈoʊ", "MAX": "mˈæks", "PLUS": "plˈʌs", "MINI": "mˈɪni",
}}
IPA_LETTERS = {{
    'A':'ˈeɪ','B':'bˈiː','C':'sˈiː','D':'dˈiː','E':'ˈiː','F':'ˈɛf','G':'dʒˈiː',
    'H':'ˈeɪtʃ','I':'ˈaɪ','J':'dʒˈeɪ','K':'kˈeɪ','L':'ˈɛl','M':'ˈɛm','N':'ˈɛn',
    'O':'ˈoʊ','P':'pˈiː','Q':'kjˈuː','R':'ˈɑːɹ','S':'ˈɛs','T':'tˈiː','U':'jˈuː',
    'V':'vˈiː','W':'dˈʌbəljuː','X':'ˈɛks','Y':'wˈaɪ','Z':'zˈiː',
}}

g2p = zh.ZHG2P()
k = Kokoro(r'{model}', r'{voices}')

def to_bilingual_ipa(txt):
    t = txt.replace('〇', '零')
    for w, ipa in IPA_WORDS.items():
        t = re.sub(re.escape(w), f" {{ipa}} ", t, flags=re.IGNORECASE)
    parts = re.split(r'([A-Za-z]+)', t)
    out = []
    for p in parts:
        if not p.strip(): continue
        if re.fullmatch(r'[A-Za-z]+', p):
            up = p.upper()
            if up in IPA_WORDS:
                out.append(IPA_WORDS[up])
            else:
                out.append(" ".join(IPA_LETTERS.get(ch, '') for ch in up))
        else:
            ph, _ = g2p(p)
            if ph.strip(): out.append(ph.strip())
    return " ".join(out) if out else "xau↓"

json_path = Path(sys.argv[1])
items = json.loads(json_path.read_text(encoding='utf-8'))
for idx, txt in enumerate(items):
    ph = to_bilingual_ipa(txt if txt.strip() else '好')
    samples, sr = k.create(ph, voice=sys.argv[2], speed={voice_speed}, is_phonemes=True)
    n = len(samples)
    if n > int(sr * 0.12):
        t_axis = np.arange(n, dtype=np.float32) / sr
        # 铺设 -25dB 温暖演播厅轻律动和弦垫底 + 45ms 首尾柔化淡入淡出，消除干念稿感与切段爆音
        pad = (0.35*np.sin(2*np.pi*261.63*t_axis) + 0.28*np.sin(2*np.pi*329.63*t_axis)
               + 0.22*np.sin(2*np.pi*392.00*t_axis) + 0.15*np.sin(2*np.pi*493.88*t_axis))
        lfo = 0.72 + 0.28 * np.sin(2*np.pi*1.6*t_axis)
        mixed = samples * 0.94 + pad * lfo * 0.019
        fade = min(int(sr * 0.045), n // 4)
        env = np.ones(n, dtype=np.float32)
        env[:fade] = np.linspace(0.0, 1.0, fade)
        env[-fade:] = np.linspace(1.0, 0.0, fade)
        samples = np.clip(mixed * env, -0.98, 0.98)
    sf.write(json_path.with_name(f'tts_seg_{{idx:02d}}.wav'), samples, sr)
"#
        );
        fs::write(&py_file, py_src)?;
        let mut cmd = Command::new(py);
        cmd.arg(&py_file).arg(&json_in).arg(voice_id);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        if let Ok(st) = cmd.status() {
            if st.success() && out_wavs.iter().all(|p| p.is_file()) {
                return Ok(out_wavs);
            }
        }
    }

    if !allow_system_fallback {
        return Err(anyhow!("Kokoro 批量合成失败，请检查 Python 环境和模型文件"));
    }

    // 兜底：系统内置语音逐段输出
    for (idx, txt) in norm_lines.iter().enumerate() {
        let dst = &out_wavs[idx];
        let ps = format!(
            "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
             $s.Rate = 1; $s.SetOutputToWaveFile('{}'); $s.Speak('{}'); $s.Dispose()",
            dst.display().to_string().replace('\'', "''"),
            txt.replace('\'', "''")
        );
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-Command", &ps]);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        anyhow::ensure!(cmd.status()?.success() && dst.is_file(), "Windows 系统语音生成失败，请检查中文语音包");
    }
    Ok(out_wavs)
}

pub fn build_wan21_t2v_workflow(
    pos_prompt: &str,
    portrait_9_16: bool,
    frames: u32,
    steps: u32,
) -> Value {
    let (w, h) = if portrait_9_16 { (480, 832) } else { (832, 480) };
    let len = ((frames.clamp(25, 81) - 1) / 4) * 4 + 1;
    let seed = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(42))
        % 999_999_999;

    json!({
        "1": { "class_type": "UNETLoader", "inputs": { "unet_name": "wan2.1_t2v_1.3B_fp16.safetensors", "weight_dtype": "default" } },
        "2": { "class_type": "CLIPLoader", "inputs": { "clip_name": "umt5_xxl_fp8_e4m3fn_scaled.safetensors", "type": "wan" } },
        "3": { "class_type": "VAELoader", "inputs": { "vae_name": "wan_2.1_vae.safetensors" } },
        "4": { "class_type": "CLIPTextEncode", "inputs": { "text": pos_prompt, "clip": ["2", 0] } },
        "5": { "class_type": "CLIPTextEncode", "inputs": { "text": "cars, deformed car, people, ugly, blurry, watermark, text, letters, messy, lowres", "clip": ["2", 0] } },
        "6": { "class_type": "ModelSamplingSD3", "inputs": { "shift": 8.0, "model": ["1", 0] } },
        "7": { "class_type": "EmptyHunyuanLatentVideo", "inputs": { "width": w, "height": h, "length": len, "batch_size": 1 } },
        "8": {
            "class_type": "KSampler",
            "inputs": {
                "seed": seed, "steps": steps.clamp(12, 30), "cfg": 6.0,
                "sampler_name": "uni_pc", "scheduler": "simple", "denoise": 1.0,
                "model": ["6", 0], "positive": ["4", 0], "negative": ["5", 0], "latent_image": ["7", 0]
            }
        },
        "9": { "class_type": "VAEDecode", "inputs": { "samples": ["8", 0], "vae": ["3", 0] } },
        "10": { "class_type": "SaveWEBM", "inputs": { "filename_prefix": "tracememo_wan21", "codec": "vp9", "fps": 16.0, "crf": 22.0, "images": ["9", 0] } }
    })
}

pub async fn submit_and_wait_comfy_video<F>(
    comfy_url: &str,
    workflow: Value,
    work_dir: &Path,
    mut on_progress: F,
) -> Result<PathBuf>
where
    F: FnMut(String),
{
    let base = comfy_url.trim_end_matches('/');
    let http = Client::builder().timeout(Duration::from_secs(30)).no_proxy().build()?;
    on_progress("正在向 ComfyUI 提交动态流光背景渲染...".into());
    let resp = http
        .post(format!("{base}/prompt"))
        .json(&json!({ "prompt": workflow, "client_id": "tracememo-rs" }))
        .send()
        .await
        .context("连接 ComfyUI (127.0.0.1:8188) 失败")?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or_default();
    if !status.is_success() {
        return Err(anyhow!("ComfyUI 返回错误 ({status}): {body}"));
    }
    let prompt_id = body.get("prompt_id").and_then(Value::as_str).ok_or_else(|| anyhow!("缺少 prompt_id"))?.to_string();

    for sec in 0..360u32 {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if sec % 2 == 0 {
            on_progress(format!("ComfyUI Wan2.1 正在渲染片头动态底板（{}s）...", (sec + 1) * 2));
        }
        let Ok(h_resp) = http.get(format!("{base}/history/{prompt_id}")).send().await else { continue };
        let Ok(hist) = h_resp.json::<Value>().await else { continue };
        let Some(entry) = hist.get(&prompt_id) else { continue };
        if entry.pointer("/status/status_str").and_then(Value::as_str) == Some("error") {
            return Err(anyhow!("ComfyUI 执行出错"));
        }
        if let Some(outputs) = entry.get("outputs").and_then(Value::as_object) {
            for (_nid, nout) in outputs {
                for key in ["videos", "gifs", "images"] {
                    if let Some(first) = nout.get(key).and_then(Value::as_array).and_then(|a| a.first()) {
                        let fname = first.get("filename").and_then(Value::as_str).unwrap_or_default();
                        let sub = first.get("subfolder").and_then(Value::as_str).unwrap_or_default();
                        let ft = first.get("type").and_then(Value::as_str).unwrap_or("output");
                        if !fname.is_empty() {
                            let bytes = http.get(format!("{base}/view?filename={fname}&subfolder={sub}&type={ft}")).send().await?.bytes().await?;
                            let dst = work_dir.join(fname);
                            fs::write(&dst, &bytes)?;
                            return Ok(dst);
                        }
                    }
                }
            }
        }
    }
    Err(anyhow!("ComfyUI 渲染超时"))
}

pub async fn upload_image_to_comfy(comfy_url: &str, img_path: &Path) -> Result<String> {
    let base = comfy_url.trim_end_matches('/');
    let bytes = fs::read(img_path)?;
    let fname = img_path.file_name().and_then(|s| s.to_str()).unwrap_or("input.jpg");
    let boundary = "----TMComfyBound8821";
    let mut body = Vec::with_capacity(bytes.len() + 512);
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{fname}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    body.extend_from_slice(&bytes);
    body.extend_from_slice(format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"overwrite\"\r\n\r\ntrue\r\n--{boundary}--\r\n").as_bytes());
    let http = Client::builder().timeout(Duration::from_secs(20)).no_proxy().build()?;
    let v: Value = http.post(format!("{base}/upload/image")).header("Content-Type", format!("multipart/form-data; boundary={boundary}")).body(body).send().await?.json().await?;
    Ok(v.get("name").and_then(Value::as_str).unwrap_or(fname).to_string())
}

/// 判别是否为干净实拍图（剔除过小表情包，并区分 9:20 细长手机 App 网页截屏）
pub fn decode_and_classify_photo(bytes: &[u8]) -> Option<(image::DynamicImage, bool)> {
    let img = image::load_from_memory(bytes).ok()?;
    let (w, h) = (img.width(), img.height());
    if w < 240 || h < 240 {
        return None;
    }
    let ratio = h as f32 / (w as f32);
    let is_real_cam = (0.45..=1.86).contains(&ratio);
    Some((img, is_real_cam))
}

/// 仅渲染纯净无字的实拍车图底板（供 FFmpeg 单独做平滑推拉平移，保证顶层文字框绝不晃动变形）
pub fn render_photo_base_png(img: &image::DynamicImage, portrait: bool, out_png: &Path) -> Result<()> {
    let (cw, ch): (u32, u32) = if portrait { (1080, 1920) } else { (1920, 1080) };
    let bg = img.resize_to_fill(cw, ch, image::imageops::FilterType::Triangle);
    let mut canvas = bg.blur(26.0).to_rgba8();
    // 适度保留 46% 柔和漫反射色彩氛围，彻底告别上下乌漆嘛黑的死黑断层带
    for px in canvas.pixels_mut() {
        px[0] = (px[0] as u16 * 46 / 100 + 10).min(255) as u8;
        px[1] = (px[1] as u16 * 48 / 100 + 12).min(255) as u8;
        px[2] = (px[2] as u16 * 54 / 100 + 18).min(255) as u8;
    }

    let vp_w = if portrait { 1016u32 } else { 1320u32 };
    let vp_h = if portrait { 1030u32 } else { 700u32 };
    let fg = img.resize(vp_w, vp_h, image::imageops::FilterType::Lanczos3).to_rgba8();
    let ox = ((cw - fg.width()) / 2) as i64;
    let oy = if portrait {
        204 + ((vp_h - fg.height()) / 2) as i64
    } else {
        110 + ((vp_h - fg.height()) / 2) as i64
    };
    image::imageops::overlay(&mut canvas, &fg, ox, oy);
    canvas.save(out_png)?;
    Ok(())
}

/// 渲染片头总览大屏（若开启 ComfyUI 则输出半透明 RGBA 图层叠在动态流光视频之上；否则输出深邃渐变海报）
pub fn render_intro_cover_png(
    group_title: &str,
    noun: &str,
    total_listings: usize,
    total_images: usize,
    top_pubs: &[(String, usize)],
    subtitle_text: &str,
    transparent_for_video_bg: bool,
    portrait: bool,
    out_png: &Path,
) -> Result<()> {
    let (cw, ch): (u32, u32) = if portrait { (1080, 1920) } else { (1920, 1080) };
    let g_clean = esc_svg(&trunc_c(&clean_display_text(group_title), 14));
    let bg_rect = if transparent_for_video_bg {
        format!(r##"<rect width="{cw}" height="{ch}" fill="#090D16" fill-opacity="0.56"/>"##)
    } else {
        format!(r##"<rect width="{cw}" height="{ch}" fill="url(#introBg)"/>"##)
    };

    let mut ranks_svg = String::new();
    for (i, (name, cnt)) in top_pubs.iter().take(3).enumerate() {
        let ry = if portrait { 880 + (i as u32) * 112 } else { 520 + (i as u32) * 90 };
        let medal_col = match i { 0 => "#F59E0B", 1 => "#94A3B8", _ => "#D97706" };
        ranks_svg.push_str(&format!(
            r##"<rect x="90" y="{ry}" width="{}" height="92" rx="22" fill="#1E293B" fill-opacity="0.88" stroke="#334155" stroke-width="2"/>
            <rect x="116" y="{}" width="84" height="44" rx="14" fill="{medal_col}"/>
            <text x="158" y="{}" text-anchor="middle" font-size="24" fill="#0F172A" font-weight="bold">TOP {}</text>
            <text x="224" y="{}" font-size="32" fill="#F8FAFC" font-weight="bold">{}</text>
            <text x="{}" y="{}" text-anchor="end" font-size="30" fill="#34D399" font-weight="bold">发布 {cnt} {noun}</text>"##,
            cw - 180,
            ry + 24,
            ry + 55,
            i + 1,
            ry + 57,
            esc_svg(&clean_seller_name(name)),
            cw - 124,
            ry + 57,
        ));
    }

    let sub_lines = wrap_smart_lines(&clean_display_text(subtitle_text), if portrait { 21 } else { 38 }, 2);
    let sub_y = if portrait { 1540u32 } else { 880u32 };
    let mut sub_svg = String::new();
    for (i, sl) in sub_lines.iter().enumerate() {
        sub_svg.push_str(&format!(
            r##"<text x="{}" y="{}" text-anchor="middle" font-size="38" fill="#FDE047" font-weight="bold">{}</text>"##,
            cw / 2,
            sub_y + (i as u32) * 52,
            esc_svg(sl)
        ));
    }

    let stat_left_label = if noun.contains('车') { "本轮上新（台）" } else { "本轮有效情报" };
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{cw}" height="{ch}" viewBox="0 0 {cw} {ch}" font-family="Microsoft YaHei, SimHei, sans-serif">
  <defs>
    <linearGradient id="introBg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#042F2E"/><stop offset="48%" stop-color="#0F172A"/><stop offset="100%" stop-color="#020617"/>
    </linearGradient>
  </defs>
  {bg_rect}
  <rect x="90" y="150" width="240" height="52" rx="26" fill="#10B981"/>
  <text x="210" y="185" text-anchor="middle" font-size="26" fill="#022C22" font-weight="bold">今日群聊情报盘点</text>
  <text x="90" y="290" font-size="58" fill="#FFFFFF" font-weight="bold">{g_clean}</text>
  <rect x="90" y="360" width="{}" height="240" rx="32" fill="#0F172A" fill-opacity="0.82" stroke="#10B981" stroke-opacity="0.5" stroke-width="2"/>
  <text x="140" y="435" font-size="28" fill="#94A3B8">{stat_left_label}</text>
  <text x="140" y="545" font-size="88" fill="#34D399" font-weight="bold">{total_listings}</text>
  <text x="580" y="435" font-size="28" fill="#94A3B8">高清实拍原图</text>
  <text x="580" y="545" font-size="88" fill="#F8FAFC" font-weight="bold">{total_images}</text>
  <text x="90" y="835" font-size="32" fill="#94A3B8" font-weight="bold">主力发车 / 情报贡献榜</text>
  {ranks_svg}
  <rect x="70" y="{}" width="{}" height="150" rx="26" fill="#020617" fill-opacity="0.82"/>
  {sub_svg}
</svg>"##,
        cw - 180,
        sub_y - 54,
        cw - 140,
    );
    rasterize_svg_rgba(&svg, cw, ch, out_png)
}

/// 渲染全透明固定 HUD 图层（中央实拍视窗 alpha=0 完全透空，FFmpeg 叠在动态推拉实拍图上方，文字稳如磐石绝不晃动）
#[allow(clippy::too_many_arguments)]
pub fn render_stationary_hud_png(
    car_index: usize,
    total_cars: usize,
    group_title: &str,
    seller_name: &str,
    model_title: &str,
    price_hint: &str,
    spec_tags: &[String],
    subtitle_clause: &str,
    portrait: bool,
    out_png: &Path,
) -> Result<()> {
    let (cw, ch): (u32, u32) = if portrait { (1080, 1920) } else { (1920, 1080) };
    let g_clean = esc_svg(&trunc_c(&clean_display_text(group_title), 14));
    let s_clean = esc_svg(&clean_seller_name(seller_name));
    let m_lines = wrap_smart_lines(&clean_display_text(model_title), if portrait { 20 } else { 38 }, 2);

    // 自动拆分竖线/斜杠复合标签，并提取独立金色报价牌（杜绝价格在绿标末尾被截断成 报13...）
    let mut flat_tags: Vec<String> = Vec::new();
    let mut detected_price = clean_display_text(price_hint);
    for raw_t in spec_tags {
        for sub in raw_t.split(['|', '｜', '/']) {
            let st = clean_display_text(sub);
            if st.is_empty() { continue; }
            if detected_price.is_empty()
                && (st.contains("报") || st.contains("价") || st.contains("试探") || st.contains("批发") || (st.contains("万") && !st.contains("公里") && !st.contains("km")))
            {
                detected_price = st;
            } else {
                flat_tags.push(st);
            }
        }
    }

    let card_y = if portrait { 1286u32 } else { 742u32 };
    let card_h = if m_lines.len() > 1 { 296u32 } else { 248u32 };
    let mut title_svg = String::new();
    for (i, ml) in m_lines.iter().enumerate() {
        title_svg.push_str(&format!(
            r##"<text x="86" y="{}" font-size="42" fill="#FFFFFF" font-weight="bold">{}</text>"##,
            card_y + 110 + (i as u32) * 50,
            esc_svg(ml)
        ));
    }

    // 右上角独立琥珀金报价铭牌
    let price_svg = if !detected_price.is_empty() {
        let pc = trunc_c(&detected_price, 10);
        let pw = calc_pill_px(&pc, 25, 44);
        let px = cw - 86 - pw;
        let py = card_y + 20;
        format!(
            r##"<rect x="{px}" y="{py}" width="{pw}" height="46" rx="14" fill="#F59E0B"/>
            <text x="{}" y="{}" text-anchor="middle" font-size="25" fill="#0F172A" font-weight="bold">{}</text>"##,
            px + pw / 2,
            py + 32,
            esc_svg(&pc)
        )
    } else {
        String::new()
    };

    let pill_y = card_y + 130 + (m_lines.len() as u32) * 50;
    let mut pills_svg = String::new();
    let mut px_cur = 86u32;
    for tag in flat_tags.iter().take(3) {
        let tc = trunc_c(tag, 9);
        if tc.is_empty() { continue; }
        let pw = calc_pill_px(&tc, 25, 46);
        if px_cur + pw > cw - 80 { break; }
        pills_svg.push_str(&format!(
            r##"<rect x="{px_cur}" y="{pill_y}" width="{pw}" height="48" rx="14" fill="#065F46" stroke="#10B981" stroke-width="1.5"/>
            <text x="{}" y="{}" text-anchor="middle" font-size="25" fill="#ECFDF5" font-weight="bold">{}</text>"##,
            px_cur + pw / 2,
            pill_y + 33,
            esc_svg(&tc)
        ));
        px_cur += pw + 18;
    }

    let sub_y = if portrait { 1614u32 } else { 940u32 };
    let sub_lines = wrap_smart_lines(&clean_display_text(subtitle_clause), if portrait { 22 } else { 42 }, 2);
    let mut sub_svg = String::new();
    for (i, sl) in sub_lines.iter().enumerate() {
        sub_svg.push_str(&format!(
            r##"<text x="{}" y="{}" text-anchor="middle" font-size="38" fill="#FDE047" font-weight="bold">{}</text>"##,
            cw / 2,
            sub_y + 54 + (i as u32) * 50,
            esc_svg(sl)
        ));
    }

    let vp_frame = if portrait {
        r##"<rect x="30" y="198" width="1020" height="1050" rx="26" fill="none" stroke="#475569" stroke-opacity="0.48" stroke-width="2"/>"##
    } else {
        ""
    };

    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{cw}" height="{ch}" viewBox="0 0 {cw} {ch}" font-family="Microsoft YaHei, SimHei, sans-serif">
  <rect x="52" y="64" width="{}" height="110" rx="28" fill="#090D16" fill-opacity="0.84" stroke="#334155" stroke-width="2"/>
  <rect x="80" y="88" width="176" height="62" rx="18" fill="#10B981"/>
  <text x="168" y="129" text-anchor="middle" font-size="28" fill="#022C22" font-weight="bold">精选 {car_index}/{total_cars}</text>
  <text x="282" y="130" font-size="34" fill="#F8FAFC" font-weight="bold">{g_clean}</text>
  {vp_frame}
  <rect x="52" y="{card_y}" width="{}" height="{card_h}" rx="30" fill="#090D16" fill-opacity="0.90" stroke="#1E293B" stroke-width="2"/>
  <text x="86" y="{}" font-size="26" fill="#38BDF8" font-weight="bold">发布车商：{s_clean}</text>
  {price_svg}
  {title_svg}
  {pills_svg}

  <rect x="52" y="{sub_y}" width="{}" height="156" rx="26" fill="#020617" fill-opacity="0.90" stroke="#FDE047" stroke-opacity="0.35" stroke-width="1.5"/>
  {sub_svg}
</svg>"##,
        cw - 104,
        cw - 104,
        card_y + 52,
        cw - 104,
    );
    rasterize_svg_rgba(&svg, cw, ch, out_png)
}

fn calc_pill_px(text: &str, font_px: u32, pad: u32) -> u32 {
    let w: u32 = text
        .chars()
        .map(|c| if c.is_ascii() { (font_px * 62) / 100 } else { font_px + 3 })
        .sum();
    w + pad
}

fn rasterize_svg_rgba(svg: &str, cw: u32, ch: u32, out_png: &Path) -> Result<()> {
    let opt = usvg::Options {
        font_family: "Microsoft YaHei".to_string(),
        fontdb: crate::poster::shared_svg_fontdb(),
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &opt).map_err(|e| anyhow!("SVG 解析失败: {e}"))?;
    let mut pix = tiny_skia::Pixmap::new(cw, ch).ok_or_else(|| anyhow!("画布分配失败"))?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pix.as_mut());
    let png_bytes = pix.encode_png().map_err(|e| anyhow!("PNG 编码失败: {e}"))?;
    fs::write(out_png, png_bytes)?;
    Ok(())
}

pub fn render_intro_segment_mp4(
    intro_png: &Path,
    comfy_bg_clip: Option<&Path>,
    intro_wav: Option<&Path>,
    portrait: bool,
    out_seg_mp4: &Path,
) -> Result<()> {
    let ffmpeg = locate_ffmpeg().ok_or_else(|| anyhow!("未找到 ffmpeg.exe"))?;
    let (cw, ch) = if portrait { (1080, 1920) } else { (1920, 1080) };
    let dur = intro_wav.and_then(probe_wav_duration_secs).unwrap_or(4.2) + 0.20;
    let dur_s = format!("{dur:.2}");

    if let Some(clip) = comfy_bg_clip.filter(|p| p.is_file()) {
        let fc = format!(
            "[0:v]scale={cw}:{ch}:force_original_aspect_ratio=increase,crop={cw}:{ch},fps=30[bg];[bg][1:v]overlay=0:0,format=yuv420p[v]"
        );
        if let Some(wav) = intro_wav.filter(|p| p.is_file()) {
            run_ffmpeg(&ffmpeg, &[
                "-y", "-stream_loop", "-1", "-i", &clip.to_string_lossy(),
                "-i", &intro_png.to_string_lossy(), "-i", &wav.to_string_lossy(),
                "-filter_complex", &fc, "-map", "[v]", "-map", "2:a",
                "-t", &dur_s, "-c:v", "libx264", "-preset", "veryfast", "-crf", "19",
                "-c:a", "aac", "-b:a", "192k", "-ar", "24000", "-ac", "1",
                &out_seg_mp4.to_string_lossy(),
            ])?;
        } else {
            run_ffmpeg(&ffmpeg, &[
                "-y", "-stream_loop", "-1", "-i", &clip.to_string_lossy(),
                "-i", &intro_png.to_string_lossy(),
                "-filter_complex", &fc, "-map", "[v]",
                "-t", &dur_s, "-c:v", "libx264", "-preset", "veryfast", "-crf", "19",
                &out_seg_mp4.to_string_lossy(),
            ])?;
        }
    } else {
        let frames = ((dur * 30.0).round() as u32).max(60);
        let zf = format!(
            "zoompan=z='min(zoom+0.0005,1.032)':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={frames}:s={cw}x{ch}:fps=30,format=yuv420p"
        );
        if let Some(wav) = intro_wav.filter(|p| p.is_file()) {
            run_ffmpeg(&ffmpeg, &[
                "-y", "-i", &intro_png.to_string_lossy(),
                "-i", &wav.to_string_lossy(),
                "-vf", &zf, "-t", &dur_s,
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "19",
                "-c:a", "aac", "-b:a", "192k", "-ar", "24000", "-ac", "1",
                &out_seg_mp4.to_string_lossy(),
            ])?;
        } else {
            run_ffmpeg(&ffmpeg, &[
                "-y", "-i", &intro_png.to_string_lossy(),
                "-vf", &zf, "-t", &dur_s,
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "19",
                &out_seg_mp4.to_string_lossy(),
            ])?;
        }
    }
    Ok(())
}

/// 合成单台车的「多角度实拍平滑运镜 + 固定清晰 HUD + 分句同步字幕 + 独立配音」锁死片段
pub fn render_car_lockstep_segment_mp4(
    scene_idx: usize,
    sub_pairs: &[(PathBuf, PathBuf, f64)], // (photo_base_png, stationary_hud_png, weight)
    scene_wav: Option<&Path>,
    portrait: bool,
    work_dir: &Path,
    out_seg_mp4: &Path,
) -> Result<()> {
    let ffmpeg = locate_ffmpeg().ok_or_else(|| anyhow!("未找到 ffmpeg.exe"))?;
    let (cw, ch) = if portrait { (1080, 1920) } else { (1920, 1080) };
    let total_dur = scene_wav.and_then(probe_wav_duration_secs).unwrap_or(5.5) + 0.22;
    let weight_sum: f64 = sub_pairs.iter().map(|x| x.2).sum::<f64>().max(1.0);

    let mut sub_mp4s = Vec::new();
    for (j, (base_png, hud_png, w)) in sub_pairs.iter().enumerate() {
        let sub_dur = (total_dur * (*w / weight_sum)).max(1.4);
        let frames = ((sub_dur * 30.0).round() as u32).max(42);
        let z_expr = if (scene_idx + j) % 2 == 0 {
            format!("zoompan=z='min(zoom+0.0009,1.07)':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={frames}:s={cw}x{ch}:fps=30")
        } else {
            format!("zoompan=z='if(eq(on,1),1.07,max(1.0,zoom-0.0009))':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={frames}:s={cw}x{ch}:fps=30")
        };
        let fc = format!("[0:v]{z_expr}[bg];[bg][1:v]overlay=0:0,format=yuv420p[v]");
        let sub_out = work_dir.join(format!("car_{scene_idx:02}_sub_{j:02}.mp4"));
        run_ffmpeg(&ffmpeg, &[
            "-y", "-i", &base_png.to_string_lossy(), "-i", &hud_png.to_string_lossy(),
            "-filter_complex", &fc, "-map", "[v]",
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "19",
            &sub_out.to_string_lossy(),
        ])?;
        sub_mp4s.push(sub_out);
    }

    let list_file = work_dir.join(format!("car_{scene_idx:02}_list.txt"));
    let body = sub_mp4s
        .iter()
        .map(|p| format!("file '{}'", p.to_string_lossy().replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&list_file, body)?;

    if let Some(wav) = scene_wav.filter(|p| p.is_file()) {
        run_ffmpeg(&ffmpeg, &[
            "-y", "-f", "concat", "-safe", "0", "-i", &list_file.to_string_lossy(),
            "-i", &wav.to_string_lossy(),
            "-af", "apad=pad_dur=0.3", "-shortest",
            "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-ar", "24000", "-ac", "1",
            &out_seg_mp4.to_string_lossy(),
        ])?;
    } else {
        run_ffmpeg(&ffmpeg, &[
            "-y", "-f", "concat", "-safe", "0", "-i", &list_file.to_string_lossy(),
            "-c:v", "copy", &out_seg_mp4.to_string_lossy(),
        ])?;
    }
    Ok(())
}

pub fn concat_all_scene_mp4s(segments: &[PathBuf], work_dir: &Path, out_mp4: &Path) -> Result<()> {
    let ffmpeg = locate_ffmpeg().ok_or_else(|| anyhow!("未找到 ffmpeg.exe"))?;
    let concat_txt = work_dir.join("final_scenes.txt");
    let body = segments
        .iter()
        .map(|p| format!("file '{}'", p.to_string_lossy().replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&concat_txt, body)?;
    run_ffmpeg(&ffmpeg, &[
        "-y", "-f", "concat", "-safe", "0", "-i", &concat_txt.to_string_lossy(),
        "-c", "copy", "-movflags", "+faststart",
        &out_mp4.to_string_lossy(),
    ])
}

pub fn split_spoken_into_clauses(spoken: &str, target_n: usize) -> Vec<String> {
    let raw_parts: Vec<String> = clean_display_text(spoken)
        .split(['，', '。', '！', '？', '；', ',', '!'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if raw_parts.is_empty() {
        return vec![clean_display_text(spoken)];
    }
    // 确保每屏字幕绝不超过 36 个字符（两行稳稳装下，绝不发生尾字截断吞字！）
    let mut bounded = Vec::new();
    for p in raw_parts {
        if p.chars().count() <= 36 {
            bounded.push(p);
        } else {
            for line in wrap_smart_lines(&p, 34, 6) {
                bounded.push(line);
            }
        }
    }
    let mut merged: Vec<String> = Vec::new();
    for seg in bounded {
        let cur_len = merged.len();
        if let Some(last) = merged.last_mut() {
            if cur_len >= target_n && last.chars().count() + 1 + seg.chars().count() <= 34 {
                last.push('，');
                last.push_str(&seg);
                continue;
            }
        }
        merged.push(seg);
    }
    merged
}

pub(crate) fn ffmpeg_command(ffmpeg: &Path) -> Command {
    let mut cmd = Command::new(ffmpeg);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn run_ffmpeg(ffmpeg: &Path, args: &[&str]) -> Result<()> {
    let out = ffmpeg_command(ffmpeg).args(args).output().context("调用 ffmpeg 失败")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: String = err.chars().rev().take(320).collect::<String>().chars().rev().collect();
        return Err(anyhow!("FFmpeg 错误: {tail}"));
    }
    Ok(())
}

pub fn probe_wav_duration_secs(wav_path: &Path) -> Option<f64> {
    let b = fs::read(wav_path).ok()?;
    if b.len() < 44 || &b[0..4] != b"RIFF" {
        return None;
    }
    let byte_rate = u32::from_le_bytes([b[28], b[29], b[30], b[31]]);
    (byte_rate > 0).then(|| ((b.len() - 44) as f64) / (byte_rate as f64))
}

/// 智能不劈裂断行：连续的英文单词、车型代号与数字小数（如 23, 13.5, Model, XT6）作为整体，绝不跨行劈成两半
pub(crate) fn wrap_smart_lines(s: &str, max_units: usize, max_lines: usize) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut ascii_buf = String::new();
    for ch in s.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-') {
            ascii_buf.push(ch);
        } else {
            if !ascii_buf.is_empty() {
                tokens.push(std::mem::take(&mut ascii_buf));
            }
            tokens.push(ch.to_string());
        }
    }
    if !ascii_buf.is_empty() {
        tokens.push(ascii_buf);
    }

    let unit_len = |tok: &str| -> usize {
        tok.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum::<usize>().div_ceil(2).max(1)
    };

    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_u = 0usize;
    for tok in tokens {
        let u = unit_len(&tok);
        if ["，", ",", "。", ".", "、", "；", ";", "：", ":", "！", "!", "？", "?", ")", "）"]
            .contains(&tok.as_str())
        {
            if !cur.trim().is_empty() {
                cur.truncate(cur.trim_end().len());
                cur.push_str(&tok);
                cur_u += u;
            }
            continue;
        }
        if cur_u + u > max_units && !cur.is_empty() {
            lines.push(cur.trim().to_string());
            if lines.len() >= max_lines {
                return lines;
            }
            cur = tok.trim_start().to_string();
            cur_u = if cur.is_empty() { 0 } else { u };
        } else {
            cur.push_str(&tok);
            cur_u += u;
        }
    }
    if !cur.trim().is_empty() && lines.len() < max_lines {
        lines.push(cur.trim().to_string());
    }
    lines
}

fn trunc_c(s: &str, max: usize) -> String {
    let mut c = s.chars();
    let h: String = c.by_ref().take(max).collect();
    if c.next().is_some() { format!("{h}…") } else { h }
}

pub(crate) fn esc_svg(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// 构建适配 8GB 显存的 Wan 2.1 Fun-Inpaint 1.3B 图生视频（Image-to-Video）工作流
pub fn build_wan21_fun_i2v_workflow(
    uploaded_img_name: &str,
    pos_prompt: &str,
    img_is_landscape: bool,
    frames: u32,
    steps: u32,
) -> Value {
    let (w, h) = if img_is_landscape { (672, 480) } else { (480, 672) };
    let len = ((frames.clamp(25, 65) - 1) / 4) * 4 + 1;
    let seed = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(88))
        % 999_999_999;

    json!({
        "1": { "class_type": "UNETLoader", "inputs": { "unet_name": "wan2.1_fun_inp_1.3B_bf16.safetensors", "weight_dtype": "default" } },
        "2": { "class_type": "CLIPLoader", "inputs": { "clip_name": "umt5_xxl_fp8_e4m3fn_scaled.safetensors", "type": "wan" } },
        "3": { "class_type": "VAELoader", "inputs": { "vae_name": "wan_2.1_vae.safetensors" } },
        "4": { "class_type": "CLIPTextEncode", "inputs": { "text": pos_prompt, "clip": ["2", 0] } },
        "5": { "class_type": "CLIPTextEncode", "inputs": { "text": "morphing, deformed car, warped wheels, blurry, distortion, glitch, watermark, text, shaky", "clip": ["2", 0] } },
        "6": { "class_type": "ModelSamplingSD3", "inputs": { "shift": 8.0, "model": ["1", 0] } },
        "11": { "class_type": "LoadImage", "inputs": { "image": uploaded_img_name } },
        "7": {
            "class_type": "WanFunInpaintToVideo",
            "inputs": {
                "positive": ["4", 0],
                "negative": ["5", 0],
                "vae": ["3", 0],
                "start_image": ["11", 0],
                "width": w,
                "height": h,
                "length": len,
                "batch_size": 1
            }
        },
        "8": {
            "class_type": "KSampler",
            "inputs": {
                "seed": seed, "steps": steps.clamp(12, 26), "cfg": 6.0,
                "sampler_name": "uni_pc", "scheduler": "simple", "denoise": 1.0,
                "model": ["6", 0], "positive": ["7", 0], "negative": ["7", 1], "latent_image": ["7", 2]
            }
        },
        "9": { "class_type": "VAEDecode", "inputs": { "samples": ["8", 0], "vae": ["3", 0] } },
        "10": { "class_type": "SaveWEBM", "inputs": { "filename_prefix": "tracememo_i2v", "codec": "vp9", "fps": 16.0, "crf": 21.0, "images": ["9", 0] } }
    })
}

/// 首镜播真动态视频（正+倒放丝滑无跳帧呼吸运镜），若该车有第 2/3 张内饰或侧面实拍图则在后半句自动切换展示多角度细节！
#[allow(clippy::too_many_arguments)]
pub fn render_video_clip_lockstep_segment_mp4(
    scene_idx: usize,
    raw_video_path: &Path,
    extra_photo_bases: &[PathBuf],
    hud_weights: &[(PathBuf, f64)],
    scene_wav: Option<&Path>,
    portrait: bool,
    work_dir: &Path,
    out_seg_mp4: &Path,
) -> Result<()> {
    let ffmpeg = locate_ffmpeg().ok_or_else(|| anyhow!("未找到 ffmpeg.exe"))?;
    let (cw, ch) = if portrait { (1080, 1920) } else { (1920, 1080) };
    let (vp_w, vp_h, vp_y) = if portrait { (1008, 1038, 204) } else { (1320, 700, 110) };
    let total_dur = scene_wav.and_then(probe_wav_duration_secs).unwrap_or(5.5) + 0.20;
    let w_sum: f64 = hud_weights.iter().map(|x| x.1).sum::<f64>().max(1.0);

    // 先把短 I2V 片段预生成一条正放+丝滑倒放（Ping-Pong）无缝长母带，彻底消灭 3 秒瞬移跳帧！
    let pingpong_mp4 = work_dir.join(format!("vclip_{scene_idx:02}_pingpong.mp4"));
    let pp_fc = "[0:v]setpts=1.18*PTS,fps=30,split=2[fwd][rev0];[rev0]reverse[rev];[fwd][rev]concat=n=2:v=1:a=0,format=yuv420p[v]";
    let use_pingpong = run_ffmpeg(&ffmpeg, &[
        "-y", "-i", &raw_video_path.to_string_lossy(),
        "-filter_complex", pp_fc, "-map", "[v]", "-an",
        "-c:v", "libx264", "-preset", "veryfast", "-crf", "18",
        &pingpong_mp4.to_string_lossy(),
    ]).is_ok() && pingpong_mp4.is_file();
    let video_src = if use_pingpong { pingpong_mp4.as_path() } else { raw_video_path };

    let mut sub_mp4s = Vec::new();
    let mut cur_offset = 0.0_f64;
    for (j, (hud_png, w)) in hud_weights.iter().enumerate() {
        let sub_dur = (total_dur * (*w / w_sum)).max(1.4);
        let sub_out = work_dir.join(format!("vclip_{scene_idx:02}_sub_{j:02}.mp4"));

        // 第 1 句播 AI 动态/原片视频；从第 2 句起若该车有内饰/侧面第二实拍图，自动切过去展示真车内饰细节！
        if j >= 1 && !extra_photo_bases.is_empty() {
            let base_png = &extra_photo_bases[(j - 1) % extra_photo_bases.len()];
            let frames = ((sub_dur * 30.0).round() as u32).max(42);
            let fc = format!(
                "[0:v]zoompan=z='min(zoom+0.0008,1.06)':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={frames}:s={cw}x{ch}:fps=30[bg];\
                 [bg][1:v]overlay=0:0,format=yuv420p[v]"
            );
            run_ffmpeg(&ffmpeg, &[
                "-y", "-i", &base_png.to_string_lossy(), "-i", &hud_png.to_string_lossy(),
                "-filter_complex", &fc, "-map", "[v]",
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "19",
                &sub_out.to_string_lossy(),
            ])?;
        } else {
            let fc = format!(
                "[0:v]fps=30,split=2[bg0][fg0];\
                 [bg0]scale={cw}:{ch}:force_original_aspect_ratio=increase,crop={cw}:{ch},boxblur=20:2,eq=brightness=-0.10:saturation=1.18[bg];\
                 [fg0]scale={vp_w}:{vp_h}:force_original_aspect_ratio=decrease[fg];\
                 [bg][fg]overlay=(W-w)/2:{vp_y}+({vp_h}-h)/2[base];\
                 [base][1:v]overlay=0:0,format=yuv420p[v]"
            );
            run_ffmpeg(&ffmpeg, &[
                "-y", "-stream_loop", "-1", "-ss", &format!("{cur_offset:.2}"),
                "-i", &video_src.to_string_lossy(),
                "-i", &hud_png.to_string_lossy(),
                "-filter_complex", &fc, "-map", "[v]", "-an",
                "-t", &format!("{sub_dur:.2}"),
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "19",
                &sub_out.to_string_lossy(),
            ])?;
            cur_offset += sub_dur;
        }
        sub_mp4s.push(sub_out);
    }

    let list_file = work_dir.join(format!("vclip_{scene_idx:02}_list.txt"));
    let body = sub_mp4s
        .iter()
        .map(|p| format!("file '{}'", p.to_string_lossy().replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&list_file, body)?;

    if let Some(wav) = scene_wav.filter(|p| p.is_file()) {
        run_ffmpeg(&ffmpeg, &[
            "-y", "-f", "concat", "-safe", "0", "-i", &list_file.to_string_lossy(),
            "-i", &wav.to_string_lossy(),
            "-af", "apad=pad_dur=0.3", "-shortest",
            "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-ar", "24000", "-ac", "1",
            &out_seg_mp4.to_string_lossy(),
        ])?;
    } else {
        run_ffmpeg(&ffmpeg, &[
            "-y", "-f", "concat", "-safe", "0", "-i", &list_file.to_string_lossy(),
            "-c:v", "copy", &out_seg_mp4.to_string_lossy(),
        ])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_v6_video_config_migration_and_punctuation() {
        let work = crate::explainer_video::WorkDir::create(&std::env::temp_dir()).unwrap();
        fs::write(work.0.join("video_studio_config.json"), r#"{"mode":"RealPhotoMix","voice_speed":1.25}"#).unwrap();
        let mut cfg = VideoStudioConfig::load(&work.0);
        assert!(cfg.v6_default_blackboard);
        assert_eq!(cfg.mode, VideoGenMode::BlackboardDaily);
        assert_eq!(cfg.voice_speed, 1.25);
        assert!(fs::read_to_string(work.0.join("video_studio_config.json")).unwrap().contains("v6_default_blackboard"));
        cfg.mode = VideoGenMode::ComfyWanHybrid;
        cfg.save(&work.0);
        assert_eq!(VideoStudioConfig::load(&work.0).mode, VideoGenMode::ComfyWanHybrid);
        assert_eq!(wrap_smart_lines("状态正常, 左前角有过钣金", 4, 3), ["状态正常,", "左前角有", "过钣金"]);
        assert_eq!(wrap_smart_lines("甲乙。丙丁！戊己", 2, 3), ["甲乙。", "丙丁！", "戊己"]);
    }

    #[test]
    fn test_v2_lockstep_render_visual_check() {
        let out_dir = PathBuf::from(r"target\v2_verify");
        let _ = fs::remove_dir_all(&out_dir);
        fs::create_dir_all(&out_dir).unwrap();

        // 验证特殊符号清洗、车商去广告、不劈裂数字断行与 JSON 解析
        assert_eq!(clean_display_text("🐯示例车友🐯二手车捡漏群"), "示例车友二手车捡漏群");
        assert_eq!(clean_seller_name("保山佳越二手车 李兵 招销售、中介"), "保山佳越二手车 李兵");
        assert_eq!(clean_seller_name("AA济南精品二手车行"), "济南精品车行");
        assert_eq!(clean_seller_name("2203"), "认证车商");
        let wrapped = wrap_smart_lines("第2台看示例车商刚发的，23年Model Y长续航版一手车13万公里", 22, 2);
        assert!(wrapped.iter().all(|l| !l.ends_with('2') || l.ends_with("23")));

        let sample_json = r#"{"intro_spoken":"示例车友车源群今日快报！本轮上新87台好车，精选4台尖货速看！","wan_bg_prompt":"dark studio","scenes":[{"listing_idx":0,"model_title":"23款 特斯拉 Model Y 长续航版","price_tag":"报价13.8万","spec_tags":["2023年上牌","一手13万km","原版好车况"],"seller_clean":"示例车商","spoken":"先看示例车商带来的这台23年特斯拉Model Y长续航版，一手实表13万公里，外观内饰相当精神！"}]}"#;
        let parsed_plan: VideoStoryboardPlan = serde_json::from_str(sample_json).expect("VideoStoryboardPlan serde default must succeed");
        assert_eq!(parsed_plan.scenes.len(), 1);
        assert_eq!(parsed_plan.scenes[0].spec_tags.len(), 3);
        assert_eq!(parsed_plan.scenes[0].price_tag, "报价13.8万");

        let tts_norm = normalize_for_zh_tts("20款宝马630GT，实表4.8万公里");
        assert!(tts_norm.contains("六三零 GT"));

        // 渲染片头大屏 PNG
        let intro_png = out_dir.join("intro.png");
        render_intro_cover_png(
            "🐯示例车友🐯二手车捡漏群",
            "台车源",
            18,
            64,
            &[
                ("二手车 阿军".into(), 5),
                ("长沙小强哥".into(), 4),
                ("格调℡🌟".into(), 3),
            ],
            "示例车友二手车群最新盘点来了，本轮共上新十八台好车",
            false,
            true,
            &intro_png,
        )
        .unwrap();

        // 取真车照片渲染动静分离帧并合成 30fps 测试片段
        let sample_jpg = Path::new(r"target\frame_06.jpg");
        if sample_jpg.is_file() {
            let src = image::open(sample_jpg).unwrap();
            let cropped = src.crop_imm(20, 180, src.width() - 40, 420);
            let base_png = out_dir.join("base.png");
            let hud_png = out_dir.join("hud.png");
            render_photo_base_png(&cropped, true, &base_png).unwrap();
            render_stationary_hud_png(
                1,
                3,
                "🐯示例车友🐯二手车捡漏群",
                "AA济南精品二手车行",
                "23款 长城炮黑弹 越野定制版",
                "报价13.8万",
                &["2023年上牌".into(), "实表2万km".into(), "一手原版原漆".into()],
                "第一台看小强哥刚发的二三年长城炮黑弹，一手原版原漆几乎没开",
                true,
                &hud_png,
            )
            .unwrap();

            let wavs = synthesize_batch_tts(
                &[
                    "示例车友二手车群最新盘点来了！本轮共上新十八台硬货！".into(),
                    "第一台看二零款宝马630GT豪华套装，一手实表四点八万公里，车况板正！".into(),
                ],
                "zm_yunjian",
                &out_dir,
            )
            .unwrap();
            let seg0 = out_dir.join("seg0.mp4");
            let seg1 = out_dir.join("seg1.mp4");
            let final_mp4 = out_dir.join("v2_demo.mp4");
            render_intro_segment_mp4(&intro_png, None, wavs.first().map(PathBuf::as_path), true, &seg0).unwrap();
            render_car_lockstep_segment_mp4(0, &[(base_png, hud_png, 1.0)], wavs.get(1).map(PathBuf::as_path), true, &out_dir, &seg1).unwrap();
            concat_all_scene_mp4s(&[seg0, seg1], &out_dir, &final_mp4).unwrap();
            assert!(final_mp4.is_file());
        }
    }
}
