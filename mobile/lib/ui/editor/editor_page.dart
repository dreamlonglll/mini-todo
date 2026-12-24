// 待办详情 / 编辑页（PC `windows/editor/` 的手机版，全屏页面）。
//
// | 形态 | 条件 | 标题 | 内容 | 子任务 |
// |---|---|---|---|---|
// | 只读详情 | 已有待办、从列表点进来 | 待办详情 | 标题 + 徽章 + Markdown 渲染 | 可勾选、拖动排序、查看 |
// | 编辑已有 | 详情里点「编辑」 | 编辑待办 | 表单 | 全功能（直接写库） |
// | 新建 | 没有 id | 新建待办 | 表单（标题自动聚焦） | 暂存在内存，待办保存成功后逐个建 |
//
// 保存规则同 PC `editor/save.rs`：防重入；空标题拦下；新建 → `createTodo`（重复提醒没保存上时提示并原地切成"编辑该待办"，
// 再点保存走更新、不会重复建）→ 逐个建暂存子任务（失败即停，剩下的下次保存重试）；编辑 → `saveTodo(id, 表单, 加载时的整张表单)`，
// 只写改过的字段（改没改在 Rust 里判断）。有未保存修改时返回要确认，无未保存修改允许原生预测性返回。
// 编辑中点「完成任务」/「重新打开」而有未保存的修改：按同一条路径先存下来再标，不弹确认；没存成就不标、留在页面里。
//
// 页面开着时这条待办可能在别处被改（同步、提醒到点）：`AppState.loadedChangeSeq` 变了，只读详情整个换成新内容；编辑中只刷新
// 子任务与完成状态，不动表单（不打断输入）。点「编辑」先重读一次。被别处删掉时保持现在显示的内容。

import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../data/model_ext.dart';
import '../../data/repository.dart';
import '../../logic/datetime.dart';
import '../../logic/markdown_refs.dart';
import '../../logic/todo_logic.dart';
import '../../state/app_state.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import '../markdown/markdown_actions.dart';
import '../markdown/markdown_field.dart';
import '../markdown/markdown_view.dart';
import '../motion.dart';
import '../theme.dart';
import 'editor_widgets.dart';
import 'subtask_page.dart';

/// 新建待办的预设（打开方带来的初始值，算作表单的初始基线：没改过就返回不弹确认）
class NewTodoPreset {
  const NewTodoPreset({required this.listId, this.quadrant, this.startTime});

  /// 「清单」预选的清单（已经不在了时建到默认清单）
  final int listId;

  /// 预选的象限（1~4，其它值忽略；颜色按"在表单里点了这个象限"的规则跟着变）
  final int? quadrant;

  /// 开始时间（规范存储格式）
  final String? startTime;
}

/// 打开详情（`todoId` 有值，默认只读）或新建（`preset`）
Future<void> openTodoEditor(
  BuildContext context, {
  int? todoId,
  NewTodoPreset? preset,
  bool edit = false,
}) => Navigator.of(context).push(
  MaterialPageRoute<void>(
    builder: (_) =>
        EditorPage(todoId: todoId, preset: preset, startInEdit: edit),
  ),
);

/// 新建待办里暂存的子任务
class DraftSubtask {
  DraftSubtask(this.id, this.title);

  /// 本地 id（负数）
  final int id;
  String title;
  String? content;
  bool completed = false;
}

class EditorPage extends StatefulWidget {
  const EditorPage({
    super.key,
    this.todoId,
    this.preset,
    this.startInEdit = false,
  });

  final int? todoId;
  final NewTodoPreset? preset;
  final bool startInEdit;

  @override
  State<EditorPage> createState() => _EditorPageState();
}

class _EditorPageState extends State<EditorPage> {
  late final AppState _state = context.read<AppState>();

  // ---- 身份与模式 ----
  int? _todoId;
  late bool _viewMode;
  Todo? _todo;
  bool _loading = false;

  // ---- 表单 ----
  final TextEditingController _title = TextEditingController();
  final TextEditingController _desc = TextEditingController();
  final TextEditingController _addSubtask = TextEditingController();
  final GlobalKey _titleKey = GlobalKey();
  String? _titleError;
  String _color = kDefaultTodoColor;
  int _quadrant = 4;
  late int _listId;

  int _notifyBefore = 15;
  bool _customBefore = false;
  int _customBeforeValue = 15;
  DateTime? _notifyDate;
  HourMinute? _notifyTime;
  DateTime? _startDate;
  HourMinute? _startTime;
  DateTime? _endDate;
  HourMinute? _endTime;
  bool _repeatEnabled = false;
  RepeatType _repeatType = RepeatType.daily;
  int _repeatInterval = 1;
  List<int> _weekdays = [];
  int _monthDay = 1;

  /// 加载完（新建：填好预设）那一刻的整张表单。与它不同 = 有未保存的修改；保存已有待办时只写不同的字段。`listId` 是预选的
  /// 清单：新建 = 打开方的清单，已有待办 = 加载时的有效清单（归属未知的预选默认清单，没改就不能写成它）
  late TodoForm _loaded;

  /// 上次看到的 `AppState.loadedChangeSeq`
  int? _seenSeq;
  bool _enteringEdit = false;
  bool _hasUnsavedChanges = false;
  bool _saving = false;
  bool _updatingComplete = false;

  /// 正在保存或标完成：两者做完都会关页，不能同时进行
  bool get _busy => _saving || _updatingComplete;

  // ---- 子任务 ----
  final List<DraftSubtask> _drafts = [];
  int _draftSeq = 0;

  bool get _isEdit => _todoId != null;

