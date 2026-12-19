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
- [ ] 内容参数：`--title "秋日" --social github --handle fish2lab --sig-tone black` 预览中题注块下方出现衬线作品名，画面右下出现单色 GitHub 图标 + `fish2lab`；分别试 `--social x|bilibili|qq|instagram|weibo|youtube`、仅 `--handle`（无图标）、`--sig-tone auto|white` 均按预期变化；不加内容参数时输出与默认构图一致。
- [ ] 预览图颜色方向正确：非 sRGB 源图预览的底纸仍为设计色（纸白/深灰），无偏色或明显发灰。

### 1.3 render（单张全分辨率）

- [ ] `$BIN render test/<file>.jpg -o exports/qa/render-paper-colophon.jpg --surface paper --style colophon --plate 1` 成功并打印尺寸/MP/耗时/大小/ICC/峰值 RSS 及各阶段耗时、`ICC preserved: true · EXIF preserved: true`。
- [ ] `--json` 输出完整 `RenderReport`，`icc_preserved`、`exif_preserved` 应为 true，`output_bytes` 与磁盘文件大小一致。
- [ ] 3 底纸 × 3 版式共 9 组渲染全部成功；`--no-hairline` 文件名带 `-plain` 后缀（默认输出名 `<stem>__<surface>__<style>[-plain].jpg`）。
- [ ] `--quality 90` 与默认 96 输出均可打开，文件大小合理变化。
- [ ] 带内容参数渲染：`$BIN render test/<file>.jpg -o exports/qa/render-work.jpg --title "秋日" --social x --handle fish2lab --sig-tone auto` 成功；随后 `$BIN verify test/<file>.jpg exports/qa/render-work.jpg --title "秋日" --social x --handle fish2lab --sig-tone auto --pixels` 应 PASS（内容改变画布几何，verify 必须传同一组 `--title/--social/--handle/--sig-tone`；缺少或传错内容参数应 FAIL）。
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
- [ ] 批量输出用 manifest 中的 `plate` 校验（`scripts/smoke_test.sh` 即如此）；带 `--title/--social/--handle/--sig-tone` 导出时，verify 需使用同一组内容参数。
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

### 3.1 启动与导出目录

- [ ] 建议用独立配置目录测试持久化：`PLATEN_CONFIG_DIR=/tmp/platen-qa-cfg cargo run --release -p platen-app -- --folder "$PWD/test" --out "$PWD/exports/qa-ui"`。
- [ ] 不传参数从仓库根运行：应自动选用 `./test` 作为照片目录、`./test/Platen Exports` 作为导出目录（检查检查器底部“输出”路径显示与 `跟随项目` 标记）；`⌘O` / “打开文件夹…” 换文件夹后输出目录随之变为 `<新文件夹>/Platen Exports`。在没有 `./test` 的目录启动时，重新打开上次成功打开的照片 / 文件夹（`settings.json` 的 `recent_inputs`，绝对路径）；从 Finder 启动（cwd 为 `/`）且无历史时打开 `~/Pictures`。传了 `--out` 时本次启动输出目录固定为该目录（标记 `固定目录`），不写入设置；去掉 `--out` 重启后仍按 settings 决定。
- [ ] 在界面点“选择目录…”选定 `/tmp/platen-qa-out`：路径显示更新、状态提示“导出目录已设为 …”，`settings.json` 的 `export_dir` 为 `/tmp/platen-qa-out`；退出并重启（不带 `--out`）后输出目录仍为该路径；点“跟随项目”后路径恢复 `<folder>/Platen Exports`，`export_dir` 变为 `null`。删除或整体写坏 `settings.json` 后启动不崩溃并回退默认；只写坏其中一个字段（如 `"frame": 3`）时，其余字段（导出目录、作品名）保留。
- [ ] 关闭窗口（红色交通灯）后进程退出，Dock 中不残留。
- [ ] 位置参数 `cargo run --release -p platen-app -- "$PWD/test"` 与 `-f`/`-o` 短参数等效；位置参数传单张 JPEG（如 `... -- "$PWD/test/A.jpg"`）时胶片条只有这一张且显示对应装裱预览。
- [ ] 窗口初始约 1480×920 居中，最小可缩到 980×640；标题栏显示 “Platen | 装裱台”、中间当前文件名（过长截断）与尺寸信息、右侧 打开…（⌘O，联合选择器）/ 导出全部（⇧⌘E）/ 导出当前（⌘E）三个按钮；交通灯位于左上且不遮住品牌区，标题栏空白处可拖动窗口，双击缩放。
- [ ] 启动后左侧底片条出现缩略图与两位序号/比例（有作品名的照片序号后带衬线 `T`），当前照片边框为沙色 `#D8C5A3`；画布先出现对应底纸/题注/低清图或占位画框的首帧，随后 2000px 最终预览平滑淡入（无黑屏闪烁）。
- [ ] 以不存在或空目录启动（如 `--folder /tmp/platen-empty`）：画布显示“尚未装入底片”（带原因，空目录显示真实路径而不是 `.`）或“装入照片”的空状态，含“打开照片或文件夹…（⌘O）/ 打开文件夹…（⇧⌘O）”按钮与拖放提示；标题栏两个导出按钮为禁用态（无底色、无悬停）；点击按钮 / 拖入 JPEG 或文件夹后可恢复。

