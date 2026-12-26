# Platen 代码审查与 QA 报告

- 审查基线：commit `be9824e`（工作区 `/Users/fish2lab/Project/Platen`）
- 实际运行二进制：`target/debug/platen`（mtime 04:45，对应基线 `be9824e`）
- 约束：未修改任何源码、未 commit、未执行 `cargo build/test`（target/ 正在 release build）；所有运行证据来自已构建 CLI 与 `/tmp/platen_qa` 临时文件。
- **并发改动提示**：审查期间工作区出现他人未提交改动（04:51–04:54）：`crates/platen-cli/src/main.rs`、`crates/platen-core/src/{icc,render,verify}.rs`，并新增 `assets/`、`docs/`、`scripts/`、`crates/platen-core/tests/`。本文每条发现都标注了「基线状态 / 当前工作区状态」；标为“工作区已修”的项**仅通过阅读 diff 确认，因二进制未重建，未做运行时复测**。

---

## 第三轮验收：App 体验、功能与布局（2026-12-19）

基线 `cba47d5`。范围：桌面 App 的使用体验、功能缺口与布局（不做性能工作）；core 只为取消导出新增 `run_batch_cancellable`。方法：gpui-kit driver 在 1480×920 与 980×640 下逐项实操并截图；App 导出的文件用 `platen verify --pixels` 做端到端校验。

| # | 问题（旧行为） | 处理 |
| --- | --- | --- |
| U1 | **作品名是会话级全局**：给第 1 张起名后切到第 2 张仍是同一个名字，“导出全部”把同一个作品名印到每一张上；重启后作品名、署名、底纸、版式全部丢失 | 作品名按照片保存（`PhotoEntry::title`，`settings.titles` 按路径持久化），署名与装裱选择全局共用并持久化；`on_app_quit` 兜底保存输入框中未提交的编辑。实测：导出全部后第 1 张（秋日）、第 2 张（夜曲）、第 3 张（无）各自 `verify --pixels` PASS，第 3 张拿“秋日”去校验则 FAIL |
| U2 | 空文件夹的提示显示为 `. 里没有 JPEG 照片`（项目目录取自照片的父目录，没有照片就退化为 `.`） | `paths::expand_paths`：项目目录取所有输入锚点的公共祖先，空文件夹锚点即其自身；单测覆盖 |
| U3 | 没有照片时 Primary“导出当前”仍是亮白底，看起来可点 | `screen_button` 禁用态：去底色、浅边框、无悬停与指针 |
| U4 | 标题栏“打开照片…”标注 ⌘O，但 ⌘O 实际打开的是“照片或文件夹”联合选择器 | 标题栏改为单个“打开…”，与 ⌘O 同一入口；菜单保留三个入口 |
| U5 | CMYK / 16 bit JPEG 能进胶片条，缩略图空白，直到导出才报错 | 打开时调用 `export_color()`（只读头部）拒绝，toast 报告“已跳过 … 等 N 张：不支持 …” |
| U6 | 批量导出不能取消；完成后无法跳到结果；进度条固定 256 px | `run_batch_cancellable`（任务开始前检查标志，已开始的照常原子写完；core 回归测试 `cancelled_batch_skips_unstarted_jobs_and_writes_nothing`）；“取消” / `⌘.`、“在访达中显示”、页脚“打开”；进度条按比例。实测取消后显示“已取消 · 导出 7 / 11 张”，目录中 7 个完整文件 |
| U7 | 唯一的反馈渠道是检查器底部的 `notice`：专注模式与查看器中看不到，也不会消失 | 根节点 toast 层：4.2 s 自动消失，点击 / `Esc` 关闭，专注与查看器中可见；状态栏在导出时显示 `导出中 k / N` |
| U8 | 切换文件夹会把导出状态重置为 Idle，正在进行的批量导出从界面上消失 | 导出状态不再随文件夹重置，进度与结果继续显示 |
| U9 | 1480×920 下检查器需要滚动才能看到拍摄信息；暗房炭黑底纸在近黑画布上几乎看不出边缘 | 检查器改为色卡 + 分段控件 + 并排开关（宽 304），五区一屏可见；纸面加 7% 白色细环；最小窗口 980×640 |
| U10 | `⇧⌘O` 只绑定在 `Platen` 上下文：输入框聚焦或查看器打开时按下无反应（三个上下文的 ⌘ 绑定逐条手写，漏了这一条） | `GLOBAL_CONTEXTS` 循环生成，单测保证三种上下文各一份 |
| U11 | 设置文件只有 `export_dir`；扩展字段后若整体反序列化，一个坏字段会清空全部设置 | 逐个顶层字段容错解析；单测 `damaged_fields_reset_independently` |

另：3428 行的 `app.rs` 拆成 `app/{mod,library,preview,export,viewer_mode,chrome,inspector}.rs` + `paths.rs` + `widgets.rs`，纯逻辑（参数解析、路径展开、设置读写、键位完整性）都有单测。

**验证**：`cargo test --workspace`（core 32、app 18）通过；`cargo clippy --workspace --all-targets -- -D warnings` 无告警；`scripts/check.sh` 6/6 PASS。

**已修**（2026-12-26；本轮原记为「仍未修」）：打开文件夹时 UI 线程同步读取每张照片的头部并做 `export_color()` 判定。现在展开路径与读头部都在后台，每 16 张按序追加到胶片条；缩略图 worker 从正在增长的列表领取。同机 release 实测，396 张（`test/` 11 张原片的 APFS 克隆，每次冷读用新 inode）：

| 主线程最长停顿 | 旧 | 新 |
| --- | --- | --- |
| 冷读 | 414 ms | 26 ms / 14 ms（两个目录） |
| 热缓存 | 89 / 142 ms | 13 ms |

首批 16 张在 16–48 ms 出现，全部 396 张在 0.18–0.87 s 内列完（与缩略图解码并行）。仅各跑 1–2 次，看量级；窗口被遮挡时系统会少绘制，上表可能低估绘制开销。补测带帧计数（热缓存，各 2 次）：打开瞬间旧 142 / 199 ms，新 ≤ 21 ms。新旧两版都偶发一次约 300–390 ms 的停顿，出现在头部扫描结束之后的缩略图阶段，原因未查明，**仍未修**。

顺带修复：`recent_inputs` 先改进 `self.settings` 再与自身比较，永远判为未变化，单纯打开文件夹从不落盘，重启也就回不到上次的文件夹。

