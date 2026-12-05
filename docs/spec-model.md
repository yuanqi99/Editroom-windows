# Editroom 数据模型与持久化层 · Rust(serde) 重写规格

本文只描述**数据与持久化**，不描述渲染/播放引擎。
所有结论来自源码，引用格式 `文件名:行号`（行号以当前工作副本为准）。

阅读范围：

| 目录 | 文件 |
|---|---|
| `Editroom/Model/` | `Project.swift`(1294)、`EditorModel.swift`(3328)、`Workspace.swift`(173)、`Captions.swift`(279)、`ColorGrade.swift`(378)、`MediaFolders.swift`(210)、`PromisedMedia.swift`(165)、`SourcePreview.swift`(101)、`SpeedRamp.swift`(186)、`ZoomMove.swift`(222) |
| `Editroom/App/` | `EditroomApp.swift`(365)、`Shortcuts.swift`(334)、`SelfTest.swift`(3376)、`FormatCheck.swift`(165)、`Updates.swift`(43)、`UpdateDriver.swift`(244) |
| 交叉引用（被持久化类型引用，必读） | `Magic/MagicHistory.swift`(24)、`Engine/Transcripts.swift`(Transcript)、`Engine/MediaStore.swift`(importFile/isOffline) |

一句话结构：**一个 JSON 文件 = `SavedDocument{version, project}`，`Project` 里内联全部片段、轨道、媒体描述、字幕样式、标记；没有外部数据库、没有 sidecar 工程文件。** 学习曲线全部集中在「可选字段 + 默认值就是版本迁移」这一件事上。

---

# 1. 类型清单（按依赖顺序，底层在前）

命名约定（下文表格列）：

- **可选** = Swift 里是 Optional（`T?`），JSON 里 nil 时**键不出现**（合成 Codable 用 `encodeIfPresent`）。
- **默认** = 属性声明处的初值；只有 `Track` / `ColorGrade` / `CaptionStyle` 三个类型写了自定义 `init(from:)` 才会对**缺失的键**回落到默认值。
- 凡是标 `Codable` 的类型都没有写 `CodingKeys`，**JSON 键名 = 属性名原样**（只有 `HueSaturation.Range` 用了 `CodingKeyRepresentable`，影响的是字典编码形态，见 §2.4）。

## 1.1 `RGBA` — 归一化颜色

`Project.swift:6-10`

| 字段 | Swift 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `r` `g` `b` `a` | `Double` | 否 | —（4 个都无默认） | 7 |

- 常量：`.white = (1,1,1,1)`（8 行）、`.black = (0,0,0,1)`（9 行）。
- `Codable, Hashable`；合成编码。0…1 浮点，**不是** 0…255。

## 1.2 `TrackKind` — 轨道种类

`Project.swift:12`

```swift
enum TrackKind: String, Codable { case video, audio }
```

rawValue：`"video"`、`"audio"`。

## 1.3 `Track` — 轨道（视频或音频，同一个类型）

`Project.swift:14-42`

| 字段 | Swift 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `id` | `UUID` | 否 | `UUID()` | 15 |
| `kind` | `TrackKind` | 否 | —（`init(kind:)` 必填，28 行） | 16 |
| `hidden` | `Bool` | 否 | `false` | 17 |
| `muted` | `Bool` | 否 | `false` | 18 |
| `gainDB` | `Double` | 否 | `0` | 19 |
| `solo` | `Bool` | 否 | `false` | 21 |
| `locked` | `Bool` | 否 | `false` | 23 |
| `duckUnder` | `UUID?` | **是** | `nil` | 25 |
| `duckDB` | `Double` | 否 | `-12` | 26 |

- **自定义解码**：`Project.swift:30-41`。`id`/`kind` 用 `decode`（缺失即失败），其余全部 `decodeIfPresent ?? 默认值` —— 这就是「旧工程没有 solo/lock 也能打开」的机制，`SelfTest.swift:931-932` 用一段只有 `id/kind/hidden/muted/gainDB` 的 JSON 做了回归。
- **没有自定义 `encode(to:)`**：编码是合成的，所以 `solo/locked/duckUnder/duckDB` **总会**出现在新文件里（`duckUnder` 为 nil 时省略）。
- 语义：`duckUnder` 指向"被压低的参照轨道"（对白时压音乐），`duckDB` 是压低量；`gainDB` 线性换算见 `Project.swift:1286-1288`（`dbToLinear`，≤ -59.5 dB 视为静音）。
- 方法：`init(kind:)`（28）；`init(from:)`（30）。

## 1.4 `ClipKind` — 片段种类

`Project.swift:44-48`

rawValue：`"video"`、`"audio"`、`"image"`、`"solid"`、`"text"`。

- `var trackKind: TrackKind`（46）：`audio → .audio`，其余 → `.video`。
- `var usesSource: Bool`（47）：`video || audio`。

## 1.5 `TextStyle` — 标题文字样式

`Project.swift:50-67`

| 字段 | Swift 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `string` | `String` | 否 | `"Text"` | 51 |
| `fontName` | `String` | 否 | `"Helvetica"`（空串 = 系统字体） | 53 |
| `bold` | `Bool` | 否 | `true` | 54 |
| `size` | `Double` | 否 | `110`（相对 1080px 高画幅的字号） | 56 |
| `color` | `RGBA` | 否 | `.white` | 57 |
| `x` | `Double` | 否 | `0.5`（画幅内归一化中心） | 58 |
| `y` | `Double` | 否 | `0.5` | 59 |
| `outline` | `TextOutline?` | **是** | `nil` | 61 |
| `shadow` | `TextShadow?` | **是** | `nil` | 63 |

- 计算属性（不编码）：`showsOutline`（65）、`showsShadow`（66）。
- 无自定义解码（可选字段靠合成 `decodeIfPresent`）。旧工程样本（`SelfTest.swift:2055`）证明缺 `outline`/`shadow` 键可正常打开：`{"string":"Hi","fontName":"","bold":true,"size":110,"color":{...},"x":0.5,"y":0.5}`。

## 1.6 `TextOutline` / `TextShadow`

`Project.swift:70-74` / `78-84`。均 `Codable, Hashable`，全字段非可选。

| TextOutline | 类型 | 默认 | 行 |
|---|---|---|---|
| `on` | `Bool` | `true` | 71 |
| `color` | `RGBA` | `(0,0,0,1)` | 72 |
| `width` | `Double` | `6` | 73 |

| TextShadow | 类型 | 默认 | 行 |
|---|---|---|---|
| `on` | `Bool` | `true` | 79 |
| `color` | `RGBA` | `(0,0,0,1)` | 80 |
| `opacity` | `Double` | `0.6` | 81 |
| `blur` | `Double` | `14` | 82 |
| `distance` | `Double` | `5` | 83 |

`width/blur/distance` 单位：1080px 高画幅的「点」。

## 1.7 `FadeCurve` — 淡入淡出曲线

`Project.swift:86-108`

rawValue：`"linear"`、`"easeIn"`、`"easeOut"`、`"smooth"`（86 行，`CaseIterable`）。

- `label`（89-96）：`linear→"Linear"`、`easeIn→"Exponential"`、`easeOut→"Logarithmic"`、`smooth→"S-Curve"`。**注意 UI 文案与 rawValue 不一致，文件里存的是 rawValue。**
- `apply(_ x: Double) -> Double`（99-107）：先把 x 夹到 0…1，再 `linear: x`、`easeIn: x³`、`easeOut: 1-(1-x)³`、`smooth: x²(3-2x)`。

## 1.8 `AudioCrossfade` — 派生值（**不持久化**）

`Project.swift:111-143`。非 Codable，由 `Project.audioCrossfade(_:)`（1060-1090）计算。

| 字段 | 类型 | 默认 | 行 |
|---|---|---|---|
| `leadIn` | `Double` | `0` | 112 |
| `tailOut` | `Double` | `0` | 113 |
| `fadeIn` | `(start: Double, end: Double, power: Bool)?` | `nil` | 115 |
| `fadeOut` | 同上 | `nil` | 116 |

- `isNone`（117）；`gain(at:)`（120-131）：`power` 为真走等功率 `sin(k·π/2)`，否则线性，两段取 min。
- 手写 `==`/`hash`（133-142），因为元组不可自动合成。

## 1.9 `Clip` — 时间线片段（核心）

`Project.swift:145-235`，`Identifiable, Codable, Hashable`。

| 字段 | Swift 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `id` | `UUID` | 否 | `UUID()` | 146 |
| `trackID` | `UUID` | 否 | —（必填） | 147 |
| `kind` | `ClipKind` | 否 | —（必填） | 148 |
| `assetID` | `UUID?` | **是** | `nil`（成员初始化器可省） | 149 |
| `start` | `Double` | 否 | —（必填，秒） | 150 |
| `duration` | `Double` | 否 | —（必填，秒） | 151 |
| `sourceStart` | `Double` | 否 | `0`（源内入点，秒） | 152 |
| `speed` | `Double` | 否 | `1` | 153 |
| `fadeIn` | `Double` | 否 | `0`（秒） | 154 |
| `fadeOut` | `Double` | 否 | `0`（秒） | 155 |
| `fadeInCurve` | `FadeCurve?` | **是** | `nil` = `.linear` | 156 |
| `fadeOutCurve` | `FadeCurve?` | **是** | `nil` = `.linear` | 157 |
| `gainDB` | `Double` | 否 | `0` | 158 |
| `linkID` | `UUID?` | **是** | `nil`（音视频链接组） | 159 |
| `color` | `RGBA` | 否 | `(0.16,0.16,0.2,1)`（solid 片段的填充色） | 160 |
| `text` | `TextStyle` | 否 | `TextStyle()` | 161 |
| `grade` | `ColorGrade?` | **是** | `nil` | 163 |
| `transform` | `ClipTransform?` | **是** | `nil` = 适配画幅 | 165 |
| `transitionIn` | `Transition?` | **是** | `nil` | 167 |
| `freeze` | `Bool?` | **是** | `nil`（`true` = 定格帧） | 169 |
| `reversedFrom` | `ReverseSource?` | **是** | `nil`（旧版反转副本的来源） | 171 |
| `reversed` | `Bool?` | **是** | `nil`（`true` = 倒放） | 174 |
| `ramp` | `SpeedRamp?` | **是** | `nil` = 全程 `speed` | 176 |
| `captioned` | `Bool?` | **是** | `nil` | 178 |
| `mask` | `ClipMask?` | **是** | `nil` | 180 |
| `greenScreen` | `ChromaKey?` | **是** | `nil` | 181 |
| `dropShadow` | `TextShadow?` | **是** | `nil` | 182 |
| `hueSaturation` | `HueSaturation?` | **是** | `nil` | 183 |
| `levels` | `LevelsAdjust?` | **是** | `nil` | 184 |
| `voiceIsolation` | `VoiceIsolation?` | **是** | `nil` | 186 |

计算属性（都不编码）：`isFreeze`(188)、`playsBackwards`(189)、`isReversed`(191)、`playsSource`(193，`kind.usesSource && !isFreeze`)、`isTransformable`(196，`video||image||solid`)、`end`(198，`start+duration`)、`inCurve`(207)、`outCurve`(208)。

方法：

- `fadeGain(at:) -> Double`（201-206）：按 `(t-start)/fadeIn` 与 `(end-t)/fadeOut` 取 min，夹 0…1。
- `mutating clampFades()`（210-213）：`fadeIn ∈ [0,duration]`，`fadeOut ∈ [0, duration-fadeIn]`。
- `mutating trimHead(to:)`（215-226）：改起点、源入点重算、clamp fades、并把 `transform` 的 zoom/xMove/yMove 一起 `shift`（关键帧跟着画面走）。
- `mutating trimTail(to:)`（228-234）：改时长、clamp fades、`fit(length:)`。

