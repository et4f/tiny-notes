# 极简便签 · Tiny Notes

Windows 桌面置顶待办清单。选择经典版或液态玻璃版，便签与备份保存在本机。

| Windows x64 | 适合的用法 | 下载和源码 |
| --- | --- | --- |
| **液态玻璃版 2.7.2** | 桌面折射、浅深色、四滑块调节玻璃与字体、正文编辑 | [下载玻璃版](https://github.com/et4f/tiny-notes/releases/tag/glass-v2.7.2) · [使用和构建](glass/) |
| **经典版 1.2.3** | 黑白灰界面，点击整行切换完成状态 | [下载经典版](https://github.com/et4f/tiny-notes/releases/tag/v1.2.3) · [使用说明](packaging/使用说明.txt) |

两个版本共用本地数据和单实例锁。切换前请提交草稿、备份 `%APPDATA%\极简便签`，再从托盘退出正在运行的版本。两个发行包均未签名。

## 液态玻璃版

<p>
  <img src="glass/docs/light.png" width="330" alt="玻璃版浅色界面">
  <img src="glass/docs/menu-dark.png" width="330" alt="深色菜单中的四项滑块">
</p>

玻璃版采用 AI 生成的 Rust 代码，基于 [liquid-glass-rs](https://github.com/et4f/liquid-glass-rs) 渲染。窗口从本机桌面采样。点正文可编辑，悬停时右侧出现完成和删除按钮。解压分享包，打开「材质展示.html」可离线试用字重、字号和玻璃预览。示例图使用虚构便签和固定背景。

## 经典版

以下操作和根目录构建命令适用于经典版。玻璃版的使用说明和编译步骤见 [glass/README.md](glass/README.md)。

<p>
  <img src="docs/quick-add.gif" width="360" alt="点击加号，输入多行待办并保存的演示">
  <img src="docs/context-menu.png" width="360" alt="右键菜单提供隐藏到托盘和退出选项">
</p>

## 开始使用

1. 在 [经典版发布页](https://github.com/et4f/tiny-notes/releases/tag/v1.2.3) 下载文件名以 `windows-x64-unsigned.zip` 结尾的压缩包。适用于 Windows 10 和 11 的 x64 版本。
2. 将压缩包解压到独立文件夹。首次使用直接双击其中的 `.exe` 文件。升级时先在旧版中提交草稿，再右键选择「退出」。
3. 点击右上角的加号，或在便签窗口中按 `Ctrl + N` 新建。按 `Enter` 保存，按 `Ctrl + Enter` 换行。

当前发布包**未签名**。可用下方命令计算压缩包的 SHA-256，与同一版本附带的校验文件核对。请勿安装来源不明的证书或关闭系统安全防护。

```powershell
Get-FileHash -Algorithm SHA256 .\tiny-notes-1.2.3-windows-x64-unsigned.zip
```


## 操作

| 操作 | 方法 |
| --- | --- |
| 新建 | 点击右上角或空白页的加号，或在主窗口按 Ctrl + N |
| 添加、换行 | Enter 或点击上箭头添加，提交后可继续输入。Ctrl + Enter 换行 |
| 完成、取消完成 | 点击整行。取消完成后回到待办组末尾 |
| 排序 | 按住待办上下拖动。完成组按时间倒序，点击组标题展开或收起其余条目 |
| 删除、撤销 | 悬停后点击右侧 ×，6 秒内可撤销最近一条 |
| 浏览 | 滚轮滚动，PageUp / PageDown 跳到首尾，Ctrl + 滚轮调整正文字号，范围 11–20 |
| 移动、缩放 | 拖动空白区域移动，拖动右下角调整大小 |
| 窗口菜单 | 右键点击标题栏、便签或空白处可打开菜单，选择隐藏到托盘或退出 |
| 收起 | 编辑时按 Esc、点右侧 × 或点击列表收起输入框。浏览时按 Esc 或 Alt + F4 隐藏到托盘 |
| 托盘 | 单击图标显示便签，右键可显示、隐藏或退出。窗口不占用任务栏按钮。托盘不可用时保留窗口并自动重试 |

系统托盘图标可能位于右下角的隐藏图标区。资源管理器重启时，便签会重新注册托盘图标。若显示“正在连接托盘”，程序每 2 秒重试，恢复后可再次收起。双击程序也可唤回已隐藏的便签。

顶部工具栏在点击后展开，鼠标悬停不会触发。单行输入时列表位置保持不变，自动折行或手动换行时最多展开到五行，之后在输入框内滚动。切换到其他程序时，空输入框会收起。

收起时保留草稿，点加号可接着写。编辑时点击列表，第一次只收起输入框，避免误改便签。草稿只保留到进程退出，重要内容请按回车提交。

<details>
<summary>更多界面预览</summary>

<img src="docs/preview.png" width="300" alt="待办列表">
<img src="docs/empty-state.png" width="300" alt="空列表">
<img src="docs/input-demo.png" width="300" alt="新建便签">
<img src="docs/input-multiline.png" width="300" alt="多行输入">
<img src="docs/delete-toast.png" width="300" alt="删除后的撤销提示">

</details>

## 视觉与字体

界面使用黑白灰配色，支持中文输入法。应用用 Rust 编写，通过 windows-sys 调用 Win32、GDI、GDI+ 和 DWM。
应用自绘文本、输入框、应用菜单与托盘菜单项统一使用内嵌 OPPO Sans 4.0。标题和待办采用粗体，已完成使用常规字重与删除线。自绘区域使用灰度抗锯齿。系统菜单外框、文字选区、输入法候选窗和系统提示等外观仍由 Windows 管理。示例图片由同一绘制代码导出，不含系统圆角和原生输入光标。

OPPO Sans Fonts © 2024 Guangdong OPPO Mobile Telecommunications Corp., Ltd. 未修改的字体文件及许可文本随项目提供，详见 [字体授权](fonts/OPPO%20Sans%204.0%20License%20Notice.txt)。

## 数据与备份

- 默认目录为 `%APPDATA%\极简便签\`。便签保存在 `notes.txt`，窗口位置、尺寸和字号保存在 `window.txt`。支持旧版四字段窗口配置。
- 每次内容变化后立即保存。临时文件与目标文件同目录，写完后再替换。没有变化时隐藏或退出不会覆盖上一版备份。
- `notes.bak` 保存上一版非空内容。首次启动时按日期保存 `backups\notes-YYYY-MM-DD.txt`。主文件缺失时优先恢复本地备份，再尝试程序目录中的 `notes.txt` 和 `notes-backup.txt`。
- 程序目录可写时会更新 `notes-backup.txt`。如果主目录创建失败，程序使用可执行文件所在目录。主文件暂时无法写入时，程序每 10 秒自动重试，并在程序目录尝试写入 `notes-pending.txt`。该文件包含最新列表和原始内容，不要手动合并或对外分享。
- “已存副本”表示已写入待同步文件。请从同一目录重新打开新版，主文件未被另外修改时会恢复副本并重试，成功后显示待办数量。“保存失败”表示两处都未写入最新改动，请先不要退出，检查磁盘空间及目录权限。“副本待清理”表示已撤销改动，但旧副本还不能删除。
- 分享软件时请排除便签、备份、窗口状态、证书和日志。

## 数据格式

`notes.txt` 每行一条，制表符分隔：

```text
[x]	2026-11-19 17:18:03	2026-11-19 17:20:41	已经完成的事项
[ ]	2026-11-19 17:18:03		还没完成的事项（可以包含\n换行）
```

第二列是填写时间、第三列是完成时间，精确到秒；未完成时第三列留空。旧格式没有秒的条目会自动按 `:00` 读取。正文里的换行写成 `\n`。可以直接用文本编辑器修改，重启后生效。


## 编译与验证

在安装了 Windows SDK 和 MSVC 构建工具的 Windows x64 环境中使用 Rust stable。

```powershell
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

生成 `target\release\tiny-notes.exe`。

### 模块

| 路径 | 职责 |
| --- | --- |
| src/main.rs、src/wndproc.rs | 程序入口、单实例、原生窗口和事件分发 |
| src/app.rs | 便签变更、撤销、排序、资源释放和保存 |
| src/layout.rs | 缓存折行、高度、日期和划线宽度，按累计偏移二分查找可见行，统一命中测试与绘制位置 |
| src/model.rs、src/storage.rs | 兼容旧文本格式、中文折行、原子替换与备份恢复 |
| src/paint.rs、src/gfx.rs、src/theme.rs | 界面、字体、灰度配色与对比度测试 |
| src/motion.rs、src/input.rs、src/tray.rs | 动画、原生输入和托盘 |
| src/debug.rs | 从指定的样例数据导出多个界面状态 |
| examples/icon.rs、build.rs | 生成灰度图标、嵌入版本信息和图标资源 |

新增和切换完成仅测量变动行，拖动与删除复用剩余行的测量值。宽度或字号变化时重新排版。移动条目仍需调整后续行偏移，保存时仍需序列化整份文本。

### 截图回归

设置 `TINYNOTS_SAMPLE_DIR` 为独立样例目录，内含样例 notes.txt，再将 `TINYNOTS_SHOT_DIR` 指向已创建的输出目录。执行 `cargo test --locked -- --test-threads=1`。导出涵盖输入、菜单、悬停、删除提示、空状态、窄窗口和大字号。

## 许可

应用代码采用 [MIT 许可](LICENSE)。内嵌的 OPPO Sans 4.0 适用独立的[字体许可](fonts/OPPO%20Sans%204.0%20License%20Notice.txt)，请随软件保留完整的版权声明和许可文本。
