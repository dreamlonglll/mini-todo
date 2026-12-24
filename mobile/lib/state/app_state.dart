// 整个 App 共享的状态（PC `crates/app/src/state.rs` 的手机版）：清单与待办的本地副本、当前清单、每个清单的视图、
// 同步状态、日历筛选。写操作经这里转给 [TodoRepository]：能乐观更新的先改本地副本，失败回滚并把错误原样抛给调用方
// （调用方按场景加前缀提示）；成功后用返回值替换本地项，再校验 `changeSeq`（仅在发现外部并发改动时才整库重读）。
//
// 刷新：与 PC 一样轮询 `changeSeq`（5 秒），变了才 [reload]；App 回到前台也检查一次。[reload] 是单飞的：在途时新的调用
// 只记"补拉"；拉取期间发生本地写操作则丢弃结果并补拉（避免旧快照盖掉刚做的修改）。

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';

import '../data/model_ext.dart';
import '../data/repository.dart';
import '../logic/todo_logic.dart';

/// 视图模式（与 core `window_prefs` 的 `view_mode` 取值一致）
const String kViewList = 'list';
const String kViewQuadrant = 'quadrant';

class AppState extends ChangeNotifier {
  AppState(this.repo) : _currentListId = repo.defaultListId;

  final TodoRepository repo;

  List<TodoList> _lists = const [];
  List<TodoEntry> _entries = const [];
  int? _loadedSeq;
  bool _loaded = false;
  String? _loadError;
  String _imagesDir = '';
  int _currentListId;
  final Map<int, String> _viewModes = {};
  int _syncing = 0;
  SyncReport? _lastReport;
  String? _lastSyncError;
  List<int>? _calendarFilter;

  int _mutationSeq = 0;
  int _pendingSeqBudget = 0;
  bool _fetchInFlight = false;
  bool _fetchQueued = false;
  Completer<bool>? _fetch;
  bool _fetchFailing = false;
  Timer? _poll;
  bool _disposed = false;
  final StreamController<String> _errors = StreamController.broadcast();

  // 派生视图缓存：避免每次 build 重复扫描 / 排序全部待办
  int _dataRev = 0;
  int _calendarRev = 0;
  Map<int, TodoList>? _listByIdCache;
  Map<int, TodoEntry>? _entryByIdCache;
  final Map<int, List<Todo>> _pendingCache = {};
  final Map<int, List<Todo>> _completedCache = {};
  final Map<int, List<List<Todo>>> _quadrantsCache = {};
  List<int>? _effectiveCalendarFilterCache;
  bool _hasEffectiveCalendarFilterCache = false;
  List<Todo>? _calendarTodosCache;

  void _invalidateData() {
    _dataRev++;
    _listByIdCache = null;
    _entryByIdCache = null;
    _pendingCache.clear();
    _completedCache.clear();
    _quadrantsCache.clear();
    _invalidateCalendar();
  }

  void _invalidateCalendar() {
    _calendarRev++;
    _effectiveCalendarFilterCache = null;
    _hasEffectiveCalendarFilterCache = false;
    _calendarTodosCache = null;
  }

  void _setEntries(List<TodoEntry> entries) {
    _entries = List.unmodifiable(entries);
    _invalidateData();
  }

  void _setCalendarFilterValue(List<int>? filter) {
    _calendarFilter = filter;
    _invalidateCalendar();
  }

  // ------------------------------------------------------------------
  // 读
  // ------------------------------------------------------------------

  /// 待办 / 清单数据修订号（用于精细 `context.select`，不受同步转圈等无关字段影响）
  int get dataRev => _dataRev;

  /// 日历相关数据修订号（待办、清单或日历筛选变化时递增）
  int get calendarRev => _calendarRev;

  /// 第一次加载完成（成功或失败）
  bool get loaded => _loaded;

  /// 当前本地副本对应的变更计数（`changeSeq`）；变了 = 数据库里的待办 / 清单变了（本机写操作、同步、提醒推进）
  int? get loadedChangeSeq => _loadedSeq;

  /// 最近一次加载失败的提示（成功后清空）
  String? get loadError => _loadError;

  /// 后台出错的提示（加载失败等，连续失败只发第一次）；首页订阅后显示
  Stream<String> get errors => _errors.stream;

  String get imagesDir => _imagesDir;

  int get defaultListId => repo.defaultListId;

  /// 清单：默认清单排第一，其余按 (sortOrder, id)
  List<TodoList> get lists => _lists;

