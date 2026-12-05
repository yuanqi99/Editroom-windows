# cpui 0.1.3 API 手册

> 来源：`D:\剪辑软件\cpui` 源码（workspace version `0.1.3`，edition 2024，rust-version 1.89，见 `Cargo.toml:8-9`）。
> 每条签名后括注 `文件:行号`。路径相对 `crates/cpui/src/`，除非写明 `cpui-render/` 或 `cpui-icons/`。
> 本文只记录源码事实；凡推断处标「推断」。

---

## 0. 阅读约定

**立即模式**：`App::ui` 每帧重新描述整棵界面树，组件在写下的那一行返回交互结果；本帧布局在描述完后才计算，所以位置取自上一帧（`lib.rs:1-55`，`docs/zh-CN/design.md:42`）。输入改变状态时同一帧会重建到稳定，因此「点按钮改后面某个标签」不会晚一帧。

**三层 API**（`lib.rs:46-49`）：
1. 应用层：`App` / `Ui` / 组件 / `Style` / `Theme`。
2. 宿主层：`Context` / `Input` / `FrameOutput` / `Offscreen`（自建事件循环、测试、离屏渲染）。
3. 绘制层：`cpui_render::Frame` / `FontSystem`。

**长度单位**：逻辑像素（logical px）。物理像素 = 逻辑 × `ui.scale_factor()`（`ui.rs:857`）。

**必读的两个坑**：
- 未调用 `children()` 的容器**仍参与布局**，只是没有内容（`docs/zh-CN/layout.md:38`）。
- `w_fill()` 只在父容器有剩余空间时生效；父容器 `Sizing::Fit` 时没有剩余空间（`docs/zh-CN/layout.md:64`）。

---

## 1. 最小可运行骨架

### 1.1 Cargo.toml

```toml
[package]
name = "editroom"
version = "0.1.0"
edition = "2024"
rust-version = "1.89"

[dependencies]
# 发布版：cpui = "0.1.3"
cpui = { path = "D:/剪辑软件/cpui/crates/cpui", features = ["png", "jpeg", "i18n", "word-break"] }
cpui-render = { path = "D:/剪辑软件/cpui/crates/cpui-render" }   # 仅在要用 Stroke / rounded_rect 等时直接依赖
cpui-icons  = { path = "D:/剪辑软件/cpui/crates/cpui-icons", features = ["std"] }

[profile.release]
opt-level = 3
```

Windows 上不加下面一行会先弹一个控制台窗口（`docs/zh-CN/distribution.md:31`）：

```rust
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
```

features（`Cargo.toml:34-44`）：

| feature | 作用 | 说明 |
|---|---|---|
| `png` | `Bitmap::from_png` | Windows/Linux/macOS 目标本身已硬依赖 `png`（`Cargo.toml:58-60`） |
| `jpeg` | `Bitmap::from_jpeg` | 加 `zune-jpeg` |
| `i18n` | `cpui::i18n` + `t!` 宏 | 加 fluent-bundle / fluent-syntax / fluent-langneg / unic-langid |
| `word-break` | 泰/老/高棉/缅甸按词折行 | 词典约 +1.1 MB，默认关（`Cargo.toml:40-42`） |

`default = []`（`Cargo.toml:35`）——默认不启用任何 feature。

### 1.2 最小程序

```rust
use cpui::{App, Options, Ui};

#[derive(Default)]
struct Editor { name: String }

impl App for Editor {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().p(16).gap(8).children(|ui| {
            ui.heading("EditRoom");
            ui.text_input(&mut self.name).placeholder("项目名");
            if ui.button("新建").primary().clicked() { /* … */ }
        });
    }
}

fn main() -> Result<(), cpui::Error> {
    cpui::run(Options::new("EditRoom").size(1280, 800), Editor::default())
}
```

### 1.3 `App` trait 的完整方法列表（`app.rs:55-126`）

```rust
pub trait App: 'static {
    /// 本帧的界面。唯一必需的方法。
    fn ui(&mut self, ui: &mut Ui<'_>);                                        // app.rs:57

    /// 绘制由 Ui::custom_area 声明的区域。tag 原样回传，用于区分多个区域。
    /// 默认空实现。
    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) { … }    // app.rs:60
    //  rect = 节点完整矩形（逻辑像素，窗口坐标）；裁剪已在 frame 内设好，
    //  实际调用为 frame.within(visible, |f| app.paint(key, f, rect))（paint.rs:363）

    /// 用户关闭窗口时询问；返回 false 保留窗口。
    /// 默认 true。macOS 上 Quit / ⌘Q / Dock 会逐个窗口询问，全都同意才退出。
    fn close_requested(&mut self, window: Window) -> bool { true }            // app.rs:70

    /// 启动时、被 Waker 唤醒时、有窗口关闭后运行，且在没有任何窗口时也运行。
    /// 默认：没有窗口就退出。
    fn update(&mut self, app: &mut AppControl<'_>) {                          // app.rs:121
        if app.windows().is_empty() { app.quit(); }
    }
}
```

只有这 4 个钩子，没有 `on_start` / `on_frame` / `on_resize`。

### 1.4 `cpui::run` 与相关入口（`app.rs`）

```rust
pub fn run(options: Options, app: impl App) -> Result<(), Error>;                     // app.rs:1027
pub fn run_in_background(options: Options, app: impl App) -> Result<(), Error>;      // app.rs:1075
//  ↑ 无窗口常驻（托盘/菜单栏应用）；默认 update 会立刻退出。
//  Android: pub fn run(android: AndroidApp, options: Options, app: impl App) -> Result<(), Error>  // app.rs:1114
```

`run` 的退出条件：所有窗口关闭（默认 `update`）或调用 `ui.quit()` / `AppControl::quit()`。

### 1.5 `AppControl`（在 `update` 里用，`app.rs:142-287`）

```rust
pub fn windows(&self) -> &[Window];                                  // app.rs:186
pub fn reopened(&self) -> bool;                                      // app.rs:203  仅 macOS Dock 重开
pub fn open_window(&mut self, window: Window, options: Options);     // app.rs:218
pub fn close_window(&mut self, window: Window);                      // app.rs:233  不问 close_requested
pub fn focus_window(&mut self, window: Window);                      // app.rs:253
pub fn quit(&mut self);                                             // app.rs:267
pub fn waker(&self) -> Waker;                                       // app.rs:284
```

### 1.6 `Waker`（跨线程请求重绘，`app.rs:315-350`）

```rust
pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Waker;   // app.rs:328
pub fn wake(&self);                                            // app.rs:347
// 取用：ui.waker()（ui.rs:727）、AppControl::waker()（app.rs:284）
// 语义：wake 后先跑 App::update，再绘制已打开的窗口（app.rs:297-299）
```

### 1.7 `Options` 全部字段（`app.rs:421-469`）与全部 setter（`app.rs:502-977`）

字段（pub，可直接改；文档说明「字段可能增加」，结构体字面量请用 `..Options::default()`）：

```rust
pub title: String                    // "CPUI"
pub size: (f32, f32)                 // (800.0, 600.0)   内容区逻辑尺寸
pub position: Option<(f32, f32)>     // None
pub min_size: Option<(f32, f32)>
pub max_size: Option<(f32, f32)>
pub resizable: bool                  // true
pub fullscreen: bool                 // false
pub always_on_top: bool              // false
pub decorations: bool                // true   系统标题栏与边框
pub transparent: bool                // false  透明窗口
pub click_through: bool              // false  指针穿透
pub focused: bool                    // true   打开时取键盘焦点
pub skip_taskbar: bool               // false  仅 Windows
pub integrated_title_bar: bool       // false  仅 macOS
pub icon: Option<Bitmap>
pub appearance: Appearance           // System
pub text_scale: TextScale            // System
pub themes: (Theme, Theme)           // (Theme::light(), Theme::dark())
pub fonts: FontSet
pub keymap: Keymap                   // 只用主窗口的
pub locale: Locale                   // Locale::en()
pub zoom: f32                        // 1.0，0.5–3.0
// #[cfg(wasm32)] pub canvas: Option<String>
```

setter 全表：

| 方法 | 签名 | 行 |
|---|---|---|
| `new` | `(title: impl Into<String>) -> Options` | `app.rs:513` |
| `size` | `(width: impl Length, height: impl Length) -> Options` | `app.rs:553` |
| `position` | `(x: impl Length, y: impl Length) -> Options` | `app.rs:569` |
| `min_size` | `(width: impl Length, height: impl Length) -> Options` | `app.rs:585` |
| `max_size` | `(width: impl Length, height: impl Length) -> Options` | `app.rs:601` |
| `resizable` | `(resizable: bool) -> Options` | `app.rs:617` |
| `fullscreen` | `(fullscreen: bool) -> Options` | `app.rs:633` |
| `always_on_top` | `(always_on_top: bool) -> Options` | `app.rs:652` |
| `decorations` | `(decorations: bool) -> Options` | `app.rs:676` |
| `transparent` | `(transparent: bool) -> Options` | `app.rs:700` |
| `click_through` | `(click_through: bool) -> Options` | `app.rs:720` |
| `focused` | `(focused: bool) -> Options` | `app.rs:740` |
| `skip_taskbar` | `(skip_taskbar: bool) -> Options` | `app.rs:757` |
| `integrated_title_bar` | `(integrated: bool) -> Options` | `app.rs:777` |
| `icon` | `(icon: Bitmap) -> Options` | `app.rs:795` |
| `appearance` | `(appearance: Appearance) -> Options` | `app.rs:811` |
| `text_scale` | `(scale: TextScale) -> Options` | `app.rs:827` |
| `theme` | `(theme: Theme) -> Options`（浅色深色同用一套） | `app.rs:844` |
| `themes` | `(light: Theme, dark: Theme) -> Options` | `app.rs:862` |
| `keymap` | `(keymap: Keymap) -> Options` | `app.rs:884` |
| `locale` | `(locale: Locale) -> Options` | `app.rs:900` |
| `zoom` | `(zoom: f32) -> Options`（钳到 0.5–3，非有限值取 1） | `app.rs:918` |
| `font` | `(font: FontSpec) -> Options`（追加到 `fonts.ui`） | `app.rs:936` |
| `mono_font` | `(font: FontSpec) -> Options` | `app.rs:953` |
| `fonts` | `(fonts: FontSet) -> Options`（整组替换） | `app.rs:974` |
| `canvas` | `(id: impl Into<String>) -> Options`（仅 wasm32） | `app.rs:537` |

辅助类型：

```rust
pub enum Appearance { System, Light, Dark }            // app.rs:368-376，Default = System
pub enum TextScale { System, Fixed(f32) }              // app.rs:394-400，Fixed 取 0.5–3
```

### 1.8 `Error`

```rust
pub struct Error(pub(crate) String);          // app.rs:992   元组结构，字段私有
impl std::fmt::Display for Error            // app.rs:994
impl std::error::Error for Error            // app.rs:1000
```

没有子类型、没有 error kind；只有 `Display` 文本。`Offscreen::new` 与 `run` 都可能返回它。

---

## 2. 布局系统

### 2.1 `Length`（`style.rs:17-50`）

```rust
pub trait Length: Copy { fn px(self) -> f32; }
// 已实现：f32 (22)、f64 (28)、i32 (34)、u32 (40)、usize (46)
```

只有「按逻辑像素换算」一层，没有「spacing 档位」概念。凡签名写 `impl Length` 的地方都可以直接传 `12`、`12.5`、`12u32`。

### 2.2 `Sizing`（`style.rs:73-110`）

```rust
pub enum Sizing {
    Fit,            // 只包住内容
    Grow(f32),      // 先包内容，再按权重分父容器的剩余空间
    Fixed(f32),     // 固定
    Percent(f32),   // 父内容区的比例（0–1）
}
impl Sizing { pub const FILL: Sizing = Sizing::Grow(1.0); }   // style.rs:102
impl<L: Length> From<L> for Sizing                            // style.rs:106（普通长度 = Fixed）
```

**全部变体就这 4 个。** `w(240)` 等价于 `w(Sizing::Fixed(240.0))`。

### 2.3 其它布局枚举

```rust
pub enum Direction { Row, Column, Stack }                      // style.rs:123-132
pub enum Align { Start, Center, End, Between,
                 Stretch, Baseline, Around, Evenly }           // style.rs:147-164
pub struct Edges { pub left: f32, pub right: f32,
                   pub top: f32, pub bottom: f32 }             // style.rs:180-189
impl Edges { fn all(v: impl Length) -> Edges;                  // style.rs:202
             fn xy(x: impl Length, y: impl Length) -> Edges; } // style.rs:222
pub struct Shadow { pub blur: f32, pub offset: f32, pub color: Color }  // style.rs:254-261
```

`Align` 语义（`style.rs:134-145`）：`Between` 只沿主轴有效，`Stretch` / `Baseline` 只沿交叉轴有效，其余位置当 `Start`；交叉轴上 `Around` / `Evenly` 等同居中。

### 2.4 容器入口（`ui/container.rs`）

```rust
pub fn row(&mut self) -> Container<'_, 'a>;                       // container.rs:710  cross = Center
pub fn column(&mut self) -> Container<'_, 'a>;                    // container.rs:726  cross = Start
pub fn grid_cols(&mut self, columns: u32) -> Container<'_, 'a>;    // container.rs:747  等宽列网格
pub fn stack(&mut self) -> Container<'_, 'a>;                     // container.rs:766  层叠
pub fn flow(&mut self) -> Container<'_, 'a>;                      // container.rs:783  整行折行
pub fn grid(&mut self, column_min: impl Length) -> Container<'_, 'a>;  // container.rs:802  按最小列宽自动列数
pub fn container(&mut self, style: Style) -> Container<'_, 'a>;    // container.rs:822  任意 Style
pub fn scroll(&mut self) -> Container<'_, 'a>;                    // container.rs:842  滚动区
pub fn card(&mut self) -> Container<'_, 'a>;                      // container.rs:858  主题化卡片
pub fn skeleton(&mut self) -> Container<'_, 'a>;                  // container.rs:891  骨架占位
pub fn overlay(&mut self, place: Place) -> Container<'_, 'a>;      // container.rs:936  浮层
```

