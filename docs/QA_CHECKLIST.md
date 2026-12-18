# Platen 手工 QA 清单（macOS）

本清单用于发布前在 macOS 上对 CLI、桌面应用、导出文件与 .app 打包做人工验收。请在记录表中如实填写每项结果；不要预填或沿用历史结果。推荐在仓库根目录执行，测试照片放在被 git 忽略的 `test/`，导出放在被忽略的 `exports/` 或 `exports/qa/`。

## 0. 准备

- [ ] 确认平台：macOS（`sw_vers`），架构 `uname -m`，Rust 工具链 `rustc --version` / `cargo --version`（当前仓库依赖 vendored gpui 补丁适配 Rust 1.99）。
- [ ] 确认测试工具存在：`command -v exiftool magick iconutil sips codesign`（缺少时记录为“未测”）。
- [ ] 准备样本：至少包含 1 张富士 GFX JPEG（带 Fujifilm MakerNote/Film Simulation 与 ICC）、1 张普通 JPEG、1 张无 EXIF 或 EXIF 不完整的 JPEG、1 张带非 sRGB ICC 的 JPEG（如 Display P3 / Adobe RGB）、1 张 EXIF Orientation ≠ 1 的竖拍图（可用 exiftool 复制生成测试副本，仅改副本）。边界样本（可选）：灰度 + GRAY ICC、CMYK、带 Adobe APP14 的 RGB、带 MPF 的多图 JPEG、宽高比 > 3:1 的全景、同 stem 不同扩展名（`A.jpg` + `A.jpeg`）。
- [ ] 构建 CLI 与 App（可并行进行；若协调者正在跑 release build，等其结束后再执行）：
  - `cargo build --release -p platen-cli -p platen-app`
  - 或直接 `cargo run --release -p platen-cli -- <args>` / `cargo run --release -p platen-app -- <args>`。

## 1. CLI 验收

以下用 `BIN=target/release/platen` 或 `cargo run --release -p platen-cli --`。

### 1.1 inspect

- [ ] `$BIN inspect test/` 输出目录内所有 JPEG 的尺寸/MP/比例、相机与镜头行、曝光行、日期、作者/版权、ICC 描述/字节/分块数、EXIF 状态、Software、序列号、Film Simulation（富士样本）。
- [ ] `$BIN inspect test/ --json` 输出合法 JSON 数组（可用 `jq length` 验证），字段含 `metadata.orientation`、`icc_bytes`、`icc_chunks`、`jfif_density`。
- [ ] 单文件、多个文件混合传入均正常；不存在路径返回非零并报 `input not found`。
- [ ] 空目录或全是非 JPEG 的目录返回非零并报 `no JPEG files found`。

### 1.2 preview

- [ ] 对带 ICC 样本与无 EXIF 样本各执行一次：
  `$BIN preview test/<file>.jpg -o exports/qa/preview-<surface>-<style>.jpg --surface paper --style colophon`
- [ ] stderr 打印 `preview WxH -> ... (base ... ms, compose ... ms, total ... ms)`；输出文件宽不超过 2000（源图足够大时约 2000 宽），`magick identify -format '%wx%h\n' exports/qa/preview-*.jpg` 确认。
- [ ] 切换 `--surface rag|darkroom`、`--style colophon|folio|museum`、`--no-hairline`、`--no-caption`、`--plate 7`、`--width 1000`、`--quality 90` 均生效且不报错。
- [ ] 预览图颜色方向正确：非 sRGB 源图预览的底纸仍为设计色（纸白/深灰），无偏色或明显发灰。

### 1.3 render（单张全分辨率）

