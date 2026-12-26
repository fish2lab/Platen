# Platen

> 中画幅后背的「压片板」—— macOS 原生摄影装裱与 EXIF 边框工具。

Platen 把一张 JPEG 放进克制的底纸里：底纸、细线、题注、拍摄参数与可选的作品名 / 署名由同一套版式引擎在预览与全分辨率导出中一致生成。导出保留源 ICC 字节与 EXIF 拍摄元数据（含 Fujifilm MakerNote），原样回写 XMP / IPTC / FlashPix / 原 COM 段，并按新画布重新生成 EXIF 内嵌缩略图；与原码流绑定、复制即出错的段（Adobe APP14、MPF 索引）按策略丢弃并在报告中列出。纯 Rust + GPUI（`gpui-kit 1.0.0`，Metal），无 WebView。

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
- **作品名与署名**：可选衬线作品名（三种版式通用，支持中英文；App 中**每张照片各自命名**，“导出全部”时各用各的，胶片条以衬线 `T` 标出已命名的照片）与画面右下角单色署名（所有照片共用）——X / 哔哩哔哩 / GitHub / QQ / Instagram / 微博 / YouTube 七种内嵌 SVG 平台标记（Simple Icons，CC0，resvg 栅格化并缓存）+ 用户名 / handle，色调支持随底纸 / 纯黑 / 纯白；无标题、无署名时保持原版式逐像素不变。
- **预览与导出解耦**：UI 预览用 DCT 缩放解码到 2400 px base，再以导出同一 `build_layout` 引擎合成 2000 px sRGB 预览（换底纸 / 版式命中缓存时只重合成，约 15 ms）；导出才做全分辨率解码、源 ICC 空间合成、4:4:4 JPEG q96。
- **乐观加载与平滑过渡**：切换照片或改选项时同步生成 1200 px 首帧（最近 3 张的 2400 px base → 256 px 缩略图 → 纯底纸占位画框），新照片的底纸、细线与题注立即可见，不会黑屏或把旧图压暗；2000 px 最终预览到达后以 180 ms ease-out-quint 淡入。
- **原图查看器**：双击画布或按 `Space` 打开当前 JPEG 的原生像素视图（不生成拼接文件、不改动磁盘），白纸舞台留白边；缩放预设为 装裱大小（默认）/ 25% / 50% / 100% / 200%，100% 按 Retina 设备像素真实 1:1，按需 DCT 缩放解码（长边封顶 12000 px）；滚轮或拖动平移，`←/→` 切图，`Esc/Z/Space` 关闭。
- **打开单张照片或文件夹**：标题栏“打开…”（`⌘O` 联合选择器）、空状态按钮、菜单（含仅文件夹 `⇧⌘O`）与拖拽 JPEG / 文件夹进窗口（拖入时画布高亮）；只选一张 JPEG 时就只装裱这一张。CMYK / 12 位等不支持的文件在载入时即被跳过并提示原因，不会混进胶片条。
- **记住上次的工作**：底纸、版式、细线 / 题注、署名（平台 / 账号 / 色调）、每张照片的作品名与上次打开的照片 / 文件夹都写入 `settings.json`，下次不带参数启动时原样恢复（文件已不存在的条目自动忽略）；作品名在失焦、回车、切图或退出时保存。
- **导出目录设置**：检查器底部“跟随项目 / 选择目录… / 打开”，选择即写入 `settings.json`（单张与整项目导出共用，跨启动记住；`PLATEN_CONFIG_DIR` 可覆盖配置目录）；`--out` 仅覆盖本次启动。
- **色彩**：RGB ICC 字节逐字节透传（sRGB / Adobe RGB / Display P3 实测），底纸色经 lcms2 转进源空间；sRGB 判定是比色法（探针色经 profile→sRGB 往返 ±1），不靠名字，「Linear sRGB」之类不会被误判。灰度 ICC 源图经源 profile 转为 sRGB 并嵌入 sRGB（灰度 profile 无法描述暖色底纸）；源无 ICC 时不伪造。CMYK / YCCK、12 位与无损 JPEG 明确拒绝并给出原因。
- **元数据**：EXIF 原地补丁更新画布尺寸、Software 与 Orientation，Fujifilm MakerNote 与其余字段原样保留；IFD1 缩略图按装裱后的画布重新生成（缩略图位于 TIFF 末尾时 APP1 随之伸缩，否则原槽写入，放不下则解除链接，绝不留下未装裱的旧缩略图）。XMP、IPTC/Photoshop APP13、FlashPix APP2 与源 COM 按原顺序原样写回；Adobe APP14（颜色变换标志，ImageIO 会据此解释新码流）与 MPF（指向旧文件的偏移）丢弃并记入 `dropped_segments`；重复装裱不会叠加 Platen 自己的 COM。
- **安全写出**：同目录临时文件 + rename 原子写入，中断不会留下截断的 JPEG；拒绝覆盖源文件（按 dev/inode 判定，含硬链接与大小写变体）；批量命名按 APFS 大小写不敏感去重（`-2`、`-3`…）。
- **极端画幅**：参考宽度按 3:1 封顶计算边距，38:1 全景的底纸不再随长边膨胀（58614×2624、514 MB，0.39 s；改前 3.4 GB 后失败）；超过 JPEG 65500 px 上限的画布在解码前即报错。
- **矢量文字**：rustybuzz shaping + swash 轮廓栅格化，按目标像素尺寸直接绘制；元数据小字使用小字距大写标签。
- **并行批量导出**：rayon 有界线程池（CLI 与 App 默认 2–6 workers），100MP 单张峰值约 0.6 GB（全分辨率照片直接解码进画布窗口，无独立照片缓冲）；App 内实时进度条，可随时取消（`⌘.` 或“取消”：未开始的照片跳过，正在写的照片照常原子写完），完成后“在访达中显示”直达成片或导出目录。
- **原生界面**：`gpui-kit 1.0.0`（GPUI + Metal），暖深色外壳、衬线标题、透明标题栏、键盘流操作、Tab 专注模式；检查器一屏放下底纸色卡、版式分段控件、细线 / 题注开关、作品与拍摄信息；提示与错误以浮层 toast 出现（专注模式与查看器中同样可见）；最小窗口 980×640；不依赖 WebView。
- **CLI 验证杠杆**：`inspect` / `preview` / `render` / `batch` / `verify` / `bench`，可逐项校验 ICC 字节、EXIF、额外元数据段、尺寸、底纸颜色与照片区域 PSNR。