---

## 第二轮验收（2026-12-19，commits `9057081` · `5df4d7f` · `121f7e8`）

基线 `237da35`。方法：真实 `test/` 照片 + 合成边界样本（APP14、MPF、灰度 ICC、CMYK、38:1 全景、1 MiB 段边界、8 种方向、大小写冲突）在旧/新 release 二进制上对照运行，并用 ImageIO（`CGImageSource`）、exiftool 做外部判读；App 用 gpui-kit driver 模式实操并截图。每个缺陷在 `crates/platen-core/tests/acceptance.rs` 有回归测试，关键修复用变异测试确认（把实现改回旧行为，15/15 被测试抓住）。

| # | 缺陷（旧行为，实测） | 修复 |
| --- | --- | --- |
| R1 | **Adobe APP14 被原样复制**到 Platen 的 YCbCr 码流上；ImageIO 优先采信 APP14 的颜色变换标志：合成样本导出后纸白底纸读成 (246,126,130)、橙红照片读成 (97,89,200) | APP14 与 MPF 归为 codestream 绑定段，丢弃并写入 `dropped_segments`；修复后 (247,246,241) / (199,60,29) |
| R2 | **MPF 索引被复制**，其偏移指向源文件，输出里是悬空指针 | 同 R1 |
| R3 | EXIF IFD1 缩略图仍是未装裱的源图，ImageIO / Finder 显示比例和内容都不对 | `refresh_thumbnail`：用装裱画布重新生成；缩略图在 TIFF 末尾时 APP1 伸缩（65:24 全景源缩略图仅 1080 B，首版原位方案只能删除），否则原位写入，放不下解除链接 |
| R4 | 灰度 ICC 源图导出失败：`ICC profile error: Could not create the object` | `ExportColor::GrayToSrgb`：转 sRGB 并嵌入 sRGB |
| R5 | CMYK 源图报 libjpeg 的 `Unsupported color conversion request` | 读头即拒绝并说明原因（CMYK/YCCK、>8 bit、无损） |
| R6 | sRGB 判定靠名字，“Linear sRGB” 等会被当作 sRGB，底纸色不转换 | 比色法探针判定；顺带修正 v4 `mluc` 记录布局解析 |
| R7 | 输出路径与源相同（含 `./` 别名、硬链接）时直接覆盖源照片 | `same_file`（dev/ino）拒绝 |
| R8 | 非原子写入，中断会留下截断 JPEG | `write_atomic`：临时文件 + rename（导出、preview、manifest） |
| R9 | 38:1 全景：底纸按画布宽度成比例，画布比照片高约 10 倍，峰值 3.4 GB 后在编码时以 `Maximum supported image dimension is 65500 pixels` 失败 | 参考宽度按 3:1 封顶；解码前检查 65500 px 上限；修复后 58614×2624，514 MB，0.39 s |
| R10 | 批量命名只按完全相同的名字去重；`A.jpg` + `a.jpeg` 在大小写不敏感的 APFS 上被两个 worker 并发写同一文件 | `plan_jobs` 小写登记，CLI 与 App 共用 |
| R11 | CLI batch 版号恒为 1，与 App 胶片条（`idx + 1`）不一致 | `variant_specs` 按自然序编号，`--plate` 指定首张；manifest 记录实际版号 |
| R12 | 1 MiB 头部恰好切在段边界时“解析成功”，其后的 ICC 分块 / XMP 静默丢失 | 只有扫描到 SOS 或读完整个文件才采用头部 |
| R13 | 对 Platen 输出再装裱会叠加第二条 Platen COM | 解析时识别并剔除自己的 COM |
| R14 | `verify` 不查底纸颜色，换错底纸也 PASS | 新增 `mat_surface_color`（±4） |
| R15 | 版式标签 Colophon=“题注” 与细节开关“题注”同名 | 画册 / 对开 / 博物馆 |
| R16 | keyline 间距用固定像素，预览缩放后与导出几何不一致 | 按画布宽度比例 + 2×线宽下限 |
| R17 | App 关闭窗口后进程留在 Dock 中，无窗口且无法重开 | `QuitMode::LastWindowClosed` |
| R18 | App 默认导出到 `cwd/exports`；从 Finder 启动时 cwd 为 `/`，导出写不进去 | 默认 `<当前文件夹>/Platen Exports`；Finder 启动默认打开 `~/Pictures` |
| R19 | App 快速连按 `←/→` 时每次请求都会完整解码一张 100MP 图 | 共享最新序号，过期任务在读文件前放弃 |
| R20 | App 每张照片一个缩略图任务（旧 P2-6 的一半） | 4 个 worker 共享队列 |
| R21 | App “导出当前”不走冲突去重：`A.jpg`、`A.jpeg` 逐张导出互相覆盖（“导出全部”则会加 `-2`） | 与“导出全部”共用 `plan_jobs` 命名；driver 实测得到两个文件 |
| R22 | 小图预览/缩略图被放大到 2400 / 256 px | 只缩小不放大 |
| R23 | CLI 显式输入 `test/A.jpg` 与 `./test/A.jpg` 被视为两张照片，渲染两次并生成 `-2` | 按规范化路径去重 |

**内存**（同机交替运行，旧 `237da35` vs 新，n=3）：单张 100MP 峰值 RSS 887 → 597 MB，耗时 0.67 → 0.65 s；输出像素逐字节相同。手段：全分辨率照片直接解码进画布的照片窗口（turbojpeg pitch 解码），去掉独立照片缓冲与拷贝；编码完成、生成缩略图后立即释放画布。11 张批量（6 workers，n=2）峰值 4546–4608 → 4099–4123 MB，墙钟时间持平。

**仍未修**：App 打开文件夹时在 UI 线程同步读取每张照片的头部（数百张时会停顿；已在 2026-12-26 修复，见第三轮）；单张导出的 JPEG 编码是单线程（约 0.34 s / 100MP；可以用 DRI + 分条并行编码再拼接 RST 段，但批量吞吐不变，没有做）。

---

## 后续修复状态（commit be9824e 之后的工作区改动）

以下修复已落地，并经过重建与测试验证（`cargo test -p platen-core --tests` 16 passed；release 版 `scripts/smoke_test.sh` 6/6 PASS；真实照片 verify --pixels 与 exiftool 对照见 README）：