  List<TodoEntry> get entries => _entries;

  int get currentListId => _currentListId;

  TodoList? listById(int id) {
    final map = _listByIdCache ??= {for (final l in _lists) l.id: l};
    return map[id];
  }

  bool listExists(int id) => listById(id) != null;

  /// 清单名称（找不到时：默认清单按迁移种子的名字，其它为空）
  String listName(int id) =>
      listById(id)?.name ?? (id == defaultListId ? kDefaultListName : '');

  TodoEntry? entryOf(int todoId) {
    final map = _entryByIdCache ??= {for (final e in _entries) e.todo.id: e};
    return map[todoId];
  }

  Todo? todo(int id) => entryOf(id)?.todo;

  /// 待办的有效清单（core 算好的；本地副本里没有这条时按默认清单）
  int effectiveListIdOf(int todoId) =>
      entryOf(todoId)?.effectiveListId ?? defaultListId;

  /// 清单里的未完成待办，按 `sortOrder`（同序保持 core 的顺序）；按修订号缓存
  List<Todo> pendingIn(int listId) => _pendingCache.putIfAbsent(
    listId,
    () => List.unmodifiable(
      stableSortBy([
        for (final e in _entries)
          if (e.effectiveListId == listId && !e.todo.completed) e.todo,
      ], (t) => t.sortOrder),
    ),
  );

  /// 清单里的已完成待办（core 的顺序）；按修订号缓存
  List<Todo> completedIn(int listId) => _completedCache.putIfAbsent(
    listId,
    () => List.unmodifiable([
      for (final e in _entries)
        if (e.effectiveListId == listId && e.todo.completed) e.todo,
    ]),
  );

  /// 清单的四象限分组（仅未完成；下标 0..3 对应象限 1..4，非法象限归 1）；按修订号缓存
  List<List<Todo>> quadrantsIn(int listId) => _quadrantsCache.putIfAbsent(
    listId,
    () {
      final groups = List.generate(4, (_) => <Todo>[]);
      for (final t in pendingIn(listId)) {
        groups[quadrantIndex(t.quadrant)].add(t);
      }
      return List.unmodifiable([
        for (final g in groups) List<Todo>.unmodifiable(g),
      ]);
    },
  );

  int pendingCountIn(int listId) => pendingIn(listId).length;

  /// 清单的视图（`list` / `quadrant`；没读到时按列表）
  String viewModeOf(int listId) => _viewModes[listId] ?? kViewList;

  bool get syncing => _syncing > 0;

  SyncReport? get lastReport => _lastReport;

  String? get lastSyncError => _lastSyncError;

  /// 日历的清单筛选（`null` = 全部）：只算现有清单，空了按全部
  List<int>? get calendarFilter {
    if (!_hasEffectiveCalendarFilterCache) {
      final resolved = effectiveCalendarFilter(_calendarFilter, [
        for (final l in _lists) l.id,
      ]);
      _effectiveCalendarFilterCache = resolved == null
          ? null
          : List.unmodifiable(resolved);
      _hasEffectiveCalendarFilterCache = true;
    }
    return _effectiveCalendarFilterCache;
  }

  /// 日历显示的待办：所有清单（含已完成），按清单筛选；按修订号缓存
  List<Todo> calendarTodos() => _calendarTodosCache ??= List.unmodifiable(() {
    final filter = calendarFilter;
    if (filter == null) {
      return [for (final e in _entries) e.todo];
    }
    final allowed = filter.toSet();
    return [
      for (final e in _entries)
        if (allowed.contains(e.effectiveListId)) e.todo,
    ];
  }());

  // ------------------------------------------------------------------
  // 加载与刷新
  // ------------------------------------------------------------------

  /// 启动：图片目录、第一次加载、当前清单的视图
  Future<void> init() async {
    try {
      _imagesDir = await repo.imagesDir();
    } catch (e) {
      _emitError(errorText('读取图片目录失败', e));
    }
    await reload();
    await _ensureViewMode(_currentListId);
    try {
      _setCalendarFilterValue(await repo.calendarFilter());
      _notify();
    } catch (e) {
      _emitError(errorText('读取日历筛选失败', e));
    }
  }

