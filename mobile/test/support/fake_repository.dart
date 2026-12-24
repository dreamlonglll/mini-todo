// 测试用的内存 Repository：行为按 Rust 侧的语义简化实现（有效清单兜底到 1、新建排最前、删除清单把待办移到 1……），
// 并记录调用，便于断言界面传给 Rust 的参数。`failures` 里登记的方法下一次调用时抛出对应的错误（中文字符串，同 Rust）。

import 'dart:async';
import 'dart:typed_data';

import 'package:mini_todo/data/model_ext.dart';
import 'package:mini_todo/data/repository.dart';
import 'package:mini_todo/services/auto_sync.dart';

TodoList makeList(int id, String name, {int sortOrder = 0}) => TodoList(
  id: id,
  name: name,
  sortOrder: sortOrder,
  createdAt: '2026-11-01 08:00:00',
  updatedAt: '2026-11-01 08:00:00',
);

Todo makeTodo(
  int id,
  String title, {
  int? listId = 1,
  bool completed = false,
  int sortOrder = 0,
  int quadrant = 4,
  String color = '#10B981',
  String? description,
  String? notifyAt,
  int notifyBefore = 15,
  String? startTime,
  String? endTime,
  String createdAt = '2026-11-20 08:00:00',
  bool repeatEnabled = false,
  String? repeatType,
  int repeatInterval = 1,
  String? repeatWeekdays,
  int? repeatMonthDay,
  List<SubTask> subtasks = const [],
}) => Todo(
  id: id,
  title: title,
  description: description,
  color: color,
  quadrant: quadrant,
  notifyAt: notifyAt,
  notifyBefore: notifyBefore,
  notified: false,
  completed: completed,
  sortOrder: sortOrder,
  startTime: startTime,
  endTime: endTime,
  createdAt: createdAt,
  updatedAt: createdAt,
  repeatEnabled: repeatEnabled,
  repeatType: repeatType,
  repeatInterval: repeatInterval,
  repeatWeekdays: repeatWeekdays,
  repeatMonthDay: repeatMonthDay,
  listId: listId,
  listUpdatedAt: null,
  subtasks: subtasks,
);

SubTask makeSubtask(
  int id,
  int parentId,
  String title, {
  bool completed = false,
  int sortOrder = 0,
  String? content,
}) => SubTask(
  id: id,
  parentId: parentId,
  title: title,
  content: content,
  completed: completed,
  sortOrder: sortOrder,
  createdAt: '2026-11-20 08:00:00',
  updatedAt: '2026-11-20 08:00:00',
);

SyncReport makeReport({
  SyncStatus status = SyncStatus.merged,
  int todosInserted = 0,
  int listsInserted = 0,
  int recordsSkipped = 0,
}) => SyncReport(
  status: status,
  lastSyncAt: '2026-11-29 10:00:00',
  todosInserted: todosInserted,
  todosUpdated: 0,
  todosDeleted: 0,
  subtasksInserted: 0,
  subtasksUpdated: 0,
  subtasksDeleted: 0,
  listsInserted: listsInserted,
  listsUpdated: 0,
  listsDeleted: 0,
  recordsSkipped: recordsSkipped,
  imagesUploaded: 0,
  imagesDownloaded: 0,
  settingsApplied: false,
);

class FakeRepository implements TodoRepository {
  FakeRepository({List<TodoList>? lists, List<Todo>? todos})
    : lists = lists ?? [makeList(1, '待办清单')],
      todos = todos ?? [];

  final List<TodoList> lists;
  final List<Todo> todos;
  int seq = 1;
  int nextId = 1000;
  final List<String> calls = [];

  /// 方法名 → 下一次调用时抛出的错误
  final Map<String, Object> failures = {};

  /// 新建待办时返回的 `repeatError`
  String? createRepeatError;

  final Map<int, String> viewModes = {};
  TodoForm? lastCreateForm;
  ({int id, TodoForm form, TodoForm loaded})? lastSave;
  List<int>? lastReorder;
  List<int>? lastSubtaskReorder;
  final List<({int parentId, String title, String? content})> createdSubtasks =
      [];

  SyncSettings syncSettings = const SyncSettings(
    webdavUrl: '',
    webdavUsername: '',
    webdavPassword: '',
    hasPassword: false,
    autoSync: false,
    syncInterval: 15,
    deviceId: 'device-test',
    clearPassword: false,
    syncPassphrase: '',
    hasSyncPassphrase: false,
    clearSyncPassphrase: false,
  );
  SyncSettings? savedSettings;
  SyncOutcome? syncOutcome;
  final List<SyncKind> syncKinds = [];

