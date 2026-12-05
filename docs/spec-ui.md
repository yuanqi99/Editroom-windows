# Editroom 界面层规格（Rust 重写用）

> 抽取范围：`Editroom/UI/*.swift` 全部 17 个文件（含 `Theme.swift`）、`App/Shortcuts.swift`、`UI/ContentView.swift` 内嵌的 `KeyCommands`，以及被界面直接引用的模型常量（`Model/EditorModel.swift` 的 `TimelineViewState`、`Model/Workspace.swift` 的 `PanelLayout`、`Model/Project.swift` 的枚举标签、`Engine/Exporter.swift` 的导出枚举）。设计稿 `design/accent-mock.html`、`design/polish-mock.html`、`design/redesign-mock.html` 仅用于交叉校验间距/圆角/色值，不覆盖源码。
>
> 约定：所有数字取自源码；常量写「常量名 = 值」，字面量写值并给 `文件:行号`。颜色一律以 `Theme.swift` 的 `Palette` 键名引用。
> 单位：逻辑点（pt），与 macOS 1x 点等价；Rust 侧按 1pt = 1.0 单位实现，DPI 由后端缩放。

---

## 0. 源码坐标系与命名对照

| Swift | Rust 建议 | 说明 |
|---|---|---|
| `Theme.p.<key>` | `theme.palette.<key>` | 当前主题调色板（已解析 Auto） |
| `Theme.NS.<key>` | `theme.ns.<key>` | 同一颜色的 AppKit 版本（时间轴画布用） |
| `Theme.<key>` | `theme.<key>` | SwiftUI 版本，`hover`/`stroke` 是 `ink` 加 alpha |
| `Theme.NS.selection` | `theme.selection` | 选中描边；暗色=白，亮色=#1C1C1B |
| `Theme.mono(size, weight)` | `font_mono(size, weight)` | 等宽字体，默认 `.medium` |
| `Theme.label(size=10)` | `font_label(size)` | `.semibold`，小节标题用 |
| `TimelineViewState` | `TimelineView` | pps/scroll/rowHeight 等视图状态 |
| `TimelineLayout` | `TimelineLayout` | 轨道纵向排布（纯计算） |

三个「看起来像尺寸」但语义不同的东西，重写时别混：

- `TimelineLayout.headerWidth = 176`：轨道头列宽（`TimelineLayout.swift:9`）。
- `TimelineLayout.ruler = 26`：标尺高，**同时是画布顶部不可画片段区**的下界（`TimelineLayout.swift:5`）。
- `RangeBarStyle.thickness = 15`：时间轴右侧/下侧那两条滚动+缩放条（`TimelinePanel.swift:200`）。

---

## 1. 窗口与整体布局

### 1.1 结构树（`ContentView.swift:15`–`91`、`ContentView.swift:102`–`130`）

```
WindowRoot (WindowRoot)
└─ NSWindow (titlebar transparent, backgroundColor = Theme.NS.panel)
   ├─ 系统标题栏（toolbarBackground = Theme.panel, .visible）
   │  └─ ToolbarItem(.navigation)
   │     └─ HStack(spacing: 0)  .frame(width: max(560, windowWidth - 104))
   │        ├─ TabStrip                      .padding(.trailing, 14)   [高 28]
   │        ├─ ExportProgressPill             (空队列时不渲染)
   │        ├─ MagicButton                   .padding(.trailing, 8)    [仅 magicEnabled]
   │        └─ PillButton("Export", prominent)                          [高 28]
   │
   └─ ContentView
      ├─ (viewerOnly == true 分支) PreviewView（整窗，无面板）      ContentView.swift:18-20
      └─ VStack(spacing: 0)
         ├─ HStack(spacing: 0)          ← 上半区
         │  ├─ LibraryView              .frame(width: layout.libraryWidth)
         │  ├─ Splitter(vertical: true) [可视 1pt / 命中 9pt]
         │  ├─ PreviewView              (弹性，占满剩余)
         │  ├─ Hairline(vertical: true) [1pt]
         │  └─ InspectorView            .frame(width: 320)
         ├─ Splitter(vertical: false)   [可视 1pt / 命中 9pt]
         └─ TimelinePanel               .frame(height: min(layout.timelineHeight, max(170, geo.height - 240)))
```

叠加层（叠在整窗之上，顺序即 z 序）：

1. `.overlay(alignment: .top) { Hairline(solid: true) }` —— 标题栏下 1pt 线（`ContentView.swift:53`）。
2. `.overlay { WindowDropCatcher(model:) }` —— 全窗拖放捕获层（`ContentView.swift:67`），只在外部拖拽进行中参与 hit test（`WindowDrops.swift:26`–`44`）。
3. `.sheet` → `ExportSheet`。
4. `.alert("Import")` → 导入错误。

### 1.2 分区尺寸表

| 分区 | 尺寸 | 最小 | 最大 | 来源 |
|---|---|---|---|---|
| 窗口初始宽（`WindowRoot.width` 初值） | 1480 | — | — | `ContentView.swift:100`；设计稿 `.win{width:1480px}` 一致 |
| 系统标题栏 / 工具条行 | 由 macOS 定；内容高 28 | — | — | `TabStrip … .frame(height: 28)`，`TabStrip.swift:35` |
| 顶栏工具项容器宽 | `max(560, windowWidth - 104)` | 560 | — | `ContentView.swift:124` |
| 左库 `libraryWidth` | 252（默认） | 190 | 440 | `Workspace.swift:171`；`ContentView.swift:29,34` |
| 左→中分隔条 | 可视 1pt，命中 9pt | — | — | `Theme.swift:471`–`476` |
| 中间预览区 | 弹性（`Spacer` 语义：占满） | — | — | `ContentView.swift:36` |
| 中→右分隔线 `Hairline(vertical)` | 1pt（不可拖） | — | — | `ContentView.swift:37` |
| 右检查器 `InspectorView.width` | 320（固定，不可拖） | 320 | 320 | `InspectorView.swift:6`、`ContentView.swift:39` |
| 上→下分隔条 | 可视 1pt，命中 9pt | — | — | `ContentView.swift:43`–`45` |
| 时间轴 `timelineHeight` | 360（默认） | 170（且不低于 200 的拖拽下限） | `windowHeight - 240` | `Workspace.swift:172`；`ContentView.swift:44,47` |
| 时间轴内工具条 | 高 44 | — | — | `TimelinePanel.swift:63` |
| 轨道头列宽 | 176 | — | — | `TimelineLayout.swift:9` |
| 时间轴标尺高 | 26 | — | — | `TimelineLayout.swift:5` |
| 滚动/缩放条厚度 | 15（手柄 11） | — | — | `TimelinePanel.swift:200`–`201` |
| 播放头视图宽 | 16 | — | — | `TimelineCanvas.swift:14` |
|  skim 线视图宽 | 8 | — | — | `TimelineCanvas.swift:45` |
| 导出表 | 宽 = 284 + 1 + 388 + 20×2(next) + 24×2 | — | — | `ExportSheet.swift:58`–`69`、`ExportSheet.swift:86` |
| 设置窗口 | 600 × 640 | — | — | `SettingsView.swift:53` |
| Magic 弹窗 | 宽 380 | — | — | `MagicPopover.swift:33` |
| Magic 完成提示 | 宽 340 | — | — | `MagicPopover.swift:1063` |
| 标记面板（popover） | 宽 270 | — | — | `TimelineCanvas.swift:2405` |
| 字体列表 popover | 260 × 360 | — | — | `InspectorView.swift:2262` |
| 导出列表 popover | 宽 300 | — | — | `ExportProgress.swift:99` |

### 1.3 分隔条（`Splitter`，`Theme.swift:460`–`502`）

| 项 | 值 |
|---|---|
| 可视厚度 | 1pt（`Rectangle` 宽/高 = 1） |
| 静止色 | `Theme.stroke`（= `ink` @ `strokeAlpha`） |
| 拖拽中色 | `Theme.ink.opacity(0.45)` |
| 命中区 | 垂直条 9pt 宽 / 水平条 9pt 高 |
| 悬停光标 | 垂直条 `NSCursor.resizeLeftRight`，水平条 `NSCursor.resizeUpDown`（push/pop 配对） |
| 拖拽手势 | `DragGesture(minimumDistance: 1, coordinateSpace: .global)` |
| 左库拖拽映射 | `libraryWidth = clamp(globalX - windowFrame.minX, 190, 440)` |
| 时间轴拖拽映射 | `timelineHeight = min(max(200, geo.height - 240), max(170, windowFrame.maxY - globalY))` |
| z 序 | `zIndex(10)`（压在相邻内容之上） |
| Magic 运行中 | `magic.stage != nil` 时完全无响应：不显示光标、不接收点击（`allowsHitTesting(false)`）、已悬停时主动 pop 光标 |
| 动画 | 无（拖拽即时跟手） |

> 检查器 320 是硬编码常量，**没有**分隔条；`ContentView.swift:37` 的 `Hairline(vertical: true)` 只是 1pt 视觉线，不可拖。

### 1.4 面板内 padding / gap 汇总

| 面板 | 内边距 / 间距 | 来源 |
|---|---|---|
| 顶栏工具项 | 内部 `spacing: 0`；TabStrip 右 14；Magic 右 8 | `ContentView.swift:113`–`123` |
| 左库头部 | `leading 16 / trailing 12`，高 44，内部 `spacing 6` | `LibraryView.swift:80`–`101` |
| 左库滚动内容 | `horizontal 12`，`bottom 12`，`VStack spacing 12` | `LibraryView.swift:108`、`183`–`184` |
| 缩略图网格 | `GridItem(.adaptive(minimum: 88), spacing: 8)`，行距 10 | `LibraryView.swift:126` |
| 列表布局 | `VStack(spacing: 3)` | `LibraryView.swift:150` |
| 预览区 | `horizontal 16`、`top 16`；运输栏 `horizontal 16`、高 76 | `PreviewView.swift:141`–`145`、`419`–`420` |
| 检查器头部 | `leading 16 / trailing 13`，高 44，`spacing 9` | `InspectorView.swift:55`–`57` |
| 检查器滚动内容 | `horizontal 16`、`top 4`、`bottom 18`、`VStack spacing 22` | `InspectorView.swift:61`–`72` |
| 检查器小节内部 | `VStack(spacing: 10)`；标题行 `spacing 6` | `InspectorView.swift:1415`–`1416` |
| 时间轴工具条 | `horizontal 12`，高 44，`spacing 8` | `TimelinePanel.swift:40`、`62`–`63` |
| 时间轴主体 | `VStack(spacing: 0)` / `HStack(spacing: 0)`，无内边距 | `TimelinePanel.swift:7`–`27` |
| 轨道头 | `leading 12 / trailing 6`，内部 `spacing 3` | `TimelinePanel.swift:584`、`621`–`622` |
| 导出表 | 外 `horizontal 24`、`top 20`、`bottom 22`；表单项 `spacing 8`；两列 `spacing 20` | `ExportSheet.swift:57`、`67`–`69`、`93` |
| 设置页 | `horizontal 24`、`vertical 16`；分组间距 18 | `SettingsView.swift:158`–`159`、`113` |

### 1.5 全屏预览（`ViewerScreen.swift`）

- 不是 macOS 原生 full screen：直接把窗口 frame 设成 `screen.frame`，隐藏 Dock/菜单栏（`.hideDock, .hideMenuBar`）、隐藏工具栏与三个红绿灯按钮，`animate: false`。
- 追加一个无边框覆盖窗（`cover`），`ignoresMouseEvents = true`，用 even-odd 填充黑色，内圈圆角 **26**（`ViewerScreen.swift:80`），四周 inset **2**。
- 退出时按「标题栏 → 工具栏 → frame」顺序还原（`ViewerScreen.swift:50`–`57`）。
- 触发：`F` / 工具条按钮 / `Esc`（在 viewerOnly 时 Esc 退出而非清选择，`ContentView.swift:188`）。

---

## 2. 共享组件库（`Theme.swift` + 各面板内的通用控件）

Rust 侧建议全部做成通用 widget，下面每个都是多面板复用的。

### 2.1 `IconButton`（`Theme.swift:271`–`300`）

| 项 | 值 |
|---|---|
| 参数 | `symbol`, `active=false`, `size=28`, `help=""`, `nudge=0`, `action` |
| 字形尺寸 | `size * 0.46` |
| 字形颜色 | `active || hovering ? Theme.text : Theme.textDim` |
| 底 | `RoundedRectangle(cornerRadius: 7, .continuous)`，`active → ink@0.10`，`hovering → Theme.hover`，否则透明 |
| 禁用 | `opacity 0.35` |
| 悬停动画 | `.easeOut(0.12)` |
| 用于 | 时间轴工具栏 Zoom to Fit、预览运输栏 loop/全屏、导出列表取消/定位 |

### 2.2 `LineIcon` 自绘图标（11 个，`Theme.swift:304`–`377`）

统一规则：**16 点网格、1.3pt 描边、圆头圆角**（`Glyph` 里 `stroke(style: StrokeStyle(lineWidth: 1.3, lineCap: .round, lineJoin: .round))`，`Theme.swift:389`），绘制时按 `rect/16` 缩放；`Glyph` 给的 frame 是 `size*1.2 × size*1.2`。

| # | 名称（SF Symbols 同名） | 路径要点（16 网格坐标） |
|---|---|---|
| 1 | `cursorarrow` | 折线 (3,2)→(13,8.2)→(8.6,9.1)→(11.1,13.5)→(9.5,14.4)→(7,10)→(3.6,12) 闭合 |
| 2 | `scissors` | 两个椭圆 4.6×4.6 @(1.7,9.7)、(9.7,9.7)；线 (5.6,10.4)→(13,2)、(10.4,10.4)→(3,2) |
| 3 | `square.and.arrow.down` | 箭头 (8,1.5)→(8,10)、(5,7)→(8,10)→(11,7)；托盘 (3,9.5)→(3,12.5) 直角+圆弧到 (13,12.5)→(13,9.5) |
| 4 | `eye` | 上下两条二次贝塞尔（控制点 (8,1)/(8,15)）夹出眼形；瞳孔椭圆 4×4 @(6,6) |
| 5 | `eye.slash` | 同上 + 斜线 (2.5,13.5)→(13.5,2.5) |
| 6 | `lock` | 圆角矩形 10×7.5 @(3,7) 圆角 1.5；锁梁半径 2.8 半圆 @(8,5) |
| 7 | `repeat` | 上：折线+箭头 (2,7)→(2,6)→(4.5,3.5)→(13,3.5) 箭头 (11,1.5)(13,3.5)(11,5.5)；下镜像 (14,9)…(3,12.5) 箭头 (5,14.5)(3,12.5)(5,10.5) |
| 8 | `arrow.left.and.right` | 主线 (1.5,8)→(14.5,8)，两端各一个 V 箭头 |
| 9 | `arrow.up.left.and.arrow.down.right` | 左上 L (2,6)(2,2)(6,2) + 斜线 (2,2)→(6.5,6.5)；右下 L (14,10)(14,14)(10,14) + 斜线 |
| 10 | `arrow.down.right.and.arrow.up.left` | 左上角 (6.5,2.5)(6.5,6.5)(2.5,6.5) + 斜线 (2,2)→(6.5,6.5)；右下角镜像 |
| 11 | `trash` | 盖 (2.5,4.5)→(13.5,4.5)；提手 (6,4.5)(6,3)(10,3)(10,4.5)；桶 (4,4.5)(4.7,13.5)(11.3,13.5)(12,4.5) |

**非 SF 的特殊符号**（`Glyph` 里分流，`Theme.swift:380`–`398`）：

| 名称 | 渲染 | 尺寸 |
|---|---|---|
| `solid` | `SolidIcon`：16:9 圆角框 2.2 + 内填充 | `size*1.15 × size*0.86` |
| `textformat` | `TextFrameIcon`：圆角框 2.2 + 内部「T」（17×13 网格，横杠 5→12@4，竖杠 8.5@4→9.5） | `size*1.15 × size*0.86` |
| 其他 | `Image(systemName:)` SF Symbols | `size` |

> 注意：`textformat` 虽不在 `LineIcon.names` 里，但它是**自绘**的（`TextFrameIcon`），重写时别落到 SF Symbols；而 `trash`、`eye` 等在 names 里，走自绘。

### 2.3 `PillButton`（`ExportSheet.swift:703`–`735`）

| 项 | 值 |
|---|---|
| 字号 | `.system(11.5, .semibold)` |
| 文字色 | prominent → `Theme.onText`；否则 `Theme.text` |
| 水平内边距 | `large ? 18 : 15` |
| 高 | 28 |
| 底 | `Capsule`：prominent → `Theme.text`；`large` → `button`/`buttonHover`；否则 `ink@0.08` / hover `ink@0.14` |
| 描边 | `Capsule` `ink@(prominent ? 0 : 0.05)` |
| 悬停 | prominent 额外 `brightness(-0.06)` |
| 禁用 | `opacity 0.4` |
| 快捷键 | 可选 `KeyboardShortcut`（导出表里用 `.cancelAction` / `.defaultAction`） |
| 使用处 | 顶栏 Export、导出表 Cancel/Export、Magic 弹窗各步骤、设置页若干、MagicNote Undo/Done |

### 2.4 `Hairline`（`Theme.swift:441`–`456`）

- 厚 1pt，`Theme.stroke` 填充。
- `solid: true` 时用 `Hairline.solidColor`：
  - 若 `Theme.p.panel == 0x111111`（即 dark 主题）→ 固定 `#1F1F1F`；
  - 否则 = `panel` 与 `ink` 以 `strokeAlpha * 0.72` 混色（模拟「面板上看到的线色」）。
- 用途：面板间分隔、轨道头行底分隔、导出列表行分隔。

### 2.5 `panelTopLight()`（`Theme.swift:436`–`438`）

面板顶沿 1pt 高光：`Rectangle().fill(ink@0.045)`。仅用于时间轴工具栏（`TimelinePanel.swift:64`）。

### 2.6 `MiniKey`（`TimelinePanel.swift:655`–`675`）

| 项 | 值 |
|---|---|
| 字形 | `Glyph(symbol:, size: 9.5, weight: .semibold)` |
| 尺寸 | 20 × 20 |
| 圆角 | 5（continuous） |
| 底 | on → `Theme.text`；hover → `Theme.hover`；否则 `Theme.field` |
| 字色 | on → `Theme.onText@0.85`；hover → `Theme.text`；否则 `Theme.textDim` |
| 用途 | 轨道头隐藏/锁定、字幕轨 eye |

### 2.7 `LetterToggle`（`TimelinePanel.swift:678`–`701`）

| 项 | 值 |
|---|---|
| 文字 | 单字母（`M` / `S`），`.system(10, .bold)` |
| 尺寸 | 20 × 20，圆角 5 |
| 底 | on → `color`（调用方传 `Theme.text`）；hover → `Theme.hover`；否则 `Theme.field` |
| 字色 | on → `Color.black@0.85`；hover → `Theme.text`；否则 `Theme.textDim` |

### 2.8 `LevelMeter`（`TimelinePanel.swift:706`–`745`）

