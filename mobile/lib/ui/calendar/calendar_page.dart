// 日历页（PC `windows/calendar_window/` 的手机版）：月视图（周一开头 6×7），每格 公历日 + 农历文字（节日 / 节气高亮）
// + 法定节假日「休」/ 调休「班」角标 + 跨天的待办条（按行拆段、泳道避让、起止圆角，每格最多两条，多的显示"+N"）。
// 显示所有清单的待办（含已完成），可按清单筛选（设备本地记住）。点某天在下方列出当天的待办；
// 「+」或长按某天新建，预填开始时间 = 那天 00:00，清单 = 筛选恰好只选了一个时是它、否则默认清单。左右滑动带方向感切换月份。

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../data/repository.dart';
import '../../logic/calendar_logic.dart';
import '../../logic/datetime.dart';
import '../../logic/todo_logic.dart';
import '../../state/app_state.dart';
import '../editor/editor_page.dart';
import '../ep_icon.dart';
import '../home/todo_actions.dart';
import '../home/todo_row.dart';
import '../motion.dart';
import '../theme.dart';

const double _rowHeight = 78;
const double _barTop = 36;
const double _barHeight = 13;
const double _barGap = 2;
const int _visibleLanes = 2;

class CalendarPage extends StatefulWidget {
  const CalendarPage({super.key, this.initialDay});

  /// 打开时选中的日期（默认今天；测试用）
  final DateTime? initialDay;

  @override
  State<CalendarPage> createState() => _CalendarPageState();
}

class _CalendarPageState extends State<CalendarPage> {
  late DateTime _selected = dateOnly(widget.initialDay ?? DateTime.now());
  late int _year = _selected.year;
  late int _month = _selected.month;

  /// 切月滑动方向（`1` 下个月从右滑入，`-1` 上个月从左滑入）
  int _monthDirection = 1;

  /// `YYYY-MM-DD` → 农历（按月缓存）
  final Map<String, LunarDay> _lunar = {};
  final Set<String> _lunarLoaded = {};

  /// 按年的节假日：`YYYY-MM-DD` → 信息（只缓存成功的结果）
  final Map<int, Map<String, HolidayInfo>> _holidays = {};
  final Set<int> _holidayLoading = {};

  /// 月网格与跨天条布局缓存：点选同月不同日期时不重算 42 格与泳道排布
  (int, int, DateTime, int)? _monthLayoutKey;
  List<CalendarCell> _cachedCells = const [];
  List<List<TodoBar>> _cachedRowBars = const [];
  List<List<int>> _cachedRowHidden = const [];
  Map<int, Todo> _cachedById = const {};

  void _ensureMonthLayout(AppState state, DateTime today, int calendarRev) {
    final key = (_year, _month, today, calendarRev);
    if (_monthLayoutKey == key) return;
    _monthLayoutKey = key;
    final cells = monthCells(_year, _month, today);
    final todos = state.calendarTodos();
    final bars = calendarBars(cells, todos);
    final rowBars = List.generate(6, (_) => <TodoBar>[]);
    final rowHidden = List.generate(6, (_) => List<int>.filled(7, 0));
    for (final bar in bars) {
      if (bar.row < 0 || bar.row >= 6) continue;
      rowBars[bar.row].add(bar);
      if (bar.lane >= _visibleLanes && bar.endCol >= bar.startCol) {
        final hidden = rowHidden[bar.row];
        for (var c = bar.startCol; c <= bar.endCol; c++) {
          hidden[c]++;
        }
      }
    }
    _cachedCells = cells;
    _cachedRowBars = rowBars;
    _cachedRowHidden = rowHidden;
    _cachedById = {for (final t in todos) t.id: t};
  }

  @override
  void initState() {
    super.initState();
    _ensureMonthData();
  }

  void _ensureMonthData() {
    final cells = monthCells(_year, _month, DateTime.now());
    final key = '$_year-$_month';
    if (!_lunarLoaded.contains(key)) {
      try {
        final days = context.read<AppState>().repo.lunarDays(
          formatYmd(cells.first.date),
          cells.length,
        );
        for (final d in days) {
          _lunar[d.date] = d;
        }
        _lunarLoaded.add(key);
      } catch (_) {
        // 农历算不出来时只是不显示
      }
    }
    for (final year in holidayYears(_year, _month)) {
      _loadHolidays(year);
    }
  }