- [ ] `$BIN render test/<file>.jpg -o exports/qa/render-paper-colophon.jpg --surface paper --style colophon --plate 1` 成功并打印尺寸/MP/耗时/大小/ICC/峰值 RSS 及各阶段耗时、`ICC preserved: true · EXIF preserved: true`。
- [ ] `--json` 输出完整 `RenderReport`，`icc_preserved`、`exif_preserved` 应为 true，`output_bytes` 与磁盘文件大小一致。
- [ ] 3 底纸 × 3 版式共 9 组渲染全部成功；`--no-hairline` 文件名带 `-plain` 后缀（默认输出名 `<stem>__<surface>__<style>[-plain].jpg`）。
- [ ] `--quality 90` 与默认 96 输出均可打开，文件大小合理变化。
- [ ] 输出目录不存在时自动创建。
- [ ] 损坏/截断 JPEG、非 JPEG（改扩展名）均返回非零错误；输出目录里不留下半成品或 `.platen-tmp` 临时文件（写出为临时文件 + rename）。
- [ ] `-o` 指向源文件本身（或 `./` 别名、硬链接）时拒绝并报 `refusing to overwrite the source photo`，源文件不变。
- [ ] `--json` 中 `export_color`（如 `Adobe RGB (1998) (verbatim)` / `… → sRGB` / `untagged (no ICC)`）、`exif_thumbnail`（有 EXIF 缩略图的源应为 `replaced`）、`dropped_segments`（普通相机/Capture One 输出应为空）符合预期。
- [ ] 边界样本：灰度 ICC → 成功且 `export_color` 为 `… → sRGB`；CMYK → 非零退出并报 `CMYK`；APP14 / MPF 样本 → 成功且 `dropped_segments` 列出对应段；> 3:1 全景 → 底纸宽度不随长边膨胀（记录画布尺寸与峰值 RSS）。

### 1.4 batch

- [ ] 单变体：`$BIN batch test -o exports/qa/batch-single --surface darkroom --style museum`，逐张进度打印到 stderr，末尾汇总 `succeeded/total`、wall time、workers、总大小、峰值 RSS、每张有效耗时。
- [ ] 9 变体：`$BIN batch test -o exports/qa/batch-all --all-surfaces --all-styles --manifest exports/qa/batch-manifest.json`；输出目录文件数为 `照片数 × 9`（无重名冲突前提下），manifest JSON 可解析且 `succeeded == total`、`failed == 0`。
- [ ] `--jobs 1` 与 `--jobs 4` 均能跑通，workers 字段与设置一致（无 `--jobs` 时默认 `clamp(CPU 核数, 2, 6)`）。
- [ ] `--quiet` 不输出逐张进度；`--no-hairline` 时输出文件名带 `-plain`。
- [ ] 同名不同目录文件、同 stem 不同扩展名、仅大小写不同的文件名都得到 `-2`、`-3` 后缀（不会互相覆盖）。
- [ ] 版号：manifest 中每条输出的 `plate` 按自然文件顺序从 1 递增；`--plate 5` 时从 5 起；与 App 胶片条序号一致。
- [ ] `--jobs 0` / `--jobs 65` 在参数解析阶段报错。

### 1.5 verify

- [ ] 对 1.3 的每一份导出执行对应参数校验，例如：
  `$BIN verify test/<file>.jpg exports/qa/render-paper-colophon.jpg --surface paper --style colophon --plate 1 --pixels`
- [ ] 输出 `PASS` 且 9 项 check 均为 `[ok]`：`dimensions`、`icc_profile_bytes`、`extra_metadata_segments`、`exif_capture_fields`、`exif_dimension_tags`、`fujifilm_makernote`、`jfif_density_300dpi`、`mat_surface_color`（±4）、`photo_region_psnr`（阈值 36 dB）。
- [ ] 批量输出用 manifest 中的 `plate` 校验（`scripts/smoke_test.sh` 即如此）。
- [ ] `--pixels` 的 PSNR 为合理高值（通常明显高于 36 dB；记录实际数值）；去掉 `--pixels` 时不出该项。
- [ ] 负向测试：用错误的 `--surface`（`mat_surface_color` FAIL）/`--style`/`--plate` 校验应 FAIL 并返回非零退出码；对预览图（2000px）校验应因尺寸不符 FAIL；手工删除/改动输出的一个 XMP 或 APP13 段后应触发 `extra_metadata_segments` FAIL。
- [ ] **旋转与缺失尺寸 tag 的预期**：源图 EXIF Orientation ≠ 1 时，导出按显示方向旋转像素并把 Orientation 归一化为 1（画布尺寸按显示方向计算），`verify --pixels` 应 PASS；源文件有 EXIF 但完全没有尺寸 tag 时，输出不加尺寸 tag，`verify --pixels` 也应 PASS。两者均由 `crates/platen-core/tests/regressions.rs` 回归覆盖。

### 1.6 参数边界与 bench（可选）

- [ ] `--quality 0` / `--quality 101`（render/preview/batch/bench）与 `preview --width 1` 应在 clap 参数解析阶段直接报错并非零退出（不启动解码/导出）；`--quality 1..=100` 与 `--width ≥ 2` 正常。
- [ ] 输入顺序：同一目录内 `A2.jpg` 应排在 `A10.jpg` 前（`inspect --json` 输出顺序与 App 胶片条一致）；`batch` 输出 manifest 顺序同理。
- [ ] 同名冲突：两个目录各含 `A.jpg`，`batch <d1>/A.jpg <d2>/A.jpg -o out --all-surfaces` 应得到每变体一对 `…jpg` 与 `…-2.jpg`（连续编号、无跳号）；同一文件以 `test/A.jpg` 与 `./test/A.jpg` 两次传入只渲染一次。