**编码注意**：`text` 是**非可选**字段，所以每个片段（包括视频、音频、纯色）的 JSON 里都会带一整段 `text`。Rust 重写时也必须输出该键，否则 Swift 合成解码 `decode(TextStyle.self, forKey: .text)` 会失败。

`assetID` 可选但成员初始化器可省略（`SelfTest.swift:901`：`Clip(trackID: v, kind: .solid, start: 0, duration: 4)`）。

## 1.10 `Comparable.clamped(to:)`

`Project.swift:237-239`：`func clamped(to r: ClosedRange<Self>) -> Self`。工具扩展，不涉及数据。

## 1.11 `TransitionKind` / `Transition`

`Project.swift:241-251` / `253-257`。

rawValue：`"dissolve"`、`"dipToBlack"`、`"wipe"`（242）；`label`：Dissolve / Dip to Black / Wipe（244-250）。

`Transition`：

| 字段 | 类型 | 默认 | 行 |
|---|---|---|---|
| `kind` | `TransitionKind` | `.dissolve` | 254 |
| `duration` | `Double` | `0.5`（秒，可能被片段长度缩短） | 256 |

## 1.12 `TransitionEdge` / `TransitionPlan` — 派生值（**不持久化**）

`Project.swift:260-266`（`start`,`end`,`kind`，方法 `progress(_:)`）、`269-276`（`leadIn=0`,`tailOut=0`,`reveal: TransitionEdge?`,`conceal: TransitionEdge?`）。

## 1.13 `ReverseSource`

`Project.swift:279-282`，`Codable, Hashable`：`assetID: UUID`、`sourceStart: Double`（都非可选）。

## 1.14 `ClipMask` — 遮罩

`Project.swift:288-308`

| 字段 | 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `on` | `Bool` | 否 | `true` | 289 |
| `x` | `Double` | 否 | `0.5`（画幅归一化中心 X） | 290 |
| `y` | `Double` | 否 | `0.5` | 291 |
| `width` | `Double` | 否 | `0.6` | 292 |
| `height` | `Double` | 否 | `0.6` | 293 |
| `rotation` | `Double` | 否 | `0`（度，顺时针） | 295 |
| `feather` | `Double` | 否 | `0`（1080px 画幅的点） | 296 |
| `corners` | `Double` | 否 | `0`（0…100，100 = 全圆角） | 297 |
| `keepOutside` | `Bool` | 否 | `false` | 298 |
| `shadow` | `Double?` | **是** | `nil`/0 = 无阴影 | 300 |

- `dropShadow: TextShadow?`（303-307）：由 `shadow` 0…100 推出 `opacity=0.8k, blur=12+48k, distance=4+14k`。计算属性，**不编码**。

## 1.15 `HueSaturation`（含 `Range`、`Shift`）

`Project.swift:311-342`

`HueSaturation`：

| 字段 | 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `on` | `Bool` | 否 | `true` | 337 |
| `shifts` | `[Range: Shift]` | 否 | `[:]` | 338 |

- `shift(_ r:)`（340）取或默认；`isNeutral`（341）。

`HueSaturation.Range`（312-327）：`String, Codable, CaseIterable, CodingKeyRepresentable`。
rawValue：`master`、`reds`、`yellows`、`greens`、`cyans`、`blues`、`magentas`；`label = rawValue.capitalized`；`hue`：`master=nil`、`reds=0`、`yellows=60`、`greens=120`、`cyans=180`、`blues=240`、`magentas=300`。

`HueSaturation.Shift`（328-336）：`hue`（度，-180…180，默认 0）、`saturation`（-100…100，默认 0）、`lightness`（-100…100，默认 0）；`isZero`（335）。

> **持久化要点**：`shifts` 是「枚举键字典」，因为 `Range` 遵从 `CodingKeyRepresentable`，`JSONEncoder` 会把它编码成**对象** `{"reds":{"hue":120,...}}`，不是数组。回归测试 `SelfTest.swift:1862` 只验证 round-trip，未贴 JSON 原文。

## 1.16 `LevelsAdjust` — 色阶

`Project.swift:346-375`

| 字段 | 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `on` | `Bool` | 否 | `true` | 347 |
| `black` | `Double` | 否 | `0`（0…255） | 348 |
| `white` | `Double` | 否 | `255`（0…255） | 349 |
| `midtones` | `Double?` | **是** | `nil`（读作 1） | 352 |

- `gamma`（353）：`midtones ?? 1` 夹到 `0.01…9.99`（`midtoneRange`，355）。
- `isNeutral`（356）、`midPoint`（360，`black+(white-black)·0.5^gamma`）、`midRange`（362-365）、`midtones(at:)`（368-374）。
- 旧工程兼容样本：`SelfTest.swift:583` 用 `{"on":true,"black":10,"white":240}` 断言 `gamma == 1`。

## 1.17 `VoiceIsolation`

`Project.swift:379-385`：`on: Bool = true`（380）、`amount: Double = 100`（381，0…100）；`mix`（384）→ `(voice:1, rest:1-amount/100)`（计算属性）。

## 1.18 `ChromaKey`

`Project.swift:389-394`：`on: Bool = true`（390）、`blue: Bool = false`（391）、`threshold: Double = 40`（392，0…100）、`feather: Double = 10`（393，0…100）。

## 1.19 `ClipTransform` — 缩放/位移/关键帧

`Project.swift:397-413`

| 字段 | 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `scale` | `Double` | 否 | `1`（1 = 适配画幅） | 399 |
| `x` | `Double` | 否 | `0`（画幅宽度的比例，正右） | 402 |
| `y` | `Double` | 否 | `0`（正下） | 403 |
| `zoom` | `ZoomMove?` | **是** | `nil` | 405 |
| `xMove` | `AxisMove?` | **是** | `nil` | 407 |
| `yMove` | `AxisMove?` | **是** | `nil` | 409 |

- `isIdentity`（411，`== ClipTransform()`）；`static let scaleRange = 0.05...10.0`（412）。
- 扩展方法在 `ZoomMove.swift:151-222`：`at(_ u:)`（153，按片段内秒数求当帧构图，nil = 原样）、`fills`（196）、`axisReach`（199）、`clampedAxis`（202）、`zoomedOffset`（209）、`clampOffsets`（216）。

## 1.20 `MediaKind`

`Project.swift:415`：rawValue `"video"`、`"audio"`、`"image"`。

## 1.21 `MediaAsset` — 媒体库条目（媒体引用）

`Project.swift:417-436`

| 字段 | 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `id` | `UUID` | 否 | `UUID()` | 418 |
| `path` | `String` | 否 | —（绝对路径） | 419 |
| `relativePath` | `String?` | **是** | `nil`（相对工程目录，保存时写入） | 422 |
| `playablePath` | `String?` | **是** | `nil`（转码副本路径） | 424 |
| `name` | `String` | 否 | —（去扩展名的显示名） | 425 |
| `kind` | `MediaKind` | 否 | — | 426 |
| `duration` | `Double` | 否 | —（秒） | 427 |
| `width` | `Int` | 否 | — | 428 |
| `height` | `Int` | 否 | — | 429 |
| `fps` | `Double` | 否 | — | 430 |
| `hasAudio` | `Bool` | 否 | — | 431 |
| `bookmark` | `Data?` | **是** | `nil`（最小书签，JSON 里是 base64 字符串） | 433 |

- `url`（435）：`playablePath ?? path`。**播放永远优先走 `playablePath`**。
- 构造来源：`Engine/MediaStore.swift:136`（图片）、`151-154`（音视频）；`SelfTest.swift:2089-2090` 展示了省略可选参数的成员初始化器用法。

## 1.22 `Project.stampRelativePaths` / `resolveMovedMedia`

`Project.swift:440-455` / `460-477`

- `stampRelativePaths(projectDir:)`：把每个 asset 与每个 folder 的绝对路径转成相对工程目录的 `../x/y` 形式（逐段比对公共前缀，`..` 补齐）。保存前调用（`EditorModel.swift:728`、`3123`）。
- `resolveMovedMedia(projectDir:) -> Int`：打开工程时，路径不存在的 asset/folder 用 `relativePath` 在工程目录里重定位；folder 命中时先 `movePaths` 整棵树。返回找到的数量（`EditorModel.swift:879`）。回归：`SelfTest.swift:826-832` 断言 `relativePath == "footage/a_main.mp4"`。

## 1.23 `TrackToken` — 拖拽占位轨道 id

`Project.swift:480-484`（非 Codable 常量）：

```
newVideo = 00000000-0000-0000-0000-0000000000A1
newAudio = 00000000-0000-0000-0000-0000000000A2
```

`materializeTokens()`（731-742）在插入后把占位 id 换成为真实新建的轨道。

## 1.24 `Project` — 工程根（**完全合成 Codable，无自定义 init/encode**）

`Project.swift:488-523`

| 字段 | 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `width` | `Int` | 否 | `1920` | 491 |
| `height` | `Int` | 否 | `1080` | 492 |
| `fps` | `Double` | 否 | `30` | 493 |
| `hdr` | `Bool?` | **是** | `nil` = SDR/Rec.709 | 496 |
| `settingsLocked` | `Bool` | 否 | `false` | 497 |
| `videoTracks` | `[Track]` | 否 | `[Track(.video), Track(.video)]`（index 0 = 最底层 V1） | 499 |
| `audioTracks` | `[Track]` | 否 | `[Track(.audio), Track(.audio)]`（index 0 = 最上层 A1） | 501 |
| `clips` | `[Clip]` | 否 | `[]` | 502 |
| `assets` | `[MediaAsset]` | 否 | `[]` | 503 |
| `exportName` | `String?` | **是** | `nil` | 505 |
| `exportDir` | `String?` | **是** | `nil` | 506 |
| `markers` | `[Marker]?` | **是** | `nil` | 508 |
| `inPoint` | `Double?` | **是** | `nil` | 510 |
| `outPoint` | `Double?` | **是** | `nil` | 511 |
| `magicHistory` | `[MagicHistory.Entry]?` | **是** | `nil` | 513 |
| `captions` | `CaptionTrack?` | **是** | `nil` | 515 |
| `captionFixes` | `[UUID: [CaptionFix]]?` | **是** | `nil` | 517 |
| `folders` | `[MediaFolder]?` | **是** | `nil` | 519 |
| `hiddenMedia` | `[String]?` | **是** | `nil`（相对/绝对路径前缀） | 522 |

**没有任何版本字段，也没有 `init(from:)`** —— 迁移完全靠「可选 + 合成 `decodeIfPresent`」与三个自定义解码类型（`Track`、`ColorGrade`、`CaptionStyle`）。

计算属性/常量（不编码）：

- `isHDR`（489）。
- `static let minClip = 1.0/60.0`（547）。
- `duration`（549，所有 `clip.end` 的 max）；`size`（550）；`aspect`（551）。
- `snapFrame(_ t:) -> Double`（553）：`(t*fps).rounded()/fps`。
- `asset(_:)`（555）、`clip(_:)`（560）、`track(_:)`（562）、`isLocked(_:)`（565）、`unlocked(_:)`（568）、`isAudible(_:)`（575）、`index(of:)`（579）、`tracks(_:)`（581）、`trackIndex(_:kind:)`（583）、`name(of:)`（587）、`linked(_:)`（598）、`sourceLimit(_:)`（604）、`markerList`（610，按时间排序）、`playRange`（614）、`cropped(to:)`（623）、`snapTargets(excluding:)`（637）、`editPoints`（650）、`trimLimits(_:left:excluding:)`（658）、`freeTrack(_:start:duration:)`（679）、`firstFreeVideoSpot(from:duration:)`（689）。

