# Platen 架构说明

Platen 是一个仅面向 macOS 的原生摄影装裱（matting / framing）与 EXIF 边框工具：读取 JPEG 的 EXIF、ICC 与像素，按版式生成带有底纸、细线、题注与拍摄参数的装裱成片，并以原始 ICC 色彩空间与原始 EXIF 元数据导出全分辨率 JPEG。本文档描述当前 workspace 的实际实现，所有结论均来自源码；引用路径均相对于仓库根目录。

## 1. Workspace 布局

根清单 `Cargo.toml` 定义了一个 3 成员的 Rust workspace（`resolver = "2"`，`edition = "2024"`，版本 `0.1.0`，MIT）：

| crate | 二进制/产物 | 职责 |
| --- | --- | --- |
| `crates/platen-core` | library `platen-core` | 图像/EXIF/ICC/版式/字体/渲染/批量/校验引擎，唯一包含图像处理逻辑的 crate |
| `crates/platen-cli` | 二进制 `platen`（`crates/platen-cli/src/main.rs`） | 命令行验证杠杆：inspect / preview / render / batch / verify / bench |
| `crates/platen-app` | 二进制 `platen-app`（`crates/platen-app/src/main.rs`） | 基于 GPUI（`gpui-kit 1.0.0`）的 macOS 桌面应用 |

关键第三方依赖（根 `Cargo.toml` `[workspace.dependencies]`）：`turbojpeg 1.6`（cmake、require-simd，JPEG 解码/编码）、`kamadak-exif 0.6`、`lcms2 6.3`（ICC 变换）、`rustybuzz 0.20`（字形 shaping）、`swash 0.2`（轮廓栅格化）、`fontdb 0.24`（系统字体发现）、`fast_image_resize 6.2`（SIMD resize）、`resvg 0.49`（default-features=false，署名平台 SVG mask 栅格化）、`rayon 1.12`、`clap 4`、`serde/serde_json`、`anyhow/thiserror`。`platen-core` 另依赖 `libc`（`getrusage` 峰值 RSS）。`platen-app` 依赖 `gpui-kit 1.0.0`（features: `gpui-pre`, `component`, `assets`）与 `image 0.25`（仅用于构造 GPUI 的 `RenderImage` 帧缓冲）。

Release profile 为 `opt-level = 3`、`lto = "thin"`、`codegen-units = 1`、`panic = "abort"`、`strip = true`。

## 2. 核心数据管线

全分辨率导出管线位于 `crates/platen-core/src/render.rs`（`render_file` / `render_bytes`）：

```
JPEG 文件
  │  source.rs: read_jpeg_head / PhotoSource::from_path / from_bytes
  ▼
容器头解析（jpeg.rs::parse）→ 尺寸、APP0 JFIF、APP1 EXIF、APP2 ICC（分块重组）、
  │                             可透传段 extra_segments / 按策略丢弃的 dropped_segments
  ├─ exif_meta.rs::parse_metadata → PhotoMetadata（含 Fujifilm MakerNote）
  └─ icc.rs::IccProfile::from_bytes → description + raw bytes
  ▼
守卫：same_file(source, output) → 拒绝覆盖源文件
  ▼
色彩决策：PhotoSource::export_color → ExportColor { Untagged | Source(RGB ICC) | GrayToSrgb(GRAY ICC) }
  │                                  （CMYK/YCCK、>8 bit、非 RGB/GRAY ICC → Unsupported）
  ▼
layout：render.rs::export_plan → build_layout(显示方向 meta, opts)，画布超过 65500 px 立即报错
  ▼
palette：ExportColor::palette(surface) → ResolvedPalette（sRGB 设计色转入输出编码空间）
  ▼
canvas：new_canvas 只填充照片窗口以外的底纸
  ▼
decode：PhotoSource::decode_export_into —— libjpeg-turbo 以 canvas pitch 直接解码进照片窗口
  │     （Orientation 2–8 先整幅解码再 orient_into 跨步写入；GrayToSrgb 时逐行转 sRGB）
  ▼
decorate：细线 / rule / 文字（typography::draw_runs）
  ▼
encode：image.rs::encode_jpeg（quality，Subsamp::None 即 4:4:4）
  ▼
EXIF：patch_exif_app1（尺寸/Software/Orientation）+ refresh_thumbnail（160 px 装裱后缩略图）→ 释放 canvas
  ▼
assemble：jpeg.rs::assemble_with_extras（SOI + APP0 JFIF 300dpi + EXIF + 输出 ICC 分块 + extra_segments + Platen COM + 编码体）
  ▼
容器级复检（icc_preserved / exif_preserved）→ write_atomic（同目录临时文件 + rename）→ RenderReport
```

照片不再有独立的全尺寸缓冲：解码目标就是画布内的照片窗口，100MP 导出峰值 RSS 约 0.6 GB（重构前约 0.9 GB）。

### 2.1 导入与 JPEG 容器解析（`source.rs`、`jpeg.rs`）

- `source.rs::read_jpeg_head` 最多读取文件前 1 MiB；只有 `jpeg::parse` 的标记扫描确实走到 SOS（`JpegInfo.reached_scan`）或已读完整个文件时才采用头部，否则回退读取整个文件。（恰好切在段边界的 1 MiB 头部会被当成“解析成功”，静默丢掉其后的 ICC 分块或 XMP——`acceptance.rs` 有回归测试。）
- `jpeg::parse` 从 SOI 起逐段扫描标记直到 SOS/EOI：提取 SOF 帧宽高/精度/分量数；APP0 中 `JFIF\0` 的 density；第一个 APP1 中 `Exif\0\0` 的完整 payload（`exif_app1`）；APP2 中 `ICC_PROFILE\0` 的分块，按序号 `1..=total` 校验并拼接为完整 ICC 字节（`JpegInfo.icc`、`icc_chunks`）。其余 APPn / COM 段按 `codestream_bound_segment` 分两类：
  - **透传**（`extra_segments`，按原顺序字节级保留）：XMP APP1、IPTC/Photoshop APP13、FlashPix APP2、其它 APP3..APP15 与源 COM；
  - **丢弃**（`dropped_segments`，记录可读名称）：`APP14 "Adobe"`（颜色变换标志描述的是源码流；ImageIO 优先于 JFIF 采信它，复制到 Platen 的 YCbCr 码流上会解出错色）与 `APP2 "MPF\0"`（多图索引存的是指向源文件的字节偏移，复制后指向垃圾数据）；
  - 内容等于 `PLATEN_COMMENT` 的 COM 视为 Platen 自己的标记，不进入 `extra_segments`，重复装裱不会叠加。
- `PhotoSource` 持有 `path`、`metadata`、`icc: Option<IccProfile>`、`exif_app1`、`jpeg: JpegInfo`、`file_bytes`；文件头导入阶段不解码像素。`display_size()` 给出方向修正后的尺寸。
- `PhotoSource::export_color()` 决定输出色彩编码（见 2.3）；`decode_export_into(bytes, color, dst, pitch)` 把全分辨率照片按显示方向、按输出编码解码进任意 pitch 的目标缓冲（导出时即画布照片窗口）；`decode_export_pixels` 是它的独立缓冲版本，供 `verify --pixels` 使用，保证校验与导出走同一解码路径。
- `source.rs::list_photos` 仅列出目录下非隐藏、扩展名为 `jpg/jpeg/jpe`（不区分大小写）的普通文件，并按自然序（数字串去前导零后先比长度再比字节，无溢出；其余按 ASCII 小写比较，最后回退原串）排序。CLI 的 `expand_inputs` 展开目录/显式文件后按规范化路径去重，再按同一自然序排序，顺序与 App 胶片条一致。