## 构建与运行

环境要求：macOS 13+，Rust `1.99.1`（工作区使用 edition 2024），Xcode Command Line Tools，CMake（`turbojpeg` 的 `cmake` 特性需要）；生成图标另需 ImageMagick 7（`magick`）。

```bash
# 构建 release
cargo build --release -p platen-cli -p platen-app

# 启动桌面应用（默认导出到 <照片文件夹>/Platen Exports）
./target/release/platen-app --folder test

# CLI
./target/release/platen --help
```

> **vendored GPUI 补丁**：Rust 1.99 将 `str::trim_prefix` 与 `std::mem::DropGuard` 门控为 unstable，而上游 `gpui 0.3.0` 依赖它们。根 `Cargo.toml` 通过 `[patch.crates-io]` 把 `gpui`、`gpui-macros`、`gpui-pre-macros` 指向 `vendor/` 下的最小等价修补（详见 `docs/ARCHITECTURE.md` 第 8 节）。工具链升级后可移除。

### 桌面应用

```bash
platen-app [--folder|-f <dir|file.jpg>]… [--out|-o <dir>] [<dir|file.jpg>…]   # 不带路径则恢复上次打开的照片
```

| 按键 | 动作 |
| --- | --- |
| `←` / `↑` / `k`、`→` / `↓` / `j` | 上一张 / 下一张（首尾环绕） |
| `1` / `2` / `3` | 底纸：档案纸白 / 棉浆暖白 / 暗房炭黑 |
| `b` | 版式循环：Colophon → Folio → Museum |
| `h` / `c` | 开关细线 / 开关题注 |
| `l` | 灯箱：所有照片按同一毫米比例并列；再按 `l` 或 `Esc` 返回装裱 |
| `Tab` / `Esc` | 进入 / 退出专注预览（隐藏底片条与检查器）；`Esc` 也会关掉当前提示 |
| `Space` | 打开原图查看器（焦点在文本输入框时输入空格，不触发） |
| 查看器内 `0` / `1 2 3 4` | 缩放：装裱大小 / 25% / 50% / 100% / 200% |
| 查看器内 `←/→`（或 `k/j`）、滚轮 / 拖动、双击 | 上一张 / 下一张、平移、100% ↔ 装裱大小切换 |
| 查看器内 `Esc` / `z` / `Space` | 关闭查看器回到装裱台 |
| `⌘E` / `⇧⌘E` / `⌘.` | 导出当前（灯箱视图中导出整张灯箱）/ 批量导出全部 / 取消批量导出 |
| `⌘O` / `⇧⌘O` | 打开照片或文件夹（联合选择器）/ 仅打开文件夹 |
| `⌘Q` | 退出（关闭窗口同样退出） |

