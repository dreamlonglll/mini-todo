## 更新内容

手机版 **3.2.3** 重点优化了 **APK 体积、列表与日历交互流畅度、同步与节假日体验以及本地数据安全**。

- 本版只包含 Android 安装包；电脑端对应版本为 [Mini-Todo v3.2.2](https://github.com/dreamlonglll/mini-todo/releases/tag/v3.2.2)
- 数据库（v31）、同步文档与 3.2.x 电脑、手机及 0.5.x 云端组件完全兼容，直接覆盖安装即可保留全部本地数据

### 性能与体积优化

- **核心依赖裁剪与包体瘦身**：手机端 Rust 核心裁掉桌面收纳箱（`notify`/`png`）与桌面导入导出（`zip`/`encoding_rs`）依赖，编译改用体积优先优化（`opt-level = "z"`），并移除未使用的 `cupertino_icons` 字体包
- **界面响应更跟手**：`AppState` 新增派生列表缓存与单条写操作轻量 `changeSeq` 校验（勾选、改象限、排序等不再每次跨 FFI 整库重读）；首页列表、四象限与日历页改为精细订阅并在日历中缓存月网格与跨天条泳道排布，切换日期或后台同步转圈时减少无效重绘

### 同步、节假日与安全改进

- **节假日缓存优先与镜像回退**：复用核心优化，历史年份直接读取本地缓存不联网，当年 7 天 TTL，主源失败自动切换 jsDelivr 镜像，离线时优雅回退旧缓存
- **仅上传被引用的图片**：同步上传跳过未被引用的本地残留图片，节省流量并避免污染远端清单
- **禁用 Android Auto Backup**：清单中显式设置 `android:allowBackup="false"`，防止包含 WebDAV 密码与同步口令的本地数据库被系统自动备份带出；同时完善设置页中关于同步加密范围的提示（同步文档加密、图片附件暂不加密）

### 升级方式

- **3.2.2 用户**：可直接在 App 内「设置 → 关于 → 检查更新」一键下载并覆盖升级
- **3.2.1 及更早版本用户**：请在本页手动下载对应架构的 APK 覆盖安装一次（本机数据保留），升级后即可在 App 内直接检查与更新

### 下载

- Android 7.0+：`mini-todo_3.2.3_android-arm64-v8a.apk`（绝大多数手机）、`mini-todo_3.2.3_android-armeabi-v7a.apk`（老的 32 位手机）、`mini-todo_3.2.3_android-x86_64.apk`（模拟器）。
  APK 的签名证书 SHA-256：`FF:F5:A7:1A:C7:28:71:20:9D:B9:21:77:2D:4B:7D:F1:F8:E4:55:CB:F7:79:EE:29:23:28:03:13:D2:3F:D0:0A`，与 3.2.0 / 3.2.1 / 3.2.2 使用同一个正式证书，可直接覆盖升级
- 校验和：`SHA256SUMS.txt`（`sha256sum -c SHA256SUMS.txt --ignore-missing`）
- 电脑端（Windows / macOS）与云端组件请前往 [Mini-Todo v3.2.2](https://github.com/dreamlonglll/mini-todo/releases/tag/v3.2.2)
