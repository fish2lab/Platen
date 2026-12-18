# Platen

> 中画幅后背的「压片板」—— macOS 原生摄影装裱与 EXIF 边框工具。

Platen 把一张 JPEG 放进克制的底纸里：底纸、细线、题注与拍摄参数由同一套版式引擎在预览与全分辨率导出中一致生成。导出保留源 ICC 字节与 EXIF 拍摄元数据（含 Fujifilm MakerNote），并原样回写 XMP / IPTC / FlashPix / 原 COM 段。纯 Rust + GPUI（`gpui-kit 1.0.0`，Metal），无 WebView。

第一阶段围绕 Fujifilm GFX 100S + GF 45mm（Capture One 导出）打磨，画幅规则与 ICC 处理面向任意中画幅 / 高像素 JPEG。

![Concert / 档案纸白 / Colophon](docs/screenshots/01-concert-paper-colophon.jpg)

## 截图

| | |
| --- | --- |
| ![档案纸白 · 画册](docs/screenshots/01-concert-paper-colophon.jpg) 档案纸白 · Colophon | ![暗房炭黑 · 画册](docs/screenshots/02-concert-darkroom-colophon.jpg) 暗房炭黑 · Colophon |
| ![暗房炭黑 · 对开](docs/screenshots/03-concert-darkroom-folio.jpg) 暗房炭黑 · Folio | ![暗房炭黑 · 博物馆](docs/screenshots/04-concert-darkroom-museum.jpg) 暗房炭黑 · Museum |
| ![专注模式](docs/screenshots/05-concert-focus.jpg) Tab 专注模式 | ![猫 5:4 档案纸白](docs/screenshots/06-stilllife-paper-colophon.jpg) 5:4 竖构图 · 档案纸白 |
| ![相机 JPEG 无 ICC](docs/screenshots/07-camera-jpeg-no-icc.jpg) 相机 JPEG 无 ICC · PROVIA 题注 | ![批量导出完成](docs/screenshots/08-batch-export-done.jpg) 11 张批量导出完成 |

## 特性

- **装裱系统**：3 种底纸（档案纸白 `paper` / 棉浆暖白 `rag` / 暗房炭黑 `darkroom`）× 3 种版式（`colophon` 画册 / `folio` 对开 / `museum` 博物馆），细线与题注可独立开关；按画幅自动切换边距与比例规则（覆盖 4:3、5:4、2:1、65:24，含横幅 / 竖幅 / 全景 / 方形规则）。
- **预览与导出解耦**：UI 预览用 DCT 缩放解码到 2400 px base，再以导出同一 `build_layout` 引擎合成 2000 px sRGB 预览（换底纸 / 版式命中缓存时只重合成，约 15 ms）；导出才做全分辨率解码、源 ICC 空间合成、4:4:4 JPEG q96。
- **原样透传**：ICC 字节逐字节一致（sRGB / Adobe RGB / Display P3 实测），源无 ICC 时不伪造；EXIF 原地补丁更新画布尺寸、Software 与 Orientation，Fujifilm MakerNote 与其余字段原样保留；XMP、IPTC/Photoshop APP13、FlashPix/MPF APP2 与源 COM 按原顺序原样写回。
- **矢量文字**：rustybuzz shaping + swash 轮廓栅格化，按目标像素尺寸直接绘制；元数据小字使用小字距大写标签。
- **并行批量导出**：rayon 有界线程池（CLI 与 App 默认 2–6 workers），控制 100MP 导出的内存上限；App 内实时进度条与峰值内存报告。
- **原生界面**：`gpui-kit 1.0.0`（GPUI + Metal），暖深色外壳、衬线标题、透明标题栏、键盘流操作、Tab 专注模式；不依赖 WebView。
- **CLI 验证杠杆**：`inspect` / `preview` / `render` / `batch` / `verify` / `bench`，可逐项校验 ICC 字节、EXIF、额外元数据段、尺寸与照片区域 PSNR。

## 构建与运行

环境要求：macOS 13+，Rust `1.99.1`（工作区使用 edition 2024），Xcode Command Line Tools，CMake（`turbojpeg` 的 `cmake` 特性需要）；生成图标另需 ImageMagick 7（`magick`）。