- **P0-1 / P1-2（Orientation 5–8 导出失败与 verify 误报）**：`render.rs` 与 `verify.rs` 在按显示方向换算宽高后设置 `orientation = 1`；verify 只要求输出 Orientation 为 1。回归测试 `verify_accepts_rotated_source_and_normalized_orientation`。
- **P1-3 畸形 ICC panic**：`icc.rs::parse_description` 补齐 desc/mluc 边界检查与 checked 运算。回归测试 `malformed_icc_description_tags_do_not_panic`。
- **P1-4 bench panic**：`cmd_bench` 无可用照片时返回错误而非 unwrap；release CLI 实测 `Error: no readable JPEG photos in ...`（exit 1）。
- **P1-5 批处理内存**：CLI 默认 worker 改为 `clamp(2, 6)` 与 App 一致；release 实测 6 workers 11 张批处理 1.77 s / 峰值 4.9 GB（8 workers 1.58 s / 5.5 GB）。
- **P1-1 XMP/IPTC/FlashPix/原 COM 丢失**：`jpeg.rs` 新增 `JpegInfo.extra_segments` 与 `assemble_with_extras`，导出原样写回；verify 新增 `extra_metadata_segments` 检查；回归测试 `extra_metadata_segments_are_preserved_verbatim`；真实 `_FSH0158`（2 段）与 `DSCF0181`（4 段）复验通过，exiftool warning 与源一致。
- **P2-1 无尺寸标签 EXIF**：已修并回归覆盖（`verify_accepts_source_without_dimension_tags`）。
- **P2-2 batch 命名跳号**：`plan_jobs` 改用 `HashSet` 从 `-2` 起取最小可用后缀并登记最终名；回归测试 `batch_collision_numbering_is_sequential`；`--all-surfaces` 实测产出 `-2` 而非 `-3`。
- **P2-3 参数边界**：clap 为 `--quality` 增加 `1..=100` 校验、`preview --width` 增加 `2..=32768` 校验；`render_preview` 最小宽度 2。
- **P2-4 App 预览竞态**：key 命中提前返回时递增 `preview_seq`，使在途任务失效。
- **P2-5 切文件夹后旧导出并发**：新增 `export_inflight: Arc<AtomicBool>` 互斥标记，旧导出收尾前拒绝新导出并提示“上一个导出仍在收尾，请稍候…”。
- **P2-7 检查器尺寸**：改用 `oriented_dimensions()`。
- **P2-8 自然排序**：`natural_cmp` 公开导出，`expand_inputs` 去重后按自然序排序。
- **P2-9 verify 死代码**：已删除重复 parse。
- **P2-11 空字体库 panic**：`shape_text` 在 `faces.is_empty()` 时返回空结果。
- **P2-12 Cargo.toml 注释**：已补全三个 vendor crate 与 DropGuard 说明。

当时仍未修的三项，第二轮已处理：P2-10 原子写入（R8）、`verify` 底纸颜色（R14）、P2-6 缩略图并发（R20；文件夹头部扫描仍在 UI 线程）。

---

## 结论与发布阻塞

**发布阻塞（P0）：**
1. **EXIF Orientation 5–8 的全尺寸导出必然失败**：`render_bytes` 先把宽高改成已旋转尺寸，但仍保留 `meta.orientation`，`build_layout` 再按 `oriented_dimensions()` 交换一次，导致 90°/270° 旋转照片（含常见竖拍相机直出 JPEG）报错退出。基线 `be9824e` 必现；当前工作区 `render.rs:202` 已加入 `meta.orientation = 1` 修复，但二进制未重建，须重建并重测后才能解除阻塞。

**已确认的 P1（基线）：**
- XMP / IPTC(APP13) / FlashPix(APP2) / 原 COM 被静默丢弃，而 `render --json` 仍报告 `exif_preserved: true`、`verify` 报 PASS（当前工作区未修）。
- 基线 `verify` 对 Orientation 2–8 必然误报 FAIL（校验把源 Orientation 与已归一化为 1 的输出比较；并对 5–8 二次交换期望尺寸）。当前工作区 `verify.rs` 已修，未重建验证。
- 畸形 ICC `desc`/`mluc` 块可触发 `icc.rs` 切片越界 panic（exit 101）。当前工作区已加边界检查，未重建验证。
- `platen bench` 在目录里只有不可解析 .jpg 时 `unwrap()` panic（exit 101）。当前工作区已改为返回错误，未重建验证。
- 全尺寸批处理内存风险：单张 100MP 级导出实测峰值 RSS 0.85–1.18 GB；基线默认最多 8 worker（约 7–9 GB），当前工作区已把 CLI 默认 worker 收紧到 2..6（仍约 5–7 GB，属残余风险；受约束未跑多张 100MP 实测）。

---

## 发现清单

### P0

#### P0-1 EXIF Orientation 5–8 全尺寸导出失败（`photo pixels ... do not match layout rect`）
- **位置（基线 be9824e）**：`crates/platen-core/src/render.rs:193-200`（`apply_orientation` 后设 `meta.width/height = oriented.*` 却未清 `meta.orientation`），`crates/platen-core/src/layout.rs:304`（`build_layout` 调 `oriented_dimensions()`），`crates/platen-core/src/exif_meta.rs:44-50`（`oriented_dimensions` 对 5..=8 再交换）。
- **当前工作区状态**：已修——`render.rs:198-202` 增加 `meta.orientation = 1`（未提交、二进制未重建、未运行时复测）。
- **复现（基线二进制）**：
  ```bash
  cp /tmp/platen_qa/orig_srgb.jpg /tmp/platen_qa/orient6.jpg
  exiftool -q -overwrite_original -Orientation=6 -n /tmp/platen_qa/orient6.jpg
  ./target/debug/platen render /tmp/platen_qa/orient6.jpg -o /tmp/platen_qa/out/orient6.jpg
  # Error: invalid input: photo pixels 8736x11648 do not match layout rect 11648x8736  (exit=1)
  ```
  Orientation 5、6、7、8 全部同样失败（exit=1）；Orientation 1–4 渲染成功。与此同时 `preview` 对 orient6 正常（输出 2000x2601），因为预览路径使用原始 `meta.width/height` 而未二次交换。
- **影响**：所有带 90°/270° 旋转标记的 JPEG（竖拍相机直出、手机 JPEG 等）无法导出，属核心功能阻塞。
- **建议修复**：像素旋转后把元数据视作已归一化（`meta.orientation = 1`）再交给 `build_layout`；并补 5–8 方向的 export/verify 回归测试（当前工作区新增的 tests 尚未由我运行）。

