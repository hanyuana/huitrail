use crate::types::{ChatMessage, ParsedMessageBody, SessionSummary};

/// 提供逼真的离线演练会话与消息数据，方便在本机未登录微信时直接体验：
/// 会话浏览、FTS5 检索、RAM 字节预算淘汰、三层 AI 记忆构建与 Magpie 问答。
pub fn demo_sessions() -> Vec<SessionSummary> {
    let base_ts = 1_764_200_000i64;
    vec![
        SessionSummary {
            username: "48291038471@chatroom".to_string(),
            display_name: "Rust 架构与核心研发群".to_string(),
            remark: String::new(),
            wechat_nickname: "Rust 架构与核心研发群".to_string(),
            wxid: "48291038471@chatroom".to_string(),
            is_group: true,
            is_muted: false,
            avatar_url: None,
            last_timestamp: base_ts + 3600,
            last_preview: "陈工：周五前把 HuiTrail 的 64MB 内存预算压测跑完，AI 网关统一走本机 Magpie 3425 端口".to_string(),
        },
        SessionSummary {
            username: "wxid_linwei_pm".to_string(),
            display_name: "林薇（产品负责人）".to_string(),
            remark: "林薇-PM".to_string(),
            wechat_nickname: "LinWei".to_string(),
            wxid: "wxid_linwei_pm".to_string(),
            is_group: false,
            is_muted: false,
            avatar_url: None,
            last_timestamp: base_ts + 2400,
            last_preview: "下周二下午三点在深圳南山科技园 B 座 1203 室做 v1.0 评审，记得带上内存对比数据".to_string(),
        },
        SessionSummary {
            username: "59102837465@chatroom".to_string(),
            display_name: "家庭出游与周末安排".to_string(),
            remark: String::new(),
            wechat_nickname: "家庭出游与周末安排".to_string(),
            wxid: "59102837465@chatroom".to_string(),
            is_group: true,
            is_muted: true,
            avatar_url: None,
            last_timestamp: base_ts + 1200,
            last_preview: "老妈：爸对海鲜过敏，周六聚餐订在粤菜馆清淡一点，晚上七点开席".to_string(),
        },
    ]
}

pub fn demo_messages(session_id: &str) -> Vec<ChatMessage> {
    let base_ts = 1_764_200_000i64;
    match session_id {
        "48291038471@chatroom" => vec![
            mk_msg(101, session_id, base_ts + 600, false, "wxid_chen_arch", "陈工", "大家看下原版 Electron 的内存占用，打开大群聊直接冲到 920MB，主要是 V8 里缓存了太多未裁剪的原始消息对象。"),
            mk_msg(102, session_id, base_ts + 1200, true, "wxid_me", "我", "嗯，我准备用 Tauri v2 + Rust 重写底层，把 wxid 和群 ID 全部做 SymbolInterner 驻留，页面缓存改成按真实字节权重的 TinyLFU。"),
            mk_msg(103, session_id, base_ts + 1800, false, "wxid_zhou_ai", "周博（AI组）", "AI 这块千万别再让用户到处填 OpenAI/Claude Key 了！我们开发机都装了 Magpie（默认 127.0.0.1:3425），直接调本地网关就能复用订阅和故障转移。"),
            mk_msg(104, session_id, base_ts + 2400, true, "wxid_me", "我", "同意，而且如果检测到 Magpie 没启动，Rust 后台可以直接无窗口拉起 magpie serve，再把长期记忆分成工作记忆、FTS5 情景分块和语义事实三层。"),
            mk_msg(105, session_id, base_ts + 3600, false, "wxid_chen_arch", "陈工", "拍板了！周五前把 HuiTrail 的 64MB 内存预算压测跑完，AI 网关统一走本机 Magpie 3425 端口，测试报告发群里。"),
        ],
        "wxid_linwei_pm" => vec![
            mk_msg(201, session_id, base_ts + 800, false, "wxid_linwei_pm", "林薇-PM", "嗨，新版微信助手的里程碑时间确定了吗？老板很关心两件事：一是能不能免配 API Key，二是回答能不能跳回原聊天记录。"),
            mk_msg(202, session_id, base_ts + 1500, true, "wxid_me", "我", "都已经搞定了：模型直接走本机 Magpie，数据库密钥用系统 DPAPI 自动加密保存；每条 AI 回答和提炼出的长期记忆都绑定了 session_id + local_id 原话证据。"),
            mk_msg(203, session_id, base_ts + 2400, false, "wxid_linwei_pm", "林薇-PM", "太棒了！下周二下午三点在深圳南山科技园 B 座 1203 室做 v1.0 评审，记得带上 Electron 和 Rust 版的内存对比数据。"),
        ],
        "59102837465@chatroom" => vec![
            mk_msg(301, session_id, base_ts + 400, false, "wxid_sister", "老姐", "这周六给咱爸过生日，大家想好订哪家餐厅了吗？"),
            mk_msg(302, session_id, base_ts + 900, false, "wxid_mom", "老妈", "爸对海鲜过敏，千万别点虾蟹，周六聚餐订在南山粤菜馆清淡一点，晚上七点开席。"),
            mk_msg(303, session_id, base_ts + 1200, true, "wxid_me", "我", "收到！我周六下午五点去蛋糕店取低糖核桃生日蛋糕，六点半到包厢，预订号是 VIP-8806。"),
        ],
        _ => Vec::new(),
    }
}

fn mk_msg(
    local_id: i64,
    session_id: &str,
    create_time: i64,
    is_self: bool,
    sender_id: &str,
    sender_name: &str,
    text: &str,
) -> ChatMessage {
    ChatMessage {
        local_id,
        server_id: Some(format!("svr_{session_id}_{local_id}")),
        session_id: session_id.to_string(),
        create_time,
        is_self,
        message_type: 1,
        sender_id: sender_id.to_string(),
        sender_name: sender_name.to_string(),
        raw_content: text.to_string(),
        parsed: ParsedMessageBody::Text {
            text: text.to_string(),
        },
    }
}
