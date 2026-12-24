# P3（一）：手机版提醒通知

> 2026-11-29。目标：待办的提醒（含提前量、重复提醒）在手机上按时弹出系统通知；App 被划掉、手机重启后照样弹；规则与 PC 一致。
> 总体设计见 `prd.md`，构建的坑见 `notes-build.md`，界面见 `notes-ui.md`。

## 1. 设计

PC 是后台线程每分钟扫一次 core `run_due`。手机进程随时会被杀，改成 **core 算出接下来的触发时刻 → 交给系统排程（AlarmManager）**，
回到 App 时再用 `run_due` 结算：

```text
ReminderScheduler.refresh()（启动 / 回到前台 / 本地数据变了（去抖 2 秒）/ 前台每分钟发现排过的已到点）
  1. 结算：本机记录里触发时刻已过、插件里已经不挂着的 (待办, 触发时刻) = 系统已经弹过
       → settle_due_reminders(这些) → core run_due：
           deliver 里按 (id, Reminder::fire_time()) 查：弹过 → Ok（静默推进：重复 → 下一次，否则 notified = 1）
                                                     没弹过 → 记下来、Ok（推进），返回给 Dart 立即补弹（同 PC 的补发）
       → 本轮有静默推进就再跑一轮 run_due（带提前量的重复提醒隔几次才结算时，推进出的那一次可能也已到点），最多 8 轮；
         同一条一次结算只补弹一次（第二次回调返回 Err，交给"下次重试"）
  2. 重排：upcoming_reminders(30 天, 60 条) 与本机记录对比：
       同一 (待办, 触发时刻, 标题, 正文, 精确与否, 时区) 且还挂着的保留（通知 id 不变）；
       其余还挂着的取消（只取消没到点的——已经显示在通知栏里的同 id 通知不能 cancel）；新的分配通知 id 排上；
       启动后的第一次，保留的也用原来的通知 id 重新交给系统一遍（见下面第 4 点）
  3. 保存本机记录（shared_preferences：通知 id ↔ (待办, 触发时刻)、下一个 id、是否请求过权限）
```

与任务里建议的设计相比的改动 / 补充（理由）：

1. **`Reminder` 加了 `notify_before` 字段与 `fire_time()`**：结算的 deliver 回调要算"这一次的触发时刻"来比对"系统是否弹过"，
   原结构没有提前量。PC 只读不构造 `Reminder`，加字段不影响 PC；`run_due` 的 SQL 判断不变。负的提前量在 SQLite 里算不出时间
   （`'-' || -5 || ' minutes'` 是非法修饰符），`run_due` 永不选中，`fire_time()` / `upcoming` 同样当作不提醒（cloud 也拒绝负值）。
2. **结算只调 `run_due`，不调 `catch_up_missed_repeats`**：后者选中的行（重复、`notify_at <= now`）是前者（`notify_at − 提前量 <= now`）的子集。
3. **"系统是否弹过"的判断用插件的 `pendingNotificationRequests()`**：插件在到点弹出后把那条从它的记录里删掉。所以"触发时刻已过 + 还挂着"=
   闹钟迟到（非精确闹钟会被系统推迟、或被强行停止清掉了），按"没弹过"立即补弹并取消那个闹钟；只看时间会把迟到的当成已弹过、静默推进，用户就漏了。