  /// 重新读取全部数据（单飞；返回最终是否成功）
  Future<bool> reload() {
    final inFlight = _fetch;
    if (_fetchInFlight && inFlight != null) {
      _fetchQueued = true;
      return inFlight.future;
    }
    _fetchInFlight = true;
    final completer = Completer<bool>();
    _fetch = completer;
    () async {
      var ok = false;
      do {
        _fetchQueued = false;
        final start = _mutationSeq;
        try {
          final snapshot = await repo.loadSnapshot();
          if (_disposed) break;
          if (_mutationSeq != start) {
            // 拉取期间有本地写操作：结果可能是旧的，丢弃并补拉
            _fetchQueued = true;
          } else {
            _applySnapshot(snapshot);
            ok = true;
            _fetchFailing = false;
            _loadError = null;
          }
        } catch (e) {
          ok = false;
          _loadError = errorText('加载待办失败', e);
          if (!_fetchFailing) {
            _fetchFailing = true;
            _emitError(_loadError!);
          }
        }
      } while (_fetchQueued && !_disposed);
      _fetchInFlight = false;
      _loaded = true;
      _notify();
      completer.complete(ok);
    }();
    return completer.future;
  }

  /// 轮询一次：`changeSeq` 变了才 [reload]
  Future<void> refreshIfChanged() async {
    if (_fetchInFlight) return;
    final int seq;
    try {
      seq = await repo.changeSeq();
    } catch (_) {
      return;
    }
    if (seq != _loadedSeq && !_fetchInFlight && !_disposed) {
      await reload();
    }
  }

  void startPolling([Duration interval = const Duration(seconds: 5)]) {
    _poll?.cancel();
    _poll = Timer.periodic(interval, (_) => refreshIfChanged());
  }

  void stopPolling() {
    _poll?.cancel();
    _poll = null;
  }

  void _applySnapshot(Snapshot snapshot) {
    _loadedSeq = snapshot.changeSeq;
    _pendingSeqBudget = 0;
    _entries = List.unmodifiable(snapshot.todos);
    _setLists(snapshot.lists);
  }

  void _setLists(List<TodoList> lists) {
    final defaultId = defaultListId;
    final sorted = List<TodoList>.of(lists)
      ..sort((a, b) {
        if (a.id == defaultId) return b.id == defaultId ? 0 : -1;
        if (b.id == defaultId) return 1;
        final c = a.sortOrder.compareTo(b.sortOrder);
        return c != 0 ? c : a.id.compareTo(b.id);
      });
    _lists = List.unmodifiable(sorted);
    _invalidateData();
    if (!listExists(_currentListId)) {
      // 当前清单被删除（本机或同步）：回到默认清单
      _currentListId = defaultId;
    }
  }

  // ------------------------------------------------------------------
  // 当前清单与视图
  // ------------------------------------------------------------------

  Future<void> selectList(int id) async {
    if (!listExists(id)) return;
    _currentListId = id;
    _notify();
    await _ensureViewMode(id);
  }

  Future<void> _ensureViewMode(int listId) async {
    if (_viewModes.containsKey(listId)) return;
    try {
      final mode = await repo.listViewMode(listId);
      _viewModes[listId] = mode == kViewQuadrant ? kViewQuadrant : kViewList;
      _notify();
    } catch (e) {
      _emitError(errorText('读取视图设置失败', e));
    }
  }

  /// 切换清单的视图（先改本地，写库失败回滚并抛出）
  Future<void> setViewMode(int listId, String mode) async {
    final previous = _viewModes[listId];
    _viewModes[listId] = mode;
    _notify();
    try {
      await repo.setListViewMode(listId, mode);
    } catch (_) {
      if (previous == null) {
        _viewModes.remove(listId);
      } else {
        _viewModes[listId] = previous;
      }
      _notify();
      rethrow;
    }
  }

  // ------------------------------------------------------------------
  // 待办写操作
  // ------------------------------------------------------------------

  void _upsert(Todo todo, {int? effectiveListId}) {
    final list = List<TodoEntry>.of(_entries);
    final index = list.indexWhere((e) => e.todo.id == todo.id);
    if (index >= 0) {
      list[index] = TodoEntry(
        todo: todo,
        effectiveListId: effectiveListId ?? list[index].effectiveListId,
      );
    } else {
      // 新建的排在最前（core 的顺序：新建的在前），归属等下一次 reload 由 core 给出
      list.insert(
        0,
        TodoEntry(
          todo: todo,
          effectiveListId: effectiveListId ?? defaultListId,
        ),
      );
    }
    _setEntries(list);
  }

  /// 参与同步的数据写成功之后（待办、子任务、清单；不含视图、日历筛选这类设备本地数据）：自动同步据此去抖推送
  void Function()? onLocalWrite;