  @override
  void initState() {
    super.initState();
    _todoId = widget.todoId;
    _viewMode = _todoId != null && !widget.startInEdit;
    final preset = widget.preset;
    if (_todoId != null) {
      _listId = _state.effectiveListIdOf(_todoId!);
      _todo = _state.todo(_todoId!);
      _loading = true;
    } else {
      final wanted = preset?.listId ?? _state.currentListId;
      _listId = _state.listExists(wanted) ? wanted : _state.defaultListId;
      final (quadrant, color) = presetQuadrantColor(preset?.quadrant);
      _quadrant = quadrant;
      _color = color;
      final start = splitDateTime(preset?.startTime, DateTimeKind.start);
      if (start != null) {
        _startDate = start.date;
        _startTime = start.time;
      }
    }
    _loaded = _form();
    _seenSeq = _state.loadedChangeSeq;
    _title.addListener(_syncDirtyFlag);
    _desc.addListener(_syncDirtyFlag);
    _addSubtask.addListener(_syncDirtyFlag);
    _state.addListener(_onStateChanged);
    if (_todoId != null) _load();
  }

  @override
  void dispose() {
    _state.removeListener(_onStateChanged);
    _title.removeListener(_syncDirtyFlag);
    _desc.removeListener(_syncDirtyFlag);
    _addSubtask.removeListener(_syncDirtyFlag);
    _title.dispose();
    _desc.dispose();
    _addSubtask.dispose();
    super.dispose();
  }

  void _syncDirtyFlag() {
    if (!mounted) return;
    final dirty = _unsaved;
    if (dirty != _hasUnsavedChanges) {
      setState(() => _hasUnsavedChanges = dirty);
    }
  }

  void _setForm(VoidCallback fn) {
    setState(() {
      fn();
      _hasUnsavedChanges = _unsaved;
    });
  }

  // ------------------------------------------------------------------
  // 加载
  // ------------------------------------------------------------------

  Future<void> _load() async {
    final id = _todoId!;
    try {
      final todo = await _state.repo.getTodo(id);
      if (!mounted) return;
      setState(() {
        _loading = false;
        _show(todo);
      });
      // 读的时候库又变了：补看一次
      _followState();
    } catch (e) {
      if (!mounted) return;
      setState(() => _loading = false);
      showError(context, '加载待办失败', e);
    }
  }

  /// 只读详情的「编辑」：先读最新的再进编辑态，读不到就留在只读
  Future<void> _beginEdit() async {
    if (_enteringEdit) return;
    _enteringEdit = true;
    try {
      final todo = await _state.repo.getTodo(_todoId!);
      if (!mounted) return;
      setState(() {
        _show(todo);
        _viewMode = false;
        _hasUnsavedChanges = _unsaved;
      });
    } catch (e) {
      if (mounted) showError(context, '加载待办失败', e);
    } finally {
      _enteringEdit = false;
    }
  }

  /// 本页改了子任务之后重读这条：编辑中只刷新子任务、完成态，不重建表单
  Future<void> _refreshTodo() async {
    final id = _todoId;
    if (id == null) return;
    try {
      final todo = await _state.reloadTodo(id);
      if (mounted) setState(() => _apply(todo));
    } catch (e) {
      if (mounted) showError(context, '加载待办失败', e);
    }
  }

  /// 换成新读到的内容：只读时整页都换，编辑中表单不动
  void _apply(Todo todo) {
    if (_viewMode) {
      _show(todo);
    } else {
      _todo = todo;
    }
  }

  /// 按 `todo` 重填表单，并重拍「加载时的值」
  void _show(Todo todo) {
    _fill(todo);
    _todo = todo;
    _loaded = _form();
    _hasUnsavedChanges = _unsaved;
  }

  void _fill(Todo todo) {
    _title.text = todo.title;
    _desc.text = todo.description ?? '';
    _color = todo.color;
    _quadrant = todo.quadrant;
    // 有效清单（core 给的）；没改就不提交
    _listId = _state.effectiveListIdOf(todo.id);
    _notifyBefore = todo.notifyBefore;
    final notify = splitDateTime(todo.notifyAt, DateTimeKind.notify);
    _notifyDate = notify?.date;
    _notifyTime = notify?.time;
    final start = splitDateTime(todo.startTime, DateTimeKind.start);
    _startDate = start?.date;
    _startTime = start?.time;
    final end = splitDateTime(todo.endTime, DateTimeKind.end);
    _endDate = end?.date;
    _endTime = end?.time;
    _customBefore = ![0, 5, 15, 30, 60].contains(todo.notifyBefore);
    if (_customBefore) _customBeforeValue = todo.notifyBefore.clamp(1, 1440);
    _repeatEnabled = todo.repeatEnabled;
    _repeatType = RepeatType.parse(todo.repeatType) ?? RepeatType.daily;
    _repeatInterval = todo.repeatInterval > 0 ? todo.repeatInterval : 1;
    _weekdays = parseWeekdays(todo.repeatWeekdays);
    _monthDay = (todo.repeatMonthDay ?? 0) > 0 ? todo.repeatMonthDay! : 1;
  }

  /// 新建 / 保存成功后视为"编辑该待办"；`saved` = 已经写进库的表单值，之后再保存只写与它不同的
  void _enterEditState(Todo todo, TodoForm saved) {
    _todoId = todo.id;
    _todo = todo;
    _loaded = saved;
    _hasUnsavedChanges = _dirty;
  }

  /// 清单列表或待办变了：库里的数据变了就跟上（[_followState]）；选中 / 预选的清单被删除时退回；只读详情跟着待办现在的有效清单
  void _onStateChanged() {
    if (!mounted) return;
    _followState();
    int selected, original;
    final id = _todoId;
    if (_viewMode && id != null && _state.entryOf(id) != null) {
      selected = original = _state.effectiveListIdOf(id);
    } else {
      (selected, original) = reconcileListChoice(
        _listId,
        _loaded.listId,
        _state.listExists,
      );
    }
    if (selected != _listId || original != _loaded.listId) {
      _setForm(() {
        _listId = selected;
        // 预选的清单被删除、两者一起回到默认清单时不算修改
        _loaded = _loaded.withListId(original);
      });
    } else {
      // 清单改名等：重画名字
      setState(() {});
    }
  }

