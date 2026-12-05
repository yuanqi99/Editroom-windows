# Editroom 引擎 / 导出 / AI / MCP 规格抽取 + Windows 等价实现方案

> 目标：把 macOS SwiftUI 剪辑器 Editroom 的**媒体引擎、合成、导出、音频、缩略图、转录搜索、Magic（AI）、MCP 协议**读成可复刻的规格，并给出在 **Windows + 本机 ffmpeg 8.1.1-full_build** 上的落地路径。
>
> 证据纪律：所有结论带 `文件名:行号`（行号以 `read` 工具编号为准）。本机实测环境：
> `ffmpeg 8.1.1-full_build-www.gyan.dev`（`C:\Users\Administrator\AppData\Local\Microsoft\WinGet\Packages\Gyan.FFmpeg_...\bin\ffmpeg.exe`），`ffprobe` 同目录。

---

## 0. 范围与代码地图

| 目录 | 文件数 | 行数量级 | 职责 |
|---|---|---|---|
| `Editroom/Engine/` | 22 | ~8.9k | 播放、合成、导出、媒体库、波形、转录、缩略图、限幅/响度、反向、增强、字幕、特效、色彩、FCPXML |
| `Editroom/MCP/` | 6 | ~2.6k | MCP HTTP 服务、44 个工具、stdio 桥、AI 应用连接、联系表、音乐下载 |
| `Editroom/Magic/` | 21 | ~9.1k | 云端 AI（Claude/ChatGPT）编排、本地（Apple Intelligence）配方、规划器、光标动画、草稿 |

产品声明（README）：7.5 MB 应用、**4K 实时无代理无缓冲**、任意格式（含 MXF/MKV/WebM，靠内置 FFmpeg 外部进程）、响度目标导出、任意画幅导出、逐句转录搜索、一句话让 Claude/ChatGPT/本机模型剪片、MCP 直连（`README.md:7`、`README.md:20-21`、`README.md:41-59`）。

---

## 1. 播放引擎（PlaybackEngine）

### 1.1 总体结构

- **画面与声音是两条独立管线**：`AVPlayer` 只出画面且永久 `isMuted = true`；声音由自研 `AudioStream`（`AVSampleBufferRenderSynchronizer` + 每音轨一个 `AVSampleBufferAudioRenderer`）连续播放（`PlaybackEngine.swift:9-12`、`PlaybackEngine.swift:57-62`）。
- **声音是主时钟**：两个 `AVPlayer` 都用 `p.sourceClock = audio.clock` 跟随音频同步器时钟（`PlaybackEngine.swift:61`、`AudioStream.swift:253-254`）。
- 画面取帧靠 **`AVPlayerItemVideoOutput`**（不是截图 API）：建 item 时挂 output，像素格式按工程 HDR 决定 `64RGBAHalf` 或 `32BGRA`，并要求 IOSurface（`PlaybackEngine.swift:23`、`PlaybackEngine.swift:233-237`）。显示层每次刷新调 `pullFrame()` 取最新解码帧（`PlaybackEngine.swift:922-1003`）。
- 取帧时间由 `output.itemTime(forHostTime: CACurrentMediaTime())` 决定，并且**丢弃“位置不对”的帧**：播放中容忍 3 帧，暂停时精确 2.5 帧 / 快速拖动 0.8 s（`PlaybackEngine.swift:1053-1082`）。

### 1.2 时间线 → 画面的取帧逻辑

1. 编辑变更 → `rebuild(project:media:at:)`（`PlaybackEngine.swift:98`）。
2. 先算两个指纹决定要不要重建：
   - 音频指纹：音轨 duck 参数、音频剪辑属性、反向/增强音频就绪状态、波形长度、带转场时视频剪辑的 link/transition（`PlaybackEngine.swift:246-280`）。
   - 视频指纹：预览尺寸、fps、HDR、总时长、隐藏轨、非音频剪辑、字幕配置与逐词转录版本（`PlaybackEngine.swift:315-351`）。
   - 指纹未变则**不重建、不动 `videoComposition`**（避免冲刷合成器），直接返回（`PlaybackEngine.swift:184-187`、`PlaybackEngine.swift:222-229`）。
3. 需要新 item：`CompositionBuilder.build(..., renderSize: previewSize, includeAudio: false, keepAllTracks: true)` → `AVPlayerItem(asset:)` + `videoComposition` + 新 output（`PlaybackEngine.swift:190-241`）。
4. 取帧 →（可选）MetalFX 放大 →（可选）字幕层 → 输出；实际合成在 `TimelineCompositor`（见 §2.4）。

### 1.3 预取策略（四层）

| 层 | 机制 | 证据 |
|---|---|---|
| 1. 音频预解码（prime） | 暂停/seek 后延时 35–50 ms 把开头 PCM 预解码塞进 CoreAudio 队列，按播放键当拍即响；缓存以 (合成对象, 时长, 起点) 校验 | `PlaybackEngine.swift:476-487`、`AudioStream.swift:446-494` |
| 2. 无缝换编辑（hand-off） | 播放中结构性改动不在当前 player 上装，而是**在备用 player 上预备**：等 ready → seek 到“播放头 + 提前量” → `preroll(1)` → 用宿主时钟 `setRate(1,time:atHostTime:)` 精准接棒；提前量用上一轮实测耗时自适应（初值 0.06 s，上限 0.8 s） | `PlaybackEngine.swift:791-846`、`PlaybackEngine.swift:753-755` |
| 3. 循环备用 player | `loopSpan` 激活时备用 player 停在循环起点、解码就绪、`preroll`，在结束前 0.25 s 预约启动，到点直接互换 → 循环无停顿 | `PlaybackEngine.swift:656-668`、`PlaybackEngine.swift:684-704`、`PlaybackEngine.swift:888-919` |
| 4. 拖动预取（scrub cache） | 每个视频后台生成 12 fps、最长边 1920 的帧文件；拖动时直接合成这些帧，不等解码器 | `ScrubCache.swift:16-18`、`PlaybackEngine.swift:1103-1123` |

音频侧的“预取”是持续泵送：队列目标领先 0.2 s（`ahead`），新 reader 至少提前 0.25 s 起读并丢掉前导（`lead`），从暂停冷启动用 0.05 s（`startLead`），10 ms 定时泵（`AudioStream.swift:59-66`、`AudioStream.swift:228-231`）。

### 1.4 音画同步

- 播放统一用**宿主时钟调度**：`host = now + outputLatency + margin`，`margin` 依“是否已 prime / DAC 是否冷”取 0.014–0.045 s；解码器已停在目标位置时传 `.invalid` 省掉内部 re-seek（`PlaybackEngine.swift:409-428`）。
- 冷启动音频时**先起音频**，拿到 `actualHost` 再以同一宿主时钟起画面，二者零漂移；并有 0.3 s 兜底强制起画面（`PlaybackEngine.swift:442-465`）。
- 运行中每 0.5 s 校验一次：若“听到的时间”与“看到的时间”差 > 0.04 s，则以音频为准重设画面（`PlaybackEngine.swift:541-549`、`PlaybackEngine.swift:520-524`）。
- 反向/异常恢复：`AVSampleBufferAudioRendererWasFlushedAutomatically` → 重排已冲洗的音频（`AudioStream.swift:216-226`）。
- 播放头对外读数有“防倒退”逻辑：预定启动时刻未到时锁在起点，落地后才交给 `AVPlayer.currentTime()`（`PlaybackEngine.swift:70-94`）。

### 1.5 变速播放

- 视频变速**在合成层完成**：`insert()` 用 `scaleTimeRange` 把源区间压/拉成目标时长（`CompositionBuilder.swift:532-554`）。
- 变速斜坡（ramp）把片段按切点切成小段，每段各自 `insertTimeRange` + `scaleTimeRange`，切点密度 ≈ 每帧一个（`CompositionBuilder.swift:558-585`）。
- 音频变速：当 `|speed-1|>1e-6` 或 isRamped 时，给 `AVMutableAudioMixInputParameters` 设 `.spectral`（`CompositionBuilder.swift:326`），导出读取时也用 `.spectral`（`Exporter.swift:510`）。
- 冻结帧：取 1/60 s 一帧后 `scaleTimeRange` 拉满整段（`CompositionBuilder.swift:519-530`）。
- 倒放：**不生成反向文件**，而是时间镜像 + 按块反向解码（`CompositionBuilder.swift:156-171`、`Reverser.swift:5-9`、`Reverser.swift:21-90`）。

### 1.6 scrub（拖动定位）

两条通路并存：

1. **`fast` seek**（拖动中）：`fast=true` 时容差给 0.75 s，只落地到最近可立即显示的帧；松手后再发精确 seek（`PlaybackEngine.swift:549-556`、`PlaybackEngine.swift:605-639`）。
2. **预取帧合成**（更主要）：`showScrubFrame(at:cache:)` 遍历 `instruction.layers`，取每个可见层的 `ScrubCache` 帧（`layer.scrub.time(at:)`），丢到 `scrubQueue`（`.userInteractive`）用 `TimelineCompositor.compose` 合成，写进 `CVPixelBufferPool` 后回主线程下一拍显示；`scrubGeneration` 防止过期帧盖住精确帧（`PlaybackEngine.swift:1103-1123`、`PlaybackEngine.swift:1178-1216`）。
3. 松手交接：`settleAfterScrub` 保持 scrub 帧在屏上，直到底层精确 seek 落地**且拿到真实像素**才切回 player（`PlaybackEngine.swift:1156-1159`、`PlaybackEngine.swift:950-959`）。
4. 拖动时**持续排空** player 的 output，保持解码器热、且不让旧帧闪出（`PlaybackEngine.swift:942-968`）。
5. 修剪边缘还用了 `showStill`：单帧按“适配”缩放后直接上屏（`PlaybackEngine.swift:1128-1140`）。

### 1.7 实时预览分辨率与降级策略

- 预览尺寸：`s = min(1, 1920 / max(w,h))`，且**宽高都取偶数**（`CompositionBuilder.swift:72-76`）。即 4K 工程按 1920 长边预览，1080p 工程原尺寸。
- 合成器输入像素格式优先 **YUV 420 8/10bit biplanar**（避免 4K 帧进 RGB 的转换成本），Metal 兼容 + IOSurface（`TimelineCompositor.swift:193-204`）；渲染上下文要求 32BGRA（HDR 工程要求 64RGBAHalf，`TimelineCompositor.swift:206-212`、`TimelineCompositor.swift:432-438`）。
- 降级手段（按“省解码/省 GPU”排序）：
  1. **指令按活跃轨切段**：只在有轨活跃的区间让该轨参与，`requiredSourceTrackIDs` 最小化，其它轨解码器不跑（`CompositionBuilder.swift:420-422`、`CompositionBuilder.swift:437-482`）。
  2. **遮挡剔除**：上层 100% 不透明且铺满画布时跳过下方所有层（`TimelineCompositor.swift:294-307`、`TimelineCompositor.swift:110-120`）。
  3. **后台索引让路**：缩略图/scrub/场景标签/分析/转录都先 `PlaybackGate.waitUntilIdle()`，播放时不吃解码器与磁盘（`ReadGuard.swift:7-45`，调用点如 `ScrubStrips.swift:68`、`ScrubCache.swift:74`、`MediaAnalyzer.swift:451`）。
  4. **卡帧自愈**：播放头动了但 0.25 s 没新帧 → 换一个新 `AVPlayerItemVideoOutput` 并（暂停时）重发 seek，并写系统日志 `Viewer stalled …`（`PlaybackEngine.swift:1018-1050`）。
  5. seek 卡死安全阀：`isSeeking` 超过 1.5 s 强制清除（`PlaybackEngine.swift:1020-1027`）。
  6. 标签页退到后台：`unload()` 释放 player、output、renderer、scrub 池（`PlaybackEngine.swift:1226-1257`）。

### 1.8 4K 实时播放靠什么

结论：**AVPlayer 硬解 + `AVPlayerItemVideoOutput` 直取 IOSurface + 自定义 Metal/CoreImage 合成器 + 上述四层降级**，没有代理、没有预转码。