  Future<void> _loadHolidays(int year) async {
    if (_holidays.containsKey(year) || _holidayLoading.contains(year)) return;
    _holidayLoading.add(year);
    try {
      final list = await context.read<AppState>().repo.fetchHolidays(year);
      if (!mounted) return;
      if (list.isNotEmpty) {
        setState(() => _holidays[year] = {for (final h in list) h.date: h});
      }
    } catch (_) {
      // 节假日拿不到时静默（下次进入日历再试）
    } finally {
      _holidayLoading.remove(year);
    }
  }

  HolidayInfo? _holiday(DateTime day) => _holidays[day.year]?[formatYmd(day)];

  void _shift(int delta) {
    HapticFeedback.selectionClick();
    final (year, month) = shiftMonth(_year, _month, delta);
    setState(() {
      _monthDirection = delta >= 0 ? 1 : -1;
      _year = year;
      _month = month;
      _ensureMonthData();
    });
  }

  void _goToday() {
    HapticFeedback.selectionClick();
    final today = dateOnly(DateTime.now());
    final diff = (today.year * 12 + today.month) - (_year * 12 + _month);
    setState(() {
      if (diff != 0) _monthDirection = diff > 0 ? 1 : -1;
      _selected = today;
      _year = today.year;
      _month = today.month;
      _ensureMonthData();
    });
  }

  void _select(DateTime day) {
    HapticFeedback.selectionClick();
    setState(() {
      _selected = day;
      if (day.year != _year || day.month != _month) {
        final diff = (day.year * 12 + day.month) - (_year * 12 + _month);
        _monthDirection = diff >= 0 ? 1 : -1;
        _year = day.year;
        _month = day.month;
        _ensureMonthData();
      }
    });
  }

  void _newTodo(DateTime day) {
    final state = context.read<AppState>();
    openTodoEditor(
      context,
      preset: NewTodoPreset(
        listId: newTodoListIdForCalendar(
          state.calendarFilter,
          state.listExists,
        ),
        startTime: newTodoStartTime(day),
      ),
    );
  }

