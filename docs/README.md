# Editroom on cpui

Editroom 的 Windows/Rust 复刻。原项目 `../Editroom` 是 macOS 原生 SwiftUI 视频剪辑器（86 个 Swift 文件、41 630 行，AVFoundation + Metal），这里用 [cpui](https://github.com/DEEIX-AI/cpui) 0.1.3（Rust、纯 CPU 渲染的即时模式 UI 框架）把它一比一重建。

目标是**像素级外观一致 + 行为一致**，平台差异处用等价实现替代（AVFoundation → FFmpeg，Apple Speech → whisper.cpp 等）。差异点逐条记录在 `docs/spec-engine.md` §9。

## 现在能跑

```powershell
$env:CARGO_TARGET_DIR='D:\剪辑软件\_build\target'
$env:CARGO_NET_OFFLINE='true'   # 依赖已在本地 registry 缓存里
Set-Location D:\剪辑软件\editroom-cpui
cargo build

.\..\_build\target\debug\editroom.exe                    # 打开窗口（设计稿的示例剪辑）
.\..\_build\target\debug\editroom.exe --open x.room       # 打开真实工程
.\..\_build\target\debug\editroom.exe --open x.room --at 1.5 --shot out.png   # 在 1.5 秒处离屏出图
.\..\_build\target\debug\editroom.exe --probe clip.mp4    # 只看 ffprobe 报什么
.\..\_build\target\debug\editroom.exe --open x.room --export out.mp4   # 用 ffmpeg 把剪辑导成 MP4
.\..\_build\target\debug\editroom.exe --open x.room --export v.mp4 --shape vertical --loudness -14   # 竖版 + −14 LUFS
.\..\_build\target\debug\editroom.exe --mcp x.room        # 在 stdin/stdout 上跑 MCP 服务端
.\..\_build\target\debug\editroom.exe --transcribe clip.mp4             # faster-whisper 转写，缓存写在素材旁边
.\..\_build\target\debug\editroom.exe --open x.room --captions --export out.mp4   # 烧录词级高亮字幕
.\..\_build\target\debug\editroom.exe --open x.room --magic "fade in and slow it down" --export out.mp4
.\..\_build\target\debug\editroom.exe --open x.room --export out.mp4   # 用 ffmpeg 把剪辑导成 MP4
```

`--shot` 把界面直接画进内存再交给 ffmpeg 存 PNG，不需要窗口、不需要桌面会话，是**验收外观的主手段**：每次改动后渲染一张，和 `../Editroom/design/redesign-mock.png` 对照。

`--open` 打开 `.room`（Editroom 的工程文件），`--at` 定播放头位置。预览画面是真帧：ffmpeg 在播放头处取一帧 RGBA，经 `custom_area` + `Frame::pixels_scaled` 直接写进窗口像素。

> 沙箱里 cargo 不能用 schannel 取包（`SEC_E_NO_CREDENTIALS`）。加依赖时用完全权限跑一次 `cargo fetch`，之后离线编译即可。

## 结构

```
src/
  main.rs            入口：窗口，或 --shot 离屏渲染
  app.rs             应用的壳：标题栏 + 三栏 + 时间轴，面板间的尺寸与分隔
  theme.rs           Editroom 的 4 套调色板（38 个颜色键，逐字照抄 Theme.swift）+ 投影到 cpui Theme
  shot.rs            Offscreen 渲染 → raw RGBA → ffmpeg → PNG
  ui/
    title_bar.rs     顶栏：窗口按钮、项目名与状态、导出进度、Export 胶囊
    library.rs       Media 面板：标题、Aa/视图切换/导入、搜索框、媒体列表
    preview.rs       Viewer：画面区 + transport（时间码、播放按钮组、循环、Fit、全屏）
    inspector.rs     Inspector：片段信息、PLAYBACK、TRANSFORM、COLOR 色轮、TRANSITIONS
    timeline.rs      时间轴：工具条、标尺、轨道头、轨道行、播放头、滚动条
    icons.rs         Editroom 自绘线条图标族（从 Theme.swift 的 LineIcon 逐条移植）
    mod.rs           共享字体与绘制小工具
docs/
  spec-ui.md         界面规格（1 984 行：调色板全表、时间轴 69 条常量、每面板逐元素、快捷键、状态机）
  spec-model.md      数据模型规格（1 245 行：类型清单、.room 文件格式、撤销栈、时间基准、serde 映射）
  spec-engine.md     引擎规格（807 行：播放/合成/导出/音频/转录/Magic/MCP 44 个工具 + Windows 映射）
  spec-cpui.md       cpui API 手册（884 个公开函数、212 个类型、297 个图标、限制清单）
```

## 里程碑

| # | 内容 | 状态 |
|---|---|---|
| M0 | 工程骨架、4 套主题 1:1、五区布局、自绘图标族、离屏渲染验收管线 | **完成** |
| M1 | 每个面板按设计稿精修（尺寸/字号/间距/状态）、自绘窗口按钮、分栏拖拽、V2 标题轨 | **完成** |
| M2 | 数据模型：Project/Clip/Track/Marker/Caption/SpeedRamp/ColorGrade，`.room` JSON 读写，快照撤销栈，编辑操作（切割/删除/波纹/闭合/覆盖） | **完成** |
| M3 | FFmpeg 探测与取帧、波形峰值、播放时钟；编辑器改为 Project 驱动，预览显示真帧，`--open` 读 `.room` | **完成** |
| M4 | 编辑交互：选择/拖动/裁剪/播放头/框选（`ui/hit.rs` 命中测试与手势机，已接入） | **完成** |
| M5 | 导出：滤镜图合成、H.264/HEVC 编码、AAC 混音、按设计的码率；响度与 reframe 待补 | 进行中（--export 可用） |
| M6 | 导出层：速度、速度曲线（33 段分段常速）、转场、调色与色阶、效果（色相饱和/矩形遮罩/降噪）、文字/纯色层、字幕（词级高亮）、区间裁切 | **完成**（绿幕与圆角/羽化遮罩需 alpha 通路，见下） |
| M7 | MCP 服务端（**58/58 工具**）+ Magic：本地规则规划器，或 `EDITROOM_LLM_URL` 指向的模型；字幕轨与字幕样式进界面 | **完成** |

## Magic 的两种走法

```powershell
# 本地规则（没有 key，不联网）
editroom.exe --open x.room --magic "fade in, slow it down, add a title 'The Coast'" --export out.mp4

# 模型规划（任何 OpenAI 兼容端点）
$env:EDITROOM_LLM_URL='http://127.0.0.1:8791/v1/chat/completions'
$env:EDITROOM_LLM_MODEL='mock-model'
editroom.exe --open x.room --magic "make it snappy" --print
```

模型那条路失败（连不上、回的不是计划）会自动退回本地规则并说明原因。`scripts/mock-llm.py` 是离线替身，用来在没有 key 的机器上验证这条路。

## 现在的规模

6 793 行 Rust、33 个单元测试全绿：

```
src/model/     id(113) clip(900) project(690) edit(470) file(320) undo(220)
src/engine/    probe(300) frame(310) clock(230)
src/theme.rs   478     Editroom 的 4 套调色板
src/ui/        timeline(1093) library(564) preview(450) inspector(385)
               icons(368) title_bar(100) splitter(115) mod(43)
```

模型的键名与 Swift 的 `Codable` 逐字对齐（`trackID` / `gainDB` / `linkID` / `inFrom` …），有测试盯着；旧工程缺 `solo`/`locked`/`lookIntensity` 也能读，与 Swift 的 `decodeIfPresent ?? 默认` 同义。撤销是整份 `Project` 快照栈（上限 200），拖拽按 0.8 s 合并成一步。

## cpui 上踩到的坑（已核实，写进代码注释）

1. **离屏 `Snapshot.pixels` 是 `b | g<<8 | r<<16 | a<<24`**，直接当 RGBA 输出会红蓝互换（`shot.rs`）。
2. **`Painter::measure` 对短串返回的宽度比实际绘制窄**，胶囊/按钮不要用 `measure + padding` 定宽，按设计稿写死（`title_bar.rs`、`preview.rs`）。
3. **`Options::decorations(false)` 的窗口在 Windows 上窗口标题只剩首字符**，外部按标题找窗口会失败；用 `EnumWindows` 按 pid 定位。
4. 实时预览帧不要走 `ui.image`（每次新 `Bitmap` 都整张重采样），走 `custom_area` + `Frame` 位图 + `.revision()`（`docs/spec-cpui.md` §5.3）。
5. `Style` 没有 `rounded_lg`/`shadow_md`/`bg_muted`，那些在 `Container` 上；`ui.container()` 需要一个 `Style` 参数。

## 验收方式

- 外观：`--shot` 出图，和设计稿逐区对照（像素、间距、字号、颜色）。
- 行为：`cargo build` 无警告 + 真窗口里逐条走完 spec 里的交互状态机。
- 数据：拿真实 `.room` 工程读入、改、写回，字节级比对（待 M2）。
