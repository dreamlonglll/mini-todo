// 动效与 UI 优化专项测试：AnimatedReveal 展开/收起卸载、已完成区折叠、日历切月方向切换、
// 编辑页 PopScope 预测性返回与重复区动效、设置页自动同步折叠与密码显隐。

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:mini_todo/data/repository.dart';
import 'package:mini_todo/ui/calendar/calendar_page.dart';
import 'package:mini_todo/ui/editor/editor_page.dart';
import 'package:mini_todo/ui/motion.dart';
import 'package:mini_todo/ui/settings/settings_page.dart';

import 'support/fake_repository.dart';
import 'support/test_app.dart';

class _RevealHost extends StatefulWidget {
  const _RevealHost();

  @override
  State<_RevealHost> createState() => _RevealHostState();
}

class _RevealHostState extends State<_RevealHost> {
  bool _visible = false;

  @override
  Widget build(BuildContext context) => MaterialApp(
    home: Scaffold(
      body: Column(
        children: [
          TextButton(
            onPressed: () => setState(() => _visible = !_visible),
            child: const Text('切换'),
          ),
          AnimatedReveal(visible: _visible, child: const Text('展开内容')),
        ],
      ),
    ),
  );
}

void main() {
  testWidgets('AnimatedReveal 隐藏时卸载子节点，展开显示、收起后再卸载', (tester) async {
    await tester.pumpWidget(const _RevealHost());
    expect(find.text('展开内容'), findsNothing);

    await tester.tap(find.text('切换'));
    await tester.pumpAndSettle();
    expect(find.text('展开内容'), findsOneWidget);

    await tester.tap(find.text('切换'));
    await tester.pumpAndSettle();
    expect(find.text('展开内容'), findsNothing);
  });

  testWidgets('首页已完成区：展开后显示，再次点击收起后卸载', (tester) async {
    final repo = FakeRepository(
      todos: [makeTodo(1, '未完成'), makeTodo(2, '已经做完的', completed: true)],
    );
    await pumpMiniTodo(tester, repo);
    expect(find.text('已经做完的'), findsNothing);

    await tester.tap(find.text('已完成 1'));
    await tester.pumpAndSettle();
    expect(find.text('已经做完的'), findsOneWidget);

    await tester.tap(find.text('已完成 1'));
    await tester.pumpAndSettle();
    expect(find.text('已经做完的'), findsNothing);
  });

  testWidgets('日历页：上一月 / 下一月方向切换正常更新月份', (tester) async {
    final state = await loadedState(FakeRepository());
    await pumpPage(
      tester,
      state,
      CalendarPage(initialDay: DateTime(2026, 10, 15)),
    );
    expect(find.text('2026年10月'), findsOneWidget);

    await tester.tap(find.byTooltip('下一月'));
    await tester.pumpAndSettle();
    expect(find.text('2026年11月'), findsOneWidget);
    expect(find.text('2026年10月'), findsNothing);

    await tester.tap(find.byTooltip('上一月'));
    await tester.pumpAndSettle();
    expect(find.text('2026年10月'), findsOneWidget);
    expect(find.text('2026年11月'), findsNothing);
  });

  testWidgets('编辑页：详情与编辑态切换、重复区展开收起、PopScope 智能拦截脏状态', (tester) async {
    final repo = FakeRepository(todos: [makeTodo(2, '写周报')]);
    final state = await loadedState(repo);
    await pumpPage(tester, state, const EditorPage(todoId: 2));

    PopScope popScope() => tester.widget<PopScope>(
      find.byWidgetPredicate((w) => w is PopScope).first,
    );
    expect(popScope().canPop, isTrue, reason: '只读详情允许原生返回');

    await tester.tap(find.text('编辑'));
    await tester.pumpAndSettle();
    expect(popScope().canPop, isTrue, reason: '刚进入编辑且未修改允许原生返回');

    await tester.enterText(
      find.byWidgetPredicate(
        (w) => w is TextField && w.decoration?.hintText == '请输入待办标题',
      ),
      '写周报（改）',
    );
    await tester.pumpAndSettle();
    expect(popScope().canPop, isFalse, reason: '修改后需要弹窗确认放弃');

    FocusManager.instance.primaryFocus?.unfocus();
    await tester.pump();
    await tester.scrollUntilVisible(
      find.byType(Switch),
      300,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.ensureVisible(find.byType(Switch));
    await tester.pumpAndSettle();
    expect(find.text('重复方式'), findsNothing);

    await tester.tap(find.byType(Switch));
    await tester.pumpAndSettle();
    expect(find.text('重复方式'), findsOneWidget);

    await tester.tap(find.byType(Switch));
    await tester.pumpAndSettle();
    expect(find.text('重复方式'), findsNothing);
  });

  testWidgets('设置页：自动同步切换同步间隔展开收起、密码显隐按钮切换 obscureText', (tester) async {
    final repo = FakeRepository()
      ..syncSettings = const SyncSettings(
        webdavUrl: 'https://dav.example.com/',
        webdavUsername: 'bob',
        webdavPassword: '',
        hasPassword: true,
        autoSync: false,
        syncInterval: 15,
        deviceId: 'device-1',
        clearPassword: false,
        syncPassphrase: '',
        hasSyncPassphrase: false,
        clearSyncPassphrase: false,
      );
    final state = await loadedState(repo);
    await pumpPage(tester, state, const SettingsPage());

    TextField passwordField() => tester.widget<TextField>(
      find.byWidgetPredicate(
        (w) => w is TextField && w.decoration?.hintText == '已保存（留空则不修改）',
      ),
    );
    expect(passwordField().obscureText, isTrue);

    await tester.tap(find.byTooltip('显示密码'));
    await tester.pumpAndSettle();
    expect(passwordField().obscureText, isFalse);

    await tester.tap(find.byTooltip('隐藏密码'));
    await tester.pumpAndSettle();
    expect(passwordField().obscureText, isTrue);

    expect(find.text('同步间隔'), findsNothing);
    await tester.tap(find.text('自动同步'));
    await tester.pumpAndSettle();
    expect(find.text('同步间隔'), findsOneWidget);

    await tester.tap(find.text('自动同步'));
    await tester.pumpAndSettle();
    expect(find.text('同步间隔'), findsNothing);
  });
}