- 硬解来自 `AVPlayerItem`（VideoToolbox 路径），应用只负责合成与显示。
- 合成器 `TimelineCompositor` 是 `AVVideoCompositing` 自定义实现，CIContext 走 `MTLCreateSystemDefaultDevice()`，且 `cacheIntermediates=false`（`TimelineCompositor.swift:157-185`）。
- 帧在 GPU 上从 YUV 直接合成，避免 CPU 转换（`TimelineCompositor.swift:191-204`）。
- 合成结果**显式打色彩标签**（Rec.709 或 HLG/Rec.2020），避免下游二次转换（`TimelineCompositor.swift:247-267`）。
- 预览渲染尺寸上限 1920 长边（`CompositionBuilder.swift:72-76`）——这是“4K 实时”的真正含金量所在：**解码 4K、显示 1080p 级**。

---

## 2. 合成（CompositionBuilder）

### 2.1 产出物

`build()` 返回 `BuiltTimeline`：`AVComposition` + `AVVideoComposition` + 全时间线 `TimelineInstruction`（供 scrub 复用）+ `AVAudioMix` + 时长 + 指纹 + `hasAudio` + 每音轨的合成轨 id + 增益余量（`CompositionBuilder.swift:5-23`）。时间基 60000（`CompositionBuilder.swift:59`），帧时长对 NTSC 率做 1001 处理（`CompositionBuilder.swift:65-70`）。

### 2.2 轨道与图层顺序

- 先铺一条**黑底视频轨**（`Base.mp4`）并 `scaleTimeRange` 拉到全片长，保证合成永远有视频可驱动（`CompositionBuilder.swift:114-118`、`CompositionBuilder.swift:26-56`）。
- 视频轨**自下而上**遍历（`project.videoTracks` 顺序 = V1 在最底），每轨的剪辑按 `start` 排序（`CompositionBuilder.swift:121-122`、`CompositionBuilder.swift:132`）；图层数组 bottom-first，合成时顺序 `composited(over:)`（`TimelineCompositor.swift:131`、`TimelineCompositor.swift:310-399`）。
- 每条视频轨**交替使用 2 条合成轨**（`lane = index % 2`），使相邻剪辑可在转场处重叠（`CompositionBuilder.swift:143-145`、`CompositionBuilder.swift:189-193`）。
- 隐藏轨：`keepAllTracks=true`（播放）时轨仍在合成里但图层被移除 → 显隐不需换 item（`CompositionBuilder.swift:132-141`）。

### 2.3 工程数据 → 合成指令 映射表

| 工程数据（Project/Clip） | 合成动作 | 代码位置 |
|---|---|---|
| `project.width/height/fps/isHDR` | 预览/渲染尺寸、`vc.frameDuration`、色彩标签、合成器类（`TimelineCompositor` / `HDRTimelineCompositor`） | `CompositionBuilder.swift:72-76`、`CompositionBuilder.swift:392-409` |
| `reframe`（导出换画幅） | 先按工程宽高比算 `canvas`，再用 `offset` 从画布取输出窗口（CoreImage y 向上） | `CompositionBuilder.swift:88-101`、`TimelineCompositor.swift:401-404` |
| `clip.kind == .video`（标准 SDR） | 插入合成视频轨（交替 lane），`sourceStart`/`duration`/speed 折算成 `insertTimeRange` + `scaleTimeRange` | `CompositionBuilder.swift:187-205`、`CompositionBuilder.swift:514-554` |
| `clip.speed != 1` | `scaleTimeRange(toDuration: end-start)` | `CompositionBuilder.swift:532-554` |
| `clip.isRamped` | 切成 ≤90 段（`steps = clamp(4…90, round(timelineSpan*30))`），逐段插入+缩放 | `CompositionBuilder.swift:558-585` |
| `clip.isFreeze` | 取 1/60 s 一帧 → 拉伸整段 | `CompositionBuilder.swift:519-530` |
| `clip.reversed`（视频） | **不建合成轨**，图层源改为 `ReverseFrames`（`.reversed`），时间镜像 `length - source` | `CompositionBuilder.swift:156-171`、`TimelineCompositor.swift:24-26` |
| HDR/Log 源（与工程 SDR/HDR 不匹配） | 也从文件按帧读（`.decoded`），由合成器做色彩转换 | `CompositionBuilder.swift:172-186`、`SourceColor.swift:73-85` |
| `clip.kind == .image` | CoreImage 适配缩放居中；有 alpha 则不参与“铺满”判定 | `CompositionBuilder.swift:206-216` |
| `clip.kind == .solid` | `CIImage(color:)` 裁到画布；不调色 | `CompositionBuilder.swift:217-220` |
| `clip.kind == .text` | `TextRenderer.image` 离屏绘制成位图（尺寸按 1080 高为基准比例），不调色 | `CompositionBuilder.swift:221-224`、`CompositionBuilder.swift:590-671` |
| `clip.transitionIn` + 前一段贴合 | 算 `TransitionPlan`（`leadIn`/`tailOut`/reveal/conceal），把剪辑在时间与源两端各扩出借用的部分 | `CompositionBuilder.swift:146-154`、`CompositionBuilder.swift:194-198` |
| `clip.transform`（scale/x/y/zoom/xMove/yMove） | 合成时以画面中心为基准缩放再位移；动画按 `t - fadeStart` 求值 | `TimelineCompositor.swift:351-358`、`TimelineCompositor.swift:114-118` |
| `clip.fadeIn/fadeOut` + 曲线 | 图层不透明度乘 `FadeCurve` 值 | `TimelineCompositor.swift:90-99` |
| `clip.grade`（look/曝光/对比/饱和/温调/阴影中灰高光） | 预烘 32³ `CIColorCube` 表（`GradeCube.dimension = 32`），合成时 `applyingFilter("CIColorCube")` | `Editroom/Model/ColorGrade.swift:317-324`、`TimelineCompositor.swift:359-375` |
| `clip.hueSaturation` + `clip.levels` | 合成为另一张 32³ cube（`adjustDimension = 32`），步骤在 grade 之后 | `ClipEffects.swift:29-65`、`TimelineCompositor.swift:369-374` |
| `clip.greenScreen` | 48³ cube 做 key + 溢色抑制，alpha 预乘 | `ClipEffects.swift:120-172` |
| `clip.mask`（含 corners/feather/rotation/shadow） | 生成灰度遮罩图（`CIRoundedRectangleGenerator` → 形态学收缩 → 高斯柔化 → 缓存），`CIBlendWithMask` | `ClipEffects.swift:180-240` |
| `clip.dropShadow` | 以图层 alpha 为遮罩生成阴影，大 blur 先降采样再模糊 | `ClipEffects.swift:242-268` |
| `project.captions`（未隐藏） | `CaptionRenderer.layers` 生成逐词/逐句图层，**在输出画幅上**叠加（换画幅后仍居中完整） | `CompositionBuilder.swift:411-415`、`CaptionRenderer.swift:20-38`、`TimelineCompositor.swift:405-408` |
| 音轨 `audible`（mute/solo） | 播放：不进 `audioMix`，由 `AudioStream` 动态静音；导出：gain=0 | `CompositionBuilder.swift:251-259`、`Exporter.swift` |
| `track.gainDB` / `clip.gainDB` | 线性增益；>0 dB 时先算总余量 `audioBoost`，把音量归一化进 [0,1] 再在 PCM 上乘回 | `CompositionBuilder.swift:238-267`、`CompositionBuilder.swift:311` |
| `track.duckUnder` / `duckDB` | 用对方轨波形算 activity 区间，按 attack 0.15 s / release 0.5 s 生成衰减曲线 | `CompositionBuilder.swift:269-272`、`Loudness.swift:32-77` |
| 相邻剪辑在转场下声音重叠 | 同一条音轨用“多条合成音轨轮流”，并保证 ramp 不重叠 | `CompositionBuilder.swift:255-256`、`CompositionBuilder.swift:316-330` |
| `clip.fadeIn/Out` + 交叉淡化 + duck | 生成**分段线性音量 ramp**：淡入淡出/交叉段按 1/60 s 或 0.05 s 步进，平稳段一条平 ramp；点距 <1e-4 s 去重 | `CompositionBuilder.swift:332-386`、`CompositionBuilder.swift:485-498` |
| `clip.voiceIsolation` | 用预生成的两条 stem（voice / rest）按 `mix.voice`、`mix.rest` 份额分别插入 | `CompositionBuilder.swift:299-308`、`AudioEnhancer.swift:8-15` |
| 变速音频 | `audioTimePitchAlgorithm = .spectral` | `CompositionBuilder.swift:326` |
| 响度目标 | **不在合成层**：导出前测 LUFS → 算增益 → 写 PCM 时乘增益 + 真峰限幅 | `Exporter.swift:145-183`、`Exporter.swift:371-407` |

### 2.4 合成器行为细节

- `TimelineInstruction` 一铺到底，`AVFoundation` 只在“活跃轨集合变化”处切段（`CompositionBuilder.swift:437-482`）。
- 合成一帧：收集活跃层 → 从最上层往下找第一个“铺满且不透明”的层作为起点（省掉下方层的解码/缩放/调色） → 逐层：适配缩放（导出可走 MetalFX 放大）→ 色彩转换 → key/mask/wipe → transform → grade+adjust cube → shadow → 不透明度 → `composited(over:)`（`TimelineCompositor.swift:287-409`）。
- 一个已知坑被显式修掉：YUV 快路径下 `CIColorCube` 在图层外会留下非零 RGB+alpha=0，`cropped(to:)` 会被优化掉，所以改用 `CISourceInCompositing` 强制清零（`TimelineCompositor.swift:376-384`）。
- 合成器带 generation 计数，取消时让在飞的请求 `finishCancelledRequest()`（`TimelineCompositor.swift:216-245`）。

---

## 3. 导出（Exporter / ExportJob）

### 3.1 可配置项与默认值（全部）

| 项 | 类型 | 默认 | 说明 | 位置 |
|---|---|---|---|---|
| `format` | `mp4` / `wav` / `fcpxml` | `mp4` | FCPXML 需 Settings 开关 | `Exporter.swift:7`、`FCPXMLExporter.swift:6-7` |
| `height` | Int? | `nil`（= 序列高） | 输出高；换画幅时表示**短边** | `Exporter.swift:13`、`Exporter.swift:55-65` |
| `codec` | `h264` / `hevc` | `h264` | HDR 工程强制 HEVC（H.264 载不了 HDR） | `Exporter.swift:9`、`Exporter.swift:441` |
| `quality` | `high` / `web` | `high` | 影响 bpp 与 AAC 码率 | `Exporter.swift:8`、`Exporter.swift:73-77` |
| `includeAudio` | Bool | `true` | wav 时忽略（必带） | `Exporter.swift:16` |
| `loudness` | Double? (LUFS) | `nil`（保持原电平） | MCP 限制 −40…−5 | `Exporter.swift:18`、`MCPTools.swift:1034-1037` |
| `shape` | `original` / `vertical`(9:16) / `square`(1:1) / `portrait`(4:5) | `original` | 非原画幅即裁切 | `Exporter.swift:32-53` |
| `reframe` | CGPoint(0…1, 0…1) | `(0.5, 0.5)` | 裁切中心（横向/纵向） | `Exporter.swift:22` |
| `rangeOnly` | Bool | `false` | 只导 in/out 区间并归零 | `Exporter.swift:24-30` |

派生值：
- 输出尺寸：换画幅时 `short = height ?? min(w,h)`，另一边 `short * tallness`，全部偶数化（`Exporter.swift:55-65`）。
- 是否裁切：`|output_ar - project_ar| > 0.01`（`Exporter.swift:68-71`）。
- 视频码率：`w*h*min(fps,60)*bpp`，`bpp = 0.2`（high）/`0.085`（web），HEVC `×0.62`（`Exporter.swift:73-77`）。
- 音频码率：AAC `256 kbps`（high）/`160 kbps`（web），48 kHz 立体声（`Exporter.swift:520-526`）。
- 关键帧间隔：`round(fps*2)`；`ExpectedSourceFrameRate = round(fps)`（`Exporter.swift:452-456`）。

### 3.2 编码器与色彩

- 视频经 `AVAssetReaderVideoCompositionOutput`（自定义合成器）读，输出像素格式：HDR `420YpCbCr10BiPlanarVideoRange`，否则 `32BGRA`（`Exporter.swift:443-449`）。
- Profile：HDR → `HEVC_Main10_AutoLevel`；SDR H.264 → `H264_High_AutoLevel`（`Exporter.swift:457-461`）。
- 色彩三件套：SDR = Rec.709 primaries/transfer/matrix；HDR = Rec.2020 + HLG（`Exporter.swift:467-475`）；写文件前对每帧 `TimelineCompositor.tag` 重新打标签，避免编码器按源标签二次转换（`Exporter.swift:648-652`、`TimelineCompositor.swift:259-267`）。
- 文件级：`writer.shouldOptimizeForNetworkUse = true`（faststart 等价）（`Exporter.swift:438`）。