### P1

#### P1-1 XMP、IPTC/Photoshop APP13、FlashPix APP2 与原 COM 被静默丢弃
- **位置**：`crates/platen-core/src/jpeg.rs:74-85`（`parse` 只保留 EXIF APP1 与 ICC APP2），`crates/platen-core/src/jpeg.rs:185-210`（`assemble` 只写新 JFIF、EXIF APP1、ICC APP2、Platen COM，然后直接拼图像 body）。
- **当前工作区状态**：未修。
- **证据**：四张真实测试图 `_FSH0077.jpg`、`A 2.jpg`、`_FSH0261.jpg`、`_FSH0158.jpg` 均带 `APP1 XMP`（约 5.4–5.7 KB）与 `APP13 Photoshop 3.0`（约 246 B）；`DSCF0181.JPG` 带 `APP1 XMP`（12.3 KB）+ 3 个 `APP2 FlashPix`（含 640x480 PreviewImage）。输出只剩 JFIF/EXIF/ICC/Platen COM。
  ```bash
  cp /tmp/platen_qa/orig_srgb.jpg /tmp/platen_qa/xmp_src.jpg
  exiftool -q -overwrite_original -XMP:Title="Keep this title" -XMP:Rating=5 -Comment="author comment" /tmp/platen_qa/xmp_src.jpg
  ./target/debug/platen render /tmp/platen_qa/xmp_src.jpg -o /tmp/platen_qa/out/xmp_out.jpg --json
  # exif_preserved: true, icc_preserved: true
  ./target/debug/platen verify /tmp/platen_qa/xmp_src.jpg /tmp/platen_qa/out/xmp_out.jpg   # PASS
  exiftool -q -a -G1 -XMP:all -Comment -Title -Rating /tmp/platen_qa/out/xmp_out.jpg
  # [File] Comment : Framed with Platen 1.0   ← XMP Title/Rating/dc:Rights、原 Comment 全部消失
  ```
  真实图 `untagged.jpg` 输出后 exiftool 的 `[FlashPix] PreviewImageWidth/Height/Image`、`[Composite] PreviewImageSize` 消失；`exiftool -validate` 仍为 OK。
- **影响**：专业摄影工作流中 XMP（版权、评分、关键词、标题）、IPTC、原有注释与嵌入预览被静默剥离，且验证器不检查、不报警；虽然产品文案只承诺“ICC 与 EXIF 原样保留”，但这是实际数据丢失，建议至少在文档/导出提示中明示或直接保留。
- **建议修复**：`parse` 收集所有 APPn/COM 段（exclude 由 Platen 重建的 APP0 JFIF、APP1 Exif、APP2 ICC）；`assemble` 原样回写 XMP APP1、APP13、其它 APPn，并把源 COM 与 Platen COM 分开保留（或追加而非替换）。

#### P1-2 `verify` 对 EXIF Orientation 2–8 必然误报 FAIL
- **位置（基线 be9824e）**：`crates/platen-core/src/verify.rs:95`（`compare_meta("Orientation", in=源方向, out=归一化后的 1)`），`verify.rs:51-55`（`expected_meta.width/height` 改为已旋转尺寸后仍保留原 `orientation`，`build_layout` 对 5–8 二次交换），`verify.rs:102-105`（见 P2-1）。
- **当前工作区状态**：已修——`verify.rs:55` 增加 `expected_meta.orientation = 1`；`verify.rs:98` 改为检查 `out_meta.orientation == 1`；未提交、未重建、未运行时复测。
- **复现（基线二进制）**：对 orient2/3/4 渲染成功且输出像素、尺寸、EXIF 维度标签均正确，但：
  ```bash
  ./target/debug/platen verify /tmp/platen_qa/orient2.jpg /tmp/platen_qa/out/orient2.jpg --pixels
  # [XX] exif_capture_fields — Orientation: Some("2") -> Some("1")
  # [ok] dimensions / icc_profile_bytes / exif_dimension_tags / photo_region_psnr 48.20 dB
  # Error: verification failed  (exit=1)
  ```
  输出 EXIF 被补丁为 Orientation=1 是正确行为（避免看图软件二次旋转），校验器却将其判为“字段丢失”。
- **影响**：CLI `verify` 对任何非 1 方向照片永远失败；即便修复导出后，用户/CI 仍会得到假阴性。
- **建议修复**：期望方向按“像素已归一化、EXIF Orientation 应为 1”校验；期望元数据先归一化 Orientation 再调用 `build_layout`；补 2–8 回归用例（当前工作区已按此方向修改）。

#### P1-3 畸形 ICC `desc`/`mluc` 数据导致切片越界 panic
- **位置（基线 be9824e）**：`crates/platen-core/src/icc.rs:108`（`data[8..12]`，`data.len()` 仅检查为 8 以上，长度 8–11 时越界）；`icc.rs:116-117`（`mluc` 分支 `data[8..12]`/`data[12..16]`，长度 12–15 时越界）。`parse_description` 在 `IccProfile::from_bytes` 中对任意 JPEG 的 APP2 ICC_PROFILE 内容调用，未设防。
- **当前工作区状态**：已修——`icc.rs:108-110` 要求 `data.len() >= 12`；`icc.rs:119-121` 要求 `>= 16`；`icc.rs:126-137` 改为 `checked_mul/checked_add`。未提交、未重建、未运行时复测。
- **复现（基线二进制）**：构造 64x48 小 JPEG，在 SOI 后插入 APP2 `ICC_PROFILE\0\x01\x01` + 160 字节 profile（`raw[36..40]="acsp"`，`raw[128..132]=1`，tag 表为 `desc` 指向长度 8 的 `"desc"\0\0\0\0`）：
  ```bash
  ./target/debug/platen inspect /tmp/platen_qa/bad_icc.jpg
  # thread 'main' panicked at crates/platen-core/src/icc.rs:108:48:
  # range end index 12 out of range for slice of length 8   (exit=101)
  ./target/debug/platen render /tmp/platen_qa/bad_icc.jpg -o /tmp/platen_qa/out/bad_icc.jpg
  # 同样 panic，exit=101
  ```
- **影响**：畸形/损坏 ICC 的 JPEG 会让 `inspect`/`render`/`batch` 进程 panic（release profile `panic = "abort"` 会直接中止整个批处理进程，而非仅该文件失败）。
- **建议修复**：所有解析使用 `data.get(a..b)` 并先校验最小长度；mluc 的 `off.checked_add(len)` 已由工作区补上；补 malformed ICC fuzz/回归测试。