```bash
# 构建 release
cargo build --release -p platen-cli -p platen-app

# 启动桌面应用（默认读取 ./test 或当前目录，导出到 ./exports）
./target/release/platen-app --folder test --out exports

# CLI
./target/release/platen --help
```

> **vendored GPUI 补丁**：Rust 1.99 将 `str::trim_prefix` 与 `std::mem::DropGuard` 门控为 unstable，而上游 `gpui 0.3.0` 依赖它们。根 `Cargo.toml` 通过 `[patch.crates-io]` 把 `gpui`、`gpui-macros`、`gpui-pre-macros` 指向 `vendor/` 下的最小等价修补（详见 `docs/ARCHITECTURE.md` 第 8 节）。工具链升级后可移除。

### 桌面应用

```bash
platen-app [--folder|-f <dir>] [--out|-o <dir>] [<dir>]
```

| 按键 | 动作 |
| --- | --- |
| `←` / `k`、`→` / `j` | 上一张 / 下一张（首尾环绕） |
| `1` / `2` / `3` | 底纸：档案纸白 / 棉浆暖白 / 暗房炭黑 |
| `b` | 版式循环：Colophon → Folio → Museum |
| `h` / `c` | 开关细线 / 开关题注 |
| `Tab` / `Esc` | 进入 / 退出专注预览（隐藏底片条与检查器） |
| `⌘E` / `⇧⌘E` | 导出当前 / 批量导出全部 |
| `⌘O` | 选择照片文件夹 |
| `⌘Q` | 退出 |

胶片条缩略图、点击选择、底纸 / 版式 / 细节检查器、拍摄信息（机身、镜头、曝光、胶片模拟、ICC、方向修正后的尺寸）、导出状态机（Idle → Running → Finished）均在 `crates/platen-app/src/app.rs` 中实现；胶片的版号由文件夹自然排序中的序号决定（`idx + 1`）。

### CLI 示例

```bash
# 查看 EXIF / MakerNote / ICC
./target/release/platen inspect test/_FSH0158.jpg --json

# 2000 px sRGB 预览（与导出同一版式引擎）
./target/release/platen preview test/_FSH0158.jpg -o exports/preview.jpg --surface paper --style colophon --plate 2

# 单张全分辨率导出
./target/release/platen render test/_FSH0158.jpg -o exports/frame.jpg --surface darkroom --style museum --plate 2 --json

# 批量导出（目录或文件；--all-surfaces / --all-styles 可展开 3×3）
./target/release/platen batch test -o exports/batch --surface darkroom --style colophon --jobs 6 --manifest exports/batch.json

# 校验 ICC 字节、EXIF、额外元数据段与照片区域 PSNR
./target/release/platen verify test/_FSH0158.jpg exports/frame.jpg --surface darkroom --style museum --plate 2 --pixels

# 性能基准
./target/release/platen bench test --jobs 6 --out-dir /tmp/platen_bench --json
```

说明：`batch` 没有 `--plate` 参数，统一按 plate 1 生成文件名 `<stem>__<surface>__<style>[-plain].jpg`；`render` / `preview` / `verify` 用 `--plate N` 控制题注版号。`--quality` 限制 1..=100，`preview --width` 限制 2..=32768。

### 打包

```bash
./scripts/make_icon.sh            # 生成 assets/AppIcon-1024.png 与 assets/AppIcon.icns
./scripts/bundle.sh               # 构建 dist/Platen.app 并做 ad-hoc 签名（SKIP_BUILD=1 可复用现有 release 二进制）
./scripts/smoke_test.sh           # 端到端 CLI 冒烟（默认 debug 二进制，可 PLATEN_BIN=./target/release/platen）
```

`dist/Platen.app` 包含 `Contents/MacOS/Platen`、`Contents/Resources/AppIcon.icns`、`Info.plist`（Bundle ID `studio.platen.app`，最低 macOS 13.0）与 ad-hoc 签名（`codesign --verify --deep --strict` 通过）。

## 实测性能（真实数据）