### 3.3 LUT / 调色

- 调色以 **32³ 3D LUT** 形式进合成器（`CIColorCube`），与 ffmpeg `lut3d` 一一对应（`Model/ColorGrade.swift:317-324`、`TimelineCompositor.swift:363-368`）。
- 外部 `.cube` 解析要求：必须有 `LUT_3D_SIZE` 且行数 = n³；容忍 tab 分隔、注释、空行、Latin-1（`Model/ColorGrade.swift:279`、`SelfTest.swift:600-613`）。
- HDR 工程里 cube 只做一次 HLG 往返（进出各一次），不是两次（`TimelineCompositor.swift:359-375`）。

### 3.4 宽高比裁切与 reframe 逻辑

1. `settings.crops(project)` 为真才把 `reframe` 传给 builder（`Exporter.swift:195-199`）。
2. builder 以工程宽高比算出 **canvas**（比输出更宽或更高），把 `reframe` 中心换算成 `offset`；输出 = canvas 上的一个窗口（`CompositionBuilder.swift:88-101`）。
3. 合成末尾按 `offset` 平移并裁到输出尺寸（`TimelineCompositor.swift:401-404`）。
4. 字幕**在裁切之后**画，所以竖版导出里字幕依然完整居中（`TimelineCompositor.swift:405-408`、`CaptionRenderer.swift:69-73`）。
5. 首层低于输出分辨率时走 MetalFX 空间放大（`upscale: true` 仅导出开启）：`scale > 1.01` 且可用时，用 `MTLFXSpatialScaler`（`rgba16Float`、`.perceptual`）重建细节，否则退化为普通缩放（`TimelineCompositor.swift:322-333`、`Upscaler.swift:9-75`）。

### 3.5 响度目标（LUFS）与测量方式

流程（`Exporter.swift:145-183`）：

1. 只取音频构建合成（`includeVideo:false`，16×16 renderSize）→ `hasAudio` 才继续。
2. `LoudnessMeter.measure(mix)` 得 `lufs` / `truePeakDB`。
3. `gain = min(target - lufs, +40 dB)`。
4. 若 `truePeak + gain > ceiling`，进入限幅迭代 **最多 4 轮**：每轮用 `measure(gainDB:limitDB:)`（内含同一限幅器）“试听”，把差值补进 gain，收敛阈值 `|short| < 0.1 LU`。
5. 天花板：`wav → −1.1 dBTP`，`mp4 → −1.5 dBTP`（为编码器过冲留余量，`Exporter.swift:187-189`）。
6. 增益**写在样本上**而不是轨道音量（`AVAudioMix` 会在 1.0 处夹死），见 `Exporter.swift:371-397`、`Exporter.swift:483-498`。
7. 导出后用 `LoudnessMeter.measure(file:)` 复测文件，回报实际 LUFS/真峰，偏差 >1 LU 时给 note（`Exporter.swift:224-229`、`MCPTools.swift:43-50`）。

测量算法（`Loudness.swift:111-189`）：BS.1770 —— 48 kHz 双二阶 K 加权（高架 + 高通，系数硬编码在 `Loudness.swift:131-132`），100 ms 步长、400 ms 块、75% 重叠，绝对门限 −70 LUFS，相对门限 = 均值 −10 LU，最终 `−0.691 + 10log10(mean square)`（`Loudness.swift:180`）。真峰用 8 tap 半窗 sinc 在采样间 1/4、1/2、3/4 处插值（`Limiter.swift:6-20`）。

### 3.6 进度回调与取消

- 进度：以**第 0 条输出流**的 PTS / 总时长估算，变化 ≥0.5% 才回调，且只增不减（`Exporter.swift:641-647`、`Exporter.swift:211-215`）。
- 队列剩余时间：`elapsed/progress*(1-progress)`，progress > 0.03 才算（`Exporter.swift:286-291`）。
- 取消：置 `job.cancelled`；写循环里检查后 `cancelReading/cancelWriting` 并删半成品文件（`Exporter.swift:107-110`、`Exporter.swift:666-670`）。
- 看门狗：每 5 s 检查 reader/writer 失败或**90 s 无进展** → 判“编码器停止响应”并清理（`Exporter.swift:567-595`）。`CANCELLED` 会被上层映射为 `.idle` 而非失败（`Exporter.swift:222-223`）。
- 串行队列：一次只跑一个导出，完成后 12 s（全取消 4 s）自动从工具栏清掉（`Exporter.swift:313-350`）。

### 3.7 FCPXML 与 WAV

- FCPXML 1.10（FCP / Resolve 可读），纯 Swift 生成：V1 作 primary storyline（`<spine>`），V2+ 作正 lane，独立 A 轨作负 lane；同时刻的链接视频+音频合并为一个 `<asset-clip>` 避免双声（`FCPXMLExporter.swift:3-5`、`FCPXMLExporter.swift:23-41`、`FCPXMLExporter.swift:79-100`）。
- WAV：24-bit PCM，48 kHz 立体声，`AVChannelLayoutKey = Stereo`（`Exporter.swift:517-525`）。

---

## 4. 音频

### 4.1 波形数据如何生成

- **解码**：`AVAssetReader` 32-bit float interleaved PCM（`MediaStore.swift:716-728`）。
- **采样率/每像素样本**：不按像素，按**固定时间桶** `peaksPerSecond = 200`（即每 5 ms 一个桶），桶内样本数 = `sampleRate / 200`，跨 buffer 累积（`MediaStore.swift:715`、`MediaStore.swift:744`、`MediaStore.swift:764-782`）。
- **每桶三/四个量**：全通道最大绝对值（各帧先取通道最大，再取桶内最大）、左右声道各自最大、均方根（`vDSP_svesq` → `sqrt`）→ `peaks / left / right / rms`（`MediaStore.swift:753-784`）。
- 用 Accelerate（`vDSP_vabs`、`vDSP_vmaxmg`、`vDSP_maxv`、`vDSP_svesq`）保证满速（`MediaStore.swift:711-714`）。
- **缓存格式**：`ERWF` magic + version 1 + `peaksPerSecond(Double)` + `count(UInt32)` + 4 段 Float32（peaks/left/right/rms），落在 `AppSupport/Editroom/Waveforms/<hash>.wave`（`MediaStore.swift:673-709`）。
- 倒放剪辑的波形直接**数组反转**复用（`MediaStore.swift:631-638`）。
- 读被中断（文件被移动）则丢弃不缓存（`MediaStore.swift:786-788`）。

### 4.2 Scrub 音频（`AudioScrubber`）

- 把整条时间线的**混音**（同一 `AVComposition` + `AVAudioMix`，含增益/淡入淡出/mute/solo/ducking）预渲染进内存，32 kHz、16-bit 立体声交织（`AudioScrubber.swift:9-14`、`AudioScrubber.swift:120-157`）。
- 超过 45 分钟不驻留内存（`AudioScrubber.swift:14`）。
- 播放用低延迟 `AVAudioEngine` + `AVAudioSourceNode` 回调，`play(at:)` 把读指针跳到目标位置并只播 **80 ms** 片段（`AudioScrubber.swift:111-118`）。
- 防爆音：起始 96 样本渐入、结束 160 样本渐出（`AudioScrubber.swift:42-49`）。
- 混音指纹（音轨 + 音频剪辑 + 素材运行时/反向状态）变了才重渲染（`AudioScrubber.swift:80-95`）。

### 4.3 限幅器（真峰，`PeakLimiter`）

参数与公式（`Limiter.swift:52-129`）：

- 天花板 `ceiling = 10^(dBTP/20)`。
- 前瞻 `ahead = 240` 帧（5 ms @48 kHz），真峰检测半窗 `half = 8` 帧 → **总延迟 = 8 + 240 = 248 帧**（`Limiter.swift:73`）。
- 每个输出帧：`allowed = peak > ceiling ? ceiling/peak : 1`；维护“最近 `ahead+1` 帧的**单调上升** (frame, gain) 队列”，取队头作为窗口内最小允许增益。
- 再对该最小值做长度 240 的**滑动平均**得到 `target`；`gain = target < gain ? target : gain + (target-gain)*(1-release)`，其中 `release = exp(-1/(0.08*48000))`（≈80 ms 时间常数）→ **瞬时下压、平滑回升**。
- 输出前再做一次硬夹取 `clamp(-ceiling, ceiling)` 兜底。
- 收尾 `flush()` 把延迟里的 248 帧吐出来（`Limiter.swift:96-101`）。

### 4.4 响度归一化算法

即 §3.5：**测量 → 统一加增益 → 必要时真峰限幅 → 复测并在 4 轮内收敛**，语义与 Premiere 的“统一增益 + 真峰上限”一致（`Exporter.swift:148-150` 注释即此意）。

### 4.5 电平表（`MeterState`）

- 数据源**不是音频引擎**，而是**播放头处的波形峰值**：取 `[src - 0.03*speed, src]` 区间（30 ms 窗）里的 peaks/left/right 最大值，乘 `10^(clipGain/20) * fadeGain`（`Meters.swift:58-87`）。
- 每轨电平 = 该轨所有在播剪辑的最大值 × 轨增益；主输出 = 各轨平方和 → `10log10`（`Meters.swift:91-109`）。
- 平滑/衰减：`level = max(reading, max(floor, old - release))`；播放时 `release = 4 dB/帧`、`peakFall = 2 dB/帧`（默认 0.9 / 0.45 只在未播放的空转路径用），峰值保持 `peakHold = 0.5 s`，地板 −60 dBFS（`Meters.swift:20-35`、`Meters.swift:52-56`、`Meters.swift:122-135`）。
- 削波灯：`reading >= -0.1 dBFS` 才亮（`Meters.swift:133`）。
- 停止播放：全部归零并跳过重绘（`Meters.swift:41-50`、`Meters.swift:120`）。
- 只有变化 >0.2 dB 才发布，避免空闲每帧重绘（`Meters.swift:11-14`、`Meters.swift:110-116`）。

### 4.6 播放音频流（`AudioStream`）要点

- 每音轨一条 lane，各一个 `AVSampleBufferAudioRenderer`，全部挂同一个 `AVSampleBufferRenderSynchronizer`（`AudioStream.swift:8-18`、`AudioStream.swift:69-103`）。
- 采样率取该轨**按剪辑时长加权的众数**（8000…192000 合法，否则 48000），避免 reader 重采样导致的样本级抖动（`AudioStream.swift:136-139`）。
- 前后 6 个空闲 renderer 预热，播放中新建音轨不调 `addRenderer`（会打断全部轨）（`AudioStream.swift:176-177`、`AudioStream.swift:328-336`）。
- 增益：≤0 dB 直接写 `renderer.volume`（零延迟）；>0 dB 在 float PCM 上乘（`AudioStream.swift:384-391`）。
- 输出延迟从 CoreAudio 读（device latency + safety offset + buffer frame size + 各 stream latency，上限 1 s），设备切换时重测（`AudioStream.swift:114-153`、`AudioStream.swift:206-213`）。
- 音轨从一条轨**垂直搬到另一条**时在精确的 `queuedEnd` 交接，做到零静音断层、零重复播放（`AudioStream.swift:260-366`）。

---

## 5. 缩略图与 scrub strips

