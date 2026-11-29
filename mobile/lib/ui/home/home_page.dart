// 首页：抽屉（清单）+ 标题栏（清单名、列表 / 四象限、同步、日历、设置）+ 当前清单的列表或四象限 + 新建按钮。
// App 回到前台时检查一次变更、恢复 5 秒轮询；进入后台停止轮询。

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../state/app_state.dart';
import '../calendar/calendar_page.dart';
import '../editor/editor_page.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import '../settings/settings_page.dart';
import '../theme.dart';
import 'list_drawer.dart';
import 'quadrant_view.dart';
import 'sync_action.dart';
import 'todo_list_view.dart';

class HomePage extends StatefulWidget {
  const HomePage({super.key, this.polling = true});

  /// 是否轮询变更（测试里关掉）
  final bool polling;

  @override
  State<HomePage> createState() => _HomePageState();
}

class _HomePageState extends State<HomePage> with WidgetsBindingObserver {
  StreamSubscription<String>? _errors;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    final state = context.read<AppState>();
    _errors = state.errors.listen((text) {
      if (mounted) showMessage(context, text, kind: MessageKind.error);
    });
    if (widget.polling) state.startPolling();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _errors?.cancel();
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState lifecycle) {
    final state = context.read<AppState>();
    switch (lifecycle) {
      case AppLifecycleState.resumed:
        state.refreshIfChanged();
        if (widget.polling) state.startPolling();
      case AppLifecycleState.paused || AppLifecycleState.hidden:
        state.stopPolling();
      default:
        break;
    }
  }

  Future<void> _toggleView(AppState state, int listId, bool quadrant) async {
    try {
      await state.setViewMode(listId, quadrant ? kViewList : kViewQuadrant);
    } catch (e) {
      if (mounted) showError(context, '设置视图失败', e);
    }
  }

  @override
  Widget build(BuildContext context) {
    final state = context.watch<AppState>();
    final colors = AppColors.of(context);
    final listId = state.currentListId;
    final quadrant = state.viewModeOf(listId) == kViewQuadrant;
    final Widget body;
    if (!state.loaded) {
      body = const Center(child: CircularProgressIndicator());
    } else if (state.loadError != null && state.entries.isEmpty) {
      body = Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(
                state.loadError!,
                textAlign: TextAlign.center,
                style: TextStyle(color: colors.textSecondary),
              ),
              const SizedBox(height: 12),
              OutlinedButton(onPressed: state.reload, child: const Text('重试')),
            ],
          ),
        ),
      );
    } else if (quadrant) {
      body = QuadrantView(key: ValueKey('quadrant-$listId'), listId: listId);
    } else {
      body = TodoListView(key: ValueKey('list-$listId'), listId: listId);
    }
    return Scaffold(
      drawer: const ListDrawer(),
      appBar: AppBar(
        leading: Builder(
          builder: (context) => IconButton(
            tooltip: '清单',
            icon: const EpIcon(Ep.expand),
            onPressed: () => Scaffold.of(context).openDrawer(),
          ),
        ),
        titleSpacing: 0,
        title: Text(state.listName(listId), overflow: TextOverflow.ellipsis),
        actions: [
          IconButton(
            tooltip: quadrant ? '列表视图' : '四象限视图',
            icon: quadrant
                ? const EpIcon(Ep.list)
                : const EpIcon.app(AppIcons.quadGrid),
            onPressed: () => _toggleView(state, listId, quadrant),
          ),
          const SyncButton(),
          IconButton(
            tooltip: '日历',
            icon: const EpIcon(Ep.calendar),
            onPressed: () => Navigator.of(context).push(
              MaterialPageRoute<void>(builder: (_) => const CalendarPage()),
            ),
          ),
          IconButton(
            tooltip: '设置',
            icon: const EpIcon(Ep.setting),
            onPressed: () => Navigator.of(context).push(
              MaterialPageRoute<void>(builder: (_) => const SettingsPage()),
            ),
          ),
        ],
      ),
      body: body,
      floatingActionButton: state.loaded
          ? FloatingActionButton(
              tooltip: '新建待办',
              onPressed: () => openTodoEditor(
                context,
                preset: NewTodoPreset(listId: listId),
              ),
              child: const EpIcon(Ep.plus, color: Colors.white, size: 24),
            )
          : null,
    );
  }
}