对应的 `Style` 构造器：`Style::row()` `style.rs:402`、`Style::column()` `:475`、`Style::stack()` `:420`、`Style::grid(column_min)` `:489`、`Style::grid_cols(columns)` `:456`。

`row()` 与 `column()` 的差别只有一个：`row` 的交叉轴对齐是 `Center`，`column` 是 `Start`（`style.rs:402-408`、`:355-389`）。

### 2.5 `Container` 的链式方法

**转发给 `Style` 的 54 个**（`container.rs:88-143`，宏 `styled!`，签名与 `Style` 同名方法完全一致）：

```
w h size w_fill h_fill fill min_w max_w min_h max_h
p px py pt pr pb pl padding gap
justify_start justify_center justify_end justify_between justify_around justify_evenly
items_start items_center items_end items_stretch items_baseline
self_start self_center self_end self_stretch
justify_self_start justify_self_center justify_self_end
center flex_row flex_col flex_wrap
aspect_ratio gap_x gap_y layout_priority col_span offset
bg rounded border overflow_hidden shadow ring opacity
```

**Container 独有（26 个）**：

```rust
pub fn style(mut self, style: Style) -> Self;                       // container.rs:161  整体替换
pub fn rounded_sm(self) -> Self;    // :177   theme.radius_sm
pub fn rounded_md(self) -> Self;    // :193   theme.radius
pub fn rounded_lg(self) -> Self;    // :209   theme.radius_lg
pub fn rounded_full(self) -> Self;  // :225   胶囊
pub fn bordered(self) -> Self;      // :240   1px theme.border
pub fn bg_muted(self) -> Self;      // :256
pub fn bg_surface(self) -> Self;    // :272
pub fn shadow_sm(self) -> Self;     // :288
pub fn shadow_md(self) -> Self;     // :304
pub fn shadow_lg(self) -> Self;     // :320
pub fn text_color(mut self, color: Color) -> Self;          // :338  子树文字颜色
pub fn muted(self) -> Self;                                 // :355  muted_foreground
pub fn text_sm(mut self) -> Self;                           // :371
pub fn text_size(mut self, size: impl Length) -> Self;      // :387
pub fn line_height(mut self, height: impl Length) -> Self;  // :406
pub fn disabled(mut self, disabled: bool) -> Self;          // :427  子树禁用
pub fn stick_to_end(mut self) -> Self;                      // :449  滚动区/日志跟随末尾
pub fn drag_window(mut self) -> Self;                       // :469  这块区域可拖动窗口（自绘标题栏）
pub fn when(self, condition: bool, f: impl FnOnce(Self) -> Self) -> Self;             // :486
pub fn when_some<T>(self, value: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self; // :502
pub fn hover(mut self, f: impl FnOnce(Style) -> Style) -> Self;         // :524
pub fn active(mut self, f: impl FnOnce(Style) -> Style) -> Self;        // :543
pub fn focus_within(mut self, f: impl FnOnce(Style) -> Style) -> Self;  // :564
pub fn children<R>(mut self, f: impl FnOnce(&mut Ui<'a>) -> R) -> R;                      // :585
pub fn children_with_response<R>(mut self, f: impl FnOnce(&mut Ui<'a>) -> R) -> (R, Response); // :614
```

`children_with_response` 是「让一块自定义区域能被点击/拖动」的标准手段——它返回 `(闭包结果, Response)`（`container.rs:614`）。

### 2.6 `Style` 的全部链式方法（`style.rs:391-1333`、`:1402-1483`）

构造：`row()` `:402`、`stack()` `:420`、`grid_cols()` `:456`、`column()` `:475`、`grid()` `:489`。

```rust
// 尺寸
fn w(self, width: impl Into<Sizing>) -> Style                               // :508
fn h(self, height: impl Into<Sizing>) -> Style                              // :522
fn size(self, width: impl Into<Sizing>, height: impl Into<Sizing>) -> Style // :537
fn w_fill(self) -> Style    // :551        fn h_fill(self) -> Style    // :564
fn fill(self) -> Style      // :578
fn min_w(self, size: impl Length) -> Style  // :592   fn max_w(self, size: impl Length) -> Style  // :607
fn min_h(self, size: impl Length) -> Style  // :621   fn max_h(self, size: impl Length) -> Style  // :635
// 内边距
fn p  // :649   fn px // :664   fn py // :679   fn pt // :693
fn pr // :707   fn pb // :721   fn pl // :735   fn padding(self, padding: Edges) -> Style // :755
// 间距与对齐
fn gap(self, gap: impl Length) -> Style                                     // :769
fn justify_start / justify_center / justify_end / justify_between
   / justify_around / justify_evenly                                        // :783-856
fn items_start / items_center / items_end / items_stretch / items_baseline   // :1073-1118, :868
fn self_start / self_center / self_end / self_stretch                        // :882-927
fn justify_self_start / justify_self_center / justify_self_end               // :938-969
fn center(self) -> Style                                                    // :1130  main+cross 居中
// 方向与折行
fn flex_row / flex_col / flex_wrap                                           // :1143 / :1157 / :1171
fn gap_x(self, gap: impl Length) -> Style                                     // :982
fn gap_y(self, gap: impl Length) -> Style                                     // :996
fn layout_priority(self, priority: f32) -> Style                              // :1012
fn col_span(self, columns: u32) -> Style                                      // :1026
fn offset(self, x: impl Length, y: impl Length) -> Style                       // :1040  只移位不占位
fn aspect_ratio(self, ratio: f32) -> Style                                     // :1059
// 外观
fn bg(self, color: Color) -> Style                                             // :1188
fn rounded(self, radius: impl Length) -> Style                                 // :1202
fn border(self, width: impl Length, color: Color) -> Style                      // :1219  内描边
fn overflow_hidden(self) -> Style                                              // :1237
fn shadow(self, blur: impl Length, offset: impl Length, color: Color) -> Style   // :1254
fn ring(self, width: impl Length, color: Color) -> Style                        // :1275  外焦点环
fn opacity(self, opacity: f32) -> Style                                         // :1289  子树透明度
// 条件组合
fn when(self, condition: bool, f: impl FnOnce(Style) -> Style) -> Style                      // :1305
fn when_some<T>(self, value: Option<T>, f: impl FnOnce(Style, T) -> Style) -> Style           // :1320
// 主题相关辅助
fn focus_ring(self, theme: &Theme, t: f32) -> Style        // :1417  t 从 0 渐入
fn item(theme: &Theme, lit: f32) -> Style                  // :1457  菜单/列表/树/侧栏的行样式
fn dimmed(self, theme: &Theme, disabled: bool) -> Style     // :1477
```

### 2.7 `Style` 字段（`style.rs:292-353`，pub；`Default` 见 `:355-389`）

```rust
direction: Direction      width: Sizing      height: Sizing
min_width: f32            max_width: f32     min_height: f32      max_height: f32
padding: Edges            gap: f32
main: Align               cross: Align
background: Option<Color> radius: f32        border: Option<(f32, Color)>
clip: bool                shadow: Option<Shadow>   ring: Option<(f32, Color)>
opacity: f32
wrap: bool                column_min: f32
align_self: Option<Align> justify_self: Option<Align>
aspect_ratio: Option<f32> gap_x: Option<f32>  gap_y: Option<f32>
layout_priority: f32      columns: u32        col_span: u32
offset: (f32, f32)
```

`min_*` 压过 `max_*`（`style.rs:299-303`）。

### 2.8 `Rect`（`cpui-render/src/geometry.rs:17-127`）

```rust
pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect      // geometry.rs:39
pub fn right(&self) -> f32        // :52    x + w
pub fn bottom(&self) -> f32       // :65    y + h
pub fn contains(&self, x: f32, y: f32) -> bool   // :82
pub fn intersect(&self, other: Rect) -> Rect     // :97
pub fn inset(&self, dx: f32, dy: f32) -> Rect     // :118
```

### 2.9 `Place` / `Side`（浮层定位，`layout.rs:24-73`）

```rust
pub enum Place {
    Below(Rect),                                        // :27  下方 4px，左对齐
    Anchored { anchor: Rect, side: Side, align: Align }, // :31
    At(f32, f32),                                       // :40  窗口坐标
    Center,                                             // :42
    Fill,                                               // :44
    Edge(Side),                                         // :46
}
pub enum Side { Top, Right, Bottom, Left }               // :63-73，Default = Bottom
```

浮层会被钳在窗口内，与锚点和窗口边缘保持 `FLOAT_GAP = 4.0` 逻辑像素（`layout.rs:93`、`:936-967`）；一侧放不下时自动翻到对侧（`layout.rs:971-1001`）。

### 2.10 SwiftUI → cpui 对照表

| SwiftUI | cpui | 说明 |
|---|---|---|
| `HStack(spacing:)` | `ui.row().gap(8)` | `row` 交叉轴默认 `Center` |
| `VStack(alignment:spacing:)` | `ui.column().items_start().gap(8)` | `column` 交叉轴默认 `Start` |
| `ZStack(alignment:)` | `ui.stack().items_center().justify_center()` | `Stack` 无主轴，`main` 管水平、`cross` 管垂直（`layout.rs:1030-1037`） |
| `Spacer()` | `ui.spacer()` | `ui.rs:1083`，占满剩余空间 |
| `.frame(width:height:)` | `.w(240).h(120)` | `Sizing::Fixed` |
| `.frame(maxWidth: .infinity)` | `.w_fill()` | `Sizing::Grow(1.0)` |
| `.frame(maxWidth: .infinity, maxHeight: .infinity)` | `.fill()` | `style.rs:578` |
| `GeometryReader { geo in … }` | `ui.available_width()`（`ui.rs:1060`）、`ui.window_size()`（`ui.rs:836`）、`ui.scale_factor()`（`ui.rs:857`） | 没有逐子几何代理；需要绝对坐标时用 `Response::rect()` |
| `.padding(.horizontal, 16)` | `.px(16)` | `.p/.px/.py/.pt/.pr/.pb/.pl` |
| `.padding(EdgeInsets(...))` | `.padding(Edges::xy(16, 8))` | |
| `Divider()` | `ui.separator()` | `ui.rs:1099`，1px `theme.border` 满宽 |
| `ScrollView` | `ui.scroll().w_fill().h(200)` | 需要给尺寸；`overflow_hidden` 语义（见 §2.5 与 `docs/zh-CN/layout.md:274`） |
| `ScrollView(.horizontal)` | `ui.scroll().overflow_hidden()` + 行内容 `w` 固定 | 目前不支持同时横竖滚动（`docs/zh-CN/roadmap.md:35`） |
| `.overlay { }` | `ui.stack()` 叠放，或 `ui.overlay(Place::Fill)` / `Place::Anchored` | `Place` 是窗口级浮层 |
| `.background(color)` | `.bg(color)` / `.bg_surface()` / `.bg_muted()` | |
| `.background(.ultraThinMaterial)` | 无材质/模糊；用半透明色 `.bg(Color::hex(0x18181b).alpha(0.6))` | 阴影以外的模糊是路线图项（`roadmap.md:38`） |
| `alignment:` on ZStack | `.items_*()`、`.justify_*()`、`.self_start/center/end()` | |
| `.clipShape(RoundedRectangle(cornerRadius:))` | `.rounded(6).overflow_hidden()` | 圆角本身不裁剪子节点 |
| `.cornerRadius(6)` | `.rounded(6)` | `style.rs:1202` |
| `.shadow(radius:y:)` | `.shadow(12, 2, color)` | 仅 blur+offset+color，无 spread |
| `.opacity(0.5)` | `.opacity(0.5)` | 整子树 |
| `.border(Color, width:)` | `.border(1, color)` | 内描边 |
| `.help("tip")` | `.tooltip("tip")` | `widget.rs:481` |
| `.disabled(true)` | `.disabled(true)`（Element）/ `.disabled(true)`（Container） | |
| `LazyVStack` | `ui.list(count).show(\|ui, i\| …)` | 虚拟化，只建可见行（`list.rs:113`） |
| `ForEach` + `id:` | `for` 循环 + `ui.key(k, \|ui\| …)` | `ui.rs:955` |
| `.fixedSize()` | 默认 `Sizing::Fit` | |
| `.layoutPriority(1)` | `.layout_priority(1.0)` | `style.rs:1012` |
| `.offset(x:y:)` | `.offset(4, -4)` | 只移位、不移动占位（`style.rs:1040`） |
| `.aspectRatio(16/9, contentMode:)` | `.w_fill().aspect_ratio(16.0 / 9.0)` | `style.rs:1059` |
| `.matchedGeometryEffect` | 无 | 用 `ui.animate` / `ui.animate_with` 手动插值 |
| `.onHover` | `.hover(\|s\| s.bg(t.muted))` / `Response::hovered()` | |
| `.rotationEffect` / `.scaleEffect` | 无 | 没有变换矩阵；见 §4 与 §10 |
| `.blur` / `.grayscale` / `.blendMode` | 无 | 见 §10 |

---

## 3. 样式与主题

### 3.1 `Theme` 的结构（`theme.rs:26-116`）

**27 个颜色槽 + 15 个尺寸值 = 42 个 pub 字段**（`theme.rs:26-116`）。

颜色（`theme.rs:27-80`）：