| 用途 | 生成方式 | 频率/尺寸 | 缓存键 | 并发 | 证据 |
|---|---|---|---|---|---|
| 媒体库瓦片悬停胶片条（`ScrubStrips`） | `AVAssetImageGenerator`（HDR/Log 走 `ColorFrameGrabber`）逐帧抓 | 帧数 `min(120, max(24, duration*4))`（即 4 fps，24–120 帧）；最大 480 px；时间容差 1/15 s；JPEG q=0.78 | 磁盘 `AppSupport/Editroom/Scrub/<name>.strip`（PropertyListEncoder 编码 `[Data]`）；内存 `[UUID: Strip]`；解码后 `[Int: CGImage]` 按当前 id 清空 | 单 worker 队列 + `soon` 插队；每次抓帧前若在播放则让路 | `ScrubStrips.swift:28`、`ScrubStrips.swift:45-79`、`ScrubStrips.swift:90-114`、`ScrubStrips.swift:116-122` |
| 拖动播放头/预取帧（`ScrubCache`） | **顺序读一遍文件**（比 seek 快），按 12 fps 抽帧 | `rate = 12`，最长边 ≤1920（与预览同锐度），HEIC q=0.86 | 磁盘单文件 `<name>.scrub709`（8 字节数量 + 8 字节/帧偏移 + 帧数据，mmap 读取）；内存 `[UUID: Store]`；LRU 式目录裁剪到 6 GB | 单 worker 队列 + 播放时让路 | `ScrubCache.swift:16-18`、`ScrubCache.swift:55-60`、`ScrubCache.swift:103-170`、`ScrubCache.swift:172-205` |
| 时间线胶片（缩略图） | `AVAssetImageGenerator`，`maximumSize 320×120`，时间容差 1/4 s（避免长 GOP 里每格同一帧） | 按需（按时间 ms 取整） | `ThumbKey(asset, ms)`；内存字典，>1500 条清空 | 每次 request 一个异步回调，同 key 去重 | `MediaStore.swift:314`、`MediaStore.swift:448-470` |
| 媒体库海报 | 首帧，`t = min(1, duration*0.1)` | 最大 480 px；失败指数退避重试 5 次 | `[UUID: NSImage]` | 单次异步 | `MediaStore.swift:393-408` |
| 悬停快速预览 | `scrubGenerator` 400×240 容差 1/10；`viewerGenerator` 1920 容差 1/30 | 每次请求**取消前一个**（跟鼠标） | `scrubFrames[ThumbKey]`，>600 清空 | 取消式单飞 | `MediaStore.swift:38-43`、`MediaStore.swift:484-513` |
| 静帧（图片素材） | `CGImageSourceCreateThumbnailAtIndex` | 最大 3840 px，应用 EXIF 方向 | `[UUID: CGImage]` | detached 任务 | `MediaStore.swift:410-436` |
| 联系表（给 AI 看） | 采样帧拼 4 列网格，每格带时间码 | 单帧 360 px，最多 12 帧 | 不缓存 | 顺序 | `ContactSheet.swift:8-64` |
| AI 分析取帧 | `VideoFrameSampler`（读 3 s 内相邻时间戳合并为一次顺序读，宽间隔用短读） | 320 px（分析）/640 px（场景标签） | `MediaAnalyzer` 自己写 JSON 缓存 | `BlockingWork` 最多 3 并发 | `ReadGuard.swift:113-223`、`MediaAnalyzer.swift:105-107`、`SceneTags.swift:293-297` |

---

## 6. 转录与搜索

### 6.1 API 与流程

- 使用 **Speech 框架的 `SpeechTranscriber` + `SpeechAnalyzer`**（需要 macOS 26），`attributeOptions: [.audioTimeRange]` 拿到每个 run 的时间范围；模型按语言一次性安装（`Transcripts.swift:317-330`、`Transcripts.swift:351-376`）。
- 音频解码成识别器要求的格式（`SpeechAnalyzer.bestAvailableAudioFormat`），通过 `AsyncStream<AnalyzerInput>` 喂入，转写完 `finalizeAndFinishThroughEndOfInput()`（`Transcripts.swift:331-373`）。
- 语言来自 Settings（空 = 系统语言），不支持的语言返回 `.unsupported` 并给出名字（`Transcripts.swift:115-146`、`Transcripts.swift:244-254`）。
- 后台队列：一次一个文件，`soon: true` 插队；`ready(limit:)` 最多等 90 s（`Transcripts.swift:194-228`）。
- 落盘：`AppSupport/Editroom/Transcripts/<name-hash>.json`，语言变更后旧结果作废重做（`Transcripts.swift:279-298`）。
- `StallGuard` 防止 reader 卡死（15 s 无样本 → cancel）（`ReadGuard.swift:68-107`）。

### 6.2 分段结构

```swift
struct Transcript { struct Word { var start, end: Double; var text: String }; var words: [Word]; var language: String }
```
（`Transcripts.swift:10-19`）

派生视图：
- `speech(gap: 0.45)`：词间隔 <0.45 s 合并成“说话段”（`Transcripts.swift:23-34`）。
- `sentences(gap: 0.8)`：遇句末标点或间隔 ≥0.8 s 断句（`Transcripts.swift:36-49`）。
- `text`：词以空格连接（`Transcripts.swift:21`）。

### 6.3 搜索实现（时间轴定位）

- 全部基于**词序列线性匹配**，词表 = 小写、按“非字母数字且非 `'`”切分（`Transcripts.swift:100-102`）。
- `says(phrase, typing:)`：子序列全等；`typing=true` 时最后一个词允许前缀匹配（边打边搜）（`Transcripts.swift:53-65`）。
- `occurrences(phrase)`：返回每处的 `(start, end, 上下文 4 前 5 后)`，即**文件内秒数**，可直接映射到时间轴 `sourceStart + Δ`（`Transcripts.swift:88-98`）。
- `snippet(phrase)`：返回 before/match/after 三段用于展示“为什么命中”（`Transcripts.swift:69-85`）。
- MCP 的 `search_media` 把“看到什么”（场景标签）与“说了什么”（occurrences）合并返回，时间单位为**文件内秒**，并提示 `times: "Seconds in each file, like source_start"`（`MCPTools.swift:1101-1133`）。
- `get_transcript` 额外返回 `pauses`：≥0.5 s 的静默区间，正是剪辑“去停顿/去口误”的抓手（`MCPTools.swift:736-746`）。

### 6.4 场景标签（“看到什么”）

- Vision 分类：每秒 8–20 帧采样（`min(20, max(8, round(duration)))`），`VNClassifyImageRequest` 结果按置信度聚合，保留 ≥0.35（`SceneTags.swift:290-298`）。
- Apple Intelligence 图像理解（macOS 27，`SystemLanguageModel.capabilities.contains(.vision)`）：抽取 2–6 帧让模型给 ≤12 个短关键词（`SceneTags.swift:300-312`、`SceneTags.swift:316-335`）。
- 结果 JSON 落盘，文件后缀带**规则版本号**（`-3.json`），规则变了自动重算（`SceneTags.swift:274-276`）。

---

## 7. Magic（AI）

### 7.1 三条路线

| Tab | 执行者 | 机制 | 证据 |
|---|---|---|---|
| Claude | `claude` CLI（Claude Code） | `-p` + `stream-json`，MCP 指向本机 MCP 的**草稿地址** | `MagicAgent.swift:534-550` |
| ChatGPT | `codex` CLI（ChatGPT 应用自带） | `codex --search exec --json --ephemeral …`，`mcp_servers.editroom.url` 指向草稿 | `MagicAgent.swift:551-564` |
| Local | 本机 Apple Foundation Models + 确定性规划器 | 小而全的配方 + `Choreographer` 光标动画 | `LocalBrain.swift:380-417`、`MagicPlan.swift:268-413` |

三者都**不改真实时间线**：AI 在 `MCPDraft`（隐藏副本）上用同一套 MCP 工具编辑，结束后由一个 `MagicPlan` 在真实工程上“演”一遍，**算作一步 undo**（`MCPDraft.swift:1-7`、`MagicAgent.swift:748-777`）。

### 7.2 请求如何组装（云端 AI）

1. **锁定指针**：按下“Make it”时先抓 `MagicPointers`（播放头、选中剪辑、in/out 区间），因为随后窗口会锁、选区会清空（`MagicMentions.swift:6-18`、`MagicAgent.swift:407-409`）。
2. **拼 brief**（纯文本，单条 prompt，`MagicAgent.brief`）：
   - 角色与硬约束：“你是这台 Mac 上 Editroom 的剪辑师，只用 editroom 工具，不要停下来提问；与视频无关的话就一两句回答”（`MagicAgent.swift:197-201`）。
   - 用户原话 `What they asked for: "<request>"`；空请求走“把现有剪辑改得更好 / 从素材库剪一条”（`MagicAgent.swift:202-208`）。
   - **指向上下文注入**：播放头位置与其上叠加的剪辑、选中剪辑（含 id/轨/时间）、in/out 区间、每个 `@` 的含义、用户输入的时间码（含 span）（`MagicMentions.swift:283-388`、`MagicAgent.swift:209`）。
   - 时间线现状：“已有 N 个剪辑、约 T 秒，在现有剪辑上改，别推翻重来”或“时间线为空，从素材库搭”（`MagicAgent.swift:210-217`）。
   - 能力边界：只用库内素材 + Editroom 自带标题/转场/调色/电平；唯一可外取的是音乐（`download_media`，须免版税、须记录来源与许可）（`MagicAgent.swift:218-230`）。
   - **工作流剧本（8 步）**：`get_project`+`list_media` → 看素材（`look_at_media`+`note_media`）与听人声（`get_transcript`）→ 选（剔除糊/暗/抖/重复/截图）→ 剪（V1 无缝；跟音乐按小节/拍；无音乐按动作断）→ 收紧（ripple/close gaps）→ 变速与 ramp、`set_transform` 推拉 → 调色（仅必要时，统一一个 look）→ `get_frame` 抽查（`MagicAgent.swift:235-273`）。
   - 收尾要求：一两句人话总结，不要列表不要 id（`MagicAgent.swift:275-276`）。
3. **启动 CLI**（细节见 7.5），brief 从 **stdin** 写入（`MagicAgent.swift:600-601`）。

### 7.3 @提及解析（`MagicMention`）

支持形态（`MagicMentions.swift:20-33`）：

| 写法 | 含义 |
|---|---|
| `@playhead` / `@selected` / `@in-out` | 三个固定词（`MagicMentions.swift:34`） |
| `@<素材名>`、`@<素材名去扩展名>` | 库内文件（`MagicMentions.swift:169-173`） |
| `@media:<名>` | 明确走素材池 |
| `@clip:<名>` | **时间线上某一个剪辑**（含标题/纯色），重名自动加 `·2`/`·3`（`MagicMentions.swift:140-160`） |
| `@marker:<名>` 或 `@<标记名>` | 标记（`MagicMentions.swift:106-115`） |
| `@folder:<名>` / `@folder:<名>:only` | 素材文件夹（含/不含子文件夹） |

解析要点：只认词首（`me@example.com` 不触发）、最长名优先、必须整名匹配（`@intro` 不匹配 `@introduction`）、大小写不敏感、范围用 UTF-16 NSRange 以便富文本高亮（`MagicMentions.swift:164-225`）。
时间码解析：`hh:mm:ss:ff`（按工程 fps）、`h:mm:ss`、`m:ss`、`5s/5 sec/5 seconds`（后者仅在 span 中才算地点）（`MagicMentions.swift:272-298`）；span 识别 `between A and B` / `from A to B` / `A to B`（`MagicMentions.swift:320-338`）。

给不支持 @ 的读者（Apple 小模型）有 `plain()` 把提及改写成自然语言（`MagicMentions.swift:227-249`）。

### 7.4 回复如何变成编辑操作

**关键结论：不是让模型吐 JSON 补丁，而是让模型直接调 MCP 工具；解析发生在工具层。**

- 每个工具调用 → 转成 `MagicEdit`（`place/trimHead/trimTail/move/blade/remove/change/type/gain/fadeIn/fadeOut/look/grade/transition`，`MagicPlan.swift:42-63`）→ 应用到 `MCPDraft.project`，并按“一次工具调用一步”入栈（`MCPDraft.swift:57-62`、`MCPTools.swift:627-639`）。
- `MagicEdit.apply(_:p:)` 带进度参数，可把一次拖拽/点击**动画化**（缓动 `MagicEase.inOut`），并区分“立即生效”（place/blade/remove/change）与“参数插值”（trim/move/type/gain/fade/grade）（`MagicPlan.swift:133-200`、`MagicPlan.swift:202-205`）。
- 结束后不按原顺序回放（AI 的步骤是串行搭积木），而是**差分重排**成“人剪的样子”：`resultPlan(base:edits:)` 对比前后工程，先移除、再序列/轨/标记变更、再“移动/修剪 + 设置项”、最后新剪辑直飞目的地；若重排后落点与 AI 结果不完全一致，**回退成原步骤**（`MCPDraft.swift:131-256`）。
- 再转成带依赖的 `MagicPlan`：每个编辑算“足迹”（涉及的 clip id、时间片、是否是屏障），重叠则串行，删除/纯设置可并行，转场需要前一段就位 → 生成 `MagicTask(edit:after:)`（`MCPDraft.swift:261-333`）；播放时再把跨多剪辑的 trim/remove 拆成“每剪辑一个光标”并错开 0.07 s（`MagicPlan.swift:224-261`）。
- 播放失败（无画布/窗口）时退化为直接 `mutate` 应用（`MagicAgent.swift:765-768`）。
- 唯一的“JSON schema”出现在 **Local**：`@Generable` 结构体 `RecipeOut`（字段与取值范围用 `@Guide` 约束）（`LocalBrain.swift:420-441`），比云端路线窄得多。

