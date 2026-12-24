# 手机版自动同步（P3 第二部分）

> 2026-11-29。代码：`mobile/lib/services/auto_sync.dart`（前台）、`background_sync.dart`（WorkManager 后台任务）、
> `isolate_bridge.dart`（两个 isolate 的协调）；接线在 `lib/app.dart`，设置在 `ui/settings/settings_page.dart`。

## 1. 设置

- 沿用 PC 的同一组本机设置键：`webdav_auto_sync`（开关）、`webdav_sync_interval`（分钟，选项 5 / 10 / 15 / 30 / 60，同 PC）。
  不进同步（core 的 WebDAV 配置都是设备本地的），手机与 PC 各开各的
- 生效条件 = 开关打开 **且** 配了服务器地址（`autoSyncEnabled`）
- 设置页：「自动同步」开关、开着时显示「同步间隔」与说明；改了立即保存（连同表单里的其它内容，同 PC），失败改回去；
  每次保存成功后 `AutoSyncController.reload()`

## 2. 前台（`AutoSyncController`）

| 时机 | 行为 |
|---|---|
| 启动 | 开着就同步一次 |
| 回到前台（`AppLifecycleListener.onShow`） | 距上次自动同步 ≥ 30 秒、或有没同步的修改时同步一次；重新开始定时 |
| 前台定时 | 每 `max(1, syncInterval \|\| 15)` 分钟（同 PC `auto_sync::interval_minutes`）；离开前台停 |
| 本地写操作（`AppState.onLocalWrite`：待办 / 子任务 / 清单的写操作成功后） | 去抖 3 秒（第一次修改后最多 15 秒）同步一次；视图、日历筛选这类设备本地数据不触发 |
| 离开前台（`onHide`） | 还有没同步的修改 → 立即同步（之后进程随时可能被冻结 / 杀掉） |
| 刚在设置里打开 | 立即同步一次 |

- 一律 `SyncKind.auto`（core `Smart { full: false }`：有基准 ETag 时条件 GET，每第 10 轮无条件 GET 一次）
- 单飞：在途时再触发只记一次补跑
- 已有同步在进行（`AppState.syncing`：手动同步 / 覆盖操作；或 core 报 `同步正在进行中`：后台任务）→ 这一轮跳过；
  有没同步的修改就 5 秒后再试
- 失败段只提示一次（`自动同步失败：<详情>`，经 `AppState.reportError` → 首页 SnackBar），成功后复位；忙不算失败；
  不在前台时不提示。推送修改失败时修改仍记着，回到 / 离开前台时照样同步（不在失败后自己重试，网络不通时不反复请求）

## 3. 后台（WorkManager，`workmanager` 0.10.10）

- 自动同步生效时登记唯一周期任务 `mini_todo.sync`（`ExistingPeriodicWorkPolicy.update`：再次登记只更新间隔、不重置计时；
  约束 = 联网），间隔 `max(15, 间隔)` 分钟（WorkManager 周期任务最短 15 分钟）；关掉 / 清空服务器时取消。每次启动都重新登记
  （`Workmanager().initialize` 记下的入口句柄随构建变化）
- 真正执行的时机由系统决定：Doze、待机分组（不常用的 App 可能一天一次）、省电模式、国产系统的后台限制都会推迟或不执行。
  它是"补充"：保证不常打开 App 时也能拉到别的设备建的提醒；时效靠前台的几个时机
- 插件每次执行都在 **App 进程里新建一个 FlutterEngine**（= 另一个 Dart isolate，`BackgroundWorker.kt`）。Rust 侧是同一个
  动态库、同一份静态变量：数据库单例（`state.rs`）与 core 的同步互斥都是进程级的，两边可以同时用；但提醒的排程记录
  （shared_preferences 里的 `mini_todo.reminders.v1`）只能有一方在改，否则会重复排、重复补弹 → `isolate_bridge.dart` 协调：

```text
后台任务：登记 mini_todo.background_sync → 问 mini_todo.main（IsolateNameServer，整个进程共享）
  ├── 回 foreground → 什么都不做（前台的自动同步负责）
  ├── 回 ack … done → 界面在、不在前台：界面同步（AutoSyncController.syncFromBackground，等在途的那次结束后再来一次）
  │                   并重排提醒（await），做完才回 done，后台任务随后结束
  └── 没有登记 / 2 秒没回音（登记是死的：从最近任务划掉后 Activity 与引擎销毁、进程还在）→ 自己来（headless）：
        DartPluginRegistrant → RustLib.init → open_database（同一进程里已打开就复用）→ 自动同步关了就取消任务 →
        run_sync(auto) → ReminderScheduler(askPermission: false, rearmOnStart: false).start()（结算 + 增量重排；
        后台没有界面，不请求权限；「强行停止」后的全部重新排只由界面做，见 notes-reminders.md §1 第 4 点）
界面启动：登记 mini_todo.main → 问 mini_todo.background_sync：在跑就等它 done（最多 2 分钟）再开始排提醒；
          之前连"数据变了去抖重排"、"回到前台重排"都不做
```