```rust
background           // 窗口背景
foreground           // 正文
surface              // 卡片、输入框等抬起面
muted                // 细微填充：hover、分组、面板
muted_foreground     // 次要文字、占位符
border               // 分隔线、卡片与输入框描边
border_strong        // hover 描边
accent               // 主按钮、选中、光标
accent_hover
accent_active
accent_foreground    // accent 上的文字
secondary            // 中性按钮与徽标
secondary_foreground
danger  danger_hover  danger_active  danger_foreground
success success_foreground
warning warning_foreground
ring                 // 焦点环
shadow               // 阴影
scrim                // 对话框下的遮罩
tooltip  tooltip_foreground
selection            // 选中文字背景
```

尺寸（`theme.rs:84-115`）：

```rust
font_size font_size_sm font_size_heading font_size_title
text_scale                    // 系统文字缩放系数，1 = 基准
radius_sm radius radius_lg    // 4 / 6 / 10
control_height_sm control_height control_height_lg   // 24 / 32 / 40
row_height                    // 28
spacing                       // 8
motion                        // 0.12 秒，0 = 关闭过渡
disabled_opacity              // 0.5
```

默认字号（`theme.rs:659-663`）：macOS `[13, 11, 17, 22]`，其它平台 `[14, 12, 18, 24]`。

**`Theme` 不是 `#[non_exhaustive]`**，但文档明确「字段可能增加」，所以结构体字面量一律用 `..Theme::light()` 收尾（`theme.rs:9`）。

### 3.2 构造与派生

```rust
Theme::light() -> Theme                                     // theme.rs:130
Theme::dark() -> Theme                                      // theme.rs:173
fn is_dark(&self) -> bool                                   // theme.rs:270  按 background 亮度 < 0.5
fn with_base_color(self, base: BaseColor) -> Theme          // theme.rs:289  覆盖整套灰
fn with_accent(self, accent: Color) -> Theme                // theme.rs:392
fn with_font_size(self, size: impl Length) -> Theme          // theme.rs:439
fn with_text_scale(self, scale: f32) -> Theme               // theme.rs:483  0.5–3，可逆
fn text_size(&self, size: impl Length) -> f32               // theme.rs:577  把某个字号按 text_scale 换算
fn with_radius(self, radius: impl Length) -> Theme           // theme.rs:623  sm=2/3r, lg=5/3r
fn compact(self) -> Theme                                   // theme.rs:647  高度 ×0.875、spacing ×0.75
```

`BaseColor`（`theme.rs:738-750`，5 个灰族，默认 `Zinc`）：`Neutral / Stone / Zinc / Gray / Slate`。

`with_accent` 的副作用必须知道（`theme.rs:392-413`）：它同时改写 `accent_hover`（= accent 往黑/白 mix 14–16%）、`accent_active`（mix 28% 或 16%）、`accent_foreground`（亮度 > 0.6 取黑，否则白）、`ring`（accent 带原 alpha）、`selection`（accent 带原 alpha）。**所以「先设 5 个 accent 系颜色，再调 with_accent」会被覆盖**；要保留自己的 hover/active，就最后再手动写回，或干脆不用 `with_accent`。

`with_base_color` 同样会覆盖 `background/foreground/surface/muted/muted_foreground/border/border_strong/secondary/secondary_foreground/tooltip/tooltip_foreground`（`theme.rs:289-341`）。

### 3.3 运行时换主题

```rust
ui.theme() -> Theme                                          // ui.rs:295  当前作用域主题（含窗口 text_scale）
ui.with_theme(theme, |ui| { … })                             // ui.rs:319  只影响闭包内
ui.set_theme(theme)                                          // ui.rs:358  浅色深色同时设为它
ui.set_themes(light, dark)                                   // ui.rs:378
ui.set_appearance(Appearance)                                // ui.rs:400
ui.set_text_scale(TextScale)                                 // ui.rs:423
ui.set_text_antialias(TextAntialias)                         // ui.rs:446
ui.set_zoom(f32)  /  ui.zoom()                               // ui.rs:509 / :490
```

### 3.4 用自定义 hex 颜色精确复刻别家调色板

三层工具，从粗到细：

1. **`BaseColor`**（5 个灰族）——只换灰，最省事。
2. **`with_accent(Color::hex(..))`**——换主色并自动派生状态色。
3. **结构体字面量逐槽赋值**——要 1:1 复刻就只能是这个，也是我们复刻 4 套主题的做法。

```rust
use cpui::{Color, Theme};

/// 我们自己的 38 键调色板（不是 cpui 类型），4 套主题各一份。
struct Palette38 { bg_base: u32, bg_elevated: u32, /* … 共 38 个 u32 … */ }

/// 4 套主题共用一个构造函数：只换 hex 表，界面代码不感知。
pub fn theme_from(dark: bool, p: &Palette38) -> Theme {
    let base = if dark { Theme::dark() } else { Theme::light() };
    Theme {
        // —— 27 个有槽位的键 ——
        background:          Color::hex(p.bg_base),
        surface:             Color::hex(p.bg_elevated),
        muted:               Color::hex(p.bg_muted),
        border:              Color::hex(p.border_subtle),
        border_strong:       Color::hex(p.border_strong),
        foreground:          Color::hex(p.fg_base),
        muted_foreground:    Color::hex(p.fg_muted),
        accent:              Color::hex(p.accent),
        accent_hover:        Color::hex(p.accent_hover),
        accent_active:       Color::hex(p.accent_active),
        accent_foreground:   Color::hex(p.accent_fg),
        secondary:           Color::hex(p.neutral),
        secondary_foreground:Color::hex(p.neutral_fg),
        danger:              Color::hex(p.danger),
        danger_hover:        Color::hex(p.danger_hover),
        danger_active:       Color::hex(p.danger_active),
        danger_foreground:   Color::hex(p.danger_fg),
        success:             Color::hex(p.success),
        success_foreground:  Color::hex(p.success_fg),
        warning:             Color::hex(p.warning),
        warning_foreground:  Color::hex(p.warning_fg),
        // —— 没有独立 hex 的槽：由已有键派生 ——
        ring:      Color::hex(p.accent).alpha(0.28),          // 焦点环 = accent + alpha
        selection: Color::hex(p.accent).alpha(0.22),          // 选中背景 = accent + alpha
        shadow:    Color::hex(0x000000).alpha(if dark { 0.35 } else { 0.07 }),
        scrim:     Color::hex(0x000000).alpha(if dark { 0.6 } else { 0.32 }),
        tooltip:   Color::hex(if dark { p.fg_base } else { 0xffffff }),
        tooltip_foreground: Color::hex(if dark { p.bg_base } else { 0x18181b }),
        // —— 尺寸 ——
        radius_sm: 4.0, radius: 6.0, radius_lg: 10.0,         // 或用 ..base.with_radius(6)
        control_height: 32.0, row_height: 28.0, spacing: 8.0,
        font_size: 14.0, motion: 0.12, disabled_opacity: 0.45,
        ..base            // 其余（含 text_scale、accent 系之外的派生值）沿用基准
    }
}
```

**落到 38 个键的映射策略**（cpui 只有 27 个颜色槽，缺口必须派生）：

| 目标调色板里的键类别 | cpui 槽位 | 说明 |
|---|---|---|
| `bg/base`, `bg/sunken` | `background` | 只有一个窗口底色 |
| `bg/elevated`, `bg/overlay`, `bg/popover` | `surface` | 三个键塌到一个槽：其余用 `.bg(color)` 就地写死，或 `ui.with_theme` 局部换 |
| `bg/muted`, `bg/hover`, `bg/active` | `muted` + `alpha` | `muted` 一个槽，hover/active 用 `muted.alpha(0.5/0.8)`（`Style::item(theme, lit)` 就是这么做的，`style.rs:1457`） |
| `fg/base`, `fg/strong` | `foreground` | |
| `fg/muted`, `fg/subtle`, `fg/placeholder` | `muted_foreground` | 缺口用 `.alpha()` |
| `border/subtle`, `border/default` | `border` | |
| `border/strong`, `border/focus` | `border_strong` / `ring` | |
| `accent/*` 5 个 | `accent`, `accent_hover`, `accent_active`, `accent_foreground`, `selection` | |
| `state/danger|success|warning` 各 2 | 一一对应 | 都只给了 base + on-color，hover/active 需自己派生（`Color::mix`） |
| `overlay/scrim`, `shadow` | `scrim`, `shadow` | |
| `text/on-tooltip` | `tooltip`, `tooltip_foreground` | |
| 剩下的（`disabled/bg`, `disabled/fg`, `focus/ring-width` …） | 无槽 | 用 `dimmed()` + `disabled_opacity`，或写死 |

`Color` 的全部可用操作（`cpui-render/src/color.rs`）：

```rust
pub struct Color { pub r: f32, pub g: f32, pub b: f32, pub a: f32 }
pub const fn hex(rgb: u32) -> Color        // color.rs:39   0xRRGGBB，alpha = 1
pub const fn alpha(self, a: f32) -> Color  // color.rs:58
pub fn mix(self, other: Color, t: f32) -> Color   // color.rs:74  线性插值
```

把 4 套主题喂给应用：

```rust
let light = theme_from(false, &PALETTES[0]);
let dark  = theme_from(true,  &PALETTES[0]);
let options = Options::new("EditRoom").themes(light, dark);
// 运行时换第 2 套：
ui.set_themes(theme_from(false, &PALETTES[1]), theme_from(true, &PALETTES[1]));
```

局部反色（例如预览区固定深色）用 `ui.with_theme(theme_from(true, p), |ui| { … })`（`ui.rs:319`）——它只作用于闭包内节点，窗口主题不变。

---

## 4. 绘制

两条通路，职责不同：

| | `ui.canvas(..).paint(|p| …)` | `ui.custom_area(tag, ..)` + `App::paint(tag, frame, rect)` |
|---|---|---|
| 指令记录 | 记录成 `Cmd`，布局后回放（`canvas.rs:529-533`） | 直接画进 `Frame` |
| 坐标系 | **canvas 左上角为原点**（`painter.rs:93`） | **窗口坐标**，`rect` 是该节点的完整矩形（`paint.rs:363`） |
| 裁剪 | 节点的可见裁剪区（`paint.rs:350-353`） | `frame.within(visible, …)` 已设好（`paint.rs:363`） |
| 能力 | 矩形/圆角/直线/圆/图标/文字/测量 | 全部：位图、多边形、描边、裁剪、变换（位移）、文本度量 |
| 重绘 | 指令与上一帧相同时不重绘（`canvas.rs:533`） | 默认每帧重绘；`.revision(u64)` 不变则不重绘（`canvas.rs:106-108`） |
| 适用 | 进度条、波形、时间线刻度等「命令能表达」的绘制 | 视频帧、大量图元、需要位图 |

### 4.1 `ui.canvas` 与 `Canvas`（`ui/canvas.rs`）

```rust
pub fn canvas(&mut self, width: impl Into<Sizing>, height: impl Into<Sizing>) -> Canvas<'_, 'a>;  // canvas.rs:33
// 普通长度是固定尺寸：ui.canvas(200, 8) 或 ui.canvas(Sizing::FILL, 40)
```

`Canvas` 的方法（`canvas.rs:361-610`）：

```rust
pub fn focusable(self) -> Self;                        // canvas.rs:381  可获焦点（Tab / 点击）
pub fn keys(self, keys: &[Key]) -> Self;                // canvas.rs:402  聚焦时独占这些键
pub fn ime(self) -> Self;                               // canvas.rs:440  接收输入法文本
pub fn aria_role(self, role: accesskit::Role) -> Self;   // canvas.rs:465
pub fn aria_label(self, text: impl Display) -> Self;     // canvas.rs:479
pub fn aria_value(self, text: impl Display) -> Self;     // canvas.rs:494
pub fn aria_range(self, value: f64, min: f64, max: f64) -> Self;  // canvas.rs:510
pub fn rounded(self, radius: impl Length) -> Self;       // canvas.rs:524  裁剪圆角（同时用做焦点环形状）
pub fn paint(self, draw: impl FnOnce(&mut Painter<'_>)) -> Response;  // canvas.rs:553
```

`paint` 的闭包立即执行、只记录命令，返回 `Response`（`canvas.rs:529-553`）。

### 4.2 `Painter` 的**全部**方法（`ui/painter.rs`，共 13 个公开方法）

```rust
pub fn size(&self) -> (f32, f32);                               // painter.rs:140  上一帧布局尺寸；首帧为 0
pub fn response(&self) -> Response;                             // painter.rs:160  本帧该 canvas 的交互结果
pub fn theme(&self) -> &Theme;                                  // painter.rs:177  ⚠ 返回 &Theme，借用会锁住 p
pub fn rect(&mut self, rect: Rect, color: Color);               // painter.rs:194
pub fn rounded(&mut self, rect: Rect, radius: f32, color: Color);  // painter.rs:215
pub fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Color);  // painter.rs:235
pub fn circle(&mut self, center: (f32, f32), radius: f32, width: f32, color: Color); // painter.rs:256  描边圆环
pub fn icon(&mut self, name: IconName, rect: Rect, color: Color);    // painter.rs:280
pub fn text(&mut self, font: Font, at: (f32, f32), text: impl Display, color: Color);  // painter.rs:299  at = 左上角
pub fn measure(&self, font: Font, text: &str) -> f32;            // painter.rs:326
pub fn ime(&self) -> Option<Ime<'p>>;                            // painter.rs:346  仅当 canvas ime() 且有焦点
pub fn ime_caret(&mut self, rect: Rect) -> ();                   // painter.rs:366  给输入法候选框定位
pub fn opaque(&mut self);                                        // painter.rs:385  声明整块不透明，省一次背景填充
```

**Painter 没有的东西**（需要就得走 `custom_area`）：圆弧 / 任意描边路径 / 多边形 / 渐变 / 位图 / 变换 / 裁剪子区域。

必踩的借用坑：`p.theme()` 返回 `&Theme`，之后任何 `p.rect(..)` 都会报 `E0502`。写法固定为