  Future<void> _showFilter() => showModalBottomSheet<void>(
    context: context,
    builder: (context) => SafeArea(
      child: Consumer<AppState>(
        builder: (context, state, _) {
          final colors = AppColors.of(context);
          final filter = state.calendarFilter;
          return ConstrainedBox(
            constraints: BoxConstraints(
              maxHeight: MediaQuery.sizeOf(context).height * 0.6,
            ),
            child: ListView(
              shrinkWrap: true,
              children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(20, 0, 20, 10),
                  child: Text(
                    '按清单筛选',
                    style: TextStyle(
                      fontSize: FontSizes.body,
                      fontWeight: FontWeight.w600,
                      color: colors.textPrimary,
                    ),
                  ),
                ),
                Divider(height: 1, color: colors.dividerSubtle),
                CheckboxListTile(
                  title: const Text('全部清单'),
                  value: filter == null,
                  onChanged: (_) => state.showAllListsInCalendar(),
                ),
                Divider(height: 1, color: colors.dividerSubtle),
                for (final list in state.lists)
                  CheckboxListTile(
                    title: Text(list.name, overflow: TextOverflow.ellipsis),
                    value: filter == null || filter.contains(list.id),
                    onChanged: (_) => state.toggleCalendarFilter(list.id),
                  ),
                const SizedBox(height: 6),
              ],
            ),
          );
        },
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final calendarRev = context.select<AppState, int>((s) => s.calendarRev);
    final state = context.read<AppState>();
    final colors = AppColors.of(context);
    final reduce = MediaQuery.disableAnimationsOf(context);
    final today = dateOnly(DateTime.now());
    _ensureMonthLayout(state, today, calendarRev);
    final cells = _cachedCells;
    final byId = _cachedById;
    final todos = state.calendarTodos();
    final dayTodos = todos.where((t) => todoCoversDay(t, _selected)).toList()
      ..sort(compareByStart);
    final filtered = state.calendarFilter != null;

    return Scaffold(
      appBar: AppBar(
        title: const Text('日历'),
        actions: [
          IconButton(
            tooltip: '按清单筛选',
            icon: EpIcon(Ep.filter, color: filtered ? kPrimary : null),
            onPressed: _showFilter,
          ),
          TextButton(onPressed: _goToday, child: const Text('今天')),
          const SizedBox(width: 4),
        ],
      ),
      floatingActionButton: TapScale(
        haptic: true,
        child: FloatingActionButton(
          tooltip: '在这一天新建待办',
          onPressed: () => _newTodo(_selected),
          child: const EpIcon(Ep.plus, color: Colors.white, size: 24),
        ),
      ),
      body: CustomScrollView(
        slivers: [
          SliverToBoxAdapter(
            child: _MonthHeader(
              monthKey: '$_year-$_month',
              text: monthText(_year, _month),
              direction: _monthDirection,
              onPrev: () => _shift(-1),
              onNext: () => _shift(1),
            ),
          ),
          SliverToBoxAdapter(child: _WeekdayHeader(colors: colors)),
          SliverToBoxAdapter(
            child: GestureDetector(
              onHorizontalDragEnd: (details) {
                final v = details.primaryVelocity ?? 0;
                if (v < -200) _shift(1);
                if (v > 200) _shift(-1);
              },
              child: DirectionalSlideSwitcher(
                direction: _monthDirection,
                offset: 0.16,
                duration: AppMotion.medium,
                child: KeyedSubtree(
                  key: ValueKey('month-grid-$_year-$_month'),
                  child: LayoutBuilder(
                    builder: (context, constraints) {
                      final cellWidth = constraints.maxWidth / 7;
                      return Column(
                        children: [
                          for (var row = 0; row < 6; row++)
                            _buildRow(
                              row,
                              cells,
                              _cachedRowBars[row],
                              _cachedRowHidden[row],
                              byId,
                              cellWidth,
                              colors,
                            ),
                        ],
                      );
                    },
                  ),
                ),
              ),
            ),
          ),
          SliverToBoxAdapter(child: _dayHeader(colors, dayTodos.length)),
          SliverToBoxAdapter(
            child: AnimatedSwitcher(
              duration: reduce ? Duration.zero : AppMotion.fast,
              switchInCurve: AppMotion.standard,
              transitionBuilder: (child, anim) => reduce
                  ? child
                  : FadeTransition(
                      opacity: anim,
                      child: SlideTransition(
                        position: Tween<Offset>(
                          begin: const Offset(0, 0.04),
                          end: Offset.zero,
                        ).animate(anim),
                        child: child,
                      ),
                    ),
              child: dayTodos.isEmpty
                  ? Padding(
                      key: ValueKey('day-empty-${formatYmd(_selected)}'),
                      padding: const EdgeInsets.symmetric(vertical: 28),
                      child: Center(
                        child: Column(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            EpIcon(
                              Ep.calendar,
                              size: 28,
                              color: colors.textTertiary.withValues(alpha: 0.6),
                            ),
                            const SizedBox(height: 8),
                            Text(
                              '这一天没有待办',
                              style: TextStyle(
                                color: colors.textTertiary,
                                fontSize: 13,
                              ),
                            ),
                          ],
                        ),
                      ),
                    )
                  : Column(
                      key: ValueKey('day-list-${formatYmd(_selected)}'),
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        for (var i = 0; i < dayTodos.length; i++)
                          GestureDetector(
                            onLongPress: () =>
                                showTodoMenu(context, dayTodos[i]),
                            child: Row(
                              children: [
                                Expanded(
                                  child: TodoRow(
                                    todo: dayTodos[i],
                                    showDivider: i < dayTodos.length - 1,
                                    onTap: () => openTodoEditor(
                                      context,
                                      todoId: dayTodos[i].id,
                                    ),
                                    onToggle: () =>
                                        toggleTodo(context, dayTodos[i]),
                                  ),
                                ),
                                Padding(
                                  padding: const EdgeInsets.only(right: 12),
                                  child: Container(
                                    padding: const EdgeInsets.symmetric(
                                      horizontal: 7,
                                      vertical: 2,
                                    ),
                                    decoration: BoxDecoration(
                                      color: colors.bgTertiary,
                                      borderRadius: BorderRadius.circular(
                                        Radii.pill,
                                      ),
                                    ),
                                    child: Text(
                                      state.listName(
                                        state.effectiveListIdOf(dayTodos[i].id),
                                      ),
                                      style: TextStyle(
                                        fontSize: FontSizes.small,
                                        color: colors.textSecondary,
                                      ),
                                    ),
                                  ),
                                ),
                              ],
                            ),
                          ),
                      ],
                    ),
            ),
          ),
          const SliverToBoxAdapter(child: SizedBox(height: 96)),
        ],
      ),
    );
  }

  Widget _dayHeader(AppColors colors, int count) {
    const weekdayNames = ['一', '二', '三', '四', '五', '六', '日'];
    final lunar = _lunar[formatYmd(_selected)];
    final holiday = _holiday(_selected);
    final parts = [
      '${_selected.month}月${_selected.day}日 周${weekdayNames[_selected.weekday - 1]}',
      if (lunar != null) lunar.fullText,
      if (holiday != null) '${holiday.name}${holiday.isOffDay ? '（休）' : '（班）'}',
    ];
    return Container(
      padding: const EdgeInsets.fromLTRB(16, 11, 16, 11),
      decoration: BoxDecoration(
        color: colors.bgSecondary,
        border: Border(
          top: BorderSide(color: colors.dividerSubtle, width: 0.5),
          bottom: BorderSide(color: colors.dividerSubtle, width: 0.5),
        ),
      ),
      child: Row(
        children: [
          Expanded(
            child: Text(
              parts.join(' · '),
              style: TextStyle(
                fontSize: 13,
                fontWeight: FontWeight.w600,
                color: colors.textSecondary,
              ),
            ),
          ),
          if (count > 0)
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
              decoration: BoxDecoration(
                color: colors.bgTertiary,
                borderRadius: BorderRadius.circular(Radii.pill),
              ),
              child: Text(
                '$count 项',
                style: TextStyle(
                  fontSize: FontSizes.small,
                  fontWeight: FontWeight.w500,
                  color: colors.textSecondary,
                ),
              ),
            ),
        ],
      ),
    );
  }

  Widget _buildRow(
    int row,
    List<CalendarCell> cells,
    List<TodoBar> bars,
    List<int> hidden,
    Map<int, Todo> byId,
    double cellWidth,
    AppColors colors,
  ) {
    return SizedBox(
      height: _rowHeight,
      child: Stack(
        children: [
          Row(
            children: [
              for (var col = 0; col < 7; col++)
                SizedBox(
                  width: cellWidth,
                  height: _rowHeight,
                  child: _DayCell(
                    cell: cells[row * 7 + col],
                    selected: sameDay(cells[row * 7 + col].date, _selected),
                    lunar: _lunar[formatYmd(cells[row * 7 + col].date)],
                    holiday: _holiday(cells[row * 7 + col].date),
                    hiddenCount: hidden[col],
                    colors: colors,
                    onTap: () => _select(cells[row * 7 + col].date),
                    onLongPress: () => _newTodo(cells[row * 7 + col].date),
                  ),
                ),
            ],
          ),
          for (final bar in bars)
            if (bar.lane < _visibleLanes &&
                bar.endCol >= bar.startCol &&
                byId[bar.todoId] != null)
              Positioned(
                left: bar.startCol * cellWidth + (bar.isStart ? 2.0 : 0.0),
                width:
                    (bar.endCol - bar.startCol + 1) * cellWidth -
                    (bar.isStart ? 2.0 : 0.0) -
                    (bar.isEnd ? 2.0 : 0.0),
                top: _barTop + bar.lane * (_barHeight + _barGap),
                height: _barHeight,
                child: IgnorePointer(
                  child: _Bar(
                    todo: byId[bar.todoId]!,
                    showTitle: bar.isStart,
                    isStart: bar.isStart,
                    isEnd: bar.isEnd,
                  ),
                ),
              ),
        ],
      ),
    );
  }
}