### 3.2 快捷键与键位上下文

- [ ] 默认（根焦点，上下文 `Platen`）：`→` / `↓` / `j` 下一张；`←` / `↑` / `k` 上一张；首张按 `←` 回绕到末张，末张按 `→` 回绕到首张。
- [ ] `1` / `2` / `3`：底纸切换为 档案纸白 / 棉浆暖白 / 暗房炭黑；检查器对应色卡高亮、画布底纸同步变化。
- [ ] `b`：版式按 画册 Colophon → 对开 Folio → 博物馆 Museum → 画册 循环，检查器分段控件选中项与下方结构说明同步，画布同步（版式标签不应与“题注”开关同名）。
- [ ] `h`：细线开关切换（Colophon/Museum 的 keyline 或 Folio 的水平线出现/消失），开关滑块动画状态正确。
- [ ] `c`：题注开关切换（文字出现/消失且画布下边距随无题注公式变化；有作品名/署名时仍保留对应版块）。
- [ ] `Space`：打开原图查看器；`Tab`：进入/退出专注预览（底片条与检查器整体隐藏/恢复，画布重新利用全宽居中）。
- [ ] 专注模式下 `Esc` 退出专注；非专注模式下 `Esc` 关闭当前 toast，没有 toast 时无副作用（输入框聚焦时 `Esc` 先令输入框失焦，见 3.9）。
- [ ] `⌘O`：打开联合选择器（文件或文件夹、多选）；`⇧⌘O`：打开仅目录单选的文件夹选择器；`⌘E`：导出当前；`⇧⌘E`：导出全部；`⌘.`：取消批量导出；`⌘Q`：退出应用。以上 6 个在输入框聚焦与查看器中同样生效。
- [ ] 查看器上下文 `PlatenViewer`：`Esc` / `z` / `Space` 关闭；`←/k`、`→/j` 在查看器中切换照片；`0/1/2/3/4` 对应 装裱大小/25%/50%/100%/200%；`⌘E` / `⇧⌘E` / `⌘.` / `⌘O` / `⇧⌘O` / `⌘Q` 仍可用；toast 在查看器中也可见。
- [ ] “Platen”与“显示”菜单中每一项（打开照片或文件夹… / 打开照片… / 打开文件夹… / 查看原图 / 导出当前 / 导出全部 / 取消导出 / 在访达中打开导出目录 / 退出；显示菜单 9 项）与对应快捷键/按钮行为一致。

### 3.3 鼠标交互

- [ ] 点击底片条任意缩略图：选中项变化、底片条滚动到该项、画布与检查器“拍摄”信息更新。
- [ ] 滚动底片条（照片多于可视区域时）与检查器内容（小窗口高度时）均可用滚轮/触控板滚动。
- [ ] 点击三张底纸色卡、三段版式、两个细节开关均立即更新预览；点击当前已选中的底纸/版式不产生重复加载或闪烁。
- [ ] 检查器“作品”区：作品名输入框与署名账号输入框可点击输入；8 个署名平台 chip（无 / X / 哔哩哔哩 / GitHub / QQ / Instagram / 微博 / YouTube）与 3 个色调 chip（随底纸 / 黑 / 白，仅在设置了署名时出现）单选高亮；修改后画布立即重合成。
- [ ] 检查器底部“输出”区：过长路径省略开头、保留末段目录名；“选择目录…”打开仅目录单选选择器（取消不改变状态）；“跟随项目”按钮切回跟随状态并更新路径显示与 toast；“打开”在访达中打开导出目录，目录尚不存在时给出 toast 提示。
- [ ] 悬停底纸色卡/版式分段/开关有 hover 背景反馈，未选中底片 hover 透明度恢复 1.0。
- [ ] 检查器“拍摄”区显示：机身、镜头、曝光（f/ · s · ISO）、胶片模拟（若有）、日期（`YYYY-MM-DD HH:MM`）、色彩（ICC 描述 / 未命名 ICC / 未嵌入（按 sRGB））、原始尺寸 × MP。
- [ ] 状态栏左侧 7 组提示可见（← → 切换、Space 原图、1 2 3 底纸、B 版式、H 细线、C 题注、Tab 专注）；右侧序号 `{:02} / {:02}`、`build_layout` 画布尺寸 × MP、ICC 描述正确，且切换版式/底纸/细线/题注/作品名/署名后画布尺寸随版式与内容变化（底纸、细线开关、署名色调不影响画布尺寸）。

