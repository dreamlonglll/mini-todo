// 启动：Rust 初始化 → 数据目录（getApplicationSupportDirectory）→ 打开数据库 → 界面（含提醒通知的调度、自动同步与
// 后台周期同步）；打开失败显示错误页。后台周期同步的入口在 services/background_sync.dart。

import 'dart:io' show Platform;

import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import 'app.dart';
import 'data/rust_repository.dart';
import 'logic/todo_logic.dart';
import 'services/app_updater.dart';
import 'services/background_sync.dart';
import 'services/notification_platform.dart';
import 'services/platform_services.dart';
import 'services/reminder_scheduler.dart';
import 'services/reminder_store.dart';
import 'src/rust/api/app.dart';
import 'src/rust/frb_generated.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  try {
    await RustLib.init();
    final dir = await getApplicationSupportDirectory();
    await openDatabase(dataDir: dir.path);
  } catch (e) {
    runApp(StartupErrorApp(message: errorDetail(e)));
    return;
  }
  final repository = RustRepository();
  runApp(
    MiniTodoApp(
      repository: repository,
      services: DefaultPlatformServices(),
      reminders: ReminderScheduler(
        repo: repository,
        platform: LocalNotificationsPlatform(),
        store: PrefsReminderStore(),
      ),
      background: WorkmanagerBackgroundSync(),
      // 应用内更新只有 Android（下载 APK、调起系统安装器）。iOS 是不签名的 IPA、由用户自己签名安装，
      // 没有 updater 时设置页「关于」只显示版本号
      updater: Platform.isAndroid ? AppUpdateController() : null,
    ),
  );
}
