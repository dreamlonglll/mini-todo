// App 根组件：主题（跟随系统深浅色）、中文本地化、注入 AppState 与平台能力，首页。
// 提醒通知（[ReminderScheduler]，可选）：启动 / 回到前台时结算 + 重排，本地数据变了（changeSeq）去抖重排，
// 点通知打开对应待办的只读详情。

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import 'data/repository.dart';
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
    this.polling = true,
  });

  final TodoRepository repository;
  final PlatformServices services;

  /// 提醒通知（测试里多半不给：不排任何通知）
  final ReminderScheduler? reminders;

  /// 是否轮询变更（测试里关掉）
  final bool polling;

  @override
  State<MiniTodoApp> createState() => _MiniTodoAppState();
}

class _MiniTodoAppState extends State<MiniTodoApp> {
  late final AppState _state = AppState(widget.repository)..init();
  final GlobalKey<NavigatorState> _navigator = GlobalKey<NavigatorState>();
  AppLifecycleListener? _lifecycle;
  int? _remindersSeenSeq;

  @override
  void initState() {
    super.initState();
    final reminders = widget.reminders;
    if (reminders != null) {
      reminders.onOpenTodo = _openTodoFromNotification;
      unawaited(reminders.start());
      reminders.setForeground(true);
      _state.addListener(_onStateChanged);
      _lifecycle = AppLifecycleListener(
        onResume: () {
          unawaited(reminders.refresh());
          reminders.setForeground(true);
        },
        onHide: () => reminders.setForeground(false),
      );
    }
  }

  /// 本地数据变了（本机写操作、同步拉到变化、提醒推进）：去抖重排
  void _onStateChanged() {
    final seq = _state.loadedChangeSeq;
    if (seq == null || seq == _remindersSeenSeq) return;
    _remindersSeenSeq = seq;
    widget.reminders?.scheduleRefresh();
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