### 3.4 乐观加载、异步预览与缓存

- [ ] 在任意两张照片间切换（首次未解码或命中缓存均可）：新照片的底纸、细线、题注、作品名与署名立即出现，并立刻显示缩略图低清照片（缓存命中则直接用 2400px base）或一个按底调混合的占位画框；不出现黑屏/空白闪动。缩略图尚未生成时切图也应显示占位画框；随后 2000px 最终预览约 180ms 平滑淡入。
- [ ] 快速连按 `→` 切换 10+ 次：每一帧的首帧都跟随当前选择（不残留上一张），最终画布稳定显示最终选中照片与当前选项，不会停留在中间某张（`preview_seq` guard），且被取代的请求在解码前/解码后放弃，CPU 占用很快回落。
- [ ] 快速连续切换底纸/版式/题注/细线/作品名/署名：首帧与新控件的底纸和文字即时对应，最终预览与最终控件状态一致；不出现旧图变暗（0.32）效果。
- [ ] 在 ≥5 张照片间来回切换：第 4 张之后回到更早的照片仍能正确显示（base 缓存容量 3 仅影响首帧/最终预览速度，不影响正确性）。
- [ ] 切换照片期间旧预览不会错配到新照片的文件名/元数据；旧最终预览即使迟到也不会覆盖新选择。
- [ ] 导入包含损坏 JPEG 的文件夹：坏文件被跳过或显示“无法显影”错误提示，应用不崩溃；选择空目录/无 JPEG 目录时，若当前无照片画布显示 `"{dir} 里没有可读取的 JPEG 照片"`，若已有照片则保留当前内容并以底部 toast 提示，不丢当前状态。混有 CMYK / 16 bit 等不支持的 JPEG 时，打开阶段即跳过并以 toast 报告“已跳过 {文件} 等 N 张：不支持 …”，胶片条中不出现空白缩略图。
- [ ] 取消任意打开/导出目录选择器不改变当前状态；选择非 JPEG 单文件时提示“仅支持 JPEG 照片：…”。

### 3.5 导出交互与目录记忆

- [ ] 点击“导出当前”/按 `⌘E`：检查器底部进入“正在导出 0 / 1”，完成后显示带成功圆点的 `已导出 {文件名}`、次行 `{宽} × {高} · {MB} · {秒}`，以及“在访达中显示”（访达中选中该文件）；输出文件出现在检查器所示“输出”目录，命名 `<stem>__<surface>__<style>[-plain].jpg`，版号为当前照片序号（第 N 张 → `No. N` 两位格式）。若已设置固定目录，即使输出路径不在当前照片目录也写入该固定目录。
- [ ] 导出运行期间“导出当前”和“导出全部”按钮均为禁用态，重复按 `⌘E` / `⇧⌘E` 不会启动第二个导出。
- [ ] 点击“导出全部”/按 `⇧⌘E`：进度行显示 `正在导出 done / total`、已用秒数、“取消”与随检查器宽度缩放的进度条，逐张推进（约每 90 ms 刷新）；状态栏右侧同步显示 `导出中 done / total`（专注模式下也可见）；完成后显示 `已导出 N 张`、次行 `{秒} · {线程} · 峰值内存 {MB}`，以及“在访达中显示”（打开目录）；目录内每张照片各有 1 个输出且版号按列表序号递增；若已选固定目录，“导出全部”也写入该目录（而非 `Platen Exports`）。
- [ ] 目录记忆闭环：选择固定目录 → 重启（不带 `--out`）→ 输出目录仍为固定目录；此时带 `--out` 启动只在本会话覆盖，退出后不改变 settings；点“跟随项目”后重启恢复跟随项目。
- [ ] 取消：导出全部进行中点“取消”或按 `⌘.`：状态变为“正在取消…”，已开始的照片写完、未开始的不再生成，完成后显示 `已取消 · 导出 k / N 张`；目录中只有 k 个完整文件，无半截文件。
- [ ] 设置作品名与署名（如第 1 张作品名“秋日”、第 2 张“夜曲”、第 3 张留空，GitHub + `fish2lab`、色调随底纸）后分别“导出当前”和“导出全部”：每张输出只带自己的作品名（第 3 张无作品名），所有输出都带右下署名，可用 `platen verify` 带同一组 `--title/--social/--handle/--sig-tone` 校验通过；清空作品名与署名后导出恢复默认构图（可通过 `verify` 无内容参数校验）。
- [ ] 批量导出期间切换底纸/版式/作品名等选项：不崩溃；最终通知与文件内容正确（本次导出的参数快照在开始时确定）。
- [ ] 对已有同名输出再次导出：文件被原子替换且应用正常显示成功。
- [ ] 文件夹含 `A.jpg` + `A.jpeg`：分别“导出当前”得到 `A__…jpg` 与 `A__…-2.jpg`，与“导出全部”的命名一致。
- [ ] 导出失败路径（例如把固定目录设到不可写目录，如 `/System/qa-out`）：状态区显示红色失败点与 `导出失败：...` / `批量导出失败：...`，应用不崩溃。
- [ ] 导出时拖动窗口/切换照片：UI 不冻结（后台 `background_spawn` + rayon 线程池）。