- [ ] `$BIN bench test --json > exports/qa/bench.json` 成功；检查 JSON 含 `import`、`thumbnails`、`preview_base_decode_srgb`、`preview_compose_2000px`（9 个 combos）、`single_export`、`batch`。记录机器配置与数值到测试报告，但不要把单次结果当作性能承诺。

## 2. 导出文件外部校验（exiftool / magick）

对至少 paper/rag/darkroom × colophon/folio/museum 以及 `-plain` 样本各抽检一份。

### 2.1 基本属性

- [ ] `magick identify -format '%f %wx%h %x x %y %U Q%Q %[colorspace]\n' exports/qa/<out>.jpg`
  - 尺寸为偶数、与 `verify` 的 `expected_dimensions` 一致；分辨率 300 DPI；色彩空间与源一致（sRGB 或带 ICC 的源空间）。
- [ ] `magick identify -verbose exports/qa/<out>.jpg | grep -E 'Geometry|Resolution|Units|Colorspace|Profile-icc|Quality'` 能看到嵌入的 ICC profile 且描述与源一致。
- [ ] `exiftool -G1 -a -s -ImageWidth -ImageHeight -Orientation -Software -XResolution -YResolution -ResolutionUnit -JFIFVersion exports/qa/<out>.jpg`
  - Orientation 为 1（Horizontal / normal）；Software 在源足够容纳时为 `Platen 1.0`，否则保留源值或原样；JFIF 版本 1.01；分辨率 300×300 / inches。
- [ ] `exiftool -a -G1 -s -ImageSize -ExifImageWidth -ExifImageHeight exports/qa/<out>.jpg` 中 EXIF 宽高（若源有尺寸 tag）等于画布尺寸，而不是原始照片尺寸。

### 2.2 元数据保留与 ICC 逐字节一致

- [ ] 对比源与输出的 EXIF 拍摄字段（逐项应相同）：
  `exiftool -s -Make -Model -LensModel -FocalLength -FNumber -ExposureTime -ISO -DateTimeOriginal -Artist -Copyright -BodySerialNumber -ObjectName:all -FilmMode -GrainEffectSize -ColorChromeEffect -ColorChromeFXBlue exports/qa/<out>.jpg`
  （Fujifilm 样本应仍显示 Film Simulation，例如 Classic Chrome / Velvia 等，且 grain/color chrome 文本与源 `exiftool` 原始字段一致）。
- [ ] ICC 字节一致（源与输出均有 ICC 时 sha256 相同；源无 ICC 时输出也无 ICC）：
  `exiftool -b -ICC_Profile test/<in>.jpg | shasum -a 256`
  `exiftool -b -ICC_Profile exports/qa/<out>.jpg | shasum -a 256`
- [ ] 输出包含 COM 注释 `Framed with Platen 1.0`：`exiftool -Comment exports/qa/<out>.jpg`（若源带原 COM，原注释也保留在其前）；对 Platen 输出再装裱一次，Platen COM 仍只有一条。
- [ ] EXIF 缩略图是装裱后的画布：`exiftool -b -ThumbnailImage exports/qa/<out>.jpg | magick identify -` 的宽高比与画布一致、内容带底纸；`qlmanage -t` 或 Finder 图标显示装裱后的样子。
- [ ] 灰度 ICC 源：输出 ICC 为 sRGB（`exiftool -ProfileDescription`），不是源灰度 profile。
- [ ] Adobe APP14 / MPF 源：输出中没有这两个段（`exiftool -a -G1 -s -Adobe:all -MPF:all` 为空），ImageIO（Preview.app）显示颜色正确。
- [ ] 源图附带的 XMP / IPTC / FlashPix 等 APPn 段原样保留：`exiftool -G1 -a -s -XMP:all -IPTC:all -PreviewImageWidth -PreviewImageHeight test/<in>.jpg exports/qa/<out>.jpg` 两侧非空字段应一致（如 `_FSH0158` 的 IPTC By-line/CopyrightNotice、`DSCF0181` 的 FlashPix 640×480 预览）；`verify` 的 `extra_metadata_segments` 检查通过。
- [ ] 无 EXIF 源：输出不应出现伪造的 EXIF APP1（`exiftool -a -s -EXIF:all` 为空或仅有非 EXIF 标签），且 verify 的 `fujifilm_makernote` 通过（双方 None）。
- [ ] 复制一份验证：`exiftool -G1 -a -s exports/qa/<out>.jpg` 检查没有异常的重复 APP1/APP2 段（ICC 大 profile 可能多块），无 `[minor]` 级未处理段警告（如 TurboJPEG 原始 JFIF/COM 段已被替换）。