`⌘E` / `⇧⌘E` / `⌘.` / `⌘O` / `⇧⌘O` / `⌘Q` 在文本输入与查看器中同样生效。App 源码按职责分在 `crates/platen-app/src/app/`：`library.rs`（打开、缩略图、选择、逐张作品名）、`preview.rs`（乐观首帧与 2000 px 预览）、`export.rs`（导出目录、单张 / 批量、取消与访达定位）、`lightbox.rs`（灯箱视图与画幅）、`viewer_mode.rs`（原图查看器）、`chrome.rs`（标题栏、胶片条、画布、状态栏、toast）、`inspector.rs`（检查器）；`paths.rs` 解析打开路径，`settings.rs` 负责持久化，`widgets.rs` 是无状态控件，`viewer.rs` 是查看器纯几何。胶片条与“导出全部”的版号由排序后的列表序号决定（`idx + 1`）。

- 导出目录优先级：`--out` > 已记住的导出目录（`~/Library/Application Support/Platen/settings.json`，可用 `PLATEN_CONFIG_DIR` 隔离）> 跟随当前项目（`<当前文件夹>/Platen Exports`）。检查器底部“选择目录…”与“跟随项目”即时保存，“打开”在访达中打开导出目录；打开单张 JPEG 时“跟随项目”指向该文件所在目录下的 `Platen Exports`。选择目录后若焦点原在输入框，对话框关闭会归还主画布焦点。
- 打开路径：选择器、拖拽和命令行位置参数统一走 `paths::expand_paths`——文件夹内列出一层 JPEG（自然排序），单文件校验扩展名，规范化去重；所有输入（文件夹算它自己，文件算其所在目录）的最深公共目录作为“当前项目”，空文件夹也显示它自己的路径。空结果 / 非 JPEG / 不存在的路径给出中文提示且不破坏已载入的照片。
- 文本输入：检查器“作品名”“署名账号”使用 gpui-kit Input；聚焦时根元素切到 `PlatenInput` key context，单字母 / 数字快捷键让位给输入，`Esc` 或回车退出输入焦点；查看器打开时切到 `PlatenViewer`。
- 预览按序号丢弃过期结果：快速连按 `←/→` 时只有最后一次选择的预览会落地；缩略图由 4 个 worker 共享队列生成。切换时同步刷新乐观首帧，最终 2000 px 预览 180 ms 淡入。

### CLI 示例

```bash
# 查看 EXIF / MakerNote / ICC
./target/release/platen inspect test/_FSH0158.jpg --json

# 2000 px sRGB 预览（与导出同一版式引擎）
./target/release/platen preview test/_FSH0158.jpg -o exports/preview.jpg --surface paper --style colophon --plate 2

# 带作品名与右下角署名的预览（上列参数同样适用于 render / batch / verify）
./target/release/platen preview test/_FSH0158.jpg -o exports/titled.jpg --surface paper --style colophon --plate 2 \
  --title "Autumn Light" --social github --handle fish2lab --sig-tone auto

# 单张全分辨率导出
./target/release/platen render test/_FSH0158.jpg -o exports/frame.jpg --surface darkroom --style museum --plate 2 --json

# 批量导出（目录或文件；--all-surfaces / --all-styles 可展开 3×3）
./target/release/platen batch test -o exports/batch --surface darkroom --style colophon --jobs 6 --manifest exports/batch.json

# 校验 ICC 字节、EXIF、额外元数据段与照片区域 PSNR
./target/release/platen verify test/_FSH0158.jpg exports/frame.jpg --surface darkroom --style museum --plate 2 --pixels

# 性能基准
./target/release/platen bench test --jobs 6 --out-dir /tmp/platen_bench --json
```

说明：`batch` 按自然文件顺序编版号（与 App 胶片条一致），`--plate N` 指定第一张的版号；manifest 的每条输出记录了实际 `plate`，`verify` 批量输出时以它为准。文件名为 `<stem>__<surface>__<style>[-plain].jpg`，大小写不敏感冲突时追加 `-2`、`-3`…。`preview` / `render` / `batch` / `verify` 共用内容参数：`--title <标题>`、`--social x|bilibili|github|qq|instagram|weibo|youtube`、`--handle <账号>`、`--sig-tone auto|black|white`；`verify` 用同一组参数复算期望画布与像素。`--quality` 限制 1..=100，`preview --width` 限制 2..=32768，`--jobs` 限制 1..=64。