### 3.6 视觉与主题抽查

- [ ] 外壳暖近黑（`#121211`）、画布更深（`#0A0A09`）、分隔线细且低调；沙色 `#D8C5A3` 仅用于选中/进度/成功等强调；主动作按钮“导出当前”为纸白底深色字。
- [ ] 中文（Avenir Next 回退 PingFang SC）与衬线元素（Iowan Old Style）渲染清晰无截断；小号大写标签字距正常。
- [ ] 全屏、缩放窗口到最小尺寸（980×640）时布局不重叠、画布按可用区域等比缩放；检查器“作品”区芯片与输入框换行/滚动正常，底部输出区按钮不溢出。
- [ ] 暗房炭黑底纸在近黑画布上仍有可见边缘（纸面外一圈淡白细环）；检查器宽 304，在 1480×920 下底纸 / 版式 / 细节 / 作品 / 拍摄五区无需滚动即可完整看到，导出页脚固定在底部。
- [ ] 提示统一为底部居中的 toast（打开失败、跳过文件、目录变更、设置写失败等）：约 4 秒后自动消失，点击或 `Esc` 立即关闭，新提示替换旧提示；专注模式与查看器中同样可见且不遮挡状态栏。
- [ ] 原图查看器为白纸舞台（`PAPER` 底 + `PAPER_LINE` 细边与阴影），与暖黑工具栏/提示条分区清晰。

### 3.7 原图查看器

- [ ] 入口：光标在画布上双击或按 `Space` 打开查看器（全窗口替换主界面）；空照片时不打开；画布右下角可见“双击或 Space 查看原图”提示；预览生成中左下角有呼吸点“显影中”。
- [ ] 首屏为“装裱大小”（默认）：舞台中的照片显示宽度与主画布装裱预览中的照片宽度一致；工具栏显示文件名、`{orig_w} × {orig_h} · 装裱大小` 与 `NN / NN` 位置，缩放按钮 5 个且当前项高亮。
- [ ] 切换 25% / 50% / 100% / 200%（点击按钮或按 `1/2/3/4`，`0` 回装裱大小）：25%/50% 变小、100% 按真实像素 1:1（Retina 下按物理像素，必要时可放大检查细节锐度）、200% 放大两倍；缩放切换时加载中保留旧图并显示“正在解析原图…”，解码完成后替换，不黑屏。
- [ ] 切换照片：`←/k`、`→/j` 与工具栏“上一张/下一张”切换照片并重置缩放状态、重新解码；单张照片时上一张/下一张按钮禁用；关闭查看器后主界面选中项与切换后的照片一致。
- [ ] 平移：100% / 200% 放大到超出舞台后可滚轮/触控板滚动与左键拖动平移，平移被限制在图像边界内（不会把图拖出舞台丢失）；缩回装裱大小或 25% 时自动居中不可越界。
- [ ] 双击舞台在“装裱大小”与 100% 之间切换；百分比缩放下舞台显示抓手光标，拖动时变为抓紧；工具栏空白区域可拖动窗口。
- [ ] 关闭：`Esc` / `z` / `Space` 或点击“← 返回装裱”均关闭并回到主界面，根焦点恢复，后续快捷键仍有效；查看器打开期间输入框不参与焦点，主界面快捷键不误触发。
- [ ] 性能与文件卫生：查看原图过程中项目目录与导出目录没有生成任何拼接/缓存图片文件；打开 100MP 级原图在装裱大小/25% 下只解码到所需长边（不每次全量解码），100%/200% 才提升到相应长边且封顶 12000；快速切图/缩放时旧解码被取代丢弃，CPU/内存不会持续攀升。