### 2.2 EXIF 与 Fujifilm MakerNote（`exif_meta.rs`）

`parse_metadata` 用 `kamadak-exif` 读取去除 `Exif\0\0` 前缀的 TIFF 块，填充 `PhotoMetadata`：`orientation`（默认 1）、Make/Model、LensMake/LensModel、FocalLength、FocalLengthIn35mmFilm、FNumber、ExposureTime（格式化为 `1/60` 这类整洁分数或整秒/一位小数，见 `format_exposure_time`）、ISO（优先 `PhotographicSensitivity`，回退 `ISOSpeed`）、ExposureBiasValue、ExposureProgram、MeteringMode、Flash、WhiteBalance、DateTimeOriginal（回退 DateTime）、OffsetTimeOriginal、Artist、Copyright、Software、BodySerialNumber、LensSerialNumber、ColorSpace。

**Fujifilm MakerNote**：`parse_fujifilm_look` 手工解析 MakerNote 中 `FUJIFILM` 头之后的 little-endian IFD，将以下标签映射为可读文本：`0x1401` Film Simulation（`film_mode_name`，如 1536 = CLASSIC CHROME、0 = PROVIA、512/1024 = VELVIA 等）、`0x1443` Grain（0/32/64 → 无/WEAK/STRONG）、`0x1444` Grain size（16 → SMALL，其余非 0 → LARGE，与 grain 拼接）、`0x1445` Color Chrome、`0x1446` Color Chrome FX Blue。

**派生展示文本**（`impl PhotoMetadata`）：
- `camera_line()`：规范化机身名（如 `FUJIFILM GFX 100S`，`pretty_camera_model` 会把 `GFX` 后接数字重排为 `GFX <rest>`）；
- `lens_line()`：去掉与厂商重复的前缀并规范化镜头拼写（`pretty_lens_name`，如 `GF45MM` → `GF 45 MM`）；
- `camera_and_lens_line()`：以 `  ·  ` 连接；
- `exposure_line()`：`45 MM  ·  ƒ/2.8  ·  1/85 S  ·  ISO 500  ·  CLASSIC CHROME` 形式；
- `date_line()` / `date_short()` / `date_long_with_day()`：由 `date_time_original` 的前 16 个字符解析年月日时分，月份转英文大写；
- `aspect_label()`：`exif_meta.rs::aspect_label` 先匹配经典比例（1:1、6:5、5:4、4:3、3:2、16:9、2:1、65:24、7:3、3:1，容差 0.012），否则用 gcd 约简，超过 99 则输出两位小数 `:1`。
- `oriented_dimensions()`：Orientation 5..=8 时交换宽高。

**原位 EXIF 补丁（`patch_exif_app1` / `patch_ifd`）**：导出时复制源 APP1 payload，在字节层面原位修改、**不改变缓冲区长度**，因此 MakerNote 等所有字段的相对偏移保持不变：
- `0x0112` Orientation 写为 1（IFD0、ExifIFD、IFD1 缩略图链上均执行）；
- `0x0100` ImageWidth / `0x0101` ImageLength（仅 IFD0/ExifIFD，tag 已存在时按 SHORT/LONG 类型写入新画布尺寸）；
- `0xA002` PixelXDimension / `0xA003` PixelYDimension（ExifIFD，同上）；
- `0x0131` Software：仅当新字符串长度 +1 ≤ 原有 count 时覆盖（用 `PLATEN_SOFTWARE = "Platen 1.0"`）；
- 通过 `0x8769` 进入 ExifIFD，并沿 next-IFD 链处理 IFD1。源无 EXIF 时不会凭空创建 EXIF 段。

**EXIF 缩略图（`refresh_thumbnail`）**：源 IFD1 缩略图展示的是未装裱的源图，ImageIO 的 `CreateThumbnailFromImageIfAbsent`、Finder 等会直接拿它当预览，比例和内容都与导出不符。导出时用装裱后的画布超采样生成长边 160 px 的 JPEG（4:2:0、优化 Huffman 表，质量从 85 逐级降到 15 直到放得下）：
- 缩略图是 TIFF 的最后一块数据（Capture One 与相机的常见布局）时，APP1 随新缩略图伸缩，上限为 64 KB 段长（`MAX_APP1_PAYLOAD = 65533`）；
- 否则写入原槽位、尾部补零，APP1 长度不变；
- 两者都放不下时把 IFD0 的 next-IFD 置 0 解除链接，绝不保留未装裱的旧缩略图。
只改缩略图字节与 `JPEGInterchangeFormatLength`，其余偏移全部保持有效。结果记入 `RenderReport.exif_thumbnail`（`absent` / `replaced` / `removed`）。`exif_raw_dimensions` 在 IFD0 / ExifIFD 都没有尺寸 tag 时返回 `None`。

### 2.3 ICC 色彩管理（`icc.rs`）

- `IccProfile` 保存原始字节、描述名与惰性计算的 sRGB 判定：描述优先解析 `desc`（v2 `desc`/`text`）与 `mluc`（v4；记录布局为 lang2 + country2 + len4 + off4，取 en 或首条）tag，tag 数上限 1024 防畸形输入；解析失败回退为 `"Unlabeled profile"`。`color_space()` 读 header 第 16..20 字节（`RGB ` / `GRAY` / `CMYK` / 其它）。
- `is_srgb()` 是**比色法**：一组探针色（灰阶、原色、底纸色等）经 profile → sRGB 变换后每通道误差 ≤ 1 才算 sRGB。名字只在 lcms 无法解析 profile 时兜底（含 `srgb` 且不含 `linear` / `p3`）。名字判定会把 “Linear sRGB”、“sRGB-elle-V4-g10” 之类当成 sRGB，导致底纸色不转换。
- `ExportColor`（`source.rs`）决定导出的样本编码与嵌入的 ICC：
  - `Untagged`：源无 ICC，样本原样，底纸直接用 sRGB 设计色（无 ICC 的 JPEG 本来就按 sRGB 显示），输出不嵌 ICC；
  - `Source(profile)`：RGB ICC，照片样本保持源空间，底纸/文字色经 `convert_srgb_to_self` 转入源空间，ICC **逐字节原样嵌入**；
  - `GrayToSrgb(profile)`：GRAY ICC 无法描述暖色底纸，照片经 `SrgbConverter::Gray`（读 R 通道，64K 像素分块，避免整幅翻倍内存）转 sRGB，嵌入 lcms 内置 sRGB profile（`srgb_profile_bytes`）。
  - CMYK / YCCK 码流、精度 > 8 bit、无损 JPEG、非 RGB/GRAY 的 ICC 一律 `Unsupported`，错误信息说明原因。
- 变换使用 `lcms2`，`Intent::Perceptual`；`srgb_converter()` 对 sRGB 源返回 `None`（零开销）。
- **预览**：方向相反，解码后的像素经 `convert_pixels_to_srgb` 转到 sRGB 显示（RGB 与 GRAY profile 都支持）；底纸/文字直接使用 sRGB 设计色。

### 2.4 版式引擎（`layout.rs`）

`build_layout(meta, opts)` 基于 `oriented_dimensions()` 生成与分辨率无关的 `LayoutPlan`：