4. **重排是差量的**，不是"全部取消再排"：写操作很频繁（拖动排序也是写），每次全取消全重排既浪费又有竞态；而且插件的 `cancel(id)` 会把通知栏里
   已显示的同 id 通知一起移除，`cancelAll()` 更会清掉所有已显示的通知。
   **例外：每次启动后的第一次重排，保留的也全部重新交给系统一遍**。`pendingNotificationRequests()` 读的是插件存在 SharedPreferences 里的
   记录，不是系统闹钟：「强行停止」后闹钟被系统清掉、记录还在，只看记录就一条都不会重排（MuMu 上 `am force-stop` 实测）。强行停止一定会
   杀进程，所以启动时补一遍就覆盖到了；系统也没有可靠的接口能查"某个闹钟还在不在"。要点（22.3.3 的源码）：
   - 同一个 id 再排 = 替换：`PendingIntent.getBroadcast(requestCode = id, FLAG_UPDATE_CURRENT)` 是同一个 PendingIntent，AlarmManager 会先
     取消旧的；插件的记录在 `saveScheduledNotification` 里先删同 id 再加。只排不取消，不碰通知栏里已经显示的（iOS 的
     `UNNotificationRequest` 同 identifier 也是替换，多排一遍无害）
   - 排在结算之后，且只排 `upcoming` 里没到点的：强行停止期间过点的照旧补弹，系统弹过的照旧静默推进
   - 离触发不到 5 秒的不重新交：平台调用在主线程上排队时它可能正好弹出、从记录里删掉，再排一次就弹两次。闹钟还在就由它弹；万一已经被清掉，
     到点后前台每分钟的检查会按"没弹过"补弹（晚不到 1 分钟；那时已经离开 App 就等下次回来）
   - 重新交失败的留着原来的记录（原来的闹钟可能还在）；这一轮没走到这一步（读库出错等）时下一轮补做
   - 后台任务（`background_sync.dart`）另起的调度器传 `rearmOnStart: false`，只做增量：强行停止后 WorkManager 的任务也不会跑，要等用户打开 App，
     那时界面这边已经（或随后就会）全部重新交一遍；两边由 `isolate_bridge` 保证同一时刻只有一方在排
   - 开销：最多 60 次平台调用，逐条 await。每条插件都要整份读写一次它的 JSON 记录（桌面 JVM 上用 Gson 模拟 60 条共 150 ~ 250 ms，手机按慢几倍估，
     约 0.3 ~ 1 秒；没在手机上量过，日志里有「重新交给系统 N，用时 M ms」）。界面不等它，每条之间让出事件循环，排在它前面的最多一条
   - Android 15 起，系统在用户重新打开被强行停止的 App 时会补发 `BOOT_COMPLETED`，插件会据此按记录自己排一遍（同 id，不冲突）；
     更早的版本没有，MuMu（Android 15）上实测也没恢复，所以不依赖它
5. **重复提醒的每一次都单独排一个闹钟**（不用插件的 `matchDateTimeComponents` 周期通知）：周 / 月规则、间隔、月末钳位只有 core 算得对。
   一条每天重复的提醒在 30 天窗口里占 30 个；总数 60 条，按时间取最近的，每次回到 App 都会往后补。
6. **点通知的去重**：MuMu 实测，进程被杀、任务还在最近任务里时点通知，系统先按任务原来的启动 Intent 重建 Activity，再用 onNewIntent 送来通知的
   Intent——插件的点击回调与"启动详情"各报告一次，详情页被推了两层。按通知 id 去重（每次分配的通知 id 都是新的，不会误伤）。
7. **flutter_local_notifications 钉 22.3.3**（不是最新的 23.0.4）：23.0 起插件模块要求 `compileSdk 37`，本机 Android SDK 没有 platform 37，
   SDK 目录在 `C:\Program Files (x86)\...` 下，sdkmanager 装不进去（`Failed to read or create install properties file`，需要管理员权限）。
   22.3.3 用 compileSdk 36，Dart API 与 23 相同（命名参数），在 AGP 9.3.1 / Flutter 3.50 下构建通过。以后装了 platform 37 可以直接升级。

### core（`pc-gpui/crates/core/src/reminder.rs`，只新增，PC 行为不变）

