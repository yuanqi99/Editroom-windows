<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./assets/brand/logo-mark-reverse.svg">
  <source media="(prefers-color-scheme: light)" srcset="./assets/brand/logo-mark.svg">
  <img alt="Editroom for Windows logo" src="./assets/brand/logo-mark.svg" width="96" height="96">
</picture>

# Editroom for Windows

**English** | [中文](README_CN.md)

[![GitHub stars](https://img.shields.io/github/stars/yuanqi99/Editroom-windows)](https://github.com/yuanqi99/Editroom-windows/stargazers)
[![Platform](https://img.shields.io/badge/Windows-x64%20Native-0078D6)](#quick-start)
[![Rust](https://img.shields.io/badge/Rust-Edition%202024%20%7C%200%20unsafe-dea584)](Cargo.toml)
[![Binary](https://img.shields.io/badge/Single%20EXE-~8.8%20MB-10a37f)](#building-from-source)
[![MCP](https://img.shields.io/badge/MCP-58%20Live%20Tools-7c5cff)](#connect-your-ai-agent)
[![Codex](https://img.shields.io/badge/Codex-Streamable%20HTTP-10a37f)](#connect-your-ai-agent)
[![Claude Code](https://img.shields.io/badge/Claude%20Code-MCP%20Bridge-d97757)](#connect-your-ai-agent)
[![License](https://img.shields.io/badge/License-MIT-blue)](LICENSE)

<img src="./assets/readme/workflow.svg" width="100%" alt="Editroom for Windows workflow: Natural language prompt & media → 58 Live MCP tools with multi-color concurrent AI cursors → Native Windows multi-track timeline → Editable .room, MP4 (-14 LUFS), multi-aspect exports and FCPXML 1.10">

[**⚡ Quick Start**](#quick-start) · [**🤖 Connect Codex / Claude / Antigravity**](#connect-your-ai-agent) · [**🎬 Hybrid Remotion / HyperFrames Workflow**](#hybrid-motion-workflow) · [**📦 Build from Source**](#building-from-source)

</div>

> [!NOTE]
> **Unofficial Community Port:** This project is an independent, unofficial Windows port of Robbie Tilton's open-source macOS editor [Editroom](https://github.com/robbietilton/Editroom) (MIT), rebuilt from scratch in pure Rust. It is not affiliated with or endorsed by Wonder Assembly LLC.
>
> **Work in Progress:** This project is still early and definitely has rough edges. If you run into any bugs, crashes, or missing details, please feel free to [open an Issue](https://github.com/yuanqi99/Editroom-windows/issues) — I review them carefully whenever I have time!

## What it does

Tell Codex, Claude Code, or Antigravity *"cut these clips into a 9:16 vertical reel, remove silent pauses, add word-highlighted captions, duck the music, and put a title at 0:02"*. The agent inspects your footage via contact sheets, places clips onto a native Windows multi-track timeline with **live multiplayer-style colored AI cursors**, checks its own composited frames, and hands you a **fully editable timeline**—not a baked MP4 you have to re-render to fix one typo.

**Editroom for Windows** is a native Windows port and evolution of Robbie Tilton's open-source macOS editor [Editroom](https://github.com/robbietilton/Editroom), rebuilt from scratch in **pure Rust** (`unsafe_code = "deny"`) on top of [cpui](https://github.com/DEEIX-AI/cpui). No Electron, no browser runtime—one **~8.8 MB** standalone executable that is `.room`-format compatible with macOS Editroom.

## What's new

> [!IMPORTANT]
> ### ✨ 2026-12 · Full 10-Wave Feature Parity & Multi-Color Concurrent AI Cursors
> Complete desktop editing parity across all 13 subsystems—**58 live MCP tools**, **8-color per-session concurrent AI cursors**, **2-pass linear EBU R128 loudness (`-14 / -16 / -23 LUFS`)**, interactive Viewer Mask & Title handles, live 64-bin Luma Histogram, tiled Contact Sheets (`look_at_media`), and composited `get_frame`.

- **Multi-Session AI Cursors.** Every concurrent MCP client (`Mcp-Session-Id` or `--mcp` bridge process) automatically receives a distinct brand color (`ChatGPT` emerald, `Claude` terracotta, `Gemini` violet, sky blue, amber, rose, cyan, white `Local`) and glides independently across tracks in real time.
- **Live GUI MCP Stability.** Live HTTP MCP tool calls mutate the open GUI timeline in memory without blocking on per-tool disk writes, while Windows `atomic_write` automatically retries transient Defender/Indexer locks.
- **Hybrid Motion Ready.** Drop Remotion or HyperFrames rendered B-roll onto `V2`, keep spoken audio untouched on `A1`, and layer native editable titles and captions on `V3`.

## Quick start

1. Ensure `ffmpeg` and `ffprobe` are available in your Windows `PATH` (optional: `faster-whisper` for local speech-to-captions; NVIDIA GPU for NVENC hardware export).
2. Download or build `Editroom.exe` and double-click to launch.
   - Switch **English / 中文** anytime from the title bar; pick from 5 themes (`Dark / Grey / Amber / Light / Auto`).
   - Verify `Settings -> AI / MCP` shows green `● Running http://127.0.0.1:47920/mcp`.

## Connect your AI agent

Built and tested for **Codex**, **Claude Code**, **Antigravity**, and **Cursor**. Keep `Editroom.exe` open so agents edit your live window directly.

### Codex (`~/.codex/config.toml`)

```toml
[mcp_servers.editroom]
url = "http://127.0.0.1:47920/mcp"
```

### Claude Code / Antigravity / Cursor (Stdio Bridge)

```json
{
  "mcpServers": {
    "editroom": {
      "command": "D:\\path\\to\\Editroom.exe",
      "args": ["--mcp"]
    }
  }
}
```

Or hand your agent this one-line instruction:

```text
Register a local MCP server named "editroom" pointing to http://127.0.0.1:47920/mcp (or stdio command "D:\path\to\Editroom.exe" --mcp), then verify with project_info.
```

> [!TIP]
> **Custom multi-cursor names:** Concurrent HTTP MCP clients can pass header `X-Agent-Name: V2-Broll` or query `?agent=V2-Broll` to display custom cursor badges while editing different tracks in parallel.

## Use

Just describe the edit. Every AI change lands on the live timeline and can be undone with `Ctrl+Z`.

| Say | What happens |
|---|---|
| `Connect to my open Editroom, import D:\clips, look_at_media to pick the sharpest takes, cut a 30s 9:16 reel with 0.3s dissolves.` | Agent inspects tiled contact sheets, switches sequence to `1080×1920`, places selected takes on `V1+A1`, and adds smooth transitions. |
| `Remove silent pauses over 0.35s, enable word-highlighted captions, add BGM on A2 with auto-ducking, and balance audio levels.` | Cuts speech pauses from word timestamps, generates caption track, ducks BGM smoothly (`0.15s / 0.50s`), and balances clip loudness. |
| `Put a dark solid canvas on V1, scale main footage on V2 to 0.92 with a rounded mask and drop shadow, apply Warm film grade, and inspect get_frame.` | Builds framed social layout, applies grading & effects, and self-checks the composited frame before delivery. |
| `Keep V1+A1 untouched, render a 2.5s Remotion/HyperFrames B-roll to MP4, place it on V2 at 1.5s with 0.25s fades, and add an editable title on V3.` | Combines code-generated motion graphics with an editable native timeline and exports at `-14 LUFS`. |

## Feature overview

<table>
<tr>
<td valign="top" width="50%">

### 🎞️ Timeline & Workspace
- Unlimited video (`V1, V2…`) & audio (`A1, A2…`) tracks + dedicated word-level Captions row
- Blade/Cut tool (`C`) with snap line, Ripple Delete, Sticky head/tail trim with binary-search clamp & coral-red blocker highlights
- Symmetric cross-track `V+A` moves, drag-to-new-track zones, sync-preserving Close Gaps, Freeze Frame, Reverse, Detach Audio
- On-clip 4-curve Fade handles, audio gain line (`0 dB` double-click reset), Markers (`M`), draggable In/Out brackets (`I/O`), `Strip` toggle
- Multi-tab workspace with overflow dropdown, tab context menu, smart Open-in-New-Tab, and crash recovery

</td>
<td valign="top" width="50%">

### 🖥️ Viewer, Framing & Source Preview
- Instant aspect-ratio menu (`16:9`, `9:16`, `3:4`, `4:3`, `4:5`, `1:1`, `4K`) + `Fit / Fill / 50% / 100% / 200%` zoom
- Direct on-canvas click & drag for Titles (with 4-corner scale handles & center snap), Video reframing, and Captions
- Interactive on-viewer **Mask overlay** (4 edge handles, center move ring, square-snap feedback)
- Media Library hover-scrub & trim-edge **Source Preview** pill (`In/Out · TC`)
- Click-to-edit Timecode (`HH:MM:SS:FF` / `MM:SS` / seconds), JKL shuttle (`-4x..+4x`), and **80 ms click-free audio scrub bursts**

</td>
</tr>
<tr>
<td valign="top" width="50%">

### 🎨 Color, Scopes & Effects
- 3-way Lift / Gamma / Gain wheels + real `-100..+100` brightness, Exposure, Contrast, Saturation, Temperature, Tint, bypass eye
- 9 built-in Looks + `.cube` 3D LUT import with live preview & HDR-to-SDR tone mapping
- Interactive **64-bin Luma Histogram** (drag Black/Mid/White directly), 7-band **HSL Hue Range**, interactive **Speed Ramp** & **Zoom** curve graphs
- Rounded/feathered/rotated **Masks** (Video/Image/Solid), Green/Blue Chroma Key, **Drop Shadow**, `ZoomMove` & `AxisMove` (Pan/Tilt), multiline Titles with outline & shadow

</td>
<td valign="top" width="50%">

### 🔊 Audio, Captions & Delivery
- Persistent 48 kHz pure-Rust multi-track PCM mixer with tight A/V sync, live `afftdn` Voice Isolation, smooth envelope Auto-Ducking, and **Balance Levels**
- Local Faster-Whisper transcription with inline editing, ASS word-highlighted burn-in, and search by filename, visual scene tags, or `"spoken dialogue"`
- MP4 (`H.264 / HEVC / NVIDIA NVENC`), 48 kHz 24-bit WAV, and **FCPXML 1.10** export
- True **2-pass linear EBU R128 loudness** (`-14 / -16 / -23 LUFS`), transition audio crossfades, live-frame **Reframe crop box**, and multi-aspect batch queue

</td>
</tr>
</table>

## Hybrid motion workflow

Code-rendered video frameworks (**Remotion**, **HyperFrames**) produce deterministic 60 fps motion graphics, charts, and B-roll that traditional NLEs cannot easily animate by hand—while **Editroom** gives you an instant, zero-rerender timeline for talking-head cuts, captions, audio mixing, and last-mile tweaks.

- **Native Editroom layers** (`V1`, `V3`, `A1`, `A2`, `Captions`): anything whose copy, timing, or audio mix you may tweak directly in the UI.
- **Remotion / HyperFrames B-roll parts** (`V2`): complex code-driven animations rendered to MP4 and placed onto `V2` via `editroom` MCP—preserving `A1` dialogue underneath and staying swap-ready with one right-click `Reload`.

## What you get

| Output / Capability | Details |
|---|---|
| `.room` Project | Cross-platform JSON timeline compatible with macOS Editroom, with automatic relative media path resolution |
| Final Video (`MP4`) | `H.264` or `HEVC` (CPU or NVIDIA NVENC), custom aspect & reframe, burned-in captions, 2-pass `-14 / -16 / -23 LUFS` |
| Master Audio (`WAV`) | 48 kHz 24-bit stereo mix including un-detached video audio, ducking, voice isolation, and limiter |
| NLE Interchange (`FCPXML`) | FCPXML 1.10 timeline export for Premiere Pro / DaVinci Resolve / Final Cut Pro |
| AI Vision Tools (MCP) | `look_at_media` tiled timestamped Contact Sheets + `get_frame` graded/composited PNG inspection |
| Built-in Magic AI | `Claude` CLI, `ChatGPT` (Codex CLI), or zero-key `Local` planner (`LocalZoom`, `LocalRamp`, `LocalCaptions`, `LocalSpeech`, Auto Montage) |

## Requirements

| Dependency | Used for |
|---|---|
| Windows 10 / 11 (x64) | Native desktop app (`Editroom.exe`) |
| `ffmpeg` & `ffprobe` in `PATH` | Decoding, waveforms, thumbnails, audio DSP, and export |
| `faster-whisper` *(optional)* | Local speech-to-text captions and dialogue search |
| NVIDIA GPU *(optional)* | Hardware-accelerated NVENC MP4 export |
| Rust `1.89+` *(build only)* | Compiling from source (Edition 2024) |

<details>
<summary><b>CLI automation &amp; headless MCP usage</b></summary>

```powershell
# Launch GUI with an existing project
Editroom.exe --open project.room

# Export horizontal or vertical MP4 with 2-pass -14 LUFS loudness & burned-in captions
Editroom.exe --open project.room --export out.mp4
Editroom.exe --open project.room --export reel.mp4 --shape vertical --loudness -14 --captions

# Export FCPXML 1.10
Editroom.exe --open project.room --fcpxml timeline.fcpxml

# Run local Magic AI prompt and export headlessly
Editroom.exe --open project.room --magic "remove silence, warm look, fade in and fade out" --export out.mp4

# Transcribe speech locally or probe media metadata
Editroom.exe --transcribe interview.mp4
Editroom.exe --probe clip.mp4

# Offscreen UI snapshot at a specific timestamp
Editroom.exe --open project.room --at 2.5 --shot preview.png

# Stdio MCP bridge (connects to running GUI if open, or edits .room headlessly)
Editroom.exe --mcp
Editroom.exe --mcp project.room
```

</details>

<details>
<summary><b>Repository structure &amp; building from source</b></summary>

```text
editroom-cpui/
├── Cargo.toml              # Rust Edition 2024, unsafe_code = "deny", LTO + stripped release
├── assets/
│   ├── brand/              # Adaptive light/dark SVG brand marks
│   ├── luts/               # Bundled .cube 3D LUTs (mono-noir, teal-orange, warm-print)
│   └── readme/             # Workflow architecture graphic
├── docs/                   # Developer specs (spec-ui, spec-model, spec-engine, spec-cpui)
└── src/                    # 54 pure-Rust modules (~45,900 LOC)
    ├── main.rs             # CLI & window bootstrap
    ├── app.rs              # Multi-tab shell, preview compositor, live MCP pump, multi-cursor engine
    ├── settings.rs         # Persistent preferences (%APPDATA%\Editroom\settings.json)
    ├── theme.rs / i18n.rs  # 5 themes + English / 中文 localization
    ├── model/              # .room schema, undo/redo history, edit engine, atomic file I/O & recovery
    ├── engine/             # FFmpeg probe/frame/export, 48 kHz PCM mixer & scrubber, grade, effects,
    │                       # speed ramps, ASS captions, FCPXML 1.10, BPM beats, scene tags, Whisper
    ├── ui/                 # Timeline, hit/gesture engine, Viewer screen, Transport, Inspector,
    │                       # Media Library, Title Bar, Dialogs (Export / Magic / 4-Tab Settings)
    ├── magic/              # Local deterministic planner, Auto Montage, OpenAI-compatible agent
    └── mcp/                # Streamable HTTP server (127.0.0.1:47920), stdio bridge, 58 MCP tools
```

### Build

Requires Rust `1.89+` and a sibling checkout of [`cpui`](https://github.com/DEEIX-AI/cpui) at `../cpui/crates/cpui`:

```powershell
git clone https://github.com/yuanqi99/Editroom-windows.git editroom-cpui
cd editroom-cpui

cargo check --tests
cargo build --release
# Output: target\release\editroom.exe (~8.8 MB)
```

</details>

## License

- Source code & documentation: **[MIT License](LICENSE)** (preserving the original MIT notice of Wonder Assembly LLC).
- Third-party notices (including GPLv3 source links for the optional bundled FFmpeg binaries in `-full.zip`): see **[THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt)**.
- External tools invoked as independent subprocesses ([FFmpeg](https://ffmpeg.org), optional [Faster-Whisper](https://github.com/SYSTRAN/faster-whisper)) retain their respective licenses.

## Acknowledgements

- **[Editroom](https://github.com/robbietilton/Editroom)** by Robbie Tilton — the original macOS SwiftUI video editor whose UX, `.room` format, and AI-cursor MCP architecture inspired this Windows Rust port.
- **[cpui](https://github.com/DEEIX-AI/cpui)** — the lightweight pure-Rust immediate-mode UI framework powering the entire native desktop interface with zero browser overhead.
- **[FFmpeg](https://ffmpeg.org)** and **[Faster-Whisper](https://github.com/SYSTRAN/faster-whisper)** — the media processing and local speech transcription engines underneath.
- The open-source AI video community (**[video-shotcraft](https://github.com/Vincentwei1021/video-shotcraft)**, **[HyperFrames](https://github.com/heygen-com/hyperframes)**, **[Remotion](https://www.remotion.dev/)**) for pioneering hybrid code-motion + timeline editing workflows.

## Star history

<a href="https://www.star-history.com/#yuanqi99/Editroom-windows&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=yuanqi99/Editroom-windows&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=yuanqi99/Editroom-windows&type=Date" />
    <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=yuanqi99/Editroom-windows&type=Date" />
  </picture>
</a>