- **比例分类**：`ar = w/h`；`panorama`（`ar >= 2.15`）、`portrait`（`ar <= 0.88`）、`square`（非前两者且 `ar < 1.15`）、其余按 classic。
- **画布与单位**：每种 `FrameStyle` × 比例分类各有 `(side_frac, top_frac)` 左右边距与上边距系数。边距按**参考宽度** `ref_w = min(w, h * MAX_REFERENCE_ASPECT)`（`MAX_REFERENCE_ASPECT = 3.0`）计算：`wr = round_even(ref_w / (1 - 2*side_frac))`，`side_px = (wr - round(ref_w)) / 2`，实际画布宽 `wc = round_even(iw + 2*side_px)`；排版单位 `u = wr / 13600`；`top = round(wr * top_frac).max(8)`；所有底边/题注尺寸同样以 `wr` 为基准；细线宽度 `hairline_width = round(3.0*u).max(2)`。≤ 3:1 的照片 `ref_w = w`，结果与旧公式逐像素相同；更宽的全景边距不再随长边膨胀（38:1 拼接图改前画布比照片高约 10 倍，3.4 GB 后失败）。`MAX_JPEG_DIMENSION = 65500`：`export_plan` 在解码前检查画布尺寸。
- **细线间距**：`keyline_gap(canvas_w, frac, stroke) = round(max(canvas_w*frac, 2*stroke))`（Colophon 0.0020、Museum 0.0022），与分辨率无关；预览按比例缩放后与导出几何一致。
- **底纸 `MatSurface`**（`ALL` 3 种，颜色 sRGB 设计 token）：
  - `ArchivalPaper`（档案纸白，slug `paper`）：bg `#F8F6F1`、ink `#1D1C19`、muted `#6E6960`、hairline `#9C9589`；
  - `CottonRag`（棉浆暖白，slug `rag`）：bg `#FAF8F4`、ink `#211F1B`、muted `#767066`、hairline `#AAA295`；
  - `DarkroomCharcoal`（暗房炭黑，slug `darkroom`）：bg `#151514`、ink `#ECE7DD`、muted `#9A9488`、hairline `#4C4842`。
- **版式 `FrameStyle`**（`ALL` 3 种）：
  - `Colophon`（画册，slug `colophon`）：下配重画廊式底纸；左侧衬线体 `No. {:02}` 大号版号 + 下方日期行，右侧机身·镜头行与曝光参数行两列对齐；细线开启时为照片外扩的矩形 keyline。
  - `Folio`（对开，slug `folio`）：更紧凑的编辑式版心；照片下方一条水平 hairline rule，其下左对齐 `版号 · 日期 · 机身 · 镜头` 单行与右对齐曝光行（SansMedium / Sans）。
  - `Museum`（博物馆，slug `museum`）：居中博物馆式装裱，版号（衬线居中）、机身·镜头行、日期·曝光信息行三行居中堆叠；细线开启时为照片外扩 keyline。
- **题注与细线开关**：`caption=false` 时不生成题注 `TextRun`，底边留白按各版式无题注公式缩小；`hairline=false` 时 `keyline/rule` 为 `None`。
- **作品名与署名（可选）**：`FrameOptions` 新增 `title: Option<String>` 与 `signature: Option<Signature>`（`platform` 七选一 / `handle` / `tone`）。`sanitized()` 会 trim 标题并丢弃空串、trim handle 且丢弃平台与 handle 皆空的署名。二者都为空时，三种版式严格沿用原几何与题注公式（逐像素不变）；只要存在其一，就在原题注块之后追加：作品名为衬线 `TextRun`（Colophon/Folio/Museum 字号 176u/164u/170u，tracking 0.012，左对齐 `photo.x`，`fit_width = w * 0.86`）；署名为右对齐 `SignatureRun`（字号 92u/88u/90u，右边界 `photo.right()`，`fit_width = w * 0.56`），并相应增大画布高度。`caption=false` 但有标题/署名时，走单独的无题注内容块，信号尺寸按各版式独立公式计算。
- **署名色调**：`SignatureTone::Auto` 映射 `ColorRole::Ink`（随底纸），`Black` / `White` 映射为独立于底纸的纯黑 / 纯白 `ColorRole`。`LayoutPlan.signature` 携带 `SignatureRun { platform, handle, color, size, x, baseline, fit_width }`，`scaled(scale)` 随画布等比缩放。
- **字号自适应**：每个 `TextRun` 带 `fit_width`，`typography.rs::layout_fitted` 以 2.5% 为步长缩小字号（连同 tracking 按比例）直到宽度适配，下限为原始大小的 80%。
- `FrameOptions` 默认值：`ArchivalPaper` + `Colophon` + `hairline: true` + `caption: true` + `plate: 1` + `title: None` + `signature: None`；`sanitized()` 将 `plate` 钳制为 `max(1)` 并清理标题/署名。`LayoutPlan::scaled(scale)` 用于预览，按比例缩放矩形、细线宽度（最小 1px）、字号、锚点、fit_width 与署名运行参数，并保持画布至少 1×1。
- `output_file_name` 生成 `<stem>__<surface slug>__<style slug>[-plain].jpg`（`hairline=false` 时加 `-plain`）。

### 2.5 字体排版（`typography.rs`）

- 全局 `OnceLock<FontStore>`：`fontdb::Database::load_system_fonts()` 加载系统字体，并按 `(family, weight, italic)` 缓存 `FaceData`（`Arc<Vec<u8>>` 字体字节 + face index，`Mutex<HashMap>`）。
- 字体回退链（`face_chain`）：
  - `Serif`：Iowan Old Style → Baskerville → Georgia → Times New Roman（400，正体）；
  - `SerifItalic`：同上斜体；
  - `Sans`：Avenir Next → Helvetica Neue → Helvetica → Arial（400）；
  - `SansMedium`：Avenir Next 500 → Avenir Next 400 → Helvetica Neue 500 → Helvetica Neue 400 → Arial 400；
  - 若主链为空回退到 `fontdb` 的 generic Serif/SansSerif；所有字体角色最后追加符号/CJK 回退：Helvetica Neue、Arial Unicode MS、PingFang SC、Apple Symbols。去重按字体数据指针 + index。
- **Shaping**：`shape_text` 按字符在字体链中的首个覆盖字体（`charmap`，空格视为覆盖）切分为共享同一 face 的 run；每个 run 用 `rustybuzz`（LTR，`guess_segment_properties`）做 shaping；`tracking_em` 转成 `tracking = tracking_em * size` 逐字形加到 advance 上（末尾减一次得到精确宽度）。
- **栅格化**：`draw_runs` 对每个 `PositionedGlyph` 使用 `swash` 的 `Render` + `Source::Outline` + `Format::Alpha`，按 `size` 直接矢量轮廓栅格化（`hint(false)`），由 placement 计算像素位置，以标准 alpha 混合公式（`(dst*(255-a) + color*a + 127)/255`）直接写入交错 RGB8 canvas；`resolve_color` 将 `Ink/Muted/Hairline` 映射到调色板，并额外支持 `Black/White` 纯黑纯白。
- **署名绘制**：`draw_signature` 在文字层之后绘制 `SignatureRun`：图标边长 `size * 1.05`、图标与 handle 间距 `size * 0.40`（仅图标或仅 handle 时无间距），按 `fit_width` 以 2.5% 步长整体缩小到最低 80%，块右边界对齐 `sig.x`；图标顶边 `baseline - icon_size * 0.80`，handle 用 SansMedium、tracking 0.02，图标与文字同色。平台图标由 `signature_icon.rs` 处理：内嵌 Simple Icons 的 7 个 24×24 SVG path（CC0），用 `resvg` 以 2× 超采样渲染 alpha 后盒式降采样，按 `(platform, size)` 缓存在全局 `Mutex<HashMap>`；`draw_platform` 以单色 alpha 混合写入 RGB8 canvas。
- `typography::prewarm()` 在应用启动时同步预热 `fontdb` 与四个字体角色链，避免首次乐观首帧 / 标题渲染触发系统字体扫描。
- UI 叠加文字由 GPUI 自身渲染，不经过此模块。