### 2.3 像素与版式目检

- [ ] 用 Preview.app 打开 3 种底纸 × 3 种版式的导出图：
  - 档案纸白接近 `#F8F6F1`，棉浆暖白接近 `#FAF8F4`，暗房炭黑接近 `#151514`（用 Digital Color Meter 或 `magick <out>.jpg -format '%[pixel:p{8,8}]' info:` 抽查底纸边角；JPEG 压缩下允许 ±2 误差）。
  - Colophon：版号在左下、日期在其下，机身·镜头在右上、曝光参数在右下，照片外有细线 keyline。
  - Folio：照片下一条水平细线，线下左侧 `版号 · 日期 · 机身 · 镜头`，右侧曝光行，无外扩 keyline。
  - Museum：三行文字居中（版号、机身·镜头、日期·曝光），照片外有 keyline。
  - `--no-hairline`（`-plain` 文件）没有 keyline / 水平细线；`--no-caption` 无任何文字且底边留白显著缩小。
  - `--plate 7` 显示 `No. 07`（Folio 为 `07 · ...`）。
  - 长镜头名/机身名在小尺寸下应自动缩字（最小到 80%）而不溢出版心；中文/符号（ƒ、·、—）无豆腐块（缺字方框）。
- [ ] 对比 preview 输出与 render 输出：构图、文字位置、内容一致，仅分辨率与压缩不同。
- [ ] 照片区域肉眼无明显色偏、模糊或重影；放大到 100% 检查题注字形边缘干净（4:4:4 无色度溢出）。
- [ ] 对 100% 裁剪或高像素样本确认输出照片区域细节保留（非低分辨率预览放大）。

## 3. 桌面应用（GPUI）验收

### 3.1 启动

- [ ] 从仓库根运行：`cargo run --release -p platen-app -- --folder "$PWD/test" --out "$PWD/exports/qa-ui"`。
- [ ] 不传参数从仓库根运行：应自动选用 `./test` 作为照片目录、`./test/Platen Exports` 作为导出目录（检查检查器底部“输出”路径显示）；`⌘O` 换文件夹后输出目录随之变为 `<新文件夹>/Platen Exports`。传了 `--out` 时输出目录固定不变。
- [ ] 关闭窗口（红色交通灯）后进程退出，Dock 中不残留。
- [ ] 位置参数 `cargo run --release -p platen-app -- "$PWD/test"` 与 `-f`/`-o` 短参数等效。
- [ ] 窗口初始约 1480×920 居中；标题栏显示 “Platen | 装裱台”、中间当前文件名与尺寸信息、右侧 打开文件夹 / 导出全部 / 导出当前 三个按钮；交通灯位于左上，标题栏空白处可拖动窗口，双击缩放。
- [ ] 启动后左侧底片条出现缩略图与两位序号/比例，当前照片边框为沙色 `#D8C5A3`；画布显示装裱预览（加载期间短暂显示“正在显影”，随后替换）。

### 3.2 快捷键（焦点在应用内，key context 为 Platen）

- [ ] `→` 与 `j`：下一张；`←` 与 `k`：上一张；首张按 `←` 回绕到末张，末张按 `→` 回绕到首张。
- [ ] `1` / `2` / `3`：底纸切换为 档案纸白 / 棉浆暖白 / 暗房炭黑；检查器选中行高亮、色块与画布底纸同步变化。
- [ ] `b`：版式按 画册 Colophon → 对开 Folio → 博物馆 Museum → 画册 循环，检查器单选圆点与画布同步（版式标签不应与“题注”开关同名）。
- [ ] `h`：细线开关切换（Colophon/Museum 的 keyline 或 Folio 的水平线出现/消失），开关滑块动画状态正确。
- [ ] `c`：题注开关切换（文字出现/消失且画布下边距随无题注公式变化）。
- [ ] `Tab`：进入/退出专注预览（底片条与检查器整体隐藏/恢复，画布重新利用全宽居中）。
- [ ] 专注模式下 `Esc` 退出专注；非专注模式下 `Esc` 无副作用。
- [ ] `⌘E`：导出当前；`⇧⌘E`：导出全部；`⌘O`：打开仅选择目录的单选文件夹选择器；`⌘Q`：退出应用。
- [ ] “Platen”和“显示”菜单中的每一项与对应快捷键/按钮行为一致。