#### P1-4 `platen bench` 在无可解析 JPEG 时 `unwrap()` panic
- **位置（基线 be9824e）**：`crates/platen-cli/src/main.rs:363`（`filter_map(|p| PhotoSource::from_path(p).ok())` 吞掉解析错误），`main.rs:379`（`.max_by_key(...).unwrap()`）。
- **当前工作区状态**：已修——`main.rs:385-387` 改为 `let Some(biggest) = ... else { bail!("no readable JPEG photos in ...") }`；未提交、未重建、未运行时复测。
- **复现（基线二进制）**：目录 `/tmp/platen_qa/bad` 中只有把文本改名为 `fake.jpg`：
  ```bash
  ./target/debug/platen bench /tmp/platen_qa/bad
  # thread 'main' panicked at crates/platen-cli/src/main.rs:379:101:
  # called Option::unwrap() on a None value   (exit=101)
  ```
- **影响**：对损坏/伪造 .jpg 目录运行基准命令直接崩溃，错误信息不友好。
- **建议修复**：`sources.is_empty()` 时返回带路径的明确错误（工作区已采用）；更好的做法是保留每个文件的解析错误上下文。

#### P1-5 批处理默认 worker 数与 100MP 导出内存峰值（残余风险）
- **位置（基线 be9824e）**：`crates/platen-cli/src/main.rs:321`（默认 `min(8)`），`crates/platen-core/src/batch.rs:97-113`（rayon 每个 job 独立 decode/compose/encode），`crates/platen-core/src/render.rs:193-212`（decode、oriented、canvas、encoded 同时在内存）。`crates/platen-app/src/app.rs:505-508` 已是 `clamp(2, 6)`。
- **当前工作区状态**：部分缓解——`main.rs:359-361` 新增 `default_workers()`，与 app 一致 `clamp(2, 6)`；未提交、未重建。6 worker 仍可能占 ~5–7 GB。
- **证据（单张实测，基线二进制）**：
  - `cat.jpg`（11083×8866 → 12948×11270，145.9 MP）：peak RSS **852 MB**；
  - `untagged.jpg`（11648×8736 → 13608×11262，153.3 MP）：peak RSS **957 MB**；
  - `orient2.jpg`（11648×8736 → 13608×11262，orientation 2 额外旋转缓冲）：peak RSS **1179 MB**；
  - 6 个 1600px 小图的 `batch --all-surfaces`（6 workers）峰值仍显示 **400 MB**（字体库/缓存 + 并发初始化基线）。
  按基线默认 8 workers 推算 8 张 100MP 级照片并发约 6.8–9.4 GB；16 GB 机器存在明显 swap/OOM 风险。（按约束**未**实际运行 8×100MP 压力测试。）
- **影响**：批量导出大图时内存接近机器上限，可能拖慢系统或被 OOM kill。
- **建议修复**：按最大输入像素数/可用内存自适应决定 worker 上限（如每 worker 预留 1.2 GB），或提供/默认更保守的并发；文档明确 `--jobs`；进一步优化 `render_bytes` 释放中间缓冲（旋转/合成阶段 drop 更早、避免同时持有 encoded+canvas+oriented）。

### P2

#### P2-1 EXIF 缺少像素尺寸标签时 `exif_preserved=false` 且 `verify` 误报 FAIL
- **位置（基线 be9824e）**：`crates/platen-core/src/exif_meta.rs:619-660`（`exif_raw_dimensions` 在没有任何 0x0100/0x0101/0xA002/0xA003 时返回 `Some((0,0))` 而非 `None`）；`crates/platen-core/src/verify.rs:102-105`；`crates/platen-core/src/render.rs:306-315`（`exif_equivalent`）。
- **当前工作区状态**：已修——`render.rs:306-312` 与 `verify.rs:109-125` 将 `(0,0)` 视为“无维度标签”；未提交、未重建、未运行时复测。
- **复现（基线二进制）**：
  ```bash
  magick -size 64x48 xc:gray40 -strip /tmp/platen_qa/tiny.jpg
  cp /tmp/platen_qa/tiny.jpg /tmp/platen_qa/nodim.jpg
  exiftool -q -overwrite_original -Artist=Tester -DateTimeOriginal="2026:05:01 10:00:00" /tmp/platen_qa/nodim.jpg
  ./target/debug/platen render /tmp/platen_qa/nodim.jpg -o /tmp/platen_qa/out/nodim.jpg
  # ... EXIF preserved: false
  ./target/debug/platen verify /tmp/platen_qa/nodim.jpg /tmp/platen_qa/out/nodim.jpg --pixels
  # [XX] exif_dimension_tags — exif dimension tags -> 76x66   (detail 误导，实际输出无维度标签)  exit=1
  ```
- **影响**：带 EXIF 但无维度标签的 JPEG（部分软件二次导出/精简 EXIF）被错误标为元数据未保留且校验失败。
- **建议修复**：`exif_raw_dimensions` 无标签时返回 `None`（或调用方过滤 0），并在 `patch_exif_app1` 容量允许时补写维度标签。

#### P2-2 `batch` 同名文件冲突命名跳号（`-2` 缺失），且重命名结果未登记到 used 表
- **位置**：`crates/platen-core/src/batch.rs:66-81`。
- **状态**：未修。
- **复现**：
  ```bash
  mkdir -p /tmp/platen_qa/names/d1 /tmp/platen_qa/names/d2
  magick /tmp/platen_qa/noexif.jpg -resize 60x60 /tmp/platen_qa/names/d1/A.jpg
  magick /tmp/platen_qa/noexif.jpg -resize 80x60 /tmp/platen_qa/names/d2/A.jpg
  ./target/debug/platen batch /tmp/platen_qa/names/d1/A.jpg /tmp/platen_qa/names/d2/A.jpg -o /tmp/platen_qa/names_out1 --quiet
  ls /tmp/platen_qa/names_out1
  # A__paper__colophon-2.jpg      (只有单变体分支正确生成 -2)
  # A__paper__colophon.jpg
  ./target/debug/platen batch /tmp/platen_qa/names/d1 /tmp/platen_qa/names/d2 --all-surfaces -o /tmp/platen_qa/names_out3 --quiet
  ls /tmp/platen_qa/names_out3
  # A__darkroom__colophon-3.jpg  A__darkroom__colophon.jpg
  # A__paper__colophon-3.jpg     A__paper__colophon.jpg
  # A__rag__colophon-3.jpg       A__rag__colophon.jpg     ← -2 被跳过
  ```
  原因：多 variant 分支里 `used[name]` 已由 1 自增到 2，随后又 `or_insert(0)` 拿到 2 再 `+=1` 变成 3；且最终带后缀文件名从未写回 `used`，理论上仍可能与后续自然生成名冲突。2/2、6/6 文件都产出且不覆盖，但命名确定性有瑕疵。