### 2.6 合成、编码与组包（`render.rs`、`image.rs`、`jpeg.rs`）

- 导出：`new_canvas(plan, background)` 只给照片窗口以外的区域填底纸（窗口随后被解码覆盖）；`decorate(canvas, plan, palette, min_hairline)` 画 keyline（`draw_keyline`，四边 `fill_rect`）、rule、全部文字（`draw_runs`）与可选署名（`draw_signature`）；细线宽度取 `plan.hairline_width.round().max(min_hairline)`（导出传 2，预览传 1）。
- 预览：`compose_plan(plan, photo, palette, min_hairline)` = 新画布 + 校验照片尺寸与 `plan.photo` 取整矩形一致 + 拷贝照片 + `decorate`，与导出共享同一个 `decorate`。
- `encode_jpeg`：TurboJPEG 压缩，`set_quality(quality)`，`set_subsamp(Subsamp::None)` 即 4:4:4 色度采样，避免细小题注字与高像素细节在色度下采样中受损。
- `jpeg::assemble_with_extras(encoded, exif_app1, icc, extras, dpi, comment)`（`assemble` 是 `extras = &[]` 的薄封装）：先 `scan_body` 从 TurboJPEG 输出中找到第一个非 APPn/COM 标记（通常是 DQT）作为图像体，丢弃编码器自带的 APP/COM 段；然后重新拼装：
  1. SOI；
  2. APP0 JFIF v1.01，单位 DPI，`DEFAULT_DPI = 300`；
  3. APP1 Exif（若提供，且 ≤ 65533 字节，否则报 `Metadata` 错误）；
  4. APP2 ICC_PROFILE 分块（`ExportColor::output_icc()`）：单块 payload 最大 `65533 - 14 = 65519` 字节，超过 255 块报 `Icc` 错误；
  5. `extras`：仅接受 `0xE0..=0xEF | 0xFE` 且 payload ≤ 65533 字节的段（否则报错而不是静默跳过），按原顺序原样写回；与 `comment` 相同的 COM 跳过；
  6. COM 注释 `PLATEN_COMMENT = "Framed with Platen 1.0"`；
  7. 编码图像体。
- 组包后再次 `jpeg::parse` 复检 `icc_preserved`（输出 ICC == `ExportColor::output_icc()`）与 `exif_preserved`（`exif_equivalent` 语义比对机身/镜头/焦距/光圈/快门/ISO/日期/作者/版权/Film Simulation，并确认源有尺寸 tag 时输出尺寸 tag 已更新为画布尺寸；不受缩略图替换影响）。
- `write_atomic(path, bytes)`：同目录 `.name.<pid>-<seq>.platen-tmp` 写完后 `rename`，失败时删除临时文件；中断不会在目标名下留下截断的 JPEG，读者只会看到旧文件或新文件。CLI 的 preview 与 manifest 也走它。`same_file(a, b)` 按 `(dev, ino)` 判定（覆盖 `./` 别名、硬链接、大小写不敏感卷上的大小写变体）。
- 常量：`PLATEN_SOFTWARE = "Platen 1.0"`、`DEFAULT_DPI = 300`、`DEFAULT_QUALITY = 96`、`EXIF_THUMB_LONG_EDGE = 160`。`render_file` 读取整文件 → `PhotoSource::from_bytes` → `render_bytes`，`total_ms` 包含读文件。
- `RenderReport` 记录源/输出尺寸与 MP、surface/style/hairline/caption/plate/quality、ICC/EXIF 存在与保留状态、`export_color`（如 `Adobe RGB (1998) (verbatim)`、`… → sRGB`、`untagged (no ICC)`）、`exif_thumbnail`、`dropped_segments`、字节数、各阶段耗时（decode/compose/encode/assemble/write/total，毫秒）与进程峰值 RSS（`getrusage(RUSAGE_SELF).ru_maxrss`，进程级而非单任务）。

## 3. 预览解耦（`preview.rs` + `app/preview.rs`）

导出使用全分辨率 + 源 ICC 空间；UI 预览完全走独立的低成本路径，保证调参时切换流畅：

- **常量**：`DISPLAY_BASE_LONG_EDGE = 2400`（UI 预览用照片缓冲的长边）、`PREVIEW_SHEET_WIDTH = 2000`（合成预览整张长边宽度，2x Retina 下接近画布 1:1）、`THUMB_LONG_EDGE = 256`（底片条缩略图）。
- **DCT 缩放解码**：`display_image_from_bytes(data, icc, orientation, target_long_edge)` 调用 `image::decode_jpeg_scaled_rgb`；`choose_scaling_factor` 遍历 `Decompressor::supported_scaling_factors()`，在比例 ≤ 1.0 且缩放后长边 ≥ 目标的候选中选择“最小但仍覆盖目标”的缩放因子（比暴力缩放省大量解码时间），随后应用 EXIF 方向、用 `fast_image_resize` 的 Lanczos3 卷积缩放到精确目标长边（保持比例、最小 1px），最后仅当源 ICC 非 sRGB 时用 lcms2 转到 sRGB。
- **预览合成**：`render_preview(base_srgb, meta, opts, sheet_width)` 调用与导出完全相同的 `build_layout`，按 `scale = min(sheet_width / full.canvas_w, 1.0)`（**从不放大**；`display_image_from_bytes` 同样只缩小，小图不会被放大到 2400 / 256 px）得到 `plan.scaled(scale)`，将 sRGB base 用 Lanczos3 resize 到 `plan.photo` 取整矩形，再用 sRGB `ResolvedPalette` 与 `min_hairline = 1` 调用同一个 `compose_plan`。因此版式几何与导出严格同源，只是分辨率与色彩空间不同。
- **缩略图**：`render_thumbnail` 即 `display_image_from_bytes(..., THUMB_LONG_EDGE)`，快速生成 sRGB 底片缩略图。
- **占位首帧**：`render_placeholder_preview(meta, opts, sheet_width)` 复用 `build_layout` 与同一 `decorate`，把照片窗口填为 `background * 90% + ink * 10%` 的中性底块，保留底纸、细线、题注、标题与署名；尺寸与同宽度真实预览一致。
- **乐观首帧 + 淡入**：`PlatenApp` 保存 `base_cache: VecDeque<(PathBuf, Arc<RgbImage>)>`，容量 `BASE_CACHE_CAP = 3`（最近使用 3 张 LRU），缩略图生成时同时保存 256 px sRGB 像素 `thumb_rgb`。`optimistic: Option<PreviewImage>` 在 UI 线程同步生成 1200 px 首帧（`OPTIMISTIC_SHEET_WIDTH`），来源优先级为：缓存 base(2400) → `thumb_rgb`(256) → `render_placeholder_preview`；缩略图晚到时若当前选中项仍无 base 缓存会再刷新一次首帧。`request_preview` 在启动后台任务前先调用 `refresh_optimistic`，因此切换照片 / 底纸 / 版式 / 标题 / 署名后，下一帧就显示新布局与新照片的低清版本或占位画框，不再黑屏，也不再使用 0.32 透明度的旧图变暗状态。`PreviewKey` 包含 path 与完整 `FrameOptions`（含 title/signature/plate）；`request_preview` 以 `PreviewKey` 去重、递增 `preview_seq`，后台任务在读文件 / 解码前检查共享的 `preview_latest: Arc<AtomicU64>`，被取代即放弃（快速连按 `←/→` 不会排队解码一串 100MP 图）；UI 线程再以 `folder_seq` + `preview_seq` 丢弃过期结果并回填 base 缓存。`render_canvas` 把最终 2000 px 预览叠在 optimistic 层上，以 `("preview-fade", preview_fade_seq)` 的 180 ms ease-out-quint 动画淡入（无 optimistic 层时直接显示最终图）。