```rust
let t = *p.theme();   // Theme 是 Copy（theme.rs:25）
```

### 4.3 `Font`（`cpui-render/src/text.rs`，从 `cpui::Font` 导出）

```rust
pub struct Font { … }                                  // text.rs:140
pub const fn new(kind: FontKind, size: f32) -> Font;    // text.rs:164
pub const fn ui(size: f32) -> Font;                     // text.rs:182  界面正文字体
pub const fn mono(size: f32) -> Font;                   // text.rs:195  等宽
pub const fn weight(mut self, weight: FontWeight) -> Font;  // text.rs:210
pub const fn bold(self) -> Font;                        // text.rs:225   = weight(700)
pub const fn italic(mut self) -> Font;                  // text.rs:239

pub struct FontWeight(pub u16);                         // text.rs:274  数值字重，450/600 之类都行
pub enum FontKind { … }                                 // cpui-render/src/text/font.rs:41  由 FontSet::add 返回的自定义种类
```

用法：`Font::ui(12.0)`、`Font::mono(11.0).weight(FontWeight(500))`、`Font::ui(13.0).bold().italic()`。

测量：`p.measure(font, "00:00:00")`（Painter）或 `frame.measure(font, s)` / `frame.metrics(font)`（Frame）。

### 4.4 `ui.custom_area` + `App::paint`

声明（`canvas.rs:130`）：

```rust
pub fn custom_area(&mut self, tag: u32, width: impl Into<Sizing>, height: impl Into<Sizing>)
    -> Element<'_, 'a, CustomArea>;
```

`CustomArea` 的链式方法全部长在 `Element` 上（`impl Element<'_,'_,CustomArea>`，`canvas.rs:181-296`）：

```rust
pub fn opaque(self) -> Self;                       // canvas.rs:191  自称不透明，跳过背景填充
pub fn revision(self, revision: u64) -> Self;       // canvas.rs:207  revision 与位置不变则不重绘
pub fn focusable(self) -> Self;                    // canvas.rs:226
pub fn keys(self, keys: &[Key]) -> Self;            // canvas.rs:247
pub fn ime(self) -> Self;                          // canvas.rs:275
pub fn rounded(self, radius: impl Length) -> Self;   // canvas.rs:292
// 另有 Element 通用：aria_role/aria_label/aria_value/aria_range/tooltip/disabled/when/…
```

绘制：

```rust
impl App for Editor {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.custom_area(0, Sizing::FILL, 240).opaque().revision(self.frame_no);   // tag = 0
        ui.custom_area(1, Sizing::FILL, 120);                                     // tag = 1
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        match tag {
            0 => self.paint_preview(frame, rect),
            1 => self.paint_waveform(frame, rect),
            _ => {}
        }
    }
}
```

`revision` 语义（`canvas.rs:106-108`）：只有 revision **或位置**变化才重绘 → 视频播放时把帧号放进去，其它时候传常量即可省掉重绘。

### 4.5 `Frame` 的公开 API 清单（`cpui-render/src/draw/frame.rs`，34 个公开方法）

**查询 / 变换状态**

```rust
pub fn bounds(&self) -> Rect;                       // frame.rs:149  当前裁剪区
pub fn scale(&self) -> f32;                         // frame.rs:278  物理/逻辑像素比
pub fn metrics(&self, font: Font) -> Metrics;        // frame.rs:1213
```

**裁剪 / 透明度 / 位移（作用域式，返回闭包结果）**

```rust
pub fn within<R>(&mut self, clip: Rect, paint: impl FnOnce(&mut Self) -> R) -> R;   // frame.rs:196
pub fn shifted<R>(&mut self, shift: (i32, i32),
                  (x0, y0, x1, y1): (i32, i32, i32, i32),
                  paint: impl FnOnce(&mut Self) -> R) -> R;                          // frame.rs:210
pub fn with_opacity<R>(&mut self, opacity: f32, paint: impl FnOnce(&mut Self) -> R) -> R;  // frame.rs:238
```

**位图**

```rust
pub fn pixels(&mut self, at: (f32, f32), width: u32, height: u32, rgba: &[u8], clip: Rect);   // frame.rs:298
pub fn pixels_scaled(&mut self, rect: Rect, width: u32, height: u32, rgba: &[u8], clip: Rect); // frame.rs:330
```

`pixels` 按 1:1 物理像素贴图（`at` 是逻辑坐标）；`pixels_scaled` 缩放到 `rect`，**最近邻**（`cpui-render/src/draw/canvas.rs:1240`）。

**矩形与面**

```rust
pub fn base(&mut self, rects: &[(Rect, Color)]);                                   // frame.rs:366  底色批量填
pub fn rect(&mut self, rect: Rect, color: Color);                                   // frame.rs:403
pub fn rounded(&mut self, rect: Rect, radius: f32, color: Color);                    // frame.rs:417
pub fn rect_clipped(&mut self, rect: Rect, radius: f32, color: Color, clip: Rect);    // frame.rs:432
pub fn rect_corners(&mut self, rect: Rect, radii: [f32; 4], color: Color, clip: Rect); // frame.rs:450  四角独立
pub fn surface(&mut self, rect: Rect, color: Color);                                 // frame.rs:473  带 alpha 的面
pub fn surface_clipped(&mut self, rect: Rect, radius: f32, color: Color, clip: Rect);  // frame.rs:489
pub fn covered(&self, rect: Rect, radius: f32) -> Covered;                            // frame.rs:534
pub fn rect_except(&mut self, rect: Rect, radius: f32, color: Color, covered: Covered); // frame.rs:552  被遮住的区域跳过
pub fn round_corners(&mut self, rect: Rect, radius: f32, color: Color);               // frame.rs:577
pub fn round_surface_corners(&mut self, rect: Rect, radius: f32, color: Color);        // frame.rs:596
```

**描边与多边形**

```rust
pub fn stroke(&mut self, shapes: &[Stroke], width: f32, color: Color, clip: Rect);   // frame.rs:632
pub fn polygon(&mut self, points: &[(f32, f32)], color: Color, clip: Rect);          // frame.rs:667  仅凸多边形，抗锯齿
```

**阴影**

```rust
pub fn shadow(&mut self, rect: Rect, radius: f32, blur: f32, offset: f32,
              color: Color, covered: Option<Covered>);                               // frame.rs:701
```

**文字**

```rust
pub fn text(&mut self, font: Font, at: (f32, f32), text: &str, color: Color, clip: Rect) -> f32;   // frame.rs:749  at = 左上角，返回下一行 y
pub fn text_in(&mut self, font: Font, (x, baseline): (f32, f32), text: &str,
               range: Range<usize>, color: Color, clip: Rect) -> f32;                              // frame.rs:786
pub fn text_line(&mut self, font: Font, at: (f32, f32), text: &str,
                 dir: Direction, color: Color, clip: Rect) -> f32;                                 // frame.rs:870
pub fn caret_x(&mut self, font: Font, text: &str, dir: Direction, index: usize) -> f32;            // frame.rs:902
pub fn index_at(&mut self, font: Font, text: &str, dir: Direction, x: f32) -> usize;               // frame.rs:919
pub fn selection_spans(&mut self, font: Font, text: &str, dir: Direction,
                       range: Range<usize>, span: impl FnMut(f32, f32));                            // frame.rs:940
pub fn measure(&mut self, font: Font, text: &str) -> f32;                                          // frame.rs:1065
pub fn measure_in(&mut self, font: Font, text: &str, range: Range<usize>) -> f32;                   // frame.rs:1086
pub fn advance(&mut self, font: Font, c: char) -> f32;                                             // frame.rs:1105
pub fn advances(&mut self, font: Font, chars: &[char]) -> Vec<f32>;                                 // frame.rs:1129
pub fn advances_in(&mut self, font: Font, text: &str, range: Range<usize>) -> Vec<f32>;             // frame.rs:1153
pub fn ink(&mut self, font: Font, c: char) -> Option<(f32, f32)>;                                  // frame.rs:1176
```

**`Stroke`（描边几何，`cpui-render/src/draw/canvas.rs:358-411`）**

```rust
pub enum Stroke {
    Line(f32, f32, f32, f32),          // x0, y0, x1, y1，圆头
    Circle(f32, f32, f32),             // cx, cy, r
    Arc(f32, f32, f32, f32, f32),      // cx, cy, r, from, to（弧度，from < to；0 指向右，y 向下）
}
pub fn rounded_rect(rect: Rect, radius: f32) -> [Stroke; 8];   // canvas.rs:398  圆角矩形轮廓
```

自绘图标就靠 `Stroke::Line` / `Arc` 拼 + `frame.stroke(&[…], 1.5, color, clip)`（见 §9）。

### 4.6 裁剪语义小结

- canvas：命令回放时的 `clip` 是节点当帧的**可见裁剪区**（`paint.rs:350-353`），所以滚动区里的 canvas 会被正确裁掉；canvas 自身不会限制坐标——超出部分自然被裁。
- custom_area：`App::paint` 拿到的 `frame` 已经 `within(visible)`（`paint.rs:363`），你在里面再 `frame.within(…)` 可以进一步收紧。
- 容器：`Style::clip`（`.overflow_hidden()`）决定子树裁剪；`rounded()` **不会**裁剪子节点，要圆角裁剪必须 `rounded(r).overflow_hidden()`。
- 坐标：`Frame` 全程窗口逻辑坐标；`Painter` 全程 canvas 局部逻辑坐标。两者不要混。

---

## 5. 图片与视频帧显示

### 5.1 `Bitmap`（`ui/image.rs:30-310`）

```rust
pub struct Bitmap { … }                      // image.rs:30   非预乘 RGBA，行优先；Clone 共享底层 Arc
pub fn from_rgba(width: u32, height: u32, rgba: impl Into<Arc<[u8]>>) -> Option<Bitmap>;  // image.rs:57
pub fn from_png(bytes: &[u8]) -> Result<Bitmap, ImageError>;      // image.rs:96   feature = "png"
pub fn from_jpeg(bytes: &[u8]) -> Result<Bitmap, ImageError>;     // image.rs:152  feature = "jpeg"
pub fn size(&self) -> (u32, u32);                                 // image.rs:185
```

`from_rgba` 的硬性要求：`rgba.len() == width * height * 4`，否则 `None`（`image.rs:57-67`）。

**性能要点（源码原话与依据）**：

1. 「每个新建的 bitmap 都算一张新图，会再画一次；所以跨帧保留同一张，只有像素变了才新建」（`image.rs:12-14`）。key 是全局自增计数器（`image.rs:60-66`），**同一份像素重新包一次也是新 key**。
2. 「画得比原位图小时，按每个尺寸平均一次并保留，只要还显示就复用」（`image.rs:13-14` + `context/images.rs:1-3`）。缓存键是 `(bitmap.key(), 目标物理尺寸)`（`images.rs:17`、`:40`），`retain` 掉本帧未出现的项（`images.rs:108-109`）。
3. 缩放算法：`Bitmap::scaled` 在**缩小的轴**上做面积平均（按 alpha 加权，透明像素不会把边缘压暗），在**放大的轴**上用最近邻（`image.rs:198-201`）；最终贴图 `pixels_scaled` 也是最近邻（`cpui-render/src/draw/canvas.rs:1240`）。
4. 只有当目标物理尺寸**小于**位图尺寸时才建平均副本（`images.rs:37-39`）；1:1 或放大时直接走 `frame.pixels_scaled`。

### 5.2 `ui.image`（`ui/image.rs`）

```rust
pub fn image(&mut self, bitmap: &Bitmap) -> Element<'_, 'a, Image>;   // image.rs:362
pub fn alt(mut self, text: impl fmt::Display) -> Self;                 // image.rs:386  无障碍替代文字
pub fn size(self, width: impl Into<Sizing>, height: impl Into<Sizing>) -> Self;  // image.rs:404
pub fn w(self, width: impl Into<Sizing>) -> Self;                      // image.rs:421
pub fn h(self, height: impl Into<Sizing>) -> Self;                     // image.rs:438
```

绘制路径：`ctx.images.get(bitmap, inner, scale)` 取平均副本（没有则用原位图）→ `frame.pixels_scaled(inner, w, h, rgba, visible)`（`paint.rs:355-359`）。缩放策略由 `Sizing` 决定：给固定尺寸就是拉伸，`Fit` 是位图原始逻辑尺寸。

### 5.3 1080p 实时预览的可行性

先把数算清（1080p = 1920×1080 = 2.07 M 像素，RGBA = 8.29 MB/帧）：

- **8.29 MB/帧 × 60 fps = 497 MB/s** 的纯拷贝量。现代 CPU 的 memcpy 带宽在 20–50 GB/s 量级，占 1–2%，不是瓶颈。
- 渲染侧成本只在**变化区域**：整块预览每帧都变，等于每帧做一次 2.07 M 像素的合成；参考预算表「列表整帧 6K 全屏 0.545 ms / 预算 1.35 ms」（`docs/zh-CN/performance.md:23`）说明 cpui 的合成吞吐远高于此，1080p 全帧合成约在亚毫秒级（推断，需实测）。
- 真正的固定开销在这三处：
  1. `Bitmap::from_rgba` 需要 `Arc<[u8]>`，每帧新建 = 每帧一次 8.29 MB 分配 + 你解码器写入的 8.29 MB；
  2. 新 key 会导致**整块区域**重绘（这正是视频想要的，但也是每帧的上限成本）；
  3. 如果预览控件尺寸 ≠ 帧像素尺寸（任何缩放），`images.rs` 会**每帧**对整张 1080p 做一次面积平均（`images.rs:34-51`，因为 key 每帧都新）。这一步在 2 M 像素上单线程要毫秒级，会直接吃掉帧预算。

结论：

