<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./assets/brand/logo-mark-reverse.svg">
  <source media="(prefers-color-scheme: light)" srcset="./assets/brand/logo-mark.svg">
  <img alt="Editroom for Windows logo" src="./assets/brand/logo-mark.svg" width="96" height="96">
</picture>

# Editroom for Windows

[English](README.md) | **中文**

[![GitHub stars](https://img.shields.io/github/stars/yuanqi99/Editroom-windows)](https://github.com/yuanqi99/Editroom-windows/stargazers)
[![Platform](https://img.shields.io/badge/Windows-x64%20%E5%8E%9F%E7%94%9F-0078D6)](#快速开始)
[![Rust](https://img.shields.io/badge/Rust-Edition%202024%20%7C%200%20unsafe-dea584)](Cargo.toml)
[![Binary](https://img.shields.io/badge/%E5%8D%95%E6%96%87%E4%BB%B6-~8.8%20MB-10a37f)](#从源码构建)
[![MCP](https://img.shields.io/badge/MCP-58%20%E4%B8%AA%E6%B4%BB%E4%BD%93%E5%B7%A5%E5%85%B7-7c5cff)](#连接你的-ai-agent)
[![Codex](https://img.shields.io/badge/Codex-Streamable%20HTTP-10a37f)](#连接你的-ai-agent)
[![Claude Code](https://img.shields.io/badge/Claude%20Code-MCP%20%E6%A1%A5%E6%8E%A5-d97757)](#连接你的-ai-agent)
[![License](https://img.shields.io/badge/License-MIT-blue)](LICENSE)

<img src="./assets/readme/workflow.svg" width="100%" alt="Editroom for Windows 工作流：自然语言与素材 → 58 个活体 MCP 工具与多并发分色 AI 光标 → 原生 Windows 多轨时间轴 → 可编辑 .room 工程、两遍 -14 LUFS MP4、多画幅批量导出与 FCPXML 1.10">

[**⚡ 快速开始**](#快速开始) · [**🤖 接入 Codex / Claude / Antigravity**](#连接你的-ai-agent) · [**🎬 联动 Remotion / HyperFrames**](#联动-remotion--hyperframes-混合工作流) · [**📦 从源码构建**](#从源码构建)

</div>

> [!NOTE]
> **非官方社区移植声明**：本项目是 Robbie Tilton 开源 macOS 剪辑器 [Editroom](https://github.com/robbietilton/Editroom)（MIT 协议）的**独立非官方 Windows 社区移植版**，采用纯 Rust 从零重写，与原作者及 Wonder Assembly LLC 无隶属或背书关系。
>
> **持续打磨中**：该项目目前还有很多瑕疵，欢迎随时提交 [Issues](https://github.com/yuanqi99/Editroom-windows/issues) 反馈 Bug 或建议，我有空会仔细查看并逐步修复！

## 它是做什么的

直接对 Codex、Claude Code 或 Antigravity 说一句：「把这些素材剪成一条 9:16 竖屏成片，去掉口播停顿，加上逐词高亮字幕，铺入 BGM 自动闪避，并在第 2 秒加上大标题」。Agent 会自动用网格缩略图看素材、带着**彩色多人协作光标**在原生 Windows 多轨时间轴上实时拖轨剪辑、自查带调色与特效的合成帧——最后交给你一条**随时可以手工微调的活时间轴**，而不是改一个字就要重渲几分钟的死 MP4。

**Editroom for Windows** 是 Robbie Tilton 开源 macOS 剪辑软件 [Editroom](https://github.com/robbietilton/Editroom) 的 **Windows 原生纯 Rust 移植与增强版**，基于 [cpui](https://github.com/DEEIX-AI/cpui) 从零重建（`unsafe_code = "deny"`）。无 Electron、无浏览器套壳，仅一个约 **8.8 MB** 的独立可执行文件，完整兼容 macOS 原版 `.room` 工程文件。

## 最新更新

> [!IMPORTANT]
> ### ✨ 2026-12 · 10 波次全功能深度对齐 & 多并发分色 AI 光标
> 全面对齐原版 13 大子系统核心交互：**58 个活体 MCP 工具**、**8 色多会话并发 AI 协作光标**、**两遍线性 EBU R128 响度归一化（`-14 / -16 / -23 LUFS`）**、预览区交互式蒙版/标题缩放控点、64-bin 实时亮度直方图、带时间戳网格 Contact Sheet（`look_at_media`）与多轨合成 `get_frame`。

- **多并发分色多光标**：每个并发 MCP 会话（`Mcp-Session-Id` 或 `--mcp` 桥接子进程）自动分配独立品牌色（翠绿 `ChatGPT`、陶土橙 `Claude`、皇家紫 `Gemini`、天空蓝、琥珀黄、玫粉、青蓝、黑白 `Local`），多 Agent 可同时在不同轨道上并行排轨。
- **活体 GUI MCP 稳定性增强**：活体窗口模式下 MCP 修改直接实时作用于内存时间轴并标脏，不再因单步强刷磁盘或 Windows Defender / 沙箱锁打断工具链；Windows `atomic_write` 内置瞬态锁自动退避重试与原地写入回退。
- **原生适配代码动效组合拳**：把 Remotion / HyperFrames 渲染的动效 B-roll 叠到 `V2`，保留 `A1` 口播原声，把需要随时改字的标题与字幕放在 Editroom 原生 `V3` 与字幕轨。

## 快速开始

1. 确保系统 `PATH` 中已安装 `ffmpeg` 与 `ffprobe`（可选：`faster-whisper` 用于本地离线语音转字幕；NVIDIA 显卡用于 NVENC 硬件导出）。
2. 下载或编译生成 `Editroom.exe`，直接双击启动：
   - 顶栏支持一键切换 **中 / EN** 双语，支持 5 套主题（Dark / Grey / Amber / Light / Auto）。
   - 打开右上角 `⚙ 设置 → AI / MCP`，确认显示绿色 `● 运行中 http://127.0.0.1:47920/mcp`。

## 连接你的 AI Agent

专为 **Codex**、**Claude Code**、**Antigravity** 与 **Cursor** 调优。**先由你自己双击打开 `Editroom.exe`**，再让 Agent 直接连接实时窗口。

### Codex（`~/.codex/config.toml`）

```toml
[mcp_servers.editroom]
url = "http://127.0.0.1:47920/mcp"
```

### Claude Code / Antigravity / Cursor（Stdio 桥接）

```json
{
  "mcpServers": {
    "editroom": {
      "command": "D:\\你的路径\\Editroom.exe",
      "args": ["--mcp"]
    }
  }
}
```

也可以直接把下面这句话丢给你的 Agent 自动配置：

```text
注册本地 MCP 服务器 editroom，地址为 http://127.0.0.1:47920/mcp（或 stdio 命令 "D:\你的路径\Editroom.exe" --mcp），注册后调用 project_info 验证连通性。
```

> [!TIP]
> **自定义并发光标名**：多并发 HTTP MCP 客户端可通过请求头 `X-Agent-Name: V2-动效` 或 URL 参数 `?agent=V2-动效` 指定各自的光标名称，在时间轴上直观看到多个 Agent 分工协作。

## 直接这样用

用大白话描述想要的成片即可，无需记任何命令。AI 的每一步修改都直接落在活时间轴上，随时按 `Ctrl+Z` 撤销。

| 对 AI 说 | 实际会发生什么 |
|---|---|
| `不要启动新窗口，直接连我打开的 Editroom，导入 D:\素材，先用 look_at_media 看网格缩略图挑最清晰的镜头，剪成 30 秒 9:16 竖屏，镜头间加 0.3s 叠化。` | Agent 自动看带时间戳的网格 Contact Sheet 选镜头、切 `1080×1920` 画幅、按序上 `V1+A1` 并加转场。 |
| `剪掉口播里超过 0.35 秒的静音停顿，开启逐词高亮字幕，A2 铺入背景音乐并开自动闪避，再均衡所有音频音量。` | 按词级时间戳自动去气口、生成逐词字幕轨、平滑闪避 BGM（0.15s 起 / 0.50s 释）并一键均衡电瓶。 |
| `V1 铺深色纯色画布，V2 主视频缩放 0.92 加圆角蒙版和立体投影，套 Warm film 暖色胶片调色，最后用 get_frame 自检画面。` | 自动搭建精致画框排版、套用调色与特效，并调用带合成效果的 `get_frame` 自查有无遮挡或黑边。 |
| `保留 V1 主视频和 A1 声音，用 Remotion/HyperFrames 渲染一段 2.5 秒动效放 V2 第 1.5 秒并加 0.25s 淡入淡出，V3 再加一个可编辑原生标题。` | 打通代码动效与原生时间轴混合剪辑，最后按 `-14 LUFS` 响度导出成片。 |

## 核心功能一览

<table>
<tr>
<td valign="top" width="50%">

### 🎞️ 多轨时间轴与工作区
- 无限视频轨（`V1, V2…`）、音频轨（`A1, A2…`）与独立逐词字幕轨
- 切割刀片工具（`C` 悬停吸附线）、波纹删除、Sticky 头尾链式修剪（二分钳制 + 珊瑚红阻挡高亮）
- 关联 `V+A` 对称跨轨移动、拖放到 `+视频/+音频` 自动建轨、保同步闭合空隙、定格帧、倒放、音画分离
- 片段内 4 曲线淡入淡出把手、音频增益线（双击归 `0 dB`）、彩色旗帜标记（`M`）、可拖入出点括号（`I/O`）、`缩略/Strip` 开关
- 多工程标签页（超宽自动折叠 `"+N ▾"` 下拉、右键关闭其他、智能新标签打开）+ 防抖崩溃恢复

</td>
<td valign="top" width="50%">

### 🖥️ 预览器、画幅与源素材刮擦
- 播控条一键切换画幅（`16:9 / 9:16 / 3:4 / 4:3 / 4:5 / 1:1 / 4K`）与缩放倍率（`适应 / 填充 / 50% / 100% / 200%`）
- 预览画面直接点选拖拽标题（含 4 角缩放白点与 5px 居中吸附）、视频构图与字幕
- 画面上直接拖拽交互式 **Mask 蒙版框**（4 边缩放点、中心移动圆环、正方黄框吸附）
- 素材库视频悬停刮擦 + 修剪片段头尾实时 **Source Preview** 药丸（`In/Out · 源时码`）
- 点击时码原地输入跳转、JKL 变速穿梭（`-4×..+4×`）与 **80 ms 无爆音音频刮擦声**

</td>
</tr>
<tr>
<td valign="top" width="50%">

### 🎨 调色、示波器与视觉特效
- 3 路色轮（阴影/中间调/高光）+ 真实 `-100..+100` 亮度、曝光/对比/饱和/色温/色调、调色总开关眼
- 9 套内置电影 Look + `.cube` 3D LUT 导入与实时 HDR→SDR 色调映射
- 实时 **64-bin 亮度直方图**（直接在图上拖黑/灰/白场）、7 色域 **HSL**、可拖拽 **Speed Ramp** 变速曲线与 **Zoom** 曲线图
- 圆角/羽化/旋转 **蒙版**（支持纯色层）、绿/蓝幕抠像、**片段投影（Drop Shadow）**、摇镜缩放动画（`ZoomMove / AxisMove`）、多行标题描边与阴影

</td>
<td valign="top" width="50%">

### 🔊 音频混音、字幕与专业导出
- 常驻 48 kHz 纯 Rust 多轨软件 PCM 混音器、实时 `afftdn` 人声隔离降噪、平滑包络自动闪避、**一键均衡音频音量**
- 本地 Faster-Whisper 逐词转写与校对、ASS 逐词高亮烧录，素材库支持按文件名 / 视觉场景标签 / `"台词内容"` 搜索
- 支持导出 **MP4**（`H.264 / HEVC / NVIDIA NVENC`）、48 kHz 24-bit **WAV** 与 **FCPXML 1.10**
- 真 **两遍线性 EBU R128 响度归一化**（`-14 / -16 / -23 LUFS`）、转场等功率音频交叉淡化、实时预览帧 **Reframe 取景框**与多画幅批量导出队列

</td>
</tr>
</table>

## 联动 Remotion / HyperFrames 混合工作流

代码视频框架（**Remotion**、**HyperFrames**）擅长生成确定性的 60fps 酷炫动效、数据图表与网感 B-roll 零件；而 **Editroom** 擅长把所有素材、口播、字幕、调色和混音组织成一条随时可手改的原生时间轴：

- **交给 Editroom 原生轨道**（`V1` / `V3` / `A1` / `A2` / 字幕轨）：口播主剪、标题文案、逐词字幕、纯色画布、调色与混音——**随时双击改字，0 重渲成本**。
- **交给 Remotion / HyperFrames**（渲染后放 `V2`）：剪辑软件难以手搓的复杂代码动效零件，通过 `editroom` MCP 自动落轨，保留 `A1` 原声不中断；修改代码覆盖渲染后，右键素材点「重新加载」即可无缝替换。

## 你会得到什么

| 输出 / 能力 | 说明 |
|---|---|
| `.room` 工程文件 | 与 macOS Editroom 字节级字段兼容的 JSON 工程，自动维护相对媒体路径 |
| 成片视频（`MP4`） | `H.264` / `HEVC`（CPU 或 NVIDIA NVENC），支持多画幅 Reframe、字幕烧录与两遍 `-14 / -16 / -23 LUFS` |
| 母带音频（`WAV`） | 48 kHz 24-bit 立体声混音（含未分离视频内置音轨、闪避、人声隔离与防削波限幅） |
| 通用剪辑交换（`FCPXML`） | 导出 FCPXML 1.10 时间轴，可继续导入 Premiere Pro / DaVinci Resolve / Final Cut Pro |
| AI 视觉工具（MCP） | `look_at_media` 带时间戳网格 Contact Sheet + `get_frame` 调色/特效多轨合成帧 |
| 内置 Magic AI（`✦ 魔法`） | 支持 `Claude` CLI、`ChatGPT`（Codex CLI）与零 Key `Local` 本地引擎（含自动成片、去气口、缩放、变速曲线与多光标 Swarm） |

## 环境要求

| 依赖 | 用途 |
|---|---|
| Windows 10 / 11 (x64) | 运行原生桌面程序 `Editroom.exe` |
| `ffmpeg` 与 `ffprobe`（位于 `PATH`） | 视频解码、缩略图/波形生成、音频 DSP 与最终导出 |
| `faster-whisper` *（可选）* | 本地离线语音转字幕与台词检索 |
| NVIDIA 显卡 *（可选）* | 启用 NVENC 硬件加速导出 |
| Rust `1.89+` *（仅源码编译需要）* | Edition 2024 编译构建 |

<details>
<summary><b>CLI 命令行自动化与无头 MCP 用法</b></summary>

```powershell
# 打开指定 .room 工程
Editroom.exe --open project.room

# 导出横屏或竖屏 MP4（支持两遍 -14 LUFS 响度与字幕烧录）
Editroom.exe --open project.room --export out.mp4
Editroom.exe --open project.room --export reel.mp4 --shape vertical --loudness -14 --captions

# 导出 FCPXML 1.10 时间轴
Editroom.exe --open project.room --fcpxml timeline.fcpxml

# 本地 Magic 指令无头自动剪辑并导出
Editroom.exe --open project.room --magic "remove silence, warm look, fade in and fade out" --export out.mp4

# 本地语音转写或探测素材信息
Editroom.exe --transcribe interview.mp4
Editroom.exe --probe clip.mp4

# 离屏渲染指定时间点界面快照
Editroom.exe --open project.room --at 2.5 --shot preview.png

# 启动 Stdio MCP 桥接（GUI 开着时自动转发到活体窗口，否则离线直接改 .room 文件）
Editroom.exe --mcp
Editroom.exe --mcp project.room
```

</details>

<details>
<summary><b>仓库结构与从源码构建</b></summary>

```text
editroom-cpui/
├── Cargo.toml              # Rust Edition 2024，unsafe_code = "deny"，LTO + strip 单文件
├── assets/
│   ├── brand/              # 明暗自适应 SVG 品牌图标
│   ├── luts/               # 内置 .cube 3D LUT（黑白、青橙、暖色胶片）
│   └── readme/             # 架构流程图
├── docs/                   # 内部设计规格书（spec-ui / spec-model / spec-engine / spec-cpui）
└── src/                    # 54 个纯 Rust 模块（约 45,900 行）
    ├── main.rs             # CLI 与窗口启动入口
    ├── app.rs              # 多标签外壳、实时合成预览、活体 MCP 调度、多光标引擎
    ├── settings.rs         # 用户偏好持久化（%APPDATA%\Editroom\settings.json）
    ├── theme.rs / i18n.rs  # 5 套主题 + 中英双语
    ├── model/              # .room 模型、撤销栈、剪辑命令、原子写盘与崩溃恢复
    ├── engine/             # FFmpeg 探测/取帧/导出、48kHz 混音与刮擦、调色、特效、变速、字幕、FCPXML、BPM、场景标签
    ├── ui/                 # 时间轴、命中手势、预览画布、播控条、检查器、素材库、标题栏、弹窗
    ├── magic/              # 本地确定性规划器、一键成片、OpenAI 兼容多轮工具 Agent
    └── mcp/                # Streamable HTTP 服务（127.0.0.1:47920）、Stdio 桥接、58 个 MCP 工具
```

### 从源码构建

需要 Rust `1.89+`，并在同级目录放置 [`cpui`](https://github.com/DEEIX-AI/cpui)（`../cpui/crates/cpui`）：

```powershell
git clone https://github.com/yuanqi99/Editroom-windows.git editroom-cpui
cd editroom-cpui

cargo check --tests
cargo build --release
# 产物位置：target\release\editroom.exe（约 8.8 MB）
```

</details>

## 开源协议

- 代码与文档：**[MIT License](LICENSE)**（完整保留原版 Wonder Assembly LLC 的 MIT 版权声明）。
- 第三方组件与许可证声明（含 `-full.zip` 可选随包分发的独立 FFmpeg GPLv3 二进制及源码获取地址）：见 **[THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt)**。
- 运行时作为独立子进程调用的工具（[FFmpeg](https://ffmpeg.org)、可选 [Faster-Whisper](https://github.com/SYSTRAN/faster-whisper)）遵循其各自原有协议。

## 致谢

- **[Editroom](https://github.com/robbietilton/Editroom)**（Robbie Tilton）：原版 macOS SwiftUI 视频剪辑器，本项目的设计哲学、`.room` 格式与 AI 协作光标架构均源自原版。
- **[cpui](https://github.com/DEEIX-AI/cpui)**：轻量级纯 Rust 即时模式 UI 框架，让整个桌面应用零 Electron、单文件不足 9 MB。
- **[FFmpeg](https://ffmpeg.org)** 与 **[Faster-Whisper](https://github.com/SYSTRAN/faster-whisper)**：底层音视频处理与本地语音转写引擎。
- 开源 AI 视频生态（**[video-shotcraft](https://github.com/Vincentwei1021/video-shotcraft)**、**[HyperFrames](https://github.com/heygen-com/hyperframes)**、**[Remotion](https://www.remotion.dev/)**）对「代码动效 + 原生时间轴」混合工作流的启发。

## Star history

<a href="https://www.star-history.com/#yuanqi99/Editroom-windows&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=yuanqi99/Editroom-windows&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=yuanqi99/Editroom-windows&type=Date" />
    <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=yuanqi99/Editroom-windows&type=Date" />
  </picture>
</a>