## 4. 批量导出（`batch.rs`）

- `variant_specs(inputs, variants, first_plate)`：输入 × variant（input-major），版号按输入位置从 `first_plate` 递增——与 App 胶片条 `idx + 1` 同一规则。
- `plan_jobs(specs, out_dir)` 为每个 `(input, options)` 生成 `BatchJob { input, output, options.sanitized() }`，顺序与 specs 一致：文件名为 `output_file_name`（`<stem>__<surface>__<style>[-plain].jpg`）；用小写化的 `HashSet` 登记已用名，任何冲突（同 stem 的 `A.jpg` + `A.jpeg`、或仅大小写不同——在默认大小写不敏感的 APFS 上是**同一个文件**）取最小可用的 `-2`、`-3`… 后缀，最终名字也登记，后续任务不会再撞上。CLI batch、App 导出全部、App 导出当前都用它命名。
- `run_batch(jobs, quality, threads, progress)`：创建独立的有界 rayon 线程池（`workers = threads.max(1).min(total.max(1))`，线程名 `platen-export-{i}`），`pool.install` 内 `into_par_iter().enumerate()` 并行跑 `render_file`。每个任务独立完成解码/合成/编码，峰值内存由 worker 数而非批大小决定（每个 100MP worker 约 0.6 GB）。通过 `AtomicUsize` 计数并在每个任务完成时调用 `progress(BatchProgress { done, total, label, ok, elapsed_ms })`（回调发生在 worker 线程）。结果按任务序号收集后拆分为 `outputs` / `errors`，返回 `BatchSummary`（total/succeeded/failed/workers/wall_ms/peak_rss_mb/output_bytes/outputs/errors）；`outputs` 中每条 `RenderReport` 带实际 `plate`，可直接驱动 `verify`。

## 4a. 灯箱（`lightbox.rs`、`subject.rs`）

- `plan_lightbox`：纯几何。每张照片得到画幅（`FilmFormat::native` 按长宽比，或指定）、片窗内的裁切范围、毫米尺寸；135 按横竖分组剪成最多 6 格的片条，120 单张，4×5 单页；645 横幅与 135 竖幅所在胶片竖放。枚举剪法 × 24 种行宽，以轮廓接近画面比例、铺得满、片条长为评分取最优。所有片窗共用一个 `px_per_mm`，尺寸各自取整，因此同画幅像素大小一致。胶片不做随机倾斜：片窗保持像素矩形，才能逐像素校验。
- `develop`：DCT 缩放解码 → 转正 → 转 sRGB → 裁切并缩放到片窗像素。只有需要裁切的照片才调用 `subject::find_subject`（Vision 人脸矩形 + 注意力显著性）；`place_crop` 先居中，再只移动到容得下人脸与主体为止。Vision 不可用时居中裁切。
- `compose_lightbox`：乳白板（径向衰减、云纹、颗粒）与金属边框、接触阴影、片基（有符号距离场描出齿孔、4×5 缺口与圆角）、照片、片边字（机身 / 焦距 / 光圈 / 快门、编号、日期；小于 5 px 不画）。照片像素不被灯光染色。
- `render_lightbox` 用 6 个 worker，嵌入 sRGB、不写 EXIF；`verify_lightbox` 回读成片，查尺寸、ICC、统一比例尺（≤ 0.51 px）和每张画面的 PSNR（≥ 36 dB）。
- App（`app/lightbox.rs`）：先用缩略图铺一版，再读需要的文件重铺（缩略图已够清晰且不裁切的不读）；`lightbox_seq` / `lightbox_latest` 与查看器同一套取消方式。扫描文件夹期间等 `finish_scan` 再铺。

## 5. 导出校验（`verify.rs`）

`verify_export(input, output, opts, check_pixels)` 读两端头部解析容器与元数据，重算期望版式并输出 `VerifyReport { ok, checks: Vec<VerifyCheck>, ... }`，全部 check 通过才 `ok = true`。期望值与导出共享 `export_plan` / `ExportColor`，不各自重新推导。检查项：

1. `dimensions`：输出 SOF 宽高 == 期望画布 `plan.canvas_w × plan.canvas_h`。
2. `icc_profile_bytes`：输出 ICC == `ExportColor::output_icc()`（RGB 源逐字节等于源 ICC；灰度源为 sRGB；无 ICC 源输出也无 ICC）。
3. `extra_metadata_segments`：源与输出的 `extra_segments` 直接相等（两侧的 Platen COM 与 codestream 绑定段在解析时就已分离），detail 中列出按策略丢弃的段。
4. `exif_capture_fields`：Make、Model、LensModel、FocalLength、FNumber、ExposureTime、ISO、DateTimeOriginal、Artist、Copyright、SerialNumber、FilmSimulation 与源逐字段一致；EXIF 存在性两侧一致；有 EXIF 时 Orientation 必须为 1（像素已按显示方向写出）。
5. `exif_dimension_tags`：源 EXIF 带尺寸 tag（`exif_raw_dimensions` 为 `Some`）时输出必须等于画布尺寸；源无尺寸 tag 时输出也不应出现。
6. `fujifilm_makernote`：Film Simulation 字段一致（两者都 `None` 视为通过）。
7. `jfif_density_300dpi`：输出 APP0 JFIF density 必须为 `(1, 300, 300)`。
8. `mat_surface_color`：以 1/8 DCT 缩放解码输出，在顶部底纸带取均值，与 `ExportColor::palette(surface).background` 比较，容差 ±4。旧版不查底纸颜色，换错底纸也会 PASS。
9. `photo_region_psnr`（仅 `check_pixels = true`，CLI `--pixels`）：源图经 `decode_export_pixels`（与导出同一解码/取向/色彩路径），输出全量解码，在 `plan.photo` 取整矩形内计算 RGB PSNR，阈值 36.0 dB；区域为空时返回 0（判失败而不是满分）。

## 6. CLI（`crates/platen-cli/src/main.rs`，二进制 `platen`）

`clap` derive 定义，参数 `--surface paper|rag|darkroom`（默认 paper）、`--style colophon|folio|museum`（默认 colophon）、`--no-hairline`、`--no-caption`、`--plate N`（render/preview/verify 为该张版号；batch 为第一张的版号，默认 1），以及 preview/render/batch/verify 共用的 `ContentArgs`：`--title <标题>`、`--social x|bilibili|github|qq|instagram|weibo|youtube`、`--handle <账号>`、`--sig-tone auto|black|white`（经 `apply_content` 写入 `FrameOptions`；verify 用同一组内容参数复算期望）。子命令：