class _MonthHeader extends StatelessWidget {
  const _MonthHeader({
    required this.monthKey,
    required this.text,
    required this.direction,
    required this.onPrev,
    required this.onNext,
  });

  final String monthKey;
  final String text;
  final int direction;
  final VoidCallback onPrev;
  final VoidCallback onNext;

  @override
  Widget build(BuildContext context) {
    final colors = AppColors.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 4),
      child: Row(
        children: [
          IconButton(
            tooltip: '上一月',
            icon: const EpIcon(Ep.arrowLeft, size: 18),
            onPressed: onPrev,
          ),
          Expanded(
            child: DirectionalSlideSwitcher(
              direction: direction,
              offset: 0.14,
              duration: AppMotion.fast,
              child: Text(
                text,
                key: ValueKey('month-title-$monthKey'),
                textAlign: TextAlign.center,
                style: TextStyle(
                  fontSize: 16,
                  fontWeight: FontWeight.w600,
                  color: colors.textPrimary,
                ),
              ),
            ),
          ),
          IconButton(
            tooltip: '下一月',
            icon: const EpIcon(Ep.arrowRight, size: 18),
            onPressed: onNext,
          ),
        ],
      ),
    );
  }
}

class _WeekdayHeader extends StatelessWidget {
  const _WeekdayHeader({required this.colors});