- `Reminder` 新字段 `notify_before`（NULL 按 0）、`Reminder::fire_time()`
- `Upcoming { todo_id, title, body, fire_at }`、`upcoming(db, now, until, limit)`：未完成、未通知、有 `notify_at` 的待办里
  `now < 触发时刻 <= until` 的，按 (触发时刻, 待办 id) 排序取前 `limit` 个。非重复只有一次；重复从当前 `notify_at` 起每次用
  `calc_next_occurrence(occ, occ, rule)` 推进一步（= PC 在这一次到点时推进的结果；月重复没有 `repeat_month_day` 时以当前日为锚点，
  同 `next_occurrence` 写回的锚点），每一次都扣提前量；重复类型未知时只有当前这一次（PC 弹完这次推进不出下一次、标记已通知）。
  已到点的不在这里（归 `run_due`）。纯读取。
- 单测 9 个：`fire_time`（T 格式、跨天、负值、无法解析）、一次性提醒（提前量、NULL、已通知 / 已完成 / 已过点 / 负提前量 / 无法解析 / 没提醒、
  窗口左开右闭、limit 0）、每天（跳过过去、间隔 3 天 + 提前 30 分钟）、每周（隔周一三五）、每月（31 号 → 2 月 28 日不漂移、闰年 2 月 29 日）、
  未知重复类型、多条排序与 limit / until 截断、"upcoming 排的第一次 = run_due 推进出的那一次"。

### 桥接层（`mobile/rust/src/api/reminders.rs`，只新增）

| 函数 | 说明 |
|---|---|
| `upcoming_reminders(within_days, limit) -> Vec<UpcomingReminder>` | `now = Local::now()`，天数夹到 1..366、条数上限 500 |
| `settle_due_reminders(shown: Vec<ShownReminder>) -> Vec<UpcomingReminder>` | 见上文第 1 步；`shown` 的时间先规范化再比对（T 格式也认）；单测 5 个（内存库） |

`UpcomingReminder { todo_id, title, body, fire_at }`、`ShownReminder { todo_id, fire_at }`。改完已 `flutter_rust_bridge_codegen generate`
（顺带把 `calendar.dart` 里一处过时的文档注释同步成 Rust 的最新注释，非功能改动）。

### Dart

| 文件 | 内容 |
|---|---|
| `lib/services/notification_platform.dart` | `NotificationPlatform` 抽象（初始化、挂着的 id、排程、立即弹、取消、权限）+ `LocalNotificationsPlatform`（flutter_local_notifications）；`NotificationTap { id, payload }` |
| `lib/services/reminder_store.dart` | `ReminderStore`：`ScheduledReminder`（通知 id、待办 id、触发时刻、标题、正文、精确与否、时区）、下一个 id、是否请求过权限；`PrefsReminderStore`（shared_preferences，设备本地）/ `MemoryReminderStore`（测试） |
| `lib/services/reminder_scheduler.dart` | `ReminderScheduler`：结算 + 重排（单飞、串行）、通知 id 分配（1..2^31−1，跳过在用的、到上限从 1 重来）、点通知、权限、测试通知 |
| `lib/ui/settings/reminder_settings.dart` | 设置页「提醒」区 |
| `lib/app.dart` | `MiniTodoApp(reminders:)`：启动 `start()`；`AppLifecycleListener` 回到前台 `refresh()`、前台每分钟检查；监听 `AppState.loadedChangeSeq` 变化去抖重排（覆盖本机写操作、同步拉到变化、提醒推进）；点通知在当前页面上 push 只读详情（冷启动等首帧后） |
| `lib/main.dart` | 创建 `ReminderScheduler(RustRepository, LocalNotificationsPlatform, PrefsReminderStore)` |
| `lib/data/repository.dart` 等 | `TodoRepository` 新增 `upcomingReminders` / `settleDueReminders`；`AppState` 新增只读 `loadedChangeSeq` |

