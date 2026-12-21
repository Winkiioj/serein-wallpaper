# 霁光 Serein

本项目原创 Rust 程序、自制示例和文档由根目录的 `LICENSE` 授权。第三方库及 `tools/steam` 工坊组件使用各自的许可证。

在线工坊使用独立的下载组件。它基于 [SteamRE/DepotDownloader 3.4.0](https://github.com/SteamRE/DepotDownloader/releases/tag/DepotDownloader_3.4.0) 和 [SteamKit2](https://github.com/SteamRE/SteamKit)，通过 Steam 公开目录查询及受账号授权的工坊内容下载接口工作。改动包括独立命令入口、扫码图案和进度事件、公开搜索、封面缓存、下载路径检查与 [Windows 当前用户凭据保护](https://learn.microsoft.com/en-us/dotnet/api/system.security.cryptography.dataprotectionscope)。未使用 Steam 网页 Cookie。

组件按 GPL-2.0 随包提供，详见 `steam/LICENSE`。修改后的完整组件源码、项目文件及依赖锁定清单位于 `steam/source.zip`，可解压后使用 .NET SDK 10.0.405 执行 `dotnet publish Workshop.csproj -c Release`。霁光源码工作区以 `tools/steam/build.ps1` 生成对应代码。SteamKit2、.NET、QRCoder、protobuf-net 等的许可与声明见 `steam/notices.txt`、`steam/LICENSE.txt` 和 `steam/ThirdPartyNotices.txt`。

霁光是独立的 Windows 壁纸工具。桌面层和系统壁纸的方案参考了 [Lumedesktop](https://github.com/HloongDev/Lumedesktop) 的公开设计，参考版本为 `a0435a714804e553391f0d1aa25cfaed06e42820`。未将其播放器、源码、标识或图标打入本程序。

控制面板使用 [CPUI](https://github.com/DEEIX-AI/cpui)，系统接口使用 [windows-rs](https://github.com/microsoft/windows-rs)。Web 宿主通过 [webview2-com](https://docs.rs/crate/webview2-com/0.39.1) 访问系统运行时。发布包内的 WebView2Loader.dll 与 [Microsoft.Web.WebView2 1.0.3800.47](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47) 的 x64 加载器一致。构建脚本将加载器的 LICENSE、NOTICE 和锁定依赖的声明汇入 THIRD-PARTY.txt。

场景解析和着色器由本项目实现。格式调研参考 [PKGV 与 TEX 格式笔记](https://github.com/shlTou/we-tex-extract/blob/main/docs/FORMAT.md)、[精灵序列记录](https://github.com/manndevani/LiveWallpaper/blob/main/docs/FINDINGS.md) 和 [粒子字段说明](https://deepwiki.com/Almamu/linux-wallpaperengine/6.2-particle-systems)。网页兼容层参考 [Wallpaper Engine 属性回调说明](https://docs.wallpaperengine.io/en/web/api/propertylistener.html)，资源拦截参考 [WebView2 请求接口](https://learn.microsoft.com/en-us/microsoft-edge/webview2/how-to/webresourcerequested) 和 [宿主安全建议](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/security)。

「暮色浮光」「潮汐青屿」「星环漫游」均为自制示例，相关生成源码在 `tools/lake.rs`、`tools/skies.rs` 和 `assets/orbit/stars.js`，图标由 `src/mark.rs` 绘制。FFmpeg 仅用于离线编码，不随程序发布。

Windows 自带壁纸、Steam 创意工坊内容和用户项目均从本机读取，不随程序发布。Steam、Wallpaper Engine 和 Windows 的商标归各自权利人所有。