  final AppColors colors;

  @override
  Widget build(BuildContext context) {
    const names = ['一', '二', '三', '四', '五', '六', '日'];
    return Container(
      padding: const EdgeInsets.symmetric(vertical: 7),
      decoration: BoxDecoration(
        border: Border(bottom: BorderSide(color: colors.border, width: 0.5)),
      ),
      child: Row(
        children: [
          for (var i = 0; i < names.length; i++)
            Expanded(
              child: Text(
                names[i],
                textAlign: TextAlign.center,
                style: TextStyle(
                  fontSize: FontSizes.meta,
                  fontWeight: FontWeight.w500,
                  color: i >= 5 ? colors.textTertiary : colors.textSecondary,
                ),
              ),
            ),
        ],
      ),
    );
  }
}

class _DayCell extends StatelessWidget {
  const _DayCell({
    required this.cell,
    required this.selected,
    required this.lunar,
    required this.holiday,
    required this.hiddenCount,
    required this.colors,
    required this.onTap,
    required this.onLongPress,
  });

  final CalendarCell cell;
  final bool selected;
  final LunarDay? lunar;
  final HolidayInfo? holiday;
  final int hiddenCount;
  final AppColors colors;
  final VoidCallback onTap;
  final VoidCallback onLongPress;

  @override
  Widget build(BuildContext context) {
    final reduce = MediaQuery.disableAnimationsOf(context);
    final faded = cell.isCurrentMonth ? 1.0 : 0.38;
    final lunarText = lunar;
    final (lunarColor, lunarWeight) = switch (lunarText?.kind) {
      LunarTextKind.festival => (kDanger, FontWeight.w500),
      LunarTextKind.solarTerm => (kSuccess, FontWeight.w500),
      _ => (colors.textTertiary, FontWeight.normal),
    };
    final day = Text(
      '${cell.date.day}',
      style: TextStyle(
        fontSize: 13,
        fontWeight: cell.isToday || selected
            ? FontWeight.w600
            : FontWeight.w500,
        color: cell.isToday ? Colors.white : colors.textPrimary,
        fontFeatures: const [FontFeature.tabularFigures()],
      ),
    );
    final h = holiday;
    return Semantics(
      button: true,
      selected: selected,
      label: formatYmd(cell.date),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: onTap,
        onLongPress: onLongPress,
        child: Container(
          decoration: BoxDecoration(
            border: Border(
              bottom: BorderSide(color: colors.dividerSubtle, width: 0.5),
              right: BorderSide(color: colors.dividerSubtle, width: 0.5),
            ),
          ),
          padding: const EdgeInsets.all(1.5),
          child: AnimatedContainer(
            duration: reduce ? Duration.zero : AppMotion.fast,
            curve: AppMotion.standard,
            padding: const EdgeInsets.only(top: 1.5),
            decoration: BoxDecoration(
              color: selected ? colors.rowHighlight : Colors.transparent,
              borderRadius: BorderRadius.circular(Radii.md),
              border: Border.all(
                color: selected
                    ? kPrimary.withValues(alpha: 0.35)
                    : Colors.transparent,
                width: 1,
              ),
            ),
            child: Opacity(
              opacity: faded,
              child: Column(
                children: [
                  SizedBox(
                    height: 22,
                    child: Row(
                      mainAxisAlignment: MainAxisAlignment.center,
                      children: [
                        if (cell.isToday)
                          Container(
                            width: 22,
                            height: 22,
                            alignment: Alignment.center,
                            decoration: BoxDecoration(
                              color: kPrimary,
                              shape: BoxShape.circle,
                              boxShadow: [
                                BoxShadow(
                                  color: kPrimary.withValues(alpha: 0.3),
                                  blurRadius: 6,
                                  offset: const Offset(0, 2),
                                ),
                              ],
                            ),
                            child: day,
                          )
                        else
                          day,
                        if (h != null)
                          Container(
                            margin: const EdgeInsets.only(left: 2),
                            padding: const EdgeInsets.symmetric(
                              horizontal: 2.5,
                              vertical: 1,
                            ),
                            decoration: BoxDecoration(
                              color: h.isOffDay ? kHolidayOff : kHolidayWork,
                              borderRadius: BorderRadius.circular(3),
                            ),
                            child: Text(
                              h.isOffDay ? '休' : '班',
                              style: const TextStyle(
                                fontSize: 8,
                                height: 1,
                                color: Colors.white,
                                fontWeight: FontWeight.w600,
                              ),
                            ),
                          ),
                      ],
                    ),
                  ),
                  SizedBox(
                    height: 12,
                    child: Text(
                      lunarText?.text ?? '',
                      maxLines: 1,
                      overflow: TextOverflow.clip,
                      style: TextStyle(
                        fontSize: 9,
                        height: 1.2,
                        color: lunarColor,
                        fontWeight: lunarWeight,
                      ),
                    ),
                  ),
                  const Spacer(),
                  if (hiddenCount > 0)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 1.5),
                      child: Container(
                        padding: const EdgeInsets.symmetric(horizontal: 4),
                        decoration: BoxDecoration(
                          color: colors.bgTertiary,
                          borderRadius: BorderRadius.circular(Radii.pill),
                        ),
                        child: Text(
                          '+$hiddenCount',
                          style: TextStyle(
                            fontSize: 8.5,
                            height: 1.25,
                            color: colors.textSecondary,
                          ),
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _Bar extends StatelessWidget {
  const _Bar({
    required this.todo,
    required this.showTitle,
    required this.isStart,
    required this.isEnd,
  });

  final Todo todo;
  final bool showTitle;
  final bool isStart;
  final bool isEnd;

  @override
  Widget build(BuildContext context) => Opacity(
    opacity: todo.completed ? 0.45 : 1,
    child: Container(
      padding: const EdgeInsets.symmetric(horizontal: 4),
      alignment: Alignment.centerLeft,
      decoration: BoxDecoration(
        color: todoColor(todo.color),
        borderRadius: BorderRadius.horizontal(
          left: Radius.circular(isStart ? 3.5 : 0),
          right: Radius.circular(isEnd ? 3.5 : 0),
        ),
      ),
      child: showTitle
          ? Text(
              todo.title,
              maxLines: 1,
              overflow: TextOverflow.clip,
              softWrap: false,
              style: TextStyle(
                fontSize: 9.5,
                height: 1.2,
                color: Colors.white,
                decoration: todo.completed ? TextDecoration.lineThrough : null,
                decorationColor: Colors.white,
              ),
            )
          : null,
    ),
  );
}
