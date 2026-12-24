// 编辑页：新建（预设清单 / 象限、暂存子任务保存后再建、重复提醒没保存上时转成编辑）、只读详情 → 编辑 → 保存
// （连同加载时的整张表单传回）、页面开着时别处改了这条待办（详情跟着刷新、保存不盖掉）、未保存修改的确认、
// 编辑中点「完成任务」先保存再标完成、插入图片。

import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:mini_todo/data/model_ext.dart';
import 'package:mini_todo/data/repository.dart';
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
    // 重复设置还没写进库：这时返回也算有未保存的修改
    tester.state<NavigatorState>(find.byType(Navigator)).maybePop();
    await tester.pumpAndSettle();
    expect(find.text('有未保存的修改，确定放弃并关闭吗？'), findsOneWidget);
    await tester.tap(find.text('继续编辑'));
    await tester.pumpAndSettle();

    repo.createRepeatError = null;
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    expect(repo.calls.where((c) => c == 'createTodo').length, 1);
    final save = repo.lastSave!;
    expect(save.form.repeatEnabled, isTrue);
    expect(save.loaded.repeatEnabled, isFalse, reason: '重复设置还没写进库');
    expect(save.loaded.listId, 1);
  });

  testWidgets('只读详情 → 编辑 → 保存：连同加载时的整张表单传回', (tester) async {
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
    expect(save.loaded.title, '写周报');
    expect(
      save.loaded.notifyAt,
      '2026-10-20 14:30:00',
      reason: '「加载时的值」是从表单里读出来的，和没改过的表单一致',
    );
    expect(save.loaded.listId, 7);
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
    expect(repo.lastSave!.loaded.listId, 1);
    expect(repo.lastSave!.form.listId, 1);
    expect(repo.todos.last.listId, isNull, reason: '未知保持未知');
  });

  testWidgets('详情开着时别处改了这条：跟着显示新内容', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    await pumpPage(tester, state, const EditorPage(todoId: 2));
    repo.changeElsewhere(
      2,
      (t) => t.copyWith(
        title: '写月报',
        description: const Nullable('PC 上写的新描述'),
        listId: const Nullable(1),
        subtasks: [...t.subtasks, makeSubtask(22, 2, '核对数字')],
      ),
    );
    await state.refreshIfChanged();
    await tester.pumpAndSettle();
    expect(find.text('写月报'), findsOneWidget);
    expect(find.textContaining('PC 上写的新描述'), findsOneWidget);
    expect(find.text('所属清单：待办清单'), findsOneWidget);
    expect(find.text('核对数字'), findsOneWidget);
    expect(find.text('待办详情'), findsOneWidget, reason: '还是只读');
  });

  testWidgets('详情开着时被别处删掉：保持现在显示的内容', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    await pumpPage(tester, state, const EditorPage(todoId: 2));
    await repo.deleteTodo(2);
    await state.refreshIfChanged();
    await tester.pumpAndSettle();
    expect(find.text('写周报'), findsOneWidget);
    await tester.tap(find.text('编辑'));
    await tester.pumpAndSettle();
    expect(find.text('加载待办失败：待办不存在'), findsOneWidget);
    expect(find.text('待办详情'), findsOneWidget, reason: '读不到就留在只读');
  });

  testWidgets('点「编辑」先读最新的内容', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    await pumpPage(tester, state, const EditorPage(todoId: 2));
    // 刚同步进库，本地副本还没重新读
    repo.changeElsewhere(
      2,
      (t) => t.copyWith(description: const Nullable('PC 上写的新描述')),
    );
    await tester.tap(find.text('编辑'));
    await tester.pumpAndSettle();
    expect(find.text('编辑待办'), findsOneWidget);
    await tester.enterText(_field('请输入待办标题'), '写周报（终稿）');
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    final saved = repo.todos.first;
    expect(saved.title, '写周报（终稿）');
    expect(saved.description, 'PC 上写的新描述');
  });

  testWidgets('编辑中别处改了描述：表单不动，只改标题保存后描述是新的', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    await pumpPage(tester, state, const EditorPage(todoId: 2));
    await tester.tap(find.text('编辑'));
    await tester.pumpAndSettle();
    await tester.enterText(_field('请输入待办标题'), '写周报（终稿）');
    repo.changeElsewhere(
      2,
      (t) => t.copyWith(
        description: const Nullable('PC 上写的新描述'),
        subtasks: [...t.subtasks, makeSubtask(22, 2, '核对数字')],
      ),
    );
    await state.refreshIfChanged();
    await tester.pumpAndSettle();
    expect(find.text('写周报（终稿）'), findsOneWidget, reason: '正在编辑的内容不动');
    expect(find.textContaining('PC 上写的新描述'), findsNothing);
    await _scrollTo(tester, find.text('核对数字'));

    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    final saved = repo.todos.first;
    expect(saved.title, '写周报（终稿）');
    expect(saved.description, 'PC 上写的新描述');
    expect(find.text('编辑待办'), findsNothing, reason: '保存成功后关闭');
  });

  testWidgets('什么都没改就保存：不写库，直接关闭', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    var writes = 0;
    state.onLocalWrite = () => writes++;
    await pumpPage(
      tester,
      state,
      const EditorPage(todoId: 2, startInEdit: true),
    );
    final before = (repo.seq, repo.todos.first);
    await tester.tap(find.text('保存'));
    await tester.pumpAndSettle();
    expect(find.text('编辑待办'), findsNothing);
    expect((repo.seq, repo.todos.first), before);
    expect(writes, 0, reason: '没有写库就不触发自动同步');
  });

  testWidgets('查看子任务时别处改了：跟着刷新；编辑时只写改过的字段', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    Todo withContent(Todo t, String title, String content) => t.copyWith(
      subtasks: [
        for (final s in t.subtasks)
          s.copyWith(title: title, content: Nullable(content)),
      ],
    );
    repo.changeElsewhere(2, (t) => withContent(t, '收集数据', '旧内容'));
    await state.refreshIfChanged();
    await pumpPage(
      tester,
      state,
      const EditorPage(todoId: 2, startInEdit: true),
    );
    await _scrollTo(tester, find.text('收集数据'));
    await tester.tap(find.text('收集数据'));
    await tester.pumpAndSettle();
    expect(find.text('查看子任务'), findsOneWidget);
    expect(find.textContaining('旧内容'), findsOneWidget);

    repo.changeElsewhere(2, (t) => withContent(t, '收集全部数据', '新内容'));
    await state.refreshIfChanged();
    await tester.pumpAndSettle();
    expect(find.text('收集全部数据'), findsOneWidget);
    expect(find.textContaining('新内容'), findsOneWidget);

    // 点「编辑」之前又改了一次、本地副本还没重新读
    repo.changeElsewhere(2, (t) => withContent(t, '收集全部数据', '更新的内容'));
    await tester.tap(find.text('编辑'));
    await tester.pumpAndSettle();
    expect(find.text('编辑子任务'), findsOneWidget);
    await tester.enterText(_field('请输入子任务标题'), '收集一季度数据');
    // 编辑中又改了一次
    repo.changeElsewhere(2, (t) => withContent(t, '收集全部数据', '最后的内容'));
    await state.refreshIfChanged();
    await tester.pumpAndSettle();
    await tester.tap(find.text('保存').last);
    await tester.pumpAndSettle();
    final saved = repo.todos.first.subtasks.single;
    expect(saved.title, '收集一季度数据');
    expect(saved.content, '最后的内容');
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

  testWidgets('「添加子任务」框里键入了没添加：保存时一起建，不会丢', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    await pumpPage(
      tester,
      state,
      const EditorPage(preset: NewTodoPreset(listId: 1)),
    );
    await tester.enterText(_field('请输入待办标题'), '发版');
    await _scrollTo(tester, _field('添加子任务...'));
    await tester.enterText(_field('添加子任务...'), '写发布说明');
    await tester.tap(find.text('创建'));
    await tester.pumpAndSettle();
    final created = repo.todos.firstWhere((t) => t.title == '发版');
    expect(created.subtasks.map((s) => s.title), ['写发布说明']);
  });

  testWidgets('「添加子任务」框里键入了没添加：返回要确认；没建成时文字还在', (tester) async {
    final repo = _repo();
    final state = await loadedState(repo);
    await pumpPage(
      tester,
      state,
      const EditorPage(todoId: 2, startInEdit: true),
    );
    await _scrollTo(tester, _field('添加子任务...'));
    await tester.enterText(_field('添加子任务...'), '核对数据');
    await tester.pumpAndSettle();
    final navigator = tester.state<NavigatorState>(find.byType(Navigator));
    navigator.maybePop();
    await tester.pumpAndSettle();
    expect(find.text('有未保存的修改，确定放弃并关闭吗？'), findsOneWidget);
    await tester.tap(find.text('继续编辑'));
    await tester.pumpAndSettle();

    repo.failures['createSubtask'] = '磁盘已满';
    await tester.tap(find.text('添加'));
    await tester.pumpAndSettle();
    expect(find.text('添加子任务失败：磁盘已满'), findsOneWidget);
    expect(find.text('核对数据'), findsOneWidget);
  });

  // ---- 底部的「完成任务」/「重新打开」----

  /// 打开这条待办的编辑态并改标题
  Future<void> editTitle(
    WidgetTester tester,
    FakeRepository repo,
    String title,
  ) async {
    final state = await loadedState(repo);
    await pumpPage(
      tester,
      state,
      const EditorPage(todoId: 2, startInEdit: true),
    );
    await tester.enterText(_field('请输入待办标题'), title);
    await tester.pumpAndSettle();
    repo.calls.clear();
  }

  List<String> writes(FakeRepository repo) => [
    for (final c in repo.calls)
      if (const {'saveTodo', 'createSubtask', 'setTodoCompleted'}.contains(c))
        c,
  ];

  testWidgets('编辑中有修改时点「完成任务」：先存下修改再标完成，不弹确认', (tester) async {
    final repo = _repo();
    await editTitle(tester, repo, '写周报（终稿）');
    await tester.tap(find.text('完成任务'));
    await tester.pumpAndSettle();
    expect(writes(repo), ['saveTodo', 'setTodoCompleted']);
    expect(repo.todos.first.title, '写周报（终稿）');
    expect(repo.todos.first.completed, isTrue);
    expect(find.text('编辑待办'), findsNothing, reason: '成功后返回');
    expect(find.text('修改已保存，待办已完成'), findsOneWidget);
    expect(find.text('有未保存的修改，确定放弃并关闭吗？'), findsNothing);
  });

  testWidgets('编辑中有修改时点「重新打开」：先存下修改再重新打开', (tester) async {
    final repo = _repo();
    repo.changeElsewhere(2, (t) => t.copyWith(completed: true));
    await editTitle(tester, repo, '写周报（终稿）');
    await tester.tap(find.text('重新打开'));
    await tester.pumpAndSettle();
    expect(writes(repo), ['saveTodo', 'setTodoCompleted']);
    expect(repo.todos.first.title, '写周报（终稿）');
    expect(repo.todos.first.completed, isFalse);
    expect(find.text('修改已保存，待办已重新打开'), findsOneWidget);
  });

  testWidgets('点「完成任务」时保存失败：留在页面里、不标完成、内容还在', (tester) async {
    final repo = _repo();
    await editTitle(tester, repo, '写周报（终稿）');
    repo.failures['saveTodo'] = '磁盘已满';
    await tester.tap(find.text('完成任务'));
    await tester.pumpAndSettle();
    expect(writes(repo), ['saveTodo']);
    expect(find.text('保存待办失败：磁盘已满'), findsOneWidget);
    expect(find.text('编辑待办'), findsOneWidget);
    expect(find.text('写周报（终稿）'), findsOneWidget);
    expect(repo.todos.first.completed, isFalse);
  });

  testWidgets('修改存下了、标完成失败：留在页面里，再点一次只标完成', (tester) async {
    final repo = _repo();
    await editTitle(tester, repo, '写周报（终稿）');
    repo.failures['setTodoCompleted'] = '磁盘已满';
    await tester.tap(find.text('完成任务'));
    await tester.pumpAndSettle();
    expect(find.text('修改已保存，但标记完成失败：磁盘已满'), findsOneWidget);
    expect(find.text('编辑待办'), findsOneWidget);
    expect(repo.todos.first.title, '写周报（终稿）');
    expect(repo.todos.first.completed, isFalse);

    repo.calls.clear();
    await tester.tap(find.text('完成任务'));
    await tester.pumpAndSettle();
    expect(writes(repo), ['setTodoCompleted']);
    expect(repo.todos.first.completed, isTrue);
    expect(find.text('编辑待办'), findsNothing);
  });

  testWidgets('标题改空后点「完成任务」：同「保存」一样提示（滚到看得见的地方），不标完成', (tester) async {
    final repo = _repo();
    await editTitle(tester, repo, '');
    await _scrollTo(tester, _field('添加子任务...'));
    await tester.tap(find.text('完成任务'));
    await tester.pumpAndSettle();
    expect(writes(repo), isEmpty);
    expect(repo.todos.first.completed, isFalse);
    expect(find.text('编辑待办'), findsOneWidget);
    final title = tester.widget<TextField>(_field('请输入待办标题'));
    expect(title.decoration!.errorText, '请输入待办标题');
    expect(_field('请输入待办标题').hitTestable(), findsOneWidget);
  });

  testWidgets('没有修改时点「完成任务」（只读详情、编辑态）：只标完成，直接返回', (tester) async {
    for (final edit in [false, true]) {
      final repo = _repo();
      final state = await loadedState(repo);
      await pumpPage(tester, state, EditorPage(todoId: 2, startInEdit: edit));
      repo.calls.clear();
      await tester.tap(find.text('完成任务'));
      await tester.pumpAndSettle();
      expect(writes(repo), ['setTodoCompleted']);
      expect(repo.todos.first.completed, isTrue);
      expect(find.byType(EditorPage), findsNothing);
      expect(find.byType(SnackBar), findsNothing);
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('还有没建成的暂存子任务时点「完成任务」：先建完再标，建不成就不标', (tester) async {
    final repo = _repo()..createRepeatError = '重复设置无效';
    final state = await loadedState(repo);
    await pumpPage(
      tester,
      state,
      const EditorPage(preset: NewTodoPreset(listId: 1)),
    );
    await tester.enterText(_field('请输入待办标题'), '每天喝水');
    await _scrollTo(tester, _field('添加子任务...'));
    await tester.enterText(_field('添加子任务...'), '上午一杯');
    await tester.tap(find.text('添加'));
    await tester.pumpAndSettle();
    // 待办建好了、重复提醒没保存上：页面变成编辑该待办，子任务还没建
    await tester.tap(find.text('创建'));
    await tester.pumpAndSettle();
    expect(find.text('编辑待办'), findsOneWidget);
    repo.calls.clear();

    repo.failures['createSubtask'] = '磁盘已满';
    await tester.tap(find.text('完成任务'));
    await tester.pumpAndSettle();
    expect(writes(repo), isNot(contains('setTodoCompleted')));
    expect(find.text('编辑待办'), findsOneWidget);
    expect(find.text('1 个子任务尚未创建，点击「保存」重试'), findsOneWidget);

    await tester.tap(find.text('完成任务'));
    await tester.pumpAndSettle();
    expect(repo.todos.first.subtasks.single.title, '上午一杯');
    expect(repo.todos.first.completed, isTrue);
    expect(find.text('修改已保存，待办已完成'), findsOneWidget);
    expect(find.text('编辑待办'), findsNothing);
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