### 3.3 鼠标交互

- [ ] 点击底片条任意缩略图：选中项变化、底片条滚动到该项、画布与检查器“拍摄”信息更新。
- [ ] 滚动底片条（照片多于可视区域时）与检查器内容（小窗口高度时）均可用滚轮/触控板滚动。
- [ ] 点击三个底纸行、三个版式行、两个开关行均立即更新预览；点击当前已选中的底纸/版式不产生重复加载或闪烁。
- [ ] 悬停底纸行/版式行/开关行有 `ROW_HOVER` 背景反馈，未选中底片 hover 透明度恢复 1.0。
- [ ] 检查器“拍摄”区显示：机身、镜头、曝光（f/ · s · ISO）、胶片模拟（若有）、日期（`YYYY-MM-DD HH:MM`）、色彩（ICC 描述 / 未命名 ICC / 未嵌入（按 sRGB））、原始尺寸 × MP。
- [ ] 状态栏左侧 6 组提示可见；右侧序号 `{:02} / {:02}`、`build_layout` 画布尺寸 × MP、ICC 描述正确，且切换版式/底纸/细线/题注后画布尺寸随版式变化（底纸与细线开关不影响画布尺寸）。

### 3.4 异步预览与缓存

- [ ] 快速连按 `→` 切换 10+ 次：最终画布稳定显示最终选中照片与当前选项，不会停留在中间某张（`preview_seq` guard），且不会在之后数秒内持续解码中间照片（被取代的请求在读文件前放弃，可看 CPU 占用）。
- [ ] 快速连续切换底纸/版式/题注/细线：最终预览与最终控件状态一致；加载中旧图变暗（stale opacity），加载完成后恢复。
- [ ] 在 ≥5 张照片间来回切换：第 4 张之后回到更早的照片仍能正确显示（base 缓存容量 3 仅影响速度，不影响正确性）。
- [ ] 切换照片期间旧预览不会错配到新照片的文件名/元数据。
- [ ] 导入包含损坏 JPEG 的文件夹：坏文件被跳过或显示预览错误，应用不崩溃；点击 `⌘O` 选择空目录/无 JPEG 目录时画布显示 `"{dir} 里没有可读取的 JPEG 照片"`（或表格 1.1 中的对应提示）。
- [ ] 取消文件夹选择器不改变当前状态。

### 3.5 导出交互

- [ ] 点击“导出当前”/按 `⌘E`：检查器底部进入“正在导出 0 / 1”，完成后显示带成功圆点的 `{文件名} · {宽} × {高} · {秒}s` 与“已导出到 {路径}”；输出文件出现在检查器所示“输出”目录，命名 `<stem>__<surface>__<style>[-plain].jpg`，版号为当前照片序号（第 N 张 → `No. N` 两位格式）。
- [ ] 导出运行期间“导出当前”和“导出全部”按钮均为禁用态，重复按 `⌘E` / `⇧⌘E` 不会启动第二个导出。
- [ ] 点击“导出全部”/按 `⇧⌘E`：进度行显示 `正在导出 done / total`、已用秒数与进度条，逐张推进（约每 90 ms 刷新）；完成后显示 `已导出 N / N 张 · {秒}s · 峰值 {MB} MB` 与“已导出到 {目录}”，目录内每张照片各有 1 个输出且版号按列表序号递增。
- [ ] 批量导出期间切换底纸/版式等选项：不崩溃；最终通知与文件内容正确。
- [ ] 对已有同名输出再次导出：文件被原子替换且应用正常显示成功。
- [ ] 文件夹含 `A.jpg` + `A.jpeg`：分别“导出当前”得到 `A__…jpg` 与 `A__…-2.jpg`，与“导出全部”的命名一致。
- [ ] 导出失败路径（例如把 `--out` 指向不可写目录，如 `/System/qa-out`）：状态区显示红色失败点与 `导出失败：...` / `批量导出失败：...`，应用不崩溃。
- [ ] 导出时拖动窗口/切换照片：UI 不冻结（后台 `background_spawn` + rayon 线程池）。

### 3.6 视觉与主题抽查