- **实时播放预览走 `custom_area` + `Frame::pixels`，不要走 `ui.image`。**
  理由：`frame.pixels(at, w, h, rgba, clip)` 直接 memcpy 你的缓冲区（`frame.rs:298`），既不分配、也不建缓存、也不做平均；你保留自己的 `Vec<u8>` 复用，画完帧再叠时间码/安全框/选区，全在一个 `paint` 里，并且用 `.revision(frame_no)` 明确控制重绘（`canvas.rs:207`）。
- **`ui.image` 用于静态或低频图像**（缩略图、封面、图标、字幕预览）。它省事、自带无障碍 `alt`，且缩小一次后按尺寸缓存。
- 若一定要用 `ui.image` 播视频，必须满足：预览控件物理尺寸 == 帧像素尺寸（`width*scale == 1920`），这样 `images.rs:37-39` 直接返回、不建平均副本；否则自己缩一次再喂进去。
- 帧率驱动：`ui.request_repaint()`（每帧重绘，`ui.rs:911`）或 `request_repaint_after(Duration)`（`ui.rs:933`）；解码线程完成一帧后调 `waker.wake()`（`app.rs:347`）也能触发。

对照一下官方定位：cpui 的非目标里明确写了「视频、三维视图等需要 GPU 的内容，计划以子图层的方式嵌入」（`docs/zh-CN/design.md:19`），也就是说**没有原生视频播放**，帧数据和播放时钟都得自己做——§5.1–5.3 就是我们要自己接的那一段。

而 `docs/zh-CN/performance.md:45` 的内存模型说明：800×600 @2x 的呈现缓冲是 7.5 MB，窗口可见期间至少常驻一块；1280×800 @2x 则是 16.4 MB，播放时通常再多一到两块。做 4K 预览窗口时要把这个算进预算。

---

## 6. 输入与交互

### 6.1 `Response`（`ui/widget.rs:30-330`）

所有组件最终都能拿到 `Response`（`Element::response()`，`widget.rs:787`；`Container::children_with_response` 返回 `(R, Response)`，`container.rs:614`）。

```rust
pub fn id(&self) -> Id;                    // widget.rs:59
pub fn rect(&self) -> Rect;                // widget.rs:76   上一帧的完整矩形（窗口逻辑坐标）
pub fn focused(&self) -> bool;              // widget.rs:93
pub fn focus_ring(&self) -> f32;            // widget.rs:110  焦点环强度 0–1（渐入）
pub fn hovered(&self) -> bool;              // widget.rs:127
pub fn pressed(&self) -> bool;              // widget.rs:142
pub fn clicked(&self) -> bool;              // widget.rs:160
pub fn clicks(&self) -> u32;                // widget.rs:183  连击次数（三击 = 3），无点击 = 0
pub fn double_clicked(&self) -> bool;       // widget.rs:210
pub fn secondary_clicked(&self) -> bool;    // widget.rs:225  右键
pub fn middle_clicked(&self) -> bool;       // widget.rs:240
pub fn changed(&self) -> bool;              // widget.rs:256  值类型控件（输入框/滑块/开关…）
pub fn submitted(&self) -> bool;            // widget.rs:274  输入框按 Enter
pub fn pasted(&self) -> bool;               // widget.rs:296  输入框里发生粘贴
```

`Element` 上另有同名便捷方法（`widget.rs:805-914`），可以直接 `ui.button("x").clicked()`。

**没有** `dragged()` / `hover_started()` / `hover_ended()` 之类的边沿事件——拖动走 §6.4 的 drag source/target；hover 的连续进度用 `.hover(|s| …)`（`container.rs:524`）或 `ui.animate`。

### 6.2 键盘

```rust
pub enum Key { Backspace, Delete, Insert, Left, Right, Up, Down,
               WordLeft, WordRight, SelectAll, Copy, Cut, Home, End,
               Enter, Tab, Space, Escape, PageUp, PageDown,
               F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12 }   // input.rs:21-86（#[non_exhaustive]，共 32 个）
```

```rust
pub fn key_pressed(&self, key: Key) -> bool;                          // ui.rs:1488  未被聚焦控件/弹层消费才算
pub fn shortcut_pressed(&self, shortcut: Shortcut) -> bool;           // ui.rs:1507
pub fn key_pressed_on(&self, response: &Response, key: Key) -> bool;   // ui.rs:1351  该控件有焦点时才响应
pub fn back_pressed(&self) -> bool;                                   // ui.rs:1368  鼠标侧键/键盘后退
pub fn forward_pressed(&self) -> bool;                                // ui.rs:1384
pub fn input(&self) -> &Input;                                        // ui.rs:1449  本帧原始输入
```

```rust
pub struct Shortcut { … }                                    // input.rs:336
pub fn new(key: impl Into<KeyCode>) -> Shortcut;              // input.rs:432
pub fn command(key: impl Into<KeyCode>) -> Shortcut;          // input.rs:451  ⌘ / Ctrl
pub fn shift(mut self) -> Shortcut;                           // input.rs:470
pub fn alt(mut self) -> Shortcut;                             // input.rs:486
pub fn ctrl(mut self) -> Shortcut;                            // input.rs:501
pub fn parse(text: &str) -> Option<Shortcut>;                 // input.rs:521  解析 "mod-shift-s" 之类
```

`Input` 的全部 pub 字段（`input.rs:662-726`）——需要底层状态时直接读：

```rust
pointer: Option<(f32, f32)>   pressed: bool   released: bool   down: bool
secondary: bool   middle_pressed: bool   middle_released: bool   middle_down: bool
back: bool   forward: bool   cancel: bool
scroll: f32   scroll_x: f32   scroll_notches: bool   touch_scroll: bool   touch: bool
keys: Vec<Key>   shift: bool   command: bool   shortcuts: Vec<Shortcut>
text: String   preedit: String   preedit_cursor: Option<(usize, usize)>
dropped: Vec<PathBuf>   file_hover: bool
file_dialog: Option<(Id, Vec<PathBuf>)>   time: Option<Instant>
```

### 6.3 `actions!` 与 `Keymap`

```rust
cpui::actions! {
    pub enum Command {
        Save = "save",
        Split = "split",
    }
}
// 自动实现 Debug/Clone/Copy/PartialEq/Eq/Hash + Action（action.rs:72-119）
pub trait Action: Copy + Eq + 'static {
    fn name(self) -> &'static str;        // action.rs:45
    fn all() -> &'static [Self];          // action.rs:69
}
```

```rust
pub struct Keymap { … }                                                   // action.rs:162
pub fn new() -> Keymap;                                                   // action.rs:177
pub fn bind<A: Action>(mut self, key: &str, action: A) -> Keymap;          // action.rs:202
pub fn keys<A: Action>(&self, action: A) -> impl Iterator<Item = Shortcut> + '_;  // action.rs:234
pub fn with_overrides<A: Action>(&self, text: &str) -> (Keymap, Vec<KeymapProblem>);  // action.rs:266  ⚠ 需要 turbofish
pub fn to_text<A: Action>(&self) -> String;                               // action.rs:347  生成可编辑的键位文本
pub enum KeymapProblem { … }                                              // action.rs:591
```

`bind` 的键名语法：`"mod-s"`、`"mod-shift-s"`、`"space"`、`"f5"`（`mod` = ⌘/Ctrl；可解析的名字见 `input.rs:88-118`，含 `esc`/`return` 别名）。

`Ui` 侧：

```rust
pub fn action<A: Action>(&self, action: A) -> bool;                 // action.rs:412  本帧该动作是否触发
pub fn trigger<A: Action>(&mut self, action: A);                    // action.rs:451  主动触发（例如菜单项点击）
pub fn set_action_enabled<A: Action>(&mut self, action: A, enabled: bool);  // action.rs:474
pub fn key_for<A: Action>(&self, action: A) -> Option<Shortcut>;     // action.rs:503  显示在菜单右侧
pub fn keymap(&self) -> &Keymap;                                    // action.rs:523
pub fn set_keymap(&mut self, keymap: Keymap);                       // action.rs:546
```

接线范式：`Options::keymap(Keymap::new().bind("mod-s", Command::Save))`（`app.rs:884`）→ `ui.menu_item("保存").action(Command::Save)` → `if ui.action(Command::Save) { … }`。

### 6.4 拖拽：drag source → drop target（`ui/drag.rs`）

```rust
pub fn drag_source<T: 'static>(&mut self, response: &Response, payload: impl FnOnce() -> T) -> bool;  // drag.rs:231
pub fn is_dragging(&self) -> bool;                              // drag.rs:288
pub fn drag_payload<T: 'static>(&self) -> Option<&T>;            // drag.rs:304
pub fn drag_outside_window(&self) -> bool;                       // drag.rs:324
pub fn take_dropped_outside<T: 'static>(&mut self) -> Option<T>;  // drag.rs:341
pub fn drag_preview(&mut self, f: impl FnOnce(&mut Ui<'a>));      // drag.rs:371  跟随指针的预览
pub fn drop_target<T: 'static>(&mut self, response: &Response) -> DropTarget<'_, T>;  // drag.rs:406

pub struct DropTarget<'u, T: 'static> { … }        // drag.rs:53
pub fn hovered(&self) -> bool;                     // drag.rs:75
pub fn payload(&self) -> Option<&T>;               // drag.rs:93
pub fn pointer_relative(&self) -> Option<(f32, f32)>;  // drag.rs:115  指针相对该 target 左上角
pub fn drop(&mut self) -> Option<T>;               // drag.rs:133  本帧在这里松手则交出载荷
```

机制（`drag.rs:206-275`）：按住后指针移动超过阈值（鼠标 `MOUSE_SLOP`／触摸是长按）才算开始拖动，开始后该控件**不会**再触发 `clicked()`；`payload()` 闭包只在拖动开始的瞬间调用一次；Escape 取消；松手在窗口外则走 `take_dropped_outside`（`drag.rs:217`）。`drag_source` 的目标必须是「指针能按下的控件」——按钮，或 `children_with_response` 造的容器（`drag.rs:212-214`）。

**「把片段拖到轨道上」的完整写法**（已验证可编译）：

```rust
ui.list(self.clips.len()).show(|ui, i| {
    let row = ui.container(Style::item(&ui.theme(), 0.0))
        .children_with_response(|ui| { ui.text(&self.clips[i].name); })
        .1;
    ui.drag_source(&row, || DragClip(i));       // 片段被拖起
});

// 轨道：整块作为 drop target
let track = ui.container(Style::column().w_fill().h(80)).children_with_response(|ui| {
    for clip in &self.clips { ui.text(&clip.name); }
}).1;

// ⚠ DropTarget 借住 &mut Ui：先取结果，再碰 ui
let mut target = ui.drop_target::<DragClip>(&track);
let hovered  = target.hovered();
let relative = target.pointer_relative();     // 用它算落点，比用指针绝对值稳
let dropped  = target.drop();
if hovered { ui.set_cursor(CursorIcon::Copy); }
if let Some(DragClip(i)) = dropped {
    let at = ui.pointer().map_or(0.0, |(x, _)| x - track.rect().x);
    self.clips[i].start = at;
}

ui.drag_preview(|ui| {                        // 拖动中的幽灵
    if let Some(DragClip(i)) = ui.drag_payload::<DragClip>().copied() {   // ⚠ 先 copied()
        ui.badge(format_args!("片段 {i}"));
    }
});
```

同窗口内的拖放全在 `drag.rs` 里；**从资源管理器拖进来的文件**是另一条路：`ui.dropped_files()`（`ui.rs:793`）+ `ui.files_hovering()`（`ui.rs:808`）。

### 6.5 滚动（`ui/scroll.rs`）

```rust
pub fn is_scrolled_to_end(&self, area: &Response) -> bool;                 // scroll.rs:53
pub fn scroll_to_end(&mut self, area: &Response);                          // scroll.rs:80
pub fn scroll_offset(&self, area: &Response) -> f32;                       // scroll.rs:107
pub fn set_scroll_offset(&mut self, area: &Response, offset: impl Length);  // scroll.rs:139
pub fn scroll_into_view(&mut self, response: &Response);                    // ui.rs:621
pub fn scroll_to_row(&mut self, list: &Response, row: usize);               // list.rs:145  虚拟列表专用
```

滚动区本身：`ui.scroll()`（`container.rs:842`）。**注意 `children()` 返回的是闭包的返回值，不是 `Response`**——要拿到滚动区的 `Response` 必须用 `children_with_response`（验证时踩到，`container.rs:585` vs `:614`）：

```rust
let (_, area) = ui.scroll().w_fill().h(240).children_with_response(|ui| { … });
let offset = ui.scroll_offset(&area);
ui.set_scroll_offset(&area, 120.0);
if ui.is_scrolled_to_end(&area) { /* “回到底部”按钮隐藏 */ }
```

`Container::stick_to_end()`（`container.rs:449`）让日志类滚动区自动跟随末尾。

### 6.6 缩放与 DPI

```rust
ui.zoom() -> f32                     // ui.rs:490   界面缩放系数（1.0 = 无）
ui.set_zoom(f32)                     // ui.rs:509   0.5–3，立刻生效，物理窗口尺寸不变
ui.scale_factor() -> f32             // ui.rs:857   显示器缩放：物理像素/逻辑像素
ui.window_size() -> (f32, f32)       // ui.rs:836   内容区逻辑尺寸
```

给位图准备像素时用 `ui.scale_factor()`（`ui.rs:840-856` 的示例就是算「按什么分辨率预渲染」）。

### 6.7 IME（输入法）