### 7.5 CLI 调用与环境隔离

Claude（`MagicAgent.swift:534-550`）：

```
claude -p --output-format stream-json --verbose --no-session-persistence \
  --mcp-config '{"mcpServers":{"editroom":{"type":"http","url":"http://127.0.0.1:<port>/mcp?draft=<token>"}}}' \
  --strict-mcp-config --permission-mode dontAsk \
  --tools WebSearch,WebFetch \
  --allowedTools mcp__editroom WebSearch WebFetch \
  --disallowedTools mcp__editroom__auto_edit mcp__editroom__import_media mcp__editroom__save_project mcp__editroom__export \
  [--model <id>] [--effort <low|medium|high|xhigh|max>]
```

Codex（`MagicAgent.swift:551-564`）：

```
codex --search exec --json --ephemeral --skip-git-repo-check --ignore-user-config \
  -s read-only -C <空目录> \
  -c mcp_servers.editroom.url="http://127.0.0.1:<port>/mcp?draft=<token>" \
  -c mcp_servers.editroom.tool_timeout_sec=300 -c mcp_servers.editroom.startup_timeout_sec=30 \
  -c approval_policy="never" [-m <model>] [-c model_reasoning_effort="<effort>"] -
```

- 工作目录是一个**空文件夹**（`AppSupport/Editroom/Magic`），确保模型读不到工程配置/笔记（`MagicAgent.swift:526-532`）。
- `PATH` 补齐 `/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin`（`MagicAgent.swift:518-522`）。
- 输出按行解析 JSON：Claude 取 `result` / `assistant.content[tool_use|text]`；Codex 取 `item.started(mcp_tool_call)` / `item.completed(agent_message)` / `turn.failed`（`MagicAgent.swift:606-652`）。
- 登录：Claude `auth status --json` + `auth login --claudeai`；Codex `login status` + `login`；过期识别靠字符串匹配（401/oauth/authenticat//login/not logged in/unauthorized/token has expired/refresh token），然后重登并**自动重试原请求**（`MagicAgent.swift:468-496`、`MagicAgent.swift:709-745`）。

### 7.6 本地模型（Local）

- **Apple Foundation Models**：`SystemLanguageModel.default.availability` 判可用性（未开 Apple Intelligence / 未就绪 / 机型不支持分别给文案）（`LocalBrain.swift:103-115`）；`LanguageModelSession(instructions:)` + `session.respond(to:generating: RecipeOut.self)`（`LocalBrain.swift:382-394`）。
- 小模型容易“脑补参数”，因此有**词面校验** `checked(_:against:)`：设置项必须被用户话里对应词类支持，否则清回 `unchanged`（`LocalBrain.swift:274-312`）；`cannotDo` 只保留与请求共享实词的片段（`LocalBrain.swift:298-310`）。
- 词面规则（先于模型）：`isGeneral`（改进类）、`asksJudgement`（问句）、`shotCount`（几个镜头）、`wantsEvery`、`wantsLibrary`、`titleAsked`、`quotedWords`、`wantsSoundEffects`、`wantsLevels`、`speed`（`LocalBrain.swift:125-233`）。
- Local 的规划器全部确定性：`AutoPlanner.decide`（打分选段 + 跟拍/小节对齐 + 标题）（`AutoPlanner.swift:43-326`），`Choreographer.plan`（先铺长镜头到 V2 → 刀切/修剪 → 拖到 V1 → 标题/溶解/电平/调色）（`MagicPlan.swift:264-413`），`LocalSpeech`（去停顿：join 0.45 / keepBefore 0.12 / keepAfter 0.2 / shortest 0.3）（`LocalSpeech.swift:16-78`），`LocalCaptions`、`LocalPointed`、`LocalAdd/Ramp/Zoom/Title` 各司其职。
- 打分公式（可移植，见 §9）：`q = 0.36*sharp + 0.2*exposure + 0.14*color + (faces?0.16:0) + aesthetic项 − 截图惩罚 − 抖动惩罚`（`AutoPlanner.swift:335-352`）；窗口分 = `mean*0.75 + min*0.25`（`AutoPlanner.swift:142`、`AutoPlanner.swift:366`）。

### 7.7 Windows 替代方案（建议落地）

| 原能力 | Windows 方案 | 具体做法 |
|---|---|---|
| Claude/ChatGPT CLI 当 agent | 直连 **OpenAI 兼容 HTTP**（OpenAI / DeepSeek / Kimi / 自建 vLLM） | 自己实现 agent loop：`tools = MCP 工具 schema`，`tool_choice=auto`，循环直到无 tool_call；等价于“让模型打 MCP 工具”的语义 |
| 本地模型 | **llama.cpp `llama-server --jinja`** 或 **Ollama**（`/v1/chat/completions` + tools） | 前者支持 tool-calling 模板；也可用 grammar/JSON-Schema 约束输出（等价 Apple `@Generable`） |
| Local 配方（Foundation Models） | 小模型 + 词面校验 | 保留 `checked()` 那套词面兜底（这层比模型更可靠）；模型只补 `seconds/pace/look/music/frame` 五个字段 |
| 场景理解（Vision + Apple 智能） | ONNX Runtime + CLIP/ImageNet 分类；或调用视觉 LLM | 建议：本地 `open_clip` ONNX 出标签（对齐 `sure=0.35` 阈值），关键帧再送一次 VLM 拿自然语言关键词 |
| 语音识别 | **本机 ffmpeg `whisper` 滤镜（whisper.cpp）** | 已实测存在，见 §9.6 |

---

## 8. MCP

### 8.1 传输方式

- **Streamable HTTP，纯 JSON 回复**（不是 SSE 流）。监听 `127.0.0.1:47920`，路径 `/mcp`；`NWParameters.tcp` + `requiredInterfaceType = .loopback`（`MCPServer.swift:4-13`、`MCPServer.swift:46-56`）。
- 端口被占用时（另一个 Editroom 实例）退到任意端口，并在 UI 说明“只在跑自己的 Magic”（`MCPServer.swift:60-76`、`MCPServer.swift:32-37`）。
- 方法：`POST`（JSON-RPC）、`DELETE`（结束 session，清 `clients`）；其它 → `405`（`MCPServer.swift:141-148`）。
- 通知（无 `id`）→ `202 Accepted` 无 body（`MCPServer.swift:172-173`）。
- Session：`initialize` 时生成 UUID，回 `Mcp-Session-Id` 头；后续请求靠该头（`MCPServer.swift:159-178`）。
- 协议版本协商：`["2025-06-18","2025-03-26","2024-11-05"]`，回落到第一个（`MCPServer.swift:228`、`MCPServer.swift:237-244`）。
- 握手能力：`capabilities.tools.listChanged = false`，`serverInfo = {name:"editroom", title:"Editroom", version:"1.0"}`，附 `instructions`（`MCPServer.swift:239-244`）。
- 另外实现：`ping` → `{}`；`tools/list` → 44 项；`resources/list`、`resources/templates/list`、`prompts/list` → 空数组（明确不支持，且**不因此唤醒 App**，`MCPServer.swift:245-258`、`MCPServer.swift:264`）。
- **stdio 桥**：`Editroom --mcp` 逐行读 stdin 的 JSON，转发到上面的 HTTP（超时 600 s），回写 stdout；除 `tools/call` 外的请求在 App 未开时由桥自己答（不让 AI 应用“打个招呼”就把 Editroom 拉起来），第一个工具调用才拉起 App（`MCPBridge.swift:9-124`、`MCPServer.swift:261-264`）。

### 8.2 访问控制 / 权限

| 关卡 | 规则 | 位置 |
|---|---|---|
| 网络 | 只 loopback | `MCPServer.swift:49-51` |
| Host 头 | 必须是 `127.0.0.1` / `localhost` / `[::1]` | `MCPServer.swift:127-130` |
| Origin | 有 Origin 时必须是本地主机（挡浏览器页面） | `MCPServer.swift:131-133` |
| 路径 | 必须 `/mcp` 前缀 | `MCPServer.swift:134` |
| 总开关 | `enabled`（Settings，默认 true）；关闭时**只**允许带合法 `?draft=` 的 Magic 连接 | `MCPServer.swift:24-29`、`MCPServer.swift:137-140` |
| 草稿隔离 | `?draft=<token>` 让工具作用在隐藏副本；token 失效回 “This Magic edit was stopped or has finished.” | `MCPServer.swift:135-140`、`MCPServer.swift:278-282` |
| 客户端身份 | `X-Editroom-From: claude-app` 且已在 Settings 断开 → `-32001` 明确报错 | `MCPServer.swift:154-158` |
| 工具级 | 每个工具带 `annotations.readOnlyHint`；Magic 场景额外禁用 `auto_edit`/`import_media`/`save_project`/`export` | `MCPTools.swift:32-41`、`MagicAgent.swift:546-547` |
| 工程级 | 锁定轨不可编辑（`clipArg` 检查、`unlocked()` 过滤） | `MCPTools.swift:692-697`、`MCPTools.swift:325` |

### 8.3 连接方式（`AgentConnect`）

| 应用 | 连接方式 | 断开方式 | 证据 |
|---|---|---|---|
| Claude 桌面版 | 生成 `.mcpb` 扩展（zip：`manifest.json` + `icon.png` + `server/editroom-mcp`），`manifest_version 0.3`、`server.type=binary`、`mcp_config.command=/bin/sh`，用 `open -a Claude` 让对方弹安装框 | 只置 `claudeAppDisconnected`（不删扩展），MCP 直接拒绝该来源 | `AgentConnect.swift:268-319`、`AgentConnect.swift:133-149` |
| ChatGPT（Codex） | 写 `~/.codex/config.toml` 的 `[mcp_servers.editroom]`：`command="/bin/sh"`、`args=[launcher]`、`startup_timeout_sec=30`、`tool_timeout_sec=300`；先备份 `config.toml.before-editroom`；写入前先剥掉旧段 | 剥掉同名段（含 `[mcp_servers.editroom.*]`） | `AgentConnect.swift:378-404`、`AgentConnect.swift:352-376` |
| Claude Code | `claude mcp add --scope user --transport http editroom http://127.0.0.1:47920/mcp` | `claude mcp remove --scope user editroom` | `AgentConnect.swift:119`、`AgentConnect.swift:142` |

启动器脚本（`editroom-mcp`）用 `mdfind` 兜底定位 App 真实路径，`exec "$app" --mcp [--from <app>]`；Editroom 移动位置后会重写这些启动器（`AgentConnect.swift:192-245`）。

### 8.4 工具清单（完整，44 个）

> 返回约定：一律 `content: [{type:"text", text:<JSON 字符串或人话>}]`，出错时 `isError:true`（`MCPTools.swift:26-28`、`MCPTools.swift:139-143`）。没有声明 `outputSchema`——**输出 schema 是“文本里的 JSON”约定**，下表“返回键”即该 JSON 的键。

#### A. 读（`readOnlyHint: true`，9 个）

