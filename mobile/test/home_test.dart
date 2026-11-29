// 首页：列表、已完成折叠、抽屉切换清单、新建 / 删除清单、视图切换、完成、左滑删除、长按菜单。

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:mini_todo/state/app_state.dart';

import 'support/fake_repository.dart';
import 'support/test_app.dart';

FakeRepository _repo() => FakeRepository(
  lists: [makeList(1, '待办清单'), makeList(7, '工作', sortOrder: 1)],
  todos: [
    makeTodo(1, '买菜', notifyAt: '2026-10-15 17:30:00'),
    makeTodo(2, '写周报', listId: 7, sortOrder: 0),
    makeTodo(3, '开会', listId: 7, sortOrder: 1, quadrant: 1),
    makeTodo(4, '已经做完的', completed: true),
  ],
);

Finder _semantics(String label) => find.byWidgetPredicate(
  (w) => w is Semantics && w.properties.label == label,
);

Future<void> _openDrawer(WidgetTester tester) async {
  await tester.tap(find.byTooltip('清单'));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('首页显示当前清单的未完成待办，已完成折叠在底部', (tester) async {
    await pumpMiniTodo(tester, _repo());
    expect(find.text('待办清单'), findsOneWidget);
    expect(find.text('买菜'), findsOneWidget);
    expect(find.text('10-15 17:30'), findsOneWidget);
    expect(find.text('写周报'), findsNothing, reason: '别的清单的不显示');
    expect(find.text('已完成 1'), findsOneWidget);
    expect(find.text('已经做完的'), findsNothing);
    await tester.tap(find.text('已完成 1'));
    await tester.pumpAndSettle();
    expect(find.text('已经做完的'), findsOneWidget);
  });

  testWidgets('抽屉列出清单（默认清单第一），点了切换', (tester) async {
    await pumpMiniTodo(tester, _repo());
    await _openDrawer(tester);
    final tiles = tester
        .widgetList<ListTile>(find.byType(ListTile))
        .map((t) => (t.title as Text?)?.data)
        .whereType<String>()
        .toList();
    expect(tiles.take(2), ['待办清单', '工作']);
    expect(tiles, contains('新建清单'));
    await tester.tap(find.text('工作'));
    await tester.pumpAndSettle();
    expect(find.text('写周报'), findsOneWidget);
    expect(find.text('买菜'), findsNothing);
  });

  testWidgets('新建清单：预填"清单"，建好后切过去', (tester) async {
    final repo = _repo();
    final state = await pumpMiniTodo(tester, repo);
    await _openDrawer(tester);
    await tester.tap(find.text('新建清单'));
    await tester.pumpAndSettle();
    expect(find.text('清单'), findsWidgets);
    await tester.tap(find.text('确定'));
    await tester.pumpAndSettle();
    expect(repo.lists.map((l) => l.name), contains('清单'));
    expect(state.listName(state.currentListId), '清单');
  });

  testWidgets('新建清单：重名在框下提示，不写库', (tester) async {
    final repo = _repo();
    await pumpMiniTodo(tester, repo);
    await _openDrawer(tester);
    await tester.tap(find.text('新建清单'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), ' 工作 ');
    await tester.tap(find.text('确定'));
    await tester.pumpAndSettle();
    expect(find.text('已有同名清单「工作」'), findsOneWidget);
    expect(repo.calls, isNot(contains('createList')));
  });

  testWidgets('删除清单：确认文字同 PC，默认清单不能删', (tester) async {
    final repo = _repo();
    await pumpMiniTodo(tester, repo);
    await _openDrawer(tester);
    // 默认清单的「删除清单」置灰
    await tester.tap(find.byTooltip('清单操作').first);
    await tester.pumpAndSettle();
    final item = tester.widget<PopupMenuItem<String>>(
      find.widgetWithText(PopupMenuItem<String>, '删除清单'),
    );
    expect(item.enabled, isFalse);
    await tester.tapAt(const Offset(5, 5));
    await tester.pumpAndSettle();

    await tester.tap(find.byTooltip('清单操作').last);
    await tester.pumpAndSettle();
    await tester.tap(find.text('删除清单'));
    await tester.pumpAndSettle();
    expect(find.text('确定删除清单「工作」吗？2 项待办将移到「待办清单」。'), findsOneWidget);
    await tester.tap(find.text('删除'));
    await tester.pumpAndSettle();
    expect(repo.lists.map((l) => l.id), [1]);
  });

  testWidgets('切换到四象限：按清单记住', (tester) async {
    final repo = _repo();
    final state = await pumpMiniTodo(tester, repo);
    await state.selectList(7);
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('四象限视图'));
    await tester.pumpAndSettle();
    expect(repo.viewModes[7], kViewQuadrant);
    expect(find.text('重要且紧急'), findsOneWidget);
    expect(find.text('不紧急不重要'), findsOneWidget);
    expect(find.text('开会'), findsOneWidget);
    expect(find.byTooltip('列表视图'), findsOneWidget);
  });

  testWidgets('四象限：长按拖到别的象限改象限，颜色跟随', (tester) async {
    final repo = _repo();
    repo.viewModes[7] = kViewQuadrant;
    final state = await pumpMiniTodo(tester, repo);
    await state.selectList(7);
    await tester.pumpAndSettle();
    // 写周报：象限 4、默认色 #10B981 → 拖到「重要且紧急」
    final gesture = await tester.startGesture(
      tester.getCenter(find.text('写周报')),
    );
    await tester.pump(const Duration(milliseconds: 700));
    await gesture.moveTo(tester.getCenter(find.text('重要且紧急')));
    await tester.pump();
    await gesture.moveBy(const Offset(0, 20));
    await tester.pump();
    await gesture.up();
    await tester.pumpAndSettle();
    final moved = repo.todos.firstWhere((t) => t.id == 2);
    expect(moved.quadrant, 1);
    expect(moved.color, '#EF4444');
    expect(find.text('移动到'), findsNothing, reason: '拖走了不弹菜单');
  });

  testWidgets('点完成圈：写库', (tester) async {
    final repo = _repo();
    await pumpMiniTodo(tester, repo);
    await tester.tap(_semantics('完成').first);
    await tester.pumpAndSettle();
    expect(repo.calls, contains('setTodoCompleted'));
    expect(repo.todos.firstWhere((t) => t.id == 1).completed, isTrue);
    expect(find.text('已完成 2'), findsOneWidget);
  });

  testWidgets('左滑删除：确认后删除', (tester) async {
    final repo = _repo();
    await pumpMiniTodo(tester, repo);
    await tester.drag(find.text('买菜'), const Offset(-600, 0));
    await tester.pumpAndSettle();
    expect(find.text('确定要删除待办"买菜"吗？'), findsOneWidget);
    await tester.tap(find.text('删除'));
    await tester.pumpAndSettle();
    expect(repo.todos.any((t) => t.id == 1), isFalse);
    expect(find.text('买菜'), findsNothing);
  });

  testWidgets('长按原地松手 = 菜单；只有默认清单时「移动到」置灰', (tester) async {
    final repo = FakeRepository(todos: [makeTodo(1, '买菜')]);
    await pumpMiniTodo(tester, repo);
    await tester.longPress(find.text('买菜'));
    await tester.pumpAndSettle();
    expect(find.text('移动到'), findsOneWidget);
    expect(find.text('没有其它清单'), findsOneWidget);
    expect(find.text('置顶'), findsOneWidget);
  });

  testWidgets('长按菜单「移动到」别的清单', (tester) async {
    final repo = _repo();
    await pumpMiniTodo(tester, repo);
    await tester.longPress(find.text('买菜'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('移动到'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('工作'));
    await tester.pumpAndSettle();
    expect(repo.todos.firstWhere((t) => t.id == 1).listId, 7);
    expect(find.text('买菜'), findsNothing);
  });

  testWidgets('跟随系统深色', (tester) async {
    tester.platformDispatcher.platformBrightnessTestValue = Brightness.dark;
    addTearDown(tester.platformDispatcher.clearPlatformBrightnessTestValue);
    await pumpMiniTodo(tester, _repo());
    final context = tester.element(find.text('买菜'));
    expect(Theme.of(context).brightness, Brightness.dark);
    final scaffold = tester.widget<Scaffold>(find.byType(Scaffold).first);
    expect(scaffold.backgroundColor, isNull);
    expect(Theme.of(context).scaffoldBackgroundColor, const Color(0xFF141414));
  });

  testWidgets('同步按钮：没有变化时提示已是最新', (tester) async {
    final repo = _repo();
    await pumpMiniTodo(tester, repo);
    await tester.tap(find.byTooltip('同步'));
    await tester.pumpAndSettle();
    expect(find.text('已是最新，没有需要同步的更改'), findsOneWidget);
    repo.failures['runSync'] = '未配置 WebDAV 服务器';
    await tester.tap(find.byTooltip('同步'));
    await tester.pumpAndSettle();
    expect(find.text('同步失败：未配置 WebDAV 服务器'), findsOneWidget);
  });
}