```rust
Canvas::ime(self) -> Self                              // canvas.rs:440
Element<CustomArea>::ime(self) -> Self                 // canvas.rs:275
ui.ime_on(&response) -> Option<Ime<'_>>                 // ui.rs:1404
ui.set_ime_caret(&response, rect)                       // ui.rs:1427
Painter::ime(&self) -> Option<Ime<'p>>                  // painter.rs:346
Painter::ime_caret(&mut self, rect: Rect)               // painter.rs:366

pub struct Ime<'a> { … }                                // canvas.rs:628
pub fn text(&self) -> &'a str                           // canvas.rs:648  本帧上屏的文本
pub fn pasted(&self) -> bool                            // canvas.rs:670
pub fn preedit(&self) -> &'a str                        // canvas.rs:692  组合中（未上屏）文本
pub fn preedit_cursor(&self) -> Option<Range<usize>>    // canvas.rs:717
```

Enter / Backspace 不会走 `text()`，它们出现在 `Input::keys` 里（`canvas.rs:634-636`）。

### 6.8 文件拖放与剪贴板

```rust
ui.dropped_files() -> &[PathBuf]        // ui.rs:793   本帧落入窗口的文件
ui.files_hovering() -> bool             // ui.rs:808   有文件正被拖到窗口上（做高亮用）
ui.copy_text(impl Display)              // ui.rs:642
ui.clipboard_text() -> Option<String>   // ui.rs:666   ⚠ 只在用户要求时读，别每帧读
ui.clipboard_image() -> Option<ClipboardImage>   // ui.rs:692
ClipboardImage::{ size(), png(), into_png() }    // clipboard.rs:48 / :63 / :79

FileDialog::open_file() / open_files() / open_folder() / save_file()   // file_dialog.rs:116 / :137 / :153 / :175
  .title(..) .directory(..) .file_name(..) .filter(name, &["mp4","mov"])  // file_dialog.rs:190 / :207 / :223 / :241
ui.show_file_dialog(key, dialog)         // file_dialog.rs:274
ui.file_dialog_result(key) -> Option<&[PathBuf]>   // file_dialog.rs:296
```

剪贴板/文件对话框的平台差异见 §10。

---

## 7. 常用组件清单

一次性总表（方法名 + 关键链式选项 + 一句用途）。**所有组件都是 `ui.xxx(…)` 起手、链式配置、查询结果或传 `children` 落地**；未落地的 `Element` 在语句结束时自动放置（`widget.rs:1000-1005`）。

| 组件 | 入口 | 关键链式 | 用途 |
|---|---|---|---|
| button | `ui.button(text)` `button.rs:86` | `.primary() .outline() .ghost() .danger() .link()` `:131-186`、`.small() .large()` `:199/212`、`.w() .w_fill()` `:230/246`、`.icon(IconName) .icon_end() .icon_only()` `:261-291`、`.loading(bool)` `:305`、`.action(A)` `:332`、`.variant(ButtonVariant)` `:118` | 按钮 |
| text | `ui.text(..)` `text.rs:43`、`ui.heading()` `:87`、`ui.title()` `:115` | `.text_size() .text_sm() .line_height() .text_color() .muted() .font_weight() .font_thin…font_black() .italic() .mono() .font(FontKind) .text_align() .selectable() .truncate() .line_clamp() .w() .w_fill()` `text.rs:133-474` | 文本 |
| text_input | `ui.text_input(&mut String)` `text_input.rs:84`、`ui.textarea(&mut String)` `:65` | `.placeholder() .w() .w_fill() .small() .large() .multiline(rows) .autofocus() .password() .revealable() .read_only() .max_length() .icon() .icon_end() .clearable()` `:117-337` | 单/多行输入 |
| select | `ui.select(&mut V, &[(V, T)])` `select.rs:57` | `.w() .small() .large() .w_fill()` `:83-128` | 下拉选择 |
| combobox | `ui.combobox(&mut V, ..)` `combobox.rs:160`、`ui.multi_combobox(&mut Vec<V>, ..)` `:187` | `.placeholder() .w() .w_fill() .small() .large()` `:223-285` | 可搜索下拉（多选版） |
| slider | `ui.slider(&mut N, range)` `slider.rs:59` | `.step() .w() .w_fill()` `:107-138` | 单值滑块 |
| range_slider | `ui.range_slider(&mut lo, &mut hi, range)` `slider.rs:312` | `.step() .w() .w_fill()` `:340-372` | 双端滑块（区间） |
| number_input | `ui.number_input(&mut N, range)` `number.rs:229` | `.step() .decimals() .steppers_start() .steppers_end() .steppers_around() .small() .large() .w() .w_fill()` `:258-380` | 数字框带步进 |
| switch | `ui.switch(&mut bool, text)` `switch.rs:38` | — | 开关 |
| checkbox | `ui.checkbox(&mut bool, text)` `checkbox.rs:40` | `.indeterminate(bool)` `:74` | 复选框 |
| radio | `ui.radio(&mut V, value, text)` `radio.rs:97` | — | 单选 |
| toggle | `ui.toggle(&mut bool, text)` `toggle.rs:47` | `.outline() .small() .large() .icon() .icon_only()` `:76-135` | 按下态按钮 |
| toggle_group | `ui.toggle_group(&mut Option<V>)` `toggle_group.rs:116`、`ui.multi_toggle_group(&mut Vec<V>)` `:145` | `.outline() .small() .large()` `:172-208`、`.children(|g| g.item(v, "x").icon(..))` `:228/294` | 分段控件 |
| tabs | `ui.tabs(&mut V, &[(V, T)])` `tabs.rs:51` | `.line()` `:78` | 标签栏 |
| sidebar_item | `ui.sidebar_item(&mut V, value, text)` `sidebar.rs:63`、`ui.sidebar_label(text)` `:94` | `.icon() .badge()` `:113/127` | 侧栏条目 |
| collapsible | `ui.collapsible(title)` `collapsible.rs:53` | `.default_open(bool) .children()` `:75/94` | 单段折叠 |
| accordion | `ui.accordion()` `accordion.rs:59` | `.multiple() .value(&mut Option<usize>) .default_open(i)` `:86-134`、`.children(|a| a.item("t").children(..))` `:158/260/318` | 手风琴多段 |
| list | `ui.list(count)` `list.rs:113` | `.row_height() .w() .h() .h_fill() .fill() .bordered() .rounded_md() .style() .stick_to_end()` `:269-406`、`.show(\|ui, i\| ..)` `:431` | 虚拟列表（只建可见行） |
| table | `ui.table(&[TableColumn], rows)` `table.rs:472` | `.row_height() .h() .h_fill() .selected(&mut Option<usize>) .selection(&mut BTreeSet<usize>) .column_widths(&mut Vec<f32>) .sort(&mut Option<Sort>)` `:504-647`、`.show(\|row, i\| ..)` `:680` | 表格 |
| tree | `ui.tree(&mut Option<T>)` `tree.rs:90` | `.children(\|t\| t.item(v, "x").icon(..).default_open(..).children(..))` `:115/270/343-408` | 树 |
| popup | `ui.popover(&trigger)` `popup.rs:112`、`ui.hover_card(&t)` `:163`、`ui.dropdown_menu(&t)` `:195`、`ui.context_menu(&t)` `:221` | `.side(Side) .align(Align) .w()` `:668-706`、`.children()` `:727`；`ui.close_popover()` `:137` | 锚定浮层 |
| dialog | `ui.dialog(key)` `popup.rs:303` | `.title() .children()` `:1144/1166`；`ui.open_dialog/close_dialog/is_dialog_open` `:245/263/279` | 模态对话框 |
| sheet | `ui.sheet(key)` `popup.rs:337` | `.title() .description() .side(Side) .size() .children()` `:1213-1289` | 侧滑面板（附带描述） |
| drawer | `ui.drawer(key)` `popup.rs:372` | `.title() .description() .w() .children()` `:1352-1407` | 抽屉 |
| alert | `ui.alert_dialog(key, title)` `popup.rs:407` | `.description() .cancel(t) .confirm(t) .danger()` `:1539-1581`、`.confirmed()` `:1599` | 确认框（危险操作） |
| alert(横幅) | `ui.alert(text)` `feedback.rs:246` | `.title() .tone(Tone) .primary() .success() .warning() .danger() .icon()` `:270/82-148` | 页内提示条 |
| dropdown | 同 `dropdown_menu` | | 下拉菜单 |
| context_menu | `ui.context_menu(&target)` `popup.rs:221` | `.children(\|ui\| ui.menu_item(..))` `:982` | 右键菜单 |
| menu | `ui.menu_bar()` `menu_bar.rs:107` → `ui.menu("文件")` `:132`；项：`ui.menu_item(text)` `menu.rs:140`、`ui.submenu(text)` `:170`、`ui.menu_separator()` `:197`、`ui.menu_label(text)` `:216` | 项上：`.icon() .shortcut() .action() .description() .checked() .danger()` `menu.rs:637-743` | 菜单栏 + 菜单 |
| toast | `ui.toast(text)` `toast.rs:155` | `.description() .tone() .primary() .success() .warning() .danger() .icon() .action(label, A) .key() .duration() .persistent()` `:237-391`；`ui.set_toast_position(ToastPosition)` `:181`、`ui.set_toast_insets(Edges)` `:202`、`ui.close_toast(key)` `:219` | 浮出通知 |
| tooltip | `.tooltip(text)` `widget.rs:481`、`ui.tooltip(&response, text)` `ui.rs:1468` | — | 悬停提示 |
| badge | `ui.badge(text)` `feedback.rs:185` | `.tone() .primary() .success() .warning() .danger() .icon()` `:82-148` | 徽标/计数 |
| progress | `ui.progress(fraction: f64)` `slider.rs:83` | `.w() .w_fill()` `:168/185` | 进度条 |
| skeleton | `ui.skeleton()` `container.rs:891` | `.w() .h() .rounded_*()` | 骨架占位 |
| spinner | `ui.spinner()` `feedback.rs:347` | `.size()` `:385` | 转圈 |
| empty_state | `ui.empty(title)` `feedback.rs:494` | `.icon() .description() .children()` `:517-547` | 空状态 |
| avatar | `ui.avatar(name)` `avatar.rs:62`、`ui.avatar_group()` `:89` | `.image(&Bitmap) .small() .large() .size()` `:109-150`；组 `.max(n) .children()` `:309/326` | 头像/头像组 |
| divider | `ui.separator()` `ui.rs:1099` | — | 1px 分隔线 |
| spacer | `ui.spacer()` `ui.rs:1083` | — | 占满剩余空间 |
| icon | `ui.icon(IconName)` `icon.rs:109` | `.size() .text_color()` `:67/82` | 图标 |
| image | `ui.image(&Bitmap)` `image.rs:362` | `.alt() .size() .w() .h()` `:386-438` | 位图 |
| kbd | `ui.kbd(key)` `feedback.rs:431` | — | 键帽样式 |
| form / field | `ui.form()` `form.rs:83`、`ui.field(label)` `form.rs:53` | `.description() .error() .error_frame() .required() .when/when_some()` `:101-196`、`.children()` `:215` | 表单栅格（标签列自动对齐） |
| rich_text | `ui.rich_text::<K>(..)` `rich_text.rs` | `TextRun` 片段、`.selectable()`、`.key_with_response()` | 多段可选文本 |

`Tone`（`feedback.rs:29-44`）：`Neutral / Accent / Success / Warning / Danger`。

### 7.1 特判：`resizable`（可拖分栏）

```rust
pub fn resizable<'u>(&'u mut self, size: &'u mut f32) -> Resizable<'u, 'a>;   // resizable.rs:90
pub fn vertical(self) -> Self;                  // resizable.rs:119  上下分栏
pub fn min(self, size: impl Length) -> Self;     // resizable.rs:134  第一栏最小
pub fn max(self, size: impl Length) -> Self;     // resizable.rs:149  第一栏最大
pub fn first(self, f: impl FnOnce(&mut Ui<'a>)) -> ResizableSecond<'u, 'a>;  // resizable.rs:168
pub fn second<R>(self, f: impl FnOnce(&mut Ui<'a>) -> R) -> R;               // resizable.rs:301
```

```rust
ui.resizable(&mut self.sidebar).min(160).max(420)
    .first(|ui| { /* 左栏，自己是裁剪列 */ })
    .second(|ui| { /* 右栏 */ });
```

- `size` 是**第一栏的宽**（`vertical()` 时是高度），由框架改写后写回你的 `f32`。
- 第二栏的尺寸不被 `min` 约束，但至少与第一栏同宽/高（`resizable.rs:124`）。
- `first` 内部就是一个 clipping `column` + 分隔条（`resizable.rs:154-179`）；拖动分隔条由框架处理，不需要你写拖动逻辑。
- 这正好是剪辑器「媒体库 | 预览 | 检查器」三栏的做法：外层 `resizable` 的 `second` 里再套一层 `resizable`。

### 7.2 特判：`tabs`

```rust
ui.tabs(&mut self.tab, &[(Tab::Media, "素材"), (Tab::Effects, "效果")]).line();
match self.tab { Tab::Media => …, Tab::Effects => … }
```

- `value` 与数组里相等的项被选中，点别的会写回 `value`（`tabs.rs:28-32`）。
- 聚焦时 `Left/Right` 切换，`Home/End` 到首尾（`tabs.rs:30-31`、`:89-99`）。
- 默认是抬起卡片样式，`.line()` 是「无底 + 选中项下方一条线」的页头样式（`tabs.rs:66-80`）。
- 内容**在 `tabs()` 之后单独声明**，`tabs()` 不进 `children`。

### 7.3 特判：`table`