  /// `loadedChangeSeq` 变了（同步、提醒推进、本机写操作）：换成本地副本里最新的内容。正在读这条时先不动，读完再看
  void _followState() {
    final id = _todoId;
    final seq = _state.loadedChangeSeq;
    if (id == null || _loading || seq == _seenSeq) return;
    _seenSeq = seq;
    // 被别处删掉了：保持现在显示的内容
    final latest = _state.todo(id);
    if (latest != null) setState(() => _apply(latest));
  }

  // ------------------------------------------------------------------
  // 表单派生值
  // ------------------------------------------------------------------

  String? get _formNotifyAt =>
      composeDateTime(_notifyDate, _notifyTime, DateTimeKind.notify);
  String? get _formStart =>
      composeDateTime(_startDate, _startTime, DateTimeKind.start);
  String? get _formEnd => composeDateTime(_endDate, _endTime, DateTimeKind.end);
  int get _effectiveBefore =>
      _customBefore ? _customBeforeValue : _notifyBefore;

  /// 有未保存的修改（含还没建成的暂存子任务）
  bool get _dirty => _hasPendingSubtasks || !_form().sameAs(_loaded);

  /// 还没建成的子任务：暂存的，或「添加子任务」框里键入了还没添加的（保存时一起建）
  bool get _hasPendingSubtasks => _drafts.isNotEmpty || _hasTypedSubtask;

  bool get _hasTypedSubtask => _addSubtask.text.trim().isNotEmpty;

  /// 现在返回会丢东西
  bool get _unsaved => !_viewMode && _dirty;

  TodoForm _form() => TodoForm(
    title: _title.text,
    description: toStorageMarkdown(_desc.text),
    color: _color,
    quadrant: _quadrant,
    listId: _listId,
    notifyAt: _formNotifyAt,
    notifyBefore: _effectiveBefore,
    startTime: _formStart,
    endTime: _formEnd,
    repeatEnabled: _repeatEnabled,
    repeatType: _repeatType.value,
    repeatInterval: _repeatInterval,
    // 点选的先后不算修改
    repeatWeekdays: Int32List.fromList(_weekdays)..sort(),
    repeatMonthDay: _monthDay,
  );

  // ------------------------------------------------------------------
  // 保存 / 完成 / 删除 / 关闭
  // ------------------------------------------------------------------

  Future<void> _save() async {
    if (_busy || !_checkTitle()) return;
    setState(() => _saving = true);
    final id = _todoId;
    if (id == null) {
      await _saveNew(_form());
    } else {
      await _saveExisting(id);
    }
    if (mounted) setState(() => _saving = false);
  }

  /// 标题不能为空：在标题框下面提示，并滚到看得见的地方（底部的按钮在任何滚动位置都能点）
  bool _checkTitle() {
    final ok = _title.text.trim().isNotEmpty;
    setState(() => _titleError = ok ? null : '请输入待办标题');
    final field = _titleKey.currentContext;
    if (!ok && field != null) {
      unawaited(Scrollable.ensureVisible(field, duration: AppMotion.fast));
    }
    return ok;
  }

  Future<void> _saveNew(TodoForm form) async {
    final CreatedTodo created;
    try {
      created = await _state.createTodo(form);
    } catch (e) {
      if (mounted) showError(context, '创建待办失败', e);
      return;
    }
    if (!mounted) return;
    var ok = true;
    final repeatError = created.repeatError;
    if (repeatError != null) {
      ok = false;
      showError(context, '待办已创建，但重复提醒未保存，请点击「保存」重试', repeatError);
    }
    if (ok) ok = await _flushPending(created.todo.id);
    if (!mounted) return;
    if (!ok) {
      // 页面留着并变成"编辑待办"，再点保存走更新分支、不会重复建待办
      setState(() => _enterEditState(created.todo, created.saved));
      await _refreshTodo();
      return;
    }
    showMessage(context, '待办已创建', kind: MessageKind.success);
    Navigator.of(context).pop();
  }

  Future<void> _saveExisting(int id) async {
    final wrote = await _persist(id);
    if (wrote == null || !mounted) return;
    // 什么都没改：没有写库，直接关闭
    if (wrote) showMessage(context, '待办已保存', kind: MessageKind.success);
    Navigator.of(context).pop();
  }

  /// 把表单与暂存的子任务写进库，页面留着。返回有没有写过东西；没写成时返回 `null`（已提示，没写进去的还在页面里）
  Future<bool?> _persist(int id) async {
    final form = _form();
    final Todo? updated;
    try {
      updated = await _state.saveTodo(id, form, _loaded);
    } catch (e) {
      if (mounted) showError(context, '保存待办失败', e);
      return null;
    }
    if (!mounted) return null;
    if (updated != null) {
      final todo = updated;
      setState(() => _enterEditState(todo, form));
    }
    final hadPending = _hasPendingSubtasks;
    if (hadPending && !await _flushPending(id)) {
      await _refreshTodo();
      return null;
    }
    return updated != null || hadPending;
  }

  /// 暂存子任务按顺序逐个建：成功一个移除一个，失败即停（剩下的下次保存重试）。「添加子任务」框里键入了还没添加的也算一条，排在最后
  Future<bool> _flushPending(int parentId) async {
    _stashTypedSubtask();
    for (final draft in List<DraftSubtask>.of(_drafts)) {
      try {
        final content = draft.content;
        final created = await _state.createSubtask(
          parentId,
          draft.title,
          content == null || content.isEmpty
              ? null
              : toStorageMarkdown(content),
        );
        if (mounted) _setForm(() => _drafts.remove(draft));
        if (draft.completed) {
          try {
            await _state.updateSubtask(created.id, completed: true);
          } catch (_) {
            // 完成态没保存上不影响后续（同 PC：只记日志）
          }
        }
      } catch (e) {
        if (mounted) {
          showError(context, '${_drafts.length} 个子任务未能创建，请点击「保存」重试', e);
        }
        return false;
      }
    }
    return true;
  }