  /// 写成功后通知界面并同步 `changeSeq`：单条写操作已在内存更新为权威返回值，仅需轻查一次 `changeSeq`；
  /// 若发现增量超出本机写预算（例如同时发生了提醒结算或后台写入）或显式要求 `fullReload`，再整库重读。
  void _afterWrite({int maxSeqDelta = 1, bool fullReload = false}) {
    _notify();
    onLocalWrite?.call();
    if (fullReload || _loadedSeq == null) {
      unawaited(reload());
    } else {
      _pendingSeqBudget += math.max(1, maxSeqDelta);
      unawaited(_syncChangeSeq());
    }
  }

  Future<void> _syncChangeSeq() async {
    if (_fetchInFlight) return;
    final startMutation = _mutationSeq;
    final int seq;
    try {
      seq = await repo.changeSeq();
    } catch (_) {
      if (!_disposed) unawaited(reload());
      return;
    }
    if (_disposed || _fetchInFlight) return;
    if (_mutationSeq != startMutation) {
      // 期间又有新的本地写操作：交由后一次 `_syncChangeSeq` 统一对齐
      return;
    }
    final base = _loadedSeq;
    final budget = _pendingSeqBudget;
    _pendingSeqBudget = 0;
    if (base != null && seq >= base && seq <= base + budget) {
      if (seq != base) {
        _loadedSeq = seq;
        _notify();
      }
    } else {
      await reload();
    }
  }

  /// 新建待办（建到 `form.listId`）
  Future<CreatedTodo> createTodo(TodoForm form) async {
    _mutationSeq++;
    final created = await repo.createTodo(form);
    _upsert(
      created.todo,
      effectiveListId: listExists(form.listId) ? form.listId : defaultListId,
    );
    _afterWrite(maxSeqDelta: form.repeatEnabled ? 2 : 1);
    return created;
  }

  /// 保存对已有待办的编辑：只写与 `loaded`（加载时的整张表单）不同的字段；什么都没改时返回 `null`、没有写库
  Future<Todo?> saveTodo(int id, TodoForm form, TodoForm loaded) async {
    final existed = entryOf(id) != null;
    _mutationSeq++;
    final saved = await repo.saveTodo(id, form, loaded);
    if (saved == null) return null;
    _upsert(
      saved,
      effectiveListId: form.listId != loaded.listId
          ? (listExists(form.listId) ? form.listId : defaultListId)
          : null,
    );
    _afterWrite(maxSeqDelta: 1, fullReload: !existed);
    return saved;
  }

  /// 完成 / 重新打开（先改本地，失败回滚）
  Future<Todo> setCompleted(int id, bool completed) async {
    final before = entryOf(id);
    _mutationSeq++;
    if (before != null) {
      _upsert(before.todo.copyWith(completed: completed));
      _notify();
    }
    try {
      final updated = await repo.setTodoCompleted(id, completed);
      _upsert(updated);
      _afterWrite(maxSeqDelta: 1, fullReload: before == null);
      return updated;
    } catch (_) {
      if (before != null) _upsert(before.todo);
      _notify();
      rethrow;
    }
  }

  Future<Todo> toggleCompleted(int id) =>
      setCompleted(id, !(todo(id)?.completed ?? false));

  /// 改象限（四象限里拖到别的象限）；`color` 给出时同时改颜色。先改本地，失败回滚
  Future<Todo> setQuadrant(int id, int quadrant, String? color) async {
    final before = entryOf(id);
    _mutationSeq++;
    if (before != null) {
      _upsert(before.todo.copyWith(quadrant: quadrant, color: color));
      _notify();
    }
    try {
      final updated = await repo.setTodoQuadrant(id, quadrant, color);
      _upsert(updated);
      _afterWrite(maxSeqDelta: 1, fullReload: before == null);
      return updated;
    } catch (_) {
      if (before != null) _upsert(before.todo);
      _notify();
      rethrow;
    }
  }

  /// 移到别的清单（本地立即生效：从当前清单消失；失败改回去）
  Future<Todo> moveToList(int id, int listId) async {
    final before = entryOf(id);
    final effective = listExists(listId) ? listId : defaultListId;
    _mutationSeq++;
    if (before != null) {
      _upsert(
        before.todo.copyWith(listId: Nullable(listId)),
        effectiveListId: effective,
      );
      _notify();
    }
    try {
      final moved = await repo.moveTodoToList(id, listId);
      _upsert(moved, effectiveListId: effective);
      _afterWrite(maxSeqDelta: 1, fullReload: before == null);
      return moved;
    } catch (_) {
      if (before != null) {
        _upsert(before.todo, effectiveListId: before.effectiveListId);
      }
      _notify();
      rethrow;
    }
  }

