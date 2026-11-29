// App 根组件：主题（跟随系统深浅色）、中文本地化、注入 AppState 与平台能力，首页。

import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import 'data/repository.dart';
import 'services/platform_services.dart';
import 'state/app_state.dart';
import 'ui/home/home_page.dart';
import 'ui/theme.dart';

class MiniTodoApp extends StatefulWidget {
  const MiniTodoApp({
    super.key,
    required this.repository,
    required this.services,
    this.polling = true,
  });

  final TodoRepository repository;
  final PlatformServices services;

  /// 是否轮询变更（测试里关掉）
  final bool polling;

  @override
  State<MiniTodoApp> createState() => _MiniTodoAppState();
}

class _MiniTodoAppState extends State<MiniTodoApp> {
  late final AppState _state = AppState(widget.repository)..init();

  @override
  void dispose() {
    _state.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => MultiProvider(
    providers: [
      ChangeNotifierProvider<AppState>.value(value: _state),
      Provider<PlatformServices>.value(value: widget.services),
    ],
    child: MaterialApp(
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