变更方法（都在 `Project` 的扩展里，纯值语义）：

| 方法 | 行 | 语义 |
|---|---|---|
| `addTrack(_:) -> UUID` | 708-713 | 追加轨道，返回 id |
| `removeTrack(_:)` | 715-723 | 删轨道（至少留 1 条）并连带删其片段 |
| `updateTrack(_:_:)` | 725-728 | 用闭包改指定轨道字段 |
| `materializeTokens()` | 731-742 | 占位轨道 id → 真实轨道 |
| `resolveOverlaps(keeping:)` | 745-790 | 覆盖式编辑：下方片段被裁/劈/删；劈开的左右两半重建 link |
| `split(ids:at:) -> Set<UUID>` | 794-817 | 在时间点切分，返回右半 id 集合；`minDur = 0.5/fps`；`linkMap` 保证左右半仍成对 |
| `remove(ids:ripple:)` | 819-828 | 删除，可选 ripple 左移后续片段 |
| `rippleRemove(from:to:tracks:)` | 833-845 | 区间删除并闭合，锁定轨道跳过 |
| `setSpeed(ids:speed:sticky:)` | 850-853 | 速度夹 0.05…100，走 `retime` |
| `setRamp(ids:speed:points:start:end:sticky:)` | 858-865 | 由检查器的四点曲线构造 `SpeedRamp` |
| `retime(ids:sticky:_:)` | 870-907 | 保持素材跨度重算时长，同轨后段顺移；sticky 时联动 |
| `carried(by:) -> [UUID: Clip]` | 913-948 | sticky 边界：被编辑片段尾部移动带走相邻片段（含 link 伙伴） |
| `fits(_:) -> Bool` | 951-962 | 是否无负起点、同轨无重叠 |
| `trimBlockers(_:)` | 966-985 | 找出阻挡的静止片段边缘 |
| `previous(touching:)`/`next(touching:)` | 990-999 | 同轨相接的前/后片段（跳过音频） |
| `transitionSpan(from:into:)` | 1015-1030 | 转场实际占用的时间区间与方向 |
| `makeRoomForTransitions(into:)` | 1035-1055 | FCP 式「腾素材」：裁掉入点前不足的部分并左移 |
| `audioCrossfade(_:)` | 1060-1090 | 由视频转场推导音频交叉淡化 |
| `transitionPlan(_:)` / `transitionPlan(_:previous:next:)` | 1093-1118 | 转场的渲染计划 |
| `gap(on:at:)` | 1124-1130 | 某轨某时刻的空隙 |
| `pullLeft(on:from:by:) -> Double` | 1136-1155 | 左移并从动 link 伙伴；二分找最大可行位移（30 次） |
| `closeAllGaps(on:)` | 1158-1166 | 反复左移直到无缝（上限 500 次） |
| `unlink(ids:)` | 1169-1172 | 断开链接 |
| `fitClips(toMedia:)` | 1176-1192 | 素材变短后裁/删超界片段（二分 40 次求截断点） |
| `sanitize()` | 1194-1211 | **每次 mutate 都调用**：删非法轨道/零长片段、`start≥0`、clamp fades、关键帧 fit；若已无 `captioned == true` 的片段则**清空 `captions` 与 `captionFixes`** |

## 1.25 `Marker`

`Project.swift:525-544`，`Codable, Hashable, Identifiable`。

| 字段 | 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `id` | `UUID` | 否 | `UUID()` | 540 |
| `time` | `Double` | 否 | —（时间线秒） | 541 |
| `name` | `String` | 否 | — | 542 |
| `tint` | `Tint` | 否 | `.yellow` | 543 |

`Marker.Tint`（526-538）：rawValue `white, yellow, green, blue, purple, red`；`hex: UInt32` = `0xEDEDEA / 0xF2B33D / 0x6CC08B / 0x5B9BF0 / 0xB07CF0 / 0xF0503C`（UI 用，不编码）。

## 1.26 `CaptionTrack` / `CaptionStyle`

`Captions.swift:6-9` / `12-40`

`CaptionTrack`：`hidden: Bool = false`（7）、`style: CaptionStyle = CaptionStyle()`（8）。

`CaptionStyle`：

| 字段 | 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `size` | `Double` | 否 | `64`（相对 1080px 短边的字号） | 14 |
| `y` | `Double` | 否 | `0.78`（画幅内位置，字幕中心） | 16 |
| `highlight` | `Bool` | 否 | `true`（正在念的词高亮） | 18 |
| `textColor` | `RGBA` | 否 | `.white` | 19 |
| `highlightColor` | `RGBA` | 否 | `(1,0.84,0.25,1)` | 20 |
| `outline` | `Bool` | 否 | `true` | 22 |
| `outlineColor` | `RGBA` | 否 | `.black` | 23 |

- `static let sizeRange = 28.0...140.0`（25）。
- **自定义解码**（29-39）：逐字段 `decodeIfPresent ?? 默认`，所以老工程缺任一键都能读。
- 无自定义编码。

## 1.27 `CaptionFix` — 按文件记录的逐词修正

`Captions.swift:44-50`

| 字段 | 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `start` | `Double` | 否 | —（该词在**文件中**的起点，作为身份） | 46 |
| `text` | `String` | 否 | —（`""` = 省略该词） | 47 |
| `merged` | `Bool?` | **是** | `nil`（并入前一个词） | 49 |

## 1.28 `CaptionBlock` — 派生值（**不持久化、非 Codable**）

`Captions.swift:53-81`

- `id: String`（66）= `"\(clipID.uuidString)@\(Int(words.first.source * 1000))"`。
- `clipID: UUID`、`assetID: UUID`、`start: Double`、`end: Double`（时间线秒）、`words: [Word]`（67-71）。
- `CaptionBlock.Word`（54-63）：`start`,`end`（时间线秒）、`text`、`source`（文件内起点）、`covers: [Double]`。
- `text`（73）= 词用空格连接；`covered`（76-80）= 覆盖的文件词起点，去重保序。

派生规则在 `CaptionLayout`（155-278）：`maxChars=26`、`maxSeconds=2.6`、`pause=0.5`（157-160）。

## 1.29 `MediaFolder` — 磁盘上的关联文件夹

`MediaFolders.swift:7-64`

| 字段 | 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `id` | `UUID` | 否 | `UUID()` | 8 |
| `path` | `String` | 否 | —（绝对路径） | 9 |
| `relativePath` | `String?` | **是** | `nil`（保存时写） | 11 |
| `bookmark` | `Data?` | **是** | `nil` | 13 |

- `name`（15）= 末段路径；静态方法 `isFolder`（17）、`contains(_:_:)`（23）、`mediaFiles(in:)`（29）、`isMedia(_:)`（51）、`types: [UTType]`（57-63，含 mkv/webm/avi/flv/wmv/mts/m2ts/ts/mxf/ogv/ogg/opus/flac/3gp/mpg/mpeg/vob/f4v）。
- 子文件夹不持久化，由 `MediaTree`（140-209）从文件路径推导。

## 1.30 `Bookmark`

`MediaFolders.swift:66-82`：`make(_ path:) -> Data?`（68，`.minimalBookmark`）、`resolve(_:) -> String?`（73）。

> **不是 security-scoped bookmark**：全仓 `grep securityScoped/withSecurityScope` 零命中。语义是「同一磁盘上改名/移动后还能找回来」，不携带沙箱授权（Editroom 未启用 App Sandbox 的 scoped 路径依赖）。

## 1.31 `MagicHistory.Entry`

`Magic/MagicHistory.swift:6-12`

| 字段 | 类型 | 可选 | 默认 | 行 |
|---|---|---|---|---|
| `text` | `String` | 否 | — | 7 |
| `tab` | `String` | 否 | —（`"claude"` / `"chatgpt"` / `"local"`，见 8 行注释；`SelfTest.swift:949-950` 用 `.chatgpt/.claude/.local`） | 9 |
| `date` | `Date` | 否 | — | 10 |

- `id: String { text }`（11，用文本作身份）。
- `static let limit = 20`（14）；`adding(_:tab:to:)`（17-23）去重、置顶、截断 20。

## 1.32 `Transcript` / `Transcript.Word` — 外部派生数据（被字幕读取，不存工程文件）

`Engine/Transcripts.swift:10-18`：`words: [Word]`、`language: String`；`Word{start,end,text}` 均非可选。

## 1.33 `TimeStyle` / `Timecode` — 时间显示

`Project.swift:1217-1222` / `1224-1284`

`TimeStyle`（`String, CaseIterable, Identifiable`，**非 Codable**）：rawValue `"timecode"`、`"simple"`；`static let key = "timeStyle"`（1220，存 UserDefaults）；`static var current`（1221，缺省 `.timecode`）。

`Timecode`（枚举命名空间，无实例）：

- `string(_ t: Double, fps: Double) -> String`（1226-1228）：`simple` → `simple(t)`，否则 `full(t, fps:)`。
- `simple`（1231-1236）：百分秒取整 → `"0:05.50"`，有小时则 `"1:02:05.50"`。
- `full`（1238-1245）：`f = max(1, Int(fps.rounded()))`，总帧 `Int((t*fps).rounded())` → `"HH:MM:SS:FF"`。
- `parse(_ s:fps:) -> Double?`（1250-1277）：simple 模式下 `0:05.50` 按分:秒解析；否则按 `:;.` 分段（最多 4 段，从右往左 = 帧/秒/分/时），全数字输入按**两两从右取**（`"1000"` = 10 秒）。
- `short(_:)`（1279-1283）：取整到秒的 `m:ss` 或 `h:mm:ss`。

## 1.34 编辑器运行时类型（**不持久化**，但决定状态语义）

| 类型 | 位置 | 要点 |
|---|---|---|
| `Tool` | `EditorModel.swift:7` | `move`, `cut`（非 Codable） |
| `DragPayload` | `EditorModel.swift:9-13` | `.asset(UUID)` / `.solid` / `.text`；`Equatable` |
| `TimelineViewState` | `EditorModel.swift:16-33` | `pps=80`(21)、`scrollX=0`(22)、`scrollY=0`(23)、`rowHeight=62`(24)、`viewWidth=900`(25)、`viewHeight=300`(26)；常量 `minPPS=0.05`、`maxPPS=2400`(18-19)、`rowRange=30...110`(32) |
| `Clock` | `EditorModel.swift:35-44` | 只在帧号变化时发布（`frame = Int((time*fps).rounded())`） |
| `SavedDocument` | `EditorModel.swift:46-49` | **文件根**：`version: Int = 1`、`project: Project` |
| `EditorModel` | `EditorModel.swift:51-…` | `@MainActor ObservableObject`；`project` 是 `@Published private(set)`（53） |
| `SourcePreviewState` | `SourcePreview.swift:7-101` | 主视图器悬浮预览状态；`Current{asset,time,image,note}`（8-14） |
| `Workspace` | `Workspace.swift:8-165` | 多标签；`tabSlots`/`activeTab` 存 UserDefaults（16-17），slot 名用于分离每个标签的恢复文件 |
| `PanelLayout` | `Workspace.swift:169-173` | `libraryWidth=252`、`timelineHeight=360`（不持久化） |
| `MediaPick` / `MediaReveal` / `MediaTree` | `MediaFolders.swift:125-209` | 面板选择/滚动目标/由工程推导的目录树 |
| `KeyCombo` / `ShortcutAction` / `ShortcutStore` | `Shortcuts.swift:5-334` | 见 §1.35 |