- [ ] 外壳暖近黑（`#121211`）、画布更深（`#0A0A09`）、分隔线细且低调；沙色 `#D8C5A3` 仅用于选中/进度/成功等强调；主动作按钮“导出当前”为纸白底深色字。
- [ ] 中文（Avenir Next 回退 PingFang SC）与衬线元素（Iowan Old Style）渲染清晰无截断；小号大写标签字距正常。
- [ ] 全屏、缩放窗口到最小尺寸（约 900×600 或更小）时布局不重叠、画布按可用区域等比缩放。

## 4. 打包验收

- [ ] `bash -n scripts/bundle.sh` 与 `bash -n scripts/make_icon.sh` 语法通过。
- [ ] 图标：删除 `assets/icon.svg` 与 `assets/AppIcon.icns` 后执行 `./scripts/make_icon.sh`，应生成 `assets/icon.svg`、`assets/AppIcon-1024.png`（1024×1024）与 `assets/AppIcon.icns`；用 Preview 查看图标为暖黑圆角方形、内嵌米白纸面、单条沙色细线、无文字，圆角外透明。
- [ ] 缺失图标时打包不失败：临时移走 `assets/AppIcon.icns`，执行 `SKIP_BUILD=1 ./scripts/bundle.sh`，应提示无图标并成功生成 `dist/Platen.app`；之后恢复图标并重新打包。
- [ ] 正常打包：`SKIP_BUILD=1 ./scripts/bundle.sh`（首次或源码变更后用完整构建，不带 SKIP_BUILD）。
- [ ] `plutil -lint dist/Platen.app/Contents/Info.plist` 通过；`plutil -p dist/Platen.app/Contents/Info.plist` 含：CFBundleName=Platen、CFBundleDisplayName=Platen、CFBundleIdentifier=studio.platen.app、CFBundleExecutable=Platen、CFBundlePackageType=APPL、CFBundleShortVersionString=0.1.0、CFBundleIconFile=AppIcon、LSMinimumSystemVersion=13.0、NSHighResolutionCapable=true、NSPrincipalClass=NSApplication。
- [ ] `ls -l dist/Platen.app/Contents/MacOS/Platen dist/Platen.app/Contents/Resources/AppIcon.icns` 存在且可执行；`file dist/Platen.app/Contents/MacOS/Platen` 为 Mach-O。
- [ ] `codesign --verify --verbose=2 dist/Platen.app`（ad-hoc 签名）通过；`codesign -dv --verbose=4 dist/Platen.app` 显示 Signature=adhoc、Identifier=studio.platen.app。
- [ ] 用 Finder 打开 `dist/Platen.app`：默认打开 `~/Pictures`，导出到 `~/Pictures/Platen Exports`（不应尝试写 `/exports`）；`open dist/Platen.app --args --folder "$PWD/test" --out "$PWD/exports/qa-app"` 时按参数。Dock/Finder 显示图标，窗口正常出现并可完成一次预览切换与当前导出。
- [ ] 直接执行 `dist/Platen.app/Contents/MacOS/Platen --folder "$PWD/test" --out "$PWD/exports/qa-app"` 也可运行，导出的 JPEG 可被 `platen verify --pixels` 校验通过。

## 5. 回归与清理

- [ ] `git status --short` 仅包含预期的源码/文档/脚本/资产新增，无 `exports/`、`dist/`、`test/` 改动被跟踪。
- [ ] 删除临时 QA 产物（`exports/qa*`、`dist/`）或将其保留在忽略目录中。
- [ ] 若 1.5 的旋转源图或无尺寸 tag 样本导致 verify FAIL，记录样本文件与完整输出（预期应 PASS，此类失败属于回归）。

## 6. 签署记录

| 项目 | 结果（通过/失败/未测） | 证据或备注（命令、文件、截图路径） |
| --- | --- | --- |
| 环境与样本准备 |  |  |
| CLI inspect |  |  |
| CLI preview |  |  |
| CLI render（9 组合） |  |  |
| CLI batch（含 manifest） |  |  |
| CLI verify（含 --pixels 与负向） |  |  |
| exiftool / magick 外部校验 |  |  |
| 应用启动与布局 |  |  |
| 应用快捷键与菜单 |  |  |
| 应用鼠标交互与异步稳定性 |  |  |
| 应用导出当前/导出全部 |  |  |
| 图标与 .app 打包/签名 |  |  |

测试人：__________　日期：__________　构建提交：`git rev-parse --short HEAD` = __________　macOS 版本/芯片：__________