```rust
let columns = [
    TableColumn::new("名称").w_fill().sortable(),        // table.rs:159 / 200 / 237
    TableColumn::new("入点").w(90).align(Align::End),     // :180 / 217
    TableColumn::new("长度").w(90).resizable(),           // :256  列宽可拖
];
let table = ui.table(&columns, rows)
    .row_height(30).h(240)
    .selected(&mut self.picked)        // 单选：Option<usize>                 :568
    .sort(&mut self.sort)              // 排序状态（表不排序，你自己排）        :647
    .show(|row, i| {
        row.text(&self.clips[i].name);           // 便捷：单个文本单元格  :1191
        row.text(format_args!("{:.1}", len));
        row.cell(|ui| { ui.badge("V"); });        // 任意组件单元格        :1214
        row.tooltip("提示");                      // :1236
    });
if let Some(i) = table.activated() { … }          // 双击/Enter 打开        :346
let _ = (table.changed(), table.hovered(), table.sort_changed(), table.response());  // :369 / :389 / :415 / :326
// 多选：.selection(&mut BTreeSet<usize>)   :595
// 记住列宽：.column_widths(&mut Vec<f32>)  :618
```

`Sort`（`table.rs:49-100`）：`Sort::ascending(col)` / `Sort::descending(col)` / `sort.order(Ordering)`。表只维护状态，**排序由应用完成**（`table.rs:52-54`）。

### 7.4 特判：`popup`（锚定浮层）

四种都是「给一个 trigger 的 `Response`，浮层跟着它」：

```rust
let more = ui.button("更多").response();

ui.popover(&more).side(Side::Bottom).align(Align::Start).w(240).children(|ui| { … });
ui.dropdown_menu(&more).side(Side::Bottom).children(|ui| {
    if ui.menu_item("重命名").clicked() { … }
    ui.menu_item("删除").danger();
});
ui.hover_card(&more).side(Side::Right).children(|ui| { … });        // 悬停 300ms 出现
ui.context_menu(&row_response).children(|ui| { ui.menu_item("复制"); });  // 右键
```

- `side()` 默认 `Bottom`（`layout.rs:69`）；一侧放不下自动翻到对侧，并钳在窗口内（`layout.rs:971-1001`）。
- 菜单项被选中后浮层自动关闭（`menu.rs` 的 chosen 标志），也可以用 `ui.close_popover()`（`popup.rs:137`）手工关。
- **任意位置浮层**用 `ui.overlay(Place::At(x, y))` / `Place::Anchored { anchor, side, align }` / `Place::Fill` / `Place::Center` / `Place::Edge(side)`（`layout.rs:24-47`）。`Place::At` 是窗口坐标系。

### 7.5 特判：`context_menu` / `menu_bar`

```rust
// 右键菜单：任何 Response 都能当目标
let row = ui.container(Style::item(&t, 0.0)).children_with_response(|ui| { ui.text("片段"); }).1;
ui.context_menu(&row).children(|ui| {
    ui.menu_item("复制").shortcut(Shortcut::command('c'));
    ui.submenu("转换为").children(|ui| { ui.menu_item("音频"); });
});
```

```rust
ui.menu_bar().children(|ui| {
    ui.menu("文件").children(|ui| {
        if ui.menu_item("新建").action(Command::New).clicked() { … }
        ui.menu_item("打开…").action(Command::Open);
        ui.menu_separator();
        ui.menu_label("最近");
        ui.menu_item("导出").danger();
        ui.menu_item("检查项").checked(true);
        ui.submenu("导出为").children(|ui| { ui.menu_item("MP4"); ui.menu_item("MOV"); });
    });
});
```

`MenuBar::children` 返回 `R`（必执行，`menu_bar.rs:157`）；`Menu::children` 与 `Submenu::children` 返回 `Option<R>`——菜单没打开时闭包**不执行**（`menu_bar.rs:244`、`menu.rs:522`）。这意味着菜单项里的 `if … .clicked()` 只在菜单打开时才求值，不要在里面做副作用。

**这是应用内菜单栏，不是系统菜单栏**（macOS 顶部菜单不提供，见 §10）。

---

## 8. 窗口能力

### 8.1 多窗口

```rust
pub struct Window(Id);                                          // window.rs:93
pub const Window::MAIN: Window = Window(Id::ROOT);               // window.rs:97  主窗口
pub fn named(key: impl Hash) -> Window;                          // window.rs:111  同名即同窗口；可用 (kind, n) 区分
pub fn window(&self) -> Window;                                  // window.rs:131  当前窗口
pub fn open_window(&mut self, window: Window, options: Options);   // window.rs:153
pub fn close_window(&mut self);                                   // window.rs:170  关当前窗口
pub fn is_window_open(&self, window: Window) -> bool;              // window.rs:188
```

`App::ui` 对所有窗口都会跑；用 `ui.window()` 区分该画哪套界面。`Options::keymap` 只用主窗口的（`app.rs:460`）。

```rust
fn ui(&mut self, ui: &mut Ui<'_>) {
    match ui.window() {
        Window::MAIN => self.main_ui(ui),
        w => self.inspector_ui(ui, w),
    }
}
// 打开：ui.open_window(Window::named("inspector"), Options::new("检查器").size(320, 600));
```

### 8.2 自绘标题栏（`decorations(false)`）

```rust
Options::new("EditRoom").decorations(false).size(1280, 800)

// 顶栏：整条可拖动窗口
ui.row().w_fill().h(38).px(12).gap(8).bg(t.surface)
    .drag_window()                                  // container.rs:469
    .children(|ui| {
        ui.text("EditRoom");
        ui.spacer();
        if ui.button("—").ghost().icon_only().clicked() { ui.minimize_window(); }
        if ui.button("□").ghost().icon_only().clicked() {
            ui.set_window_maximized(!ui.window_maximized());
        }
        if ui.button("×").ghost().icon_only().clicked() { ui.close_window(); }
    });

// 窗口按钮
ui.minimize_window();                    // window.rs:275
ui.set_window_maximized(!ui.window_maximized());   // window.rs:311 / 293
ui.close_window();                       // window.rs:170
ui.window_focused();                     // window.rs:366  未激活时把顶栏画淡
ui.drag_window();                        // window.rs:351  也行，等价于给当前节点加 drag_window
```

- `decorations(false)` 之后窗口仍可用边缘缩放（`resizable` 为真时），`integrated_title_bar` 无意义（`app.rs:657-665`）。
- macOS 的 `integrated_title_bar(true)`：标题栏透明、只留窗口按钮浮在内容上，用 `ui.title_bar_insets()`（`window.rs:205`）避让，用 `.drag_window()` 拖动（`app.rs:762-766`）。

```rust
pub struct TitleBarInsets { pub left: f32, pub right: f32, pub height: f32 }   // window.rs:30-39
pub const fn new(left: f32, right: f32, height: f32) -> TitleBarInsets;         // window.rs:51
```

其它平台 `title_bar_insets()` 返回零（`app.rs:766`）。

### 8.3 尺寸、位置、全屏、置顶、透明

```rust
Options::new("…").size(1280, 800).min_size(960, 600).max_size(3840, 2160)   // app.rs:553-601
    .position(80, 60)          // app.rs:569   初始位置
    .resizable(true)           // app.rs:617
    .fullscreen(false)         // app.rs:633
    .always_on_top(true)       // app.rs:652   后可用 ui.set_always_on_top(bool)  ui.rs:776
    .transparent(true)         // app.rs:700
    .click_through(true)       // app.rs:720   后可用 ui.set_click_through(bool)  window.rs:333
    .focused(false)            // app.rs:740   仅 Windows/macOS 能打开而不抢焦点
    .skip_taskbar(true)        // app.rs:757   仅 Windows
```

运行期：

```rust
ui.window_position() -> Option<(f32, f32)>                       // window.rs:223
ui.set_window_position(x, y)                                     // window.rs:241
ui.set_window_size(w, h)                                        // window.rs:259
ui.set_fullscreen(bool)                                         // ui.rs:759
ui.window_size() -> (f32, f32)                                  // ui.rs:836   内容区
ui.scale_factor() -> f32                                        // ui.rs:857
```

### 8.4 图标、角标、提醒

```rust
Options::icon(Bitmap)              // app.rs:795   标题栏/任务栏图标（Windows、Linux）；macOS 用 app bundle 的
ui.set_title(impl Display)         // ui.rs:822    每帧设同值不产生开销
ui.request_attention(Attention)    // window.rs:411
ui.cancel_attention()              // window.rs:427
ui.set_badge(impl Display)         // window.rs:449   macOS Dock / Windows 任务栏；Linux 不支持
ui.clear_badge()                   // window.rs:464
pub enum Attention { Informational, Critical }   // window.rs:480-489
ui.focus_window()                  // window.rs:388   Wayland 上退化为请求注意
```

### 8.5 浮层窗口（overlay 用的组合）

`overlay.rs` 示例给出的组合：`size(320,120).decorations(false).transparent(true).always_on_top(true)`，再配合 `ui.set_click_through(bool)`（`window.rs:333`）与 `Container::drag_window()`。Windows 上透明窗口没有标题栏，且指针会穿过全透明像素落到后面（`app.rs:687-689`）。

---

## 9. 图标

### 9.1 规模与命名

- **297 个图标**（`crates/cpui-icons/src/lib.rs:254-552`，宏 `icons!` 声明）。
- 命名：**PascalCase 英文名**，语义直白：`Play` `Pause` `Stop` `SkipBack` `SkipForward` `Rewind` `FastForward` `Scissors` `Cut`? （无 `Cut`，有 `Scissors`）`Trash` `Save` `Folder` `FolderOpen` `FileVideo` `Film` `Camera` `Mic` `Volume` `VolumeHigh` `VolumeOff` `Waveform`? （无，有 `Music` `MusicNote`）`ZoomIn` `ZoomOut` `Layers` `SplitView` `PanelRight` `Sidebar` `GripVertical` `GripHorizontal` `More` `Settings` `Gear`（两个都有）`Undo` `Redo` `Download` `Upload` `Eye` `EyeOff` `Lock` `Key` 等。
- 每个图标带文档、英文关键词与 17 个分类之一（`lib.rs:83-171`）：`Arrows Actions Status Files Text Layout Media Communication Devices Development Account Places Commerce Time Nature Design Symbols`。
- 与 SF Symbols 的差异：SF Symbols 有 ~5000 个且含多色/符号变体；cpui 是**单色线条**，棋盘 24×24、线宽 2、圆头圆角（`lib.rs:1-3`、`:33-37`）。

### 9.2 `cpui-icons` 的几何数据接口

```rust
pub const GRID: f32 = 24.0;              // lib.rs:33   网格边长
pub const STROKE_WIDTH: f32 = 2.0;       // lib.rs:36   线宽（网格单位）

pub enum Shape {
    Line { from: (f32, f32), to: (f32, f32) },                    // lib.rs:44
    Circle { center: (f32, f32), radius: f32 },                    // lib.rs:49
    Arc { center: (f32, f32), radius: f32, start: f32, end: f32 },  // lib.rs:54  角度制，顺时针
}
pub enum IconName { … }                  // lib.rs:190，297 项，#[non_exhaustive]
impl IconName {
    pub const ALL: &'static [IconName];                    // lib.rs:204  按名字字母序
    pub const fn name(self) -> &'static str;               // lib.rs:215
    pub const fn category(self) -> Category;               // lib.rs:230
    pub const fn keywords(self) -> &'static [&'static str];  // lib.rs:245
    pub fn shapes(self) -> Shapes;                          // lib.rs:566
}
pub struct Shapes { … }                  // lib.rs:581   Deref<Target = [Shape]>，可迭代
pub enum Category { … }                  // lib.rs:83    17 类
impl Category { pub const ALL: &'static [Category]; }      // lib.rs:122
```

`Shapes` 最多 40 个 `Shape`（`MAX_SHAPES`，`lib.rs:39`），`Deref` 到切片，所以 `for s in &icon.shapes()` 直接可用。

### 9.3 自绘一个 cpui 没有的图标

我们的目标里有约 11 个自定义线条图标（如「分离音频」「磁性吸附」「代理媒体」）。三条路，按推荐度排：

**(a) 换算成 `cpui::Stroke`，在 `custom_area` 里 `frame.stroke`（推荐）**

`Stroke` 支持 `Arc`，与 `Shape` 一一对应（`cpui-render/src/draw/canvas.rs:358-368`）：

```rust
// 已编译验证（见 §12）：cpui-icons 的 Shape 表直接换成 cpui 的 Stroke
fn to_strokes(icon: &[cpui_icons::Shape], scale: f32, at: (f32, f32)) -> Vec<cpui::Stroke> {
    use cpui::Stroke;
    use cpui_icons::Shape;
    let p = |(x, y): (f32, f32)| (at.0 + x * scale, at.1 + y * scale);
    icon.iter()
        .map(|s| match *s {
            Shape::Line { from, to } => {
                let (x0, y0) = p(from);
                let (x1, y1) = p(to);
                Stroke::Line(x0, y0, x1, y1)
            }
            Shape::Circle { center, radius } => {
                let (x, y) = p(center);
                Stroke::Circle(x, y, radius * scale)
            }
            Shape::Arc { center, radius, start, end } => {
                let (x, y) = p(center);
                Stroke::Arc(x, y, radius * scale, start.to_radians(), end.to_radians())
            }
        })
        .collect()
}

// 在 App::paint 里：
fn paint(&mut self, tag: u32, frame: &mut cpui::Frame<'_>, rect: Rect) {
    let icon = MY_ICONS[self.idx];                         // 自建表：[cpui_icons::Shape]
    let scale = 16.0 / cpui_icons::GRID;                   // 画成 16 逻辑像素
    let strokes = to_strokes(&icon, scale, (rect.x + 4.0, rect.y + 4.0));
    let color = self.accent;                                // 或 cpui::Theme 里的任意颜色
    frame.stroke(&strokes, 2.0 * scale, color, rect);       // 线宽随缩放
}
```

`frame.stroke(&[…], width, color, clip)` 在 `frame.rs:632`；`Stroke::rounded_rect(rect, r)`（`canvas.rs:398`）可当圆角框底。

**(b) 在 canvas 里用 `p.line` / `p.circle` 近似**