## 1.35 App 层持久化类型（UserDefaults，不进工程文件）

- `KeyCombo`（`Shortcuts.swift:5-103`，`Codable, Hashable`）：`key: String`（小写字符或命名键 `space/delete/forwardDelete/left/right/up/down/home/end/return/tab/pageUp/pageDown`，25-28）、`command/shift/option/control: Bool`（默认 false）。显示串在 50-73。
- `ShortcutAction`（106-255）：`String, CaseIterable, Identifiable, Codable`，49 个 case，rawValue 即枚举名（`new`, `open`, `save`, `saveAs`, `importMedia`, `export`, `closeTab`, `previousTab`, `nextTab`, `undo`, `redo`, `playPause`, `stepBack`, `stepForward`, `previousEdit`, `nextEdit`, `goToStart`, `goToEnd`, `loop`, `fullScreenViewer`, `selectTool`, `cutTool`, `split`, `addDissolve`, `detachAudio`, `duplicate`, `freezeFrame`, `reverse`, `copyProperties`, `pasteProperties`, `copyGrade`, `pasteGrade`, `delete`, `rippleDelete`, `rippleTrimStart`, `rippleTrimEnd`, `addText`, `revealInMedia`, `addMarker`, `setIn`, `setOut`, `clearInOut`, `zoomIn`, `zoomOut`, `zoomToFit`, `snapping`, `sticky`, `skimming`, `audioScrubbing`）；`defaults` 在 198-254。
- `ShortcutStore`（258-334）：键 `"shortcuts"`（261），存 `[String: [KeyCombo]]`（`save()` 325-333，空则删除键）。
- `Updates`（`Updates.swift:8-43`）：Sparkle 包装，无自有持久化字段。
- `UpdateDriver`（`UpdateDriver.swift:8-244`）：`SPUUserDriver` 实现，仅 UI。

## 1.36 关键 UserDefaults 键（非工程文件，但影响同一份工程的表现）

| 键 | 位置 | 类型/默认 |
|---|---|---|
| `timeStyle` | `Project.swift:1220` | `"timecode"` / `"simple"` |
| `skimming` | `EditorModel.swift:108` | Bool，默认 true |
| `thumbnails` | `EditorModel.swift:116` | Bool，默认 true |
| `audioScrub` | `EditorModel.swift:122` | Bool，默认 false |
| `stickyEdges` | `EditorModel.swift:145` | Bool，默认 false |
| `loopPlayback` | `EditorModel.swift:161` | Bool，默认 false |
| `autosave` | `EditorModel.swift:707` | Bool，默认 true |
| `tabSlots` / `activeTab` | `Workspace.swift:16-17` | [String] / String |
| `lastSession` / `recoveryFor` | `EditorModel.swift:688` / `710` | String（按 slot 加后缀，685） |
| `shortcuts` | `Shortcuts.swift:261` | `[String: [KeyCombo]]` 的 JSON |

---

# 2. 项目文件格式

## 2.1 容器

```swift
struct SavedDocument: Codable {   // EditorModel.swift:46-49
    var version = 1
    var project: Project
}
```

- 扩展名：`.room`；`.cutplay` 是改名前的旧名（`EditorModel.swift:3033-3034`，`isProjectFile` 两者都认）。
- 文件系统层面是**纯 JSON**：`Save As` 的 `allowedContentTypes = [UTType(filenameExtension: "room") ?? .json]`（`EditorModel.swift:3105`）。

## 2.2 写入（四类写出点，编码器配置不同）

| 场景 | 位置 | 编码器 |
|---|---|---|
| Save / Save As / 自测保存 | `EditorModel.swift:3118-3119` | `JSONEncoder()` + `[.prettyPrinted, .sortedKeys]`，`Data.write(options: .atomic)` |
| 自动保存到工程文件（Auto-save 开） | `EditorModel.swift:733-737` | 同上；后台队列 `editroom.autosave`（666），成功后回主线程清 dirty |
| 恢复副本（Auto-save 关 / 未命名工程） | `EditorModel.swift:761`、`787`、`817`、`828` | **裸 `JSONEncoder()`**（无 pretty、无排序），`atomic` |
| `--format-check` 生成的 `formats.room` | `FormatCheck.swift:51-53` | 裸 `JSONEncoder()` |

结论：**磁盘上的键集合稳定，但缩进与键顺序不保证**（恢复副本是紧凑单行）。Rust 侧不要依赖格式。

`write(to:)` 的完整顺序（3115-3134）：

1. `commitLive()`（把未提交的拖拽并入一步）；
2. 建编码器（pretty + sortedKeys）；
3. `adoptHeldMedia(projectDir:)`（把暂存在 Editroom 目录里的 Photos 拷贝搬到工程旁，`PromisedMedia.swift:123`）；
4. `var saved = project; saved.stampRelativePaths(projectDir:)`（写相对路径，**内存里的 project 不变**）；
5. 编码 `SavedDocument(project: saved)` 并原子写；
6. 若原本无文件或存在待存副本 → 删恢复副本；`recoveryFor = nil`；`fileURL = url`；`isDirty = false`；`lastSession = url.path`。

## 2.3 读取与迁移

`open(url:)`（`EditorModel.swift:876-887`）：

1. `JSONDecoder().decode(SavedDocument.self, ...)`；
2. `doc.project.resolveMovedMedia(projectDir:)`（相对路径重定位）；
3. `load(_:url:offerLocate:)`（3136-3180）：清空撤销/重做栈、清选择、`playhead = 0`、`media.expect(assets)`，**为老工程补书签**（3153-3154：`bookmark == nil` 的 asset/folder 现补一个），异步 `media.restore` 重新探测并回填 `playablePath`，之后 `syncFolders()`、`offerToLocateMissing()`。

**迁移机制（逐条）**：

| 机制 | 证据 | 效果 |
|---|---|---|
| `SavedDocument.version` 只写不读 | `EditorModel.swift:47` 定义；全仓无 `doc.version` 读取点 | 当前永远 `1`，不是迁移开关；**不要**用它做分支判断 |
| Optional + 合成 `decodeIfPresent` | `Project.swift:496,505,506,508,510,511,513,515,517,519,522` | 新字段对旧文件天然可选 |
| 三个自定义 `init(from:)` 给「非可选但有默认值」的字段兜底 | `Track`(30-41)、`ColorGrade`(48-65)、`CaptionStyle`(29-39) | 旧文件缺 `solo/locked/gainDB/duckDB`、缺 `lookIntensity/shadowsLevel/...`、缺 `size/y/highlight/...` 时回落到默认 |
| 打开时补齐运行期依赖 | `EditorModel.swift:3153-3154`（书签）、3170-3172（转码副本重建） | 磁盘侧自愈 |
| 打开后 `sanitize()` 的等价约束 | `Project.swift:1194-1211` | 非法轨道/零长片段会被丢弃；无 captioned 片段则清字幕轨 |
| 旧语义回落 | `Clip.reversedFrom`（171）兼容旧版「反转副本」；`LevelsAdjust.midtoneRange` 注释 351-352；`ZoomMove.from` 注释 16；`ColorGrade` 退休 look `"Faded"`（138-140） | 老工程仍显示原样 |

回归证据：`SelfTest.swift:2385-2387` 把 `markers` 键整个删掉后仍能解码成功；`SelfTest.swift:955-956` 断言 `Project()` 编解码后 `magicHistory == nil`。

## 2.4 JSON 形态要点（决定 Rust 侧 serde 写法）

1. **键名 = 属性名**，含缩写：`gainDB`、`duckDB`、`fps`、`hdr`、`xMove`、`yMove`、`p1..p4`、`inFrom`…**注意 `gainDB`/`duckDB` 不是 `gain_db` 的 camelCase**（camelCase 会得到 `gainDb`/`duckDb`）。
2. **nil 即缺键**：Optional 属性用 `encodeIfPresent`，不会出现 `null`。
3. **`Data` → base64 字符串**（`MediaAsset.bookmark`、`MediaFolder.bookmark`）；源码未设置 `dataEncodingStrategy`，用 `JSONEncoder` 默认 `.base64`。
4. **`Date` → Double**（`MagicHistory.Entry.date`）；默认 `dateEncodingStrategy = .deferredToDate`，即自 2001-01-01 起的秒数，**不是 ISO8601**。
5. **枚举键字典 → 对象**：`HueSaturation.shifts: [Range: Shift]`，`Range: CodingKeyRepresentable`（312）→ `{"reds":{...}}`。
6. **`UUID` 键字典 → 扁平数组**：`captionFixes: [UUID: [CaptionFix]]`，UUID 既不 String/Int 也不 `CodingKeyRepresentable`，Swift 会把「非字符串键字典」编成 `[k1,v1,k2,v2,…]` 数组。**此条由 Swift 语义推断，无源码样本**（见 §7 待确认#2）。
7. **小数**：`Double` 全精度，`0.16` 这类默认值照原样写出；Rust 需用最短往返表示（`serde_json` 默认满足）。
8. 未知键：Swift 合成解码**忽略**未知键 → Rust 侧**不要**加 `deny_unknown_fields`，否则无法读未来版本。

## 2.5 完整示例（按代码推断）

`Save` 用 `[.prettyPrinted, .sortedKeys]`：键按 ASCII 升序、`"key" : value`（冒号两侧各一空格）、2 空格缩进、数组每元素一行。下面示例遵守该格式。

标注：✅ = 字段/取值来自源码默认值或源码样本；🟡 = 由 Swift 编码语义推断（键名与形态确定，值是我构造的示例数据）。