- 后台任务失败只记日志、照样返回成功（下一个周期再试，不走 WorkManager 的退避重试）
- 日志：Dart 侧 `[sync] …`（logcat 的 `flutter` 标签），core 的同步日志在 `mini-todo` 标签

## 4. 测试

- `test/auto_sync_test.dart`：间隔 / 生效条件、启动、去抖与最长等待、离开 / 回到前台、前台定时、失败段提示、
  手动同步在进行时跳过并重试、补跑合并、设置变化、后台转交；isolate 协调（没有界面、前台 / 后台转交、超时、死的登记、
  启动时等后台任务、登记替换）
- `test/pages_test.dart`：设置页开关 / 间隔立即保存、失败改回去
- 手动：`mobile/rust/examples/peer.rs` 新增 `add <标题> [提醒时刻]`，配合本地 wsgidav 在 MuMu 上验证（见第 5 节）
- 周期任务**不能提前强制执行**：`adb shell cmd jobscheduler run -f -n androidx.work.systemjobscheduler com.minitodo.mini_todo <job id>`
  （Android 14+ 的作业命名空间，不带 `-n` 报找不到；job id 见 `dumpsys jobscheduler com.minitodo.mini_todo`）能让 JobScheduler 立即拉起，
  但 WorkManager 发现还没到这个周期就推迟（logcat `WM-WorkerWrapper: Delaying execution … executed before schedule`）。
  登记后第一次会立即执行（`update` 策略再次登记不会）；之后只能等下一个周期，或在设置里关掉再打开自动同步（取消后重新登记 = 立即执行一次，
  但那时界面在前台，只会走 `foreground` 分支）。模拟器没有 root、改不了系统时间

## 5. MuMu 实测（release 包，本地 wsgidav `http://10.0.2.2:18765/autosync/`，宿主机上的 peer 当另一台设备）

| 场景 | 结果 |
|---|---|
| 设置里打开自动同步 | 立即同步一次，peer 拉到手机上的待办；同时登记周期任务，WorkManager 立即执行第一次 → 后台 isolate 问到界面在前台，跳过（`后台任务：App 在前台`）——证明跨引擎的 `IsolateNameServer` 协调可用 |
| 手机上完成一条待办 | 3 秒后 PUT（16:00:05.8 修改 → 16:00:08.8 PUT），peer 拉到"完成" |
| peer 新建待办，手机回到桌面 30 秒后再打开 | 回到前台时 GET，新待办出现 |
| 界面在后台、进程还在，到了周期 | 16:15:29 任务转交界面（`已交给 App 界面完成（24 ms）`）：同步拉下 peer 建的两条，16:04 那条已过点立即补弹，16:20 那条排上闹钟；16:20 按时弹出（下一轮结算 `系统已弹过、静默推进 1 次`），通知栏里两条都在 |
| 从最近任务划掉（MuMu 上进程随之被杀） | 周期任务到点后迟迟不执行：App 不活跃时 JobScheduler 攒批，最多延后 31 分钟（`max_non_active_job_batch_delay_ms=1860000`）；手动强制执行被拒——`Unable to launch app … for service SystemJobService: user 0 is stopped`：MuMu 不允许为后台任务拉起被划掉的 App，要等用户再打开一次（同国产 ROM 的"禁止自启动"）。再打开 App 时过期的任务立即执行（前台 → 跳过），App 自己同步、补弹已过点的、排上没到点的 |
| 回到桌面后 `am kill` 回收进程（相当于内存不足时被回收，不是划掉） | 已排的 17:03 闹钟照样由系统拉起进程弹出。到了周期强制执行任务（17:33，job id 每次重装 / 重新登记后会变，要现查）：进程里没有界面 → 后台 isolate 自己来：`RustLib.init` → 打开数据库 → `后台同步完成：已从云端拉取更新（新增待办 1）` → 结算（17:25 那条系统已弹过，静默推进）→ 排上 peer 新建的 17:40 提醒，共 71 ms |
| 后台 isolate 跑完后在同一进程里打开 App | 界面 isolate 再次 `RustLib.init`、复用已打开的数据库，正常启动并自动同步（同一进程里两个 isolate 先后初始化 flutter_rust_bridge 没有问题） |

没在真机上验证的：后台任务正在跑时恰好打开 App（界面等后台任务结束才排提醒）——时间窗口只有几十毫秒，靠 `auto_sync_test.dart` 的协调测试覆盖。