- 通知：渠道 `reminders`「待办提醒」高重要性（悬浮通知），标题 = 待办标题，正文 = 描述（没有时「待办事项提醒」，同 PC，Markdown 原文）、
  展开显示全文（BigText）；小图标 `res/drawable/ic_notification.xml`（Element Plus 的 Bell，单色矢量），release 用 `res/raw/keep.xml` 保留；
  payload `todo:<待办 id>`；category reminder；颜色 #409EFF。
- 时区：`flutter_timezone` 取系统时区名 → `timezone` 包的 `tz.local`（与 core 的 chrono `Local` 同一个系统时区；MuMu 上两边都是 Asia/Shanghai、
  墙钟一致）；名字找不到时按当前 UTC 偏移找同偏移的地区，再不行用 UTC（排的是同一个时间点）。时区变了会重排（记录里带时区）。

## 2. 权限

| 权限 | 处理 |
|---|---|
| `POST_NOTIFICATIONS`（Android 13+） | 清单声明。**第一次有带提醒的待办时**（重排后发现有要排的 / 要补弹的）请求一次（记在本机记录里，只自动请求一次，启动时不无条件弹框）；之后在设置页「提醒 → 通知权限 → 去开启」：先请求，请求立刻被拒（< 0.8 秒 = 系统不再弹框）时打开本 App 的通知设置页 |
| `SCHEDULE_EXACT_ALARM` | 清单声明；Android 14 起新装默认不允许。能精确就 `exactAllowWhileIdle`，不能就 `inexactAllowWhileIdle`，设置页显示「未允许：提醒可能被系统推迟几分钟」+「去授权」（`requestExactAlarmsPermission()` 打开系统「闹钟和提醒」页），回来后重排成精确。排程时精确闹钟被拒（权限刚被收回）同一条退回非精确 |
| `USE_EXACT_ALARM` | **不用**（应用商店只允许闹钟 / 日历类应用申请） |
| `RECEIVE_BOOT_COMPLETED` | 清单声明 + 插件的 `ScheduledNotificationBootReceiver`（BOOT_COMPLETED / MY_PACKAGE_REPLACED / QUICKBOOT_POWERON），开机 / 升级后由插件按它的记录重新排 |

Gradle：`isCoreLibraryDesugaringEnabled = true` + `coreLibraryDesugaring("com.android.tools:desugar_jdk_libs:2.1.4")`（插件文档要求）。
设置页「提醒」区：说明文字、通知权限、精确闹钟（状态 + 按钮）、「发送测试通知」、国产 ROM 后台限制的提示；从系统设置页回来时重新读取状态。

## 3. 实测（MuMu，Android 15，adb 127.0.0.1:16416，debug APK android-x64）

