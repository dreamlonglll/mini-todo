// App 根组件：主题（跟随系统深浅色）、中文本地化、注入 AppState 与平台能力，首页。
// 提醒通知（[ReminderScheduler]，可选）：启动 / 回到前台时结算 + 重排，本地数据变了（changeSeq）去抖重排，
// 点通知打开对应待办的只读详情。
// 自动同步（[AutoSyncController]）：启动、回到前台、本地写操作去抖、前台定时；后台周期任务（[BackgroundSyncScheduler]，
// 可选）在 App 进程里另起 isolate 执行，经 [MainIsolateBridge] 与这里协调：界面不在前台时由这里同步并重排提醒；
// 启动时后台任务正在跑（自己排提醒）就等它结束再开始排提醒，两边不会同时改提醒的排程记录。

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import 'data/repository.dart';
import 'services/app_updater.dart';
import 'services/auto_sync.dart';
import 'services/isolate_bridge.dart';
import 'services/platform_services.dart';
import 'services/reminder_scheduler.dart';
import 'state/app_state.dart';
import 'ui/editor/editor_page.dart';
import 'ui/home/home_page.dart';
import 'ui/theme.dart';

class MiniTodoApp extends StatefulWidget {
  const MiniTodoApp({
    super.key,
    required this.repository,
    required this.services,
    this.reminders,
    this.background,
    this.updater,
    this.polling = true,
  });

  final TodoRepository repository;
  final PlatformServices services;

  /// 提醒通知（测试里多半不给：不排任何通知）
  final ReminderScheduler? reminders;

  /// 后台周期同步（WorkManager；测试里不给：只有前台的自动同步，也不与后台任务协调）
  final BackgroundSyncScheduler? background;

  /// 应用内更新检查与 APK 下载安装（测试里按需注入；不给时启动不联网）
  final AppUpdateController? updater;

  /// 是否轮询变更（测试里关掉）
  final bool polling;

  @override
  State<MiniTodoApp> createState() => _MiniTodoAppState();
}

class _MiniTodoAppState extends State<MiniTodoApp> {
  late final AppState _state = AppState(widget.repository)..init();
  late final AutoSyncController _autoSync = AutoSyncController(
    state: _state,
    background: widget.background,
  );
  final GlobalKey<NavigatorState> _navigator = GlobalKey<NavigatorState>();
  AppLifecycleListener? _lifecycle;
  MainIsolateBridge? _bridge;
  bool _foreground = true;
  int? _remindersSeenSeq;

  /// 提醒调度已开始（启动时后台任务在跑就等它结束；之前不做任何结算 / 重排）
  bool _remindersReady = false;

  @override
  void initState() {
    super.initState();
    _state.onLocalWrite = _autoSync.notifyLocalChange;
    var workerDone = Future<void>.value();
    if (widget.background != null) {
      final bridge = _bridge = MainIsolateBridge(
        isForeground: () => _foreground,
        onBackgroundSync: _syncForBackgroundTask,
      )..attach();
      workerDone = bridge.waitForWorker();
    }
    final reminders = widget.reminders;
    if (reminders != null) {
      reminders.onOpenTodo = _openTodoFromNotification;
      unawaited(
        workerDone.then((_) {
          if (!mounted) return;
          _remindersReady = true;
          unawaited(reminders.start());
        }),
      );
      reminders.setForeground(true);
      _state.addListener(_onStateChanged);
    }
    unawaited(_autoSync.start());
    final updater = widget.updater;
    if (updater != null) unawaited(updater.checkOnStartup());
    _lifecycle = AppLifecycleListener(
      onShow: () {
        _foreground = true;
        _autoSync.setForeground(true);
      },
      onResume: () {
        if (updater != null) unawaited(updater.onAppResumed());
        if (reminders == null) return;
        if (_remindersReady) unawaited(reminders.refresh());
        reminders.setForeground(true);
      },
      onHide: () {
        _foreground = false;
        reminders?.setForeground(false);
        _autoSync.setForeground(false);
      },
    );
  }

