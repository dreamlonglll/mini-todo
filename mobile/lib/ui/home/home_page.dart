// 首页：抽屉（清单）+ 标题栏（清单名、列表 / 四象限、同步、日历、设置）+ 当前清单的列表或四象限 + 新建按钮。
// App 回到前台时检查一次变更、恢复 5 秒轮询；进入后台停止轮询。

import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../services/app_updater.dart';
import '../../state/app_state.dart';
import '../calendar/calendar_page.dart';
import '../editor/editor_page.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import '../motion.dart';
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
    HapticFeedback.selectionClick();
    try {
      await state.setViewMode(listId, quadrant ? kViewList : kViewQuadrant);
    } catch (e) {
      if (mounted) showError(context, '设置视图失败', e);
    }
  }

  @override
  Widget build(BuildContext context) {
    final (loaded, loadError, isEmpty, listId, listTitle, quadrant) = context
        .select<AppState, (bool, String?, bool, int, String, bool)>((s) {
          final id = s.currentListId;
          return (
            s.loaded,
            s.loadError,
            s.entries.isEmpty,
            id,
            s.listName(id),
            s.viewModeOf(id) == kViewQuadrant,
          );
        });
    final state = context.read<AppState>();
    final colors = AppColors.of(context);
    final reduce = MediaQuery.disableAnimationsOf(context);
    final Widget body;
    if (!loaded) {
      body = const Center(
        key: ValueKey('home-loading'),
        child: CircularProgressIndicator(),
      );
    } else if (loadError != null && isEmpty) {
      body = Center(
        key: const ValueKey('home-error'),
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(
                loadError,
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
            onPressed: () {
              HapticFeedback.selectionClick();
              Scaffold.of(context).openDrawer();
            },
          ),
        ),
        titleSpacing: 0,
        title: AnimatedSwitcher(
          duration: reduce ? Duration.zero : AppMotion.fast,
          switchInCurve: AppMotion.standard,
          layoutBuilder: (currentChild, previousChildren) => Stack(
            alignment: Alignment.centerLeft,
            children: [...previousChildren, ?currentChild],
          ),
          transitionBuilder: (child, anim) => reduce
              ? child
              : FadeTransition(
                  opacity: anim,
                  child: SlideTransition(
                    position: Tween<Offset>(
                      begin: const Offset(0, 0.15),
                      end: Offset.zero,
                    ).animate(anim),
                    child: child,
                  ),
                ),
          child: Text(
            listTitle,
            key: ValueKey('title-$listId-$listTitle'),
            overflow: TextOverflow.ellipsis,
          ),
        ),
        bottom: PreferredSize(
          preferredSize: const Size.fromHeight(0.5),
          child: Divider(
            height: 0.5,
            thickness: 0.5,
            color: colors.border.withValues(alpha: 0.6),
          ),
        ),
        actions: [
          IconButton(
            tooltip: quadrant ? '列表视图' : '四象限视图',
            icon: AnimatedSwitcher(
              duration: reduce ? Duration.zero : AppMotion.fast,
              transitionBuilder: (child, anim) => reduce
                  ? child
                  : FadeTransition(
                      opacity: anim,
                      child: ScaleTransition(
                        scale: Tween<double>(begin: 0.85, end: 1.0).animate(anim),
                        child: child,
                      ),
                    ),
              child: quadrant
                  ? const EpIcon(Ep.list, key: ValueKey('mode-list'))
                  : const EpIcon.app(
                      AppIcons.quadGrid,
                      key: ValueKey('mode-quad'),
                    ),
            ),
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
          Builder(
            builder: (context) {
              final hasUpdate = context.select<AppUpdateController?, bool>(
                (u) => u?.hasInstallableUpdate ?? false,
              );
              return IconButton(
                tooltip: hasUpdate ? '设置（有新版本）' : '设置',
                icon: Stack(
                  clipBehavior: Clip.none,
                  children: [
                    const EpIcon(Ep.setting),
                    if (hasUpdate)
                      Positioned(
                        right: -2,
                        top: -2,
                        child: Container(
                          width: 8,
                          height: 8,
                          decoration: BoxDecoration(
                            color: kDanger,
                            shape: BoxShape.circle,
                            border: Border.all(
                              color: colors.background,
                              width: 1.4,
                            ),
                          ),
                        ),
                      ),
                  ],
                ),
                onPressed: () => Navigator.of(context).push(
                  MaterialPageRoute<void>(builder: (_) => const SettingsPage()),
                ),
              );
            },
          ),
        ],
      ),
      body: AnimatedSwitcher(
        duration: reduce ? Duration.zero : AppMotion.medium,
        switchInCurve: AppMotion.standard,
        switchOutCurve: Curves.easeInCubic,
        transitionBuilder: (child, anim) => reduce
            ? child
            : FadeTransition(
                opacity: anim,
                child: ScaleTransition(
                  scale: Tween<double>(begin: 0.985, end: 1.0).animate(anim),
                  child: child,
                ),
              ),
        child: body,
      ),
      floatingActionButton: state.loaded
          ? TapScale(
              haptic: true,
              child: FloatingActionButton(
                tooltip: '新建待办',
                onPressed: () => openTodoEditor(
                  context,
                  preset: NewTodoPreset(listId: listId),
                ),
                child: const EpIcon(Ep.plus, color: Colors.white, size: 24),
              ),
            )
          : null,
    );
  }
}