测试环境：Apple M5 Pro（18 核），24 GB 内存，macOS 27.2.1，`rustc 1.99.1`，release profile（`lto = "thin"`、`codegen-units = 1`、`strip`）。样本为 `test/` 下 11 张真实 JPEG（含 100MP GFX 100S 照片、Adobe RGB / 无 ICC 样本），输出到 `/tmp` 以避免污染仓库。数字为单次运行的实测值。

### 单张 100MP 导出

`_FSH0158.jpg`（11648×8736，sRGB，q96，paper / colophon，plate 2）→ 输出 13608×11262（153.3 MP，36.39 MB）：

| 阶段 | decode | compose | encode | assemble | write | 总计 | 峰值 RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 耗时 (ms) | 274–301 | 29–36 | 363–382 | 1–2 | 3 | **675–722** | **1110–1204 MB** |

（单张导出与批处理 worker 数无关；App 内「导出当前」在 debug driver 构建下同样走 `render_file`。）

### 批量导出 11 张（总输出 276.5 MB）

| workers | 1 | 2 | 4 | 6 | 8 | 默认（`auto` = 6） |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| wall time (s) | 5.87 | 3.11 | 1.89 | 1.77 | 1.58 | **1.64** |
| 每张有效耗时 (s) | 0.534 | 0.282 | 0.172 | 0.161 | 0.144 | **0.149** |
| 峰值 RSS (MB) | 1253 | 2155 | 3813 | 4865 | 5540 | **4911** |
| 相对 1 worker 加速 | 1.0× | 1.89× | 3.11× | 3.32× | 3.72× | **3.58×** |

默认 6 workers 在约 1.7 秒内完成 11 张（含多张 100MP 级原图），峰值内存约 4.9 GB；8 workers 再快约 0.2 s 但多占约 0.7 GB，因此 CLI 与 App 的默认上限都设为 6。

### 导入、缩略图与实时预览（100MP 最大样本）

| 项目 | 实测 |
| --- | ---: |
| 头部导入（11 张，仅 EXIF/ICC/尺寸） | 0.84–1.12 ms（约 0.08–0.10 ms / 张） |
| 缩略图（11 张，256 px）：1 / 6 workers | 1682 ms / 432 ms |
| 预览 base 解码（DCT 缩放 2400 px，sRGB） | 232–286 ms 平均（3 次） |
| 预览合成（2000 px，3 底纸 × 3 版式） | 13.1–14.7 ms 平均 / 23–26 ms 最大 |
| App 内「导出全部」11 张（**debug** driver 构建，6 workers） | 1.44 s，峰值 4702 MB（进度条与完成文案正常） |

### 色彩与元数据实测

- release 批量导出 11 张后逐张执行 `verify --pixels`：11/11 PASS，8 项检查全部通过，PSNR **45.92–50.23 dB**（阈值 36 dB）；`extra_metadata_segments` 确认每张保留 2 段（`DSCF0181` 为 4 段）。Adobe RGB 样本 `_FSH0077` / `A 2` 的 ICC（560 B）字节一致；`DSCF0181.JPG` 无 ICC 输入 → 输出无 ICC，且保留 PROVIA MakerNote。
- Display P3 合成样本（3000 px 缩放后用 magick 写入 Display P3 ICC；paper / colophon）：ICC 536 B 字节一致，输出 3506×2902，PSNR 50.60 dB，debug 渲染 74.5 ms。
- `exiftool -validate`：输出的来源 warning 与源文件逐条一致（如 `_FSH0158` 两侧均 7 Warnings）；`DSCF0181` 两侧均为 OK。
- 输出保留 IPTC（By-line / CopyrightNotice / DateCreated…）、XMP、FlashPix 640×480 预览与源 COM；`Software = Platen 1.0`、`Orientation = Horizontal (normal)`、JFIF 300×300 dpi、YCbCr 4:4:4。
- 旋转源图（Orientation 5–8）：导出按显示方向旋转像素并归一化 Orientation，画布尺寸按显示方向计算，`verify --pixels` 通过（`crates/platen-core/tests/regressions.rs` 覆盖）。

## 测试与校验

```bash
# 16 个集成测试：9 个核心单元测试 + 2 个真实照片测试 + 5 个回归测试（约 3 s）
cargo test -p platen-core --tests

# 端到端 CLI 冒烟：inspect / preview / render / batch / verify --pixels / JPEG 结构
PLATEN_BIN=./target/release/platen ./scripts/smoke_test.sh
```

