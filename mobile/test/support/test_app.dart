// 测试工具：假的平台能力、把页面包进带 Provider 的 MaterialApp。

import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:mini_todo/app.dart';
import 'package:mini_todo/services/app_updater.dart';
import 'package:mini_todo/services/auto_sync.dart';
import 'package:mini_todo/services/platform_services.dart';
import 'package:mini_todo/services/reminder_scheduler.dart';
import 'package:mini_todo/state/app_state.dart';
import 'package:mini_todo/ui/home/home_page.dart';
import 'package:mini_todo/ui/theme.dart';
import 'package:provider/provider.dart';

import 'fake_repository.dart';

class FakeServices implements PlatformServices {
  PickedImage? nextImage;
  (int, int)? dimensions;
  final List<Uri> opened = [];

  @override
  Future<PickedImage?> pickImage() async => nextImage;

  @override
  Future<bool> openExternal(Uri uri) async {
    opened.add(uri);
    return true;
  }

  @override
  Future<(int, int)?> imageDimensions(Uint8List bytes) async => dimensions;
}

/// 按手机屏幕（360×800 逻辑像素）测试
void usePhoneScreen(WidgetTester tester) {
  tester.view.physicalSize = const Size(1080, 2400);
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.reset);
}

/// 整个 App（首页），返回它的 AppState
Future<AppState> pumpMiniTodo(
  WidgetTester tester,
  FakeRepository repo, {
  FakeServices? services,
  ReminderScheduler? reminders,
  AppUpdateController? updater,
}) async {
  usePhoneScreen(tester);
  await tester.pumpWidget(
    MiniTodoApp(
      repository: repo,
      services: services ?? FakeServices(),
      reminders: reminders,
      updater: updater,
      polling: false,
    ),
  );
  await tester.pumpAndSettle();
  return Provider.of<AppState>(
    tester.element(find.byType(HomePage)),
    listen: false,
  );
}

/// 单独一个页面（已初始化好的 AppState）
Future<void> pumpPage(
  WidgetTester tester,
  AppState state,
  Widget page, {
  FakeServices? services,
  ReminderScheduler? reminders,
  AutoSyncController? autoSync,
  AppUpdateController? updater,
}) async {
  usePhoneScreen(tester);
  await tester.pumpWidget(
    MultiProvider(
      providers: [
        ChangeNotifierProvider<AppState>.value(value: state),
        Provider<PlatformServices>.value(value: services ?? FakeServices()),
        Provider<ReminderScheduler?>.value(value: reminders),
        Provider<AutoSyncController?>.value(value: autoSync),
        ChangeNotifierProvider<AppUpdateController?>.value(value: updater),
      ],
      child: MaterialApp(
        theme: buildTheme(Brightness.light),
        locale: const Locale('zh', 'CN'),
        supportedLocales: const [Locale('zh', 'CN')],
        localizationsDelegates: GlobalMaterialLocalizations.delegates,
        home: _Launcher(page: page),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

/// 首页是一张空白页，被测页面压在它上面（页面自己 pop 时回到这里）
class _Launcher extends StatefulWidget {
  const _Launcher({required this.page});

  final Widget page;

  @override
  State<_Launcher> createState() => _LauncherState();
}

class _LauncherState extends State<_Launcher> {
  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      Navigator.of(context)
          .push(MaterialPageRoute<void>(builder: (_) => widget.page));
    });
  }

  @override
  Widget build(BuildContext context) =>
      const Scaffold(body: Center(child: Text('launcher')));
}

/// 已加载好的 AppState
Future<AppState> loadedState(FakeRepository repo) async {
  final state = AppState(repo);
  await state.init();
  return state;
}