`Painter` 没有 `Arc`，圆弧只能拆成若干 `line`（每 15° 一段足够）。好处是自动获得 canvas 的「命令不变不重绘」缓存（`canvas.rs:533`）。适合极简图标（±、≡、▷）。

**(c) 直接把 SF Symbols 的路径数据改成 24 网格的 `Shape` 表**

SF Symbols 的导出是 SVG path；在 24×24 网格上手工抄 `M/L/A/C` 到 `Line/Arc`（`C` 三次贝塞尔用 2–3 段 `Arc` 近似）。注意 cpui 的 `Arc` 是**角度制**、`0` 指向右、`y` 向下（`lib.rs:51-54`），而 SVG 的 `A` 是端点式参数——换算时先把端点转成「圆心 + 起止角」最省事。

**注意**：`ui.icon(IconName)` 只吃 `IconName`（`icon.rs:109`），自定义图标必须走 canvas/custom_area，不能塞进 `button(..).icon(..)`。要图标按钮，就自己用 `Container::children_with_response` + canvas 拼一个。

---

## 10. 已知限制（源码/文档明确的清单）与对本项目的影响

### 10.1 定位性非目标（`docs/zh-CN/design.md:17-22`）

| 限制 | 原文依据 | 对我们的影响 |
|---|---|---|
| **没有 GPU 渲染后端** | 「GPU 渲染后端」列为非目标；「视频、三维视图等需要 GPU 的内容，计划以子图层的方式嵌入」`design.md:19` | 预览靠 CPU 合成；4K 实时预览、多路叠加、色彩管理都要自己评估（见 §5.3） |
| **没有原生视频播放** | 同上（视频是「计划以子图层嵌入」，`roadmap.md:42`） | 解码、时钟、A/V 同步、丢帧策略全部自己做；cpui 只提供「一张 RGBA 位图怎么上屏」 |
| **没有状态管理** | `design.md:20` | 所有状态自己持有（Rust 所有权即可），cpui 只记 UI 状态（展开/滚动/焦点） |
| **组件不求多** | `design.md:21` | 缺失的组件用 `Container` + `canvas` / `custom_area` 自建；`Widget` + `Element::with` 可以做成与内置组件同手感的链式 API（`widget.rs:417-449`、`examples/theme.rs` 的 `Swatch` 就是范例） |
| **浏览器不是正式目标** | `design.md:22` | 只编 wasm 做官网 demo，不要指望 Web 端生产可用 |

### 10.2 能力缺口（`docs/zh-CN/roadmap.md:29-44`，均为「之后」条目）

- 从右向左语言的**界面镜像**（文字整形与双向排版已支持，镜像未做）`roadmap.md:33`
- 按地区格式化数字和日期 `:34`
- **同时横竖滚动**、嵌套滚动区滚到边界后传递给外层 `:35`
- 时间选择器、WebP 等更多图片格式、更多图标 `:36`
- **多指手势**（双指缩放）`:37`
- **阴影以外的模糊**（背景模糊/毛玻璃没有）`:38`
- 开发期检查器（布局边界、重绘区域、帧耗时覆盖层）`:39`
- **外边距（margin）**、**元素级带锚点的绝对定位**、**渐变** `:40`（`Place` 只提供窗口级浮层定位，不是布局内的绝对定位；`Style` 没有 margin，也没有渐变填充）
- 无样式基础组件（只提供焦点/键盘/无障碍行为）`:41`
- 把视频等 GPU 内容作为**子图层**嵌入 `:42`
- **系统菜单栏**、托盘图标、全局快捷键、单实例、深度链接、手机上的文件选择 `:43`
  （← 系统通知已由独立 crate `cpui-notify` 提供，见 `docs/zh-CN/notifications.md`）
- 更多组件 `:44`

源码层可验证的缺失（不是路线图承诺，是当前确实没有）：

- `Frame` **没有变换矩阵**：无旋转、无缩放上下文、无裁剪路径（只有矩形 `within`）。`Painter` 同理。
  → 时间线里竖排的轨道名、旋转的播放头三角，只能用 `stack`/`offset` 或逐点算坐标画。
- **没有渐变**：`Color` 只有纯色 + `alpha` + `mix`（`color.rs:17-84`）。渐变要在 `custom_area` 里逐行 `frame.rect` 近似。
- **没有 margin**：只有 padding（`Style::padding`，`style.rs:308`）。元素间距用父容器的 `gap`（`style.rs:769`）。
- **没有混合模式**：只有 alpha 混合与 `with_opacity`（`frame.rs:238`）。
- **没有多窗口共享状态钩子**：`App` 是单实例，各窗口共用 `&mut self`（`app.rs:55`），不需要额外机制。

### 10.3 平台差异（对 Windows 目标最重要的几条）

| 项 | 差异 | 依据 |
|---|---|---|
| 置顶 | Wayland / Web / 移动端**不支持** | `app.rs:641`、`docs/zh-CN/guide.md:434` |
| 窗口位置 | Wayland 不提供且不允许自定位 | `guide.md:441` |
| 透明窗口 | X11 需合成管理器；Wayland/Web/移动端保持不透明；Windows 上无装饰 | `app.rs:687-689` |
| 打开不抢焦点 | 仅 Windows / macOS | `app.rs:729` |
| 跳出任务栏 | 仅 Windows | `app.rs:746` |
| `integrated_title_bar` | 仅 macOS | `app.rs:766` |
| 窗口图标 | Windows/Linux 有；macOS 用 app bundle 的 | `Options::icon` 文档 `app.rs:450` |
| 任务栏角标 | macOS Dock / Windows 任务栏 / Linux 无 | `guide.md:435` |
| 文件对话框 | Linux 需 `zenity` 或 `kdialog`，都缺则**没有结果** | `docs/zh-CN/distribution.md:217` |
| 移动端 | 窗口强制全屏，`size/position/min_size/max_size/always_on_top/icon` 全部无效；文件对话框暂无结果 | `distribution.md:251`、`:388` |
| 剪贴板图片 | Windows / macOS / iOS / Linux(X11) 支持；Android 与 Web 返回 `None` | `ui.rs:672-680` |
| 剪贴板文本 | Web 上只能取回应用自己写入的文本 | `ui.rs:652` |
| 文字大小设置 | Windows「文本大小」、GNOME 缩放、Android/iOS 字号；macOS/X11/Web 无（已含在显示缩放里） | `theme.rs:379-384`、`theming.md:345` |

Windows 是我们的主目标，上面这些基本都是「Windows 上可用」的一侧；需要留意的是**透明窗口没有系统标题栏**、**置顶在 Wayland 无效**（若将来要 Linux 版）。

### 10.4 无障碍

- 通过 AccessKit 暴露（`design.md:67`）；组件自带角色，`canvas` 默认 `Role::Image`，需要 `.aria_label/.aria_value/.aria_range/.aria_role` 才有意义（`canvas.rs:592-604`、`widget.rs:502-563`）。
- 自绘区域（canvas / custom_area）里的子元素**不会**自动进入无障碍树——每个交互单元要自己声明一个可聚焦节点。
- `image` 要写 `.alt(..)`（`image.rs:386`），否则读屏没有描述。

### 10.5 其它工程性注意

- 空闲窗口不绘制、不占 CPU（`design.md:44`），但**过渡动画与 `request_repaint` 期间会持续重绘**；视频播放就是「每帧都算变化」，等价于满帧率重绘。
- 呈现缓冲随窗口尺寸线性增长（`performance.md:45`）：1280×800 @2x ≈ 16.4 MB；播放时峰值再多 1–2 块。
- 稳定界面**每帧零分配**（`design.md:46`）是设计目标；一旦引入「每帧新建 `Bitmap`」就破坏它（见 §5.3）。
- 发布版可执行文件 `hello` 是 2.0 MB（`performance.md:37`），加上 jpeg/i18n/word-break 会更大，但仍在个位数 MB。

---

## 11. 可运行示例（`crates/cpui/examples/`）

全部可 `cargo run -p cpui --example <name>`（`i18n` 需 `--features i18n`，见 `Cargo.toml:95-97`）。`gallery`/`catalog`/`icons` 的实体在 `examples/common/*.rs`，通过 `#[path]` 引入。

| 示例 | 用途 | 关键写法 |
|---|---|---|
| `hello.rs` | 基本控件：标题、说明文字、计数按钮、复选框、输入框、提交 | `ui.column().w_fill().p(24).gap(14).children(..)`；`ui.button(..).primary().clicked()`；`ui.checkbox(&mut self.agree, "Got it")`；`let submitted = ui.text_input(&mut self.name).placeholder(..).submitted();` |
| `canvas.rs` | `ui.canvas` 记录绘制命令 + 按刷新率动画（48 根柱） | `ui.canvas(..).paint(\|p\| { … })` + `ui.request_repaint()` + `ui.elapsed()` |
| `list.rs` | **10 万行**虚拟列表 | `ui.list(ROWS).show(\|ui, i\| ..)`；行内 `ui.row().w_fill().px(16).py(10).gap(12)` |
| `gallery.rs` → `common/gallery.rs` | 单窗口里所有组件的画廊 | 组合演示，最适合抄布局 |
| `catalog.rs` → `common/catalog.rs` | 组件目录，一行一个控件 | 每个组件的**最小可用写法**都在这里，查 API 的首选参考 |
| `theme.rs` | 运行时切外观/灰族/accent/字号/圆角/密度 + 自定义色块 | `ui.set_themes(..)`、`Theme::light().with_base_color(BaseColor::Slate)`、`ui.with_theme(..)`；**自定义组件范例**：`struct Swatch` + `impl Widget` + `trait SwatchExt for Element<'_,'_,Swatch>`（`widget.rs:417-449` 的官方套路） |
| `icons.rs` → `common/icons.rs` | 全部图标可搜索网格，点击复制名字 | `IconName::ALL.iter().copied().filter(..)`（`:474`）、`.keywords()` 匹配（`:379`）、`ui.copy_text(format_args!("IconName::{name}"))`（`:419`） |
| `windows.rs` | 多窗口笔记 + 一个设置窗口统一改所有窗口的主题 | `ui.window()` 分派、`ui.open_window(Window::named(..), Options::new(..))`、`ui.set_themes(..)` 全局生效 |
| `overlay.rs` | 无装饰、置顶、透明圆角浮层秒表；锁定后指针穿透 | `Options::new(..).decorations(false).transparent(true).always_on_top(true)`、`.drag_window()`、`ui.set_click_through(bool)`、`ui.set_window_position(..)` |
| `i18n.rs` | Fluent 译文 + `t!` + 运行时切语言 | `Translations::new().add("zh-CN", include_str!("locales/zh-CN/app.ftl")).install()`、`t!("greeting", name = ..)`、`ui.set_language(&tag)` |

其它值得翻的目录：
- `crates/cpui/tests/integration/`（数十个交互测试，是**行为规格**的最快来源：`popups.rs`、`pointer_dnd.rs`、`resizable.rs`、`menu_bar.rs`、`table_selection.rs`、`ime.rs` …）。
- `docs/zh-CN/`：`guide.md`（34 KB，全量教程）、`layout.md`（20 KB）、`theming.md`（20 KB）、`widgets.md`、`i18n.md`、`performance.md`、`distribution.md`（打包）、`notifications.md`。
- `tools/cpui-bench`：性能基准，`docs/zh-CN/performance.md` 的数字由它产出。

---

## 12. 覆盖统计与验证

**覆盖**：`crates/cpui` 的 **759 个 `pub fn`** 签名 + `crates/cpui-render` 的 **125 个 `pub fn`** + **212 个公开类型**（含同名转发方法，如 `Style`/`Container` 各有一套）。本文逐条列出的是这些公开面，其中最关键的四组是全量枚举：`Style` 的 64 个公开方法、`Container` 的 26 个独有方法 + 54 个 `Style` 转发、`Theme` 的 42 个字段、`Painter`（13 个）/`Frame`（34 个）方法。

**编译验证**：`D:\剪辑软件\_build\verify`（`verify-cpui`，path 依赖 `crates/cpui`，`features = ["png"]`）在 **Windows / rustc 1.94 / cargo 1.94 / offline** 下 `cargo build` 通过，验证程序覆盖本文 §1–§9 的每个 API 面（Options 全部 setter、`App` 四个钩子、布局/样式链、主题结构体字面量、`Painter` 全部 13 个方法、`Frame` 全部 34 个方法、拖放、滚动、动作键位、多窗口、`Shape → Stroke` 图标转换）。

**运行验证**：同一可执行文件在 Windows 上启动，窗口标题 `EditRoom` 出现，进程存活 8 秒无退出、`stderr` 为空（无 panic）、11 线程、工作集 29.7 MB。结论：**cpui 0.1.3 可在 Windows 构建并运行**。

验证过程中发现并已写进本文的 4 个真实 API 事实（都靠编译器确认）：
1. `Style` 没有 `rounded_lg` / `shadow_md` / `bg_muted`——这些只在 `Container` 上；`Style` 用 `rounded(t.radius_lg)` / `shadow(..)` / `bg(..)`。
2. `ui.scroll().children(..)` 返回闭包结果，要拿滚动区 `Response` 必须 `children_with_response`。
3. `Painter::theme()` 返回 `&Theme`，必须 `let t = *p.theme();` 再画。
4. `Keymap::with_overrides` 需要 turbofish：`keymap.with_overrides::<Command>("save = mod-s")`；`DropTarget` 借住 `&mut Ui`，必须先 `drop()` 再碰 `ui`；`drag_payload::<T>()` 先用 `.copied()`。

未能在本机编译验证的只有 `jpeg` / `i18n` / `word-break` 三个 feature 的**依赖**（沙箱无网络，crates.io 缓存只含默认 + png 的 81 个 crate）；它们不影响任何签名——`Bitmap::from_jpeg`、`t!`、`Translations` 的签名均取自源码（`image.rs:152`、`lib.rs:184-190`、`i18n.rs`）。