```json
{
  "project" : {
    "assets" : [
      {
        "bookmark" : "Ym9va21hcmsAAAAA…",                       // 🟡 base64 的 Data
        "duration" : 12.5,                                      // 🟡
        "fps" : 29.97002997002997,                              // 🟡
        "hasAudio" : true,                                      // 🟡
        "height" : 1080,                                        // 🟡
        "id" : "5C1B0E4E-6E4E-4B7A-9C21-1F2A3B4C5D6E",          // 🟡 UUID 大写连字符形式
        "kind" : "video",                                       // ✅ MediaKind rawValue (Project.swift:415)
        "name" : "a_main",                                      // 🟡
        "path" : "/Users/me/Movies/shoot/a_main.mp4",           // 🟡 绝对路径
        "relativePath" : "footage/a_main.mp4",                  // ✅ 形态见 SelfTest.swift:832
        "width" : 1920                                          // 🟡
        // playablePath 为 nil → 键不出现（✅ 语义）
      }
    ],
    "audioTracks" : [
      {
        "duckDB" : -12,                                         // ✅ 默认 (Project.swift:26)
        "gainDB" : 0,                                           // ✅ 默认 (19)
        "hidden" : false,                                       // ✅ 默认 (17)
        "id" : "7B2A0A11-1111-4111-8111-111111111111",          // 🟡
        "kind" : "audio",                                       // ✅ rawValue (12)
        "locked" : false,                                       // ✅ 默认 (23)
        "muted" : false,                                        // ✅ 默认 (18)
        "solo" : false                                          // ✅ 默认 (21)
        // duckUnder 为 nil → 键不出现
      },
      { "duckDB" : -12, "gainDB" : 0, "hidden" : false, "id" : "7B2A0A11-2222-4222-8222-222222222222", "kind" : "audio", "locked" : false, "muted" : false, "solo" : false }
    ],
    "clips" : [
      {
        "assetID" : "5C1B0E4E-6E4E-4B7A-9C21-1F2A3B4C5D6E",      // 🟡
        "color" : { "a" : 1, "b" : 0.2, "g" : 0.16, "r" : 0.16 },// ✅ 默认 (Project.swift:160)
        "duration" : 4.5,                                       // 🟡
        "fadeIn" : 0,                                           // ✅ 默认 (154)
        "fadeOut" : 0,                                          // ✅ 默认 (155)
        "gainDB" : 0,                                           // ✅ 默认 (158)
        "grade" : {                                             // 🟡 一个"Warm film"外观 + 调整
          "contrast" : 8,
          "exposure" : 0,
          "highlights" : { "x" : 0, "y" : 0 },
          "highlightsLevel" : 0,
          "look" : "Warm film",                                 // ✅ 名称见 ColorGrade.swift:127
          "lookIntensity" : 1,
          "midtones" : { "x" : 0, "y" : 0 },
          "midtonesLevel" : 0,
          "off" : false,
          "saturation" : -8,
          "shadows" : { "x" : 0, "y" : 0 },
          "shadowsLevel" : 0,
          "temperature" : 18,
          "tint" : 0
        },
        "id" : "A1B2C3D4-0000-4000-8000-000000000001",          // 🟡
        "kind" : "video",                                       // ✅ ClipKind rawValue (Project.swift:45)
        "linkID" : "0F1E2D3C-0000-4000-8000-00000000000A",      // 🟡 与下条音频同值（音视频链接）
        "sourceStart" : 0,                                      // ✅ 默认 (152)
        "speed" : 1,                                            // ✅ 默认 (153)
        "start" : 0,                                            // 🟡
        "text" : {                                              // ✅ 恒出现（非可选）
          "bold" : true,
          "color" : { "a" : 1, "b" : 1, "g" : 1, "r" : 1 },
          "fontName" : "Helvetica",
          "size" : 110,
          "string" : "Text",
          "x" : 0.5,
          "y" : 0.5
          // outline / shadow 为 nil → 不出现
        },
        "trackID" : "9C000000-0000-4000-8000-000000000001",     // 🟡 = videoTracks[0].id
        "transform" : {                                         // 🟡
          "scale" : 1.2,
          "x" : 0,
          "y" : 0,
          "zoom" : { "mode" : "in", "p1" : 0, "p2" : 1, "p3" : 4.5, "p4" : 4.5, "smooth" : true }
        }
        // freeze / reversed / reversedFrom / ramp / captioned / mask / greenScreen / dropShadow /
        // hueSaturation / levels / voiceIsolation / transitionIn / fadeInCurve / fadeOutCurve 全为 nil → 不出现
      },
      {
        "assetID" : "5C1B0E4E-6E4E-4B7A-9C21-1F2A3B4C5D6E",      // 🟡 同一素材的音频片段
        "color" : { "a" : 1, "b" : 0.2, "g" : 0.16, "r" : 0.16 },
        "duration" : 4.5,
        "fadeIn" : 0,
        "fadeOut" : 0.5,                                        // 🟡
        "gainDB" : -6,                                          // 🟡
        "id" : "A1B2C3D4-0000-4000-8000-000000000002",
        "kind" : "audio",
        "linkID" : "0F1E2D3C-0000-4000-8000-00000000000A",
        "sourceStart" : 0,
        "speed" : 1,
        "start" : 0,
        "text" : { "bold" : true, "color" : { "a" : 1, "b" : 1, "g" : 1, "r" : 1 }, "fontName" : "Helvetica", "size" : 110, "string" : "Text", "x" : 0.5, "y" : 0.5 },
        "trackID" : "9C000000-0000-4000-8000-0000000000A1"
      },
      {
        "color" : { "a" : 1, "b" : 0.2, "g" : 0.16, "r" : 0.16 },
        "duration" : 2,
        "fadeIn" : 0,
        "fadeOut" : 0,
        "gainDB" : 0,
        "id" : "A1B2C3D4-0000-4000-8000-000000000003",
        "kind" : "text",                                        // ✅ 标题片段
        "sourceStart" : 0,
        "speed" : 1,
        "start" : 4.5,
        "text" : {
          "bold" : true,
          "color" : { "a" : 1, "b" : 1, "g" : 1, "r" : 1 },
          "fontName" : "Helvetica",
          "outline" : { "color" : { "a" : 1, "b" : 0, "g" : 0, "r" : 0 }, "on" : true, "width" : 6 },
          "shadow" : { "blur" : 14, "color" : { "a" : 1, "b" : 0, "g" : 0, "r" : 0 }, "distance" : 5, "on" : true, "opacity" : 0.6 },
          "size" : 110,
          "string" : "Chapter One",
          "x" : 0.5,
          "y" : 0.35
        },
        "trackID" : "9C000000-0000-4000-8000-000000000002"
      }
    ],
    "fps" : 30,                                                 // ✅ 默认 (Project.swift:493)
    "height" : 1080,                                            // ✅ 默认 (492)
    "markers" : [                                               // 🟡 数组元素形态
      { "id" : "3E3E3E3E-0000-4000-8000-000000000001", "name" : "Beat drop", "time" : 1.2, "tint" : "green" }
    ],
    "settingsLocked" : false,                                   // ✅ 默认 (497)
    "videoTracks" : [
      {
        "duckDB" : -12,
        "gainDB" : 0,
        "hidden" : false,
        "id" : "9C000000-0000-4000-8000-000000000001",
        "kind" : "video",
        "locked" : false,
        "muted" : false,
        "solo" : false
      },
      { "duckDB" : -12, "gainDB" : 0, "hidden" : false, "id" : "9C000000-0000-4000-8000-000000000002", "kind" : "video", "locked" : false, "muted" : false, "solo" : false }
    ],
    "width" : 1920                                              // ✅ 默认 (491)
    // 以下为 nil 时整键缺失：captions, captionFixes, exportDir, exportName, folders, hdr,
    // hiddenMedia, inPoint, magicHistory, outPoint
  },
  "version" : 1                                                 // ✅ 默认 (EditorModel.swift:47)
}
```

### 字幕与关联文件夹片段（同样推断）

字幕轨启用时（`Project.captions`、`captionFixes`）：

```json
"captions" : {
  "hidden" : false,
  "style" : {
    "highlight" : true,
    "highlightColor" : { "a" : 1, "b" : 0.25, "g" : 0.84, "r" : 1 },
    "outline" : true,
    "outlineColor" : { "a" : 1, "b" : 0, "g" : 0, "r" : 0 },
    "size" : 64,
    "textColor" : { "a" : 1, "b" : 1, "g" : 1, "r" : 1 },
    "y" : 0.78
  }
},
"captionFixes" : [                                  // 🟡 Swift 对非字符串键字典的数组化编码
  "5C1B0E4E-6E4E-4B7A-9C21-1F2A3B4C5D6E",
  [
    { "start" : 12.34, "text" : "Hello" },
    { "merged" : true, "start" : 12.8, "text" : "" }
  ]
],
"folders" : [
  {
    "bookmark" : "Ym9va21hcms…",
    "id" : "D0D0D0D0-0000-4000-8000-000000000001",
    "path" : "/Users/me/Movies/shoot",
    "relativePath" : "../shoot"
  }
],
"hiddenMedia" : [ "/Users/me/Movies/shoot/old_take.mp4" ]
```

`magicHistory` 示例（`date` 是 2001 参考时间秒数）：

```json
"magicHistory" : [
  { "date" : 786240000.123456, "tab" : "local", "text" : "make a quick cut" }
]
```

---

# 3. 撤销 / 重做

**不是 `NSUndoManager`，是自建快照栈**（全仓无 `UndoManager` 使用；`EditroomApp.swift:268-271` 的菜单直接调 `model.undo()/redo()`）。

## 3.1 数据结构

`EditorModel.swift:182-190`

```swift
private var undoStack: [Project] = []     // 整份 Project 值快照
private var redoStack: [Project] = []
private var redoKnown: [Set<UUID>] = []   // 每步 redo 之前媒体库的 id 集合
private var liveSnapshot: Project?        // 进行中的连续手势的起点
private var liveTimer: Timer?
```

- `Project` 是 `Equatable`（`Project.swift:488`）→ 相等即不入栈。
- `canUndo = !undoStack.isEmpty || liveSnapshot != nil`（939）；`canRedo = !redoStack.isEmpty`（940）。

## 3.2 三种入栈路径

### (a) `mutate(_:)` —— 一次性操作，一步一帧

`EditorModel.swift:945-957`

```
commitLive()            // 先把手势收尾
var p = project
body(&p)                // 页面里的改法
p.sanitize()            // 规范化（Project.swift:1194）
guard p != project else { return }   // 无变化 → 不入栈
undoStack.append(project)            // 存"旧值"
if undoStack.count > 200 { undoStack.removeFirst() }   // 深度上限 200
redoStack.removeAll(); redoKnown.removeAll()
project = p
didChange()
```

**深度上限 200 步**（952），丢最老的一步。

调用方（节选，说明粒度）：`insert`（2095）、`splitAtPlayhead`（2144）、`deleteSelection`（2135）、`addMarker`（1197）、`clearMarkers`（1241）、`updateMarker`（1201）、`freezeFrame`（2460 单步内完成「切分+移位+插入」）、`reverseSelection`（2490/2505）、`pasteProperties`（2563）、`matchSequence`（2969）、`setHDR`（2980）、`setFPS`（2987）、粘贴 Grade（`InspectorView.swift:1073/1076`）、Magic 应用整份编辑计划（`MagicAgent.swift:766`、`MagicPopover.swift:1311`）。

### (b) `live(autoCommit:_:)` —— 连续拖拽/滑杆，合并成一步

`EditorModel.swift:975-996`

```
var p = project; body(&p)
guard p != project else { return }
if liveSnapshot == nil { liveSnapshot = project }   // 首次记起点
project = p
isDirty = true; setNeedsRebuild()
if autoCommit { liveTimer = Timer(0.8s) { commitLive() } }   // 停顿 0.8s 自动收尾
```

- `commitLive()`（1008-1018）：`liveSnapshot` 非 nil 且与当前不同 → `undoStack.append(snapshot)`，清 redo。
- `discardLive()`（999-1006）：`project = snapshot`，不入栈（如 Escape 取消）。
- UI 的两种用法：
  - 显式收尾：`live(autoCommit: false)` + 结束/失焦时 `commitLive()`（`TimelineCanvas.swift:677/694/713`、`InspectorView.swift:437/450/699/710/…`，`onEditing: { if !$0 { model.commitLive() } }` 多处）。
  - 自动收尾：`live { … }`（如轨道增益拖动 `TimelinePanel.swift:611`、标记改名 `renameMarker`（1216-1221）、`setRangeEdgeLive`（1223））。
- 因此**一次拖拽 = 1 步**；同一控件上停顿 >0.8 s 再拖 = 2 步。

### (c) `amendLastStep(_:)` —— 并入上一步

`EditorModel.swift:961-972`：栈非空时**不 push**，只改当前 `project` 并清 redo；栈空则退化成 `mutate`。用于 Magic 在刚做完的切分上补字幕，让一次 Undo 同时撤回两者（回归 `SelfTest.swift:1103-1114`）。

## 3.3 undo / redo 的非对称规则

`undo()`（1020-1035）：

1. `commitLive()`；2. `prev = undoStack.popLast()`；3. `redoStack.append(project)`、`redoKnown.append(prev.assets.id 集合)`；
4. **媒体库不被撤销**：`prev.assets = restoring(prev.assets, into: project.assets)`（1026；1048-1052 实现：旧列表按 id 取"现在版本"，现在多出来的条目追加在后）；
5. 例外：`droppedFromDisk` 里的条目若该步片段未使用则丢弃（1029）；
6. **关联文件夹合并**：`keepFolders`（1038-1045）取两版并集 + `hiddenMedia` 并集 + `pruneFolders`；
7. **Magic 历史不撤销**：`prev.magicHistory = project.magicHistory`（1032）。

