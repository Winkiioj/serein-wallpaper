# 霁光 · Serein

轻量的 Windows 桌面壁纸播放器。使用 Rust 和 CPUI，支持静态图片、静音视频、常见 2D Scene 和离线 Web 壁纸。可在应用内浏览 Steam 创意工坊、预览原资源并应用到桌面。日常播放可独立于 Wallpaper Engine 运行。

[下载 Windows 便携版](https://github.com/Winkiioj/serein-wallpaper/releases) · [实测与方法](docs/benchmarks.md) · [反馈问题](https://github.com/Winkiioj/serein-wallpaper/issues)

## 开始使用

1. 在 Releases 下载 `Serein-windows-x64.zip`，完整解压到可写目录后运行 `Serein.exe`。适用于 Windows 11 x64，Web 壁纸需要系统 WebView2 Runtime。
2. 在「壁纸库」选一个内置示例，或导入图片、视频、`project.json` 及项目文件夹。点击封面打开独立预览，再应用壁纸。
3. 在「Steam 工坊 → 在线工坊」可用关键词、作品 ID 或工坊链接搜索。公开浏览无需登录。下载使用拥有 Wallpaper Engine 的 Steam 账号，可通过 Steam 手机应用扫码授权。订阅与取消订阅在预览的「Steam 管理」里。
4. 关闭主面板后可从托盘继续控制壁纸。开机自启动可在设置中开启。设置支持主题、帧率档、分辨率档和桌面遮挡暂停。

ZIP 旁有 `SHA256SUMS.txt`。在解压前可用 PowerShell 执行 `Get-FileHash .\Serein-windows-x64.zip -Algorithm SHA256` 并核对哈希。当前公测包没有代码签名，从官方 Releases 获取便携包。

## 播放与兼容范围

| 类型 | 当前支持 |
| --- | --- |
| 图片 | JPG、JPEG、PNG、BMP，由 Windows 设置桌面壁纸 |
| 视频 | Windows Media Foundation 静音循环。H.264 MP4 优先，其他容器与编码取决于系统解码器 |
| Scene | 常见 2D 图层、图集、遮罩、部分粒子和光影效果，以及内嵌视频和文字叠加。复杂 3D、自定义着色器、骨骼和 SceneScript 仍有兼容缺口 |
| Web | 通过系统 WebView2 播放本地 HTML、Canvas、WebGL 和媒体。远程素材请求受限，音频静音。请在预览中确认可信来源后运行网页脚本 |

扩展模式中，每块显示器独立铺放壁纸，并可在完全遮挡时独立暂停。复制模式中，两块物理屏幕共享同一个 Windows 桌面源。输出比例不同时可能由 Windows、显卡或显示器加黑边。霁光会在设置中显示检测到的比例差异。希望副屏铺满时，可在 Windows 显示设置中选择与目标屏同宽高比的复制分辨率，也可切换到扩展模式保留各屏原生比例。[Windows 的显示缩放说明](https://learn.microsoft.com/en-us/windows-hardware/drivers/display/scaling-the-desktop-image)

当前发行版面向社区测试。适合日常更换静态、视频和已兼容的动态壁纸。完整的场景编辑、脚本运行和音频响应超出了当前播放范围。可在 Issues 中提交项目 ID、壁纸类型和复现步骤，帮助改进兼容性。

## 独立库和缓存

| 路径 | 内容 |
| --- | --- |
| `data/workshop/library` | 下载的原资源。「下载预览」和「下载并应用」共用这一份。预览中的「移除下载」把项目送入 Windows 回收站 |
| `data/workshop/previews` | 工坊封面，按约 96 MiB 整理。可在「设置 → 存储管理」里查看与清理 |
| `data/workshop/catalog` | 公开目录的短期缓存。浏览时先显示已有结果，并在后台更新 |
| `data/workshop/session.dpapi` | 使用 Windows 当前用户 DPAPI 保护的 Steam 登录资料，请保留在本机 |
| `data/video`、`data/webview` | 分辨率档生成的视频缓存、内嵌视频缓存及 WebView2 使用的数据 |

「收藏」支持未下载的工坊候选和本地常用壁纸。「本机项目」可查看下载并添加项目目录。Steam 客户端的工坊目录和霁光独立库分别管理，已有订阅可用 `tools/backup-workshop.ps1` 逐文件校验后复制到独立库。

## 从源码构建

使用 Windows 11 x64 和 PowerShell。在仓库根目录运行以下命令。首次构建需要联网，Rust、MinGW、.NET SDK 和依赖缓存均放在 `.local`，中间产物位于 `target`。

```powershell
.\build.ps1 -Task Check
.\build.ps1 -Task Test
.\build.ps1 -Task Build
```

构建生成 `dist/Serein.exe`、Windows 便携包和 SHA-256 校验清单。依赖准备好后可加 `-Offline`。测试、兼容报告和贡献流程见 [贡献指南](CONTRIBUTING.md)。

## 许可证与致谢

霁光原创 Rust 程序、文档和示例资源采用 [MIT 许可证](LICENSE)。独立的 Steam 工坊组件基于 DepotDownloader，适用 [GPL-2.0](tools/steam/LICENSE)。便携包包含该组件的对应源码和第三方声明。项目设计参考 [Lumedesktop](https://github.com/HloongDev/Lumedesktop)，更多致谢和组件来源见 [NOTICE](NOTICE.md)。
