# 极简便签 · 液态玻璃版 2.7.2

Windows 10 / 11 x64 置顶便签。用 Rust、Win32 和 `liquid-glass-rs` 绘制桌面玻璃，支持深浅色、键盘编辑和托盘常驻。

[下载 2.7.2 与离线材质展示](https://github.com/et4f/tiny-notes/releases/tag/glass-v2.7.2) · [使用说明](使用说明.txt) · [渲染库](https://github.com/et4f/liquid-glass-rs)

本版代码和文档由 AI 生成。应用内嵌 OPPO Sans 4.0，随附[字体许可](fonts/OPPO%20Sans%204.0%20License%20Notice.txt)。程序使用本地桌面捕获以合成玻璃，支持切换纯色。

<img src="docs/light.png" width="330" alt="浅色便签列表"> <img src="docs/dark.png" width="330" alt="深色便签列表">

## 四个滑块

点右上角「…」或右键打开菜单。拖动圆钮实时预览，点轨道直接定位。松手保存并保持菜单打开，拖动时按 Esc 取消。

| 参数 | 范围 | 左右方向键 | 默认值 |
| --- | --- | --- | --- |
| 透明度 | 0%–100%，向右更通透 | 1% | 50% |
| 磨砂度 | 0%–100%，向右更模糊 | 1% | 50% |
| 字重 | 细、常规、中等、半粗、粗 | 100 | 500 |
| 字号 | 11–20，向右增大 | 1 | 17 |

新安装时，便签正文默认使用 17 号、中等字重。升级保留已保存的字号和字重。输入框跟随正文调整，字号保持在 16–20，字重保持在 500–600。已完成条目与待办等大，字重最高为 500。窄窗口会自动精简日期格式，必要时分两行显示。

上下键选中滑块，Home 和 End 跳到两端。字号和字重变化时列表立即重新折行。Ctrl+滚轮仍可调字号。2.7.0 的五档玻璃参数自动对应到 0%、25%、50%、75%、100%。纯色与高对比度下保留玻璃设置。

<img src="docs/menu.png" width="330" alt="浅色四滑块"> <img src="docs/menu-dark.png" width="330" alt="深色四滑块">

## 体验玻璃

先在通知区右键退出旧版，再解压并启动包中的 EXE。本地构建未签名。经典版与玻璃版共用单实例锁、便签和 `%APPDATA%\极简便签` 配置。切换版本前请提交草稿并备份数据目录。

把便签移到有色带的壁纸上，点右上角「…」，切换「通透」和「加深」。把磨砂度调到 0%可以单看折射。遇到文字密集的桌面，调高磨砂度或降低透明度。拖动右下角时整窗暂时磨砂，松手后重新折行。

按 `Ctrl+N` 新建，回车提交，`Shift+Enter` 换行。用上下方向键选择，空格切换完成，`F2` 编辑，`Delete` 删除，`Ctrl+Z` 撤销最近一次删除。`Ctrl+滚轮` 调节列表字号。

## 渲染路径

- [背景捕获与缓存](src/glass.rs) 使用 `liquidglass-backdrop` 获取桌面镜像，按协商格式读取 sRGB 或线性 FP16 输入。窗口输出仍为 SDR，超出范围的高光会截白。高对比度或捕获不可用时使用纯色。桌面画面只在本机内存中合成，启用捕获排除时便签可能不会出现在截图中。
- [分层材质](src/glass/optics.rs) 用 `liquidglass-d3d11` 分批绘制。外壳和按钮保留清晰折射，列表、编辑框和菜单使用更柔和的背景。用 `liquidglass-core` 的圆角距离和法线计算倒角亮度，使文字区域的底色不盖住边缘高光。
- [内容绘制](src/paint.rs) 在玻璃合成后绘制文字与图标。背景、位置、几何和外观都不变时复用材质缓存。[整窗磨砂](src/glass/frost.rs) 负责拉伸预览。

## 构建与验证

Windows x64、Rust stable MSVC、Visual Studio C++ Build Tools 和 Windows SDK。将两个仓库克隆到同一父目录，下列命令固定到发布时验证的渲染库版本。

```powershell
git clone --branch glass-v2.7.2 https://github.com/et4f/tiny-notes.git
git clone https://github.com/et4f/liquid-glass-rs.git
git -C liquid-glass-rs checkout --detach b09e37b7a3c04d92af75514ce17f513c156c00c3
cd tiny-notes/glass
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --test-threads=1
cargo build --locked --release
```

输出为 `target/release/tiny-notes-lg.exe`。首次构建需要下载 Rust 依赖。

## 重建展示页

展示页嵌入 162 张由应用渲染器导出的画面，使用相同的虚构便签和测试背景。「字体」提供浅深两种外观下各 50 组真实排版预览。调节玻璃强度时，页面在相邻的透明度和磨砂度样本间插值。应用会根据实际桌面重新渲染。重建需要 Python 3 和 Pillow，在 `tiny-notes/glass` 目录使用 PowerShell 运行下列命令。旧版两张对照图在 `docs` 目录中。

```powershell
$dir = New-Item -ItemType Directory -Path (Join-Path $env:TEMP ([guid]::NewGuid().ToString()))
$env:TINYNOTS_SAMPLE_DIR = $dir.FullName
$env:TINYNOTS_SHOT_DIR = $dir.FullName
$env:TINYNOTS_GLASS_PREVIEW = "1"
Copy-Item -LiteralPath tools/sample-notes.txt -Destination (Join-Path $dir.FullName "notes.txt")
Copy-Item -Path docs/*_before.png -Destination $dir.FullName
cargo test --locked export_scenes -- --test-threads=1
python tools/build_showcase.py $dir.FullName (Join-Path $dir.FullName "材质展示.html") --decode
```

## 许可

应用代码遵循 [MIT](LICENSE)。`liquid-glass-rs` 使用 MIT OR Apache-2.0。OPPO Sans 按随附的字体许可分发。