`redo()`（1054-1066）：对称——把当前压入 undoStack，取 `redoKnown` 里「该步删掉、现在没有」的 asset id 集合，把 `next.assets` 过滤成 `project.assets` 去掉这些 id；文件夹/历史同样以当前为准。

清栈时机：`load(_:url:)`（3141-3143，打开/关工程）、`relink`（3219-3221，因为旧快照里的路径已失效）。

## 3.4 粒度的实际语义（重写时必须一致）

| 用户动作 | 入栈次数 | 证据 |
|---|---|---|
| 菜单/快捷键命令（切分、删除、波纹删除、反转、定格、粘贴属性） | 1 | `mutate` 调用点，见 §3.2(a) |
| 拖拽片段位置/裁边/拖转场/拖关键帧 | 1（整个手势） | `live(autoCommit:false)` + 手势结束 `commitLive` |
| 滑杆/数字输入框 | 1（每次停顿/失焦） | `onEditing` 收尾，`live` 默认 0.8 s |
| 轨道增益拖动 | 1 | `TimelinePanel.swift:611-613` |
| 打字（标题文字、标记名、字幕文本） | 每次停顿 1 步 | `renameMarker`（1216）、字幕 `live` + `commitLive`（`EditorModel.swift:2422-2423` 注释） |
| Magic 一次执行 | 1（+`amendLastStep` 并入字幕） | `MagicAgent.swift:766`、`EditorModel.swift:961` |

---

# 4. 时间与坐标系

## 4.1 时间的类型

- **全模型用 `Double` 秒**。没有 `CMTime`、没有帧整数、没有有理数。`CMTime` 只出现在引擎层（如 `FormatCheck.swift:104`、`120`）。
- 时间线绝对时间：`Clip.start`（150）、`Clip.duration`（151）、`Clip.end`（198，计算）、`Marker.time`（541）、`Project.inPoint/outPoint`（510/511）、`CaptionBlock.start/end`（`Captions.swift:69-70`，时间线秒）。
- 素材内时间（源时间）：`Clip.sourceStart`（152）、`SpeedRamp` 的四个点与首尾速度（以源秒计，`SpeedRamp.swift:5-13`）、`CaptionFix.start`（`Captions.swift:46`，文件中起点）、`CaptionBlock.Word.source`（61）。
- 片段内相对时间：`ZoomMove.p1..p4`、`AxisMove.p1..p4`（`ZoomMove.swift:19-22`、`99-102`，"从片段起点算的秒"）。

## 4.2 帧格与吸附

| 名称 | 值/公式 | 位置 |
|---|---|---|
| 最小片段长度 | `1/60` 秒 | `Project.swift:547` |
| 帧吸附 | `snapFrame(t) = (t*fps).rounded()/fps` | `Project.swift:553` |
| 切分最小间隔 | `0.5/fps`（`split`）、`max(minClip, 1/fps)`（裁边） | `791`、`660` |
| 播放范围有效性 | 长度 `>= 1/fps` 才算数 | `618` |
| 标准帧率集合 | `[23.976, 24, 25, 29.97, 30, 50, 59.94, 60, 100, 119.88, 120]`，`standardFPS` 取最近（`fps<=1` 时 30） | `EditorModel.swift:2121-2126` |
| 帧号计数 | `Clock.frame = Int((time*fps).rounded())` | `EditorModel.swift:38-43` |
| 播放头定位 | `playhead = max(0, project.snapFrame(time))` | `EditorModel.swift:1359`（`seek`）、1372（`scrub`） |
| 单帧步进 | `playhead + Double(frames)/fps` | `EditorModel.swift:1431-1433` |
| 跳编辑点 | `project.editPoints`（所有 start/end/标记去重排序），带 `0.5/fps` 容差 | `Project.swift:650-655`；`EditorModel.swift:1435-1443` |

`Timecode.full` 里 `f = max(1, Int(fps.rounded()))`（`Project.swift:1239`）——即 29.97 显示成 30 进制帧号，时间值仍按 29.97 换算（1240）。

## 4.3 像素与刻度换算（时间线）

| 量 | 定义 | 位置 |
|---|---|---|
| `pps`（每秒点数 = 缩放） | 默认 `80`，范围 `0.05…2400`（另受 `minPPS` 约束） | `EditorModel.swift:18-21`、`1545` |
| 时间 → X 像素 | `x = t*pps - scrollX`（由 `setZoom` 的锚点换算反推：`px = playhead*old - scrollX`） | `EditorModel.swift:1564-1566` |
| 内容长度 | `extent = max(30, duration*1.3 + 10)` | `1451` |
| 最小缩放（整段铺满） | `minPPS = max(0.05, viewWidth/extent)` | `1454` |
| 最大横向滚动 | `maxScrollX = max(0, extent*pps - viewWidth)` | `1455` |
| 适配全片 | `pps = (viewWidth-80)/max(duration,1)` | `1573-1576` |
| 行高 | 默认 `62`，范围 `30…110`，取整后应用 | `24`、`32`、`1542` |
| 时间线固定高度常量 | `ruler=26`、`zone=26`、`gap=1`、`divider=9`、`headerWidth=176`、`fixedHeight = zone*2 + divider` | `UI/TimelineLayout.swift:5-9`、`27` |
| 纵向世界/滚动 | `rowsContent`、`rowsVisible`、`rowsAbove`、`rowsWorld`、`min/maxScrollY` | `EditorModel.swift:1457-1496` |

## 4.4 `TimeStyle` 的两种显示格式

- `timecode`（默认）：`"00:00:05:15"` → `HH:MM:SS:FF`，`Timecode.full`（1238-1245）。例：`full(5.5, fps: 30)` = `00:00:05:15`。
- `simple`：`"0:05.50"` → `M:SS.cc`，有小时则 `H:MM:SS.cc`，`Timecode.simple`（1231-1236）。例：`simple(5.5)` = `0:05.50`。
- 输入解析（1250-1277）在两种模式下规则不同：`simple` 下 `0:05.50` 是「分:秒.百分秒」；`timecode` 下冒号/分号/点都当分隔符，从右往左依次是 帧/秒/分/时，纯数字串按两位一组从右切。
- 存储：`UserDefaults["timeStyle"]`，值即 rawValue；设置界面 `SettingsView.swift:130-131` 用它做单选。

---

# 5. 标识与生命周期

## 5.1 ID 类型与生成

| 对象 | id 类型 | 生成 | 位置 |
|---|---|---|---|
| `Project` | **无 id** | —（文件名即身份） | `Project.swift:488-523` |
| `Track` | `UUID` | `var id = UUID()` | `Project.swift:15` |
| `Clip` | `UUID` | `var id = UUID()` | `Project.swift:146` |
| `MediaAsset` | `UUID` | `var id = UUID()` | `Project.swift:418` |
| `Marker` | `UUID` | `var id = UUID()` | `Project.swift:540` |
| `MediaFolder` | `UUID` | `var id = UUID()` | `MediaFolders.swift:8` |
| 链接组 | `UUID`（`Clip.linkID`） | 建片段对时新建一个（`EditorModel.swift:2083`） | `Project.swift:159` |
| 占位轨道 | 固定 `UUID` ×2 | `TrackToken.newVideo/newAudio` | `Project.swift:482-483` |
| `CaptionBlock` | `String` | 计算：`"\(clipID)@\(ms)"` | `Captions.swift:66` |
| `MagicHistory.Entry` | `String` | `= text` | `MagicHistory.swift:11` |
| 标签页 | `String`（slot） | 首标签 `""`，新标签取 `UUID` 前 8 字符 | `Workspace.swift:24`、`72` |

- UUID 一律是 Swift `UUID`（RFC 4122 v4），JSON 里是**大写连字符字符串**（`SelfTest.swift:931` 的样本 `"6F1D8C64-1B2E-4C38-9A6E-0B9C1F6A1B2C"`）。
- id 在编辑过程中稳定：重链接（`relink`）沿用旧 id（`MediaStore.swift:127`、`EditorModel.swift:3195`），重新加载磁盘文件也沿用（`EditorModel.swift:3259-3272`），老工程样本见 `SelfTest.swift:844`、`886`。

## 5.2 媒体引用方式（重要）

三层，按优先级：

1. `path`：**绝对路径**，唯一必填的引用（419）。所有导入都写这里。
2. `relativePath`：保存时算出的相对工程目录路径（422、440-455），用于「整个工程文件夹被移动/复制」后自愈；打开时 `resolveMovedMedia` 用它重定位（460-477）。
3. `bookmark`：**minimal bookmark**（`MediaFolders.swift:68-70`），只解决「同盘改名/移动」，**不是 security-scoped**（全仓无 `withSecurityScope`），也不做沙箱授权；老工程打开时补写（`EditorModel.swift:3153-3154`），解析要求文件存在且不在 `.Trash`（`MediaFolders.swift:79`）。
4. `playablePath`：AVFoundation 读不了时用 ffmpeg 转出的副本路径（424、`MediaStore.swift:142-154`），缓存目录在 `~/Library/Application Support/Editroom/Converted`（`MediaStore.swift:803-808`）；副本丢了会重新转（`EditorModel.swift:3168-3172`）。

**离线/缺失**：文件不存在 → `missingAssets`（`EditorModel.swift:3185-3187`）；运行期离线判定是「runtime 未加载」（`MediaStore.swift:227-229`），刚打开工程时先用 `expect` 掩盖成「加载中」（166-173、`EditorModel.swift:3150`）。缺失时可 `relink`（3192-3224）：换文件保 id，并在同目录按文件名批量补齐其它缺失项。

## 5.3 `PromisedMedia`（Photos / Mail / 部分浏览器）的语义

`PromisedMedia.swift` 全文；核心是「对方承诺稍后写文件」：

- 目标目录：工程已保存 → `<工程目录>/From Photos`；未保存 → `~/Library/Application Support/Editroom/From Photos`（12-21）。
- 先写入暂存目录 `.incoming/<UUID>`，再 `moveItem` 到目标目录，重名自动 `name 2.ext`（`unused`，154-164）。
- 立即为每个预期文件建一个占位 `UUID`（`incomingFiles`，34-40），面板里显示占位；文件到达即导入并替换占位（46-84）。
- 取消：占位删除 + `incomingCancels[drop] += 1`，到达的文件直接删掉（114-120）。
- 超时：600 s 后放弃占位（93-100）。
- 保存时迁移：`adoptHeldMedia(projectDir:)` 把暂存区里的条目搬到工程旁并改写 `path`（123-137，`write(to:)` 与 autosave 都会先调）。
- 清理：`clearUnusedHeldMedia()` 删除工程不再引用的暂存文件（140-151）。
- 这些都不进工程文件（工程里只有普通 `MediaAsset.path`）。

## 5.4 缓存与派生数据位置

全部在 `~/Library/Application Support/Editroom/` 下（应用改名前是 `CutAndPlay`，首次启动搬一次：`EditroomApp.swift:217-233`）：