  /// 给出时同步要等它完成才返回（模拟在途的同步）
  Completer<void>? syncGate;

  List<LunarDay> Function(String start, int count)? lunar;
  final Map<int, List<HolidayInfo>> holidays = {};

  void _maybeFail(String method) {
    calls.add(method);
    final error = failures.remove(method);
    if (error != null) throw error;
  }

  int _effective(int? listId) =>
      listId != null && lists.any((l) => l.id == listId) ? listId : 1;

  int _indexOf(int id) {
    final i = todos.indexWhere((t) => t.id == id);
    if (i < 0) throw '待办不存在';
    return i;
  }

  void _replace(Todo todo) {
    todos[_indexOf(todo.id)] = todo;
    seq++;
  }

  @override
  Future<Snapshot> loadSnapshot() async {
    _maybeFail('loadSnapshot');
    final pending = stableSortBy(
      todos.where((t) => !t.completed).toList(),
      (t) => t.sortOrder,
    );
    final done = todos.where((t) => t.completed).toList();
    return Snapshot(
      changeSeq: seq,
      lists: List.of(lists),
      todos: [
        for (final t in [...pending, ...done])
          TodoEntry(todo: t, effectiveListId: _effective(t.listId)),
      ],
    );
  }

  @override
  Future<int> changeSeq() async => seq;

  @override
  Future<Todo> getTodo(int id) async {
    _maybeFail('getTodo');
    return todos[_indexOf(id)];
  }

  @override
  Future<CreatedTodo> createTodo(TodoForm form) async {
    _maybeFail('createTodo');
    lastCreateForm = form;
    final todo = makeTodo(
      nextId++,
      form.title,
      listId: form.listId,
      color: form.color!,
      quadrant: form.quadrant,
      description: form.description.isEmpty ? null : form.description,
      notifyAt: form.notifyAt,
      notifyBefore: form.notifyBefore,
      startTime: form.startTime,
      endTime: form.endTime,
      repeatEnabled: form.repeatEnabled && createRepeatError == null,
      repeatType: form.repeatEnabled ? form.repeatType : null,
      repeatInterval: form.repeatInterval,
    );
    todos.insert(0, todo);
    seq++;
    return CreatedTodo(
      todo: todo,
      saved: createRepeatError == null ? form : _withoutRepeat(form),
      repeatError: createRepeatError,
    );
  }

  /// 同 core `todo_form::as_created`
  TodoForm _withoutRepeat(TodoForm form) => TodoForm(
    title: form.title,
    description: form.description,
    color: form.color,
    quadrant: form.quadrant,
    listId: form.listId,
    notifyAt: form.notifyAt,
    notifyBefore: form.repeatEnabled ? 0 : form.notifyBefore,
    startTime: form.startTime,
    endTime: form.endTime,
    repeatEnabled: false,
    repeatType: form.repeatType,
    repeatInterval: form.repeatInterval,
    repeatWeekdays: form.repeatWeekdays,
    repeatMonthDay: form.repeatMonthDay,
  );

  /// 同 core `todo_form::changes`（简化）：只写与 `loaded` 不同的字段，都相同时返回 `null`
  @override
  Future<Todo?> saveTodo(int id, TodoForm form, TodoForm loaded) async {
    _maybeFail('saveTodo');
    lastSave = (id: id, form: form, loaded: loaded);
    if (form.sameAs(loaded)) return null;
    final old = todos[_indexOf(id)];
    T pick<T>(T Function(TodoForm form) of, T stored) =>
        of(form) == of(loaded) ? stored : of(form);
    final updated = makeTodo(
      id,
      pick((f) => f.title, old.title),
      listId: pick((f) => f.listId, old.listId),
      color: pick((f) => f.color, old.color)!,
      quadrant: pick((f) => f.quadrant, old.quadrant),
      description: pick((f) => f.description, old.description),
      notifyAt: pick((f) => f.notifyAt, old.notifyAt),
      notifyBefore: pick((f) => f.notifyBefore, old.notifyBefore),
      startTime: pick((f) => f.startTime, old.startTime),
      endTime: pick((f) => f.endTime, old.endTime),
      repeatEnabled: pick((f) => f.repeatEnabled, old.repeatEnabled),
      repeatType: pick((f) => f.repeatType, old.repeatType),
      repeatInterval: pick((f) => f.repeatInterval, old.repeatInterval),
      repeatWeekdays: old.repeatWeekdays,
      repeatMonthDay: old.repeatMonthDay,
      completed: old.completed,
      sortOrder: old.sortOrder,
      subtasks: old.subtasks,
    );
    _replace(updated);
    return updated;
  }