- `crates/platen-core/tests/core_units.rs`：JPEG 容器解析/组包往返与畸形输入、EXIF 原地补丁不变量、格式化辅助、版式不变量（4 画幅 × 3 底纸 × 3 版式 × 细线/题注开关）、批处理命名去重、verify 正负向检测、预览管线。
- `crates/platen-core/tests/real_photos.rs`：真实 `test/` 照片头部校验与全分辨率渲染 + `verify --pixels`（`test/` 不存在时自动跳过）。
- `crates/platen-core/tests/regressions.rs`：畸形 ICC 标签不 panic、旋转源图导出/校验、无尺寸标签 EXIF、XMP/IPTC/FlashPix/COM 原样保留、批处理连续编号。
- `scripts/smoke_test.sh`：6 个步骤（release 版实测约 7.2 s，debug 版约 21 s），输出逐步 PASS/FAIL 与耗时表。
- App 交互通过 `gpui-kit` driver 模式（`--features driver`，`GPUI_KIT_DRIVER=stdin`）实测：点击缩略图、`1/2/3`、`B`、`H/C`、`Tab/Esc`、`←/→` 首尾环绕、胶片条滚动、窗口 resize（1180×760 / 1600×1000）、导出当前与导出全部（进度与完成文案）。
- 独立代码审查与 QA 记录见 [docs/CODE_REVIEW.md](docs/CODE_REVIEW.md)（含基线问题清单与修复状态）；人工验收清单见 [docs/QA_CHECKLIST.md](docs/QA_CHECKLIST.md)。

## 仓库结构

```text
crates/
  platen-core/    图像/EXIF/ICC/版式/字体/渲染/预览/批量/校验引擎
    tests/        core_units.rs · real_photos.rs · regressions.rs
  platen-cli/     platen 二进制：inspect / preview / render / batch / verify / bench
  platen-app/     platen-app 二进制：GPUI 桌面应用（app.rs / theme.rs / main.rs）
vendor/           gpui 0.3.0 最小兼容补丁（gpui / gpui-macros / gpui-pre-macros）
assets/           图标 SVG、1024 PNG 与 AppIcon.icns
scripts/          bundle.sh · make_icon.sh · smoke_test.sh
docs/             ARCHITECTURE.md · QA_CHECKLIST.md · CODE_REVIEW.md · screenshots/
test/             本地私有测试照片（已 gitignore）
```

更多文档：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)（数据管线、版式数学、ICC 与 EXIF 策略、预览解耦、批量导出、App 状态模型、vendored 补丁）、[docs/QA_CHECKLIST.md](docs/QA_CHECKLIST.md)、[docs/CODE_REVIEW.md](docs/CODE_REVIEW.md)。

## 已知限制

- 输入仅支持 JPEG（`jpg/jpeg/jpe`）；不读取 HEIC / PNG / TIFF，也不支持 RAW 直接解码（先用 Capture One 导出 JPEG）。
- 无持久化项目文件：每次启动按命令行或默认目录重新扫描；通过 Finder 启动 .app 时默认目录为进程当前目录，推荐命令行传 `--folder` / `--out`。
- CLI `batch` 固定 plate 1（文件名不带版号）；版号只在单张 `render` / `preview` / `verify` 与 App 内生效。
- `verify` 校验几何、ICC 字节、EXIF、额外元数据段与照片区域像素，不校验底纸颜色：同版式换底纸仍会 PASS。
- App 在 UI 线程同步扫描文件夹并为每张照片启动一个缩略图后台任务，超大文件夹（数百张 100MP）首次打开会变慢；切换文件夹时旧导出会在后台收尾（新导出会等待其结束并提示）。
- 输出直接写入目标路径（同名覆盖，非原子临时文件替换）。
- 仅 ad-hoc 签名，未做 Apple Developer ID 签名与公证。
- 为兼容 Rust 1.99 保留了 `vendor/` 下三个 GPUI crate 的补丁。
- 测试照片 `test/` 与导出 `exports/` 不纳入版本库（见 `.gitignore`）。

## 许可

MIT（见 [LICENSE](LICENSE)）。