| 子目录 | 内容 | 命名 | 位置 |
|---|---|---|---|
| `Recovery/` | 未保存工程的 JSON 副本，每标签一份 | `Untitled.room` / `Untitled <slot>.room`；测试进程 `Untitled (test).room` | `EditorModel.swift:674-682` |
| `Waveforms/` | 波形峰值缓存 | `<cacheName>.wave`，magic `"ERWF"`+version=1+peaksPerSecond+count | `MediaStore.swift:665-697` |
| `Converted/` | ffmpeg 转码副本 | ffmpeg 决定 | `MediaStore.swift:803-808` |
| `Reversed/` | 倒放音频 WAV | `<cacheName>.wav` | `Reverser.swift:11-16`、`371-373` |
| `Scrub/` | 快扫帧、缩略条 | `<cacheName>`、`<cacheName>.strip`（plist 编码的 `[Data]`） | `ScrubCache.swift:89-94`、`ScrubStrips.swift:83-93` |
| `Scenes/` | 场景标签 | `<cacheName>-3.json` | `SceneTags.swift:267-276` |
| `Transcripts/` | 逐词转写 | `<cacheName>.json` | `Transcripts.swift:279-286` |
| `Enhanced/` | 声音隔离音轨 | `<cacheName>-v1-voice.wav` / `-rest.wav` | `AudioEnhancer.swift:22-34` |
| `Analysis/` | 媒体分析结果 | `<name>-<hash36>-<kind>-v2.json` | `MediaAnalyzer.swift:45-62` |
| `Notes/` | 媒体笔记 | `<cacheName>.json` | `MediaNotes.swift:16-26` |
| `From Photos/` | 未保存工程的承诺文件暂存 | 原名 | `PromisedMedia.swift:12-16` |

`cacheName(for:)` = 文件名 + FNV-1a(path|size|mtime|inode) 的 36 进制（`Reverser.swift:376-384`）→ 文件一改，缓存自动失效。**这些目录都不属于工程文件，重写时可整体延后。**

## 5.5 标签页与"上次在做什么"

- `Workspace` 用 `tabSlots`（[String]）与 `activeTab` 记住标签顺序与前台（`Workspace.swift:16-17`、`40-44`）。
- 每个标签一个 `slot` 字符串，衍生键 `lastSession.<slot>`、`recoveryFor.<slot>`（`EditorModel.swift:685`）。
- `lastSession` 值为工程绝对路径或字面量 `"untitled"`（688-694）；`recoveryFor` 记录"恢复副本对应哪个工程文件"（710-716）。
- 切后台：`suspend()`（911-921）暂停播放、释放解码器、`commitLive()`；回前台 `resume()`（924-938）重读共享设置并重建。**这些都不写盘。**
- 自动保存节奏：每秒一次定时器，但仅在 `isDirty && liveSnapshot == nil && !needsRestore && !autosaveInFlight && 距上次编辑 > 2 s` 时才写（721-722），编码与写盘在后台队列（731-753）。

---

# 6. Rust 映射建议

## 6.1 逐类型对照

| Swift | 建议 Rust | 说明 |
|---|---|---|
| `Double`（时间/参数） | `f64` | 见 6.2-①|
| `Bool` | `bool` | |
| `String` | `String` | |
| `Int`（width/height/version） | `i64`（或 `u32`，需自定义） | JSON 里是整数 |
| `UUID` | `uuid::Uuid` | serde 默认接受字符串；**输出小写**，Swift 输出大写 → 见 6.2-②|
| `Data` | `Option<String>` + base64 或 `Option<Vec<u8>>`（配 `serde_with::base64`） | 6.2-③ |
| `RGBA` | `struct Rgba { r,g,b,a: f64 }` | 无重命名 |
| `TrackKind` | `enum TrackKind { Video, Audio }` + `#[serde(rename_all="lowercase")]` | |
| `ClipKind` | 同法，5 个 case | `audio` 等原样 |
| `FadeCurve` | `enum FadeCurve { Linear, EaseIn, EaseOut, Smooth }` + `rename_all="camelCase"`（→ `easeIn`） | `label()` 单独函数 |
| `TransitionKind` | `enum { Dissolve, DipToBlack, Wipe }` + 显式 `rename`（`dipToBlack`） | `rename_all="camelCase"` 也给 `dipToBlack` |
| `MediaKind` | 3 case，lowercase | |
| `Marker.Tint` | 6 case，lowercase + 单独 `hex()` | hex 不进文件 |
| `HueSaturation.Range` | 7 case，lowercase + `hue()` | 字典键 |
| `ZoomMove.Mode` | `enum { ZoomIn, InOut, ZoomOut }` + **显式**：`#[serde(rename="in")]`、`inOut`、`#[serde(rename="out")]` | rawValue 不等于枚举名 |
| `TimeStyle` | `enum { Timecode, Simple }`（不序列化，存配置） | |
| `Tool`/`DragPayload`/`MediaPick` | Rust `enum`（不序列化） | |
| `Track` | `struct Track { id: Uuid, kind: TrackKind, hidden: bool, muted: bool, #[serde(rename="gainDB")] gain_db: f64, solo: bool, locked: bool, #[serde(rename="duckUnder")] duck_under: Option<Uuid>, #[serde(rename="duckDB")] duck_db: f64 }` + 全字段 `#[serde(default=…)]` | 6.2-④ |
| `Clip` | `struct Clip`，30 个字段；`text: TextStyle` **必填**；其余 Option + `#[serde(default)]` | 6.2-⑤ |
| `TextStyle` / `TextOutline` / `TextShadow` | 普通结构体，`outline/shadow: Option<…>`，字段级 `#[serde(default=…)]` | 老工程缺键 |
| `ClipMask` | `struct`，`shadow: Option<f64>` | |
| `HueSaturation` | `struct { on: bool, shifts: BTreeMap<Range, Shift> }` | `BTreeMap` + 枚举键 → serde 自动输出对象；Rust 需 `#[serde(with=...)]` 或 `serde_json::Map` 才真按对象序列化（`HashMap<K,V>` 的 K 非字符串时会报错）→ 用 `BTreeMap<String, Shift>` 最稳 |
| `LevelsAdjust` | `struct { on, black, white, midtones: Option<f64> }`，`gamma()` 方法 | |
| `VoiceIsolation` / `ChromaKey` | 普通结构体 | |
| `ClipTransform` | `struct { scale, x, y, zoom: Option<ZoomMove>, #[serde(rename="xMove")] x_move, #[serde(rename="yMove")] y_move }` | |
| `ZoomMove` | `struct { mode: Mode, from: Option<f64>, p1..p4: f64, smooth: bool }` | `from` 为 nil 时**不输出** |
| `AxisMove` | `struct { mode, from: f64, p1..p4: f64, smooth: bool }` | `from` 这里非可选 |
| `SpeedRamp` | `struct { #[serde(rename="inFrom")] in_from, in_to, out_from, out_to, start_speed, end_speed }` | 全部 f64，无 Option |
| `Transition` | `struct { kind: TransitionKind, duration: f64 }` | |
| `ReverseSource` | `struct { #[serde(rename="assetID")] asset_id: Uuid, #[serde(rename="sourceStart")] source_start: f64 }` | |
| `MediaAsset` | `struct { id, path, #[serde(rename="relativePath")] relative_path: Option<String>, #[serde(rename="playablePath")] playable_path: Option<String>, name, kind, duration, width: i64, height: i64, fps: f64, #[serde(rename="hasAudio")] has_audio: bool, bookmark: Option<String> }` | `url()` = `playable_path.or(path)` |
| `Marker` | `struct { id: Uuid, time: f64, name: String, #[serde(default="default_tint")] tint: Tint }` | |
| `CaptionTrack` / `CaptionStyle` | 普通结构体 + `#[serde(default=…)]`（对应自定义 init(from:)） | |
| `CaptionFix` | `struct { start: f64, text: String, merged: Option<bool> }` | |
| `CaptionBlock` / `Word` | Rust 结构体，`#[serde(skip)]` 或干脆不实现 Serialize | 派生数据 |
| `MediaFolder` | `struct { id, path, relative_path: Option<String>, bookmark: Option<String> }` | |
| `MagicHistory::Entry` | `struct { text: String, tab: String, date: f64 }` | `date` 是 2001 参考秒 |
| `Project` | `struct Project { width: i64, height: i64, fps: f64, hdr: Option<bool>, #[serde(rename="settingsLocked")] settings_locked: bool, #[serde(rename="videoTracks")] video_tracks: Vec<Track>, #[serde(rename="audioTracks")] audio_tracks: Vec<Track>, clips: Vec<Clip>, assets: Vec<MediaAsset>, #[serde(rename="exportName")] export_name: Option<String>, #[serde(rename="exportDir")] export_dir: Option<String>, markers: Option<Vec<Marker>>, #[serde(rename="inPoint")] in_point: Option<f64>, #[serde(rename="outPoint")] out_point: Option<f64>, #[serde(rename="magicHistory")] magic_history: Option<Vec<Entry>>, captions: Option<CaptionTrack>, #[serde(rename="captionFixes")] caption_fixes: Option<Vec<(Uuid, Vec<CaptionFix>)>>, folders: Option<Vec<MediaFolder>>, #[serde(rename="hiddenMedia")] hidden_media: Option<Vec<String>> }` | 6.2-⑥ |
| `SavedDocument` | `struct SavedDocument { #[serde(default="one")] version: u32, project: Project }` | `version` 只写不读 |
| `Transcript` / `Word` | 普通结构体（外部缓存） | |
| `KeyCombo` / `ShortcutAction` | 普通结构体 / 枚举（配置层） | |
| `AudioCrossfade` / `TransitionEdge` / `TransitionPlan` / `SourceClock` | 纯计算结构体，不序列化 | |
| `EditorModel` / `TimelineViewState` / `Clock` / `SourcePreviewState` / `Workspace` | 运行期状态，用 `struct` + 方法，不进文件 | |

## 6.2 serde 注意事项（逐条）

**① 时间一律 `f64`，不要引 `Duration`。**
理由：全部字段是 `Double` 秒，`Clip.start` 参与 `(t*fps).rounded()` 这类浮点吸附运算（`Project.swift:553`）。用 `Duration` 会把 `0.5/fps` 这类半帧量化和 `1e-6` 容差比较全部改写。建议 `pub type Seconds = f64;` 保留语义。

**② UUID 大小写。**
Swift 写大写（`6F1D8C64-…`，见 `SelfTest.swift:931`）。`uuid` crate 的 `Display` 输出小写。若要求**字节级**与 Swift 一致（例如与原生版共享工程文件、做 diff），需自定义 `serialize_with` 写大写；否则小写仍可被 Swift 读（Foundation `UUID(uuidString:)` 接受任意大小写）。**读写都能互通，只有文本比对会不同。**

**③ `Data` → base64。**
`bookmark` 字段在 JSON 里是标准 base64 字符串（`JSONEncoder` 默认 `dataEncodingStrategy = .base64`）。Rust 用 `Option<String>` 直接透传即可（不需要解码，因为书签内容 Swift 自己消费）；若要做书签解析，用 `base64` crate 解成 `Vec<u8>` 再调 `CFURLCreateBookmarkDataFromData`（macOS）。

**④ `gainDB` / `duckDB` 必须显式 rename。**
不能用 `#[serde(rename_all="camelCase")]` 一把梭：`gain_db` 的 camelCase 是 `gainDb`，而文件里是 `gainDB`。同类还有 `assetID`（→ `assetId` 错）、`linkID`、`trackID`、`clipID`、`hasAudio`（正确）、`inPoint`、`outPoint`、`exportName`、`exportDir`、`xMove`、`yMove`、`inFrom`、`inTo`、`outFrom`、`outTo`、`startSpeed`、`endSpeed`、`lookIntensity`、`shadowsLevel`、`midtoneRange`…**建议：结构体一律 `#[serde(rename_all="camelCase")]` + 对含 ID/DB 的字段单独 `#[serde(rename=…)]`**，或干脆不用 rename_all，逐字段显式写全（更笨但零风险）。

