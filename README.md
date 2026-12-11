# 会迹 HuiTrail

<img src="assets/huitrail.png" alt="会迹图标" width="88">

会迹是面向 Windows 的本地微信归档工作台。用 Rust 和 egui 实现，支持查看会话、归档历史消息、从群聊提取车源，以及生成海报与竖屏日报。原项目名为 TraceMemo（迹忆）。

[下载 Windows x64 安装包](https://github.com/hanyuana/huitrail/releases/latest) · [MIT 许可证](LICENSE)

## 安装和连接

1. 在 Releases 下载 `HuiTrail-0.1.0-Windows-x64-Setup.exe`，运行安装。支持 64 位 Windows 10/11，可按当前用户安装。首版安装包未做代码签名。
2. 从开始菜单打开 HuiTrail，扫描微信 4.x 数据目录。也可以在高级选项里手动指定本机的 `xwechat_files` 目录。
3. 在高级选项输入你有权使用且已持有的 64 位十六进制数据库密钥，选中账户并连接。会迹用 Windows DPAPI 保存密钥。

程序数据保存在 `%LOCALAPPDATA%\HuiTrail`。卸载保留这个目录中的归档和配置。

## 功能和依赖

| 功能 | 运行条件 |
| --- | --- |
| 微信会话与归档 | 可读的本机微信数据目录及匹配的数据库密钥 |
| AI 问答与分镜 | 可用的 Magpie 本地网关。这些操作会把所选上下文交给你配置的模型 |
| 本地车图核验 | Ollama 和支持图片的 `qwen3.5:4b` |
| 黑板日报 | FFmpeg 在 PATH 中。Python 安装 jieba，可通过 `HUITRAIL_PYTHON` 指定解释器。旁白可使用 Windows 系统语音，建议安装中文语音包。预装 Kokoro 的用户可用 `HUITRAIL_KOKORO_DIR` 指定模型目录 |
| 旧版图生视频模式 | 按界面配置 ComfyUI 及所需模型 |

归档和媒体默认留在本机。使用 AI 功能前请确认模型网关的路由和你有权处理的数据范围。会迹是独立项目，与微信和腾讯无隶属关系。

## 源码构建

在 Windows PowerShell 中运行：

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
cargo +stable-x86_64-pc-windows-gnu check -p tracememo-native --tests
cargo +stable-x86_64-pc-windows-gnu build -p tracememo-native --release
```

可执行文件位于 `target/release/tracememo-native.exe`。打包使用 Inno Setup 6，并把可执行文件路径传给安装脚本：

```powershell
$exe = (Resolve-Path .\target\release\tracememo-native.exe).Path
ISCC.exe "/DHuiTrailExe=$exe" .\packaging\HuiTrail.iss
```

源码按 MIT 发布。FFmpeg、Magpie、Ollama 和各语音、视觉模型均为独立组件，使用时适用它们各自的许可。安装包需按需另行配置上述可选依赖。