- **影响**：输出文件名跳号、用户按 `-2` 约定查找失败；公共 API 传重复 variants/out_names 时存在进一步冲突风险。
- **建议修复**：用 `HashSet<String>` 维护已占用名；冲突时从 `-2` 起循环递增直到未占用，再把最终名登记进去；`out_names[i]` 先检查长度避免越界 panic（`batch.rs:56` 当前直接索引 `n[i]`）。

#### P2-3 CLI 参数边界：`--quality` 未校验 1..=100；`preview --width 0/1` 静默产出 1x1
- **位置**：`crates/platen-cli/src/main.rs:78-84,98-101,143-144,153-154`（`quality: u8`、`width: u32` 无 clap range 校验）；`crates/platen-core/src/preview.rs:44-47` 与 `crates/platen-core/src/layout.rs:276-288`（scale 极小后 `.max(1)` 强制 1px）。
- **状态**：未修。
- **复现**：
  ```bash
  ./target/debug/platen render /tmp/platen_qa/noexif.jpg -o /tmp/platen_qa/out/q0.jpg --quality 0
  # Error: JPEG error: TurboJPEG error: tj3Set(): Parameter value out of range  (exit=1)
  ./target/debug/platen render /tmp/platen_qa/noexif.jpg -o /tmp/platen_qa/out/q101.jpg --quality 101   # 同上
  ./target/debug/platen preview /tmp/platen_qa/noexif.jpg -o /tmp/platen_qa/out/prev_q0.jpg --quality 0
  # 同上错误，exit=1，无输出文件
  ./target/debug/platen preview /tmp/platen_qa/noexif.jpg -o /tmp/platen_qa/out/prev_w0.jpg --width 0
  # 成功，输出 1x1（exit=0）
  ./target/debug/platen preview /tmp/platen_qa/noexif.jpg -o /tmp/platen_qa/out/prev_w1.jpg --width 1
  # 成功，输出 1x1（exit=0）
  ```
- **影响**：错误要到解码后才由 TurboJPEG 报底层信息；`--width 0` 属于无效尺寸却成功写出 1x1 垃圾图。
- **建议修复**：clap 使用 `value_parser!(u8).range(1..=100)`（preview/render/batch/bench）及 `width >= 2`（或按合理下限如 64），在入口直接报清晰参数错误。

#### P2-4 App 预览竞态：快速来回切换会显示过期预览且不再自愈
- **位置**：`crates/platen-app/src/app.rs:261-265`。
- **状态**：未修（静态审查，未运行 GUI）。
- **机制**：已显示 key=K 的预览；用户改选项得到 K2 → `request_preview` 将 `preview_seq` 增为 2 并启动任务；任务完成前用户切回 K → 因为仍显示的旧 `preview.key == K`，函数只把 `preview_loading=false` 就提前返回，**未递增 `preview_seq`**；随后 K2 任务返回时 `app.preview_seq == 2 == seq`，把 preview 覆盖为 K2，而控件状态已回到 K。UI 与状态不一致，直到下一次操作。
- **影响**：界面展示错误底纸/版式/细线/题注的预览（导出结果与屏幕不一致）。
- **建议修复**：在 key 命中提前返回前也递增 `preview_seq`（使所有在途任务失效），或引入 generation/cancellation token；补异步竞态单测。

#### P2-5 App 切换文件夹时旧导出任务仍在后台写盘，可与新导出并发
- **位置**：`crates/platen-app/src/app.rs:143-157`（`load_folder` 递增 `export_seq` 并把 `export_state` 重置为 `Idle`），`app.rs:485-530`（`start_export_all` 启动后台 `run_batch`，无取消机制）。
- **状态**：未修（静态审查）。
- **机制**：批量导出进行中切换文件夹，UI 立刻变回 Idle 且旧结果被 `export_seq` 忽略并**丢弃**，但旧 rayon 池仍继续渲染并写入 `export_dir`；此时用户可再次触发导出，两个最多 6 worker 的池并行（最多 12 个 100MP 导出并发），内存翻倍且写盘交错、完成通知缺失。
- **影响**：后台资源失控、磁盘结果与当前 UI/文件夹不一致、可能覆盖/混杂输出。
- **建议修复**：保留“导出进行中”锁直到后台任务真正结束；为批处理添加取消标志（job 开始前检查）并在 `load_folder` 时置位；取消后等待结束再允许新导出，并显示明确的取消提示。

#### P2-6 App 文件夹加载同步阻塞 UI + 每张照片一个无界缩略图任务
- **位置**：`crates/platen-app/src/app.rs:159-182`（UI 线程逐个 `PhotoSource::from_path`，每个最多读 1 MB 头，头部超 1 MB 时读整个文件），`app.rs:198-236`（`spawn_thumbnails` 对每张图 `cx.spawn` 一个后台任务，任务内重新 `std::fs::read` 整个 JPEG）。
- **状态**：未修（静态审查）。
- **影响**：大文件夹（数百张 100MP 照片）打开时主线程卡顿；缩略图任务同时排队读取整文件造成 I/O/内存峰值（批处理内已另见约 400 MB 基线峰值）。
- **建议修复**：文件夹扫描与头部解析移到后台；缩略图使用固定大小工作队列（如有界 channel/线程池），复用已读 header/缩略图缓存，避免每张整文件重复读取。

#### P2-7 App 检查器“尺寸”显示未按 Orientation 旋转的原始宽高
- **位置**：`crates/platen-app/src/app.rs:1296-1301`（`m.width, m.height`），对比标题栏 `app.rs:648` 使用 `oriented_dimensions()`。
- **状态**：未修。
- **影响**：方向 5–8 的照片检查器尺寸与标题栏、输出尺寸不一致（旋转照片显示横竖颠倒）。
- **建议修复**：统一使用 `oriented_dimensions()`。