**⑤ `Clip.text` 是硬约束。**
非可选 → Swift 解码用 `decode`（非 `decodeIfPresent`）。Rust 侧**必须始终输出 `text`**，否则原生版打开会失败。反过来，Rust 侧读完可以不管它（非 text 片段也存着一份默认 TextStyle）。

**⑥ `captionFixes` 的编码形态需要实测确认。**
Swift 对「键不是 String/Int/也不是 CodingKeyRepresentable 的字典」用**数组**编码（`["uuid", [fixes], …]`）。我按此给出 `Option<Vec<(Uuid, Vec<CaptionFix>)>>`。若实测发现是对象（`{"uuid": […]}`），改为 `Option<BTreeMap<Uuid, Vec<CaptionFix>>>`（serde 对 UUID 键的 map 默认就能按字符串 key 序列化）。见 §7#2。

**⑦ 枚举都走外部标签（无标签）。**
所有 Codable enum 都是 `String` rawValue 的**裸字符串**，不是 `{"type":"video"}`。所以：`#[serde(rename_all=…)]` 或逐 case `rename`，并**不要**加 `#[serde(tag=…)]`。带关联值的 `DragPayload`/`MediaPick` 不序列化，可自由用 tag。

**⑧ 可选字段 + 默认值 = 迁移。**
- Rust 读：所有 `Option<T>` 天然缺省 `None`；所有**非**可选但有 Swift 默认的字段要 `#[serde(default = "fn")]`，否则旧工程（缺 `solo`、缺 `lookIntensity`、缺 `size`）读取失败。
- Rust 写：Optional 为 `None` 时**不要**输出 `null`（用 `#[serde(skip_serializing_if = "Option::is_none")]`），与 Swift 的「缺键」保持一致。
- **不要** `#[serde(deny_unknown_fields)]`（Swift 忽略未知键，反之亦然）。

**⑨ 浮点输出。**
`serde_json` 用 ryu，输出最短往返串，与 Foundation 的 `.prettyPrinted` 数字写法基本一致；但**不要**期望文本逐字节相同（缩进、键序、`1` vs `1.0`：Swift 把 `Double(1)` 写成 `1`，serde_json 也写 `1.0` → 会不同）。若要字节级兼容需自定义 Number 序列化。

**⑩ `Dictionary<UUID, …>` 之外的 Map。**
`HueSaturation.shifts` 用 `BTreeMap<String, Shift>` 最稳（键 = rawValue），解析后再换成枚举；否则 `BTreeMap<Range, Shift>` 需要 `serde_json` 支持「非字符串键的 map → 对象」（`serde_json` 对 `Serialize` 的 key 要求是 `Display`/字符串，`Range` 实现 `Serialize` 为字符串即可，但 `HashMap<K,V>` 的 K 必须是 `Eq+Hash` 且序列化为字符串——实测可用，但用 String 键零风险）。

**⑪ 写入前的 `sanitize()`。**
Swift 每次 `mutate` 都跑 `Project.sanitize()`（`Project.swift:1194-1211`）：删非法 `trackID`、删 `duration <= 1e-6`、`start = max(0, start)`、`clampFades()`、关键帧 `fit(length:)`、无 captioned 片段则清字幕。Rust 侧若要有相同行为，**必须在「改完 → 存盘」之间调用同一个规范化函数**，否则会写出 Swift 认为非法的工程。

**⑫ 文件编码器选择。**
写盘用 `serde_json::to_vec_pretty`（或加 `preserve_order` 特性保持结构体顺序）；若要贴近 Swift，则需 key 排序（`BTreeMap`/`serde_json::value::Value` + 自定义 sort），但**不建议**——Swift 自己读不依赖顺序。

## 6.3 建议的最小 Rust 骨架（关键字段）

```rust
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type Seconds = f64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedDocument {
    #[serde(default = "one")]
    pub version: u32,          // Swift 只写不读，EditorModel.swift:47
    pub project: Project,
}
fn one() -> u32 { 1 }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Track {
    pub id: Uuid,
    pub kind: TrackKind,
    #[serde(default)] pub hidden: bool,
    #[serde(default)] pub muted: bool,
    #[serde(rename = "gainDB", default)] pub gain_db: f64,
    #[serde(default)] pub solo: bool,
    #[serde(default)] pub locked: bool,
    #[serde(rename = "duckUnder", default, skip_serializing_if = "Option::is_none")]
    pub duck_under: Option<Uuid>,
    #[serde(rename = "duckDB", default = "duck_db_default")] pub duck_db: f64,
}
fn duck_db_default() -> f64 { -12.0 }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Clip {
    #[serde(default = "Uuid::new_v4")] pub id: Uuid,
    #[serde(rename = "trackID")] pub track_id: Uuid,
    pub kind: ClipKind,
    #[serde(rename = "assetID", default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<Uuid>,
    pub start: Seconds,
    pub duration: Seconds,
    #[serde(rename = "sourceStart", default)] pub source_start: Seconds,
    #[serde(default = "one_f64")] pub speed: f64,
    #[serde(rename = "fadeIn", default)] pub fade_in: Seconds,
    #[serde(rename = "fadeOut", default)] pub fade_out: Seconds,
    #[serde(rename = "fadeInCurve", default)] pub fade_in_curve: Option<FadeCurve>,
    #[serde(rename = "fadeOutCurve", default)] pub fade_out_curve: Option<FadeCurve>,
    #[serde(rename = "gainDB", default)] pub gain_db: f64,
    #[serde(rename = "linkID", default, skip_serializing_if = "Option::is_none")]
    pub link_id: Option<Uuid>,
    #[serde(default = "default_clip_color")] pub color: Rgba,
    #[serde(default)] pub text: TextStyle,          // 必填输出：Swift 用 decode 而非 decodeIfPresent
    #[serde(default, skip_serializing_if = "Option::is_none")] pub grade: Option<ColorGrade>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub transform: Option<ClipTransform>,
    #[serde(rename = "transitionIn", default, skip_serializing_if = "Option::is_none")]
    pub transition_in: Option<Transition>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub freeze: Option<bool>,
    #[serde(rename = "reversedFrom", default, skip_serializing_if = "Option::is_none")]
    pub reversed_from: Option<ReverseSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub reversed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub ramp: Option<SpeedRamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub captioned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub mask: Option<ClipMask>,
    #[serde(rename = "greenScreen", default, skip_serializing_if = "Option::is_none")]
    pub green_screen: Option<ChromaKey>,
    #[serde(rename = "dropShadow", default, skip_serializing_if = "Option::is_none")]
    pub drop_shadow: Option<TextShadow>,
    #[serde(rename = "hueSaturation", default, skip_serializing_if = "Option::is_none")]
    pub hue_saturation: Option<HueSaturation>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub levels: Option<LevelsAdjust>,
    #[serde(rename = "voiceIsolation", default, skip_serializing_if = "Option::is_none")]
    pub voice_isolation: Option<VoiceIsolation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ClipKind { Video, Audio, Image, Solid, Text }
```

（其余类型按 §6.1 表格逐行生成即可；`Project` 的关键点只有「camelCase + 显式 ID/DB 重命名 + 可选默认」。）

---

# 7. 待确认清单

读代码无法 100% 确定、需要一次真实工程文件或运行期样本才能拍死的点：

1. **`SavedDocument.version` 的用途。**
   定义在 `EditorModel.swift:47`，全仓没有任何读取点（只有 `encode` 隐式写入）。当前等价于常量 `1`。是否被外部工具（MCP/导出器/发布脚本）读取无法从这些文件判断。若 Rust 侧要写，**照写 `1`** 最安全。

2. **`captionFixes: [UUID: [CaptionFix]]` 的确切 JSON 形态。**
   Swift 对非 String/Int 且非 `CodingKeyRepresentable` 的字典键用「交替数组」编码。这是语言语义推断，源码里没有样本（`SelfTest` 只做 round-trip）。**需要一份含字幕修正的真实 `.room` 确认是数组还是对象。**（影响 §6.2-⑥ 的 Rust 类型选择。）

3. **`HueSaturation.shifts` 的键形态。**
   依 `Range: CodingKeyRepresentable`（`Project.swift:312`）推断为对象 `{"reds":{...}}`；同样只有 round-trip 测试（`SelfTest.swift:1862`），无 JSON 原文。

4. **`Date` 的编码策略。**
   `MagicHistory.Entry.date` 无自定义策略 → 默认 `deferredToDate`（2001 参考秒的 Double）。若某处设置了 `JSONEncoder.dateEncodingStrategy` 会不同，但三个写出点（`EditorModel.swift:733/761/817/828/3118`、`FormatCheck.swift:51`）都没设置。仍建议用真实文件核对一个 `date` 值。

5. **`Data` 的 base64 变体。**
   默认 `.base64`（带 `=` 填充、标准字母表）。未显式设置，理论上仍是默认；核对一处 `bookmark` 即可。

6. **`.room` 的 Info.plist / UTI 声明。**
   代码只体现扩展名（`EditorModel.swift:3033-3035`、`3105`）。`Info.plist` 不在本次阅读范围，`CFBundleDocumentTypes` 的声明方式（是否声明为 JSON 的 conforms-to）未验证。

7. **`fps` 是否恒在标准集合内。**
   `standardFPS` 只在「匹配片段」「导入」「setFPS」路径上被调用；`Project.fps` 本身是自由 `Double`，`--pps`/MCP 等入口是否可能写入非标准值未穷举（`MCPTools.swift:548` 用了 `standardFPS`）。Rust 侧不要假设 `fps ∈ {23.976,…,120}`。

8. **`hiddenMedia` 的路径语义。**
   存的是绝对路径前缀（`MediaFolders.swift:109-111` 用 `contains` 做前缀比较；`movePaths` 会改写）。工程整体搬迁后 `hiddenMedia` 是否会同步重写：只有 `movePaths`（92-106）在「文件夹被识别为移动」时改，`resolveMovedMedia`（460-477）走的是同一条路，但**没有针对 `hiddenMedia` 的独立重定位测试**。

9. **`exportName` / `exportDir` 的写入时机。**
   只在 `rememberExport` 一类路径写（`EditorModel.swift:1929-1932`，条件是值有变），读回后如何被导出面板使用属于 UI 层；语义「记住上次导出设置」需在 UI 侧确认字段含义（是文件名还是完整路径由 `exportDir` 推断）。

10. **`Project.sanitize()` 是否会改变已存字段而让「保存即变更」。**
    `sanitize()` 在 `mutate` 后跑，`load` 后**不**立即跑（只在 `autosaveNow`/`write` 前缀的 `commitLive` 间接跑）。因此打开一个非规范工程后立刻保存，`isDirty` 可能仍为 false 但内容已被规范化过一次——这一点会影响「读-改-写」循环的幂等性验证，需要在真实工程上跑一次往返比对。

11. **`Clip.text` 在非 text 片段里的取值来源。**
    默认 `TextStyle()`；但 `Clip` 的成员初始化器是否总能给出（含 `freezeFrame` 里 `Clip(trackID:kind:assetID:start:duration:sourceStart:)`，`EditorModel.swift:2467`）已由编译保证。仅需确认：原生工程里是否存在 `text` 键缺失的历史文件（若有，Swift 侧会解码失败，说明从未出现过——可用样本统计确认）。

12. **撤销栈 200 步上限是否包含 `liveSnapshot` 中的那一步。**
    `mutate` 里 `undoStack.count > 200` 才丢（`EditorModel.swift:952`）；`commitLive`（1008-1018）**没有**同样的裁剪。因此连续拖拽产生的步数可短暂超过 200，直到下一次 `mutate` 才裁到 200。Rust 若要 1:1 复刻，需照抄这个不对称。