  /// 「完成任务」/「重新打开」：编辑中有没保存的修改就先存下来，存成了才标
  Future<void> _setCompleted(bool completed) async {
    final id = _todoId;
    if (id == null || _busy || _todo?.completed == completed) return;
    final dirty = !_viewMode && _dirty;
    if (dirty && !_checkTitle()) return;
    setState(() => _updatingComplete = true);
    var saved = false;
    try {
      if (dirty) {
        final wrote = await _persist(id);
        if (wrote == null) return;
        saved = wrote;
      }
      await _state.setCompleted(id, completed);
      if (!mounted) return;
      if (saved) {
        showMessage(
          context,
          completed ? '修改已保存，待办已完成' : '修改已保存，待办已重新打开',
          kind: MessageKind.success,
        );
      }
      Navigator.of(context).pop();
    } catch (e) {
      if (!mounted) return;
      final failed = completed ? '标记完成失败' : '重新打开失败';
      showError(context, saved ? '修改已保存，但$failed' : failed, e);
    } finally {
      if (mounted) setState(() => _updatingComplete = false);
    }
  }

  Future<void> _delete() async {
    final id = _todoId;
    if (id == null) return;
    final ok = await confirmDialog(
      context,
      title: '删除确认',
      message: '确定要删除待办"${_title.text}"吗？',
      confirmText: '删除',
      danger: true,
    );
    if (!ok || !mounted) return;
    try {
      await _state.deleteTodo(id);
      if (mounted) Navigator.of(context).pop();
    } catch (e) {
      if (mounted) showError(context, '删除待办失败', e);
    }
  }

  Future<void> _onPop(bool didPop) async {
    if (didPop) return;
    if (_unsaved) {
      final discard = await confirmDialog(
        context,
        title: '放弃修改',
        message: '有未保存的修改，确定放弃并关闭吗？',
        confirmText: '放弃',
        cancelText: '继续编辑',
        danger: true,
      );
      if (!discard || !mounted) return;
    }
    Navigator.of(context).pop();
  }

  // ------------------------------------------------------------------
  // 子任务
  // ------------------------------------------------------------------

  /// 显示的子任务：已有待办 → 库里的；新建 → 暂存的
  List<({int id, String title, String? content, bool completed})>
  get _subtaskRows {
    final todo = _todo;
    if (_isEdit && todo != null) {
      return [
        for (final s in stableSortBy(todo.subtasks, (s) => s.sortOrder))
          (
            id: s.id,
            title: s.title,
            content: s.content,
            completed: s.completed,
          ),
      ];
    }
    if (_isEdit) return const [];
    return [
      for (final d in _drafts)
        (id: d.id, title: d.title, content: d.content, completed: d.completed),
    ];
  }

  DraftSubtask? _draft(int id) {
    for (final d in _drafts) {
      if (d.id == id) return d;
    }
    return null;
  }

  /// 「添加子任务」框里的文字变成一条暂存子任务
  void _stashTypedSubtask() {
    final title = _addSubtask.text.trim();
    if (title.isEmpty) return;
    _setForm(() {
      _drafts.add(DraftSubtask(--_draftSeq, title));
      _addSubtask.clear();
    });
  }

  Future<void> _addSubtaskFromInput() async {
    final title = _addSubtask.text.trim();
    if (title.isEmpty) return;
    HapticFeedback.lightImpact();
    final parentId = _todoId;
    if (parentId == null) {
      _stashTypedSubtask();
      return;
    }
    // 马上清空：正在写库时再点一次「添加」、点「保存」不会重复建
    _addSubtask.clear();
    try {
      await _state.createSubtask(parentId, title, null);
      await _refreshTodo();
    } catch (e) {
      if (!mounted) return;
      // 没建成：文字放回输入框（这期间又键入了别的就不覆盖）
      if (!_hasTypedSubtask) _addSubtask.text = title;
      showError(context, '添加子任务失败', e);
    }
  }

  Future<void> _toggleSubtask(int id, bool completed) async {
    HapticFeedback.lightImpact();
    if (!_isEdit) {
      _setForm(() => _draft(id)?.completed = !completed);
      return;
    }
    try {
      await _state.updateSubtask(id, completed: !completed);
      await _refreshTodo();
    } catch (e) {
      if (mounted) showError(context, '更新子任务失败', e);
    }
  }

  Future<void> _deleteSubtask(int id, String title) async {
    final ok = await confirmDialog(
      context,
      title: '删除确认',
      message: '确定删除子任务"$title"吗？',
      confirmText: '删除',
      danger: true,
    );
    if (!ok || !mounted) return;
    if (!_isEdit) {
      _setForm(() => _drafts.removeWhere((d) => d.id == id));
      return;
    }
    try {
      await _state.deleteSubtask(id);
      await _refreshTodo();
    } catch (e) {
      if (mounted) showError(context, '删除子任务失败', e);
    }
  }

  Future<void> _reorderSubtasks(int oldIndex, int newIndex) async {
    final rows = _subtaskRows;
    final order = moveTo(
      [for (final r in rows) r.id],
      rows[oldIndex].id,
      newIndex,
    );
    if (!_isEdit) {
      _setForm(() {
        final byId = {for (final d in _drafts) d.id: d};
        _drafts
          ..clear()
          ..addAll(order.map((id) => byId[id]!));
      });
      return;
    }
    // 本地立即生效，失败回到库里的顺序
    final todo = _todo;
    if (todo != null) {
      setState(() {
        _todo = todo.copyWith(
          subtasks: [
            for (var i = 0; i < order.length; i++)
              todo.subtasks
                  .firstWhere((s) => s.id == order[i])
                  .copyWith(sortOrder: i),
          ],
        );
      });
    }
    try {
      await _state.reorderSubtasks(order);
    } catch (e) {
      if (!mounted) return;
      showError(context, '子任务排序保存失败', e);
      await _refreshTodo();
    }
  }