#### P2-8 CLI `inspect/batch` 的输入顺序被字典序覆盖，`natural_cmp` 实际失效
- **位置**：`crates/platen-cli/src/main.rs:188`（`files.sort()`），`crates/platen-core/src/source.rs:98,102-126`（`list_photos` 的自然排序）。
- **状态**：未修。
- **影响**：文件夹内 `A10.jpg` 会排在 `A2.jpg` 前（胶片顺序/批量 manifest 顺序与 App 胶片条不一致）。App 直接用 `list_photos` 不受影响。
- **建议修复**：`expand_inputs` 对目录结果保持 `list_photos` 顺序，仅对显式文件参数做去重，或在合并后使用同一 `natural_cmp` 排序。

#### P2-9 `verify` 中无效的重复解析（死代码）
- **位置**：`crates/platen-core/src/verify.rs:46-48`：`out_info = jpeg::parse(&out_head)?` 后再判断 `exif_app1.is_none()` 重新 parse 同一 `out_head`，结果完全相同。`read_jpeg_head` 已在头部解析失败时回退读取整个文件。
- **状态**：未修。
- **影响**：无功能破坏，但误导维护者，暗示存在未完成的截断头部处理逻辑。
- **建议修复**：删除该分支，或若意图处理其它截断场景应换成实际不同的数据源（如完整读取文件）。

#### P2-10 输出文件非原子写入
- **位置**：`crates/platen-core/src/render.rs:242`（直接 `std::fs::write(output, &assembled)`）。
- **状态**：未修。
- **影响**：导出中断/崩溃/并发写同名文件时可能留下损坏的半成品，且会直接覆盖已有同名文件。
- **建议修复**：写入同目录临时文件后 `rename` 原子替换；批处理冲突检测基于最终目标存在性。

#### P2-11 字体库为空时排版索引 panic（低概率边界）
- **位置**：`crates/platen-core/src/typography.rs:128-157`：`faces` 为空时 `shape_text` 仍为每个字符压入 `(0, ch)`，随后 `&faces[*face_ix]` 越界 panic。
- **状态**：未修（仅静态分析；正常 macOS 有系统字体不会触发）。
- **建议修复**：`faces.is_empty()` 时直接返回空 `ShapedText`，或 `choose` 在无字体时跳过。

#### P2-12 根 Cargo.toml 注释与 vendor 实际改动不一致（文档 nit）
- **位置**：`Cargo.toml:38-44` 注释称仅 patch 两个 proc-macro crate 且只改 `trim_prefix`；实际上 `[patch.crates-io]` 还 patch 了 `gpui = { path = "vendor/gpui" }`，且 `vendor/gpui/src/app.rs` 用本地 `DropGuard` 替换了不稳定的 `std::mem::DropGuard`。
- **核实**：`diff -rq ~/.cargo/registry/src/*/gpui-0.3.0/src vendor/gpui/src` 仅 `app.rs` 不同；改动语义等价（Drop 时恰好执行一次回调，Deref/DerefMut 在 drop 前有效），未发现缺陷；宏补丁为 `line.strip_prefix(' ').unwrap_or(&line)`（与注释里 `unwrap_or(line)` 略有出入，行为一致）。
- **建议**：更新注释列出三个 vendor crate 及改动原因，避免后续升级误判。

---

## 已验证行为（基线二进制 `target/debug/platen`，命令均已实际通过）

> 全部在 `/tmp/platen_qa` 中进行；原始 `test/` 未改动（仅读取/复制）。`P=/Users/fish2lab/Project/Platen/target/debug/platen`，`Q=/tmp/platen_qa`。

1. **元数据检查**：`$P inspect test/_FSH0077.jpg test/_FSH0261.jpg "test/A 2.jpg" test/DSCF0181.JPG test/_FSH0158.jpg --json` 正确输出尺寸/方向/ICC 描述与字节数/EXIF 存在性/JFIF 密度（Adobe RGB 560 B、sRGB 3144 B、DSCF0181 无 ICC、film_simulation=PROVIA）。
2. **必需的五张图 render + verify --pixels 全部 PASS**（默认 paper/colophon/hairline/caption）：
   - `$P render $Q/cat.jpg -o $Q/out/cat.default.jpg` → 12948×11270 (145.9 MP)，1.05 s，23.2 MB，peak RSS 852 MB；`$P verify $Q/cat.jpg $Q/out/cat.default.jpg --pixels` → PASS（PSNR 48.87 dB；ICC 560 B 一致；EXIF 字段保留；dim tags 12948×11270；300 dpi）。
   - `pano.jpg`（_FSH0261）→ 12900×7024 (90.6 MP)，0.59 s，8.5 MB，peak RSS 497 MB；verify PASS（PSNR 50.23 dB）。
   - `A 2.jpg` → 11784×7232 (85.2 MP)，1.78 s，20.3 MB，peak RSS 543 MB；verify PASS（PSNR 45.92 dB）。
   - `untagged.jpg`（DSCF0181，无 ICC + Fujifilm MakerNote）→ 13608×11262 (153.3 MP)，1.89 s，36.3 MB，peak RSS 957 MB；verify PASS（PSNR 47.74 dB；film simulation PROVIA 保留；exiftool 确认 MakerNote FilmMode 仍为 F0/Standard (Provia)、`exiftool -validate` OK）。
   - `magick orig_srgb.jpg -resize 1600x -strip noexif.jpg` 生成 1600×1200 无 EXIF/ICC 图：`$P render $Q/noexif.jpg -o $Q/out/noexif.default.jpg` → 1870×1548，0.03 s；verify --pixels PASS（PSNR 48.74 dB）。
3. **Surface × Style × 选项组合**：
   - 对 `noexif.jpg` 遍历 `paper|rag|darkroom` × `colophon|folio|museum` 共 9 组 `render` + `verify --pixels`（1870×1548 / 1810×1496 / 1914×1614），全部 PASS。
   - `$P render $Q/cat.jpg -o $Q/out/cat_darkroom_folio_nohairline_nocaption.jpg --surface darkroom --style folio --no-hairline --no-caption` + 同参数 `verify --pixels` → PASS（12538×10422，PSNR 49.28 dB）。
   - `$P render $Q/pano.jpg -o $Q/out/pano_rag_museum_nocaption.jpg --surface rag --style museum --no-caption --plate 12` + 同参数 `verify --pixels` → PASS（13200×6304，PSNR > 36 dB）。
   - 调色验证：Adobe RGB 输出纸张角像素原始 RGB 247,246,241（与 lcms 将 sRGB #F8F6F1 编码到 Adobe RGB 的结果一致），暗房炭黑底色正确。
