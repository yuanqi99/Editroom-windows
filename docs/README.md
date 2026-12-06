# Editroom on cpui — Developer & Spec Index

本目录存放 Editroom Windows/Rust 版本的内部设计与规格文档。完整产品介绍、MCP 接入与使用指南请先阅读仓库根目录的 [README.md](../README.md)。

## 文档索引

| 文件 | 内容 |
|---|---|
| [../README.md](../README.md) | 官方项目介绍、功能清单、MCP 接入（Codex / Claude / Antigravity）、CLI 与构建指南 |
| [spec-ui.md](spec-ui.md) | 界面规格（调色板、时间轴常量、各面板布局、快捷键与状态机） |
| [spec-model.md](spec-model.md) | 数据模型规格（`.room` JSON 映射、撤销栈、时间基准与编辑语义） |
| [spec-engine.md](spec-engine.md) | 引擎规格（音视频解码/混音/导出/转录/Magic AI/58 个 MCP 工具与 Windows 映射） |
| [spec-cpui.md](spec-cpui.md) | `cpui` 框架 API 手册与已知限制清单 |

## 离线构建与开发命令

```powershell
$env:CARGO_TARGET_DIR='D:\剪辑软件\_build\target'
$env:CARGO_NET_OFFLINE='true'
$env:TEMP='D:\剪辑软件\_scratch\tmp'
$env:TMP=$env:TEMP
Set-Location D:\剪辑软件\editroom-cpui

cargo check --tests
cargo build --release
```

## 当前代码规模（已实测）

- **54 个 Rust 源文件**，约 **45,943 行纯 Rust**（`unsafe_code = "deny"`，仅依赖 `cpui`、`serde`、`serde_json`）。
- **Release 单文件体积**：约 **8.8 MB**（`opt-level = 2`, `lto = "fat"`, `strip = true`）。
- **MCP 工具数**：**58 个**（支持 `http://127.0.0.1:47920/mcp` 活体多会话分色多光标 + `--mcp` Stdio 桥接）。

## `cpui` 开发注意事项（已踩坑记录）

1. **离屏 `Snapshot.pixels` 为 `BGRA` 打包**（`b | g<<8 | r<<16 | a<<24`），输出 PNG 前需转换通道顺序（见 `src/shot.rs`）。
2. **`Painter::measure` 对短字符串偏窄**，工具栏/顶栏定宽按钮需预留安全边距。
3. **`Options::decorations(false)` 窗口**在 Windows 下按 PID 枚举句柄比按窗口标题更可靠。
4. **高频实时画面帧**（预览区与时间轴轨道区）应使用 `custom_area` + `Frame::pixels_scaled` + `.revision()`，避免每帧创建临时 `ui.image`。
