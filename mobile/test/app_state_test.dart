// AppState：加载、按有效清单分组、乐观更新与失败回滚、清单增删、单飞刷新、同步后重新读取。

import 'package:flutter_test/flutter_test.dart';
import 'package:mini_todo/data/repository.dart';
import 'package:mini_todo/state/app_state.dart';

import 'support/fake_repository.dart';
import 'support/test_app.dart';

void main() {
  late FakeRepository repo;

  setUp(() {
    repo = FakeRepository(
      lists: [
        makeList(7, '工作', sortOrder: 0),
        makeList(1, '待办清单'),
        makeList(8, '生活', sortOrder: 1),
      ],
      todos: [
        makeTodo(1, '写周报', listId: 7, sortOrder: 1),
        makeTodo(2, '开会', listId: 7, sortOrder: 0, quadrant: 1),
        makeTodo(3, '买菜', listId: null),
        makeTodo(4, '旧清单的待办', listId: 99),
        makeTodo(5, '已完成', listId: 7, completed: true),
      ],
    );
  });

  test('加载：默认清单排第一；按 core 给的有效清单归组；未完成按 sortOrder', () async {
    final state = await loadedState(repo);
    expect(state.loaded, isTrue);
    expect([for (final l in state.lists) l.id], [1, 7, 8]);
    expect(state.currentListId, 1);
    expect(state.imagesDir, '/data/images');
    // 归属未知（null）与指向不存在的清单都显示在默认清单
    expect([for (final t in state.pendingIn(1)) t.id], [3, 4]);
    expect([for (final t in state.pendingIn(7)) t.id], [2, 1]);
    expect([for (final t in state.completedIn(7)) t.id], [5]);
    expect(state.pendingCountIn(7), 2);
    final groups = state.quadrantsIn(7);
    expect([for (final t in groups[0]) t.id], [2]);
    expect([for (final t in groups[3]) t.id], [1]);
  });

  test('完成：先改本地，失败回滚并抛出', () async {
    final state = await loadedState(repo);
    repo.failures['setTodoCompleted'] = '数据库已锁定';
    final future = state.setCompleted(1, true);
    expect(state.todo(1)!.completed, isTrue, reason: '本地立即生效');
    await expectLater(future, throwsA('数据库已锁定'));
    expect(state.todo(1)!.completed, isFalse);

    await state.setCompleted(1, true);
    expect(state.todo(1)!.completed, isTrue);
    expect(state.completedIn(7).map((t) => t.id), contains(1));
  });

  test('移到别的清单：本地立即生效，失败改回去', () async {
    final state = await loadedState(repo);
    repo.failures['moveTodoToList'] = '清单不存在';
    final future = state.moveToList(1, 8);
    expect(state.effectiveListIdOf(1), 8);
    await expectLater(future, throwsA('清单不存在'));
    expect(state.effectiveListIdOf(1), 7);

    await state.moveToList(1, 8);
    await state.reload();
    expect(state.effectiveListIdOf(1), 8);
    expect(repo.todos.firstWhere((t) => t.id == 1).listId, 8);
  });

  test('排序与置顶只传本清单的未完成待办', () async {
    final state = await loadedState(repo);
    await state.pinToTop(1);
    expect(repo.lastReorder, [1, 2]);
    expect([for (final t in state.pendingIn(7)) t.id], [1, 2]);
  });

  test('删除：本地先移除，失败放回原位', () async {
    final state = await loadedState(repo);
    repo.failures['deleteTodo'] = '删除失败';
    final future = state.deleteTodo(3);
    expect(state.todo(3), isNull);
    await expectLater(future, throwsA('删除失败'));
    expect(state.todo(3), isNotNull);
  });

  test('删除当前清单：其下待办移到默认清单，回到默认清单', () async {
    final state = await loadedState(repo);
    await state.selectList(7);
    expect(state.currentListId, 7);
    final moved = await state.deleteList(7);
    expect(moved, 3);
    expect(state.currentListId, 1);
    expect(state.listExists(7), isFalse);
    await state.reload();
    expect([for (final t in state.pendingIn(1)) t.id], containsAll([1, 2, 3]));
  });

  test('新建 / 改名清单', () async {
    final state = await loadedState(repo);
    final created = await state.createList('学习');
    expect(state.lists.last.id, created.id);
    expect(state.viewModeOf(created.id), kViewList);
    await state.renameList(created.id, '读书');
    expect(state.listName(created.id), '读书');
    await expectLater(state.createList('工作'), throwsA('已有同名清单「工作」'));
  });

  test('视图按清单记住，写库失败回滚', () async {
    repo.viewModes[7] = 'quadrant';
    final state = await loadedState(repo);
    await state.selectList(7);
    expect(state.viewModeOf(7), kViewQuadrant);
    repo.failures['setListViewMode'] = '写入失败';
    await expectLater(state.setViewMode(7, kViewList), throwsA('写入失败'));
    expect(state.viewModeOf(7), kViewQuadrant);
    await state.setViewMode(7, kViewList);
    expect(repo.viewModes[7], 'list');
  });

  test('refreshIfChanged：changeSeq 没变就不重新读', () async {
    final state = await loadedState(repo);
    final before = repo.calls.where((c) => c == 'loadSnapshot').length;
    await state.refreshIfChanged();
    expect(repo.calls.where((c) => c == 'loadSnapshot').length, before);
    repo.todos.add(makeTodo(50, '别的设备建的'));
    repo.seq++;
    await state.refreshIfChanged();
    expect(state.todo(50), isNotNull);
  });

  test('加载失败：只发一次提示，成功后清空', () async {
    final state = AppState(repo);
    final errors = <String>[];
    state.errors.listen(errors.add);
    repo.failures['loadSnapshot'] = '数据库损坏';
    await state.init();
    expect(state.loadError, '加载待办失败：数据库损坏');
    await state.reload();
    expect(state.loadError, isNull);
    await Future<void>.delayed(Duration.zero);
    expect(errors, ['加载待办失败：数据库损坏']);
  });

  test('同步：本地有变化时重新读取；忙时原样抛出', () async {
    final state = await loadedState(repo);
    repo.todos.add(makeTodo(60, '云端来的'));
    repo.seq++;
    repo.syncOutcome = SyncOutcome(
      report: makeReport(todosInserted: 1),
      localChanged: true,
      listsChanged: false,
    );
    final outcome = await state.runSync(SyncKind.manual);
    expect(outcome.report.todosInserted, 1);
    expect(state.todo(60), isNotNull);
    expect(state.syncing, isFalse);
    expect(state.lastReport, isNotNull);

    repo.failures['runSync'] = '同步正在进行中';
    await expectLater(state.runSync(SyncKind.manual), throwsA('同步正在进行中'));
    expect(state.lastSyncError, isNull, reason: '忙不算失败');
    repo.failures['runSync'] = '连接超时';
    await expectLater(state.runSync(SyncKind.auto), throwsA('连接超时'));
    expect(state.lastSyncError, '连接超时');
  });

  test('日历筛选与日历待办', () async {
    final state = await loadedState(repo);
    expect(state.calendarFilter, isNull);
    expect(state.calendarTodos().length, 5);
    state.toggleCalendarFilter(7);
    expect(state.calendarFilter, [1, 8]);
    expect(state.calendarTodos().map((t) => t.id), unorderedEquals([3, 4]));
    state.showAllListsInCalendar();
    expect(state.calendarFilter, isNull);
  });

  test('日历筛选：启动时读回本机保存的筛选，切换后写回', () async {
    repo.storedCalendarFilter = [8];
    final state = await loadedState(repo);
    expect(state.calendarFilter, [8], reason: '重启后保持上次的筛选');

    state.toggleCalendarFilter(7);
    expect(state.calendarFilter, [7, 8], reason: '本地先生效');
    await pumpEventQueue();
    expect(repo.storedCalendarFilter, [7, 8]);

    state.showAllListsInCalendar();
    await pumpEventQueue();
    expect(repo.storedCalendarFilter, isNull);
    expect(state.calendarFilter, isNull);

    repo.failures['setCalendarFilter'] = '磁盘已满';
    final errors = <String>[];
    final sub = state.errors.listen(errors.add);
    state.toggleCalendarFilter(8);
    await pumpEventQueue();
    expect(errors.single, contains('保存日历筛选失败'));
    expect(state.calendarFilter, [1, 7], reason: '保存失败时本次运行内仍按新筛选显示');
    await sub.cancel();
  });

  test('子任务写操作同步到本地的父待办', () async {
    repo.todos[0] = makeTodo(
      1,
      '写周报',
      listId: 7,
      subtasks: [
        makeSubtask(11, 1, 'a'),
        makeSubtask(12, 1, 'b', sortOrder: 1),
      ],
    );
    final state = await loadedState(repo);
    final created = await state.createSubtask(1, 'c', null);
    expect(state.todo(1)!.subtasks.map((s) => s.id), contains(created.id));
    await state.reorderSubtasks([12, 11, created.id]);
    expect(state.todo(1)!.subtasks.map((s) => s.id).take(2), [12, 11]);
    await state.deleteSubtask(11);
    expect(state.todo(1)!.subtasks.any((s) => s.id == 11), isFalse);
  });
}
