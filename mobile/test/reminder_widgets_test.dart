// 提醒通知与界面的衔接：点通知打开待办详情、设置页的「提醒」区。

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:mini_todo/app.dart';
import 'package:mini_todo/services/reminder_scheduler.dart';
import 'package:mini_todo/services/reminder_store.dart';
import 'package:mini_todo/ui/editor/editor_page.dart';
import 'package:mini_todo/ui/settings/settings_page.dart';

import 'support/fake_notifications.dart';
import 'support/fake_repository.dart';
import 'support/test_app.dart';

void main() {
  late FakeRepository repo;
  late FakeNotificationPlatform platform;
  late ReminderScheduler scheduler;

  setUp(() {
    repo = FakeRepository(
      todos: [makeTodo(1, 'Buy milk', description: 'two bottles')],
    );
    platform = FakeNotificationPlatform();
    scheduler = ReminderScheduler(
      repo: repo,
      platform: platform,
      store: MemoryReminderStore(),
    );
  });

  testWidgets('点通知冷启动：首页建好后打开那条待办的只读详情；运行中点通知同样打开', (tester) async {
    platform.launchPayload = 'todo:1';
    usePhoneScreen(tester);
    await tester.pumpWidget(
      MiniTodoApp(
        repository: repo,
        services: FakeServices(),
        reminders: scheduler,
        polling: false,
      ),
    );
    await tester.pumpAndSettle();
    expect(find.byType(EditorPage), findsOneWidget);
    expect(find.text('待办详情'), findsOneWidget);
    expect(find.text('Buy milk'), findsWidgets);

    // 回到首页，App 运行中再点一次通知
    await tester.tap(find.byTooltip('返回'));
    await tester.pumpAndSettle();
    expect(find.byType(EditorPage), findsNothing);
    platform.tap('todo:1', id: 99);
    await tester.pumpAndSettle();
    expect(find.byType(EditorPage), findsOneWidget);

    // 测试通知没有待办：不打开任何页面
    await tester.tap(find.byTooltip('返回'));
    await tester.pumpAndSettle();
    platform.tap('');
    await tester.pumpAndSettle();
    expect(find.byType(EditorPage), findsNothing);
    scheduler.dispose();
  });

  testWidgets('设置页「提醒」：权限状态、去开启、去授权、发送测试通知', (tester) async {
    platform.enabled = false;
    platform.exactAllowed = false;
    final state = await loadedState(repo);
    await pumpPage(tester, state, const SettingsPage(), reminders: scheduler);
    await tester.scrollUntilVisible(
      find.text('发送测试通知'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.pumpAndSettle();
    expect(find.text('未允许：收不到提醒'), findsOneWidget);
    expect(find.text('未允许：提醒可能被系统推迟几分钟'), findsOneWidget);

    await tester.ensureVisible(find.text('去开启'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('去开启'));
    await tester.pumpAndSettle();
    expect(platform.permissionRequests, 1);
    expect(find.text('已允许'), findsOneWidget);

    await tester.ensureVisible(find.text('去授权'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('去授权'));
    await tester.pumpAndSettle();
    expect(platform.exactRequests, 1);
    expect(find.text('已允许：按时提醒'), findsOneWidget);

    await tester.ensureVisible(find.text('发送测试通知'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('发送测试通知'));
    await tester.pumpAndSettle();
    expect(platform.shown.single.title, '测试通知');
    expect(find.text('已发送测试通知，请查看通知栏'), findsOneWidget);
    scheduler.dispose();
  });

  testWidgets('没有调度器（测试 / 初始化失败）时设置页不显示「提醒」区', (tester) async {
    final state = await loadedState(repo);
    await pumpPage(tester, state, const SettingsPage());
    await tester.drag(find.byType(ListView), const Offset(0, -2000));
    await tester.pumpAndSettle();
    expect(find.text('发送测试通知'), findsNothing);
    expect(find.text('关于'), findsOneWidget);
  });
}