  Future<void> _openSubtask(
    ({int id, String title, String? content, bool completed}) row, {
    required bool edit,
  }) async {
    final editable = !_viewMode;
    final parentId = _todoId;
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => SubtaskPage(
          title: row.title,
          content: row.content,
          edit: edit && editable,
          latest: parentId == null
              ? null
              : () => _contentOf(_state.todo(parentId), row.id),
          reload: parentId == null
              ? null
              : () async =>
                    _contentOf(await _state.reloadTodo(parentId), row.id),
          onSave: !editable
              ? null
              : ({title, content}) async {
                  if (!_isEdit) {
                    final draft = _draft(row.id);
                    if (draft != null) {
                      _setForm(() {
                        if (title != null) draft.title = title;
                        if (content != null) {
                          draft.content = content.isEmpty ? null : content;
                        }
                      });
                    }
                    return true;
                  }
                  try {
                    await _state.updateSubtask(
                      row.id,
                      title: title,
                      content: content,
                    );
                    await _refreshTodo();
                    return true;
                  } catch (e) {
                    if (mounted) showError(context, '保存子任务失败', e);
                    return false;
                  }
                },
        ),
      ),
    );
  }

  /// 待办里某条子任务的内容（没有这条时 `null`）
  static SubtaskContent? _contentOf(Todo? todo, int subtaskId) {
    for (final s in todo?.subtasks ?? const <SubTask>[]) {
      if (s.id == subtaskId) return (title: s.title, content: s.content);
    }
    return null;
  }

  // ------------------------------------------------------------------
  // 界面
  // ------------------------------------------------------------------

  String get _headerTitle => _viewMode
      ? '待办详情'
      : _isEdit
      ? '编辑待办'
      : '新建待办';

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    final reduce = MediaQuery.disableAnimationsOf(context);
    final actions = <Widget>[
      if (_viewMode && !_loading)
        TextButton.icon(
          onPressed: () {
            HapticFeedback.selectionClick();
            _beginEdit();
          },
          icon: const EpIcon(Ep.edit, size: 16, color: kPrimary),
          label: const Text('编辑'),
        ),
      if (!_viewMode)
        TextButton(
          onPressed: _busy || _loading ? null : _save,
          child: _saving
              ? const SizedBox(
                  width: 16,
                  height: 16,
                  child: CircularProgressIndicator(strokeWidth: 2),
                )
              : Text(_isEdit ? '保存' : '创建'),
        ),
      if (_isEdit)
        PopupMenuButton<String>(
          tooltip: '更多',
          icon: const EpIcon(Ep.moreFilled),
          onSelected: (value) {
            if (value == 'delete') _delete();
          },
          itemBuilder: (_) => const [
            PopupMenuItem(
              value: 'delete',
              child: Text('删除待办', style: TextStyle(color: kDanger)),
            ),
          ],
        ),
      const SizedBox(width: 4),
    ];
    final Widget body;
    if (_loading) {
      body = const Center(child: CircularProgressIndicator());
    } else {
      body = CustomScrollView(
        slivers: [
          SliverPadding(
            padding: const EdgeInsets.fromLTRB(16, 12, 16, 0),
            sliver: SliverToBoxAdapter(
              child: AnimatedSwitcher(
                duration: reduce ? Duration.zero : AppMotion.medium,
                switchInCurve: AppMotion.standard,
                transitionBuilder: (child, anim) => reduce
                    ? child
                    : FadeTransition(
                        opacity: anim,
                        child: SlideTransition(
                          position: Tween<Offset>(
                            begin: const Offset(0, 0.02),
                            end: Offset.zero,
                          ).animate(anim),
                          child: child,
                        ),
                      ),
                child: KeyedSubtree(
                  key: ValueKey(_viewMode ? 'view' : 'form'),
                  child: _viewMode ? _buildView(colors) : _buildForm(colors),
                ),
              ),
            ),
          ),
          ..._buildSubtaskSlivers(colors, reduce),
          const SliverToBoxAdapter(child: SizedBox(height: 32)),
        ],
      );
    }
    final todo = _todo;
    final actionColor = (todo?.completed ?? false) ? kWarning : kSuccess;
    return PopScope(
      canPop: !_hasUnsavedChanges,
      onPopInvokedWithResult: (didPop, _) => _onPop(didPop),
      child: Scaffold(
        appBar: AppBar(
          title: AnimatedSwitcher(
            duration: reduce ? Duration.zero : AppMotion.fast,
            layoutBuilder: (current, previous) => Stack(
              alignment: Alignment.centerLeft,
              children: [...previous, ?current],
            ),
            child: Text(_headerTitle, key: ValueKey(_headerTitle)),
          ),
          actions: actions,
        ),
        body: body,
        bottomNavigationBar: _isEdit && todo != null && !_loading
            ? Container(
                decoration: BoxDecoration(
                  color: colors.background,
                  border: Border(
                    top: BorderSide(color: colors.dividerSubtle, width: 0.8),
                  ),
                ),
                child: SafeArea(
                  child: Padding(
                    padding: const EdgeInsets.fromLTRB(16, 10, 16, 10),
                    child: TapScale(
                      haptic: true,
                      child: OutlinedButton.icon(
                        style: OutlinedButton.styleFrom(
                          foregroundColor: actionColor,
                          backgroundColor: actionColor.withValues(alpha: 0.08),
                          side: BorderSide(
                            color: actionColor.withValues(alpha: 0.45),
                          ),
                          shape: RoundedRectangleBorder(
                            borderRadius: BorderRadius.circular(Radii.lg),
                          ),
                          minimumSize: const Size.fromHeight(46),
                        ),
                        onPressed: _busy
                            ? null
                            : () => _setCompleted(!todo.completed),
                        icon: EpIcon(
                          todo.completed ? Ep.refreshLeft : Ep.circleCheck,
                          size: 16,
                          color: actionColor,
                        ),
                        label: Text(
                          todo.completed ? '重新打开' : '完成任务',
                          style: const TextStyle(fontWeight: FontWeight.w600),
                        ),
                      ),
                    ),
                  ),
                ),
              )
            : null,
      ),
    );
  }

  // ---- 只读详情 ----

  Widget _buildView(AppColors colors) {
    final completed = _todo?.completed ?? false;
    final quadrant = quadrantInfo(_quadrant);
    final qColor = Color(quadrant.argb);
    final notify = notifyStatusText(
      _repeatEnabled
          ? RepeatSummary(_repeatType, _repeatInterval, _weekdays, _monthDay)
          : null,
      _formNotifyAt,
      _effectiveBefore,
    );
    final range = [
      if (_formStart != null)
        '开始 ${formatYmdHm(parseLocalDateTime(_formStart, DateTimeKind.start)!)}',
      if (_formEnd != null)
        '截止 ${formatYmdHm(parseLocalDateTime(_formEnd, DateTimeKind.end)!)}',
    ].join(' · ');
    final description = _desc.text;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Container(
              width: 4,
              height: 26,
              margin: const EdgeInsets.only(top: 2, right: 10),
              decoration: BoxDecoration(
                color: completed
                    ? todoColor(_color).withValues(alpha: 0.4)
                    : todoColor(_color),
                borderRadius: BorderRadius.circular(2),
              ),
            ),
            Expanded(
              child: Text(
                _title.text,
                style: TextStyle(
                  fontSize: FontSizes.detailTitle,
                  fontWeight: FontWeight.w700,
                  height: 1.35,
                  color: completed ? colors.textTertiary : colors.textPrimary,
                  decoration: completed ? TextDecoration.lineThrough : null,
                  decorationColor: colors.textTertiary,
                ),
              ),
            ),
          ],
        ),
        const SizedBox(height: 14),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            InfoBadge(
              text: quadrant.name,
              color: qColor,
              background: qColor.withValues(alpha: 0.1),
              dot: qColor,
            ),
            InfoBadge(
              text: listBadgeText(_state.listName(_listId)),
              icon: Ep.list,
              color: colors.textSecondary,
              background: colors.bgTertiary,
            ),
            if (notify.isNotEmpty)
              InfoBadge(
                text: notify,
                icon: Ep.bell,
                color: colors.textSecondary,
                background: colors.bgTertiary,
              ),
            if (range.isNotEmpty)
              InfoBadge(
                text: range,
                icon: Ep.calendar,
                color: colors.textSecondary,
                background: colors.bgTertiary,
              ),
          ],
        ),
        const SizedBox(height: 18),
        if (description.trim().isEmpty)
          Text(
            '暂无描述',
            style: TextStyle(fontSize: 13, color: colors.textTertiary),
          )
        else
          Container(
            width: double.infinity,
            padding: const EdgeInsets.all(14),
            decoration: BoxDecoration(
              color: colors.bgSecondary,
              borderRadius: BorderRadius.circular(Radii.lg),
              border: Border.all(color: colors.dividerSubtle),
            ),
            child: MarkdownView(
              data: description,
              imagesDir: _state.imagesDir,
              onTapLink: (href) => openMarkdownLink(context, href),
              onTapImage: (image) => openImagePreview(context, image),
            ),
          ),
        const SizedBox(height: 12),
      ],
    );
  }

  // ---- 编辑表单 ----

  Widget _buildForm(AppColors colors) {
    final priority = priorityOfColor(_color);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        FormItem(
          key: _titleKey,
          label: '标题',
          required: true,
          child: TextField(
            controller: _title,
            autofocus: !_isEdit,
            maxLength: 100,
            onChanged: (_) {
              if (_titleError != null) setState(() => _titleError = null);
            },
            decoration: InputDecoration(
              hintText: '请输入待办标题',
              counterText: '',
              errorText: _titleError,
            ),
          ),
        ),
        FormItem(
          label: '描述',
          child: MarkdownField(controller: _desc, imagesDir: _state.imagesDir),
        ),
        FormItem(
          label: '颜色',
          trailing: priority == null
              ? null
              : Text(
                  '$priority优先级',
                  style: TextStyle(
                    fontSize: FontSizes.meta,
                    fontWeight: FontWeight.w500,
                    color: todoColor(_color),
                  ),
                ),
          child: ColorChoices(
            value: _color,
            onChanged: (c) => _setForm(() => _color = c),
          ),
        ),
        FormItem(
          label: '四象限',
          child: QuadrantChoices(
            value: _quadrant,
            onChanged: (q) => _setForm(() {
              // 颜色还是旧象限默认色时跟随新象限
              _color = resolveQuadrantColor(_color, _quadrant, q) ?? _color;
              _quadrant = q;
            }),
          ),
        ),
        FormItem(
          label: '清单',
          child: PickerField(
            icon: Ep.list,
            text: _state.listName(_listId),
            placeholder: '选择清单',
            onTap: _chooseList,
          ),
        ),
        FormItem(
          label: '时间范围',
          child: Column(
            children: [
              DateTimeFields(
                date: _startDate,
                time: _startTime,
                datePlaceholder: '开始日期',
                kind: DateTimeKind.start,
                onDateChanged: (d) => _setForm(() => _startDate = d),
                onTimeChanged: (t) => _setForm(() => _startTime = t),
              ),
              const SizedBox(height: 8),
              DateTimeFields(
                date: _endDate,
                time: _endTime,
                datePlaceholder: '截止日期',
                kind: DateTimeKind.end,
                onDateChanged: (d) => _setForm(() => _endDate = d),
                onTimeChanged: (t) => _setForm(() => _endTime = t),
              ),
            ],
          ),
        ),
        FormItem(
          label: _repeatEnabled ? '首次提醒' : '提醒时间',
          child: DateTimeFields(
            date: _notifyDate,
            time: _notifyTime,
            datePlaceholder: '选择日期',
            kind: DateTimeKind.notify,
            onDateChanged: (d) => _setForm(() => _notifyDate = d),
            onTimeChanged: (t) => _setForm(() => _notifyTime = t),
          ),
        ),
        AnimatedReveal(
          visible: _formNotifyAt != null && !_repeatEnabled,
          child: FormItem(
            label: '提前提醒',
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                PickerField(
                  icon: Ep.timer,
                  text: _customBefore
                      ? '自定义'
                      : kNotifyBeforeOptions
                            .firstWhere(
                              (o) => o.$1 == _notifyBefore,
                              orElse: () =>
                                  (_notifyBefore, '$_notifyBefore 分钟前'),
                            )
                            .$2,
                  placeholder: '提前提醒',
                  onTap: _chooseNotifyBefore,
                ),
                AnimatedReveal(
                  visible: _customBefore,
                  child: Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: NumberInput(
                      value: _customBeforeValue,
                      min: 1,
                      max: 1440,
                      suffix: '分钟前',
                      onChanged: (v) => _setForm(() => _customBeforeValue = v),
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
        FormItem(
          label: '重复',
          trailing: Switch(
            value: _repeatEnabled,
            onChanged: (v) {
              HapticFeedback.selectionClick();
              _setForm(() => _repeatEnabled = v);
            },
          ),
          child: const SizedBox.shrink(),
        ),
        AnimatedReveal(
          visible: _repeatEnabled,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              FormItem(
                label: '重复方式',
                child: SegmentedButton<RepeatType>(
                  showSelectedIcon: false,
                  segments: [
                    for (final t in RepeatType.values)
                      ButtonSegment(value: t, label: Text(t.label)),
                  ],
                  selected: {_repeatType},
                  onSelectionChanged: (s) {
                    HapticFeedback.selectionClick();
                    _setForm(() => _repeatType = s.first);
                  },
                ),
              ),
              FormItem(
                label: '每 $_repeatInterval ${_repeatType.unit}',
                child: Align(
                  alignment: Alignment.centerLeft,
                  child: NumberInput(
                    value: _repeatInterval,
                    min: 1,
                    max: 99,
                    onChanged: (v) => _setForm(() => _repeatInterval = v),
                  ),
                ),
              ),
              AnimatedReveal(
                visible: _repeatType == RepeatType.weekly,
                child: FormItem(
                  label: '星期',
                  child: Wrap(
                    spacing: 6,
                    runSpacing: 6,
                    children: [
                      for (final (day, name) in kWeekdays)
                        FilterChip(
                          label: Text(name),
                          selected: _weekdays.contains(day),
                          showCheckmark: false,
                          onSelected: (selected) {
                            HapticFeedback.selectionClick();
                            _setForm(() {
                              _weekdays.remove(day);
                              if (selected) _weekdays.add(day);
                            });
                          },
                        ),
                    ],
                  ),
                ),
              ),
              AnimatedReveal(
                visible: _repeatType == RepeatType.monthly,
                child: FormItem(
                  label: '每月几号',
                  child: Align(
                    alignment: Alignment.centerLeft,
                    child: NumberInput(
                      value: _monthDay,
                      min: 1,
                      max: 31,
                      suffix: '号',
                      onChanged: (v) => _setForm(() => _monthDay = v),
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
      ],
    );
  }

  Future<void> _chooseList() async {
    final lists = _state.lists;
    final picked = await showModalBottomSheet<int>(
      context: context,
      builder: (context) {
        final colors = AppColors.of(context);
        return SafeArea(
          child: ConstrainedBox(
            constraints: BoxConstraints(
              maxHeight: MediaQuery.sizeOf(context).height * 0.6,
            ),
            child: ListView(
              shrinkWrap: true,
              children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(20, 0, 20, 12),
                  child: Text(
                    '选择清单',
                    style: TextStyle(
                      fontSize: FontSizes.body,
                      fontWeight: FontWeight.w600,
                      color: colors.textPrimary,
                    ),
                  ),
                ),
                Divider(height: 1, color: colors.dividerSubtle),
                for (final list in lists)
                  ListTile(
                    leading: EpIcon(
                      Ep.list,
                      color: list.id == _listId ? kPrimary : null,
                    ),
                    title: Text(
                      list.name,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        color: list.id == _listId ? kPrimary : null,
                        fontWeight: list.id == _listId ? FontWeight.w600 : null,
                      ),
                    ),
                    trailing: list.id == _listId
                        ? const EpIcon(Ep.check, color: kPrimary)
                        : null,
                    onTap: () {
                      HapticFeedback.selectionClick();
                      Navigator.of(context).pop(list.id);
                    },
                  ),
                const SizedBox(height: 6),
              ],
            ),
          ),
        );
      },
    );
    if (picked != null && mounted) _setForm(() => _listId = picked);
  }

  Future<void> _chooseNotifyBefore() async {
    final current = _customBefore ? -1 : _notifyBefore;
    final picked = await showModalBottomSheet<int>(
      context: context,
      builder: (context) {
        final colors = AppColors.of(context);
        return SafeArea(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 0, 20, 12),
                child: Align(
                  alignment: Alignment.centerLeft,
                  child: Text(
                    '提前提醒',
                    style: TextStyle(
                      fontSize: FontSizes.body,
                      fontWeight: FontWeight.w600,
                      color: colors.textPrimary,
                    ),
                  ),
                ),
              ),
              Divider(height: 1, color: colors.dividerSubtle),
              for (final (value, label) in kNotifyBeforeOptions)
                ListTile(
                  title: Text(
                    label,
                    style: TextStyle(
                      color: value == current ? kPrimary : null,
                      fontWeight: value == current ? FontWeight.w600 : null,
                    ),
                  ),
                  trailing: value == current
                      ? const EpIcon(Ep.check, color: kPrimary)
                      : null,
                  onTap: () {
                    HapticFeedback.selectionClick();
                    Navigator.of(context).pop(value);
                  },
                ),
              const SizedBox(height: 6),
            ],
          ),
        );
      },
    );
    if (picked == null || !mounted) return;
    _setForm(() {
      if (picked == -1) {
        _customBefore = true;
      } else {
        _customBefore = false;
        _notifyBefore = picked;
      }
    });
  }

  // ---- 子任务区 ----

  List<Widget> _buildSubtaskSlivers(AppColors colors, bool reduce) {
    final rows = _subtaskRows;
    final done = rows.where((r) => r.completed).length;
    final allDone = rows.isNotEmpty && done == rows.length;
    final editable = !_viewMode;
    final pendingWarning = _isEdit && _drafts.isNotEmpty;
    return [
      SliverPadding(
        padding: const EdgeInsets.fromLTRB(16, 4, 16, 4),
        sliver: SliverToBoxAdapter(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Divider(color: colors.dividerSubtle),
              const SizedBox(height: 8),
              Row(
                children: [
                  Text(
                    '子任务',
                    style: TextStyle(
                      fontSize: 15,
                      fontWeight: FontWeight.w600,
                      color: colors.textPrimary,
                    ),
                  ),
                  const SizedBox(width: 8),
                  if (rows.isNotEmpty)
                    Container(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 7,
                        vertical: 2,
                      ),
                      decoration: BoxDecoration(
                        color: allDone
                            ? kSuccess.withValues(alpha: 0.14)
                            : colors.bgTertiary,
                        borderRadius: BorderRadius.circular(Radii.pill),
                      ),
                      child: Text(
                        '$done/${rows.length}',
                        style: TextStyle(
                          fontSize: FontSizes.small,
                          fontWeight: FontWeight.w600,
                          color: allDone ? kSuccess : colors.textSecondary,
                          fontFeatures: const [FontFeature.tabularFigures()],
                        ),
                      ),
                    ),
                ],
              ),
              if (rows.isNotEmpty)
                Padding(
                  padding: const EdgeInsets.only(top: 8, bottom: 4),
                  child: ClipRRect(
                    borderRadius: BorderRadius.circular(Radii.pill),
                    child: Container(
                      height: 3.5,
                      color: colors.bgTertiary,
                      alignment: Alignment.centerLeft,
                      child: AnimatedFractionallySizedBox(
                        duration: reduce ? Duration.zero : AppMotion.medium,
                        curve: AppMotion.standard,
                        widthFactor: done / rows.length,
                        child: Container(
                          decoration: BoxDecoration(
                            color: allDone ? kSuccess : kPrimary,
                            borderRadius: BorderRadius.circular(Radii.pill),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              if (rows.isEmpty)
                Padding(
                  padding: const EdgeInsets.symmetric(vertical: 12),
                  child: Text(
                    '暂无子任务',
                    style: TextStyle(fontSize: 13, color: colors.textTertiary),
                  ),
                ),
            ],
          ),
        ),
      ),
      SliverReorderableList(
        itemCount: rows.length,
        onReorderItem: _reorderSubtasks,
        proxyDecorator: (child, index, animation) =>
            buildDragProxy(child, animation, colors),
        itemBuilder: (context, index) {
          final row = rows[index];
          return Material(
            key: ValueKey('subtask-${row.id}'),
            color: Colors.transparent,
            child: InkWell(
              onTap: () => _openSubtask(row, edit: false),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 8),
                child: Row(
                  children: [
                    Checkbox(
                      value: row.completed,
                      onChanged: (_) => _toggleSubtask(row.id, row.completed),
                    ),
                    Expanded(
                      child: AnimatedDefaultTextStyle(
                        duration: reduce ? Duration.zero : AppMotion.fast,
                        style: TextStyle(
                          fontSize: 14,
                          color: row.completed
                              ? colors.textTertiary
                              : colors.textPrimary,
                          decoration: row.completed
                              ? TextDecoration.lineThrough
                              : null,
                          decorationColor: colors.textTertiary,
                        ),
                        child: Text(
                          row.title,
                          maxLines: 2,
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                    ),
                    if ((row.content ?? '').trim().isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.only(left: 4),
                        child: EpIcon(
                          Ep.document,
                          size: 14,
                          color: colors.textTertiary,
                        ),
                      ),
                    if (editable)
                      PopupMenuButton<String>(
                        tooltip: '子任务操作',
                        icon: EpIcon(
                          Ep.moreFilled,
                          size: 16,
                          color: colors.textTertiary,
                        ),
                        onSelected: (value) {
                          switch (value) {
                            case 'view':
                              _openSubtask(row, edit: false);
                            case 'edit':
                              _openSubtask(row, edit: true);
                            case 'delete':
                              _deleteSubtask(row.id, row.title);
                          }
                        },
                        itemBuilder: (_) => const [
                          PopupMenuItem(value: 'view', child: Text('查看子任务')),
                          PopupMenuItem(value: 'edit', child: Text('编辑子任务')),
                          PopupMenuItem(
                            value: 'delete',
                            child: Text(
                              '删除子任务',
                              style: TextStyle(color: kDanger),
                            ),
                          ),
                        ],
                      ),
                    ReorderableDragStartListener(
                      index: index,
                      child: Padding(
                        padding: const EdgeInsets.all(8),
                        child: Semantics(
                          label: '拖拽排序',
                          child: EpIcon(
                            Ep.rank,
                            size: 16,
                            color: colors.textTertiary,
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          );
        },
      ),
      SliverPadding(
        padding: const EdgeInsets.fromLTRB(16, 8, 16, 0),
        sliver: SliverToBoxAdapter(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (pendingWarning)
                Padding(
                  padding: const EdgeInsets.only(bottom: 8),
                  child: Text(
                    '${_drafts.length} 个子任务尚未创建，点击「保存」重试',
                    style: const TextStyle(fontSize: 13, color: kWarning),
                  ),
                ),
              if (editable)
                Row(
                  children: [
                    Expanded(
                      child: TextField(
                        controller: _addSubtask,
                        textInputAction: TextInputAction.done,
                        onSubmitted: (_) => _addSubtaskFromInput(),
                        decoration: const InputDecoration(hintText: '添加子任务...'),
                      ),
                    ),
                    const SizedBox(width: 8),
                    FilledButton(
                      onPressed: _addSubtaskFromInput,
                      child: const Text('添加'),
                    ),
                  ],
                ),
            ],
          ),
        ),
      ),
    ];
  }
}