截图都在 `C:\Users\12197\AppData\Local\Temp\claude\e7dbbc3c0a5e587f\a1b27957-27fc-40bc-b237-3dce0335309d\scratchpad\`（`r00`~`r17`）。

| # | 步骤 | 结果 |
|---|---|---|
| 1 | 改「Buy milk」提醒 14:55（准时），保存 | 保存后弹出系统授权框「要允许 Mini Todo 向您发送通知吗」（第一次有带提醒的待办，`r02`），点允许；精确闹钟默认未允许 → 排了 1 个**非精确**闹钟（`dumpsys alarm`：origWhen 14:55、window +2m19s） |
| 2 | HOME 退到后台等 | 14:57:19（非精确窗口末尾）弹出：标题 Buy milk、正文为描述、渠道 reminders、importance 4（`r03`） |
| 3 | App 在后台时点这条通知 | 打开「待办详情」Buy milk（`r04`）；日志 `结算到期提醒：系统已弹过、静默推进 1 次，补弹 0 条`，没有再弹 |
| 4 | 设置页「提醒」（`r05`）→ 发送测试通知（悬浮通知 + 提示，`r06`）→ 精确闹钟「去授权」→ 系统「闹钟和提醒」页打开开关 → 返回（`r07`、`r08`） | appops `SCHEDULE_EXACT_ALARM: allow`；返回后显示「已允许：按时提醒」 |
| 5 | 新建「Advance5 swipe」提醒 15:09、提前 5 分钟 | 排了**精确**闹钟 origWhen **15:04**（`exactAllowReason=permission`） |
| 6 | 从最近任务移除 App：用 `adb shell am stack remove <任务>`（MuMu 的最近任务界面用 adb 的 swipe 手势划不掉卡片；这个命令走的是同一个 removeTask，**不是** force-stop） | 进程没了、最近任务里没了，闹钟仍在 |
| 7 | 等到点 | **15:04:00** 准时弹出；logcat `Start proc …:com.minitodo.mini_todo for broadcast {…ScheduledNotificationReceiver}`（系统为闹钟广播拉起进程，`r11`） |
| 8 | 冷启动点通知（第一次点的是系统把两条通知自动归成的组摘要，打开的是首页——Android 的行为：组摘要的点击是启动 App，不是某一条） | 单独一条时点它（下面第 10、11 步）才是点通知本身 |
| 9 | 「Buy milk」改成每天重复、首次提醒 15:10；HOME | 排了 30 个精确闹钟（11-29 ~ 12-28 每天 15:10）；**15:10:01** 弹出（`r14`） |
| 10 | `am kill` 杀掉进程（模拟被系统回收），点通知冷启动 | 打开「待办详情」，显示「每 1 天重复，下次 2026-11-30 15:10」（`r15`）；日志 `静默推进 1 次，补弹 0 条`；通知栏里没有再弹；重排后 30 个闹钟（补上 12-29） |
| 10′ | 第 10 步发现：点一次通知被报告两次、详情页压了两层（见 §1 第 6 点） | 按通知 id 去重后重测（「Advance5 swipe」改 15:21 提前 5 分钟 → **15:16:00** 弹出 → kill → 点通知）：只打开一次，返回一次就回到首页（`r16`） |
| 11 | 把「Advance5 swipe」提醒改成已经过去的 15:15（准时），保存 | 立即补弹一条（`补弹 1 条`，`r17`），6 秒后仍只有一条 |
| 12 | 改成 15:19，App 留在前台 | 15:19:00 弹出（前台也是悬浮通知）；15:19:12 前台每分钟检查触发结算：`静默推进 1 次`，没有补弹 |
| 13 | `adb install -r` 覆盖安装后 | 30 个闹钟仍在（插件的 MY_PACKAGE_REPLACED 重排，与开机重排同一段代码）。**没有**真的重启模拟器 |

时区：`[reminder] 时区 Asia/Shanghai`；`persist.sys.timezone = Asia/Shanghai`；core 的触发时刻（chrono `Local`）与闹钟时刻（Dart → `TZDateTime`）一致，
到点时间与提醒时间吻合（14:55 非精确、15:04 / 15:10 / 15:16 / 15:19 精确都在第 0~1 秒）。

## 4. 门槛

| 命令 | 结果 |
|---|---|
| `pc-gpui`：`cargo test -p mini-todo-core --locked reminder` | 31 passed（新增 9） |
| `pc-gpui`：`cargo fmt --all -- --check` | 通过 |
| `pc-gpui`：`cargo clippy --workspace --all-targets --locked -- -D warnings` | 通过 |
| `pc-gpui`：`cargo test --workspace --locked` | 第一次：app 的 `services::logging::tests::rotation_keeps_one_old_file` 失败 1 个（临时目录里的日志轮转，与本次改动无关；单独重跑通过）；用 `--no-fail-fast` 整套重跑：app 281 passed、core 403 passed、0 failed |
| `mobile/rust`：`cargo fmt --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` | 通过 / 通过 / 11 passed（新增 5） |
| `mobile/`：`flutter analyze` | No issues found |
| `mobile/`：`flutter test` | 83 个全部通过（新增 `reminder_scheduler_test.dart` 14 个、`reminder_widgets_test.dart` 3 个） |
| `flutter build apk --debug --target-platform android-x64` | 通过（首次 126 秒，增量约 20 秒） |

## 5. 坑

1. **flutter_local_notifications 23 要 compileSdk 37**，本机 SDK 装不了 platform 37（见 §1 第 7 点）。
2. **在 `setUp`（测试的真实 zone）里建 `ReminderScheduler`，`testWidgets` 里它的串行锁永远不推进**：已完成的 `Future.value()` 在哪个 zone 建的，
   `.then` 回调就排到哪个 zone 的微任务队列，FakeAsync 推不动真实 zone。锁链头改成第一次用时才建（在调用方的 zone 里）。
3. **系统把同一 App 的多条通知自动归组**，点组摘要只是启动 App（打开首页），不会走某一条的点击。
4. **MuMu 的最近任务界面用 `adb shell input swipe` 划不掉卡片**；`am stack remove <任务 id>` 等价于在最近任务里划掉（removeTask + 杀进程，闹钟保留）。
   `am force-stop` 会清掉闹钟（系统行为），不能用来模拟划掉；它用来测「强行停止」：再打开 App 后 `dumpsys alarm` 里应该重新出现全部闹钟。
5. 新建待办页关掉日期 / 时间选择器后会滚回顶部（标题框重新拿到焦点），手测时要重新往下划；不影响功能，未改。
6. `am start -n` 启动时 logcat 有 Flutter 3.50 的 `Intent verification failed … will be IGNORED in release builds`：只针对 Flutter 自己的
   Intent extras（入口、初始路由、缓存引擎）与 deep link，通知点击是插件自己读 Intent，不受影响（通知的 PendingIntent 由本 App 创建，本来也是"自己发的"）。

## 6. 已知限制

- **国产 ROM 杀后台**：小米 / 华为 / OPPO / vivo 等可能在划掉 App 后阻止它的闹钟广播（或不让开机自启），提醒会不准或不弹；设置页有提示，
  只能由用户在系统设置里允许自启动 / 后台运行（插件文档同样说明，dontkillmyapp.com）。只在 MuMu（类原生 Android 15）上验证过。
- **MuMu 与真机差异**：MuMu 没有 Doze 深度休眠的真实表现；非精确闹钟在真机上可能推迟更久（迟到的闹钟回到 App 时会立即补弹）。
  没有在真机上跑过，也没有真的重启过设备（覆盖安装验证了插件的重排接收器）。
- **同一条提醒在 PC 和手机上都会弹**（各自按本机时间到点）；结算后的状态（`notified` / 重复推进）随同步传播，所以之后不会再重复——
  但到点的那一刻两边都会弹。PC 之间本来也是这样。
- **用户「强行停止」App**（设置里的强行停止）后系统清掉所有闹钟，也不再跑后台任务，直到用户再打开 App：期间到点的提醒不会按时弹，打开 App 时
  补弹；没到点的在打开 App 时全部重新排上（见 §1 第 4 点）。把"划掉"当成强行停止的国产系统同理——每次划掉都会再清一次，只有打开着或没被划掉时
  提醒才可靠，还是要让用户允许自启动 / 在最近任务里锁定。
- **精确闹钟权限被收回后重启设备**：插件开机重排时精确闹钟抛错，会把那条从它的记录里删掉（不弹）；回到 App 时按"系统已弹过"静默推进——这条会漏。
  只在"收回权限 + 重启 + 到点前没打开过 App"同时成立时发生。
- 通知正文是描述的 Markdown 原文（同 PC 的系统通知）；同一 App 多条通知由系统自动归组，点组摘要打开首页。
- 一条每天重复的提醒在 30 天窗口里占 30 个闹钟；60 条上限按时间取最近的，回到 App 时往后补（长期不打开 App 时，超出窗口的那些不会弹）。
- 应用内通知窗口（PC 的 `notification_type = app`）在手机上不适用，一律系统通知；这个设置项手机不读。
