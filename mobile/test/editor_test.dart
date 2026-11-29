// 编辑页：新建（预设清单 / 象限、暂存子任务保存后再建、重复提醒没保存上时转成编辑）、只读详情 → 编辑 → 保存
// （原值原样传回）、未保存修改的确认、插入图片。

import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:mini_todo/services/platform_services.dart';
import 'package:mini_todo/ui/editor/editor_page.dart';

import 'support/fake_repository.dart';
import 'support/test_app.dart';

FakeRepository _repo() => FakeRepository(
  lists: [makeList(1, '待办清单'), makeList(7, '工作', sortOrder: 1)],
  todos: [
    makeTodo(
      2,
      '写周报',
      listId: 7,
      color: '#EF4444',
      quadrant: 1,
      description: '**本周**进展',
      notifyAt: '2026-10-20T14:30',
      notifyBefore: 15,
      subtasks: [makeSubtask(21, 2, '收集数据', completed: true)],
    ),
    makeTodo(3, '归属未知', listId: null),
  ],
);

Finder _field(String hint) => find.byWidgetPredicate(
  (w) => w is TextField && w.decoration?.hintText == hint,
);

/// 编辑页是一个长的滚动页：先滚到能看见
Future<void> _scrollTo(WidgetTester tester, Finder finder) async {
  // 有焦点的输入框会把自己滚回可见区域：先收起
  FocusManager.instance.primaryFocus?.unfocus();
  await tester.pump();
  if (finder.evaluate().isEmpty) {
    await tester.scrollUntilVisible(
      finder,
      300,
      scrollable: find.byType(Scrollable).first,
    );
  }
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('新建：建到预设的清单与象限；暂存的子任务在待办保存成功后再建', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    await pumpPage(
      tester,
      state,
      const EditorPage(preset: NewTodoPreset(listId: 7, quadrant: 1)),
    );
    expect(find.text('新建待办'), findsOneWidget);
    expect(find.text('工作'), findsOneWidget, reason: '清单预选打开方的清单');
    await tester.enterText(_field('请输入待办标题'), '准备发布');
    await _scrollTo(tester, _field('添加子任务...'));
    await tester.enterText(_field('添加子任务...'), '写发布说明');
    await tester.tap(find.text('添加'));
    await tester.pumpAndSettle();
    expect(find.text('写发布说明'), findsOneWidget);
    expect(repo.createdSubtasks, isEmpty, reason: '新建待办的子任务先暂存');

    await tester.tap(find.text('创建'));
    await tester.pumpAndSettle();
    final form = repo.lastCreateForm!;
    expect(form.title, '准备发布');
    expect(form.listId, 7);
    expect(form.quadrant, 1);
    expect(form.color, '#EF4444', reason: '预选象限时颜色跟着变');
    expect(form.notifyAt, isNull);
    expect(repo.createdSubtasks.single.title, '写发布说明');
    expect(repo.createdSubtasks.single.parentId, repo.todos.first.id);
  });

  testWidgets('空标题拦下并提示', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    await pumpPage(
      tester,
      state,
      const EditorPage(preset: NewTodoPreset(listId: 1)),
    );
    await tester.tap(find.text('创建'));
    await tester.pumpAndSettle();
    expect(find.text('请输入待办标题'), findsWidgets);
    expect(repo.calls, isNot(contains('createTodo')));
  });

  testWidgets('重复提醒没保存上：提示并转成"编辑待办"，再保存走更新不重复建', (tester) async {
    final repo = _repo()..createRepeatError = '重复设置无效';
    final state = await loadedState(repo);
    await pumpPage(
      tester,
      state,
      const EditorPage(preset: NewTodoPreset(listId: 1)),
    );
    await tester.enterText(_field('请输入待办标题'), '每天喝水');
    await _scrollTo(tester, find.byType(Switch));
    await tester.tap(find.byType(Switch));
    await tester.pumpAndSettle();
    expect(find.text('重复方式'), findsOneWidget);
    await tester.tap(find.text('创建'));
    await tester.pumpAndSettle();
    expect(find.text('待办已创建，但重复提醒未保存，请点击「保存」重试：重复设置无效'), findsOneWidget);
    expect(find.text('编辑待办'), findsOneWidget);
    expect(repo.lastCreateForm!.repeatEnabled, isTrue);

    repo.createRepeatError = null;
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    expect(repo.calls.where((c) => c == 'createTodo').length, 1);
    final save = repo.lastSave!;
    expect(save.form.repeatEnabled, isTrue);
    expect(save.original.repeatEnabled, isFalse, reason: '原值来自刚建好的待办');
    expect(save.original.listId, 1);
  });

  testWidgets('只读详情 → 编辑 → 保存：原值原样传回', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    await pumpPage(tester, state, const EditorPage(todoId: 2));
    expect(find.text('待办详情'), findsOneWidget);
    expect(find.text('写周报'), findsOneWidget);
    expect(find.text('所属清单：工作'), findsOneWidget);
    expect(find.text('提醒 2026-10-20 14:30（提前 15 分钟）'), findsOneWidget);
    expect(find.text('收集数据'), findsOneWidget);
    expect(find.text('创建'), findsNothing);

    await tester.tap(find.text('编辑'));
    await tester.pumpAndSettle();
    expect(find.text('编辑待办'), findsOneWidget);
    await tester.enterText(_field('请输入待办标题'), '写周报（终稿）');
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    final save = repo.lastSave!;
    expect(save.id, 2);
    expect(save.form.title, '写周报（终稿）');
    expect(save.form.listId, 7);
    expect(save.form.description, '**本周**进展');
    expect(save.form.notifyAt, '2026-10-20 14:30:00');
    expect(save.original.notifyAt, '2026-10-20T14:30', reason: '加载时的原值原样传回');
    expect(save.original.listId, 7);
    expect(find.text('待办详情'), findsNothing, reason: '保存成功后关闭');
  });

  testWidgets('归属未知的待办预选默认清单（有效清单），没改就原样传 1', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    await pumpPage(
      tester,
      state,
      const EditorPage(todoId: 3, startInEdit: true),
    );
    expect(find.text('待办清单'), findsOneWidget);
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    expect(repo.lastSave!.original.listId, 1);
    expect(repo.lastSave!.form.listId, 1);
  });

  testWidgets('有未保存修改时返回要确认', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    await pumpPage(
      tester,
      state,
      const EditorPage(preset: NewTodoPreset(listId: 1)),
    );
    await tester.enterText(_field('请输入待办标题'), '草稿');
    await tester.pumpAndSettle();
    final navigator = tester.state<NavigatorState>(find.byType(Navigator));
    navigator.maybePop();
    await tester.pumpAndSettle();
    expect(find.text('有未保存的修改，确定放弃并关闭吗？'), findsOneWidget);
    await tester.tap(find.text('继续编辑'));
    await tester.pumpAndSettle();
    expect(find.text('新建待办'), findsOneWidget);
  });

  testWidgets('详情里勾选子任务直接写库', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    await pumpPage(tester, state, const EditorPage(todoId: 2));
    await tester.tap(find.byType(Checkbox));
    await tester.pumpAndSettle();
    expect(repo.calls, contains('updateSubtask'));
    expect(
      repo.todos.firstWhere((t) => t.id == 2).subtasks.single.completed,
      isFalse,
    );
  });

  testWidgets('插入图片：保存到本机并插入 minitodo-image 引用，宽图带 |240', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    final services = FakeServices()
      ..nextImage = PickedImage(
        bytes: Uint8List.fromList([1, 2, 3]),
        name: 'photo.png',
        mimeType: 'image/png',
      )
      ..dimensions = (1200, 800);
    await pumpPage(
      tester,
      state,
      const EditorPage(preset: NewTodoPreset(listId: 1)),
      services: services,
    );
    await tester.tap(find.text('插入图片'));
    await tester.pumpAndSettle();
    final desc = tester.widget<TextField>(
      find.byWidgetPredicate(
        (w) =>
            w is TextField &&
            (w.decoration?.hintText ?? '').startsWith('支持 Markdown'),
      ),
    );
    expect(
      desc.controller!.text,
      '![1700000000000_abc.png|240](minitodo-image://1700000000000_abc.png)',
    );
  });
}