  /// 本地数据变了（本机写操作、同步拉到变化、提醒推进）：去抖重排
  void _onStateChanged() {
    if (!_remindersReady) return;
    final seq = _state.loadedChangeSeq;
    if (seq == null || seq == _remindersSeenSeq) return;
    _remindersSeenSeq = seq;
    widget.reminders?.scheduleRefresh();
  }

  /// 后台任务转来的（界面不在前台）：同步，再按同步后的数据重排提醒（做完后台任务才结束，进程随后可能被冻结）
  Future<void> _syncForBackgroundTask() async {
    await _autoSync.syncFromBackground();
    final reminders = widget.reminders;
    if (reminders != null && _remindersReady) await reminders.refresh();
  }

  /// 点了通知：在当前页面上打开那条待办的只读详情（冷启动时等首页建好再打开）
  void _openTodoFromNotification(int todoId) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _navigator.currentState?.push(
        MaterialPageRoute<void>(builder: (_) => EditorPage(todoId: todoId)),
      );
    });
    WidgetsBinding.instance.scheduleFrame();
  }

  @override
  void dispose() {
    _lifecycle?.dispose();
    _bridge?.detach();
    _autoSync.dispose();
    _state.onLocalWrite = null;
    _state.removeListener(_onStateChanged);
    widget.reminders?.onOpenTodo = null;
    widget.reminders?.setForeground(false);
    _state.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => MultiProvider(
    providers: [
      ChangeNotifierProvider<AppState>.value(value: _state),
      Provider<PlatformServices>.value(value: widget.services),
      Provider<ReminderScheduler?>.value(value: widget.reminders),
      Provider<AutoSyncController?>.value(value: _autoSync),
      ChangeNotifierProvider<AppUpdateController?>.value(value: widget.updater),
    ],
    child: MaterialApp(
      navigatorKey: _navigator,
      title: 'Mini Todo',
      debugShowCheckedModeBanner: false,
      theme: buildTheme(Brightness.light),
      darkTheme: buildTheme(Brightness.dark),
      themeMode: ThemeMode.system,
      locale: const Locale('zh', 'CN'),
      supportedLocales: const [Locale('zh', 'CN'), Locale('en', 'US')],
      localizationsDelegates: GlobalMaterialLocalizations.delegates,
      home: HomePage(polling: widget.polling),
    ),
  );
}

/// 打开数据库失败时的错误页
class StartupErrorApp extends StatelessWidget {
  const StartupErrorApp({super.key, required this.message});

  final String message;

  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'Mini Todo',
    debugShowCheckedModeBanner: false,
    theme: buildTheme(Brightness.light),
    darkTheme: buildTheme(Brightness.dark),
    locale: const Locale('zh', 'CN'),
    supportedLocales: const [Locale('zh', 'CN'), Locale('en', 'US')],
    localizationsDelegates: GlobalMaterialLocalizations.delegates,
    home: Builder(
      builder: (context) {
        final colors = AppColors.of(context);
        return Scaffold(
          body: SafeArea(
            child: Padding(
              padding: const EdgeInsets.all(24),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisAlignment: MainAxisAlignment.center,
                children: [
                  Text(
                    '无法打开数据库',
                    style: TextStyle(
                      fontSize: 20,
                      fontWeight: FontWeight.w600,
                      color: colors.textPrimary,
                    ),
                  ),
                  const SizedBox(height: 12),
                  SelectableText(
                    message,
                    style: TextStyle(color: colors.textSecondary, height: 1.5),
                  ),
                  const SizedBox(height: 12),
                  Text(
                    '数据没有被修改。请重启应用重试；如果一直失败，请把这段文字反馈给开发者。',
                    style: TextStyle(color: colors.textTertiary, fontSize: 13),
                  ),
                ],
              ),
            ),
          ),
        );
      },
    ),
  );
}