### 灯箱

```bash
# 每张按形状取默认画幅，--format 逐张指定；--verify 回读成片，逐张与源照片比对
./target/release/platen lightbox test -o exports/lightbox.jpg --format DSCF0181.JPG=4x5 --format _FSH0187.jpg=66 --verify
```

多张照片铺在一张背光灯箱上，全部用同一把毫米尺：135 = 24×36、645 = 56×42、66 = 56×56、67 = 56×69、69 = 56×84、4×5 = 94×119，所以 4×5 的画面约是 135 的 13 倍大，不会排成等大缩略图。默认按形状选画幅并保留完整画面（135 只有 24×36 一种片窗，不是 3:2 的会裁；约 2:1 以上按 XPan 式全景沿片长展开）；指定画幅则按该片窗裁切，用 macOS Vision 找人脸与主体来放置裁切框。默认 16:9、7680 px 宽（`--aspect`、`--width`）。成片统一转 sRGB，不带任何一张的 EXIF。App 中按 `L` 进入，点底片选中，在检查器里换画幅；画幅选择只在本次打开期间有效。

### 打包

```bash
./scripts/make_icon.sh            # 生成 assets/AppIcon-1024.png 与 assets/AppIcon.icns
./scripts/bundle.sh               # 构建 dist/Platen.app 并做 ad-hoc 签名（SKIP_BUILD=1 可复用现有 release 二进制）
./scripts/smoke_test.sh           # 端到端 CLI 冒烟（默认 debug 二进制，可 PLATEN_BIN=./target/release/platen）
./scripts/check.sh                # clippy -D warnings + 全部测试 + release 冒烟
```

`dist/Platen.app` 包含 `Contents/MacOS/Platen`、`Contents/Resources/AppIcon.icns`、`Info.plist`（Bundle ID `studio.platen.app`，最低 macOS 13.0）与 ad-hoc 签名（`codesign --verify --deep --strict` 通过）。

## 实测性能（真实数据）

测试环境：Apple M5 Pro（18 核），24 GB 内存，macOS 27.2，`rustc 1.99.1`，release profile（`lto = "thin"`、`codegen-units = 1`、`strip`）。样本为 `test/` 下 11 张真实 JPEG（含 100MP GFX 100S 照片、Adobe RGB / 无 ICC 样本），输出到 `/tmp`。标注 n 的为重复次数；未标注的是单次运行。

### 单张 100MP 导出

`_FSH0158.jpg`（11648×8736，sRGB，q96，paper / colophon，plate 2）→ 输出 13608×11262（153.3 MP，24.2 MB），n=3：

| 阶段 | decode（直接进画布） | compose | encode | assemble | write | 总计 | 峰值 RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 耗时 (ms) | 278–280 | 14–17 | 340–344 | 2 | 3 | **640–650** | **597 MB** |

与重构前（`237da35`）同机交替运行 n=3：峰值 RSS 887 → 597 MB（−33%），耗时 0.67 → 0.65 s（持平）；Adobe RGB 的 `_FSH0077` 852 → 571 MB，sRGB 的 `A.jpg` 852 → 582 MB。输出像素与重构前逐字节相同（只有 EXIF 缩略图换成装裱后的版本）。

### 批量导出 11 张（总输出 276.6 MB）

| workers | 1 | 2 | 4 | 6（默认） | 8 |
| --- | ---: | ---: | ---: | ---: | ---: |
| wall time (s) | 5.93 | 3.16 | 1.76–2.44（n=4） | **1.50–2.17**（n=7） | 2.19 |
| 峰值 RSS (MB) | 1199 | 1959 | 2471–3629 | **3442–4608** | 4664 |

6 workers 比 4 workers 快约 15–25%，多占约 1 GB；8 workers 不再变快。CLI 与 App 默认 `clamp(可用核数, 2, 6)`。重构前后交替 n=2：wall 持平（1.98–2.36 s vs 2.03–2.17 s），峰值 RSS 4546–4608 → 4099–4123 MB。峰值 RSS 取决于几张 100MP 同时处于编码阶段，跑次之间波动较大。

### 导入、缩略图与实时预览（100MP 最大样本）