- `inspect <paths...> [--json]`：路径可为文件或目录；文本模式打印尺寸/MP/比例、相机与镜头、曝光行、日期与 offset、作者/版权、ICC 描述/字节/分块数、EXIF 存在性、Software、序列号、Film Simulation 及 grain/color chrome；JSON 模式输出数组（含完整 `PhotoMetadata`、file_bytes、icc_*、has_exif、jfif_density、`export_color`、`carried_segments`、`dropped_segments`）；文本模式同样打印导出色彩决策与会被丢弃的段。
- `preview <input> -o <output>`（默认 `--width 2000`=`PREVIEW_SHEET_WIDTH`、`--quality 95`）：以 2400px base + `render_preview` 生成 sRGB 预览 JPEG（4:4:4），stderr 打印 base/compose/total 毫秒数。
- `render <input> -o <output>`（默认 `--quality 96`、`--plate 1`）：全分辨率导出 `render_file`，文本或 `--json` 输出 `RenderReport`。
- `batch <inputs...> -o <out_dir>`：输入按规范化路径去重、自然序排序；`variant_specs` + `plan_jobs` 生成任务；`--all-surfaces` / `--all-styles` 可展开为 3×3 variant 矩阵；`--plate N` 为第一张的版号；`--quality 96`；`--jobs N`（1..=64，默认 `available_parallelism().clamp(2, 6)`，与 App 一致）；`--manifest <path>` 写出 `BatchSummary` JSON；`--quiet` 关闭逐张进度（非 quiet 时逐行打印到 stderr）；任一 job 失败则最终返回错误。
- `verify <input> <output>`：按与导出相同的 surface/style/hairline/caption/plate 复算期望并运行 `verify_export`；`--pixels` 启用 PSNR，`--json` 输出 `VerifyReport`；失败时非零退出。
- `bench <dir>`：依次测量 头部导入（`PhotoSource::from_path`）、全目录缩略图（rayon 池）、最大照片 3 次 base 解码、3 底纸 × 3 版式共 9 次 2000px 预览合成、单张最大照片全分辨率导出、以及全目录批处理；`--out-dir` 缺省为系统临时目录下 `platen-bench-out`；`--json` 输出完整测量 JSON（字段含 import/thumbnails/preview_base_decode_srgb/preview_compose_2000px/single_export/single_output_mp_per_s/batch）；`--surface` 可选；目录中没有可读照片时报错退出。具体数值取决于机器与样本，本文档不记录任何基准数字。

## 7. GPUI 桌面应用（`crates/platen-app`）

### 7.0 模块划分

| 文件 | 职责 |
| --- | --- |
| `src/main.rs` | 动作声明、启动参数、键位表、菜单、窗口选项 |
| `src/app/mod.rs` | `PlatenApp` 状态、`frame_options`、持久化（`persist`）、toast、根 `Render` 与动作分派 |
| `src/app/library.rs` | 打开路径（`load_paths` / 选择器）、缩略图队列、选择与 `step`、作品名输入同步 |
| `src/app/lightbox.rs` | 灯箱视图：草稿 / 终稿两遍铺片、点选、逐张画幅、导出 |
| `src/app/preview.rs` | base 缓存、乐观首帧、2000 px 预览请求 |
| `src/app/export.rs` | `ExportTarget` / `ExportState`、导出目录、导出当前 / 全部、取消、访达定位 |
| `src/app/viewer_mode.rs` | 原图查看器的解码、缩放、平移与视图 |
| `src/app/chrome.rs` | 标题栏、胶片条、画布、空状态、状态栏、toast |
| `src/app/inspector.rs` | 检查器分区与导出页脚 |
| `src/paths.rs` | `expand_paths`（输入 → 照片列表 + 项目目录）、`display_path`、`clamp_chars` |
| `src/settings.rs` | `AppSettings` / `FramePrefs` 读写（逐字段容错、原子写入） |
| `src/widgets.rs` | 无状态控件：文字、按钮、chip、分段控件、开关、`RenderImage` 构造 |
| `src/viewer.rs` | 查看器纯几何（缩放、解码目标、平移钳制），可单测 |
| `src/theme.rs` | 颜色与字体 token |

`app/` 下各子模块都是 `impl PlatenApp` 的分片：Rust 的私有字段对定义模块及其子模块可见，所以状态字段无需 `pub(crate)`。

### 7.1 入口（`src/main.rs`）

- 参数解析（`parse_args`，有单测）：`--folder|-f <path>`（可重复）、`--out|-o <dir>`，以及任意数量的位置参数（文件夹或单张 JPEG）；`-` 开头的未知参数忽略。没有任何路径时 `inputs = None`，由 `PlatenApp::new` 决定打开什么：`./test` 存在则用它（开发便利）→ 上次成功打开的输入（`settings.recent_inputs`，只保留仍存在的）→ 从 Finder 启动（cwd 为 `/`）时 `~/Pictures`（不存在则 `$HOME`）→ 当前目录。
- 导出目录优先级：`--out`（`ExportTarget::Fixed`，仅覆盖本次启动，不写入设置）> 已记住的 `settings.json` `export_dir`（`Fixed`）> 跟随项目（`ExportTarget::BesideFolder`：`<当前文件夹>/Platen Exports`，切换文件夹后随之变化）。
- `QuitMode::LastWindowClosed`：关闭唯一的窗口即退出进程；`on_app_quit` 钩子会先 `persist()`，输入框编辑到一半直接 `⌘Q` 也不丢作品名。
- 动作：`PrevPhoto, NextPhoto, SetPaper, SetRag, SetDarkroom, CycleStyle, ToggleHairline, ToggleCaption, ExportCurrent, ExportAll, CancelExport, RevealExports, OpenFolder, OpenPhotos, OpenPaths, OpenViewer, ViewerClose, ViewerFramed, ViewerZoom25/50/100/200, BlurInput, ToggleFocus, ExitFocus, QuitApp`。
- 初始化：`gpui_kit::init` 后切到 Dark 主题并覆盖 `foreground/muted_foreground/border/input/selection/caret/background`；`platen_core::typography::prewarm()` 预热字体库。
- 窗口：初始 `1480 × 920` 居中，**最小 `980 × 640`**（底片条 + 检查器 + 可用画布），透明标题栏（traffic light `(18, 18)`），`app_owns_titlebar_drag: true`。
- 键位上下文是动态的：查看器打开时为 `PlatenViewer`；输入框聚焦时为 `PlatenInput`（单字母 / 数字 / Space 交给输入框）；其余为 `Platen`。

**快捷键**（`key_bindings()`）：