| # | 工具 | 入参 | 返回键 |
|---|---|---|---|
| 1 | `get_project` | 无 | `name`、`sequence{width,height,fps,hdr,duration}`、`playhead`、`tracks[]`、`clips[]`、`markers[]`、`in_out`、`captions`（`MCPTools.swift:57`、`867-889`） |
| 2 | `list_media` | 无 | 每项 `id/name/kind/path/duration/width/height/fps/has_audio/folder/shows[]/notes/speech/says`（`MCPTools.swift:58`、`150-162`、`750-771`） |
| 3 | `analyze_media` | `asset_id`(必), `moment_length`(默认 2) | 视频：`duration/best_moments[{start,end,score,faces}]/average_brightness/has_faces/filmed/looks_like_a_screenshot_or_document`；音频：`bpm/beat_length/beat_count/first_beat/bar_starts[]`（`MCPTools.swift:64-65`、`199-220`） |
| 4 | `get_transcript` | `asset_id`(必), `words`(默认 false) | `status`(ready/no_speech/no_sound/unavailable/unsupported_language/failed)、`language`、`sentences[]`、`pauses[]`、`words[]`（`MCPTools.swift:66-67`、`724-748`） |
| 5 | `look_at_media` | `asset_id`(必), `frames`(默认 6，≤12), `times[]`(≤12) | image content(jpeg base64) + 文本说明（含已存 notes 提示）（`MCPTools.swift:68-71`、`239-249`） |
| 6 | `get_frame` | `time`(默认播放头) | image content(png base64) + `Frame at Xs.`（`MCPTools.swift:75`、`259-267`） |
| 7 | `list_looks` | 无 | 内置 look 名数组（`MCPTools.swift:115`、`164-165`） |
| 8 | `export_status` | 无 | `exports[]{file,status,progress?,loudness_lufs?,true_peak_dbtp?,note?}`（`MCPTools.swift:919`、`1084-1099`） |
| 9 | `search_media` | `shows`, `said`（至少一个） | `found[]{asset_id,name,shows[{tag,times[]}],said[{start,end,words}]}`、`times`、`note`（`MCPTools.swift:920-921`、`1101-1133`） |

#### B. 媒体 / 素材（2 个）

| # | 工具 | 入参 | 返回键 |
|---|---|---|---|
| 10 | `import_media` | `paths[]`(必，文件或文件夹) | `imported[]`、`failed`（`MCPTools.swift:59`、`167-176`） |
| 11 | `download_media` | `url`(必,https 音频直链)、`source_page`(必)、`licence`(必)、`name` | `added{…}`、`saved_to`、`note`（`MCPTools.swift:60-63`、`178-197`） |

#### C. 笔记 / 反馈（1 个）

| # | 工具 | 入参 | 返回键 |
|---|---|---|---|
| 12 | `note_media` | `asset_id`(必)、`notes`(必) | 文本确认；`list_media` 以后以 `notes` 返回（`MCPTools.swift:72-74`、`251-257`） |

#### D. 剪辑（写，13 个）

| # | 工具 | 入参 | 返回 |
|---|---|---|---|
| 13 | `add_clip` | `asset_id`(必)、`start`、`track`(V1/V2/A1…)、`source_start`、`duration` | `added[]{id,track,start,end}` |
| 14 | `add_title` | `text`(必)、`start`(默认 0)、`duration`(默认 3)、`track` | `added{id,track,start,end}` |
| 15 | `move_clip` | `clip_id`(必)、`start`(必)、`track` | 剪辑数组 |
| 16 | `trim_clip` | `clip_id`(必)、`start`、`end` | 剪辑数组 |
| 17 | `set_speed` | `clip_id`(必)、`speed`(必,0.05…100) | 剪辑数组 |
| 18 | `set_speed_ramp` | `clip_id`(必)、`speed`(0.05…100)、`from`、`to`、`ease`(默认 0.4)、`around`(默认 1)、`remove` | 剪辑数组 |
| 19 | `split_clip` | `clip_id`(必)、`at`(必) | `left[]`、`right[]` |
| 20 | `delete_clips` | `clip_ids[]`(必)、`ripple`(默认 false) | 文本 “Deleted N clips.” |
| 21 | `duplicate_clip` | `clip_id`(必)、`start` | 新剪辑数组 |
| 22 | `freeze_frame` | `clip_id`(必)、`at`(默认中点)、`seconds`(默认 2) | 新剪辑数组 |
| 23 | `reverse_clip` | `clip_id`(必) | 剪辑数组 |
| 24 | `detach_audio` | `clip_id`(必) | 剪辑数组 |
| 25 | `set_captions` | `clip_ids[]`、`remove`、`size`(28…140，默认 64)、`position`(0.1…0.95，默认 0.78)、`highlight`(默认 true)、`hidden`、`edit[{at,text}]` | `captions{hidden,size,position,highlight,clip_ids,count,captions[]}`（`MCPTools.swift:94-104`、`360-407`、`892-899`） |

#### E. 外观 / 效果（8 个）