### 3.8 作品名与署名

- [ ] 作品名：在“作品”区输入中文、英文、空格、符号并含 emoji；超过 60 字符被截断；输入时按单字母/数字/`Space` 只写入文本而不触发快捷键或查看器；按 `Enter` 或 `Esc` 失焦后主快捷键恢复。
- [ ] 作品名版式：画布与导出图中，衬线字体作品名出现在题注块下方（Colophon/Folio/Museum 三种版式均支持）；关闭题注（`c`）后作品名仍保留并重新排版；过长标题按版心宽度缩排/缩小而不溢出不裁切；底纸与字形颜色对比清晰、无豆腐块。
- [ ] 署名：依次点选 7 个平台 chip，画布右下均出现对应单色 logo（X、哔哩哔哩、GitHub、QQ、Instagram、微博、YouTube），无彩色杂边；输入账号后 logo 右侧追加账号文本（超 48 字符截断）；选择“无”且清空账号后署名消失，画布几何恢复；仅选平台不填账号显示纯图标，仅填账号不选平台显示纯文字。
- [ ] 署名色调：`随底纸`（随底纸墨色）、`黑`（纯黑）、`白`（纯白）三档切换仅改变署名与图标颜色；切换底纸时“随底纸”自动匹配底纸色调，“黑/白”保持固定；切换色调不改变画布尺寸。
- [ ] 共存与范围：同时启用题注、作品名、署名时三者互不重叠且位于画布内；作品名按照片保存——切到另一张时输入框显示那张自己的作品名（新照片为空），切回来恢复；署名（平台、账号、色调）对所有照片共用。
- [ ] 持久化：底纸 / 版式 / 细线 / 题注 / 署名与每张照片的作品名写入 `settings.json`（`frame`、`titles`），重启后恢复；在输入框里输入后直接 `⌘Q`（未失焦）也不丢；照片被删除后，下次启动时其作品名条目被清理。
- [ ] 内容清空后：作品名为空或仅空白、署名为空（平台无且账号空）时 `build_layout` 与导出尺寸回到默认无内容公式，与旧版导出逐像素一致（可用 `verify` 与默认参数对照）。

### 3.9 打开路径、拖放与输入焦点

- [ ] 标题栏“打开…（⌘O）”打开可多选的联合选择器（文件或文件夹），选择 1 张 JPG 后胶片条只含该张并装裱显示；选择多张 JPG 时全部进入胶片条并按自然序排列；混入非 JPEG 报错。
- [ ] 菜单“打开照片…”只允许选文件；“打开文件夹…（⇧⌘O）”打开仅目录单选选择器；选择后可切换到新目录，坏文件被跳过。
- [ ] 把一张 JPEG 或一个文件夹从 Finder 拖进窗口：窗口接受拖放，加载后只显示该照片/该文件夹内容并聚焦根元素；拖动经过画布时底色变亮作为接收提示；查看器打开时拖入会先关闭查看器；拖入非 JPEG 文件给出 toast 且不破坏当前照片。
- [ ] 从对话框返回后键盘焦点在根元素：紧接着按 `→`、`1`、`Space` 等可用，不会被输入框吞掉。
- [ ] 输入框焦点：点击“作品名”或“署名账号”输入框输入时（上下文 `PlatenInput`），`1`/`2`/`3`、`b`/`h`/`c`、`Space`、`←/→` 作为文本输入处理而不触发底纸/版式/查看器/切图；`⌘O/⇧⌘O/⌘E/⇧⌘E/⌘./⌘Q` 仍生效；`Enter` 失焦；`Esc` 或点击画布/其它空白区域后退出输入焦点并恢复主快捷键；再输入文本仍正常。
- [ ] 单张打开：命令行位置参数或 `--folder` 指到单个 JPEG 文件时只装裱该张；此时“导出全部”只导出 1 张，查看器上一张/下一张禁用。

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
| 应用导出目录记忆与 settings |  |  |
| 应用快捷键与菜单 |  |  |
| 应用鼠标交互与异步稳定性（含乐观预览） |  |  |
| 应用原图查看器 |  |  |
| 应用作品名与署名 |  |  |
| 应用打开路径、拖放与输入焦点 |  |  |
| 应用导出当前/导出全部 |  |  |
| 图标与 .app 打包/签名 |  |  |

测试人：__________　日期：__________　构建提交：`git rev-parse --short HEAD` = __________　macOS 版本/芯片：__________