| 上下文 | 按键 | 动作 | 行为 |
| --- | --- | --- | --- |
| `Platen` | `←` / `↑` / `k` | PrevPhoto | 上一张（首张回绕到末张） |
| `Platen` | `→` / `↓` / `j` | NextPhoto | 下一张（末张回绕到首张） |
| `PlatenViewer` | `←` / `k`、`→` / `j` | PrevPhoto / NextPhoto | 查看器内切图，原图同步切换 |
| `Platen` | `1` / `2` / `3` | SetPaper / SetRag / SetDarkroom | 底纸 |
| `Platen` | `b` | CycleStyle | 版式循环 Colophon → Folio → Museum |
| `Platen` | `h` / `c` | ToggleHairline / ToggleCaption | 开关细线 / 题注 |
| `Platen` | `Tab` | ToggleFocus | 开关专注预览（隐藏底片条与检查器） |
| `Platen` | `Esc` | ExitFocus | 专注模式下退出专注；否则关掉当前 toast |
| `Platen` | `Space` | OpenViewer | 打开原图查看器 |
| `PlatenInput` | `Esc` | BlurInput | 输入框失焦，恢复主快捷键 |
| `PlatenViewer` | `Esc` / `z` / `Space` | ViewerClose | 关闭查看器 |
| `PlatenViewer` | `0` / `1` / `2` / `3` / `4` | ViewerFramed / ViewerZoom25 / 50 / 100 / 200 | 缩放预设 |
| 三种上下文 | `⌘E` / `⇧⌘E` / `⌘.` | ExportCurrent / ExportAll / CancelExport | 导出当前 / 导出全部 / 取消批量导出 |
| 三种上下文 | `⌘O` / `⇧⌘O` / `⌘Q` | OpenPaths / OpenFolder / QuitApp | 联合选择器 / 仅文件夹 / 退出 |

“三种上下文”的绑定由 `GLOBAL_CONTEXTS` 循环生成，单测 `global_commands_are_bound_in_every_context` 保证每个上下文各一份、无遗漏无重复。菜单：Platen → 打开照片或文件夹… / 打开照片… / 打开文件夹… / 查看原图 / 导出当前 / 导出全部 / 取消导出 / 在访达中打开导出目录 / 退出 Platen；显示 → 上一张 / 下一张 / 三种底纸 / 切换版式 / 切换细线 / 切换题注 / 专注预览。

### 7.2 状态与持久化（`src/app/mod.rs`、`src/settings.rs`）

`PlatenApp` 状态分组：项目（`folder`、`export_target`、`photos: Vec<PhotoEntry>`、`selected`）；所有照片共用的装裱选择（`surface`、`style`、`hairline`、`caption`、`signature_platform`、`signature_handle`、`signature_tone`）；界面（`focus_mode`、`focus_handle`、`strip_scroll`、`title_input` / `handle_input`）；预览管线（`preview`、`optimistic`、`preview_seq` / `preview_latest`、`preview_loading`、`preview_error`、`preview_fade_seq`、`base_cache`）；打开（`open_seq`、`folder_seq`、`scanning`、`thumb_next`、`thumb_workers`）；导出（`export_state`、`export_inflight`）；反馈（`toast`、`toast_seq`、`folder_error`）；查看器（`viewer`、`viewer_seq`、`viewer_latest`）；`settings`。`PhotoEntry` 除路径、元数据、ICC 描述与缩略图外带 **`title`：该张照片自己的作品名**。

- `frame_options(idx)`：`plate = idx + 1`、该张的 `title`（trim 后非空才为 `Some`）、共用署名，最后 `sanitized()`。预览、导出当前、导出全部都经它取选项，所以“导出全部”时每张照片带的是自己的作品名。
- `update_frame(cx, change)`：对比修改前后当前照片的 `FrameOptions`，有变化才 `request_preview`。底纸 / 版式 / 开关 / 署名平台 / 色调的 setter 在它之后立即 `persist()`；两个输入框的 `Change` 只改内存（按 60 / 48 字符截断并回写），`Blur` / `PressEnter` 时 `persist()`。
- `persist()`：把 `frame_prefs()` 与当前照片的作品名（`set_title`，空串即删除）合并进 `settings` 的副本，与旧值相等则不写盘；写失败发 toast。调用点：装裱选择变化、输入框失焦 / 回车、`load_paths` 替换照片前后、退出。
- `AppSettings`：`export_dir`、`frame: FramePrefs { surface, style, hairline, caption, signature }`、`recent_inputs`（规范化的绝对路径，最多 32 条）、`titles: BTreeMap<路径, 作品名>`。`load_from_path` 先解析成 `serde_json::Value`，再**逐个顶层字段**反序列化，失败的字段回落默认值——旧版只有 `export_dir` 的文件、或含本版不认识的底纸名，都不会连累其他字段（单测 `damaged_fields_reset_independently`）。`sanitized` 裁剪账号 / 作品名长度并丢弃空条目；启动时 `prune_missing_titles` 去掉已不存在的照片，使文件大小受磁盘上真实照片数约束。写入为同目录临时文件 + rename。
- Toast：`toast(text, kind, cx)` 替换当前提示并在 4.2 s 后按 `toast_seq` 自动清除（期间被新提示替换则旧定时器不生效）；渲染在根节点的绝对定位层，所以专注模式与查看器中也可见；点击或 `Esc` 关闭。打开失败（有照片时）、跳过不支持的文件、目录设置变化、导出目录不存在、设置写失败、选择器报错都走 toast；尚无照片时的打开失败写 `folder_error`，显示在空画布里。

### 7.3 照片、预览与查看器

- `load_paths(inputs, window, cx)`（`library.rs`）：后台执行 `paths::expand_paths` 展开输入——目录用 `list_photos`，单文件必须是 JPEG，规范化去重，文件名自然序；项目目录为所有输入锚点（文件夹算它自己、文件算其父目录）的最深公共目录，因此空文件夹的提示显示真实路径而不是 `.`。随后在后台每 16 张（`SCAN_CHUNK`）一批 `PhotoSource::from_path` **并调用 `export_color()`**（只看头部）：CMYK / YCCK、>8 bit、非 RGB / 灰度 ICC 在这里就被跳过，全部读完后以一条 toast 报告首个原因。每批按自然序追加，已有照片的序号（版号）与选中项不会移动。第一张可读照片到达时才替换旧照片（`begin_folder`）：先 `persist()` 保存旧照片的作品名，再失效查看器 / 预览序号、重置预览与缓存，写入 `folder` 与 `recent_inputs`；全部不可读则旧照片保持不变。每次打开领取递增的 `open_seq`，提交后写入 `folder_seq`：编号更小的扫描随即停止，而失败的后续打开不会中断正在进行的扫描。`scanning` 为真时“导出全部”拒绝执行，避免漏掉尚未列出的照片。**导出状态不重置**：切换文件夹时正在进行的导出继续显示进度，完成后的“在访达中显示”仍指向原输出。
- `spawn_thumbnails`：每批照片追加后把 worker 补足到 `THUMB_WORKERS = 4`；worker 经 `claim_thumbnail` 按胶片条顺序领取，追上扫描进度即退出。回到 UI 线程校验 `folder_seq` 后写入 `thumb` / `thumb_rgb`，若正是当前选中且尚无 base 缓存则用缩略图升级乐观首帧。
- `select_index` / `step(delta)`：`step` 用 `rem_euclid` 首尾回绕，主界面与查看器共用；`select_index` 更新选中、滚动胶片条、`sync_title_input`（`set_value` 不会发 `Change`，所以不会把上一张的标题写进下一张）、请求预览，查看器打开时再 `sync_viewer_photo`。
- 乐观首帧与预览（`preview.rs`）：`refresh_optimistic(force)` 同步合成 1200 px 首帧，素材优先级 base 缓存（2400 px）→ `thumb_rgb`（256 px）→ `render_placeholder_preview` 占位画框。`request_preview` 先 `bump_preview_seq` 并刷新首帧，再后台生成 2000 px 预览（命中 base 缓存则复用，否则头部解析 + `display_image_from_bytes` 2400 px）；后台在解码前后检查 `preview_latest`，被取代时若已解码出新 base 仍交回 UI 缓存（快速来回切换时下次命中），但不合成。UI 线程以 `folder_seq` 与 `preview_seq` 守卫，写入 `preview` 并递增 `preview_fade_seq` 触发 180 ms 淡入。现有 `preview` 的 key 已与目标一致时只递增序号作废在途请求。
- 原图查看器（`viewer_mode.rs`，几何见 `viewer.rs`）：`open_viewer` 以 `ViewerZoom::Framed`（与主画布同宽）打开；`request_viewer_decode` 按缩放预设、`scale_factor` 与 `canvas_avail` 计算所需长边（百分比预设按设备像素 1:1，上限 12000 px，只升不降），优先复用足够大的 base 缓存，否则 `display_image_from_bytes(target)` + `into_bgra`；`viewer_latest` / `viewer_seq` 丢弃过期解码。拖动与滚轮都走 `pan_viewer` → `clamp_pan`；非“装裱大小”时舞台显示抓手光标；双击在 装裱大小 ↔ 100% 间切换。