  /// 别的设备 / 别的窗口改了这条待办（同步进库）：只改库，界面要靠变更计数自己发现
  void changeElsewhere(int id, Todo Function(Todo todo) change) =>
      _replace(change(todos[_indexOf(id)]));

  @override
  Future<Todo> setTodoCompleted(int id, bool completed) async {
    _maybeFail('setTodoCompleted');
    final updated = todos[_indexOf(id)].copyWith(completed: completed);
    _replace(updated);
    return updated;
  }

  @override
  Future<Todo> setTodoQuadrant(int id, int quadrant, String? color) async {
    _maybeFail('setTodoQuadrant');
    final updated = todos[_indexOf(id)].copyWith(
      quadrant: quadrant,
      color: color,
    );
    _replace(updated);
    return updated;
  }

  @override
  Future<Todo> moveTodoToList(int id, int listId) async {
    _maybeFail('moveTodoToList');
    final updated = todos[_indexOf(id)].copyWith(listId: Nullable(listId));
    _replace(updated);
    return updated;
  }

  @override
  Future<void> deleteTodo(int id) async {
    _maybeFail('deleteTodo');
    todos.removeAt(_indexOf(id));
    seq++;
  }

  @override
  Future<void> reorderTodos(List<int> ids) async {
    _maybeFail('reorderTodos');
    lastReorder = List.of(ids);
    for (var i = 0; i < ids.length; i++) {
      final index = todos.indexWhere((t) => t.id == ids[i]);
      if (index >= 0) todos[index] = todos[index].copyWith(sortOrder: i);
    }
    seq++;
  }

  @override
  Future<SubTask> createSubtask(
    int parentId,
    String title,
    String? content,
  ) async {
    _maybeFail('createSubtask');
    createdSubtasks.add((parentId: parentId, title: title, content: content));
    final parent = todos[_indexOf(parentId)];
    final subtask = makeSubtask(
      nextId++,
      parentId,
      title,
      content: content,
      sortOrder: parent.subtasks.length,
    );
    _replace(parent.copyWith(subtasks: [...parent.subtasks, subtask]));
    return subtask;
  }

  @override
  Future<SubTask> updateSubtask(
    int id, {
    String? title,
    String? content,
    bool? completed,
  }) async {
    _maybeFail('updateSubtask');
    for (final t in List.of(todos)) {
      final i = t.subtasks.indexWhere((s) => s.id == id);
      if (i < 0) continue;
      final updated = t.subtasks[i].copyWith(
        title: title,
        content: content == null ? null : Nullable(content),
        completed: completed,
      );
      final subtasks = List.of(t.subtasks)..[i] = updated;
      _replace(t.copyWith(subtasks: subtasks));
      return updated;
    }
    throw '子任务不存在';
  }

  @override
  Future<void> deleteSubtask(int id) async {
    _maybeFail('deleteSubtask');
    for (final t in List.of(todos)) {
      if (t.subtasks.any((s) => s.id == id)) {
        _replace(
          t.copyWith(subtasks: t.subtasks.where((s) => s.id != id).toList()),
        );
      }
    }
  }

  @override
  Future<void> reorderSubtasks(List<int> ids) async {
    _maybeFail('reorderSubtasks');
    lastSubtaskReorder = List.of(ids);
  }

  @override
  Future<String> imagesDir() async => '/data/images';

  @override
  Future<String> saveImage(Uint8List bytes, String ext) async {
    _maybeFail('saveImage');
    return '1700000000000_abc.$ext';
  }

  @override
  int get defaultListId => 1;

  @override
  Future<TodoList> createList(String name) async {
    _maybeFail('createList');
    if (lists.any((l) => l.name.toLowerCase() == name.toLowerCase())) {
      throw '已有同名清单「$name」';
    }
    final list = makeList(nextId++, name, sortOrder: lists.length);
    lists.add(list);
    seq++;
    return list;
  }

  @override
  Future<TodoList> renameList(int id, String name) async {
    _maybeFail('renameList');
    final i = lists.indexWhere((l) => l.id == id);
    final renamed = makeList(id, name, sortOrder: lists[i].sortOrder);
    lists[i] = renamed;
    seq++;
    return renamed;
  }

  @override
  Future<int> deleteList(int id) async {
    _maybeFail('deleteList');
    if (id == 1) throw '默认清单不能删除';
    var moved = 0;
    for (var i = 0; i < todos.length; i++) {
      if (todos[i].listId == id) {
        todos[i] = todos[i].copyWith(listId: const Nullable(1));
        moved++;
      }
    }
    lists.removeWhere((l) => l.id == id);
    seq++;
    return moved;
  }