| 项目 | 实测 |
| --- | ---: |
| 头部导入（11 张，仅 EXIF/ICC/尺寸） | 0.84–1.12 ms（约 0.08–0.10 ms / 张） |
| 缩略图（11 张，256 px）：1 / 6 workers | 1682 ms / 432 ms |
| 预览 base 解码（DCT 缩放 2400 px，sRGB） | 232–286 ms 平均（3 次） |
| 预览合成（2000 px，3 底纸 × 3 版式） | 13.1–14.7 ms 平均 / 23–26 ms 最大 |
| App 内「导出全部」11 张（**debug** driver 构建，6 workers） | 1.86 s，批次峰值 4004 MB；整个 App 进程峰值 4.2 GB（`/usr/bin/time -l`） |

### 色彩与元数据实测

- release 批量导出 11 张后逐张执行 `verify --pixels`（版号取自 manifest）：11/11 PASS，PSNR **45.92–50.23 dB**（阈值 36 dB），底纸颜色采样在 ±4 内；`extra_metadata_segments` 确认每张原样保留 2 段（`DSCF0181` 为 4 段）。Adobe RGB 样本 `_FSH0077` / `A 2` 的 ICC（560 B）字节一致；`DSCF0181.JPG` 无 ICC 输入 → 输出无 ICC，且保留 PROVIA MakerNote。
- Display P3 合成样本（`_FSH0158` 缩到 3000 px 后用 magick 嵌入系统 `Display P3.icc`；paper / colophon）：ICC 536 B 字节一致，输出 3506×2902，PSNR 50.78 dB，底纸采样 (247,246,241)。
- EXIF 缩略图：11/11 为 `replaced`；ImageIO `CreateThumbnailFromImageIfAbsent` 返回的缩略图比例与画布一致（`_FSH0158` 160×132，65:24 全景 `_FSH0261` 160×87——该图源缩略图只有 1080 B，APP1 随之增长）。
- `exiftool -validate`：输出的 warning 与源文件逐条一致（`_FSH0158`、`_FSH0261` 两侧均 7 Warnings）；`DSCF0181` 两侧均为 OK。
- 合成样本：Adobe APP14 RGB 源图导出后 ImageIO 解码颜色正确（APP14 被丢弃，否则 ImageIO 会按 APP14 解释 YCbCr 码流）；带 MPF 的源图输出无 MPF；灰度 ICC 源图输出嵌入 sRGB 并通过 `verify --pixels`；CMYK 源图报 `CMYK JPEGs are not supported`。
- 旋转源图（Orientation 2–8）：导出按显示方向旋转像素并归一化 Orientation，画布尺寸按显示方向计算，`verify --pixels` 通过；8 种方向的步长映射与参考实现逐像素比对（`acceptance.rs`）。

## 测试与校验

```bash
# 32 个集成测试：11 核心单元 + 2 真实照片 + 6 回归 + 13 验收（约 3 s）
cargo test -p platen-core --tests

# App 的 18 个单测（查看器几何、设置逐字段容错与往返、路径展开与项目目录、启动参数、全局快捷键覆盖三种上下文）
cargo test -p platen-app

# 全量门禁：clippy -D warnings + 全部测试 + release 冒烟
./scripts/check.sh

# 端到端 CLI 冒烟：inspect / preview / render / batch / verify --pixels / JPEG 结构
PLATEN_BIN=./target/release/platen ./scripts/smoke_test.sh
```

