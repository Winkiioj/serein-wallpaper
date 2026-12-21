# 贡献指南

欢迎提交 Windows 端的 bug 修复、兼容改进和性能问题。可在 GitHub Issues 中报告问题，或提交小范围、可复现的 Pull Request。

## 报告播放或显示问题

- 说明霁光版本、Windows 版本、显卡和显示器的分辨率、缩放比例及连接模式。
- 提供壁纸类型、工坊链接或项目 ID，并描述预期画面、复现步骤和实际结果。用自制示例复现时，请写明示例名。
- 报告资源占用时，注明帧率档、分辨率档、显示器数量、播放时长，以及是否计入 WebView2 子进程。
- 分享截图或日志前，请去除用户名、个人路径等隐私信息。工坊壁纸请优先提供链接，账号凭据和 `data/workshop/session.dpapi` 应留在本机。

## 开发与测试

在 Windows 11 x64 的 PowerShell 中，执行以下命令。工具链、下载缓存和编译产物存放在仓库内。

```powershell
.\build.ps1 -Task Check
.\build.ps1 -Task Test
```

通常可在工具链下载后加 `-Offline`。使用 `-Task Verify` 可运行需要已登录 Windows 桌面的测试。使用 `-Task TestWorkshop` 可验证匿名访问 Steam 公共目录。

提交时请说明变更影响的路径，以及你实际运行的验证。场景与网页兼容修复应保留已有项目的视觉效果。涉及工坊下载的变更应使用隔离的测试目录。