| 项 | 值 |
|---|---|
| 段高 | `segment = 2` |
| 段间距 | `gap = 1` |
| 段数 | `max(4, Int((height + gap) / (seg + gap)))` |
| 电平映射 | `floor = MeterState.floor = -60.0`（`Engine/Meters.swift:20`）；`lit = span * ((level - floor) / -floor)` 夹取 `0...span` |
| 峰值保持 | `peak - 1` 位置单独点亮，条件 `peak > floor + 0.5` |
| 分段颜色 | `db > -3 → Theme.alert`；`db > -12 → Theme.NS.snap`(#F2C14E)；否则 `Theme.meterLow` |
| 顶段 | 削波灯：`r.clipped ? Theme.alert : Theme.well` |
| 未亮段 | `Theme.well` |
| 轨道头实例 | 宽 6，`padding(.vertical, 8)`，`padding(.leading, 3)`（`TimelinePanel.swift:615`–`618`） |
| 输出表实例 | 左右各宽 4，`spacing 2`，高 24，`horizontal padding 4`（`PreviewView.swift:377`–`383`） |

### 2.9 `ThinSlider`（`InspectorView.swift:1528`–`1572`）

| 项 | 值 |
|---|---|
| 轨道 | `Capsule` 高 **2**，底 `ink@0.12`，已填充段 `Theme.text` |
| 手柄 | 圆 ⌀ **13**，色 `Theme.text`，外圈 `panel` 3pt（负 padding -3 做出包裹描边） |
| 手柄放大 | `dragging || hovering → 1.12` |
| 总高 | 20 |
| 交互 | `DragGesture(minimumDistance: 0)`，首帧回调 `onEditing(true)`，结束 `onEditing(false)`；值 = `(x - knob/2) / travel` 夹 `0...1` |

### 2.10 `MenuField`（`InspectorView.swift:2147`–`2179`）

| 项 | 值 |
|---|---|
| 高 | 默认 28（可传，如转场下拉传 26） |
| 水平内边距 | 11 |
| 圆角 | 8 |
| 底 | hover `Theme.hover`，否则 `Theme.field` |
| 描边 | `ink@0.05` |
| 文本 | `.system(11.5)`，`Theme.text`，`lineLimit(1)`，`truncationMode(.middle)` |
| 右侧 | `chevron.down` `.system(8.5, .bold)`，`Theme.textDim` |
| 可选前缀图标 | `.system(12, .medium)`，`Theme.accent` |

### 2.11 `Segments`（`InspectorView.swift:2108`–`2145`）

| 项 | 值 |
|---|---|
| 外 | `padding(2)`，高 28，圆角 8，底 `Theme.field`，描边 `ink@0.05` |
| 段 | 圆角 6，选中底 `ink@0.14`，hover `Theme.hover` |
| 段文字 | `.system(11, on ? .semibold : .regular)` |
| 实例 | Green Screen 的 Green/Blue（宽 150）、文字 Weight 的 Regular/Bold（宽 150） |

### 2.12 `SectionMenuButton`（⋯，`InspectorView.swift:1477`–`1506`）

- 字形 `ellipsis` `.system(11, .bold)`，旋转 **90°**，尺寸 18 × 16。
- 颜色 hover `Theme.textDim`，否则 `Theme.textFaint`。
- 只在鼠标进入该小节时出现（`opacity(inside ? 1 : 0)`，动画 `0.12`），占位始终保留。
- 菜单项：`Copy <Title>` / `Paste <Title>`（`copyable` 时，各按可用性禁用）→ 分隔 → `Reset`（`resettable`）→ `Remove Effect`（有 `remove` 时）。

### 2.13 `AddEffectButton`（+，`InspectorView.swift:2022`–`2069`）

- 字形 `plus` `.system(11.5, .semibold)`，24 × 24，圆角 7，hover 底 `ink@0.10`。
- 菜单分组顺序：Color → Hue/Saturation → Levels → 分隔（若前面有色阶且后面有 Mask/Green Screen）→ Mask → Green Screen → 分隔（若前面有任意影片类）→ Voice Isolation → 分隔（若有粘贴项）→ 各 `Paste …`。

### 2.14 `CaptionEye`（`InspectorView.swift:3643`–`3663`）

- `eye` / `eye.slash` `.system(10.5, .medium)`，18 × 16。
- on → `Theme.textDim`，off → `Theme.textFaint`；hover 加 `brightness(0.1)`。
- tooltip：`Hide` / `Show`。

### 2.15 其余通用件

| 组件 | 关键数值 | 来源 |
|---|---|---|
| `IconButton` | 见 2.1 | `Theme.swift:271` |
| `ChipLabel`（胶囊下拉） | `padding.horizontal 9`、高 24、`ink@0.07`、文字 `Theme.chip`、`chevron.down` 8×8 bold @0.7 | `MagicPopover.swift:926`–`942` |
| `MenuIcon`（圆形图标按钮） | 24 × 24，圆形底 `ink@0.07`/hover `0.12`，字形 `.system(11,.semibold)`，色 `Theme.chip`/`Theme.text` | `MagicPopover.swift:539`–`553` |
| `PlanNote` | `.system(10.5)`，`Theme.textFaint`，`padding.leading 4` | `MagicPopover.swift:556`–`564` |
| `AppLogo` | 按 `size` 缩放真图标；占位圆角 `size*0.24`，Claude=#D97757/白 `asterisk`，ChatGPT=#F2F2F0/黑 `circle.dashed` | `MagicPopover.swift:244`–`266` |
| `KeyCap`（快捷键帽） | `.system(11.5,.medium)`，`padding.horizontal 7`，`minWidth 24`/`minHeight 22`，圆角 5，底 `Theme.raised`，描边 `ink@0.1` | `SettingsView.swift:583`–`594` |
| `AccentSwitch` | 34 × 20 胶囊，开=`Theme.accent`/关=`Theme.control`，白圆点 `padding(2)`，开=`trailing` 对齐 | `ExportSheet.swift:782`–`803` |
| `SegmentedChoice`（设置页） | 外 `padding 2`、圆角 7、底 `ink@0.06`；段高 22、圆角 5、选中 `ink@0.16` | `SettingsView.swift:261`–`286` |

---

## 3. 调色板（1:1 复刻区，逐字）

### 3.1 `Palette` 的全字段

`struct Palette`（`Theme.swift:62`–`79`）共 **33 个字段**：31 个 `UInt32` 颜色 + 2 个 `Double` alpha。任务书提到的「38 个键」在源码里不存在；准确数量是 31 色 + 2 alpha，下表全列（含 alpha 行），不缺不多。

四套主题静态定义：`dark`（`Theme.swift:82`–`89`）、`grey`（`92`–`99`）、`amber`（`102`–`109`）、`light`（`112`–`119`）。`AppTheme` 有 5 个 case：`auto, dark, grey, amber, light`（`Theme.swift:32`），`auto` 解析为 macOS 当前外观 → `dark` 或 `light`（`Theme.swift:38`–`41`）；**`auto` 没有自己的调色板**。默认主题 = `dark`（`Theme.swift:56`）。

| # | 键 | dark | grey | amber | light | 含义 / 用途 |
|---|---|---|---|---|---|---|
| 1 | `bg` | `0x0A0A0A` | `0x1C1C1C` | `0x100B06` | `0xE3E3E0` | 窗口底、时间轴空白、工具切换键的凹槽 |
| 2 | `panel` | `0x111111` | `0x232323` | `0x18120A` | `0xF4F4F2` | 面板底（库/检查器/工具栏/轨道头/标尺） |
| 3 | `lane` | `0x0D0D0D` | `0x1F1F1F` | `0x130E08` | `0xEAEAE7` | 轨道行底 |
| 4 | `laneAlt` | `0x0A0A0A` | `0x1C1C1C` | `0x100B06` | `0xE3E3E0` | 备用轨道行色（当前代码未用于绘制，保留） |
| 5 | `raised` | `0x1A1A1A` | `0x2D2D2D` | `0x261C10` | `0xFFFFFF` | 抬起的块：`KeyCap` 底、`MentionList` 底、工具键选中底、`MissingFolder` 底 |
| 6 | `field` | `0x181818` | `0x2A2A2A` | `0x22190E` | `0xFFFFFF` | 输入框/下拉/搜索框底；`MiniKey` 默认底 |
| 7 | `ink` | `0xFFFFFF` | `0xFFFFFF` | `0xFFE8CC` | `0x000000` | 所有 chrome 着色的基色（低透明度叠加） |
| 8 | `strokeAlpha` | `0.085` | `0.09` | `0.09` | `0.11` | `Theme.stroke = ink @ 该值`；`Hairline.solidColor` 混色系数 |
| 9 | `hoverAlpha` | `0.07` | `0.07` | `0.075` | `0.055` | `Theme.hover = ink @ 该值` |
| 10 | `text` | `0xF2F2F0` | `0xF2F2F0` | `0xF7E7CF` | `0x1C1C1B` | 主文字、播放按钮底、滑块已填充段 |
| 11 | `textDim` | `0x9A9A96` | `0xA6A6A2` | `0xB39B7C` | `0x5F5F5B` | 次级文字、图标常态色 |
| 12 | `textFaint` | `0x5C5C59` | `0x6F6F6C` | `0x76634C` | `0x98988F` | 三级文字、小节标题、标尺数字 |
| 13 | `onText` | `0x0A0A0A` | `0x1C1C1C` | `0x140E07` | `0xFFFFFF` | 画在 `text` 色填充上的文字（白胶囊按钮） |
| 14 | `accent` | `0xFF4A1C` | `0xFF4A1C` | `0xFFA43A` | `0xF0451A` | 强调色：播放头、选中高亮、进度、焦点描边 |
| 15 | `video` | `0x1E1E1E` | `0x333333` | `0x2E2316` | `0x6A6A67` | 视频片段底（开缩略图） |
| 16 | `audio` | `0x151515` | `0x2A2A2A` | `0x21180D` | `0x73736F` | 音频片段底 |
| 17 | `textClip` | `0x1B1B1B` | `0x303030` | `0x2A1F13` | `0x6A6A67` | 文字片段底；字幕块填充 |
| 18 | `clipStroke` | `0x2C2C2C` | `0x444444` | `0x45341F` | `0x5A5A57` | 片段描边（开缩略图时） |
| 19 | `offline` | `0x5A1F1F` | `0x6A2A2A` | `0x5E2414` | `0x9A3A30` | 素材离线片段底 |
| 20 | `hint` | `0x3E3E3C` | `0x585856` | `0x5A4830` | `0x9E9E99` | 空时间轴/空字幕提示文字 |
| 21 | `well` | `0x262626` | `0x383838` | `0x352816` | `0xD5D5D1` | 电平表未亮段、关闭态开关、安静的大按钮 |
| 22 | `control` | `0x3A3A3A` | `0x4C4C4C` | `0x523F27` | `0xC6C6C1` | 控件描边/关闭态；`AccentSwitch` 关态底 |
| 23 | `button` | `0x242424` | `0x363636` | `0x33261A` | `0xE4E4E1` | 大号次级胶囊按钮底 |
| 24 | `buttonHover` | `0x2E2E2E` | `0x404040` | `0x403021` | `0xDADAD6` | 上者悬停 |
| 25 | `transport` | `0x161616` | `0x2A2A2A` | `0x21190F` | `0xE6E6E3` | 播放按钮背后的环（`PlayButton` 外圈） |
| 26 | `outline` | `0x2C2C2C` | `0x444444` | `0x3E3022` | `0xC4C4BF` | 空预览提示的虚线框 |
| 27 | `meterLow` | `0xD9D9D6` | `0xD9D9D6` | `0xE6D6BD` | `0x8C8C87` | 电平表低段（< -12 dB） |
| 28 | `chip` | `0xC9C9C5` | `0xCFCFCB` | `0xD8C6AA` | `0x3A3A38` | 安静胶囊片的文字（ChipLabel/MenuIcon） |
| 29 | `sheet` | `0x141414` | `0x262626` | `0x1A140C` | `0xF4F4F2` | 导出表背景 |
| 30 | `sheetField` | `0x1E1E1E` | `0x303030` | `0x261D13` | `0xFFFFFF` | 导出表字段底（XML 摘要盒也用） |
| 31 | `sheetFieldHover` | `0x262626` | `0x383838` | `0x30251A` | `0xF8F8F6` | 导出表字段悬停 |
| 32 | `sheetFieldStroke` | `0x2E2E2E` | `0x424242` | `0x3A2D1F` | `0xD3D3CE` | 导出表字段描边 |
| 33 | `sheetLabel` | `0xA8A8A4` | `0xAEAEAA` | `0xB8A182` | `0x5F5F5B` | 导出表标签文字 |

> 校验：`design/polish-mock.html:8` 与 `design/accent-mock.html:4` 的 `:root` 变量与 `dark` 一致（`--bg:#0A0A0A;--panel:#111;--lane:#141414;--raised:#1A1A1A;--stroke:rgba(255,255,255,.085);--text:#F2F2F0;--dim:#9A9A96;--faint:#5C5C59;--yellow:#F2C14E`）；设计稿 `--lane:#141414` 与源码 `0x0D0D0D` **不同**，以源码为准。

### 3.2 派生颜色（不在 Palette 里，必须单列）

| 名称 | 值 | 说明 | 来源 |
|---|---|---|---|
| `Theme.NS.selection` | light → `0x1C1C1B`；其他 → `.white` | 选中片段边缘 | `Theme.swift:137` |
| `Theme.NS.alert` / `Theme.alert` | `0xFF4A1C`（**所有主题相同**） | 「太吵了」的红橙：削波灯、裁剪被阻挡、导出失败文字 | `Theme.swift:148` |
| `Theme.NS.snap` | `0xF2C14E` | 电平表中段黄；遮罩「正方形」吸附描边；设计稿 `--yellow` | `Theme.swift:150` |
| `Theme.hover` | `ink @ hoverAlpha` | 通用悬停底 | `Theme.swift:190` |
| `Theme.stroke` | `ink @ strokeAlpha` | 通用描边 | `Theme.swift:191` |
| `Hairline.solidColor` | dark: `0x1F1F1F`；其他: `panel` 与 `ink` 以 `strokeAlpha*0.72` 混色 | 「实心」1pt 线 | `Theme.swift:447`–`450` |
| `SheetStyle.divider` | `ink @ 0.08` | 导出表竖分隔 | `ExportSheet.swift:13` |
| `SheetStyle.radius` | `8` | 导出表圆角常量 | `ExportSheet.swift:14` |
| 无缩略图的片段色（`clipType`） | video/image `0x3A5A80`；audio `0x2F6A47`；text `0x664675`；solid `0x7A6428` | 「Strip」关闭时的纯色片段（Premiere 式） | `Theme.swift:173`–`180` |
| 导出失败色 | `0xFF7A6B` | 胶囊与失败提示 | `ExportProgress.swift:34`、`ExportSheet.swift:423` |
| 导出完成色 | `0x3DDC97` | 对勾 | `ExportProgress.swift:37` |
| Magic 错误文字 | `0xE5735C` | Connect 失败说明 | `MagicPopover.swift:83`、`SettingsView.swift:655`、`808` |
| Magic 链接色 | `0x8AB4FF` | note 中的 Markdown 链接 tint | `MagicPopover.swift:1029` |
| Claude 品牌色 | `0xD97757` | 无 App 图标时的占位 | `MagicPopover.swift:259` |
| 设置页复选框灰 | `rgb(0.557,0.557,0.541)` | Updates 的 checkbox tint | `SettingsView.swift:872` |
| 片段文字（时间轴） | `NSColor(white: 1, alpha: 0.95)` | 片段名 | `TimelineCanvas.swift:1425` |
| 片段文字阴影 | `black@0.8`，blur 2.5，offset (0,-0.5) | 保证压过波形 | `TimelineCanvas.swift:1429`–`1431` |
| 波形填充（开缩略图） | `rgba(0.80,0.80,0.78,0.7)` | 灰白 | `TimelineCanvas.swift:2319` |
| 波形填充（关缩略图） | `rgba(0.88,0.97,0.90,0.55)` | 淡绿（贴合绿底） | `TimelineCanvas.swift:2320` |
| 渐变轮色相环 | `.red,.yellow,.green,.cyan,.blue,magenta,.red` | 三个调色轮 | `InspectorView.swift:2407` |
| 分级轮六色 | `(1,.35,.29) (1,.82,.29) (.35,.86,.42) (.29,.72,1) (.6,.42,1) (1,.35,.6)` | 片段上的「已调色」小轮 | `TimelineCanvas.swift:2108` |

### 3.3 字号 / 字体常量

| 名称 | 值 | 来源 |
|---|---|---|
| `Theme.label(size:)` | `.system(size: size, weight: .semibold)`，默认 `size = 10` | `Theme.swift:205` |
| `Theme.mono(size, weight:)` | `.system(size:, weight:, design: .monospaced)`，默认 `.medium` | `Theme.swift:210` |
| `MentionField.font` | `NSFont.systemFont(ofSize: 12.5)` | `MentionField.swift:25` |
| `MentionField.mentionFont` | 同上 + `.bold` | `MentionField.swift:26` |
| `TimelineCanvas.labelAttrs` | `.systemFont(ofSize: 10.5, weight: .semibold)` | `TimelineCanvas.swift:1424` |
| `TimelineCanvas.rulerAttrs` | `.monospacedDigitSystemFont(ofSize: 10, weight: .regular)` | `TimelineCanvas.swift:1436` |
| `TimelineCanvas.bubbleAttrs` | `.monospacedDigitSystemFont(ofSize: 10.5, weight: .semibold)`，白 | `TimelineCanvas.swift:1440` |
| `TimelineCanvas.readoutAttrs` | `.monospacedDigitSystemFont(ofSize: 10, weight: .medium)`，白 | `TimelineCanvas.swift:1735` |
| `TimelineCanvas.captionAttrs` | `.systemFont(ofSize: 10.5, weight: .medium)`，白@0.92 | `TimelineCanvas.swift:1725` |
| `TimelineCanvas.markerAttrs` | `.monospacedSystemFont(ofSize: 10, weight: .medium)`，text@0.92 | `TimelineCanvas.swift:1830` |
| `TimelineCanvas.hintAttrs` | `.systemFont(ofSize: 11.5)`，`Theme.NS.hint` | `TimelineCanvas.swift:1730` |
| 时间码（预览） | `Theme.mono(20, .medium)` + `kerning 0.4` | `PreviewView.swift:559`–`560` |
| 时间码（总时长） | `Theme.mono(11.5, .regular)` | `PreviewView.swift:371` |

上下文用到的分散字号（照抄，勿四舍五入）：

- 10 / 10.5 / 11 / 11.5 / 12 / 12.5 / 13 / 14 / 16 / 20 / 22 / 30。
- kerning：`MEDIA` 与检查器小节标题 1.6；`ThemePreview` 无；设置分组 1.4 / 1.5；XML 摘要 1.1；MARKER 1.2。

---

## 4. 顶栏（TabStrip / Export 进度 / Magic）

### 4.1 `TabStrip`（`TabStrip.swift`）

容器：`frame(height: 28)`，`HStack(spacing: 4)`（`TabStrip.swift:20`、`35`）。

| 常量 | 值 |
|---|---|
| `TabStrip.minTab` | 84 |
| `spacing`（tab 之间） | 2 |
| `plusWidth` | 26 |
| `moreWidth` | 124 |
| `TabRow.maxTab` | 190 |

溢出策略（`TabStrip.swift:39`–`51`）：若 `count * (minTab+spacing) + plusWidth > width`，算出可容纳数 `fit = max(1, Int((width - plusWidth - moreWidth - 4) / per))`，优先保留**当前活动 tab** 所在的连续窗口；其余进「N more tabs ⌄」菜单。

| 元素 | 位置/尺寸 | 字体 | 颜色 | 状态/交互 |
|---|---|---|---|---|
| `MoreTabsButton` | 宽 ≥124 自适应，高撑满 28 | 文本 `.system(12.5, .medium)`；`chevron.down` `.system(9, .semibold)` | 文本 `hover ? Theme.text : Theme.textDim`；底 `Capsule` `ink@(hover?0.08:0.04)` | 点击弹 `NSMenu`（项标题 = 项目名 + 未保存时 `" •"`），菜单开在鼠标位置 |
| `TabItem` | 高撑满；`padding.leading 13`，`padding.trailing = closable ? 6 : 13` | `.system(12.5, .medium)`，`lineLimit(1)`，尾部截断 | 文字：`active && !single ? Theme.text : Theme.textDim` | 底 `Capsule`：single→透明；active→`ink@0.13`；hover→`ink@0.06`；否则透明。单击选中；右键菜单 `Close Tab` / `Close Other Tabs`（>1 个 tab 时）；tooltip = 文件路径或标题 |
| 未保存点 | 5 × 5 圆 | — | `active ? Theme.textDim : Theme.textFaint` | `model.showsUnsaved` 时显示 |
| `TabCloseButton` | 16 × 16，`xmark` `.system(8, .bold)` | — | hover `Theme.text`，否则 `Theme.textDim`；hover 底 `Circle` `ink@0.12` | 默认 `opacity 0`/`allowsHitTesting(false)`；显示条件 `closable && (single ? hovering : active || hovering)`；tooltip「Close Tab (⌘W)」 |
| `NewTabButton` | 26 × 26，`plus` `.system(11.5, .medium)` | — | hover `Theme.text`/否则 `Theme.textDim`；底 `Circle ink@(hover?0.08:0)` | tooltip「New Tab (⌘N)」 |

关闭按钮永远占位 → tab 宽度不因悬停变化（注释 `TabStrip.swift:162`）。

### 4.2 `ExportProgressPill`（`ExportProgress.swift:5`–`59`）

队列为空时**不渲染任何东西**（`ExportProgress.swift:11`）。非空时：

| 状态 | 内容 |
|---|---|
| 有任务在跑 | 进度胶囊：外 `Capsule` `ink@0.12` 宽 72 高 **4**；内 `Capsule` `Theme.accent` 宽 `max(4, 72*progress)`；右侧文本 `"45%  ·  0:12 left"`，`Theme.mono(10)`，`Theme.text` |
| 有失败 | `exclamationmark.triangle.fill` + `"Export failed"`（`.system(11.5,.medium)`），图标色 `#FF7A6B` |
| 有完成 | `checkmark.circle.fill` + `"Exported"`，图标色 `#3DDC97` |
| 其他（取消） | `xmark.circle` + `"Cancelled"`，图标 `Theme.textFaint`，文字 `Theme.textDim` |
| 排队数 > 0 | 追加 `"+\(waiting)"`，`Theme.mono(10)`，`Theme.textDim` |

尺寸：`padding.horizontal 11`，高 28，`Capsule` 底 `hover ? Theme.hover : Theme.field`，`padding.trailing 6`（`ExportProgress.swift:47`–`50`、`18`）。点击开 popover（`arrowEdge: .bottom`），同时置 `queue.holdOpen`。

`ExportList`（`ExportProgress.swift:61`–`127`）：宽 300，`Theme.panel` 底；每行 `horizontal 12`、`minHeight 46`、`spacing 10`；图标宽 16；标题 `.system(11.5,.medium)` 中部截断；副标题 `.system(10)` `Theme.textFaint` 最多 2 行；行尾：运行/等待 → `IconButton("xmark", 22, "Cancel")`，完成 → `IconButton("magnifyingglass", 22, "Show in Finder")`；每行下 `Hairline`；有已结束任务时底部 `Button("Clear Finished")`（`.system(11.5,.medium)`，`Theme.textDim`，`padding 12`）。

### 4.3 `MagicButton`（`ContentView.swift:274`–`413`）

结构：`HStack(spacing: 8)` → [状态文字][按钮]。

| 项 | 值 |
|---|---|
| 状态文字 | `.system(11.5)`，`Theme.text.opacity(0.6)`，`monospacedDigit()`，`lineLimit(1)`，`fixedSize()`，超过 **40** 字符截为 39 + `…`（`ContentView.swift:298`）；`transition(.opacity)` + `easeOut(0.2)`；右对齐（向左生长） |
| 按钮高 | 26，`padding.horizontal 11`，`Capsule` |
| 按钮底 | `ink@(hovering ? 0.14 : 0.08)`；描边 `ink@0.05` |
| 字形 | `wand.and.sparkles`（无结果）/ `sparkles`（结果回来但人不在）/ `stop.fill`（悬停停止态，9pt，`Theme.accent`） |
| 文字 | `.system(11.5, .semibold)`，`Theme.text` |
| 忙碌态 | 左侧 `ProgressView` `.controlSize(.small)` `scaleEffect(0.55)`，12 × 12；按钮文字变成 worker 名（`Claude` / `ChatGPT` / `Local`） |
| 悬停停止 | 工作中悬停 → 同一空间淡入 `stop.fill` + `Stop`（`opacity` 交叉） |
| 禁用 | 无媒体且未工作 → `.disabled`；`opacity(hasMedia || working ? 1 : 0.4)` |
| tooltip | 工作中「Stop Magic (esc)」；无媒体「Import some clips first」；否则「Magic: have Claude or ChatGPT edit, or make a quick cut」 |
| 悬停动画 | `.easeOut(0.12)` |
| 弹窗 | `arrowEdge: .bottom`，`presentationBackground(Theme.panel)`；内容 = note（有结果时）或 `MagicPopover` |

### 4.4 顶栏 `Export` 按钮

`PillButton(title: "Export", prominent: true)`，高 28，底 `Theme.text`，文字 `Theme.onText`，tooltip = `Export (\(首个快捷键 display，默认 ⌘E))`（`ContentView.swift:121`–`122`）。

---

## 5. 左库 `LibraryView`（`LibraryView.swift`）

底 `Theme.panel`（`LibraryView.swift:208`）。两种布局：`thumbnails`（默认）/ `list`，存在 `@AppStorage("mediaLayout")`（`LibraryView.swift:10`，`533`–`538`）。

### 5.1 头部（高 44）

| 顺序 | 元素 | 规格 |
|---|---|---|
| 1 | 标题 | 顶层：`Text("MEDIA")`，`Theme.label()`（10/semibold），`kerning 1.6`，`Theme.textDim`；进入文件夹时换成 `MediaTitle` |
| 1' | `MediaTitle` | `chevron.left` `.system(10,.semibold)`，20 × 20，圆角 6，hover 底 `Theme.hover`，`padding.leading -6`；后接 `Text(文件夹名.uppercased())`，`Theme.label()`，kerning 1.6，`Theme.textDim`，中部截断；tooltip `Back to <上级>` / `Back to Media` |
| 2 | 导入进度 | `ProgressView` `.controlSize(.small)` `scaleEffect(0.6)`，14 × 14（`importCount > 0` 时） |
| 3 | 文本按钮 | `AddButton(symbol: "textformat", payload: .text)`，26 × 26，圆角 7，hover 底 `Theme.hover`；单击 = 在播放头加文字；可拖拽（pasteboard `editroom:text`） |
| 4 | 纯色按钮 | `AddButton(symbol: "solid", payload: .solid)`，同上（`editroom:solid`） |
| 5 | 导入按钮 | `IconButton(symbol: "square.and.arrow.down", size: 26, help: "Import Media (⌘I)")` |

头部整体 `contentShape(Rectangle())` + 右键菜单（`panelMenu`，见 5.5）。
tooltip 原文：文本「Text: click to add at the playhead, or drag to the timeline」；纯色「Solid: click to add at the playhead, or drag to the timeline」。

### 5.2 搜索框 `SearchField`（`LibraryView.swift:256`–`289`）

| 项 | 值 |
|---|---|
| 容器 | `padding.horizontal 9`，高 **26**，圆角 7，底 `Theme.field` |
| 焦点描边 | `Theme.text.opacity(focused ? 0.85 : 0)`，1pt |
| 左图标 | 有引号（`"` 或 `“`）时 `text.bubble`，否则 `magnifyingglass`；`.system(10.5,.medium)`；色 `saying ? Theme.text : Theme.textFaint` |
| 输入 | `.system(11.5)`，`Theme.text`，plain；placeholder 顶层「Search」，文件夹内「Search folder」 |
| Esc | 清空并失焦 |
| 清除按钮 | `xmark.circle.fill` `.system(11)`，`Theme.textFaint`，`text` 非空时出现 |
| 点任意处 | 聚焦 |

搜索语义（照抄行为，不必在 Rust 复刻 UI 细节）：`"…"` 内为「台词检索」（转录匹配），其余词匹配文件名与场景标签（`LibraryView.swift:39`–`64`）。

### 5.3 空态

- 无素材且无文件夹且无 incoming：显示搜索框 + `Text("Imported media\nappears here")`，`.system(11.5)`，`Theme.textFaint`，居中，`padding.top 16`（`LibraryView.swift:110`–`116`）。
- 有搜索但无结果：`Nothing says <query>`（查询含引号时）或 `No media matches “<query>”`，`.system(11.5)`，`Theme.textFaint`，居中，`padding.top 8`（`LibraryView.swift:175`）。

### 5.4 条目

`thumbWidth` 随面板宽自适应：`min(104, max(64, 64 + (panelWidth - 252) * 0.21))`（`LibraryView.swift:17`）。

**缩略图布局（`AssetTile`，`LibraryView.swift:541`–`591`）**

| 元素 | 规格 |
|---|---|
| 容器 | `VStack(spacing: 5)`，`padding(3)`，圆角 8；底 `picked ? ink@0.12 : hovering ? Theme.hover : clear` |
| 图 | 16:9，圆角 6；描边 `picked ? ink@0.85 : (selected ? control : clear)`，`picked ? 1.5 : 1` |
| 时长角标 | 右下，`Theme.mono(9.5)`，色 `#F2F2F0`，`padding.horizontal 4`/`vertical 1.5`，圆角 3，底 `black@0.55`，外 `padding 5`；`kind != .image` 时显示 |
| 名称 | `.system(11, .medium)`，`(hovering||selected||picked) ? Theme.text : Theme.textDim`，中部截断，`padding.horizontal 2` |
| 命中位置行（搜索时） | `PlaceLine`：`.system(10.5)`，`Theme.textFaint`，头部截断 |
| 台词行（搜索时） | `SaidLine`：`“before **match** after”`，`.system(10)`，`Theme.textDim`，匹配词加粗 + `Theme.text`，最多 2 行 |

**列表布局（`AssetRow`，`LibraryView.swift:459`–`530`）**

| 元素 | 规格 |
|---|---|
| 容器 | `HStack(spacing: 9)`，`padding(4)`，圆角 7；底同 tile；描边 `picked ? ink@0.18 : (selected ? Theme.control : clear)`，1pt |
| 缩略 | 宽 `thumbWidth`，高 `(thumbWidth*9/16).rounded()`，圆角 5 |
| 名称 | `.system(11.5,.medium)`，中部截断 |
| 副标题 | `Theme.mono(10)`，`Theme.textFaint`；`video→时间`，`audio→时间 + "  ·  Audio"`，`image→"Photo"` |
| tooltip | `name · 时长 · W×H · fps · Audio`（按需拼接，`LibraryView.swift:489`–`496`） |

**缩略图内部（`MediaThumb`，`LibraryView.swift:292`–`365`）**

- 底 `Color.black@0.5`；无帧时占位字形：audio `waveform`（`Theme.textDim`）、image `photo`、video `film`，`.system(compact ? 13 : 20)`。
- 横向移动鼠标（仅 `kind == .video && !offline && duration > 0`）擦洗：显示 1.5pt 白线（`Rectangle` 宽 1.5，`offset(x: scrub - 0.75)`）；同时把整帧送到主查看器（`preview?.hover`）。
- 离线：`black@0.6` 遮罩 + `exclamationmark.triangle.fill`（黄）。

**文件夹**

- `FolderPicture`：圆角矩形底 `ink@0.02`；`folder` 字形 `.system(compact ? 14 : 21, .light)`，`Theme.textDim.opacity(0.8)`；缺失时叠 `black@0.45` + 黄色警告三角。
- `FolderTile`：16:9，圆角 6，选中描边 `ink@0.85` 1.5pt；名称行 `HStack(spacing: 6)`，名称 `.system(11,.medium)`，计数 `Theme.mono(10)` `Theme.textFaint`。
- `FolderRow`：缩略同尺寸，名称 `.system(11.5,.medium)`，副标题 `Theme.mono(10)`（`"Missing"` 或 `"\(n) item(s)"`）。

**incoming 占位**（外部仍在校写入）：`IncomingTile`/`IncomingRow`，`ProgressView` `scaleEffect(0.7/0.6)`，文字 `"Importing…"`（`Theme.textFaint`）。

### 5.5 菜单（`LibraryView.swift:241`–`254`、`430`–`456`、`626`–`665`）

| 菜单 | 项（原文） |
|---|---|
| 面板（头部/空白） | `Add Text`、`Add Solid`、`Import Media…`（⌘I）、分隔、`View as` → `Thumbnails` / `List` |
| 素材 | （离线时）`Locate…` + 分隔；`Add to Timeline`；`Match Sequence to Clip`（非 video 不显示；已匹配则禁用）；`Show in Finder`；`Reload from Disk` / `Reload N Items from Disk`；分隔；`Delete` / `Delete N Items` |
| 文件夹 | （缺失时）`Locate…` + 分隔；`Open`；`Reload Folder from Disk`；`Show in Finder`；分隔；`Delete Folder` / `Delete N Items` |
| incoming | `Cancel Import` / `Cancel N Imports` |

### 5.6 拖入高亮（`LibraryView.swift:216`–`233`）

`dropTargeted || importDropHover` 时覆盖：底部 150pt 高的黑色渐变（`0.92 → 0.7@45% → 0@100%`，自下而上）；内容 `arrow.down.to.line`（`.system(11,.semibold)`）+ `"Add to Media"`（`.system(12,.semibold)`），色 `#F2F2F0`，`padding.bottom 22`；整块外框 `Theme.accent@0.9`，2pt；全部 `allowsHitTesting(false)`。

### 5.7 空白点击

背景 `EmptySpaceClicks`（`LibraryView.swift:838`–`857`）：`mouseDown` 与 `rightMouseDown` 都先清空媒体的三种选择，右键继续冒泡到面板菜单。

---

## 6. 中：预览区（`PreviewView.swift`）

### 6.1 结构

```
VStack(spacing: 0)
├─ GeometryReader (画面)
│   └─ viewer = ZStack(alignment: .topLeading)
│       ├─ PreviewSurfaceView (w × h)
│       ├─ 空时间轴提示 EmptyViewerPrompt
│       ├─ 素材悬停帧 SourceFrame
│       └─ MaskHandles（掩码编辑）
└─ TransportBar (高 76)
```

底：`model.viewerOnly ? Color.black : Theme.bg`（`PreviewView.swift:147`）。

画面尺寸（`PreviewView.swift:125`–`139`）：

- `aspect = project.width / project.height`
- 适屏：`fit = min(geo.width, geo.height * aspect)`；`w = fit`，`h = w / aspect`
- 缩放：`w = project.width * zoom / 屏幕 backingScaleFactor`（100% = 1 画面像素 = 1 屏像素）
- 若 `w <= geo.width + 0.5 && h <= geo.height + 0.5` → 居中 `position`；否则进 `ScrollView([.horizontal, .vertical])`，`scrollIndicators(.visible)`
- 画面外描边：`Rectangle().inset(by: -0.5).stroke(ink@0.05, lineWidth: 1)`（画在画面外，不压画面；`PreviewView.swift:156`）

### 6.2 运输栏 `TransportBar`（`PreviewView.swift:354`–`422`）

`ZStack`，高 76，`padding.horizontal 16`。左侧组与右侧组在同一行，播放键**绝对居中**（第二层 `HStack`）。

| 位置 | 元素 | 规格 |
|---|---|---|
| 左 | 当前时间码 | `Theme.mono(20,.medium)`，`kerning 0.4`，`Theme.text`，`padding.horizontal 7`，高 26，圆角 6，hover/编辑底 `Theme.field`，编辑描边 `text@0.85`；点击变 `TextField`，Return/失焦提交，Esc 取消；tooltip「Click to type a time」 |
| 左 | `/ 总时长` | `Theme.mono(11.5,.regular)`，`Theme.textFaint` |
| 右 | 循环 | `IconButton("repeat", active: model.loop, size: 28, help: "Loop Playback (L)")` |
| 右 | 输出电平 | 左右 `LevelMeter(side:)` 各宽 4，`spacing 2`，高 24，外 `padding.horizontal 4`，tooltip「Output level, left and right」 |
| 右 | 缩放菜单 | 文本 `.system(11.5,.medium)` `Theme.textDim`，`chevron.down` `.system(7.5,.bold)`，`padding.horizontal 8`，高 24，圆角 6，底 `Theme.field`；项：`Fit`、`25%`、`50%`、`100%`、`200%` |
| 右 | 全屏 | `IconButton(symbol: viewerOnly ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right", size: 28)` |
| 中 | 上一剪辑 | `IconButton("backward.end.fill", 32)`，tooltip「Previous Edit (↑ or ⇧←)」 |
| 中 | 上一帧 | `IconButton("backward.frame.fill", 32)`，tooltip「Back One Frame (←)」 |
| 中 | 播放/暂停 | `PlayButton`：`play.fill`/`pause.fill` `.system(17,.bold)`，`Theme.onText`，46 × 46 圆，`padding(5)` + 外圈 `Circle` `Theme.transport` + 描边 `ink@0.05`；hover 底 `Theme.ink`（否则 `Theme.text`）、`scaleEffect 1.05`；`offset(x: playing ? 0 : 1.5)`；tooltip「Play / Pause (Space)」 |
| 中 | 下一帧 | `IconButton("forward.frame.fill", 32)`，tooltip「Forward One Frame (→)」 |
| 中 | 下一剪辑 | `IconButton("forward.end.fill", 32)`，tooltip「Next Edit (↓ or ⇧→)」 |

中组 `spacing 4`，播放键 `padding.horizontal 10`。

### 6.3 空时间轴提示 `EmptyViewerPrompt`（`PreviewView.swift:464`–`520`）

- 只在 `clips.isEmpty && source.current == nil` 时显示，铺满画面。
- 用一个 `Canvas` 画「胶片框 + 下箭头」：坐标系 74 宽等比（`s = width/74`），框 `(1,9,58,40)` 圆角 `5*s`，上下齿孔在 y=17/41、x=9,19,29,39,49；箭头 (66,4)→(66,24) + 箭头头；线宽 1.3 圆头。整体 frame 96 × 70。
- 文案：
  - 有素材：`Drag media from the library to the timeline`（`.system(13,.semibold)`）
  - 无素材：`Drop video, audio or images anywhere`
  - 副行（有素材）：`or double-click it to add it at the playhead`
  - 副行（无素材）：`or press ⌘I to import  ·  MP4, MOV, MKV, WebM, WAV, MP3, JPG, PNG`（`.system(11.5)`，faint）
- 框：`RoundedRectangle(16, .continuous)` 虚线 `1.5pt dash [5,4]`，色 `hovering ? ink@0.3 : outline`；尺寸 `geo.width*0.62 × geo.height*0.58`；`spacing 16`，`padding.horizontal 22`。
- 亮色模式下刻意用 **dark 调色板**（`PreviewView.swift:470`），因为查看器恒为黑。
- 无素材时点击 = 打开导入面板。

### 6.4 素材悬停标签 `SourceFrame`（`PreviewView.swift:425`–`461`）

左上角胶囊：`padding.horizontal 8`，高 24，圆角 6，底 `black@0.65`，`padding 10`。
- 无 `note` 时：素材名 `.system(11.5,.semibold)`
- 时间 `Theme.mono(11.5,.regular)`，色 `note == nil ? 0x9A9A96 : 0xF2F2F0`
- 整体字色 `#F2F2F0`；`allowsHitTesting(false)`
- 修剪时 `note` 为 `"In"` / `"Out"`（`TimelineCanvas.swift:1004`）

### 6.5 画面内拖拽（`PreviewView.swift:175`–`234`）

- 手势：`DragGesture(minimumDistance: 2, coordinateSpace: .named("viewer"))`；只对「选择里唯一的非音频片段」生效。
- 文字片段：归一化 `x/y` 直接加位移，夹 `0...1`。
- 可变换片段：改 `ClipTransform.x/y`；居中吸附阈值 **5pt**（`abs(nx)*w < 5 → 0`）；`tf.fills`（放大并填满）时位移限制在 `±(scale-1)/2`；位移量化到 `1/项目宽(高)`。
- 拖动前若停在 X/Y 动画的起始平台，则编辑 `from`，否则编辑目标值（`PreviewView.swift:194`–`226`）。
- 结束 `model.commitLive()`（一个 undo 步）。

### 6.6 `MaskHandles`（`PreviewView.swift:240`–`352`）

| 元素 | 规格 |
|---|---|
| 轮廓 | `Path` 四角连线；正方形（`abs(hw-hh) < 0.25`）→ 实线 1.5 `Theme.NS.snap`；否则虚线 `[4,3]` 1pt 白@0.9 |
| 边手柄 | 9 × 9 圆角 2，`square ? snap : white`，`shadow(black@0.5, r2)`；命中区 22 × 22 |
| 中心手柄 | 空心圆 11 × 11，白 2pt 描边 |
| 正方形吸附 | 拖边时若与另一维差 < **6pt** 屏幕距离则强制正方（`PreviewView.swift:300`–`313`） |
| 尺寸限制 | `0.02 ... 2.0`（归一化） |

### 6.7 `PreviewSurface`（`PreviewView.swift:7`–`92`）

- 层背景黑，`contentsGravity = .resize`，`minificationFilter = .trilinear`。
- 用 `CADisplayLink` 每帧 `pullFrame()`；帧比例与视图比例差 > **2%** 时丢弃（避免换比例瞬间拉伸）。
- HDR：传输函数为 `ITU_R_2100_HLG` 时开 `wantsExtendedDynamicRangeContent` 并设置 `kIOSurfaceColorSpace`。

---

## 7. 右：检查器 `InspectorView`（`InspectorView.swift`）

固定宽 **320**（`InspectorView.swift:6`），底 `Theme.panel`。整页是「头部（44）+ 可滚动小节流（spacing 22）」。

### 7.1 头部（`InspectorView.swift:29`–`57`）

| 顺序 | 元素 | 规格 |
|---|---|---|
| 1 | 类型图标 | 18 宽容器；纯色片段全部时用 `SolidIcon()` 15 × 11，否则 `Image(systemName: headerSymbol)` `.system(12,.medium)`；色 `Theme.textDim` |
| 2 | 标题 | `.system(13, .semibold)`，`Theme.text`，`lineLimit(1)` |
| 3 | `+`（加效果） | 24 × 24（见 2.13），仅当有可选效果时出现 |
| 4 | `⋯`（片段属性） | `ClipPropertiesMenu`，24 × 24，`ellipsis` `.system(11.5,.bold)` 旋转 90°，hover 底 `ink@0.10`，圆角 7 |

标题与图标的取值（`InspectorView.swift:96`–`119`）：

| 情形 | 标题 | 图标 |
|---|---|---|
| 无选择 + 字幕聚焦/选中 | `Captions` / `Caption` / `N captions` | `captions.bubble` |
| 无选择 | `Sequence` | `rectangle.on.rectangle` |
| 单组选择 | 片段名（`project.name(of:)`） | 按 kind：`film` / `waveform` / `photo` / `textformat` / `square.fill` |
| 多组选择 | `N clips` | `square.stack` |

`ClipPropertiesMenu` 项：`Copy Properties`（禁用条件 `!canCopyProperties`）、`Paste Properties`、分隔、`Reset All`、`Remove All Effects`；tooltip「Clip properties」。

### 7.2 小节骨架 `InspectorSection`（`InspectorView.swift:1383`–`1474`）

| 项 | 值 |
|---|---|
| 容器 | `VStack(alignment: .leading, spacing: 10)`，`clipped()` |
| 标题行 | `HStack(spacing: 6)`，高 16 |
| 折叠箭头 | `chevron.right` `.system(7.5,.bold)`，宽 8，展开时 `rotationEffect(90°)` |
| 标题文本 | `title.uppercased()`，`Theme.label()`（10/semibold），`kerning 1.6`，`fixedSize()` |
| 标题色 | hover `Theme.textDim`，否则 `Theme.textFaint` |
| 折叠标记 | `marked && collapsed` 时 5 × 5 圆点，`Theme.accent` |
| 折叠动画 | `easeOut(0.08)`；内容 `transition(.opacity)` |
| 记忆 | `UserDefaults` 键 `inspector.collapsed.<Title>`，默认值由 `collapsedByDefault` 决定 |
| accessory | 标题右侧（如 Grade 的 eye、Voice Isolation 的 eye）；其后一块透明区域仍可点击折叠 |
| 展开态末尾 | 若没有 menu 但有 action，则显示 `TextLink`（`.system(11.5,.medium)`，hover `Theme.accent`，否则 `Theme.textDim`） |

出现的全部小节（顺序即渲染顺序）：

`Caption`（选中单条字幕）、`Style`、`Frame`、`Frame rate`、`Dynamic range`、`Text`、`Outline`、`Shadow`、`Solid`、`Playback`、`Transform`（片段）/ `Transform`（标题位置）、`Transitions`、`Fade`（或 `Video fade` / `Audio fade`）、`Color`、`Hue/Saturation`、`Levels`、`Mask`、`Green Screen`、`Drop Shadow`、`Voice Isolation`。

### 7.3 逐节元素

#### 7.3.1 `Style`（字幕样式，`InspectorView.swift:137`–`162`）

| 元素 | 控件 | 范围/格式 |
|---|---|---|
| `Size`（图标 `textformat.size`） | ParamRow | `CaptionStyle.sizeRange = 28...140`（`Model/Captions.swift:25`），格式 `Int` |
| `Position`（图标 `arrow.up.and.down`） | ParamRow | `10...95`，显示 `%`，值 = `style.y*100` |
| `Text`（图标 `textformat`） | 颜色行 | `ColorField`，无开关 |
| `Word highlight`（图标 `highlighter`） | 颜色行 + `CaptionEye` | 开关后色块 `dimmedWell` |
| `Outline`（图标 `a.square`） | 颜色行 + `CaptionEye` | 同上 |
| 状态文字 | `Listening for what's said in the captioned clips…`；或 `\(language) speech can't be transcribed on this Mac yet. You can choose the speech language in Settings › General.` | `.system(10.5)`，`Theme.textFaint` / `Theme.textDim` |

颜色行布局（`InspectorView.swift:167`–`186`）：`HStack(spacing: 8)` → 图标 18 宽 → 名称 `.system(11.5)` →（有开关时）eye `padding.leading -4` → `Spacer` → `ColorField`。
`ColorField` 直接用系统 `ColorPicker`（`supportsOpacity: false`，`labelsHidden`，`fixedSize`），关闭态用 `dimmedWell(true)`：`disabled` + 覆盖 `Theme.panel@0.62`（`InspectorView.swift:2298`–`2301`）。

#### 7.3.2 `Frame` / `Frame rate` / `Dynamic range`（序列，`InspectorView.swift:190`–`236`）

| 元素 | 内容 |
|---|---|
| `Frame` → `MenuField` | 标签 = `"\(width) × \(height)"`；预设原文：`4K  3840 × 2160`、`1440p  2560 × 1440`、`1080p  1920 × 1080`、`720p  1280 × 720`、`Vertical  1080 × 1920`、`Vertical 4K  2160 × 3840`、`Square  1080 × 1080`（`InspectorView.swift:190`–`198`） |
| `Frame` → `FrameSizeFields` | 两个等宽输入 + 中间 `×`（`.system(11.5)`，`Theme.textFaint`）；高 28，圆角 8，底 `Theme.field`，逐字符过滤数字；提交时夹 `16...8192` 并**取偶**（`InspectorView.swift:2378`）；↑/↓ ±2（Shift ±20） |
| `Frame rate` | `MenuField` 标签 = `fpsLabel(fps)`；项来自 `EditorModel.frameRates = [23.976, 24, 25, 29.97, 30, 50, 59.94, 60, 100, 119.88, 120]`；`fpsLabel`：整数显示整数，否则 `%.2f`，后缀 `" fps"` |
| `Frame rate` 说明 | 当未锁且无视频素材：`Matches the first video you import.`（`.system(10)`，`Theme.textFaint`） |
| `Dynamic range` | 默认折叠，`marked: p.isHDR`；`MenuField`：`SDR (Rec. 709)` / `HDR (HLG)`；说明文字：HDR → `HDR footage keeps its bright highlights and exports as 10‑bit HEVC.`，SDR → `HDR footage is converted to SDR.`（`.system(10)`，`Theme.textFaint`） |

#### 7.3.3 `Playback`（`InspectorView.swift:279`–`348`）

| 元素 | 规格 |
|---|---|
| `Volume`（`speaker.wave.2`） | ParamRow，范围 `-60...12`，格式 `formatDB`（如 `−18.8 dB`），作用于所有选中音频 |
| `Speed`（`clock.arrow.circlepath`） | ParamRow，值 = `speed*100`，范围 `10...5000`，**对数**，格式 `Int%`；行内右侧：`RampButton`（菱形） |
| 速度斜坡图 `SpeedRampGraph` | 高 **76**，容器 `padding(8)`，圆角 7，底 `Theme.field` |
| `RampButton` | `diamond` / `diamond.fill` `.system(9,.semibold)`，18 × 18，圆角 4；开 → `Theme.accent` + 底 `accent@0.16`；关 → `Theme.textDim` + 底 `ink@0.06`（hover 0.12） |

`SpeedRampGraph` 细节（`InspectorView.swift:2553`–`2937`）：

- 纵向映射对数：`lo = 0.1`，`hi = 10.0`（`InspectorView.swift:2591`）；`y(v) = 6 + (h-12) * (1 - n)`，`n = (ln v - ln lo)/(ln hi - ln lo)`；距 100% 的 `|ln v| < 0.06` 时吸附到 1.0。
- 参考线：100% 虚线 `ink@0.14`，`dash [2,3]`，1pt。
- 曲线：`Theme.text` 1.5pt；曲线下填充 `ink@0.05`；采样 **160** 段；缓动用 `smoothstep u²(3-2u)`，在对数域插值。
- 手柄：圆 10（拖拽中 12），`Theme.text`，外描边 `Theme.field` 2.5pt（负 padding）。
- 命中半径 **10**；两条线（平段/起始段）命中带宽 **8**；坐标端点吸附：`x < 6 → f=0`，`x > w-6 → f=1`。
- 光标：手柄 → `NSCursor.fourWayArrow`（自绘，见 7.11）；线 → `resizeUpDown`；空白 → `arrow`。
- 拖拽方向判定：首次位移 ≥ **4** 才确定轴向；`|dx| >= |dy|` → 水平。
- 底部条：左 `ShapeLabels`（`In` / `In/Out`，`.system(10,.medium)`，选中 `text@1` 否则 `@0.55`，`padding.horizontal 6`，高 15，圆角 3，选中底 `ink@0.14`）；右 `From` + 36 宽输入 + 时长（`Theme.mono(10)`）；底部条外层 `padding(1.5)`，圆角 4，底 `Theme.bg`。
- 拖拽中竖向时在柄旁显示速度百分比：`Theme.mono(10.5)`，横向夹在 `26...(w-26)`，纵向 `p.y < 16 ? +12 : -11`。

#### 7.3.4 `Transform`（片段，`InspectorView.swift:705`–`885`）

默认折叠，`marked: !isIdentity`。

| 行 | 图标 | 范围 | 单位/格式 | 行内按钮 |
|---|---|---|---|---|
| `Scale` | `arrow.up.left.and.arrow.down.right` | `5...1000`，对数，step 1 | `Int%` | `RampButton`（zoom 开关） |
| `X` | `arrow.left.and.right` | `-reach*w ... max(reach*w, 0.001)`，step 1 | 整数像素 | `RampButton`（X 动画） |
| `Y` | `arrow.up.and.down` | 同上（用 h） | 整数像素 | `RampButton`（Y 动画） |

- `ClipTransform.scaleRange = 0.05...10.0`（`Model/Project.swift:412`）。
- 缩放值量化：`((v*10).rounded()/1000)` 再夹到 scaleRange（`InspectorView.swift:735`）。
- `ZoomGraph`：高 76，纵向范围按 `step(for:)`：`[3.0, 5.0]` 中第一个 `scale < 该值*0.97` 的，否则 `scaleRange.upperBound`；下限 `max(0.05, lo<0.99 ? lo*0.85 : 1.0)`；距 1.0 小于 **0.04** 时吸附到 1.0；时间量化为帧 `(t*fps).rounded()/fps`，相邻点至少间隔 `1/fps`。
- 底部条：`In`/`In/Out`/`Out` + `From`（`zoomOut` 时显示 `To`）+ 两个缓动按钮（`EaseGlyph`，`stroke 1.3`，9 × 7 字形装在 20 × 15 内，选中底 `ink@0.14`）；tooltip「Smooth: eases into and out of each move」/「Linear: moves at an even pace」。
- `AxisGraph`：同构；纵向是位置（`-reach...+reach`），中线虚线在 0；`From` 输入宽 **38**；格式整数像素。

#### 7.3.5 `Transitions`（`InspectorView.swift:897`–`984`）

默认折叠，`marked` = 有任一转场。

| 行 | 内容 |
|---|---|
| `In` | 图标 `arrow.right.to.line`，`.system(11,.medium)`，`Theme.textDim`，宽 18；标签 `In`（`.system(11.5)`，`Theme.text`，宽 52 左对齐）；`MenuField(height: 26)`：`None` + 分隔 + `Dissolve` / `Dip to Black` / `Wipe` |
| `Out` | 图标 `arrow.right.to.line.compact`，其余同上 |
| `Length`（有转场时） | ParamRow，图标 `timer`，范围 `0.1...5`，格式 `%.2fs` |
| 提示 | `N of these are shorter: no more media beyond the cut.`（`.system(10)`，`Theme.textFaint`，`padding.leading 26`）；单选时：`Shortened to %.2fs: no more media beyond the cut.` 或 `Needs media beyond the cut to blend; try Dip to Black.` |
| 多选且互不相接 | `None of these clips meet another on their track.` |

行高 28（`InspectorView.swift:947`）。

#### 7.3.6 `Fade` / `Video fade` / `Audio fade`（`InspectorView.swift:986`–`1029`）

默认折叠，`marked` = 有淡入或淡出。

| 元素 | 规格 |
|---|---|
| `Fade In` | 图标 = `RowIconView(.fadeIn)`（`arrow.right` 9pt + 前一条 1.5 × 10 胶囊）；范围 `0...maxFade`，`maxFade = max(0.1, min(duration, 10))`，格式 `%.2fs`；行尾 `CurveMenu` |
| `Fade Out` | 图标 = `RowIconView(.fadeOut)`（胶囊后接箭头）；同上；行尾 `CurveMenu` |
| `CurveMenu` | 48 × 26，圆角 7，底 hover `Theme.hover` / 否则 `Theme.field`；内含 `CurveGlyph` 20 × 12 + `chevron.down` `.system(7.5,.bold)`；原生菜单每项带 22 × 13 曲线缩略图 + 名称，当前项打勾 |

曲线名称（`Model/Project.swift:89`–`96`）：`Linear`、`Exponential`（= easeIn，`x³`）、`Logarithmic`（= easeOut，`1-(1-x)³`）、`S-Curve`（= smooth，`x²(3-2x)`）。

#### 7.3.7 `Color`（`InspectorView.swift:1031`–`1129`）

| 元素 | 规格 |
|---|---|
| 三色轮 | `Shadows` / `Midtones` / `Highlights`，每个 `ColorWheel`：直径 **78**，环 3pt 角向渐变（hover/拖拽时 opacity 0.95，否则 0.6），十字参考线 `ink@0.10`，手柄圆 11（拖拽 13），活动色 `Theme.accent` 否则白；拖拽归一化半径夹 1，死区 **0.06** 归零；双击复位 |
| 色轮下 `LevelLine` | 宽 **66**，高 14；轨道 `ink@0.14` 1pt，中点刻度 `ink@0.3` 1 × 6，填充 `text@0.75` 2pt，手柄 8 圆（hover/拖拽 1.2×）；值域 `-100...100` 取整，`|v| < 3` 归零；双击归零 |
| 色轮名 | `.system(11.5)`，`active || level != 0 ? Theme.text : Theme.textDim`；右侧亮度值 `Theme.mono(10.5)`，`Theme.textDim`，固定宽 **27** |
| `Exposure`（`sun.max`） | `-2...2`，`%+.2f` |
| `Contrast`（`circle.lefthalf.filled`） | `-50...50`，整数 |
| `Saturate`（`drop`） | `-100...100`，整数 |
| `Temp`（`thermometer.medium`） | `-50...50`，整数 |
| `Tint`（`eyedropper`） | `-50...50`，整数 |
| `Look` | 图标 `camera.filters`；标签 `Look` 宽 52；`MenuField(height: 26)`：`None` → 分隔 → 8 个内置 Look → 分隔 → `Load .cube…` |
| `Intensity`（`circle.dotted`） | 仅当有 Look；`0...100`，`Int%` |

内置 Look 名称（`Model/ColorGrade.swift:126`–`135`，菜单按此顺序）：`Warm film`、`Golden hour`、`Film print`、`Teal and orange`、`Pastel`、`Bleach bypass`、`Mono`、`Cool night`。

#### 7.3.8 `Text` / `Outline` / `Shadow`（标题，`InspectorView.swift:1143`–`1243`）

| 元素 | 规格 |
|---|---|
| 文本框 | `TextEditor`，高 **68**，`padding(6)`，圆角 8，底 `Theme.field`，焦点描边 `text@0.85` |
| `Font` | 图标 `textformat`，宽 52 标签，`FontPicker(width 150)`：高 28、圆角 8、`padding.horizontal 11`，`chevron.down` 8.5 bold；popover 内 `FontList` 260 × 360：搜索高 34、`Hairline`、行高 28、行内字体预览 `.custom(family, size: 14)`，选中项 `checkmark` `.system(10,.bold)` `Theme.accent`；空态 `No fonts match` |
| `Weight` | `Segments(["Regular","Bold"])`，宽 150 |
| `Size`（`textformat.size`） | `12...600`，对数，整数 |
| `Color` | 颜色行 `paintpalette` |
| `Outline` 小节 | 默认折叠；`Color` + `Width`（`lineweight`，`1...40`）；eye 控制开关；关闭时 Width `opacity 0.5` |
| `Shadow` 小节 | 默认折叠；`Color` + `Opacity`(0...100 %) + `Blur`(0...60) + `Distance`(0...60)；关闭时整组 `opacity 0.5` |

#### 7.3.9 `Solid`（`InspectorView.swift:257`–`273`）

单行 `Fill`（图标 `paintbrush`）+ `ColorField`。

#### 7.3.10 `Hue/Saturation` / `Levels` / `Mask` / `Green Screen` / `Drop Shadow` / `Voice Isolation`

| 小节 | 行（图标 | 范围 | 格式） |
|---|---|---|
| `Hue/Saturation` | `Colors`（`paintpalette`，`MenuField(width 150)` 选范围：`Master`/`Reds`/`Yellows`/`Greens`/`Cyans`/`Blues`/`Magentas`，非 master 且非零时后缀 `"  •"`）；`Hue`（`swatchpalette`，`-180...180`，`+N°`）；`Saturation`（`drop.halffull`，`-100...100`，`+N`）；`Lightness`（`sun.max`，`-100...100`，`+N`）；行 `labelWidth 66` |
| `Levels` | 直方图组件；`Black`（`circle.lefthalf.filled`，`0...254`）；`Midtones`（`circle.bottomhalf.filled`，`midRange`）；`White`（`sun.max`，`1...255`）；`labelWidth 66` |
| `Mask` | `Corners`（`square.dashed`，`0...100` %）；`Feather`（`aqi.medium`，`0...200`）；`Shadow`（`shadow`，`0...100`） |
| `Green Screen` | `Screen`（`rectangle.inset.filled`，`Segments(["Green","Blue"])` 宽 150）；`Amount`（`slider.horizontal.3`，`0...100`）；`Feather`（`aqi.medium`，`0...100`） |
| `Drop Shadow` | `Color`；`Opacity`（`circle.lefthalf.filled`，`0...100` %）；`Blur`（`aqi.medium`，`0...120`）；`Distance`（`arrow.down`，`0...120`）；提示 `Shows once the clip is smaller than the frame (Transform) or masked.` |
| `Voice Isolation` | `Amount`（`waveform`，`0...100` %）；状态 `EnhanceStatus`：`ProgressView(.mini)` 10 × 10 + 百分比 `.system(10,.regular).monospacedDigit()`，`padding.leading 4` |

`LevelsHistogram`（`InspectorView.swift:1854`–`1987`）：

- 高 **64**，圆角 7，底 `Theme.field`。
- 直方图 64 bin，绘制时幅度取平方根（`0.92` 高度系数），填充 `ink@0.32`。
- 黑/白线各 1pt `Theme.textDim`；中线 `textDim@0.55`；两侧遮罩 `black@0.4`。
- 拖动：命中线 **6pt** 内；拖动中强制 `resizeLeftRight` 光标；黑点夹 `≤254`，白点夹 `≥1`。

`Histograms` 缓存上限 64 条（`InspectorView.swift:1831`）。

#### 7.3.11 `Caption`（单条字幕，`InspectorView.swift:129`–`136`）

`CaptionTextField`：`TextField(axis: .vertical)`，`.system(12,.medium)`，`lineLimit(1...4)`，`padding.horizontal 8`/`vertical 7`，圆角 8，底 `Theme.field`，焦点描边 `text@0.85`；编辑时若播放头不在该字幕区间则跳到其中心；Esc 放弃（`discardLive`）。
说明文字：`Corrections apply wherever this clip is used. Delete removes these words from the captions.`（`.system(10.5)`，`Theme.textFaint`）。

### 7.4 `ParamRow` —— 检查器最核心的一行（`InspectorView.swift:1602`–`1724`）

| 项 | 值 |
|---|---|
| 行高 | **28**；`HStack(spacing: 8)` |
| 图标 | 18 宽，`.system(11,.medium)`，`Theme.textDim` |
| 名称 | `.system(11.5)`，`Theme.text`，宽 `labelWidth`（默认 **52**）左对齐 |
| 滑块 | `ThinSlider`（见 2.9）占弹性宽 |
| 数值框 | 宽 **68**，高 **26**，圆角 7，底 `Theme.field`；文本 `Theme.mono(valueSize=11.5)`，尾对齐，`padding.leading 6`，`padding.trailing (inside == nil ? 6 : 0)`；焦点描边 `text@0.85` |
| 行内小按钮 | `inside`（如菱形、色调选择），`padding.trailing 4` |
| trailing | 行尾控件（曲线菜单等） |
| 数值归一化 | 线性：`(v-lo)/(hi-lo)`；`logarithmic`：对数插值 |
| 键入提交 | Return 或失焦提交；Esc 恢复。清洗规则：`,`→`.`，`−`→`-`，只留 `0-9.-` |
| ↑/↓ | `ArrowSteps`：拦截 keyCode 126/125（不带 ⌘⌥⌃），`step` 默认取「显示里有小数点则 0.1，否则 1」，Shift ×10；步进对齐到「下一个整步」（0.47 → 0.5 而不是 0.57） |
| 外部重置通知 | 收到 `.inspectorDiscardFocus` 时放弃未提交文本 |

### 7.5 `InspectorSectionState`

- 键：`inspector.collapsed.<title>`。
- `open(title)` 写 `false`（展开）；`discardFocus()` 发通知并 `makeFirstResponder(nil)`。

---

## 8. 底部：时间轴面板 `TimelinePanel`（`TimelinePanel.swift`）

### 8.1 结构

```
VStack(spacing: 0)                        .background(Theme.bg)
├─ TimelineToolbar                        高 44
├─ Hairline()                             1pt
└─ HStack(spacing: 0)
   ├─ TrackHeaders   .frame(width: 176)
   ├─ Hairline(vertical: true)
   └─ VStack(spacing: 0)
      ├─ HStack(spacing: 0)
      │  ├─ TimelineCanvasView  .clipped()
      │  └─ RowScaleBar  .frame(width: 15)
      └─ HStack(spacing: 0)
         ├─ ZoomScrollBar
         └─ Theme.panel .frame(width: 15)
      ↑ 该行 .frame(height: 15)
```

### 8.2 `TimelineToolbar`（`TimelinePanel.swift:35`–`66`）

`HStack(spacing: 8)`，`padding.horizontal 12`，高 44，底 `Theme.panel` + `panelTopLight()`。

| 顺序 | 元素 | 细节 |
|---|---|---|
| 1 | 工具组 | `HStack(spacing: 2)`，`padding(3)`，圆角 9，底 `Theme.bg`；两键 `ToolKey`：`cursorarrow`（on = `tool == .move`，help「Select (V or A)」）、`scissors`（help「Cut (C)」） |
| 2 | `Split` | `TextAction`，help「Split at Playhead (⌘K)」 |
| 3 | `Delete` | `TextAction`，help「Delete (⌫)」；禁用条件：三种选择全空 |
| 4 | `RangeReadout` | 仅当 `inPoint != nil || outPoint != nil` 时出现，`padding.leading 4` |
| — | `Spacer()` | 弹性 |
| 5 | `Strip` | `ToggleChip`，help「Filmstrip: pictures in clips. Off shows clips as flat color by type」 |
| 6 | `Snap` | help「Snapping (S)」 |
| 7 | `Sticky` | help「Sticky Edges (R): clips touching a clip that changes length move with it」 |
| 8 | `Skim` | help「Skimming (K): hover the timeline to preview frames」 |
| 9 | `Audio` | help「Audio Scrubbing (⇧S): hear sound while dragging the playhead or skimming」 |
| 10 | Zoom to fit | `IconButton("arrow.left.and.right", help: "Zoom to Fit (⇧Z)")`，`padding.leading 4` |

**`ToolKey`**（`TimelinePanel.swift:121`–`142`）：`Glyph(size: 12)`，30 × 24，圆角 6；on 底 `Theme.raised` + 描边 `ink@0.10`；off 透明；字色 `on||hover ? Theme.text : Theme.textDim`；动画 `easeOut(0.12)`。

**`TextAction`**（`172`–`195`）：`.system(11.5,.medium)`，`padding.horizontal 9`，高 24，圆角 7，hover 底 `Theme.hover` + 字色 `Theme.text`；禁用 `opacity 0.4`。

**`ToggleChip`**（`145`–`169`）：`.system(11.5,.medium)`，`padding.horizontal 10`，高 24，圆角 7，hover 底 `Theme.hover`；
- 开：hover `Theme.text`，否则 `Theme.textDim`；
- 关：`Theme.textDim.opacity(hover ? 0.6 : 0.2)`（注释说明这是「disabled 之后再被 macOS 减半」的等效值）。

**`RangeReadout`**（`69`–`118`）：`HStack(spacing: 6)`，`padding.leading 10`/`trailing 4`，高 24，圆角 7，底 `Theme.bg`。

| 元素 | 规格 |
|---|---|
| `In` 点 | 标签 `.system(11,.medium)` `Theme.textFaint` + 时间 `Theme.mono(11,.medium)` `Theme.text`；点击跳到该点；tooltip「Go to In (I sets it)」 |
| `Out` 点 | 同上，tooltip「Go to Out (O sets it)」 |
| 区间长度 | `"· " + length`，`Theme.mono(11,.medium)`，`Theme.textFaint` |
| `✕` | `.system(10,.semibold)`，16 × 16，hover `Theme.text` 否则 `Theme.textFaint`，tooltip「Clear In and Out (⇧X)」 |

`length(_:)`：`< 10s` → `%.1fs`；`< 60s` → `Int(s)s`；否则 `Timecode.short`（`TimelinePanel.swift:114`–`117`）。

### 8.3 缩放 / 滚动条

`RangeBarStyle`：`thickness = 15`，`handle = 11`（`TimelinePanel.swift:199`–`202`）。

`RangeThumb`（`210`–`228`）：竖/横两种；`Capsule` 底 `ink@(lit ? 0.3 : 0.2)`，`lit = hot != nil || active`；两端各一个 `Circle`，直径 `handle`（11），填充 `Theme.bg`，描边 `(hot==0||hot==2) ? Theme.ink : ink@0.6`，宽 2。

`ZoomScrollBar`（`292`–`384`，水平，位于时间轴下方）：条 = 整条可滚动时间轴，thumb = 视口。

| 项 | 值 |
|---|---|
| 最小 thumb 长 | `handle*2 + 6 = 28` |
| thumb 长 | `max(28, min(1, viewWidth / pps / extent) * w)` |
| thumb 位置 | `min(max(0, scrollX/pps/extent * w), w - len)` |
| 拖动中体 | 平移：`scrollX = d.scrollX + dx/w * extent * d.pps`（以抓取瞬间为基准，避免漂移） |
| 抓取手柄 | `barPart`：命中带 `[thumb-2, thumb+len+2]`；手柄宽 `min(handle+3, len/3)` |
| 空白处点击 | 先把 thumb 拉到点击点居中，再继续拖动 |
| 手柄缩放（播放头在视口内） | 以播放头为锚：`pps = viewWidth / (newLen/w * extent)`，`scrollX = playhead*pps - playheadAnchor`；`zoomScale` 依播放头相对位置在 1...2 或倒数之间 |
| 手柄缩放（播放头在视口外） | `gripDrag(mirror: 0)`：被拖边 1:1 跟手，对边固定 |
| 二分收敛 | 长度限制不满足时 40 次二分（`gripDrag`，`TimelinePanel.swift:258`–`280`） |
| 顶部 | `overlay(Hairline(), alignment: .top)` |

`RowScaleBar`（`389`–`465`，垂直，位于时间轴右侧）：thumb 长 = 行缩放，位置 = 纵向滚动。

| 项 | 值 |
|---|---|
| 可用高 | `h = geo.height - ruler`（即去掉标尺 26） |
| thumb 长 | `max(28, rowWindow * h)` |
| 位置 | `min(max(0, (scrollY - minScrollY)/world * h), h - len)` |
| 行高范围 | `TimelineViewState.rowRange = 30...110` |
| 手柄缩放 | 用 `gripDrag` 求长度，然后在 `30...110` 上按 1pt 步长取「最接近的目标长度」，再以「拖动前视口中线所在的内容位置」重新定位（`rowAnchor`） |
| 左侧 | `overlay(Hairline(vertical: true), alignment: .leading)` |

### 8.4 轨道头列 `TrackHeaders`（`TimelinePanel.swift:470`–`508`）

`GeometryReader` + `ZStack(alignment: .topLeading)`，底 `Theme.bg`，`clipped()`。

| 元素 | 位置 | 规格 |
|---|---|---|
| 每条轨道 `TrackHeader` | `y = ruler + row.y - scrollY` | 宽 176，高 `row.height` |
| 字幕轨 `CaptionHeader` | `y = ruler + captionY - scrollY` | 高 30 |
| `AddTrackButton("Video")` | `y = ruler + videoZoneY - scrollY` | 高 26（zone） |
| `AddTrackButton("Audio")` | `y = ruler + audioZoneY - scrollY` | 高 26 |
| 标尺角 `Theme.panel` | 顶部 176 × 26 | 底边 `Hairline` |

**`TrackHeader`**：`HStack(spacing: 3)`，`padding.leading 12`/`trailing 6`，底 `Theme.panel`，底边 `Hairline`。

| 顺序 | 元素 | 规格 |
|---|---|---|
| 1 | 轨道标签（`V1`/`A1`…） | `Theme.mono(11.5,.semibold)`，宽 24 左对齐；`off`（锁定，或视频隐藏 / 音频不可听）时 `Theme.textFaint` 否则 `Theme.text` |
| 1' | duck 标记 | 若 `duckUnder != nil`：`arrow.down` `.system(7,.heavy)`，`Theme.accent`，tooltip「Ducks under another track」 |
| 2 | 音频：`M` / `S` | `LetterToggle`，20 × 20，圆角 5，`M`=静音、`S`=独奏，tooltip `Mute` / `Solo` |
| 2' | 视频：eye | `MiniKey(symbol: hidden ? "eye.slash" : "eye")`，tooltip `Show` / `Hide` |
| 3 | 锁 | `MiniKey(symbol: "lock")`，tooltip `Unlock` / `Lock` |
| 4 | `Spacer` | — |
| 5 | 音频：`GainPill` | 46 × 22（见 8.5） |
| 6 | 音频：`LevelMeter` | 宽 6，`padding.vertical 8`，`padding.leading 3` |

右键菜单：音频 → `Duck Under` 子菜单（`None` / 各 `A<n>` / 分隔 / `Down 6 dB`、`Down 12 dB`、`Down 18 dB`、`Down 24 dB`）+ 分隔；`Add Video Track`；`Add Audio Track`；若可删 → 分隔 + `Delete Track`。

**`CaptionHeader`**：`HStack(spacing: 3)`，`padding.leading 12`/`trailing 6`，底 `Theme.panel`，底边 `Hairline`。

| 元素 | 规格 |
|---|---|
| `C1` | `Theme.mono(11.5,.semibold)`，宽 24；隐藏时 `Theme.textFaint` |
| eye | `MiniKey`，tooltip `Show Captions` / `Hide Captions` |
| `Captions` | `.system(10.5,.medium)`，`padding.leading 4`，聚焦时 `Theme.text` 否则 `Theme.textDim` |

单击 = `focusCaptions()`（检查器显示字幕样式），tooltip「Captions: click for their style」；右键：`Show/Hide Captions`、分隔、`Delete Caption Track`。

**`AddTrackButton`**：`HStack(spacing: 5)` → `plus` `.system(9,.bold)` + 名称 `.system(10,.medium)` + `Spacer`；`padding.horizontal 12`；色 `hover ? Theme.text : Theme.textFaint`；hover 底 `Theme.hover`；tooltip「Add Video Track」/「Add Audio Track」。

**`GainPill`**（`TimelinePanel.swift:748`–`813`）：46 × 22，圆角 6，底 `(hover||dragging||editing) ? Theme.hover : Theme.field`；文本 `Theme.mono(10)`，`|db| > 0.05` 或编辑时 `Theme.text`，否则 `Theme.textDim`；编辑描边 `text@0.85`。
- 横向拖拽：灵敏度 **0.15 dB/pt**，夹 `-60...12`，取 0.1 精度（`TimelinePanel.swift:787`–`788`）。
- 点击 → 变输入框（居中），Return/失焦提交，Esc 取消；提交时清洗 `,`→`.`、`−`→`-`，只留 `0-9.-`。
- tooltip「Track level — drag, or click to type」。
- 显示时去掉 `" dB"` 后缀（只显示数字）。

---

## 9. 时间轴画布专章（`TimelineCanvas.swift` 2482 行 + `TimelineLayout.swift`）

画布是 `NSView`（`isFlipped = true`，原点左上），`TimelineCanvasView` 只是 `NSViewRepresentable` 包装（`TimelineCanvas.swift:5`–`10`）。

### 9.1 坐标系与几何

| 量 | 定义 | 来源 |
|---|---|---|
| 时间→x | `x(t) = t * pps - scrollX` | `TimelineCanvas.swift:268` |
| x→时间 | `t = (x + scrollX) / pps` | `269` |
| 片段矩形 | `x = x(c.start)`, `y = ruler + band.y - scrollY`, `w = max(duration*pps, 1)`, `h = band.height` | `271`–`275` |
| 字幕块矩形 | `w = max((end-start)*pps, 2)`, `h = captionRow(30)` | `278`–`282` |
| 轨道纵向布局 | 见 9.2 | `TimelineLayout.swift:33`–`54` |
| y→轨道（命中用） | `cy = y - ruler + scrollY`；先判 `newVideo` 区（`cy < videoZoneY + zone`）、再 `newAudio`（`cy >= audioZoneY`）、再逐行（含 `+gap` 容差） | `296`–`304` |

初始值（`Model/EditorModel.swift:18`–`32`）：`pps = 80`，`scrollX = 0`，`scrollY = 0`，`rowHeight = 62`，`viewWidth = 900`，`viewHeight = 300`；`minPPS = 0.05`，`maxPPS = 2400`，`rowRange = 30...110`。

尺寸变化时（`setFrameSize`，`214`–`238`）：同步 `viewWidth/viewHeight`；首次居中最轨（`needsInitialCentering → fitRows()`，条件 `newSize.height > 0`）；首次适配全长（`needsInitialFit && width > 80 && duration > 0 → zoomToFit()`）；随后 `clampView()`；重设 `skimView/playhead` 高度并立即 `tick()`（避免新窗口第一帧播放头贴在左边）。

### 9.2 纵向布局 `TimelineLayout`

| 常量 | 值 | 含义 |
|---|---|---|
| `ruler` | 26 | 标尺高 |
| `zone` | 26 | 上方「新建视频轨」区 / 下方「新建音频轨」区高度 |
| `gap` | 1 | 相邻轨道行之间的缝 |
| `divider` | 9 | 视频区与音频区之间的分隔带 |
| `headerWidth` | 176 | 轨道头列宽（画布不用，但 header 对齐用） |
| `captionRow` | 30 | 字幕轨行高 |
| `fixedHeight` | `zone*2 + divider = 61` | 除轨道行以外的固定高度 |

排布顺序（自上而下，`TimelineLayout.swift:33`–`54`）：

```
y = 0
[有字幕轨] captionY = 0；y += 30 + 1 = 31
videoZoneY = y；y += 26
视频轨道：**倒序**遍历 videoTracks（索引大的在上），每行高 = rowHeight，行后 y += rowHeight + 1
dividerY = y；y += 9
音频轨道：正序遍历 audioTracks
audioZoneY = y；y += 26
contentHeight = y
```

`band(for:)` 特殊 token（`57`–`62`）：`TrackToken.newVideo → (videoZoneY+2, zone-4 = 22)`；`TrackToken.newAudio → (audioZoneY+2, 22)`。

`captionSpace(project)` = 有字幕轨 ? `30 + 1` : `0`（`TimelineLayout.swift:31`）。

### 9.3 绘制次序（`draw`，`1444`–`1668`）

严格按下列顺序（后画的在上）：

1. **背景**：整块 `Theme.NS.bg`。
2. **轨道行**：每行 `Theme.NS.lane`；`off`（锁定 / 视频隐藏 / 音频不可听）→ `bg.blended(withFraction: 0.4, of: lane)`。
3. **字幕轨**：同上去底色；然后 `drawCaptions`。
4. **空时间轴提示**（`clips.isEmpty && ghosts.isEmpty`）：在 V1 轨道带垂直居中、水平居中画 `"Drag media here, or double-click it in the library"`（11.5，`Theme.NS.hint`）。
5. **「新轨」投放区高亮**：当目标集包含 `newVideo/newAudio`：`accent@0.10` 填满该 26pt 带。
6. **落点轨道高亮**：目标轨道行填 `ink@0.035`。
7. **片段**：三遍
   - 原片段（`alpha = 锁定 ? 0.45 : 1`）
   - `overrides`（正在拖拽/修剪的临时状态，`alpha 0.82`）
   - `ghosts`（拖入预览，`alpha 0.55`）
   - ⌥ 拖动时原片段不隐藏（`lifted = duplicating ? [] : overrides.keys`，`1501`）。
8. **转场**：斜纹块（见 9.4.7），以及音频上的半透明副本。
9. **切点预览**（`cutHover`）：白线 `1.5` 宽，居中 `cx - 0.75`，从 `r.minY` 到 `r.maxY`。
10. **吸附线**（`snapLine`）：1pt `ink@0.9` 竖线，两端各一个 ⌀6 圆点。
11. **Magic 覆盖线**：`magicMarks.snaps`（同上样式）、`magicMarks.cuts`（白线 1.5 宽，上下 inset 2）。
12. **框选**：`accent@0.12` 填充 + `accent@0.8` 1pt 描边（`insetBy(0.5,0.5)`）。
13. **in/out 外区域压暗**：`black@0.32`，只压 `y >= ruler` 部分。
14. **标记竖线**：每个标记在整条时间轴上一条 `1pt`，色 = 标记色 `@0.45`。
15. **标尺**（9.5）。
16. **数值气泡**（`bubble`）：圆角 5，填 `NSColor(white: 0.05, alpha: 0.92)`，文本 10.5 semibold 等宽白；内边距 14/6；x 夹在 `4...(bounds.width - w - 4)`，y 最低 `ruler + 2`。
17. **播放头时间气泡**：拖动播放头（`scrubReadout`）或「显示播放头时间」时，在标尺上画：填 `Theme.NS.accent`，圆角 4，位置 `x(t)+10, y=4`，宽 `文本宽+12`、高 `+4`；若右侧越界则翻到左侧 `x(t)-10-w`。

### 9.4 片段绘制 `drawClip`（`1902`–`2102`）

#### 9.4.1 矩形与裁剪

| 项 | 值 |
|---|---|
| 外框 | `rect(for:)`，先 `insetBy(dx: 0, dy: 2)`，再 `insetBy(dx: min(0.5, full.width/4), dy: 0)` |
| 圆角 | `min(7, r.width / 2)` |
| 视口剔除 | `maxX <= -4` 或 `minX >= width+4` 或 `maxY <= ruler` 或 `minY >= height` 时直接返回 |
| 描边内缩 | 0.5（`r.insetBy(0.5, 0.5)`） |

#### 9.4.2 填色

- `base = thumbnails ? Theme.NS.clip(kind) : Theme.NS.clipType(kind)`
- 离线（`usesSource || .image` 且素材找不到）：`Theme.NS.offline`（但 ghost 不显示离线色）
- `ClipKind.color`：video→`video`，audio→`audio`，image→`video`，text→`textClip`，solid→`textClip`

#### 9.4.3 内容层

| 类型 | 规则 |
|---|---|
| `.video` | 开缩略图时 `drawFilmstrip`；否则纯色 |
| `.image` | 开缩略图：静帧横向平铺，`tileW = max(20, r.height * imgW/imgH)`，整体 `alpha * 0.85` |
| `.audio` | `drawWaveform` |
| `.solid` | 纯色 + 底部 5pt 高的一条自身颜色（`c.color`） |
| `.text` | 不画内容（只有标题条与底） |

**`drawFilmstrip`**（`2182`–`2245`）：

- `tileW = max(24, r.height * aspect)`（aspect = 素材宽/高）。
- 非变速：源秒步长取 2 的幂，从 `1/16` 起倍增至 `step/speed*pps >= tileW`（上限 16384）。
- 变速（`isRamped`）：以 `1/16` 起的 2 的幂网格取帧，使 `grid/average*pps >= tileW`；缺帧时从相邻网格 ±1/±2 借帧，避免闪烁。
- 绘制 alpha **0.88**；每帧宽 `max(1, w - 1)`（帧间 1pt 暗缝，像接触印相表）。
- 单帧最多画 **240** 块（保护上限）。
- 反向播放：取 `asset.duration - ts`；冻结帧：固定 `sourceStart`。

#### 9.4.4 标题条（`1961`–`2006`）

- 仅当 `r.width > 26 && r.height > 20`。
- 开缩略图且为 video/image：顶部 17pt 高 `black@0.45` 底条。
- 文本：10.5 semibold，白@0.95，黑@0.8 阴影（blur 2.5，offset (0,-0.5)）；起点 `x = max(r.minX, 0) + 8`；若 `width > 36 && fadeIn > 0` 则再推到 `fadeHandleX(in) + 10`；裁剪窗口宽 `width - 16`、高 18；`y = r.minY + 2.5`。
- 文本内容规则：
  - 从 Finder 拖入且尚未入库的 ghost：用文件名（多个时 `"<name> + N more"`），否则空
  - `.text`：文本首行（换行替换为空格），空则 `"Text"`
  - `.solid`：`"Solid"`
  - 其他：素材名，找不到素材时 `"Missing"`
  - 追加后缀（按顺序）：`"   Freeze"`（冻结）或 `"   \(Int(speed*100))%"`（速度≠100%）；`"   Reversed"`；音频且 `|gainDB| > 0.05` 时 `"   " + formatDB`
- **调色标记**：若 clip 有任一非中性调色（Color / Hue/Saturation / Levels），在名字后 9pt 处画 4.5 半径色轮（`drawGradeWheel`），再 13pt 处画标签：
  - 有 Look 时用 `lookLabel`，否则 `"Graded"`
  - 全部关闭时整体 `alpha 0.45` 且标签加删除线

#### 9.4.5 淡入淡出（`2009`–`2033`）

- 每侧 `w = fade * pps`；`w > 0.5` 才画。
- 曲线采样 **24** 段；`y = r.maxY - curve.apply(n) * r.height`（从底往上长）。
- 填充：曲线下到 `r.minY` 闭合成形，`black@0.55`。
- 描边：白@0.85，1pt。
- 淡入从 `r.minX` 向右，淡出从 `r.maxX` 向左。

#### 9.4.6 增益线与边缘反馈

| 元素 | 规则 |
|---|---|
| 增益线 | 仅音频且 `width > 8`：`y = (r.minY + gainNorm(db)*r.height).rounded() + 0.5`；命中时白 1.0、2pt，否则白 0.5、1pt |
| 被阻挡（sticky trim 撞到邻居） | 整块 `Theme.NS.alert@0.16` 填充 + 该侧 3.5pt 宽 `alert` 实条；描边 `alert` 1.5pt |
| 边缘可拖提示 | `zone == .left/.right` 时，白 3.5pt 宽实条（左：`r.minX`；右：`r.maxX - 3.5`） |

#### 9.4.7 描边优先级（`2061`–`2081`）

```
被阻挡 → alert, 1.5
else 选中 → Theme.NS.selection, 1.5
else 悬停 → 白@0.6, 1.0
else → (thumbs ? Theme.NS.clipStroke : base.blended(withFraction: 0.18, of: .white)), 1.0
```

#### 9.4.8 淡变手柄（`2085`–`2100`）

- 仅当 `r.width > 36 && alpha == 1 && (fadeIn > 0 || fadeOut > 0)`。
- 位置：`fadeHandleX`，公式 `fadeIn ? r.minX + fadeIn*pps : r.maxX - fadeOut*pps`，再夹到 `[r.minX+6, r.maxX-6]`（`373`–`376`）。
- 圆心 `y = r.minY + 8`；半径 hot ? 5.5 : 4；色 hot `Theme.NS.accent`，否则白；黑@0.55 描边 1pt。
- 两者重叠时**更长的淡变画在上层**（与「谁接收点击」一致）。

#### 9.4.9 转场斜纹块（`1514`–`1578`）

| 项 | 值 |
|---|---|
| 矩形 | `x = x(span.start)`, `y = band.minY + 3`, `w = max(4, x(span.end)-x(span.start))`, `h = band.height - 6`，圆角 4 |
| 填充 | `black@0.35` |
| 斜纹 | 线宽 2，`white@0.35`，从 `x0 = r.minX - r.height` 起每 **7** 点一条，方向 ↘（`(sx, r.maxY) → (sx+r.height, r.minY)`），`clip` 在圆角内 |
| 描边 | 白：选中或抓取时 `alpha 1`，否则 `0.75`；线宽抓取 2，否则 1.5 |
| 音频副本 | 填 `black@0.2`、斜纹 `white@0.18`、描边 `white@0.6`（选中视频时）/`0.35`，线宽 1；不可抓取 |

### 9.5 标尺 `drawRuler`（`1739`–`1827`）

1. 底色 `Theme.NS.panel`，底下 1pt `Theme.NS.stroke`。
2. 刻度选择：候选表（`1748`–`1751`）

```
(f,1) (2f,2) (5f,5) (10f,5) (1s,4) (2s,4) (5s,5) (10s,5) (15s,3) (30s,6)
(60s,6) (120s,4) (300s,5) (600s,5) (900s,3) (1800s,6) (3600s,6) (7200s,4) (18000s,5) (36000s,5)
```
（`f = 1/fps`；第二元素是细分段数）

选第一个满足 `value * pps >= 86` 的项；`fold` → `showFrames = major < 1`。

> 即「像素/秒 → 刻度间隔」的映射：刻度间隔是上表里第一个占屏 ≥ **86pt** 的那一档。当前 `pps` 与帧率决定档位，没有连续的拍值。

3. 主刻度：`ink@0.28`，`1 × 8`，贴标尺底（`y = ruler - 9`）。
4. 标签：`(label as NSString).draw(at: (px+5, 5))`，等宽 10 regular，`Theme.NS.textFaint`。
   - 一般 `Timecode.short(t)`
   - 帧级（`major < 1`）：`TimeStyle.simple` 时用 `Timecode.simple(t)`；否则 `Timecode.short(floor(t)) + ":%02d"（帧号 mod fps）`。
5. 细分刻度：`ink@0.13`，`1 × 4`，贴底（`y = ruler - 5`）。
6. **标记**（`1790`–`1810`）：
   - 竖条：`1 × (ruler-5)`，在 `x = mx`，`y = 4`，标记色。
   - 旗：多边形 `(mx,4)→(mx+8,4)→(mx+6,8)→(mx+8,12)→(mx,12)`，同色。
   - 名称：先铺一块 `Theme.NS.panel` 背板 `x = mx+1`, `y = 3`, `w = 文本宽+14`, `h = ruler-5`；文本 `mono 10 medium`，`text@0.92`，画在 `(mx+11, 5)`。
   - 标记色（`Model/Project.swift:526`–`537`）：`white #EDEDEA`、`yellow #F2B33D`、`green #6CC08B`、`blue #5B9BF0`、`purple #B07CF0`、`red #F0503C`；默认 `yellow`。
7. **in/out**（`1813`–`1826`）：
   - 区间内 `ink@0.06` 铺满标尺高（`h = ruler-1`）。
   - 两端白色括号：竖 2pt 宽（`ex-1`, `y 2`, `h ruler-3`）+ 上下各一根 6 × 2 的横臂（朝区间内侧）。

### 9.6 字幕轨 `drawCaptions`（`1687`–`1722`）

| 项 | 值 |
|---|---|
| 空态文案（x = 12，垂直居中） | `Listening for what's said…`（等待中）/ `\(language) speech can't be transcribed on this Mac yet` / `No speech heard in the captioned clips`；11.5，`Theme.NS.hint` |
| 块矩形 | `captionRect` 内 `insetBy(dx: min(0.5, w/4), dy: 3)`，圆角 `min(5, w/2)` |
| 填充 | `Theme.NS.textClip`；轨道隐藏时整段 alpha 0.45 |
| 文本 | 若块宽 > 18：裁剪后画在 `(max(r.minX,0)+6, 垂直居中)`，10.5 medium，白@0.92 |
| 选中 | `Theme.NS.selection` 1.5pt 描边 |

拖动/修剪期间字幕按「当前临时状态」实时重排（`shownCaptions`，`1671`–`1685`）。

### 9.7 播放头与 skim 线

**`PlayheadView`**（`13`–`41`）：宽 16，`hitTest` 返回 nil（永不吃事件）。

形状（一个闭合路径，`isFlipped`）：

| 量 | 值 |
|---|---|
| 顶部 | `y = 5` |
| 肩部 | `y = 13` |
| 尖端 | `y = 19` |
| 圆角 | `r = 3` |
| 半宽 | `5.5`（`l = mid-5.5`, `r = mid+5.5`） |
| 旗宽 | `0.5`（杆宽 1pt，居中） |
| 填充 | `Theme.NS.accent` |

`tick()`（`310`–`331`）：

- 播放中若 `px > width - 28` 或 `px < 0` → 自动跟随：`scrollX = playhead*pps - 48`。
- 位置量化到 0.5pt（`((px - 8) * 2).rounded() / 2`）。
- 完全移出（`px < -16` 或 `px > width+16`）时隐藏。
- 移动用 `CATransaction` 关闭隐式动画。

**`SkimLineView`**（`44`–`57`）：宽 8；画 1pt 竖线（`mid-0.5`，从 `ruler` 到底）+ 顶部 6 × 6 小方块（`y = ruler-6`），色 `Theme.NS.ink(0.55)`；同样 0.5pt 量化、视口外隐藏。

### 9.8 命中测试（`hit(at:)`，`422`–`454`）

判定优先级（自上而下）：

1. `p.y < ruler` → `nil`（标尺区不参与片段命中）。
2. 转场边缘（`transitionEdgeHit`）：距「非切点那一侧边」≤ **4** 且与切点距离 > **6** → `.transitionEdge`。
3. 遍历未锁定轨道的片段，`rect.contains(p)`：
   a. 淡变手柄：`width > 36 && (fadeIn > 0 || fadeOut > 0)` 且 `p.y < r.minY + 17`，距两柄 ≤ **7** → `.fadeIn` / `.fadeOut`（重叠时取更长者；等长时按点击侧）。
   b. 左右边缘：`edge = min(7, max(2, r.width / 4))`，`p.x - r.minX <= edge` → `.left`；`r.maxX - p.x <= edge` → `.right`。
   c. 增益线：音频且 `|p.y - (r.minY + gainNorm(db)*r.height)| <= 3.5` → `.gain`。
   d. 否则 `.body`。

`gainNorm(db)`（`378`–`380`）：`db >= 0 ? 0.3 - (db/12)*0.2 : 0.3 + (-db/60)*0.62`。
`gainDB(norm)`（`382`–`386`）：`n = clamp(norm, 0.1, 0.92)`；`n <= 0.3 ? (0.3-n)/0.2*12 : -(n-0.3)/0.62*60`，取 0.1 精度。

### 9.9 悬停与光标（`updateHover`，`501`–`539`）

| 条件 | 光标 |
|---|---|
| `p.y < ruler` | `arrow` |
| `tool == .cut` | `Cursors.cut`（自绘剪刀，24×24 图，热点 (12,12)，`NSImage.SymbolConfiguration(pointSize: 15, weight: .semibold)` 白色 + 黑@0.9 阴影 blur 2） |
| `.left` / `.right` / `.transitionEdge` | `resizeLeftRight` |
| `.fadeIn` / `.fadeOut` | `pointingHand` |
| `.gain` | `resizeUpDown` |
| `.body` / 空白 | `arrow` |

切刀模式另有「切割预览」：若切开点合法（`t > start + minDur` 且 `t < end - minDur`，`minDur = 0.5/fps`），记 `cutHover = (clipID, t)` 并画白线（见 9.3 第 9 条）。

Magic 运行时（`magicLocked`）：所有悬停/光标/擦洗行为一律清空并回到 `arrow`（`460`、`488`）。

### 9.10 拖拽状态机（`Drag` 枚举，`85`–`105`）

```
none
scrub
pendingMove(grabbed, point, time)         ← 还没超过 3pt 阈值
move(grabbed, time, originals)
trim(grabbed, left, time, originals)
fade(id, fadeIn)
gain(id, startY, startNorm, height)
marquee(origin, base, captionBase)
captionMarquee(origin, base)
marker(id, startX, moved)
rangeEdge(isIn)
transitionEdge(into, cut, outward, dip, base)
```

`mouseDown`（`541`–`645`）分派：

| 区域 / 条件 | 行为 |
|---|---|
| 先无条件做 | 清 `mediaSelection/folderSelection/incomingSelection`，`skim(nil)`，成为 first responder |
| `p.y < ruler` 且距播放头 ≤ 6 | `.scrub` |
| `p.y < ruler` 且命中标记旗/名 | `.marker(moved: false)` |
| `p.y < ruler` 且命中 in/out 边（±5pt） | `.rangeEdge` |
| `p.y < ruler` 其他 | `.scrub` + 立即 `scrub(to:)` |
| 字幕行内 | 命中块：⇧ 切换选中；否则单选；双击 → 跳到中心并发编辑请求；随后 `.captionMarquee`。空白：⇧ 保留，否则清空，再 `.captionMarquee` |
| `tool == .cut` | 命中就有 cutHover → 立刻 `split(clip:at:)`，结束（不进入拖拽） |
| 无命中 | ⇧ 保留否则清空；`.marquee(base: selection, captionBase: ⇧ ? captionSelection : [])` |
| `.transitionEdge` | 选中该组，`commitLive()`，`.transitionEdge(...)` |
| `.body` | ⇧ → 从选择里并入/移出该 link 组并**结束**；否则若未选中则整组选中，`.pendingMove` |
| `.left/.right` | 选中组 + 所有已选同侧边（`trimmed`），`.trim(originals:)` |
| `.fadeIn/.fadeOut` | `.fade` |
| `.gain` | 双击 → 立即把 `gainDB = 0` 并结束；否则 `.gain(...)` |

`mouseDragged`（`647`–`655`）：更新 `lastDragPoint`，`handleDrag`，并对 `.scrub/.move/.trim/.marquee/.captionMarquee` 调 `updateAutoscroll`。

关键分支行为：

- **pendingMove → move**（`663`–`670`）：位移超过 **3pt**（任一轴）才升级为 move；进入时把 `linked(selection)` 中未锁定的片段当作 originals，设 `moveTrackDelta = 0`，光标 `closedHand`。
- **move**（`930`–`924`）：见 9.12。
- **trim**（`926`–`966`）：见 9.13。
- **fade**（`675`–`690`）：`fadeIn = clamp(snapFrame(t - start), 0, duration - fadeOut)`；气泡显示 `%.2fs`，位置 `(p.x, p.y - 22)`。
- **gain**（`691`–`698`）：`db = gainDB(startNorm + (p.y - startY)/height)`，`<= -59.5` 显示为 -60；气泡 `formatDB(v)`，位置 `(p.x + 12, p.y - 22)`。
- **marker**（`699`–`708`）：位移 < 3pt 不算移动；移动时吸附（阈值 6pt）+ 帧对齐，更新 `scrubReadout`。
- **transitionEdge**（`709`–`720`）：`reach = max(0, (t - cut) * outward) * (dip ? 2 : 1)`；`length = clamp(round(reach*fps)/fps, 0.1, 5)`；每步从 `base`（拖拽前工程）重算并 `makeRoomForTransitions`；气泡 `%.2fs`，光标 `resizeLeftRight`。
- **rangeEdge**（`721`–`727`）：吸附 + 帧对齐，`setRangeEdgeLive`。
- **marquee**（`728`–`748`）：与片段矩形相交者入选；字幕只在「没框到任何片段」时才入选，避免抢焦点。
- **captionMarquee**（`749`–`758`）：只框字幕块。

`mouseUp`（`762`–`816`）：

| 结束态 | 行为 |
|---|---|
| `.move` 且 `duplicating` | 原片段留在原地，把 `overrides` 作为**副本**插入（先归零到最小 start 再 `placed(at:)`，并回写 trackID） |
| `.move` / `.trim` | 把 `overrides` 写回工程，`materializeTokens()`，`resolveOverlaps(keeping: 移动过的 id)` |
| `.marker` | 移动过 → `commitLive()`；没移动 → `editingMarker = id`（开标记面板） |
| `.rangeEdge/.fade/.gain/.transitionEdge` | `commitLive()` |
| 收尾（所有情况） | 清 `snapLine`、`trimBlockers`、`marquee`、`bubble`、`scrubReadout`、`lastScrubSnap`；重画；重算 hover |

### 9.11 吸附（`354`–`369`）

| 项 | 值 |
|---|---|
| 是否启用 | `model.snapping != ⌘ 按下`（即按住 ⌘ **反转**当前开关） |
| 阈值 | 默认 **8pt**；调用处显式传 **6pt** 的场景：切刀预览、标记拖动、in/out 边拖动、scrub、drop |
| 换算 | `threshold = pixels / pps`（秒） |
| 选优 | 所有候选 × 所有目标，取 `|delta|` 最小且在阈值内者 |
| 吸附成功 | 设 `snapLine = target`（画白线+两点）并触发一次触觉反馈 `NSHapticFeedbackManager.perform(.alignment)`（只在新目标时） |
| 未吸附 | 落到帧网格 `project.snapFrame(t)` |

吸附目标 = `project.snapTargets(excluding: ids) + [playhead]`。移动时排除自身边缘；⌥ 复制时**不排除**（因为原件留在原地，正好可以贴齐）。

### 9.12 移动（`updateMove`，`830`–`924`）

顺序（很重要，重写时按此顺序实现才不会出现「跨轨错位」）：

1. `duplicating = ⌥ 按下`；光标 `dragCopy` / `closedHand`。
2. 时间位移 `dt = max(t - startTime, -minStart)`，即整体不能推到负时间。
3. 吸附（候选 = 每个原件的 `start+dt` 与 `end+dt`）→ 追加 `s.delta`；条件 `minStart + dt + s.delta >= 0`。
4. 未吸附则按拖动主片段的 start 做帧对齐。
5. **纵向**：由鼠标 y 落在哪条同类轨道决定 `moveTrackDelta = i - gi`；落在「新视频/音频轨」区则 `= tracks.count - gi`；随后夹到 `[-lo, count-hi]`；若目标轨道被锁 → 回退到上一步的 delta（不允许落到锁定轨）。
6. **链接跟随**：同 linkID 的另一类轨道片段按相同 `moveTrackDelta` 移动，但只有「起始轨道号相同」才跟随（V1↔A1）；且目标轨必须未锁、且该时段没有别人的片段（`taken`，被本次拖拽覆盖的 link 除外）。
7. 越界：`ni >= count` → trackID 设为 `TrackToken.newVideo/newAudio`（即落到「新建轨道」区，真正落轨在 mouseUp 的 `materializeTokens()`）。
8. 结果写入 `overrides`。

### 9.13 修剪（普通 / sticky）

**普通修剪**（`updateTrim`，`926`–`966`）：

- 若 `sticky` 且（`!left` 或左侧有相邻片段/非片头）→ 走 `updateStickyTrim`。
- 吸附：候选 = 该侧边 + d；目标 = 排除自身后的 snapTargets + 播放头；阈值 8。
- 限制：对每个原件求 `project.trimLimits(clip, left:, excluding:)` 的交集 `[lo, hi]`；`d` 夹在其中；只有未被夹住时才保留 snapLine。
- 应用：`trimHead(to: start+d)` 或 `trimTail(to: end+d)`；气泡显示**新时长** `Timecode.string(duration)`。
- 边拖边在查看器显示该边的帧（`showTrimFrame`，`983`–`1009`）：优先用预生成的 scrub 缓存帧（GPU 直出），否则顺序解码；标签 `In`/`Out`。

**sticky 修剪**（`1011`–`1081`）：

- 头修剪：`trimHead` 但**保持 start 不变**（等于把内容从前面吃掉）；尾修剪：`trimTail`。
- 联动：`project.carried(by: edited)` 把贴着被改边的片段一起推走。
- 若整体 `fits` 失败：24 次二分找到最大可行位移；再用「越过停止点一帧」的方式探测阻挡者（`trimBlockers`），只点亮真正挡住的那几个；首次出现阻挡时触发一次触觉反馈。
- 最小片段长：`minDur = max(Project.minClip = 1/60, 1/fps)`（`Model/Project.swift:547`、`TimelineCanvas.swift:1025`）。

### 9.14 自动滚动（`1085`–`1112`）

| 项 | 值 |
|---|---|
| 边缘余量 | **26pt** |
| 速度 | 右：`min(34, (p.x - (w-26)) * 0.6 + 4)`；左：`-min(34, (26 - p.x) * 0.6 + 4)`（左向还要求 `scrollX > 0`） |
| 帧率 | `Timer(1.0/60)`，`.common` mode |
| 每次 tick | 先 `scrollX += velocity`，再 `handleDrag(lastDragPoint)`（保持拖拽连续） |
| 结束 | 速度归零或 mouseUp 时 `invalidate` |

### 9.15 滚动与缩放（`1116`–`1139`）

| 输入 | 行为 |
|---|---|
| 滚轮 + ⌥ 或 ⌘ | 缩放：`zoom(by: exp(dy * 0.012))`；`dy` 在非精确设备上 ×8 |
| 滚轮（普通） | 非精确设备：`dx *= 12; dy *= 12`，若 `|dx| < 0.01` 则把 dy 借给 dx（竖向滚轮横向滚动） |
| 主轴锁定 | `|dx| >= |dy|` → 置 `dy = 0`；否则 `dx = 0` |
| 滚动量 | `scrollX -= dx`，`scrollY -= dy` |
| 触控板捏合 | `zoom(by: 1 + magnification)` |
| 轨道头上的滚轮 | 通过本地事件监视器转发到画布（`191`–`201`），所以指针在 header 上也能滚时间轴 |
| 键盘缩放 | 快捷键 ±1.4 倍（`ContentView.swift:247`–`248`） |

### 9.16 投放（drag & drop，`1290`–`1419`）

- 注册类型：`.fileURL`, `.string`（`175`）。
- 自定义 payload 协议：字符串 `"editroom:<body>"`，body 为 `solid` / `text` / 逗号分隔的 UUID 列表（`1294`–`1302`）。
- `updateDrop`：
  - 旧视频轨/音频轨由鼠标 y 决定（落在视频轨 → 同时给出对应索引的音频轨；落在音频轨同理反向）；落在「新建轨道」区 → token。
  - 锁定轨自动改到最近的非锁定轨，否则用新建轨 token。
  - 起始时间：`p.x < 0`（在轨道头区域）→ 0，否则 `time(atX:)`；再吸附（阈值 8，候选含 `start` 与 `start+duration`）。
  - 生成 `ghosts`（多选时首尾相接，逐个 `snapFrame` 累加）；纯文件拖入时用一个 5s 的占位 ghost 并带文件名标签。
  - 返回 `.copy`。
- `performDragOperation`：文件 → 先导入，再按导入结果逐个 `makeClips` 并 `insert`；payload → 直接插入 ghosts；两种情况都 `clearMediaPicks()`（让 Delete 作用于新片段而不是媒体），并把焦点还给画布。

### 9.17 右键菜单（`menu(for:)`，`1166`–`1288`）

**字幕行**：`Edit Caption`（若有命中）/ `Delete Caption(s)` / `Remove Captions from Clip` / 分隔 / `Show|Hide Captions` / `Delete Caption Track`。

**片段上**（按可用性）：
`Split at Playhead`（播放头在片段内）→ `Detach Audio`（选区是链接）→ `Reveal in Media` → （`usesSource` 时）`Freeze Frame at Playhead`（仅视频、非冻结、播放头在片段内）、`Reverse`/`Play Forwards`（非冻结）→ `Speed` 子菜单（`25% 50% 100% 200% 400% 800% 1600% 3000%`，当前值打勾）→ （非音频）`Transition In` / `Transition Out` 子菜单（`None` + 分隔 + `Dissolve`/`Dip to Black`/`Wipe`，有相邻片段时才出现）→ （音频）`Even Out Levels` → （有字幕目标）`Add Captions`（依赖 `Transcripts.available`）/ `Remove Captions` → （有淡变）`Remove Fades` → 分隔 → `Copy Properties` / `Paste Properties`（多组时标题变 `Paste Properties to N Clips`）→ （非音频）`Copy Grade` / `Paste Grade`（同样按数量改标题）→ （视频）分隔 + `Match Sequence to Clip` → 分隔 → `Delete` / `Ripple Delete`。

**空白处**：`Delete Gap`（该处有间隙）/ `Close All Gaps on Track` / 分隔 / `Add Video Track` / `Add Audio Track` /（>1 条轨时）分隔 + `Delete Track`。

### 9.18 标记面板 `MarkerPanel`（`2334`–`2410`）

NSPopover（`behavior = .transient`，`animates = false`，外观跟随主题），`contentSize = fittingSize`，锚点为标尺上标记旗位置（`markerAnchor`，宽 8、高 26），优先朝上（`.minY`）。

| 元素 | 规格 |
|---|---|
| 容器 | `padding(14)`，宽 **270**，底 `Theme.panel`，`VStack(spacing: 12)` |
| 标题 | `MARKER`，`Theme.label()`，`kerning 1.2`，`Theme.textFaint` |
| 时间 | 右上，`Theme.mono(10.5,.medium)`，`Theme.textFaint` |
| 名称框 | 高 30，`padding.horizontal 10`，圆角 7，底 `Theme.bg`，描边 `focused ? text@0.85 : 1pt stroke`；`placeholder "Name"`；输入即重命名；Return 关闭面板 |
| 颜色 | 6 个 15 × 15 圆点，`padding(3)`，选中描边 `text@0.9` 1.5pt；tooltip 为色名首字母大写 |
| 删除 | `trash` 字形 12pt，`Theme.textDim`，22 × 22 |
| 列表（标记 > 1 时） | 分隔线 1pt + `ScrollView`（>7 条才显示滚动条）；行高 26，`HStack(spacing: 9)`：6/7pt 色点 + 名称 `.system(12)` + `Timecode.string`（`mono 10.5`，`textFaint`）；当前行与 hover 底 `Theme.hover`，圆角 5；整块高 `min(count*28, 196)` |
| 出现时 | 名称框自动聚焦 |

### 9.19 画布常量总表（可调项）

| 常量 / 字面量 | 值 | 含义 | 位置 |
|---|---|---|---|
| `PlayheadView.width` | 16 | 播放头视图宽 | `TimelineCanvas.swift:14` |
| 播放头顶/肩/尖 | 5 / 13 / 19 | 旗形纵坐标 | `:23` |
| 播放头圆角 / 半宽 | 3 / 5.5 | | `:23` |
| `SkimLineView.width` | 8 | skim 线视图宽 | `:45` |
| skim 线 alpha | 0.55 | | `:53` |
| 片段圆角上限 | 7 | `min(7, w/2)` | `:1921` |
| 片段垂直 inset | 2 | `insetBy(dx:0, dy:2)` | `:1906` |
| 片段水平 inset | `min(0.5, w/4)` | | `:1906` |
| 标题条高 | 17 | 顶部暗条 | `:1965` |
| 标题条底色 | `black@0.45` | | `:1964` |
| 片段名起点 | `+8` | | `:1981` |
| 淡变采样段 | 24 | 曲线精度 | `:2016` |
| 淡变填充 / 描边 | `black@0.55` / `white@0.85` | | `:2026`、`:2030` |
| 淡变手柄半径 | 4 / 5.5(hot) | | `:2092` |
| 淡变手柄 y | `r.minY + 8` | | `:2093` |
| 淡变手柄 x 内缩 | 6 | 夹在 `[minX+6, maxX-6]` | `:375` |
| 边缘命中宽度 | `min(7, max(2, w/4))` | | `:445` |
| 增益线命中带 | 3.5 | | `:448` |
| 增益线粗细 | 1 / 2(hot) | | `:2040` |
| 转场斜纹间距 | 7 | | `:1533`、`:1570` |
| 转场块 inset | y+3 / h-6 | | `:1519` |
| 转场圆角 | 4 | | `:1521` |
| 转场边缘命中 | 4 | | `:415` |
| 转场与切点距离下限 | 6 | | `:415` |
| 转场长度范围 | 0.1 ... 5 s | | `:712` |
| 吸附阈值 | 8 / 6 | 默认 / 若干特例 | `:358`、`:513`、`:704`、`:723`、`:820`、`:1349` |
| 移动升级阈值 | 3 pt | pendingMove → move | `:664` |
| 标记拖动阈值 | 3 pt | | `:700` |
| 自动滚动余量 / 上限 | 26 / 34 | | `:1086`、`:1089` |
| 自动滚动帧率 | 1/60 | | `:1097` |
| 缩放滚轮系数 | `exp(dy*0.012)` | | `:1120` |
| 非精确滚轮倍数 | 8（缩放）/ 12（滚动） | | `:1119`、`:1125` |
| 播放跟随边距 | 28 / 回退 48 | | `:317`–`:318` |
| 帧显示上限（胶片条） | 240 | 每片段每遍 | `:2211`、`:2232` |
| 胶片条 alpha | 0.88 | | `:2210`、`:2231` |
| 图片片段 alpha | `alpha * 0.85` | | `:1945` |
| 波形平滑窗口 | 5 | `(j-2..j+2)/5` | `:2306` |
| 波形最小高度 | 0.75 | 静音也留一条线 | `:2309` |
| 波形 headroom | 0.92 | | `:2258` |
| 波形 lift | 2.0 | 均值提升 | `:2258` |
| 波形采样步长 | 1 pt；每 4pt 求一次表 | | `:2259`、`:2264` |
| 字幕块 inset | dy 3；dx `min(0.5, w/4)` | | `:1700` |
| 字幕块圆角 | `min(5, w/2)` | | `:1701` |
| 字幕文字 x 偏移 | 6 | | `:1712` |
| 传值气泡内边距 | 14 × 6 | | `:1648` |
| 传值气泡圆角 | 5 | | `:1652` |
| 播放头气泡内边距 | 12 × 4 | | `:1661` |
| 播放头气泡圆角 | 4 | | `:1664` |
| 标尺刻度阈值 | 86 px | 选档依据 | `:1753` |
| 主刻度线 | `1 × 8`，`ink@0.28` | | `:1765`–`:1766` |
| 细分刻度线 | `1 × 4`，`ink@0.13` | | `:1780`、`:1783` |
| 标尺标签位置 | `(px+5, 5)` | | `:1777` |
| 标记旗尺寸 | 8 × 8（y 4→12） | | `:1801`–`:1805` |
| 标记名偏移 | `(mx+11, 5)`，背板宽 `文本+14` | | `:1797`、`:1809` |
| 标记竖线 alpha | 0.45 | 轨道区 | `:1638` |
| in/out 外压暗 | `black@0.32` | | `:1630` |
| in/out 标尺高亮 | `ink@0.06` | | `:1816` |
| 框选填充/描边 | `accent@0.12` / `accent@0.8` | | `:1621`、`:1623` |
| 落点轨道高亮 | `ink@0.035` | | `:1491` |
| 新轨投放区 | `accent@0.10` | | `:1485` |
| 锁定片段 alpha | 0.45 | | `:1503` |
| 拖拽片段 alpha | 0.82 | | `:1507` |
| ghost alpha | 0.55 | | `:1510` |
| 空时间轴提示 | 11.5，`Theme.NS.hint`，V1 带居中 | | `:1474`–`:1478` |
| 标记面板宽 | 270 / 内边距 14 | | `:2404`–`:2405` |
| 标记面板列表高 | `min(count*28, 196)` | | `:2401` |
| 标记行高 | 26 | | `:2430` |
| 分级缩略图缓存上限 | 600（超出清最旧 300） | | `:2160`–`:2162` |
| 分级立方体维度 | `GradeCube.dimension` / `ClipEffects.adjustDimension` | 色彩查表 | `:2151`、`:2154` |

### 9.20 截断/边界保护清单

- 绘制前统一做「视口剔除」，不要依赖 GPU 裁剪（左侧 `-4`、右侧 `+4` 的松弛量）。
- 片段宽度最小 1pt（`rect(for:)` 的 `max(..., 1)`），字幕块最小 2pt（`max(..., 2)`）。
- 波形/胶片条都设了每遍 240 块上限，避免极端缩放卡死。
- 空 `peaks` 或高度 ≤ 4 时直接不画波形（`2252`–`2254`）。

---

## 10. 导出（`ExportSheet.swift` / `ExportProgress.swift`）

### 10.1 表壳

`SheetStyle`（`ExportSheet.swift:6`–`15`）：`background = sheet`、`field = sheetField`、`fieldHover`、`fieldStroke`、`label = sheetLabel`、`text = Theme.text`、`divider = ink@0.08`、`radius = 8`。

布局：`padding.horizontal 24`、`top 20`、`bottom 22`；标题 `Export`（`.system(16,.semibold)`，`padding.bottom 16`）；两列 `HStack(spacing: 20)`：左 `form` 宽 **284**，竖分隔 1pt，右 `summaryColumn` 宽 **388**；底 `footer`。

### 10.2 左列 `form`（`ExportSheet.swift:91`–`210`）

`VStack(spacing: 8)`，每行 `row(title)`：标题 `.system(11.5)`，`Theme.sheetLabel`，宽 **84** 左对齐。

| 行 | 控件 | 说明 |
|---|---|---|
| `Filename` | 输入 + 后缀 | 输入 `fixedSize`，后缀 `Text("." + settings.fileExtension)` 用 `padding.leading -4` 紧贴；整体 `padding.horizontal 11`，高 `fieldHeight = 28`，`sheetField(focused:)`，`clipped()`；点任意处聚焦 |
| `Location` | `FolderButton` | 路径用 `abbreviatingWithTildeInPath`，`lineLimit(1)`，头部截断；右侧 `folder` 字形 12pt；悬停时底变 `Theme.hover`；tooltip「Choose where exports are saved」 |
| `Range` | `SheetMenu` | 仅当有 in/out 范围时出现：`In to out · <长度>` / `Whole timeline` |
| `Format` | `SheetMenu` | `MP4 Video`（`film`）/ `WAV Audio`（`waveform`）/ `FCPXML Timeline`（`chevron.left.forwardslash.chevron.right`，仅设置里启用时） |
| `Resolution` | `SheetMenu` | 仅视频：`Source (W × H)`、`4K (…)`、`1440p`、`1080p`、`720p`（括号里是实际像素，竖屏时按短边命名） |
| `Shape` | `SheetMenu` | `Sequence shape` / `Vertical 9:16` / `Square 1:1` / `Portrait 4:5`；换 shape 时重置 reframe 到中心 |
| `Codec` | `SheetMenu` | SDR：`H.264` / `HEVC`；HDR 项目固定显示 `HEVC · HDR (HLG)`，并给一条说明 `H.264 can't carry HDR. For an SDR file, set the sequence to SDR.` |
| `Quality` | `SheetMenu` | `High` / `Web` |
| `Audio` | `SheetMenu` | 视频时含 `No audio` + 分隔 + 4 档响度；WAV 时只有响度档 |
| （XML 替代） | 说明文字 | `For Final Cut Pro and DaVinci Resolve. References original media files on disk without rendering.`（`.system(11)`，`sheetLabel`，`padding.top 4`） |

响度档（`ExportSheet.swift:77`–`79`）：`As mixed`（nil）、`−14 LUFS · web, YouTube`、`−16 LUFS · podcasts`、`−23 LUFS · broadcast`。
`fieldHeight = 28`（`ExportSheet.swift:87`）。

### 10.3 右列 `summaryColumn`（`ExportSheet.swift:214`–`277`）

- 预览框：宽 388，高 `(388*9/16).rounded()`，圆角 9；视频时是独立 `AVPlayer` 播放层（`PlayerLayerView`，`videoGravity = .resizeAspect`），音频时中央 `waveform` `.system(30,.light)`（`Theme.textFaint`）。
- 播放层：`onTapGesture` 播放/暂停；`isPlaying || hovering` 时底部出现 `ScrubBar`（高 22，`padding.horizontal 10`，`padding.bottom 6`，底为向上渐隐黑）；中央始终显示 `play.fill`/`pause.fill` `.system(26,.bold)` 白色 + 阴影（半径 6），hover 放大 1.08。
- 裁剪框（输出比例不同于序列时）：外区 `black@0.6`（even-odd），保留窗白描边 1.5pt，拖动改 `reframe`（夹在边界内），悬停 `openHand` 光标。
- 高于序列的导出：左上角胶囊 `arrow.up.left.and.arrow.down.right`（9.5）+ `Upscaled from <短边>p`（`.system(11,.medium)`），色 `#F2F2F0`，底 `black@0.55`，圆角 5，`padding(8)`。
- 统计行（`HStack(spacing: 0)`，左右两端对齐，`horizontal padding 4`）：

| 格式 | 三段 |
|---|---|
| 视频 | `display W × H` · `fpsLabel(fps)` · `doc ~NN MB` |
| 音频 | `waveform 48 kHz · 24-bit` · `doc ~NN MB` |
| XML | `FCPXML 1.10` · `W × H · fps` · `doc N clips` |

分隔用 `statDivider`：`ink@0.14`，1 × 13。
- `stat` 行：图标 `.system(11.5)` + 文本 `.system(11.5)`，色 `sheetLabel`。
- XML 摘要盒（`xmlSummaryBox`）：`padding(14)`，圆角 8，底 `sheetField`，描边 `sheetFieldStroke`；标题 `FCPXML 1.10 TIMELINE`（`.system(10,.semibold)`，kerning 1.1）+ 右侧总时长（`Theme.mono(11)`）；三行摘要：`N video tracks · N clips`、`N audio tracks · N clips`、`Cuts, transforms, speed, dissolves, audio levels`（有标记时追加 `, N markers`）；底部说明 `Editroom-only effects (color grades, voice isolation, speed ramps) don't transfer via XML.`（`.system(10.5)`，`sheetLabel@0.8`）。
- 体量估算（`ExportSheet.swift:337`–`348`）：`bits = 视频码率 + (含音频 ? 256000 : 0)`；音频 `48000*24*2`；`MB = bits * 时长 / 8 / 1e6`；≥1000 显示 `~%.1f GB`，否则 `~%.0f MB`（最小 1）。

### 10.4 页脚与校验

- 左：失败文字（`.system(11.5)`，`#FF7A6B`）。
- 右：`PillButton("Cancel", prominent:false, large:true, shortcut:.cancelAction)`、`PillButton("Export", prominent:true, large:true, shortcut:.defaultAction)`，后者 `disabled(project.duration <= 0)`。
- Esc 关闭整表（`onExitCommand`）。
- 导出前校验：同名文件 → `EditroomAlert`「Replace “x.mp4”? / A file with this name already exists in <folder>.」（`Replace` / `Cancel`）；WAV 但无音频 → 失败文字 `There's no audio on the timeline.`；FCPXML 但空时间轴 → `There's nothing on the timeline.`。

### 10.5 `SheetMenu`（`ExportSheet.swift:748`–`779`）

高 28（默认参数 30，但调用处都传 28），`padding.horizontal 11`，`sheetField(hovering:)`；文本 `.system(11.5,.medium)`，`SheetStyle.text`，`lineLimit(1)`；`chevron.down` `.system(8.5,.bold)`，`sheetLabel`。

### 10.6 `ScrubBar`（`ExportSheet.swift:670`–`701`）

轨道 `Capsule` 白@0.25 高 3（hover/拖拽 4），已播段白色，播放头 `Theme.accent` 宽 2、高 9（hover 12），`offset(x: x-1)`。

---

## 11. Magic 弹窗与 `MentionField`

### 11.1 `MagicPopover`（`MagicPopover.swift:7`–`192`）

`VStack(alignment: .leading, spacing: 0)`，`padding(14)`，宽 **380**，底 `Theme.panel`。

- `AITabs`：`HStack(spacing: 2)`，`padding(3)`，圆角 9，底 `Theme.bg`。
- `AITab`（Claude / ChatGPT / Local）：高 26，圆角 6；选中底 `Theme.raised` + 描边 `ink@0.10`；文字 `.system(11.5,.semibold)`；色 `on||hover ? Theme.text : Theme.textDim`；图标 `AppLogo(size: 15)`（Local 用 `apple.logo` `.system(12.5,.semibold)`，15 × 15，`offset(y: -1.5)`）。

内容分支（按状态，顺序即判定优先级）：

| 状态 | 标题 | 正文 | 按钮 |
|---|---|---|---|
| 刚连上 | `<Kind> is connected` | Claude：`Tell it what to make. You can disconnect any time in AI Agents.`；ChatGPT：`Tell it what to make. To edit from the ChatGPT app as well, quit and reopen it once.` | `Continue`（prominent） |
| 未安装 | `Get the <Kind> app` | Claude：`Claude edits for you through the Claude app on this Mac. Install it, then come back to connect.`；ChatGPT：`ChatGPT edits for you through Codex in the ChatGPT app on this Mac. Install it, then come back to connect.` | `Download <Kind>`（prominent） |
| Claude 等待授权 | `Finish in the Claude app` | `Claude is asking whether to add Editroom. Click Install there and this updates by itself.` | `Cancel` / `Open Claude again` |
| 未连接 | `Connect <Kind>` | Claude：`Let Claude edit for you, with your Claude plan. Nothing is shared until you ask it to make an edit.`；ChatGPT：`Let ChatGPT edit for you, with your ChatGPT plan. It works through Codex in the ChatGPT app.` | `Connect <Kind>`（prominent）+ 下方 `No API key needed`（`.system(10.5)`，`textFaint`）；失败时追加一行错误（`.system(11)`，`#E5735C`） |
| 已连但不可运行 | `Open Claude Code once` | `Magic uses Claude Code, which comes with the Claude app. Open the Claude app's Code tab once, then come back.` | `Open Claude` |
| 可用 | `PromptForm` | 见 11.2 | — |
| Local（无 kind） | `What should change?` / `What should it make?` | 提示框 + `Apple Intelligence` 行（`apple.logo` 10pt + `.system(11,.medium)`，`Theme.textDim`）+ `PlanNote("On this Mac")` | `Make it`（prominent） |

`Centered` 步骤（`MagicPopover.swift:269`–`295`）：logo `padding.bottom 9`；标题 `.system(13,.semibold)`；正文 `.system(11.5)`，`Theme.textDim`，居中，`lineSpacing 2`，`padding.bottom 12`；整体 `padding.horizontal 10`/`vertical 6`。

### 11.2 `PromptForm`（`MagicPopover.swift:298`–`380`）

- 标题 `.system(13,.semibold)`，`padding.bottom 8`。
- 右上：`IdeasMenu`（`lightbulb`）+ `HistoryMenu`（`clock.arrow.circlepath`），都是 `MenuIcon` 24 × 24。
- `PromptBox`（见 11.3）+ `padding.bottom 11`。
- 底部：`ModelChip` + `EffortChip`（`HStack(spacing: 5)`）+ `PlanNote("Uses your <Kind> plan")`；右侧 `PillButton("Make it")`。

**Ideas 文案（原文，逐条）**

`Create`（无剪辑时）/ `Improve`（已有剪辑时）+ `Sound`：

| 组 | 名称 | 图标 | 填入的提示词（节选原文） |
|---|---|---|---|
| Story | `book` | `Make the best story you can from this footage: a clear beginning, middle and end, the strongest moments where they land hardest, and shots left to breathe where it matters.` |
| Highlight reel | `sparkles` | `Make a 30 to 60 second highlight reel of the best moments, cut to the beat of the music, opening on the strongest shot and ending on a bar.` |
| Timelapse | `timer` | `Make a timelapse over the music: speed the footage up, cut out the dead space where nothing changes, keep the moments where something happens, and end on the strongest shot.` |
| Vlog | `person.wave.2` | `Make an engaging vlog, up to 8 minutes: hook in the first few seconds, keep the parts where someone is talking or something happens, cut pauses, retakes and repeats, and add short titles to mark each part.` |
| Vertical reel | `iphone` | `Make a fast, punchy 15 to 30 second vertical video for Reels and TikTok: 1080 by 1920, a hook in the first second, quick cuts on the beat.` |
| Tighten it | `scissors` | `Make this shorter so people keep watching: open on the strongest moment, cut the slow starts and ends of shots, and drop weak or repeated shots.` |
| Cut to the beat | `metronome` | `Recut this to the beat of the music: cuts on beats, the biggest moments on bar starts, and end on a bar.` |
| Smooth it out | `wind` | `Smooth this out: fix jumpy cuts, add a dissolve only where the scene changes, even out the sound, and fade in and out.` |
| One look | `camera.filters` | `Give it one consistent look: the same warm film grade on every shot, matched in brightness so it feels like one film.` |
| Find music | `magnifyingglass` | `Find music that suits this video and add it to the timeline. Make sure the music is royalty free and does not require attribution.` |
| Music and levels | `music.note` | `Pick the best music in my Media for this edit, cut so the music and pictures land together, keep voices clear over it, and fade in and out.` |

Local 版 Ideas 文案更短（`MagicPopover.swift:387`–`406`）：`Tighten it`→`Make it shorter and faster.`；`Cut to the beat`→`Cut it to the beat of the music.`；`One look`→`Give every shot the Film print look.`；`Clean it up`→`Take out repeats and weak shots, and trim long shots.`；`Quick cut`→`Make a new quick cut of the best moments, to the beat.`；`30-second highlight`→`Make a fast 30 second highlight cut to the beat.`；`Vertical reel`→`Make a 20 second vertical video, fast.`；`Timelapse`→`Speed every shot up 8x, over the music.`；`Slow and calm`→`Make a calm 60 second cut.`；`Even out levels`→`Make all audio clips the same output level.`

### 11.3 `PromptBox`（`MagicPopover.swift:569`–`721`）

| 项 | 值 |
|---|---|
| 高度 | `baseHeight = 66`，`maxHeight = 198`；实际高 = `min(198, max(66, 文本测量高))` |
| 底 | 圆角 8，`Theme.field`，描边 `Theme.stroke` |
| 内边距 | 文本与外框 `vertical 9`，`horizontal 10`（placeholder 同） |
| placeholder | 有剪辑：`Describe what to change (length, pace, look, music, vertical), or leave this empty to improve the edit.`；无剪辑：`Describe the video you want (length, pace, look, music, vertical), or leave this empty for the best cut.`（Local 分支）；Claude/ChatGPT 分支的 placeholder 见 `338`–`342`（`Describe what to change, or leave this empty and <Kind> will make the best video it can from your Media.` 等） |
| 字体 | `.system(12.5)`，`Theme.text` |
| 自动聚焦 | 出现时成为 first responder，光标在末尾 |
| ↑/↓（无 @ 列表） | 召回历史提示词：空框按 ↑ 取最近一条，再按 ↑ 更早，↓ 往回，回到底为空白 |
| Return | 发送（有 @ 列表时 Return/Tab 是「选中项」） |
| ⇧Return | 换行 |
| Esc | 关 @ 列表（列表开着时） |
| 初始内容 | 有选中片段时预置 `@selected `；否则空 |

**@ 列表 `MentionList`**（`MagicPopover.swift:868`–`923`）：行高 **25**，最多显示 **7** 行；容器高 `min(count, 7.5) * 25 + 6`；圆角 8，底 `Theme.raised`，描边 `stroke`；行内 `HStack(spacing: 7)`：可选 7 × 7 色点 + `"@" + name`（`.system(12,.medium)`）+ `Spacer` + 详情（`.system(11).monospacedDigit()`，`Theme.textFaint`）；行高 24，`padding.horizontal 8`，圆角 5，选中底 `ink@0.08`；行距 1，外 `padding(3)`。

**@ 可指向的对象**（按输入前缀）：`@selected`、`@playhead`、`@in-out`、`@media:`、`@folder:`、`@clip:`、`@marker:`；再加 `@<素材名>` 直接匹配。`@media:`/`@folder:`/`@clip:`/`@marker:` 选中后**不加空格**（继续列列表）。

**`MentionField`**（`MentionField.swift`）：`NSTextView` 包在 `NSScrollView` 里，`drawsBackground=false`，`importsGraphics=false`，`allowsUndo=true`，关掉智能引号/破折号/文本替换；`textContainerInset = .zero`，`lineFragmentPadding = 5`；正文 12.5，提及部分 12.5 **bold**（同色，仅加粗）；`in-out` 这类时间表达也加粗（`MagicTimes.recognised`）。`@` 回溯上限 **60** 字符且不跨行，且 `@` 前一个字符不能是字母数字。

### 11.4 `MagicNoteView`（`MagicPopover.swift:1004`–`1066`）

- 宽 **340**，`padding(14)`，底 `Theme.panel`，`VStack(spacing: 10)`。
- 头部：`AppLogo(18)` 或 `apple.logo`；名称 `.system(12,.semibold)`；`note.detail` `.system(11)`，`Theme.textFaint`。
- 正文：Markdown 解析（inline only），`.system(12.5)`，`lineSpacing 2`，链接 tint `#8AB4FF`，可选中文本；空内容显示 `Done.`。
- 按钮：`Undo`（有改动时，非 prominent）+ `Spacer` + `Done`（prominent，`.defaultAction`）。
- 键盘：`Space` 播放/暂停（透明按钮挂 `.space`），`Esc` = 关闭。

### 11.5 `HistoryMenu` / `HistoryList`

- 菜单首项为 `History` 段头；无记录时 `Prompts you send show up here.`（禁用）。
- 列表视图（`HistoryList`）：宽 **330**，行高 = `字体行高 × 行数 + 8`，最多 2 行、每行约 **34** 字符（`HistoryMenu.wrapped`），超出加 `…`；右侧胶囊徽标显示来源 tab 名（高 18，圆角 9，底 `labelColor@0.1`）；hover 用系统 `selectedContentBackgroundColor` 圆角 4（inset 5/1）；tooltip = 全文。
- 打开位置：`MenuAnchor.gap = 12`（菜单默认上浮约 3.5pt，故留 12 使其贴住按钮下沿）。

---

## 12. 设置 `SettingsView`（`SettingsView.swift`）

窗口 600 × 640，底 `Theme.panel`；自绘 tab 行（`padding.vertical 6`，`spacing 2`，下方 `Divider` 用 `Theme.stroke`）；每个 tab 是「图标 + 名称」竖排：图标 `.system(20)`（28 × 26），名称 `.system(13)`，`padding.horizontal 10`/`vertical 5`，圆角 8，选中底 `ink@0.10`、hover `ink@0.05`。

| Tab | 图标 | 内容 |
|---|---|---|
| `General` | `gearshape` | `Theme`：5 个主题预览块（高 56，圆角 8，外层描边选中 `Theme.accent`/hover `ink@0.25`，2pt；`padding(3)`；名称 `.system(11.5, selected ? .semibold : .regular)`；Auto = 左亮右暗各半，用 `RightHalf` 遮罩）· `View`：`Media`（Thumbnails/List）、`Show time as`（`00:00:05:15` / `0:05.50`，等宽） · `Saving`：`Auto-save` 开关 + 动态说明 · `Transcription`：`Speech language`（`Automatic` + 分隔 + 语言列表，动态说明含不支持语言） · `Export`：`FCPXML timeline` 开关 + 说明 |
| `Shortcuts` | `keyboard` | 见 §14.3 |
| `Magic` | `wand.and.sparkles` | 两个总开关（`Enable Magic`、`Show Magic at work`）+ `AI apps` 列表（App icon 32 × 32 + 名称 `.system(13,.semibold)` + 状态说明 `.system(11.5)` + 右侧按钮：`Get <App>` / `ProgressView` / `Cancel`+`Open Claude Again` / `Disconnect` / `Connect`（prominent）/ `Try Again`）+ `Editing from other apps`（`Let AI apps edit in Editroom` 开关、`Connect another AI app` 复制提示词块、错误行、`Working now:` 实时客户端列表（色点 7 × 7 + 名称）） |
| `Updates` | `arrow.down.circle` | `Software Update` 卡（`Installed version`、`Last checked`、`Check for updates automatically` checkbox（tint `rgb(0.557,0.557,0.541)`）、`Check for Updates…`、不可用时说明）+ `Release Notes` 卡（说明 + `View GitHub Releases`） |

通用件：`PageTitle`（`.system(20,.semibold)`，`padding.top 4`/`bottom 16`）；`SectionLabel`（`Theme.label()`，kerning **1.4**，`Theme.textFaint`）；`SettingsSection`（标题 + 圆角 10 的 `Theme.field` 盒，描边 `Theme.stroke`，`spacing 7`）；`SettingsRow`（`HStack(spacing: 14)`，`padding.horizontal 14`/`vertical 10`，标题 `.system(13)`，说明 `.system(11)` `Theme.textDim`）；`Card`（`padding(16)`，圆角 12，底 `Theme.field`）；`ToggleRow`（`padding(14)`，圆角 9，标题 `.system(13,.semibold)`，说明 `.system(11.5)`，`spacing 3`）。

`ThemePreview`（`SettingsView.swift:337`–`395`）是按调色板画的编辑器缩略图：标题栏 `h*0.11`、分割线 `h*0.56`、左栏 `w*0.22`、查看器 `w*0.42`（恒为黑）、右栏 `w*0.22`、时间轴标尺 `h*0.07`、三条轨道行 `h*0.1`、播放头 1.5pt `accent`。

---

## 13. 原生弹窗与窗口级拖放

### 13.1 `EditroomAlert`（`EditroomAlert.swift`）

- 继承 `NSAlert`，`runModal` 前丢弃「打开前就排队的点击/按键」，避免误响一声。
- 居中到主窗口：`x = 窗口 midX - w/2`，`y = 窗口 midY + 窗口高*0.1 - h/2`（略高于正中）。
- 弹窗期间在主窗口上盖一层 `ClickCover`（`NSPanel`，`.borderless + .nonactivatingPanel`，`worksWhenModal = true`，底色 `black@0.002` —— 完全透明会把点击漏下去），使点击不响而静默吞掉。
- 主按钮文字强制黑色（`NSColor.black`），字号沿用系统。
- 用于：导出覆盖确认、Local 读不懂请求、导入错误等。

### 13.2 `WindowDropCatcher`（`WindowDrops.swift`）

- 全窗覆盖的 `NSView`，`hitTest` 只在「鼠标按下 且 不是 Editroom 自己的点击/拖拽」时返回自己（`29`–`43`）。
- 路由：拖到时间轴或其轨道头 → 交给 `TimelineCanvas.draggingEntered/Updated/Exited/performDragOperation`；否则落在媒体库（`model.importDropHover = true`，返回 `.copy`）。
- `prepareForDragOperation`：在时间轴上问时间轴，否则 `accepts`。
- 放下时：`sender.animatesToDestination = true` 且把所有 `imageComponentsProvider` 置为 `[]`（拖影立即消失，直接进 Media）。
- 文件 promise（Photos/Mail）优先于文件 URL。

---

## 14. 快捷键

### 14.1 机制（`App/Shortcuts.swift` + `ContentView.swift:133`–`256`）

- 键位模型：`KeyCombo{key, command, shift, option, control}`；命名键：`space(49)`、`delete(51)`、`forwardDelete(117)`、`left(123)`、`right(124)`、`down(125)`、`up(126)`、`home(115)`、`end(119)`、`return(36)`、`tab(48)`、`pageUp(116)`、`pageDown(121)`。
- 显示顺序（组合键前缀）：`⌃ ⌥ ⇧ ⌘`，然后键名；`Space / ⌫ / ⌦ / ← / → / ↑ / ↓ / Home / End / ↩ / ⇥ / Page Up / Page Down`，字母大写。
- 裸键（space/V/C/箭头…）由本地 `NSEvent` 监视器统一处理，**只在编辑窗口**、且当前不是文本输入、且没有 sheet/popover 时生效（`176`–`185`）。
- 文本框里：既是菜单快捷键又能打字的键（S、R、K、⌫…）直接交给窗口输入。
- 菜单项自己带的 ⌘ 快捷键不在这里重复执行（避免闪两次）。
- `Esc`（keyCode 53，无修饰键）：`viewerOnly` 时退出全屏；否则清空三种选择 + 回到 `.move` 工具（`187`–`195`）。

### 14.2 动作全表（49 个动作，原文标题 + 默认键位 + 是否出现在菜单）

| # | 动作（`ShortcutAction`） | 标题（原文） | 默认键位 | 分组 | 菜单 |
|---|---|---|---|---|---|
| 1 | `new` | `New` | `⌘N`, `⌘T` | File | ✓ |
| 2 | `open` | `Open…` | `⌘O` | File | ✓ |
| 3 | `save` | `Save` | `⌘S` | File | ✓ |
| 4 | `saveAs` | `Save As…` | `⌘⇧S` | File | ✓ |
| 5 | `importMedia` | `Import Media…` | `⌘I` | File | ✓ |
| 6 | `export` | `Export…` | `⌘E` | File | ✓ |
| 7 | `closeTab` | `Close` | `⌘W` | Tabs | ✓ |
| 8 | `previousTab` | `Show Previous Tab` | `⌘⇧[` | Tabs | ✓ |
| 9 | `nextTab` | `Show Next Tab` | `⌘⇧]` | Tabs | ✓ |
| 10 | `undo` | `Undo` | `⌘Z` | Edit | ✓ |
| 11 | `redo` | `Redo` | `⌘⇧Z` | Edit | ✓ |
| 12 | `playPause` | `Play / Pause` | `Space` | Playback | ✗ |
| 13 | `stepBack` | `Back One Frame` | `←` | Playback | ✗ |
| 14 | `stepForward` | `Forward One Frame` | `→` | Playback | ✗ |
| 15 | `previousEdit` | `Previous Edit` | `↑`, `⇧←` | Playback | ✗ |
| 16 | `nextEdit` | `Next Edit` | `↓`, `⇧→` | Playback | ✗ |
| 17 | `goToStart` | `Go to Start` | `Home` | Playback | ✗ |
| 18 | `goToEnd` | `Go to End` | `End` | Playback | ✗ |
| 19 | `loop` | `Loop Playback` | `L` | Playback | ✗ |
| 20 | `fullScreenViewer` | `Full Screen Viewer` | `F` | Playback | ✗ |
| 21 | `selectTool` | `Select Tool` | `V`, `A` | Tools | ✗ |
| 22 | `cutTool` | `Cut Tool` | `C` | Tools | ✗ |
| 23 | `split` | `Split at Playhead` | `⌘K` | Clip | ✓ |
| 24 | `addDissolve` | `Add Dissolve` | `⌘D` | Clip | ✓ |
| 25 | `detachAudio` | `Detach Audio` | `⌘⇧L` | Clip | ✓ |
| 26 | `duplicate` | `Duplicate` | `⌘⇧D` | Clip | ✓ |
| 27 | `freezeFrame` | `Freeze Frame` | `⌥F` | Clip | ✓ |
| 28 | `reverse` | `Reverse` | `⌥R` | Clip | ✓ |
| 29 | `copyProperties` | `Copy Properties` | `⌥⌘C` | Clip | ✓ |
| 30 | `pasteProperties` | `Paste Properties` | `⌥⌘V` | Clip | ✓ |
| 31 | `copyGrade` | `Copy Grade` | `⌘⇧C` | Clip | ✓ |
| 32 | `pasteGrade` | `Paste Grade` | `⌘⇧V` | Clip | ✓ |
| 33 | `delete` | `Delete` | `⌫`, `⌦` | Clip | ✓ |
| 34 | `rippleDelete` | `Ripple Delete` | `⇧⌫`, `⇧⌦` | Clip | ✓ |
| 35 | `rippleTrimStart` | `Ripple Trim Start to Playhead` | `Q` | Clip | ✓ |
| 36 | `rippleTrimEnd` | `Ripple Trim End to Playhead` | `W` | Clip | ✓ |
| 37 | `addText` | `Add Text` | `⌃T` | Clip | ✓ |
| 38 | `revealInMedia` | `Reveal in Media` | `⇧F` | Clip | ✓ |
| 39 | `addMarker` | `Add Marker` | `M` | Mark | ✓ |
| 40 | `setIn` | `Set In` | `I` | Mark | ✓ |
| 41 | `setOut` | `Set Out` | `O` | Mark | ✓ |
| 42 | `clearInOut` | `Clear In and Out` | `⇧X` | Mark | ✓ |
| 43 | `zoomIn` | `Zoom In` | `⌘=`, `=`, `⇧+` | View | ✓ |
| 44 | `zoomOut` | `Zoom Out` | `⌘-`, `-` | View | ✓ |
| 45 | `zoomToFit` | `Zoom to Fit` | `⌘0`, `⇧Z`, `\` | View | ✓ |
| 46 | `snapping` | `Snapping` | `S` | View | ✓ |
| 47 | `sticky` | `Sticky Edges` | `R` | View | ✓ |
| 48 | `skimming` | `Skimming` | `K` | View | ✓ |
| 49 | `audioScrubbing` | `Audio Scrubbing` | `⇧S` | View | ✓ |

> `menu(_:)` 只把「带 ⌘ 或 ⌃ 或 ⌥ 或 单字符键」且不是 `delete/rippleDelete` 的键交给菜单（`Shortcuts.swift:283`）；`Delete`/`Ripple Delete` 的 `⌫`/`⇧⌫` 虽无修饰键，也显示在菜单上。

### 14.3 各视图里额外出现的 `keyEquivalent` / 键处理

| 位置 | 键 | 行为 | 来源 |
|---|---|---|---|
| 媒体面板右键菜单 | `⌘I` | Import Media… | `LibraryView.swift:247` |
| `MagicNoteView` | `Space` | 播放/暂停（note 不关） | `MagicPopover.swift:1051` |
| `MagicNoteView` | `Esc` | 关闭 note | `MagicPopover.swift:1058` |
| 导出表 | `.cancelAction` / `.defaultAction` | Cancel / Export | `ExportSheet.swift:433`–`434` |
| 导出表 | `Esc` | 关闭整表 | `ExportSheet.swift:73` |
| `PromptBox` | `↑`/`↓` | 历史提示词召回（无 @ 列表时） | `MagicPopover.swift:678` |
| `PromptBox` | `Return`/`Tab` | 选中 @ 项；Return 无列表时发送 | `MagicPopover.swift:684`–`694` |
| `PromptBox` | `⇧Return` | 换行 | `MentionField.swift:157` |
| `PromptBox` | `Esc` | 关 @ 列表 | `MentionField.swift:160` |
| 搜索框（媒体） | `Esc` | 清空 + 失焦 | `LibraryView.swift:274` |
| 各数值输入（`ParamRow`/`FrameSizeFields`） | `↑`/`↓`，`⇧`×10 | 步进 | `InspectorView.swift:3605`–`3632` |
| 各数值输入 | `Return` | 提交 | 多处 |
| 各数值输入 | `Esc` | 撤销输入 | 多处 |
| 快捷键录制 | 任意键 | 绑定；`Esc` 取消 | `SettingsView.swift:409`–`421` |
| 时间轴画布 | `⌘A` | 全选（`selectAll(_:)`） | `TimelineCanvas.swift:1143` |
| 时间轴画布 | `⌘C` / `⌘X` / `⌘V` / `⌫` | 复制/剪切/粘贴/删除片段 | `TimelineCanvas.swift:1148`–`1162` |
| 色轮 / 亮度线 | 双击 | 复位为中性 | `InspectorView.swift:2438`、`2510` |
| 增益线（片段） | 双击 | 音量归零 | `TimelineCanvas.swift:637`–`641` |

### 14.4 设置页快捷键面板（`ShortcutSettings`）

- 搜索框高 30，圆角 8，底 `Theme.field`，`magnifyingglass` 11pt。
- 分组顺序：`File, Tabs, Edit, Playback, Tools, Clip, Mark, View`；组内是圆角 9 的 `Theme.field` 盒。
- 行高 **34**，`padding.horizontal 12`，`RoundedRectangle(7)` hover/录制底 `ink@0.05`；标题 `.system(12.5)`；被改过 → 5 × 5 圆点 `Theme.accent`；录制中 → `Press keys…`（`.system(11.5,.semibold)`，`padding.horizontal 10`，高 22，胶囊 `accent@0.25` + 描边 `accent@0.8`）；无键 → `None`；否则键帽列表。
- 右键：`Change Shortcut` / `Remove Shortcut` / `Restore Default (<keys>)`。
- `Play / Pause` 下插入 `SkimPlayRow`：`↳  While skimming, play from`（`.system(12)`，`Theme.textDim`）+ `Playhead` / `Skimmer` 分段，高 34。
- 底部条高 52：左侧提示（`Click a shortcut to change it. Right-click for more.` / `Press the new shortcut, or Esc to cancel.` / 冲突提示 `<combo> was <action>'s shortcut, so <action> no longer has it.`），右侧 `Restore Defaults`（禁用条件 `keys.changed.isEmpty`）。

---

## 15. 交互状态机（触发顺序 + 视觉反馈）

### 15.1 选择（时间轴）

```
mousedown 空白
  ├ 无 ⇧ → selection = []（同时 releaseCaptions）
  └ 有 ⇧ → 保留，进入 marquee(base = 当前选择)
marquee 拖动
  → 与框相交的未锁定片段入选
  → 若一个片段都没框到，且字幕块有相交 → 改选字幕（避免二者互相抢）
  → 最后统一 unlocked(linked(ids))：选中视频会带上其链接音频
mousedown 片段 body
  ├ 无 ⇧ 且未选中 → 选中整个 link 组
  ├ 有 ⇧ → 组内异或，且不进入拖拽
  └ 无 ⇧ 且已选中 → 保持选择，进入 pendingMove
```

视觉：选中 → 1.5pt `Theme.NS.selection` 描边（暗色白、亮色近黑）；未选中悬停 → 1.0pt 白@0.6。

### 15.2 多选后的批量语义

| 操作 | 批量规则 |
|---|---|
| 拖拽移动 | `linked(selection)` 全组一起；跨轨按「同类轨道相同索引差」整体平移 |
| 修剪 | 「所有选中片段的**同一侧**边」一起动（不限轨道、不要求对齐），限制取交集 |
| 拖动淡变/增益 | 只作用于被抓的那一个片段 |
| 检查器改参数 | 作用于所有选中片段（音频行只作用于音频，视频行只作用于视频） |
| 复制/粘贴属性 | 见 §15.7 |

### 15.3 拖拽移动（时间轴）

触发序列：`mousedown` → `pendingMove`（位移 < 3pt 不动）→ 超过 3pt → `move` → 每次 `mouseDragged` 重算 → `mouseUp` 提交。

视觉反馈逐帧：

1. 原位置片段保留（因为 `overrides` 画在上面，`alpha 0.82`）。
2. 光标 `closedHand`（⌥ 时 `dragCopy`）。
3. 吸附命中 → 白线 1pt + 上下两个 ⌀6 点（`ink@0.9`）+ 触觉反馈。
4. 目标轨道行 → `ink@0.035` 铺底高亮；落到「新建轨道」区 → `accent@0.10`。
5. 靠近视口边缘（26pt 内）→ 自动滚动，速度 4–34 pt/tick（60Hz）。

提交：`resolveOverlaps(keeping: 移动过的 id)` —— 即「移动过来的片段优先占位，被压到的片段按规则让位」。

⌥ 复制：原片段不移动、不隐藏；`mouseUp` 时把 overrides 当副本插入（相对最小 start 归零后 `placed(at:)`）。

### 15.4 修剪

| 阶段 | 普通 | Sticky（吸附相邻） |
|---|---|---|
| 判定 | 边缘 7pt（窄片段按 `w/4`）内按下 | 同，但 `sticky` 开且（右边 或 左边有邻居/不在片头） |
| 拖动 | 边跟手 + 吸附 + `trimLimits` 夹取 | 边跟手；头修剪保持 start 不变（吃内容），尾修剪带着后面贴着的片段一起走 |
| 反馈 | 白 3.5pt 边条；被修剪剪到哪一帧就在查看器显示该帧（标签 `In`/`Out`）；气泡显示新**时长** | 同上；被卡住时整块 `alert@0.16` + 该侧 3.5pt 红条 + 描边变红（1.5pt），首次触发一次轻反馈 |
| 结束 | 写回 + `resolveOverlaps` | 同上 |

### 15.5 切割

| 方式 | 顺序 |
|---|---|
| 切刀工具点击 | 悬停时算切点（吸附 6pt + 帧对齐，且距两端 > `0.5/fps`）→ 白色 1.5pt 预览线 → 点击立即 `split` → 清 `cutHover` |
| `⌘K` / 工具条 `Split` | 对选中片段在播放头处切（不可切则不动） |
| 右键 `Split at Playhead` | 仅当播放头严格在片段内时可用 |

### 15.6 波纹删除

- `⇧⌫` 或右键 `Ripple Delete` → `deleteSelected(ripple: true)`。
- 删除后同轨后续片段整体左移，闭合间隙。
- 相关的还有：右键空白 `Delete Gap`（删该处间隙）、`Close All Gaps on Track`。
- 视觉：无二次确认，直接执行（可 `⌘Z` 撤销）。

### 15.7 属性/调色复制粘贴

- 小节 `⋯` 的 `Copy <Section>` 把整节值存进 `model.sectionCopies[key]`；`Paste <Section>` 施加到所有可写的选中片段（一个撤销步）。
- 全局：`⌥⌘C` / `⌥⌘V`（Copy/Paste Properties）、`⌘⇧C` / `⌘⇧V`（Copy/Paste Grade）。
- `Paste Grade` 会**展开并滚动到** `Color`、`Hue/Saturation`、`Levels` 三节（`InspectorView.swift:642`）。

### 15.8 音频电平（片段）

| 交互 | 顺序 |
|---|---|
| 悬停增益线 | 命中 3.5pt → 光标 `resizeUpDown`，线变白 1.0 / 2pt |
| 拖动 | `db = gainDB(startNorm + Δy/height)`，`≤ -59.5 → -60`；气泡显示 `formatDB`；实时写入（`live(autoCommit: false)`） |
| 双击 | 立即 `gainDB = 0` |
| 结束 | `commitLive()`（一个撤销步） |
| 轨道头 `GainPill` | 横向拖动 0.15 dB/pt，夹 `-60...12`；点击可输入 |

### 15.9 淡变

- 悬停手柄（仅已设置的淡变才有手柄）→ 光标 `pointingHand`。
- 拖动：`fadeIn = clamp(snapFrame(t - start), 0, duration - fadeOut)`（淡出对称）。
- 气泡实时显示 `%.2fs`。
- 两者重叠时更长者在上层并优先接收点击。
- 未设置的淡变没有手柄 → 片段两端永远是修剪热区（这是刻意的设计，见 `TimelineCanvas.swift:429`–`431`）。

### 15.10 选择状态互相排斥

- 选中时间轴片段 → 清 `mediaSelection/folderSelection/incomingSelection`（`EditorModel.swift:59`–`63`）。
- 选中媒体项 → 时间轴 `mouseDown` 时被清（`TimelineCanvas.swift:543`–`545`）。
- 选中字幕 → 清片段选择与非字幕焦点（`EditorModel.swift:58`）。

---

## 16. 设计稿交叉校验（`design/*.html`）

只用于核对「源码没写死但视觉上明确」的数值。与源码一致处直接采用；不一致处以源码为准并标注。

| 量 | 设计稿值 | 源码值 | 采用 |
|---|---|---|---|
| 窗口宽 | `1480`（`redesign-mock.html:17`） | `WindowRoot.width = 1480` | 一致 |
| 上区三列 | `260 / 1fr / 320`（`:32`） | 库 252 / 弹性 / 检查器 320 | 检查器一致；库用 252 |
| 顶栏高 | `44`（`:22` 的 `.bar` 与 `:17` 的 grid 首行） | TabStrip 28（工具条整体由系统定高） | 源码优先 |
| 时间轴工具条高 | `42`（`:115` `.tl` grid 首行） | `44` | 源码 |
| 标尺高 | `26`（`:94`、`:125`） | `26` | 一致 |
| 轨道头宽 | `176`（`:125`） | `176` | 一致 |
| 轨道行高 | `56`（`:131`） | 运行时 62（`TimelineViewState.rowHeight` 默认，可 30–110） | 源码 |
| 片段圆角 | `8`（`polish-mock.html:39`）/ `5`（`accent-mock.html:41`） | `min(7, w/2)` | 源码 |
| 片段内缩 | `top/bottom 6`（`polish:39`） | `dy 2` | 源码 |
| 选中描边 | `inset 0 0 0 1.5px var(--text)`（`polish:40`） | 1.5pt `selection` | 一致 |
| 输入框/分段圆角 | `8`（`redesign:38` 搜索、`:117` 分段） | 8 | 一致 |
| 工具键 | `30 × 24`，圆角 `6`（`redesign:118`） | 30 × 24，圆角 6 | 一致 |
| 芯片按钮高 | `24`，圆角 `7`（`redesign:120`） | 24，圆角 7 | 一致 |
| 播放键 | `46`（`redesign:71`） | 46 | 一致 |
| 电平段 | `2px` 段 + `1px` 间隙、宽 `4`（`redesign:75`–`77`） | 段 2 / 间隙 1 / 宽 4 | 一致 |
| 搜索结果框 | `30` 高、圆角 `8`、底 `field`、`1px` 描边（`redesign:38`） | 搜索框高 **26** | 源码 |
| 媒体项缩略 | `72 × 41`，圆角 `5`（`redesign:41`） | `thumbWidth` 自适应 64–104，圆角 5 | 近似，用自适应 |
| `--lane` | `#141414`（`polish:8`、`accent:4`） | `0x0D0D0D` | 源码 |
| `--line` / `--line2` | `#222` / `#2E2E2E` | 由 `ink@strokeAlpha` 合成 | 源码 |
| 时间轴底 | `var(--bg)`（`redesign:115`） | `Theme.bg` | 一致 |
| 波形填充 | `rgba(220,220,216,.78)`（`polish:258`） | `rgba(0.80,0.80,0.78,0.7)` | 源码 |

设计稿里有、源码中**没有对应实现**的（属未来方向，重写时不要当既有规范）：`.gridov` 斜纹网格叠加、`.heads` 三段式抬头栏、`.pad`/`.ring` 的旋钮美学、`.job` 的横向进度任务胶囊、检查器 `readouts` 大数字仪表。

---

## 17. 待确认清单（读代码无法定论，需运行/看截图）

1. **`screenshot.webp` 实际截图**：本规格未看图（按任务要求只当存在）。所有「视觉重量」判断（例如 1.5pt 选中边框在 Retina 上的观感、波形白/绿的对比强度）需对着截图或实机复核。
2. **`Theme.p.panel == 0x111111` 的特判**：`Hairline.solidColor` 用「panel 值等于 dark 的 panel」来判定主题，属于隐式耦合；如果 future 主题出现同值会误判。需确认重写时是否改为显式主题枚举判断（建议改）。
3. **`laneAlt`**：字段存在但当前绘制路径未使用（只在 `Palette` 里）。确认是否为历史遗留，或应实现为「交替行底色」。
4. **`TimelineLayout.fixedHeight`**：定义了但画布里没有直接引用（实际用 `zone`/`divider` 逐段拼）。确认是否有外部（如行高自适应）依赖。
5. **`rootTrack` 系 `AddTrackButton` 与 zone 的实际点击热区**：`TrackHeaders` 与画布的 zone 高都是 26，但画布 `lane(atY:)` 把 `cy < videoZoneY + zone` 判为 `newVideo`，两者边界落在 `gap` 上是否 1pt 错位，需实机点一下确认。
6. **`rowWindow` / `rowsWorld` / `minScrollY` / `rowAnchor`**：这几个量在 `EditorModel` 里（不在 UI 目录），本规格只记录了它们被 `RowScaleBar` 使用的方式与量纲，未逐行核对公式；重写前需读 `EditorModel.swift` 对应实现。
7. **`fitRows()` / `clampView()` / `zoomToFit()` / `zoom(by:)` 的具体公式**：同上，属模型层；本规格只覆盖「何时调用」。
8. **`project.snapTargets(excluding:)` 的完整目标集**（是否含标记、in/out、素材起点等）：需读 `Project.swift`。本规格只确认了「调用处还会额外并上 `playhead`」。
9. **`project.carried(by:)` / `fits(_:)` / `trimBlockers(_:)` / `makeRoomForTransitions` / `resolveOverlaps`**：sticky 修剪与移动的落位细节由它们决定，本规格只描述了调用次序与视觉结果。
10. **`ClipKind.trackKind` 与 `TrackToken` 的物化时机**（`materializeTokens()`）：需要模型层确认 token 到真实轨道的插入位置（尾部？上方？）。
11. **`Transcripts.available` / `unsupportedLanguage` / `captionsWaiting`**：字幕相关文案的出现时序依赖转录任务状态，需运行确认三种文案的切换点。
12. **Magic 的 `MagicShow` / `MagicThinking` 覆盖层**：`MagicMarks` 的 `selected/left/right/gain/fadeIn/fadeOut` 由 show 驱动，但 show 的编排（何时高亮哪个）不在 UI 目录，未覆盖。
13. **`AgentApp` / `AgentConnect` 的状态机**（`missing/ready/waiting/connected/working/failed`）与 Magic 弹窗分支的对应：本规格只记录了 UI 侧的文案与按钮，状态迁移需读 `MCP/AgentConnect.swift`。
14. **`ExportQueue` 的 `progress/timeLeft/waiting/holdOpen`** 计算与 `ExportQueue.Item.status` 的完整枚举（本规格只覆盖了 UI 显示的五种文案）。
15. **`updates.running` / `canCheck`** 的含义（Updates 面板里「此构型不检查更新」的判定条件）。
16. **`MediaTree` / `MediaFolder.isFolder`** 的路径语义（文件夹层级、`label` 的拼接方式）：影响 `MediaTitle` 与 `PlaceLine` 的显示文本。
17. **`MCPTools.color(for:)`** 返回的具体颜色（设置页 `Working now:` 的圆点）。
18. **`LocalBrain.available`** 为假时的具体原因文案（`unavailableReason`）。
19. **`Project.minClip` 与 `TrimLimits` 在音频片段上的实际下限**：trim 限制由 `project.trimLimits` 给出，本规格只记录了 `minDur = max(1/60, 1/fps)` 这一处。
20. **字体实际可用性**：`FontPicker` 列的是 `NSFontManager.availableFontFamilies`（系统全部字体）。Rust 重写要用系统字体枚举 + `@font-face` 策略，需先定字体栈。
21. **`Cursors.cut` 的位图观感**：自绘 NSImage（15pt 符号 + 2px 阴影）在 Retina 下是否清晰，需实机看。
22. **`Behavior: 播放中拖动播放头`**：`scrub` 会调 `model.scrub`，是否在播放中暂停/接管，需运行确认。
23. **`keyboardShortcut(.space)` 在 note 弹窗里与全局 Space 的优先级**：可能出现「播放两次」的风险，需实机验证。
24. **`EditroomAlert` 的 `ClickCover` 在 0.002 alpha 下的可点击性**：依赖 macOS 合成行为，重写时若无对应机制需改用真正的 modal 吞事件层。

---

## 18. 交付建议（Rust 落地顺序）

1. 先实现 `Palette` + `Theme` 的解析（含 auto → dark/light）与字体常量——这是所有数值的源头。
2. 实现 `TimelineLayout`（纯函数，可单测：给定 project + rowHeight 断言每行 y/height）。
3. 实现 `TimelineViewState`（pps 夹取、scroll 夹取、rowHeight 夹取）+ `zoom/scroll` 公式。
4. 实现画布的「几何层」（`x(t)`/`time(atX)`/`rect(for:)`/`band(for:)`/`lane(atY:)`/`hit(at:)`）——这一步用单测覆盖，不需要渲染。
5. 再实现绘制（按 §9.3 的顺序，逐层可开关，便于 diff 截图）。
6. 交互层（§9.10–9.14）按状态机逐个实现，每个状态单独可测（注入鼠标序列，断言 `overrides`/`selection`）。
7. 面板外壳（库/检查器/预览/工具条），最后接快捷键与菜单。
8. 用 `design/redesign-mock.html` 的 1480×940 尺寸做像素对照校准（尤其 176 / 26 / 44 / 15 这几个数）。