  /// 删除（连带子任务）：本地先移除（左滑删除的行要立即离开列表），失败放回原位
  Future<void> deleteTodo(int id) async {
    final index = _entries.indexWhere((e) => e.todo.id == id);
    final before = index >= 0 ? _entries[index] : null;
    _mutationSeq++;
    if (before != null) {
      _setEntries(List.of(_entries)..removeAt(index));
      _notify();
    }
    try {
      await repo.deleteTodo(id);
      _afterWrite(
        maxSeqDelta: 1 + (before?.todo.subtasks.length ?? 0),
        fullReload: before == null,
      );
    } catch (_) {
      if (before != null && entryOf(id) == null) {
        final list = List.of(_entries);
        list.insert(index.clamp(0, list.length), before);
        _setEntries(list);
      }
      _notify();
      rethrow;
    }
  }

  /// 保存排序（下标即 `sortOrder`，只传一个清单的待办）。本地立即生效，失败重新读取
  Future<void> reorderTodos(List<int> ids) async {
    _mutationSeq++;
    final order = {for (var i = 0; i < ids.length; i++) ids[i]: i};
    _setEntries([
      for (final e in _entries)
        order.containsKey(e.todo.id)
            ? TodoEntry(
                todo: e.todo.copyWith(sortOrder: order[e.todo.id]),
                effectiveListId: e.effectiveListId,
              )
            : e,
    ]);
    _notify();
    try {
      await repo.reorderTodos(ids);
      _afterWrite(maxSeqDelta: math.max(1, ids.length));
    } catch (_) {
      unawaited(reload());
      rethrow;
    }
  }

  /// 置顶：移到本清单未完成待办的第一位
  Future<void> pinToTop(int id) {
    final listId = effectiveListIdOf(id);
    final ids = [for (final t in pendingIn(listId)) t.id]..remove(id);
    ids.insert(0, id);
    return reorderTodos(ids);
  }

  /// 只刷新一条待办（编辑页的子任务操作后）
  Future<Todo> reloadTodo(int id) async {
    final loaded = await repo.getTodo(id);
    _upsert(loaded);
    _notify();
    return loaded;
  }

  // ------------------------------------------------------------------
  // 子任务写操作（成功后同步到本地的父待办）
  // ------------------------------------------------------------------

  void _upsertSubtask(SubTask subtask) {
    final parent = entryOf(subtask.parentId);
    if (parent == null) return;
    final subtasks = List<SubTask>.of(parent.todo.subtasks);
    final index = subtasks.indexWhere((s) => s.id == subtask.id);
    if (index >= 0) {
      subtasks[index] = subtask;
    } else {
      subtasks.add(subtask);
    }
    subtasks.sort((a, b) {
      final c = a.sortOrder.compareTo(b.sortOrder);
      return c != 0 ? c : a.id.compareTo(b.id);
    });
    _upsert(parent.todo.copyWith(subtasks: subtasks));
  }

  Future<SubTask> createSubtask(
    int parentId,
    String title,
    String? content,
  ) async {
    _mutationSeq++;
    final created = await repo.createSubtask(parentId, title, content);
    _upsertSubtask(created);
    _afterWrite();
    return created;
  }

  Future<SubTask> updateSubtask(
    int id, {
    String? title,
    String? content,
    bool? completed,
  }) async {
    _mutationSeq++;
    final updated = await repo.updateSubtask(
      id,
      title: title,
      content: content,
      completed: completed,
    );
    _upsertSubtask(updated);
    _afterWrite();
    return updated;
  }

  Future<void> deleteSubtask(int id) async {
    _mutationSeq++;
    await repo.deleteSubtask(id);
    _setEntries([
      for (final e in _entries)
        e.todo.subtasks.any((s) => s.id == id)
            ? TodoEntry(
                todo: e.todo.copyWith(
                  subtasks: [
                    for (final s in e.todo.subtasks)
                      if (s.id != id) s,
                  ],
                ),
                effectiveListId: e.effectiveListId,
              )
            : e,
    ]);
    _afterWrite(maxSeqDelta: 1);
  }