  @override
  Future<int> listTodoCount(int id) async =>
      todos.where((t) => t.listId == id).length;

  @override
  String normalizeListName(String name) {
    final trimmed = name.trim();
    if (trimmed.isEmpty) throw '清单名称不能为空';
    if (trimmed.runes.length > 50) throw '清单名称不能超过 50 个字';
    return trimmed;
  }

  @override
  Future<String> listViewMode(int listId) async => viewModes[listId] ?? 'list';

  @override
  Future<void> setListViewMode(int listId, String mode) async {
    _maybeFail('setListViewMode');
    viewModes[listId] = mode;
  }

  @override
  Future<SyncSettings> getSyncSettings() async => syncSettings;

  @override
  Future<void> saveSyncSettings(SyncSettings settings) async {
    _maybeFail('saveSyncSettings');
    savedSettings = settings;
    syncSettings = SyncSettings(
      webdavUrl: settings.webdavUrl,
      webdavUsername: settings.webdavUsername,
      webdavPassword: '',
      hasPassword: settings.clearPassword
          ? false
          : settings.hasPassword || settings.webdavPassword.isNotEmpty,
      autoSync: settings.autoSync,
      syncInterval: settings.syncInterval,
      lastSyncAt: settings.lastSyncAt,
      deviceId: settings.deviceId,
      clearPassword: false,
      syncPassphrase: '',
      hasSyncPassphrase: settings.clearSyncPassphrase
          ? false
          : settings.hasSyncPassphrase || settings.syncPassphrase.isNotEmpty,
      clearSyncPassphrase: false,
    );
  }

  @override
  Future<bool> testWebdavConnection(
    String url,
    String username,
    String? password,
  ) async {
    _maybeFail('testWebdavConnection');
    return true;
  }

  @override
  Future<SyncOutcome> runSync(SyncKind kind) async {
    syncKinds.add(kind);
    final gate = syncGate;
    if (gate != null) await gate.future;
    _maybeFail('runSync');
    return syncOutcome ??
        SyncOutcome(
          report: makeReport(status: SyncStatus.noChanges),
          localChanged: false,
          listsChanged: false,
        );
  }

  @override
  List<LunarDay> lunarDays(String start, int count) =>
      lunar?.call(start, count) ?? const [];

  @override
  Future<List<HolidayInfo>> fetchHolidays(int year) async {
    _maybeFail('fetchHolidays');
    return holidays[year] ?? const [];
  }

  /// 已保存的日历筛选（`null` = 全部）
  List<int>? storedCalendarFilter;

  @override
  Future<List<int>?> calendarFilter() async {
    _maybeFail('calendarFilter');
    return storedCalendarFilter;
  }

  /// 同 core `window_prefs::set_calendar_filter`：去掉不存在的清单、去重升序，为空时回到全部
  @override
  Future<List<int>?> setCalendarFilter(List<int>? filter) async {
    calls.add('setCalendarFilter');
    _maybeFail('setCalendarFilter');
    final ids = {for (final l in lists) l.id};
    final kept = filter == null
        ? null
        : ({...filter.where(ids.contains)}.toList()..sort());
    storedCalendarFilter = (kept == null || kept.isEmpty) ? null : kept;
    return storedCalendarFilter;
  }

  // ---- 提醒（简化：返回登记好的值；更接近 core 的模型见 reminder_scheduler_test.dart）----

  /// `upcomingReminders` 的返回值（按 limit 截断）
  List<UpcomingReminder> upcoming = [];

  /// 下一次 `settleDueReminders` 的返回值（返回后清空：结算过的不会再到期）
  List<UpcomingReminder> due = [];

  /// 每次结算传入的"系统已弹过"
  final List<List<ShownReminder>> settleCalls = [];

  @override
  Future<List<UpcomingReminder>> upcomingReminders(
    int withinDays,
    int limit,
  ) async {
    _maybeFail('upcomingReminders');
    return upcoming.take(limit).toList();
  }

  @override
  Future<List<UpcomingReminder>> settleDueReminders(
    List<ShownReminder> shown,
  ) async {
    _maybeFail('settleDueReminders');
    settleCalls.add(shown);
    final result = due;
    due = [];
    return result;
  }
}

/// 后台周期同步的假实现：只记调用
class FakeBackground implements BackgroundSyncScheduler {
  final List<String> calls = [];

  @override
  Future<void> schedule(Duration frequency) async =>
      calls.add('schedule ${frequency.inMinutes}');

  @override
  Future<void> cancel() async => calls.add('cancel');
}
