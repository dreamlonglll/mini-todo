// 待办详情 / 编辑页（PC `windows/editor/` 的手机版，全屏页面）。
//
// | 形态 | 条件 | 标题 | 内容 | 子任务 |
// |---|---|---|---|---|
// | 只读详情 | 已有待办、从列表点进来 | 待办详情 | 标题 + 徽章 + Markdown 渲染 | 可勾选、拖动排序、查看 |
// | 编辑已有 | 详情里点「编辑」 | 编辑待办 | 表单 | 全功能（直接写库） |
// | 新建 | 没有 id | 新建待办 | 表单（标题自动聚焦） | 暂存在内存，待办保存成功后逐个建 |
//
// 保存规则同 PC `editor/save.rs`：防重入；空标题拦下；新建 → `createTodo`（重复提醒没保存上时提示并原地切成"编辑该待办"，
// 再点保存走更新、不会重复建）→ 逐个建暂存子任务（失败即停，剩下的下次保存重试）；编辑 → `saveTodo(id, 表单, 原值)`
// （提醒 / 清单改没改在 Rust 里判断，这里只把加载时的原值原样传回）。有未保存修改时返回要确认。

import 'dart:convert';
import 'dart:typed_data';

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
  String? _titleError;
  String _color = kDefaultTodoColor;
  int _quadrant = 4;
  late int _listId;

  /// 预选的清单：新建 = 打开方的清单，已有待办 = 加载时的有效清单
  late int _originalListId;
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
  String? _originalNotifyAt;
  String? _originalStart;
  String? _originalEnd;
  String _clean = '';
  bool _saving = false;
  bool _updatingComplete = false;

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
    _originalListId = _listId;
    _clean = _snapshot();
    _state.addListener(_onStateChanged);
    if (_todoId != null) _load();
  }

  @override
  void dispose() {
    _state.removeListener(_onStateChanged);
    _title.dispose();
    _desc.dispose();
    _addSubtask.dispose();
    super.dispose();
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
        _fill(todo);
        _todo = todo;
        _loading = false;
      });
      _clean = _snapshot();
    } catch (e) {
      if (!mounted) return;
      setState(() => _loading = false);
      showError(context, '加载待办失败', e);
    }
  }

  /// 只刷新待办（子任务、完成态），不重建表单
  Future<void> _refreshTodo() async {
    final id = _todoId;
    if (id == null) return;
    try {
      final todo = await _state.reloadTodo(id);
      if (mounted) setState(() => _todo = todo);
    } catch (e) {
      if (mounted) showError(context, '加载待办失败', e);
    }
  }

  void _fill(Todo todo) {
    _title.text = todo.title;
    _desc.text = todo.description ?? '';
    _color = todo.color;
    _quadrant = todo.quadrant;
    // 有效清单（core 给的）；没改就不提交
    _listId = _state.effectiveListIdOf(todo.id);
    _originalListId = _listId;
    _notifyBefore = todo.notifyBefore;
    _originalNotifyAt = todo.notifyAt;
    _originalStart = todo.startTime;
    _originalEnd = todo.endTime;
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
    _repeatType = RepeatType.parse(todo.repeatType) ?? _repeatType;
    _repeatInterval = todo.repeatInterval > 0 ? todo.repeatInterval : 1;
    _weekdays = parseWeekdays(todo.repeatWeekdays);
    _monthDay = (todo.repeatMonthDay ?? 0) > 0 ? todo.repeatMonthDay! : 1;
  }

  /// 新建 / 保存成功后视为"编辑该待办"（它已经在选中的清单里，再保存不重复提交清单）
  void _enterEditState(Todo todo) {
    _todoId = todo.id;
    _originalListId = _listId;
    _originalNotifyAt = todo.notifyAt;
    _originalStart = todo.startTime;
    _originalEnd = todo.endTime;
    _todo = todo;
  }

  /// 清单列表或待办变了：选中 / 预选的清单被删除时退回；只读详情跟着待办现在的有效清单
  void _onStateChanged() {
    if (!mounted) return;
    int selected, original;
    final id = _todoId;
    if (_viewMode && id != null && _state.entryOf(id) != null) {
      selected = original = _state.effectiveListIdOf(id);
    } else {
      (selected, original) = reconcileListChoice(
        _listId,
        _originalListId,
        _state.listExists,
      );
    }
    if (selected != _listId || original != _originalListId) {
      setState(() {
        _listId = selected;
        _originalListId = original;
      });
    } else {
      // 清单改名等：重画名字
      setState(() {});
    }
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

  String _snapshot() {
    final weekdays = List<int>.of(_weekdays)..sort();
    return jsonEncode([
      _title.text,
      _desc.text,
      _color,
      _quadrant,
      // 清单只看"改没改"
      _listId != _originalListId ? _listId : null,
      _formNotifyAt,
      _effectiveBefore,
      _formStart,
      _formEnd,
      _repeatEnabled,
      _repeatType.value,
      _repeatInterval,
      weekdays,
      _monthDay,
      [
        for (final d in _drafts) [d.title, d.content, d.completed],
      ],
    ]);
  }

  bool get _dirty => _snapshot() != _clean;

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
    repeatWeekdays: Int32List.fromList(_weekdays),
    repeatMonthDay: _monthDay,
  );

  TodoOriginal _original() => TodoOriginal(
    notifyAt: _originalNotifyAt,
    startTime: _originalStart,
    endTime: _originalEnd,
    repeatEnabled: _todo?.repeatEnabled ?? false,
    listId: _originalListId,
  );

  // ------------------------------------------------------------------
  // 保存 / 完成 / 删除 / 关闭
  // ------------------------------------------------------------------

  Future<void> _save() async {
    if (_saving) return;
    if (_title.text.trim().isEmpty) {
      setState(() => _titleError = '请输入待办标题');
      return;
    }
    setState(() {
      _saving = true;
      _titleError = null;
    });
    final form = _form();
    final id = _todoId;
    if (id == null) {
      await _saveNew(form);
    } else {
      await _saveExisting(id, form);
    }
    if (mounted) setState(() => _saving = false);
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
      setState(() => _enterEditState(created.todo));
      await _refreshTodo();
      return;
    }
    showMessage(context, '待办已创建', kind: MessageKind.success);
    Navigator.of(context).pop();
  }

  Future<void> _saveExisting(int id, TodoForm form) async {
    final Todo updated;
    try {
      updated = await _state.saveTodo(id, form, _original());
    } catch (e) {
      if (mounted) showError(context, '保存待办失败', e);
      return;
    }
    if (!mounted) return;
    setState(() => _enterEditState(updated));
    if (_drafts.isNotEmpty && !await _flushPending(id)) {
      await _refreshTodo();
      return;
    }
    if (!mounted) return;
    showMessage(context, '待办已保存', kind: MessageKind.success);
    Navigator.of(context).pop();
  }

  /// 暂存子任务按顺序逐个建：成功一个移除一个，失败即停（剩下的下次保存重试）
  Future<bool> _flushPending(int parentId) async {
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
        if (mounted) setState(() => _drafts.remove(draft));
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

  Future<void> _setCompleted(bool completed) async {
    final id = _todoId;
    if (id == null || _updatingComplete || _todo?.completed == completed) {
      return;
    }
    setState(() => _updatingComplete = true);
    try {
      await _state.setCompleted(id, completed);
      if (mounted) Navigator.of(context).pop();
    } catch (e) {
      if (mounted) showError(context, completed ? '标记完成失败' : '重新打开失败', e);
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
    if (!_viewMode && _dirty) {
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

  Future<void> _addSubtaskFromInput() async {
    final title = _addSubtask.text.trim();
    if (title.isEmpty) return;
    final parentId = _todoId;
    if (parentId == null) {
      setState(() {
        _drafts.add(DraftSubtask(--_draftSeq, title));
        _addSubtask.clear();
      });
      return;
    }
    try {
      await _state.createSubtask(parentId, title, null);
      _addSubtask.clear();
      await _refreshTodo();
    } catch (e) {
      if (mounted) showError(context, '添加子任务失败', e);
    }
  }

  Future<void> _toggleSubtask(int id, bool completed) async {
    if (!_isEdit) {
      setState(() => _draft(id)?.completed = !completed);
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
      setState(() => _drafts.removeWhere((d) => d.id == id));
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
      setState(() {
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
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => SubtaskPage(
          title: row.title,
          content: row.content,
          edit: edit && editable,
          onSave: !editable
              ? null
              : (title, content) async {
                  if (!_isEdit) {
                    final draft = _draft(row.id);
                    if (draft != null) {
                      setState(() {
                        draft.title = title;
                        draft.content = content.isEmpty ? null : content;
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
    final actions = <Widget>[
      if (_viewMode && !_loading)
        TextButton.icon(
          onPressed: () => setState(() => _viewMode = false),
          icon: const EpIcon(Ep.edit, size: 16, color: kPrimary),
          label: const Text('编辑'),
        ),
      if (!_viewMode)
        TextButton(
          onPressed: _saving || _loading ? null : _save,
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
              child: _viewMode ? _buildView(colors) : _buildForm(colors),
            ),
          ),
          ..._buildSubtaskSlivers(colors),
          const SliverToBoxAdapter(child: SizedBox(height: 32)),
        ],
      );
    }
    final todo = _todo;
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) => _onPop(didPop),
      child: Scaffold(
        appBar: AppBar(title: Text(_headerTitle), actions: actions),
        body: body,
        bottomNavigationBar: _isEdit && todo != null && !_loading
            ? SafeArea(
                child: Padding(
                  padding: const EdgeInsets.fromLTRB(16, 6, 16, 10),
                  child: OutlinedButton.icon(
                    style: OutlinedButton.styleFrom(
                      foregroundColor: todo.completed ? kWarning : kSuccess,
                      side: BorderSide(
                        color: (todo.completed ? kWarning : kSuccess)
                            .withValues(alpha: 0.5),
                      ),
                      minimumSize: const Size.fromHeight(44),
                    ),
                    onPressed: _updatingComplete
                        ? null
                        : () => _setCompleted(!todo.completed),
                    icon: EpIcon(
                      todo.completed ? Ep.refreshLeft : Ep.circleCheck,
                      size: 16,
                      color: todo.completed ? kWarning : kSuccess,
                    ),
                    label: Text(todo.completed ? '重新打开' : '完成任务'),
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
        Text(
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
          MarkdownView(
            data: description,
            imagesDir: _state.imagesDir,
            onTapLink: (href) => openMarkdownLink(context, href),
            onTapImage: (image) => openImagePreview(context, image),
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
                    color: todoColor(_color),
                  ),
                ),
          child: ColorChoices(
            value: _color,
            onChanged: (c) => setState(() => _color = c),
          ),
        ),
        FormItem(
          label: '四象限',
          child: QuadrantChoices(
            value: _quadrant,
            onChanged: (q) => setState(() {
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
                onDateChanged: (d) => setState(() => _startDate = d),
                onTimeChanged: (t) => setState(() => _startTime = t),
              ),
              const SizedBox(height: 8),
              DateTimeFields(
                date: _endDate,
                time: _endTime,
                datePlaceholder: '截止日期',
                kind: DateTimeKind.end,
                onDateChanged: (d) => setState(() => _endDate = d),
                onTimeChanged: (t) => setState(() => _endTime = t),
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
            onDateChanged: (d) => setState(() => _notifyDate = d),
            onTimeChanged: (t) => setState(() => _notifyTime = t),
          ),
        ),
        if (_formNotifyAt != null && !_repeatEnabled)
          FormItem(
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
                if (_customBefore)
                  Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: NumberInput(
                      value: _customBeforeValue,
                      min: 1,
                      max: 1440,
                      suffix: '分钟前',
                      onChanged: (v) => setState(() => _customBeforeValue = v),
                    ),
                  ),
              ],
            ),
          ),
        FormItem(
          label: '重复',
          trailing: Switch(
            value: _repeatEnabled,
            onChanged: (v) => setState(() => _repeatEnabled = v),
          ),
          child: const SizedBox.shrink(),
        ),
        if (_repeatEnabled) ...[
          FormItem(
            label: '重复方式',
            child: SegmentedButton<RepeatType>(
              showSelectedIcon: false,
              segments: [
                for (final t in RepeatType.values)
                  ButtonSegment(value: t, label: Text(t.label)),
              ],
              selected: {_repeatType},
              onSelectionChanged: (s) => setState(() => _repeatType = s.first),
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
                onChanged: (v) => setState(() => _repeatInterval = v),
              ),
            ),
          ),
          if (_repeatType == RepeatType.weekly)
            FormItem(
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
                      onSelected: (selected) => setState(() {
                        _weekdays.remove(day);
                        if (selected) _weekdays.add(day);
                      }),
                    ),
                ],
              ),
            ),
          if (_repeatType == RepeatType.monthly)
            FormItem(
              label: '每月几号',
              child: Align(
                alignment: Alignment.centerLeft,
                child: NumberInput(
                  value: _monthDay,
                  min: 1,
                  max: 31,
                  suffix: '号',
                  onChanged: (v) => setState(() => _monthDay = v),
                ),
              ),
            ),
        ],
      ],
    );
  }

  Future<void> _chooseList() async {
    final lists = _state.lists;
    final picked = await showModalBottomSheet<int>(
      context: context,
      builder: (context) => SafeArea(
        child: ConstrainedBox(
          constraints: BoxConstraints(
            maxHeight: MediaQuery.sizeOf(context).height * 0.6,
          ),
          child: ListView(
            shrinkWrap: true,
            children: [
              for (final list in lists)
                ListTile(
                  leading: const EpIcon(Ep.list),
                  title: Text(list.name, overflow: TextOverflow.ellipsis),
                  trailing: list.id == _listId
                      ? const EpIcon(Ep.check, color: kPrimary)
                      : null,
                  onTap: () => Navigator.of(context).pop(list.id),
                ),
            ],
          ),
        ),
      ),
    );
    if (picked != null && mounted) setState(() => _listId = picked);
  }

  Future<void> _chooseNotifyBefore() async {
    final current = _customBefore ? -1 : _notifyBefore;
    final picked = await showModalBottomSheet<int>(
      context: context,
      builder: (context) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            for (final (value, label) in kNotifyBeforeOptions)
              ListTile(
                title: Text(label),
                trailing: value == current
                    ? const EpIcon(Ep.check, color: kPrimary)
                    : null,
                onTap: () => Navigator.of(context).pop(value),
              ),
          ],
        ),
      ),
    );
    if (picked == null || !mounted) return;
    setState(() {
      if (picked == -1) {
        _customBefore = true;
      } else {
        _customBefore = false;
        _notifyBefore = picked;
      }
    });
  }

  // ---- 子任务区 ----

  List<Widget> _buildSubtaskSlivers(AppColors colors) {
    final rows = _subtaskRows;
    final done = rows.where((r) => r.completed).length;
    final editable = !_viewMode;
    final pendingWarning = _isEdit && _drafts.isNotEmpty;
    return [
      SliverPadding(
        padding: const EdgeInsets.fromLTRB(16, 4, 16, 4),
        sliver: SliverToBoxAdapter(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Divider(color: colors.border),
              const SizedBox(height: 6),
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
                    Text(
                      '$done/${rows.length}',
                      style: TextStyle(
                        fontSize: FontSizes.meta,
                        color: colors.textTertiary,
                      ),
                    ),
                ],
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
            Material(elevation: 4, color: colors.rowHighlight, child: child),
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
                      child: Text(
                        row.title,
                        maxLines: 2,
                        overflow: TextOverflow.ellipsis,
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
