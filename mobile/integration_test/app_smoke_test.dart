// 真实应用的启动冒烟：走 lib/main.dart 的完整启动路径（RustLib.init 加载 Rust 库 → 数据目录 → 打开 / 迁移数据库 →
// 首页，连同提醒通知、自动同步、后台同步的初始化），再经 Rust API 建一条待办，等首页的变更轮询（5 秒）把它显示出来；
// 最后单独走一遍通知插件的平台初始化与权限查询（iOS 缺 DarwinInitializationSettings 时插件直接抛错）。
//
// CI 在 iOS 模拟器上跑（.github/workflows/mobile-ci.yml 的 ios 作业）；Android 上也能跑：
//   flutter test integration_test/app_smoke_test.dart -d <设备>
// ⚠️ 用的是 App 自己的数据目录（会往里写一条待办）：只在模拟器 / 测试设备上跑，不要在日常用的手机上跑。
// 不请求通知权限（新建的待办没有提醒时间），模拟器上不会弹授权框挡住界面。

import 'dart:io' show Platform;
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';

import 'package:mini_todo/app.dart' show StartupErrorApp;
import 'package:mini_todo/main.dart' as app;
import 'package:mini_todo/services/notification_platform.dart';
import 'package:mini_todo/src/rust/api/models.dart';
import 'package:mini_todo/src/rust/api/todos.dart';

/// 默认清单（id 1）的名字：首页标题栏显示它
const _defaultListName = '待办清单';

/// 逐帧推进，直到 [finder] 找到东西；启动失败（错误页）时立刻失败并带上错误信息
Future<void> _pumpUntil(
  WidgetTester tester,
  Finder finder, {
  Duration timeout = const Duration(seconds: 30),
}) async {
  final end = DateTime.now().add(timeout);
  while (DateTime.now().isBefore(end)) {
    await tester.pump(const Duration(milliseconds: 200));
    if (finder.evaluate().isNotEmpty) return;
    final error = find.byType(StartupErrorApp);
    if (error.evaluate().isNotEmpty) {
      fail('启动失败：${tester.widget<StartupErrorApp>(error.first).message}');
    }
  }
  fail('等了 ${timeout.inSeconds} 秒也没出现：$finder');
}

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('启动到首页，经 Rust 新建的待办显示在首页', (tester) async {
    await app.main();
    await _pumpUntil(tester, find.text(_defaultListName));

    final title = '冒烟待办 ${DateTime.now().millisecondsSinceEpoch}';
    final created = await createTodo(
      form: TodoForm(
        title: title,
        description: '',
        color: '#F59E0B',
        quadrant: 4,
        listId: 1,
        notifyBefore: 0,
        repeatEnabled: false,
        repeatType: 'daily',
        repeatInterval: 1,
        repeatWeekdays: Int32List(0),
        repeatMonthDay: 1,
      ),
    );
    expect(created.todo.title, title);
    expect(created.repeatError, isNull);

    final snapshot = await loadSnapshot();
    expect(snapshot.todos.map((e) => e.todo.title), contains(title));

    await _pumpUntil(
      tester,
      find.text(title),
      timeout: const Duration(seconds: 20),
    );
  });

  testWidgets('通知插件的平台初始化与权限查询', (tester) async {
    final platform = LocalNotificationsPlatform();
    await platform.initialize((_) {});
    expect(platform.timeZone, isNotEmpty);
    await platform.pendingIds();
    // 模拟器 / 新装时还没授权：只要求查询本身不出错
    await platform.notificationsEnabled();
    if (Platform.isIOS) expect(await platform.canScheduleExact(), isTrue);
  });
}