  /// 子任务排序（下标即 `sortOrder`）；本地立即生效，失败重新读取
  Future<void> reorderSubtasks(List<int> ids) async {
    _mutationSeq++;
    final order = {for (var i = 0; i < ids.length; i++) ids[i]: i};
    _setEntries([
      for (final e in _entries)
        e.todo.subtasks.any((s) => order.containsKey(s.id))
            ? TodoEntry(
                todo: e.todo.copyWith(
                  subtasks: stableSortBy([
                    for (final s in e.todo.subtasks)
                      order.containsKey(s.id)
                          ? s.copyWith(sortOrder: order[s.id])
                          : s,
                  ], (s) => s.sortOrder),
                ),
                effectiveListId: e.effectiveListId,
              )
            : e,
    ]);
    _notify();
    try {
      await repo.reorderSubtasks(ids);
      _afterWrite(maxSeqDelta: math.max(1, ids.length));
    } catch (_) {
      unawaited(reload());
      rethrow;
    }
  }

  // ------------------------------------------------------------------
  // 清单写操作
  // ------------------------------------------------------------------

  Future<TodoList> createList(String name) async {
    _mutationSeq++;
    final created = await repo.createList(name);
    _setLists([..._lists.where((l) => l.id != created.id), created]);
    _viewModes[created.id] = kViewList;
    _afterWrite();
    return created;
  }

  Future<TodoList> renameList(int id, String name) async {
    _mutationSeq++;
    final renamed = await repo.renameList(id, name);
    _setLists([for (final l in _lists) l.id == id ? renamed : l]);
    _afterWrite();
    return renamed;
  }

  /// 删除清单（其下待办移到默认清单）；当前清单被删时回到默认清单。返回移动的待办数
  Future<int> deleteList(int id) async {
    _mutationSeq++;
    final moved = await repo.deleteList(id);
    _setLists([
      for (final l in _lists)
        if (l.id != id) l,
    ]);
    _viewModes.remove(id);
    _setEntries([
      for (final e in _entries)
        e.effectiveListId == id
            ? TodoEntry(todo: e.todo, effectiveListId: defaultListId)
            : e,
    ]);
    _afterWrite(fullReload: true);
    return moved;
  }

  // ------------------------------------------------------------------
  // 日历筛选（设备本地，存在 core `window_prefs` 的 `calendar` 记录里，不同步）
  // ------------------------------------------------------------------

  /// 最近一次保存的序号：连续点几下时只采纳最后一次保存的结果
  int _calendarFilterSaveSeq = 0;

  void toggleCalendarFilter(int listId) {
    _setCalendarFilterValue(
      nextCalendarFilter(calendarFilter, [for (final l in _lists) l.id], listId),
    );
    _notify();
    unawaited(_saveCalendarFilter());
  }

  void showAllListsInCalendar() {
    _setCalendarFilterValue(null);
    _notify();
    unawaited(_saveCalendarFilter());
  }

  /// 先改本地再保存；保存失败只提示（本次运行内仍按新的筛选显示）
  Future<void> _saveCalendarFilter() async {
    final seq = ++_calendarFilterSaveSeq;
    try {
      final saved = await repo.setCalendarFilter(_calendarFilter);
      if (seq == _calendarFilterSaveSeq) {
        _setCalendarFilterValue(saved);
        _notify();
      }
    } catch (e) {
      _emitError(errorText('保存日历筛选失败', e));
    }
  }

  // ------------------------------------------------------------------
  // 同步
  // ------------------------------------------------------------------

  /// 执行一次同步；本地数据有变化时重新读取。错误原样抛出（含 `同步正在进行中`）
  Future<SyncOutcome> runSync(SyncKind kind) async {
    _syncing++;
    _notify();
    try {
      final outcome = await repo.runSync(kind);
      _lastReport = outcome.report;
      _lastSyncError = null;
      if (outcome.localChanged || outcome.listsChanged) {
        await reload();
      }
      return outcome;
    } catch (e) {
      if (!isSyncBusyError(e)) _lastSyncError = errorDetail(e);
      rethrow;
    } finally {
      _syncing--;
      _notify();
    }
  }

  // ------------------------------------------------------------------

  /// 后台出错的提示（自动同步失败等），经 [errors] 显示在首页
  void reportError(String text) => _emitError(text);

  void _emitError(String text) {
    if (!_disposed) _errors.add(text);
  }

  void _notify() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    stopPolling();
    _errors.close();
    super.dispose();
  }
}