| # | 工具 | 入参 | 返回 |
|---|---|---|---|
| 26 | `set_grade` | `clip_ids[]`(必)、`look`("none" 或 look 名或 `.cube` 路径)、`look_intensity`(0…1)、`exposure`(−2…2)、`contrast`(−50…50)、`saturation`(−100…100)、`temperature`(−50…50)、`tint`(−50…50)、`shadows_level`/`midtones_level`/`highlights_level`(−100…100)、`enabled` | 剪辑数组（含 `grade{}`） |
| 27 | `set_audio` | `clip_id`(必)、`gain_db`(−60…12)、`fade_in`、`fade_out` | 剪辑数组 |
| 28 | `set_transition` | `clip_id`(必)、`kind`(必: dissolve/dipToBlack/wipe/none)、`duration`(默认 0.5) | 剪辑数组 |
| 29 | `set_effects` | `clip_id`(必)、`hue_saturation{remove,on,range,hue,saturation,lightness}`、`levels{remove,on,black,white,midtones}`、`mask{remove,on,x,y,width,height,corners,feather,shadow}`、`green_screen{remove,on,screen,threshold,feather}`、`voice_isolation{remove,on,amount}` | 剪辑数组 |
| 30 | `set_transform` | `clip_id`(必) + `scale`(0.05…10)、`x`、`y`、`focus_x`、`focus_y`、`zoom`(in/in_out/out/off)、`zoom_from`、`zoom_seconds`、`zoom_start`、`zoom_smooth`、`x_move`/`x_from`/`from_focus_x`/`x_seconds`/`x_start`/`x_smooth`、`y_move`/`y_from`/`from_focus_y`/`y_seconds`/`y_start`/`y_smooth`、`reset` | 剪辑数组（含 `transform{scale,x,y,zoom,x_move,y_move}`） |
| 31 | `set_title_style` | `clip_id`(必)、`text`、`font`、`size`(12…600，默认 110)、`bold`、`color`(#hex)、`x`、`y`、`outline`、`outline_color`、`outline_width`(1…40，默认 6)、`shadow`、`shadow_color`、`shadow_opacity`(默认 0.6)、`shadow_blur`(默认 14)、`shadow_distance`(默认 5) | 剪辑数组 |
| 32 | `add_solid` | `color`(#hex)、`start`、`duration`(默认 3)、`track` | 剪辑数组 |
| 33 | `set_solid_color` | `clip_id`(必)、`color`(必) | 剪辑数组 |

#### F. 轨 / 序列 / 时间线元数据（5 个）

| # | 工具 | 入参 | 返回 |
|---|---|---|---|
| 34 | `add_track` | `kind`(必: video/audio) | 文本 “Added V3.” |
| 35 | `set_track` | `track`(必，V1/A1…)、`hidden`、`muted`、`solo`、`locked`、`gain_db`(−60…12) | `{track,hidden,muted,solo,locked,gain_db}` |
| 36 | `set_sequence` | `width`(16…8192)、`height`(16…8192)、`fps`(23.976/24/25/29.97/30/50/59.94/60/100/119.88/120)、`hdr` | `{width,height,fps,hdr}` |
| 37 | `set_marker` | `marker_id`、`time`、`name`、`color`(Marker.Tint 枚举) | `{id,time,name,color}` |
| 38 | `delete_markers` | `marker_ids[]`、`all` | 文本 “N markers left.” |
| 39 | `set_in_out` | `in`、`out`、`clear` | `{in,out}` |

#### G. 播放 / 历史 / 自动 / 导出 / 保存（5 个）

| # | 工具 | 入参 | 返回 |
|---|---|---|---|
| 40 | `playback` | `action`(必: play/pause/seek)、`time` | 文本（播放头/状态；Magic 草稿下只改 playhead） |
| 41 | `history` | `action`(必: undo/redo) | 文本 “Done. N clips on the timeline.” |
| 42 | `auto_edit` | 无 | 完整 project JSON（Magic 场景禁用） |
| 43 | `export` | `name`、`format`(video/audio)、`shape`(original/vertical/square/portrait)、`height`(144…4320)、`codec`(h264/hevc)、`quality`(high/web)、`include_audio`、`loudness`(−40…−5)、`range_only`、`reframe_x`、`reframe_y`、`wait`(≤240 s 轮询) | `{file,size,status}` + 若 wait 完成则 `loudness_lufs/true_peak_dbtp/note` |
| 44 | `save_project` | 无 | 文本 “Saved.”（未存过盘则报错要求人工保存） |

> 定义分两处：`definitions`（28 个，`MCPTools.swift:55-126`）+ `moreDefinitions`（16 个，`MCPTools.swift:905-990`）。`tools/list` 直接拼这两段（`MCPTools.swift:125`、`MCPServer.swift:247-248`）。Claude 扩展 manifest 里只嵌入 name + 首句描述（`AgentConnect.swift:282-286`）。

### 8.5 工具 → 光标动画的映射

- 编辑类工具名集合被显式列举，用于“计划刷新”（`MCPServer.swift:300-303`）。
- 每个工具名有对应的人类动作短语（“placing X”、“trimming Y”、“grading”…），驱动 Magic 按钮文案与思考层（`MCPServer.swift:319-376`、`MagicAgent.swift:660-677`）。
- Agent 光标颜色：Claude 橙、OpenAI 绿、其它按名字哈希取色（`MCPTools.swift:664-674`）。

---

## 9. Windows 映射方案（macOS 能力 → Windows/Rust 替代）

> 本机 ffmpeg 过滤链已实测存在：`loudnorm`、`ebur128`、`alimiter`、`lut3d`、`colorspace`、`zscale`、`xfade`、`amix`、`atempo`、`rubberband`、`silencedetect`、`showwavespic`、`subtitles`、`ass`、`drawtext`、`tonemap`、`libplacebo`、`arnndn`、`whisper`；编码器含 `libx264`、`libx265`、`aac`、`prores_ks`、`pcm_s24le`、`pcm_f32le`、`libopus`。

### 9.1 总对照表

| macOS 能力 | Windows/Rust 替代 | 具体命令 / crate |
|---|---|---|
| AVFoundation 解码（`AVAssetReader`） | **ffmpeg 子进程**（主）/ `ffmpeg-next`（libav 绑定，进程内） | `ffmpeg -nostdin -hide_banner -loglevel error -i in.mp4 -map 0:v:0 -f rawvideo -pix_fmt rgba -`；crate：`ffmpeg-next = "7"`、`ffmpeg-sys-next` |
| AVFoundation 探测（track/时长/方向/色彩） | `ffprobe -print_format json` | `ffprobe -v error -show_streams -show_format -select_streams v:0 -print_format json in.mp4`；crate `serde_json` |
| 4K 实时预览（AVPlayer + VideoOutput） | **libmpv**（D3D11/DXVA 硬解 + 内嵌窗口）或 mpv 的 `--wid` | `libmpv2` / `mpv-client` crate；`mpv --wid=<hwnd> --hwdec=d3d11va --video-sync=audio --no-config` |
| 自研 Metal 合成器（多轨/画中画/转场） | 预览期：**少轨直通**（mpv `--lavfi-complex` 或分段切源）+ 需要精确时走 ffmpeg 预渲一小段 | `mpv --lavfi-complex="[vid1][vid2]overlay=..."`；或预渲 1 s 缓存 |
| AVAssetExportSession / ExportJob | **ffmpeg filter_complex 一条命令**（见 §9.2） | — |
| `AVMutableComposition` 轨道/变速 | `trim/setpts/concat/xfade` | 见 §9.2 |
| `CIColorCube` 32³ 调色 / `.cube` LUT | **`lut3d`**（同格式，32³ 或任意 n） | `-vf "lut3d=file=look.cube:interp=tetrahedral"`；无 LUT 的曝光/对比/饱和 → `eq`/`colorlevels`/`curves` |
| HDR/Log → Rec.709（`SourceColor`） | `zscale`+`tonemap` 或 `libplacebo`；Log 曲线用 `lut3d` 或 `curves` | `-vf "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p"` |
| AVAudioEngine（`AudioStream`/`AudioScrubber`） | **cpal**（WASAPI 低延迟）/ **rodio**（易用）；或 ffmpeg 解码管道喂 cpal | `cpal = "0.15"`（`StreamConfig{ buffer_size: BufferSize::Fixed(480) }`）；`rodio = "0.19"` |
| 播放期音频混音（fade/duck/增益） | ffmpeg 预先渲成一条 PCM 流（等价 `AudioScrubber.renderAll`）或实时 `amix`+`volume` | `-filter_complex "[0:a]volume=0.5,afade=t=in:d=0.2[a0];[1:a]volume=-3dB[a1];[a0][a1]amix=inputs=2:normalize=0"` |
| `AVMutableAudioMixInputParameters` 音量 ramp | ffmpeg `volume=...:eval=frame` + `sendcmd`/`azmq`，或直接自定义重采样（推荐：自己算包络乘样本） | 建议 Rust 侧算增益包络（§2.3 的分段线性 ramp 逻辑可 1:1 移植） |
| 反向播放（ReverseFrames/ReverseAudio） | `reverse` / `areverse`（整段）；长片段分块 | `-vf reverse -af areverse`；长片：`-ss`/`-t` 切块各自 reverse 后倒序 concat |
| 真峰限幅（`PeakLimiter`） | **`alimiter`** | `-af "alimiter=limit=0.891:attack=5:release=80:level=disabled:latency=1"`（limit=10^(−1/1000/20)≈0.891 对应 −1 dBTP 近似） |
| 响度目标（BS.1770 测量 + 增益） | **`loudnorm` 两遍**（最接近）/ `ebur128` 只测 | 见 §9.3 |
| `LoudnessMeter`（自研 1770） | `ebur128=peak=true` 输出 JSON 片段，或 Rust crate `ebur128` | `-af "ebur128=peak=true:framelog=verbose" -f null -` |
| 波形 200 peaks/s（peak/L/R/rms） | `ffmpeg -ac 1 -ar 8000 -f f32le -` + Rust 分桶 | 见 §9.4 |
| 缩略图 / scrub strips（480 px JPEG / 12fps HEIC） | `fps`+`scale`+`mjpeg`（或 `libwebp`） | `-vf "fps=4,scale=480:-2" -f image2 out_%03d.jpg`；拖动缓存 `fps=12,scale=1920:-2 -c:v libwebp -quality 80` |
| Apple Speech（`SpeechTranscriber`） | **ffmpeg `whisper` 滤镜（whisper.cpp）** 或 `whisper-rs`/`whisper.cpp.exe` | 见 §9.6 |
| Vision 分类 / Apple 智能看图 | ONNX Runtime + CLIP/ImageNet；或视觉 LLM | `ort = "2"`；模型 `open_clip_vit_b32.onnx` |
| `VNCalculateImageAestheticsScoresRequest` | 无直接等价：用 `aesthetic-predictor`（LAION）小模型，或直接去掉该权重（`AutoPlanner.scorer` 里 `aesthetic` 缺失时有默认 0.12 分支，`AutoPlanner.swift:347`） | — |
| MetalFX 空间放大（`Upscaler`） | `scale=lanczos`+`unsharp`，或 `libplacebo` 的 `ewa_lanczossharp`，或 Real-ESRGAN | `-vf "scale=3840:2160:flags=lanczos,unsharp=5:5:0.6"`；`-vf "libplacebo=w=3840:h=2160:dscale=ewa_lanczossharp"` |
| CoreImage 圆角遮罩/羽化/投影（`ClipEffects`） | `geq`/`alphaextract`+`alphamerge`，或 Geq 生成遮罩后 `overlay` | 建议 Rust 生成遮罩 PNG 序列后用 `overlay`（比重 filter 快且可控） |
| 抠像（`ClipEffects.table` 48³ cube） | `chromakey` / `colorkey` / `despill` | `-vf "chromakey=0x00FF00:0.12:0.08,despill=type=green"` |
| 文字/字幕烧录（`TextRenderer`/`CaptionRenderer`） | **libass**（`ass`/`subtitles`）或 `drawtext` | `-vf "ass=captions.ass:fontsdir=fonts"`；单行标题 `drawtext=fontfile=...:text='…':fontsize=96:borderw=6` |
| 语音隔离 / 去人声（`AudioEnhancer`） | ffmpeg 无源分离；用 `arnndn`（降噪）+ `highpass/lowpass/acompressor` 近似，或外挂 `demucs`/`spleeter`（Python） | `-af "arnndn=m=bd.rnnn,highpass=f=90,acompressor=threshold=-18dB:ratio=3"`；源分离：`demucs -n htdemucs --two-stems=vocals in.wav` |
| FCPXML 导出 | Rust 直接拼 XML（无 ffmpeg） | 结构对齐 `FCPXMLExporter.swift:79-100`（V1→spine，V2+→正 lane，独立 A→负 lane） |
| 安全作用域书签（沙箱文件访问） | 无对应需求（Win32 路径直读） | — |

### 9.2 合成/导出命令模板（对应 §2 的映射表）

单轨基础导出（H.264 + AAC，码率按 `VideoBitrate` 公式 `w*h*min(fps,60)*0.2`）：

```bat
ffmpeg -y -nostdin -hide_banner -loglevel error ^
  -i "in.mp4" ^
  -vf "scale=1920:1080:force_original_aspect_ratio=decrease:flags=bicubic,pad=1920:1080:(ow-iw)/2:(oh-ih)/2,fps=30,format=yuv420p" ^
  -c:v libx264 -profile:v high -b:v 8294400 -maxrate 12441600 -bufsize 24883200 -g 60 -keyint_min 60 ^
  -color_primaries bt709 -color_trc bt709 -colorspace bt709 ^
  -c:a aac -b:a 256k -ar 48000 -ac 2 ^
  -movflags +faststart "out.mp4"
```

多轨画中画 + 转场 + LUT（对应 §2.3 的图层顺序、`xfade`、`lut3d`）：

```bat
ffmpeg -y -nostdin -hide_banner -loglevel error ^
  -i base.mp4 -i pip.mp4 ^
  -filter_complex "[0:v]trim=0:5,setpts=PTS-STARTPTS,scale=1920:1080[a];^
[1:v]trim=0:5,setpts=PTS-STARTPTS,scale=640:360,lut3d=file=look.cube[p];^
[a][p]overlay=W-w-40:H-h-40:enable='between(t,1,4)',fps=30,format=yuv420p[v]" ^
  -map "[v]" -map 0:a? -c:v libx264 -crf 18 -c:a aac -b:a 256k out.mp4
```

转场（`dissolve` → `xfade=fade`，`dipToBlack` → `fadeblack`，`wipe` → `wipeleft`，时长即 `TransitionPlan` 的 overlap）：

```bat
ffmpeg -y -i a.mp4 -i b.mp4 -filter_complex ^
 "[0:v]trim=0:4,setpts=PTS-STARTPTS[v0];[1:v]trim=0:4,setpts=PTS-STARTPTS[v1];^
  [v0][v1]xfade=transition=fade:duration=0.5:offset=3.5,format=yuv420p[v]" -map "[v]" out.mp4
```

变速与斜坡（对应 `scaleTimeRange` + `insertRamped`）：匀速用 `setpts`/`atempo`；斜坡按切点分段：

```bat
:: 2× 快放（音频 2×）
ffmpeg -y -i in.mp4 -filter_complex "[0:v]setpts=0.5*PTS[v];[0:a]atempo=2.0[a]" -map "[v]" -map "[a]" out.mp4
:: 0.25× 慢放（atempo 下限 0.5，串联 0.5*0.5）
ffmpeg -y -i in.mp4 -filter_complex "[0:v]setpts=4*PTS[v];[0:a]atempo=0.5,atempo=0.5[a]" -map "[v]" -map "[a]" out.mp4
:: 变调保持（推荐 rubberband，等价 .spectral 的保音高）
ffmpeg -y -i in.mp4 -filter_complex "[0:v]setpts=PTS/2[v];[0:a]rubberband=tempo=2.0:pitch=1.0[a]" -map "[v]" -map "[a]" out.mp4
```

斜坡三段的等价做法（1× → 0.25× → 1×，切点来自 `clip.ramp`）：

```bat
ffmpeg -y -i in.mp4 -filter_complex ^
 "[0:v]trim=0:2,setpts=PTS-STARTPTS[a];[0:v]trim=2:4,setpts=4*(PTS-STARTPTS)/1[b];[0:v]trim=4:6,setpts=PTS-STARTPTS[c];^
  [a][b][c]concat=n=3:v=1:a=0[v]" -map "[v]" out.mp4
```

裁切换画幅（对应 `reframe` 的 canvas/offset 逻辑；`reframe=(0.5,0.5)` → 居中裁）：

```bat
ffmpeg -y -i in.mp4 -vf "scale=1920:1920:force_original_aspect_ratio=increase:flags=lanczos,crop=1080:1920:(iw-1080)*0.5:(ih-1920)*0.5,setsar=1,fps=30" -c:v libx264 -crf 18 -c:a aac -b:a 256k v.mp4
```

HDR 工程（10-bit HEVC + HLG）：

```bat
ffmpeg -y -i in.mp4 -vf "scale=3840:2160:flags=lanczos,format=yuv420p10le" ^
  -c:v libx265 -pix_fmt yuv420p10le -x265-params "hdr-opt=1:repeat-headers=1:colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc" ^
  -color_primaries bt2020 -color_trc arib-std-b67 -colorspace bt2020nc ^
  -c:a aac -b:a 256k hdr.mp4
```

### 9.3 响度目标（对应 §3.5 的“测量→增益→限幅→复测”）

两遍 `loudnorm`（第一遍只测，第二遍线性归一 + 真峰上限），与 Editroom 的“统一增益 + 真峰限幅”语义最接近：

```bat
:: pass 1：测量
ffmpeg -hide_banner -nostdin -i in.mp4 -af loudnorm=I=-14:TP=-1.5:LRA=11:print_format=json -f null - 2> loud.json

:: pass 2：用测量值做线性归一（linear=true 只做增益，不改动态）
ffmpeg -y -i in.mp4 -af "loudnorm=I=-14:TP=-1.5:LRA=11:measured_I=-18.2:measured_TP=-2.1:measured_LRA=6.4:measured_thresh=-28.7:offset=0.1:linear=true:print_format=summary" -c:v copy -c:a aac -b:a 256k out.mp4
```

若需要**真峰严格不超**（Editroom 的 `alimiter` 语义），在 `loudnorm` 后再串一级：

```bat
-af "loudnorm=...,alimiter=limit=0.841:attack=5:release=80:level=disabled"
```
（`0.841 ≈ 10^(-1.5/20)`，对应 mp4 的 −1.5 dBTP；wav 用 `0.881`≈−1.1 dBTP。）

复测（对应导出后的 `LoudnessMeter.measure(file:)`）：

```bat
ffmpeg -hide_banner -nostdin -i out.mp4 -af "ebur128=peak=true:framelog=verbose" -f null - 2>&1 | findstr /C:"I:" /C:"Peak:"
```

### 9.4 波形（对应 §4.1）

```bat
:: 单声道 8 kHz f32 裸流 → Rust 按 200/s 分桶算 peak/left/right/rms
ffmpeg -hide_banner -nostdin -loglevel error -i in.mp4 -where 0 -map 0:a:0 -ac 1 -ar 8000 -f f32le - | wave_bucket.exe --peaks-per-second 200
```
- 桶大小 = `sampleRate / 200` = 40 样本（8 kHz）。若要严格对齐原实现的 48 kHz 语义，用 `-ar 48000`（桶 240 样本）。
- 缓存格式建议照抄 `ERWF`（magic + version + pps + count + 4×f32），便于与 macOS 工程互换（`MediaStore.swift:677-709`）。
- 波形图（调试用）：`ffmpeg -i in.mp4 -filter_complex "showwavespic=s=1920x240:colors=white" -frames:v 1 wave.png`。

### 9.5 缩略图 / scrub strips（对应 §5）

```bat
:: 胶片条：4 fps、480 px、JPEG（≈ ScrubStrips.count / jpeg q0.78）
ffmpeg -y -nostdin -i in.mp4 -vf "fps=4,scale=480:-2" -q:v 4 "strip\f_%04d.jpg"

:: 拖动缓存：12 fps、1920 长边、WebP（HEIC 编码器在 Windows 常缺，用 WebP 等价替代）
ffmpeg -y -nostdin -i in.mp4 -vf "fps=12,scale=1920:-2" -c:v libwebp -quality 82 "scrub\%06d.webp"

:: 单帧（海报/联系表/抽帧）：t=时长*0.1，480 px
ffmpeg -y -ss 1.2 -i in.mp4 -frames:v 1 -vf "scale=480:-2" poster.jpg

:: 联系表（12 帧 4 列，等价 ContactSheet）
ffmpeg -y -i in.mp4 -vf "fps=12/60,scale=360:-2,tile=4x3" -frames:v 1 sheet.jpg
```
并发建议：**单 worker 队列**（照抄 `ScrubStrips.next()` / `ScrubCache.next()` 的单飞模型），并在“正在播放”时暂停生成（`PlaybackGate` 语义可用一个 `AtomicBool isPlaying` + 条件变量实现，`ReadGuard.swift:7-45`）。

### 9.6 转录（对应 §6，用 ffmpeg 自带 whisper 滤镜）

```bat
:: 生成带时间戳 JSON（srt 也可），模型为 whisper.cpp 的 ggml 权重
ffmpeg -y -nostdin -loglevel error -i in.mp4 ^
  -af "whisper=model=models\ggml-large-v3.bin:language=zh:queue=3:use_gpu=true:format=json:destination=out.json" ^
  -f null -
```
- 实测该滤镜选项：`model`、`language`、`queue`、`use_gpu`、`gpu_device`、`destination`、`format(text|srt|json)`、`max_len`、`vad_model`、`vad_threshold`、`vad_min_speech_duration`、`vad_min_silence_duration`（`ffmpeg -h filter=whisper`）。
- 需要**词级时间戳**时优先用 `whisper.cpp` 的 `--output-json-full`（含 token 时间），或 Rust crate `whisper-rs`；ffmpeg 滤镜的 JSON 是分段级。
- **停顿检测**（`Transcript.pauses`，阈值 0.5 s）可直接用 `silencedetect` 或 `vad_*`：
  ```bat
  ffmpeg -hide_banner -i in.mp4 -af "silencedetect=noise=-35dB:d=0.5" -f null - 2>&1 | findstr silence_
  ```
- 说话段合并阈值对齐原实现：词间隔 0.45 s 合并、句间隔 0.8 s 断句（`Transcripts.swift:24-49`）；`LocalSpeech` 用 `join 0.45 / keepBefore 0.12 / keepAfter 0.2 / shortest 0.3`（`LocalSpeech.swift:16`）。

### 9.7 建议的 Windows 工程结构（Rust）

```
editroom-win/
├─ crates/
│  ├─ er-probe/        ffprobe JSON → MediaRuntime{ tracks, ranges, fps, orientation, colorSpace }
│  ├─ er-audio/        波形 200/s、AudioScrub 缓冲、限幅器/响度（BS.1770 移植）
│  ├─ er-render/       ffmpeg 命令拼装：trim/setpts/concat/xfade/overlay/lut3d/scale
│  ├─ er-playback/     libmpv 控制 + 音频时钟（或 cpal 自建，参考 AudioStream 的 0.2s 队列）
│  ├─ er-ai/           LLM HTTP 客户端 + 工具循环（OpenAI/DeepSeek/Ollama）
│  └─ er-mcp/          Streamable HTTP MCP server（44 工具，schema 见 §8.4）
└─ app/                UI（Tauri/egui）+ 时间线
```

关键 crate：`tokio`、`axum`（MCP HTTP）、`rmcp`（官方 Rust MCP SDK，省掉手写 JSON-RPC）、`serde`/`serde_json`、`uuid`、`notify`（文件变更）、`image`、`rubato`（重采样）、`ebur128`、`cpal`、`libmpv2`、`ffmpeg-next`（可选）、`ort`（ONNX）。

### 9.8 必须移植的算法清单（不依赖 Apple 框架，可 1:1 移植）

| 算法 | 原始位置 | 备注 |
|---|---|---|
| 波形分桶（peak/left/right/rms） | `MediaStore.swift:753-784` | 纯 vDSP → 可用 `numpy`(ndarray) 或 Rust `rayon` |
| BS.1770 集成响度 + 门限 | `Loudness.swift:130-186` | 系数已硬编码，可直接搬 |
| 真峰检测（8 tap 半窗 sinc，3 相位） | `Limiter.swift:6-46` | 可直接搬 |
| 前瞻限幅（5 ms + 滑动最小 + 80 ms 释放平均） | `Limiter.swift:103-129` | 可直接搬 |
| duck 曲线（attack 0.15 / release 0.5） | `Loudness.swift:67-77` | — |
| 分段线性音量 ramp 生成 | `CompositionBuilder.swift:332-386` | 直接决定导出音量包络 |
| 变速斜坡切点 | `CompositionBuilder.swift:558-585` | 决定 ramp 平滑度 |
| 节拍检测（spectral flux + 自相关 + 网格拟合 + 小节相位） | `MediaAnalyzer.swift:261-421` | ~160 行，建议照搬（也可靠 `aubio`） |
| 帧质量打分（Laplacian 方差 / Hasler-Süsstrunk 色彩度） | `MediaAnalyzer.swift:160-211` | 纯数值 |
| 选段打分与窗口分 | `AutoPlanner.swift:335-378` | `mean*0.75 + min*0.25` |
| 提词器/字幕排版 | `CaptionRenderer.swift:77-123` | 迁到 libass 样式，字号按 `min(w,h)/1080` 缩放（`CaptionRenderer.swift:78`） |

---

## 10. 待确认清单

1. **`Base.mp4` 黑底轨的实际内容**：代码只保证“有一段无限拉伸的极小视频轨”，未读到资源本身的尺寸/编码参数（`CompositionBuilder.swift:37-43`）。Windows 侧可用 `nullsrc` + `geq` 生成，或用 2×2 全黑 H.264 循环；需确认是否需要与工程色彩标签一致。
2. **`GradeBaker` / `BuiltInLook` 的 9 个内置 look 具体曲线**：只确认了“出厂烘成 32³ cube”（`Model/ColorGrade.swift:317-346`），具体每个 look 的调参未在本次范围内读到，需要单独读 `Model/ColorGrade.swift` 全文与 `BuiltInLook` 定义才能让 Windows 导出与 macOS 完全一致。
3. **`TextStyle` 与 `CaptionStyle` 的字段全集**：`TextRenderer` 用到 `string/fontName/size/bold/color/x/y/outline/shadow`（`CompositionBuilder.swift:599-671`），`CaptionStyle` 用到 `size/y/highlight/textColor/highlightColor/outlineColor/outline`（`CaptionRenderer.swift:53-96`）；`CaptionStyle.sizeRange` 的上下界未读到具体数值（`MCPTools.swift:396` 只引用常量）。
4. **`CaptionLayout.blocks` 的分行/断句规则**（每屏几个词、最大字符数、是否跟随说话人）未读；这决定 libass 分行的观感，需要单独读 `CaptionLayout`。
5. **`Marker.Tint` 枚举全集**（MCP `set_marker.color` 的合法值）未逐一列出，`MCPTools.swift:924` 引用 `Marker.Tint.allCases`，需查 `Model/`。
6. **`HueSaturation.Range` 的 7 个色相中心值**：代码里 `range.hue` 的具体角度未在本次读取片段中，需查 `Model/`（`ClipEffects.swift:77-79` 只说明 ±15° 全域、±45° 淡出）。
7. **`LevelsAdjust.midtones(at:)` 的映射公式**（MCP 传 0…255，内部转 gamma）未读（`MCPTools.swift:1254` 调用）。
8. **`Project.snapFrame` 的取整方向**（四舍五入还是 floor）影响所有 MCP 时间参数落点（`MCPTools.swift:273`、`MCPTools.swift:438`）。
9. **`AutoPlanner` 的 `Clipping`：`recipe.every && recipe.shots` 组合下的“镜头长度不足”边界行为**已有代码（`AutoPlanner.swift:78-102`），但 `perShot` 与 `period` 的交互在极端 BPM（<60 / >200）下是否稳定未验证。
10. **`AudioStream` 的 0.2 s 队列在 Windows/WASAPI 共享模式下的等价目标值**：macOS 靠 CoreAudio 硬件延迟自适应（`AudioStream.swift:114-146`），WASAPI 共享模式基础延迟更高，需要用 `IAudioClient::GetDevicePeriod` 校准；建议先取 30–60 ms 目标，再按 underrun 计数自适应。
11. **`whisper` 滤镜在中文长音频上的吞吐与显存占用**（本机为 8.1.1 full build，`use_gpu=true` 走 CUDA/Vulkan 视构建而定）；需要实测一段 10 分钟素材再决定是否改走 `whisper.cpp` 独立进程（便于流式进度）。
12. **HEIC 编码在 Windows 的可用性**：`ScrubCache` 用 HEIC q0.86（`ScrubCache.swift:216`）。Windows ffmpeg 常见构建不含 HEIF muxer；需确认是否接受 WebP（本方案默认 WebP）或安装 `libheif` 构建。
13. **`alimiter` 与自研 `PeakLimiter` 的听感差异**：前者是采样峰限幅（`level=disabled` 时也做 lookahead），后者是**真峰**插值限幅；若要求逐样本一致，建议照搬 Rust 实现而非依赖 `alimiter`（本文 §9.8 已列为必移植）。
14. **`loudnorm` 双遍 vs Editroom 单遍增益的差异**：Editroom 是“整体增益 + 真峰限幅 + 最多 4 轮迭代”（`Exporter.swift:157-169`），`loudnorm linear=true` 只做线性增益不迭代；若要复刻“限幅吃掉响度后再补”的行为，需要自己跑测量→增益→限幅→再测量的小循环（Rust 侧约 60 行）。
15. **MCP `export` 的 `wait` 上限**：代码是 240 s 轮询（`MCPTools.swift:1067`），超时返回 “still exporting”；Windows 侧若导出更慢（软件编码），建议提高到 600 s 并保留 `export_status` 兜底。
16. **MCP `tools/list` 里 `Marker.Tint` 枚举会内联进 schema**（`MCPTools.swift:924`），因此 Windows 端 schema 必须与 `Model/Marker.swift` 的 rawValue 完全一致，否则客户端校验会拒；需确认枚举值列表。
17. **`get_frame` 的 640 px 约定**（`MCPTools.swift:75` 描述“640 pixels on its longer side”）与实际 `model.snapshot` 的缩放实现是否一致，未读 `EditorModel.snapshot`。
18. **`MCPDraft.resultPlan` 的回退条件**是“逐剪辑全字段相等”（`MCPDraft.swift:248-255`），若 AI 结果里存在 `NaN`/浮点尾差会误判回退；Windows 端建议加 `1e-6` 容差（原实现用精确 `==`）。
19. **`AudioEnhancer` 的 EQ/压缩具体参数**（`equalizer(bands)`、`dynamics(level)`、`bands` 的频段与增益）未读全（只读到 `AudioEnhancer.swift:88` 之前），影响“语音隔离”在 Windows 上的近似度。
20. **Claude/Codex 的模型 id 与 effort 枚举是写死 + 读本机缓存**（`MagicAgent.swift:126-154`），Windows 侧换成 OpenAI 兼容模型名时需要重新定义 effort 语义（`reasoning_effort` 或 `thinking budget`）。

---

## 附：一句话摘要

Editroom 的做法是「**画面走 AVPlayer + 自研 Metal 合成器取 IOSurface 帧，声音走自研逐轨音频流并作为主时钟**」；工程在 `CompositionBuilder` 里编译成 `AVComposition` + 自铺 instruction（分段活跃轨、遮挡剔除、32³ 色表调色），导出用 `AVAssetReader/Writer` 完成「测量 LUFS → 统一增益 → 真峰限幅 → 复测」；缩略图/拖动帧/波形/转录/场景标签都是**后台单飞队列 + 磁盘缓存 + 播放时让路**；Magic 让云端 agent 在**隐藏草稿**上直接调 MCP 工具（44 个工具、Streamable HTTP + stdio 桥、loopback+Host/Origin 双校验），再用「差分重排 + 依赖图」把 AI 的串行步骤演成一串可撤销的光标动作；本机路线用 Apple Foundation Models 只做「请求 → 五字段配方」的窄任务，其余全是确定性规划器。在 Windows 上，这套东西可以整体落在 **ffmpeg 8.1.1 子进程（滤镜图）+ Rust 播放/音频/UI + 自家 MCP server（rmcp）** 上，唯一必须**逐行移植**的是音频（波形分桶、BS.1770、真峰限幅、duck/ramp 包络）和选段/节拍打分算法，其余都能用 ffmpeg 滤镜与 HTTP LLM 等价替换。
