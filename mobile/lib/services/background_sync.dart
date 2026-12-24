// 后台周期同步（Android WorkManager，workmanager 插件）：自动同步开着时登记一个周期任务（需要联网，`max(15, 间隔)` 分钟；
// 何时真正执行由系统决定——省电模式、待机分组、国产系统的后台限制都会推迟或不执行）。用途：App 不在前台时也能把别的设备
// 新建 / 修改的待办拉下来、排上它们的提醒，并把手机上没推上去的修改推出去。
//
// 每次执行，插件在 App 进程里新建一个 FlutterEngine 跑 [backgroundSyncDispatcher]（另一个 isolate）：
//
// ```text
// 登记"后台任务在跑" → 问界面（isolate_bridge.dart）
//   ├── 界面在前台 → 什么都不做（前台的自动同步负责）
//   ├── 界面在、不在前台 → 交给界面：它同步、重排提醒，做完再结束
//   └── 界面不在（进程是被这个任务拉起的，或界面已经被划掉）→ 自己来：打开数据库 → 自动同步关了就取消任务 →
//         同步（SyncKind.auto）→ 结算 + 重排提醒（不请求权限）
// ```
//
// 失败只记日志、任务照样算完成（下一个周期再试，不走 WorkManager 的退避重试）。

import 'dart:ui' show DartPluginRegistrant;

import 'package:flutter/foundation.dart';
import 'package:path_provider/path_provider.dart';
import 'package:workmanager/workmanager.dart';

import '../data/repository.dart';
import '../data/rust_repository.dart';
import '../logic/todo_logic.dart';
import '../src/rust/api/app.dart';
import '../src/rust/frb_generated.dart';
import 'auto_sync.dart';
import 'isolate_bridge.dart';
import 'notification_platform.dart';
import 'reminder_scheduler.dart';
import 'reminder_store.dart';

/// WorkManager 里的唯一任务名（同名再登记 = 更新间隔）
const String kSyncTaskUniqueName = 'mini_todo.sync';

/// 交给 [backgroundSyncDispatcher] 的任务名
const String kSyncTaskName = 'mini_todo.sync';

/// [BackgroundSyncScheduler] 的 WorkManager 实现
class WorkmanagerBackgroundSync implements BackgroundSyncScheduler {
  WorkmanagerBackgroundSync();

  Future<void>? _ready;

  /// 登记后台入口（每次启动都要做：入口的句柄随构建变化）
  Future<void> _init() => _ready ??= Workmanager()
      .initialize(backgroundSyncDispatcher)
      .catchError((Object e) {
        _ready = null;
        throw e;
      });

  @override
  Future<void> schedule(Duration frequency) async {
    await _init();
    await Workmanager().registerPeriodicTask(
      kSyncTaskUniqueName,
      kSyncTaskName,
      frequency: frequency,
      constraints: Constraints(networkType: NetworkType.connected),
      // 已经登记过：只更新间隔，不重置计时
      existingWorkPolicy: ExistingPeriodicWorkPolicy.update,
    );
    debugPrint('[sync] 后台同步：约每 ${frequency.inMinutes} 分钟一次（由系统安排）');
  }

  @override
  Future<void> cancel() async {
    await _init();
    await Workmanager().cancelByUniqueName(kSyncTaskUniqueName);
  }
}

/// WorkManager 任务的入口（在新建的后台 isolate 里运行）
@pragma('vm:entry-point')
void backgroundSyncDispatcher() {
  Workmanager().executeTask((task, inputData) async {
    if (task == kSyncTaskName) await runBackgroundSync();
    return true;
  });
}

/// 执行一次后台同步（见文件头）
Future<void> runBackgroundSync() async {
  final watch = Stopwatch()..start();
  final bridge = WorkerIsolateBridge()..attach();
  try {
    switch (await bridge.askMain()) {
      case BridgeReply.foreground:
        debugPrint('[sync] 后台任务：App 在前台，由前台的自动同步负责');
        return;
      case BridgeReply.done:
        debugPrint(
          '[sync] 后台任务：已交给 App 界面完成（${watch.elapsedMilliseconds} ms）',
        );
        return;
      case BridgeReply.timeout:
        debugPrint('[sync] 后台任务：App 界面没有按时完成，本次结束');
        return;
      case BridgeReply.none:
        break;
    }
    await _runHeadless();
    debugPrint('[sync] 后台任务完成（${watch.elapsedMilliseconds} ms）');
  } catch (e, stack) {
    debugPrint('[sync] 后台任务出错：$e\n$stack');
  } finally {
    bridge.detach();
  }
}

/// 界面不在：自己打开数据库、同步、重排提醒
Future<void> _runHeadless() async {
  // 后台 isolate 里只注册了原生插件；path_provider 等的 Dart 侧实现要显式注册
  DartPluginRegistrant.ensureInitialized();
  await RustLib.init();
  final dir = await getApplicationSupportDirectory();
  // 同一进程里界面打开过时，Rust 侧直接复用同一个库
  await openDatabase(dataDir: dir.path);
  final TodoRepository repo = RustRepository();

  final settings = await repo.getSyncSettings();
  if (!autoSyncEnabled(settings)) {
    debugPrint('[sync] 后台任务：自动同步已关闭，取消后台同步');
    await Workmanager().cancelByUniqueName(kSyncTaskUniqueName);
    return;
  }
  try {
    final outcome = await repo.runSync(SyncKind.auto);
    debugPrint('[sync] 后台同步完成：${describeSyncReport(outcome.report)}');
  } catch (e) {
    debugPrint('[sync] 后台同步失败：${errorDetail(e)}');
  }

  // 同步可能带来了别的设备新建 / 修改的提醒；顺带结算系统已经弹过的
  final reminders = ReminderScheduler(
    repo: repo,
    platform: LocalNotificationsPlatform(),
    store: PrefsReminderStore(),
    askPermission: false,
    rearmOnStart: false,
  );
  try {
    await reminders.start();
  } finally {
    reminders.dispose();
  }
}