### 7.4 导出（`src/app/export.rs`）

- `ExportState`：`Idle` → `Running { done, total, label, started, cancel: Option<Arc<AtomicBool>> }` → `Finished { ok, message, detail, reveal: Option<Reveal> }`，`Reveal::File`（单张，访达中选中该文件）/ `Reveal::Folder`（批量，打开目录）。
- `can_start_export`：无照片或正在运行时静默忽略；`export_inflight` 为真（上一个后台任务还没真正结束）时 toast “上一个导出仍在收尾”。
- 导出当前：输出路径取自整条胶片条 `plan_jobs` 的第 `idx` 项（与“导出全部”同名规则，`A.jpg` / `A.jpeg` 不互相覆盖），后台 `render_file(..., 96)`；完成消息 `已导出 {文件名}`，次行 `{w} × {h} · {MB} · {s}`。
- 导出全部：`plan_jobs(export_specs(), export_dir)` → `run_batch_cancellable(jobs, 96, clamp(核数, 2, 6), progress, Some(&cancel))`；进度槽 `Arc<Mutex<Option<BatchProgress>>>` 由 UI 侧循环每 90 ms（`background_executor().timer`）排空。`cancel_export`（`⌘.` / “取消”）置位标志：`run_batch_cancellable` 在每个任务开始前检查，未开始的计入 `BatchSummary::cancelled`，已开始的照常原子写完。完成消息区分 `已导出 N 张` / `已取消 · 导出 k / N 张` / `m 张失败 · 导出 k / N 张`，次行为耗时、线程数与峰值内存，或首个错误。
- 导出目录：`export_dir()`；`choose_export_dir` / `follow_project_export` 改 `export_target` 后立即写 `settings.export_dir` 并 toast；`open_export_dir`（页脚“打开”、菜单“在访达中打开导出目录”）用 `cx.open_with_system`，目录尚不存在时提示；`reveal_last_export` 用 `cx.reveal_path` / `open_with_system`。

### 7.5 视图（`chrome.rs`、`inspector.rs`、`widgets.rs`）

- 根节点 `#platen-root`：动态 `key_context` + `track_focus`、全部动作监听、拖放（`can_drop` / `on_drop::<ExternalPaths>`，拖入时先关闭查看器）；查看器打开时只渲染查看器，否则 标题栏 → 主体行（专注模式只留画布）→ 状态栏；toast 叠在最上层。字体 `Avenir Next`，回退 PingFang SC / Hiragino Sans GB / Arial Unicode MS / Apple Symbols / Helvetica。
- 标题栏：衬线 “Platen” + “装裱台”（`.pl(84)` 避开交通灯），中间文件名（过长截断）与 `{w} × {h} · {比例} · {MP}`，右侧 `打开…`（⌘O，联合选择器，与快捷键一致）/ `导出全部`（⇧⌘E）/ `导出当前`（⌘E）；禁用态按钮去掉底色、悬停与指针（此前 Primary 禁用时仍是亮白底）。
- 胶片条（宽 124）：66 px 缩略图 tile + 两位序号（有作品名时跟一个衬线 `T`）+ 比例；aria 标签含作品名。
- 画布：可用区域由 `canvas_avail(window)` 统一计算（查看器的“装裱大小”也用它）；乐观首帧在下、最终预览在上淡入；纸面阴影加一圈 7% 白色细环，暗房炭黑底纸在近黑画布上也有清晰边缘；拖入文件时画布底色变为 `CANVAS_DROP`；预览生成中左下角显示呼吸点 “显影中”，右下角提示 “双击或 Space 查看原图”。空状态：“装入照片” + `打开照片或文件夹…`（⌘O）/ `打开文件夹…`（⇧⌘O）+ 拖放提示；打开失败时标题为“尚未装入底片”并显示原因。
- 检查器（宽 304，`#inspector-scroll` 可滚动，1480×920 下无需滚动即可看到拍摄信息）：底纸为三张色卡（底纸色 + 照片窗 + 墨色短线，右下角是快捷键数字）；版式为分段控件（`#style-{slug}`），下方一行说明该版式的结构；细节为并排的 细线 H / 题注 C 开关；作品区为本张作品名（右侧注明“仅第 NN 张”）、署名平台 chip、账号输入、有署名时才出现的色调 chip；拍摄区列出机身、镜头、曝光、胶片模拟、日期、色彩、尺寸。页脚：输出路径（过长时省略开头）、`跟随项目` / `选择目录…` / `打开`，以及导出状态（运行中：进度文案、用时、`取消`、按比例宽度的进度条、当前文件；完成：状态点、消息、`在访达中显示`、次行细节；空闲：输出格式说明）。
- 状态栏：左侧 7 组快捷键提示；右侧在导出运行时显示 `导出中 k / N`（专注模式下也能看到进度），再是序号、`成片 {w} × {h} · {MP}`（`build_layout` 计算）与 ICC 描述。
- 控件（`widgets.rs`）：`screen_button`（Primary / Outline / Ghost，含禁用态）、`choice_chip`、`segmented`、`switch_track`、`compact_button`、`link_button`、`viewer_button`、`field_label`、`meta_row`、`canvas_note`、`text_field`；`render_image_from_bgra` 直接把 BGRA 缓冲包装成 `RenderImage`（查看器路径零额外拷贝），`render_image_from_rgb` 先 `to_bgra()`。
- 主题 token 位于 `crates/platen-app/src/theme.rs`：`SHELL 0x121211`、`CANVAS 0x0A0A09`、`CANVAS_DROP 0x15140F`（拖放高亮）、`RAISED 0x1A1917`、`RAISED_STRONG 0x24221E`（分段控件选中、toast 底）、`ROW_HOVER/TILE 0x171614`、`LINE 0x23221F`、`LINE_SOFT 0x1C1B18`、`LINE_STRONG 0x36332D`、`INK 0xEDE9E0`、`INK_SOFT 0xC7C1B4`、`MUTED 0x928C80`、`FAINT 0x666158`、`ACCENT 0xD8C5A3`、`PAPER 0xF2EDE3`、`PAPER_HOVER 0xFBF7EF`、`PAPER_LINE 0xDDD5C7`（查看器白纸舞台细边）、`PAPER_INK 0x181714`、`PAPER_INK_SOFT 0x79736A`、`SWITCH_OFF 0x3B3730`、`DANGER 0xD98D7D`；字体常量 `UI_FONT = "Avenir Next"`、`SERIF_FONT = "Iowan Old Style"`；`hex(rgb)` 把版式调色板转为 24-bit token，`tracked(text)` 用 hair space 模拟小号大写标签的字距。