4. **Batch `--all-surfaces`（2 张 1600px 缩略图，含空格+CJK 文件名）**：
   ```bash
   magick $Q/cat.jpg -resize 1600x -quality 90 $Q/in/cat_small.jpg
   magick $Q/pano.jpg -resize 1600x -quality 90 "$Q/in/全景 小样.jpg"
   ( time $P batch $Q/in --all-surfaces -o $Q/batchout --manifest $Q/batchout/manifest.json ) 2>&1
   # 6/6 succeeded, 0.03 s wall, 6 workers, 2.6 MB total, peak RSS 400 MB, exit=0
   ```
   输出 6 个 `<stem>__<surface>__colophon.jpg`（cat_small 与 全景 小样 各 3 个）；manifest `total=6,succeeded=6,failed=0,output_bytes=2705193`；`$P verify "$Q/in/cat_small.jpg" "$Q/batchout/cat_small__darkroom__colophon.jpg" --surface darkroom --style colophon --pixels` → PASS（1870×1628）。
5. **CLI 路径/目录/错误处理**：
   - 空格+CJK 目录与文件名：`$P render "$Q/输入 目录/测试 照片.jpg" -o "$Q/输出 目录/嵌套 层/装裱 结果.jpg" --plate 0` 自动建嵌套目录并成功；verify --pixels PASS。相对路径输出 `-o rel_out.jpg`（CWD=`$Q`）成功。
   - `$P preview "$Q/输入 目录/测试 照片.jpg" -o "$Q/输出 目录/预览 图.jpg" --surface rag --style folio --no-hairline` 成功（1810×1496）。
   - 缺失路径：`render` exit=1（`Error: I/O error: No such file or directory`，附带重复 Caused by 文案）；`batch`/`inspect` exit=1（`input not found: ...`）。
   - 空目录：`batch` exit=1 `no input photos found`；`inspect` exit=1 `no JPEG files found`；`render <dir>` exit=1 `Is a directory`。
   - 文本改名 `.jpg`：`render`/`inspect` exit=1 `JPEG error: missing JPEG SOI marker`，**不产生输出文件**；`batch` 目录含 fake.jpg → `0/1 succeeded`、逐项 `failed: ... fake.jpg ... missing JPEG SOI marker`、exit=1。
6. **多块 ICC 与损坏 ICC（部分边界）**：
   - 将 `pano.jpg` 的 3144 B sRGB ICC 手工拆成 2 个 APP2 chunk（1/2、2/2）后：`inspect --json` 显示 `icc_description=sRGB IEC61966-2.1, icc_bytes=3144, icc_chunks=2`；`render` 报告 `icc_present=true, icc_bytes=3144, icc_preserved=true`；`verify --pixels` PASS。
   - 仅保留 1/2 chunk（total 声称 2）时：`inspect` 显示无 ICC；`render` exit=1 `TurboJPEG error: Corrupt JPEG data: bad ICC marker`（明确报错，未静默产出）。
7. **EXIF 原地补丁与容器结构**：
   - `untagged.jpg` 的 EXIF APP1 输出前后均 65466 B；逐字节 diff 仅 Software（30 B 清零后写 `Platen 1.0`）与 4 处维度标签字节不同；IFD1 缩略图仍 8469 B 保留；方向被写成 1；EXIF 段长度 65468（含长度字段）；输出段序：JFIF → EXIF → ICC → COM(`Framed with Platen 1.0`) → DQT/SOF/DHT；`exiftool -validate` OK。
8. **Orientation**：
   - 方向 2/3/4 在基线二进制下渲染成功（尺寸不变、像素旋转/镜像、输出 EXIF Orientation=1），但 verify 因 P1-2 失败。
   - 方向 5/6/7/8 基线渲染失败（P0-1）；预览对 orient6 成功（2000×2601）。
   - 用 40×20 四色象限图 + `exiftool -Orientation=N`，经 `preview` 照片区域采样并与 `magick -auto-orient` 四象限颜色比对：方向 1–8 的像素映射全部一致（`apply_orientation` 数学映射正确）；5–8 预览画布为 24×52、1–4 为 48×36。
   - 非 1 方向的 `render` 修复及 `verify` 修复在工作区尚未重建，故未验证运行时结果。
9. **XMP/IPTC/FlashPix/COM 丢失证据**：见 P1-1（`xmp_src.jpg` 中 XMP Title/Rating、原 Comment 全部消失；输出 comment 变为 `Framed with Platen 1.0`；verify 仍 PASS）。
10. **Vendor 补丁**：`vendor/gpui-macros` 与 `vendor/gpui-pre-macros` 各仅 `derive_inspector_reflection.rs:169` 将不稳定 `trim_prefix` 改为 `line.strip_prefix(' ').unwrap_or(&line)`；`vendor/gpui` 相对 crates.io 0.3.0 仅 `src/app.rs` 不同（自定义 `DropGuard` 替代不稳定的 `std::mem::DropGuard`），实现语义等价，未发现缺陷。

---

## 附：未能运行时验证 / 说明

- **当前工作区修复未复测**：`render.rs`、`verify.rs`、`icc.rs`、`main.rs` 的未提交修改晚于已构建二进制；受约束未执行 `cargo build/test`。建议重建 debug/release 后重跑本文所有基线复现命令，确认 P0-1、P1-2、P1-3、P1-4、P2-1 转为通过。
- **App GUI**：未启动 `platen-app` 窗口；P2-4～P2-7 为基于源码的静态审查结论，未经界面操作复现。
- **多 worker 100MP 批处理**：按约束未运行 11×100MP 或 8×100MP 压力测试；P1-5 的内存结论基于单张实测峰值 RSS 与并发模型的推算。
- **未覆盖的输入类型**：CMYK/灰度 JPEG、渐进式 JPEG、>64 KB EXIF、损坏 EXIF 块、超大 ICC (>65 KB 多 chunk 写出)、非 UTF-8 文件名等仅做了代码审查或部分构造测试，未逐一实跑。
- **临时文件**：全部位于 `/tmp/platen_qa`（含 `orig_srgb.jpg`、`orient*.jpg`、`bad_icc.jpg`、`xmp_src.jpg`、`nodim.jpg`、`in/`、`out/`、`batchout/` 等），可保留用于复核或直接删除。