- `crates/platen-core/tests/core_units.rs`：JPEG 容器解析/组包往返与畸形输入、EXIF 原地补丁不变量、格式化辅助、版式不变量（4 画幅 × 3 底纸 × 3 版式 × 细线/题注开关）、标题/署名布局边界与色调、七平台图标 mask、占位预览、批处理命名去重、verify 正负向检测、预览管线。
- `crates/platen-core/tests/real_photos.rs`：真实 `test/` 照片头部校验与全分辨率渲染 + `verify --pixels`（`test/` 不存在时自动跳过）。
- `crates/platen-core/tests/regressions.rs`：畸形 ICC 标签不 panic、旋转源图导出/校验、无尺寸标签 EXIF、XMP/IPTC/FlashPix/COM 原样保留、批处理连续编号、取消的批处理不写出任何文件。
- `crates/platen-core/tests/acceptance.rs`：本轮验收发现的 13 类缺陷各一个回归测试（APP14/MPF 丢弃、COM 不叠加、灰度 ICC→sRGB、CMYK 拒绝、比色法 sRGB 判定、拒绝覆盖源文件、原子写入无残留、极端全景、细线间距与分辨率无关、EXIF 缩略图两种槽位、1 MiB 头部恰好切在段边界、8 种方向步长、样式标签不与题注快捷键冲突）；关键修复用变异测试确认（把实现改回旧行为，15 个变异全部被测试抓住）。
- `scripts/smoke_test.sh`：7 个步骤（release 版约 8 s），输出逐步 PASS/FAIL 与耗时表。
- App 交互通过 `gpui-kit` driver 模式（`--features driver`，`GPUI_KIT_DRIVER=stdin`）实测：点击缩略图、`1/2/3`、`B`、`H/C`、`Tab/Esc`、`←/→` 首尾环绕、胶片条滚动、窗口 resize（1180×760 / 1600×1000）、导出当前与导出全部（进度与完成文案）、乐观首帧（切图立即出现新底纸与低清照片，最终图淡入）、标题/署名输入与平台/色调选择、输入聚焦时快捷键屏蔽与 Esc 归还焦点、单张 JPEG 模式、固定导出目录记忆与“跟随项目”切换、双击/Space 打开原图查看器、25/50/100/200% 缩放、滚轮与拖动平移、查看器内切图与关闭。第三轮（`GPUI_KIT_DRIVER=socket:…`）另测：逐张作品名（导出全部后用 `verify --pixels` 正向逐张核对、反向给无标题照片套标题必 FAIL）、偏好 / 署名 / 作品名跨重启恢复（含输入中直接 `⌘Q`）、批量导出中 `⌘.` 取消与“在访达中显示”、CMYK 文件载入即跳过并 toast、空文件夹提示显示真实路径、`↑/↓` 切图、最小窗口 980×640 与专注模式。
- 独立代码审查与 QA 记录见 [docs/CODE_REVIEW.md](docs/CODE_REVIEW.md)（含基线问题清单与修复状态）；人工验收清单见 [docs/QA_CHECKLIST.md](docs/QA_CHECKLIST.md)。

## 仓库结构

```text
crates/
  platen-core/    图像/EXIF/ICC/版式/字体/渲染/预览/批量/校验引擎（含 signature_icon 单色平台标）
    tests/        core_units.rs · real_photos.rs · regressions.rs · acceptance.rs
  platen-cli/     platen 二进制：inspect / preview / render / batch / verify / bench
  platen-app/     platen-app 二进制：GPUI 桌面应用（main.rs · app/{library,preview,export,viewer_mode,chrome,inspector}.rs · paths.rs · settings.rs · widgets.rs · viewer.rs · theme.rs）
vendor/           gpui 0.3.0 最小兼容补丁（gpui / gpui-macros / gpui-pre-macros）
assets/           图标 SVG、1024 PNG 与 AppIcon.icns
scripts/          bundle.sh · make_icon.sh · smoke_test.sh · check.sh
docs/             ARCHITECTURE.md · QA_CHECKLIST.md · CODE_REVIEW.md · screenshots/
test/             本地私有测试照片（已 gitignore）
```

更多文档：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)（数据管线、版式数学、ICC 与 EXIF 策略、预览解耦、批量导出、App 状态模型、vendored 补丁）、[docs/QA_CHECKLIST.md](docs/QA_CHECKLIST.md)、[docs/CODE_REVIEW.md](docs/CODE_REVIEW.md)。

## 已知限制

- 输入仅支持 8 位 RGB / 灰度 JPEG（`jpg/jpeg/jpe`）；CMYK、12 位、无损 JPEG 明确拒绝；不读取 HEIC / PNG / TIFF，也不支持 RAW 直接解码（先用 Capture One 导出 JPEG）。
- 无项目文件：跨启动记住的是导出目录、装裱选择、署名、按照片路径索引的作品名与上次打开的输入（`settings.json`）；照片改名或移动后其作品名不会跟随。批量取消只跳过尚未开始的照片，已在渲染的几张（最多与 worker 数相同）会照常写完。原图查看器 100% / 200% 会按需解码全分辨率（长边封顶 12000 px 以适配 GPU 纹理与内存），查看 100 MP 图时内存占用明显高于装裱预览。
- 单张导出的 JPEG 编码是单线程的（约 0.34 s / 100MP，占单张耗时一半）；批量靠多 worker 并行，不受影响。
- 仅 ad-hoc 签名，未做 Apple Developer ID 签名与公证。
- 为兼容 Rust 1.99 保留了 `vendor/` 下三个 GPUI crate 的补丁。
- 测试照片 `test/` 与导出 `exports/` 不纳入版本库（见 `.gitignore`）。

## 许可

MIT（见 [LICENSE](LICENSE)）。
