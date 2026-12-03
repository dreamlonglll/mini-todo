// 更新功能 Widget 测试：首页红点、设置页检查更新、升级底部面板（下载/安装/权限引导/无适配包兜底）。

import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:mini_todo/logic/update_logic.dart';
import 'package:mini_todo/services/app_updater.dart';
import 'package:mini_todo/ui/settings/settings_page.dart';

import 'app_updater_test.dart';
import 'support/fake_repository.dart';
import 'support/test_app.dart';

/// 在 `testWidgets`（FakeAsync）中等待含真实磁盘 I/O 的下载/校验/安装任务结束：
/// 每次在真实事件循环短暂让出以完成系统 I/O，再 `pump` 冲刷 FakeAsync 微任务与界面重建。
Future<void> _waitForUpdaterIdle(
  WidgetTester tester,
  AppUpdateController updater,
) async {
  for (var i = 0; i < 100 && updater.isBusyDownloadOrInstall; i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 10)),
    );
    await tester.pump();
  }
  await tester.pumpAndSettle();
}

void main() {
  late Directory tempDir;

  setUp(() async {
    tempDir = await Directory.systemTemp.createTemp('mini_todo_update_ui_');
  });

  tearDown(() async {
    if (await tempDir.exists()) {
      await tempDir.delete(recursive: true);
    }
  });

  testWidgets('首页：启动检测到适配本机的新版本时设置图标提示有新版本', (tester) async {
    const base =
        'https://github.com/dreamlonglll/mini-todo/releases/download/v3.3.0';
    final transport = FakeTransport()
      ..texts[kReleasesApiUrl] = jsonEncode([
        {
          'tag_name': 'v3.3.0',
          'html_url':
              'https://github.com/dreamlonglll/mini-todo/releases/tag/v3.3.0',
          'body': '- 修复同步体验',
          'assets': [
            {
              'name': 'mini-todo_3.3.0_android-arm64-v8a.apk',
              'browser_download_url':
                  '$base/mini-todo_3.3.0_android-arm64-v8a.apk',
              'size': 27400000,
            },
          ],
        },
      ]);
    final updater = AppUpdateController(
      installer: FakeInstaller(tempDir),
      transport: transport,
      currentVersionProvider: () => '3.2.0',
    );
    addTearDown(updater.dispose);

    await pumpMiniTodo(tester, FakeRepository(), updater: updater);
    expect(find.byTooltip('设置（有新版本）'), findsOneWidget);
  });

  testWidgets('设置页：已是最新时提示；有新版本时弹窗下载校验并调起安装', (tester) async {
    final apkBytes = utf8.encode('valid-apk-data');
    final apkHash = sha256.convert(apkBytes).toString().toLowerCase();
    const base =
        'https://github.com/dreamlonglll/mini-todo/releases/download/v3.3.0';
    const apkName = 'mini-todo_3.3.0_android-arm64-v8a.apk';

    final transport = FakeTransport()
      ..texts[kReleasesApiUrl] = jsonEncode([
        {
          'tag_name': 'v3.2.0',
          'html_url':
              'https://github.com/dreamlonglll/mini-todo/releases/tag/v3.2.0',
          'body': '',
          'assets': const [],
        },
      ]);
    final installer = FakeInstaller(tempDir);
    final updater = AppUpdateController(
      installer: installer,
      transport: transport,
      currentVersionProvider: () => '3.2.0',
    );
    addTearDown(updater.dispose);

    final state = await loadedState(FakeRepository());
    await pumpPage(tester, state, const SettingsPage(), updater: updater);

    await tester.scrollUntilVisible(
      find.text('检查更新'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.ensureVisible(find.text('检查更新'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('检查更新'));
    await tester.pumpAndSettle();
    expect(find.text('当前已是最新版本'), findsWidgets);

    // 远端发布新版本后再次点击检查更新
    transport
      ..texts[kReleasesApiUrl] = jsonEncode([
        {
          'tag_name': 'v3.3.0',
          'html_url':
              'https://github.com/dreamlonglll/mini-todo/releases/tag/v3.3.0',
          'body': '- 新增应用内升级',
          'assets': [
            {
              'name': apkName,
              'browser_download_url': '$base/$apkName',
              'size': apkBytes.length,
            },
            {
              'name': 'SHA256SUMS.txt',
              'browser_download_url': '$base/SHA256SUMS.txt',
              'size': 128,
            },
          ],
        },
      ])
      ..texts['$base/SHA256SUMS.txt'] = '$apkHash  $apkName\n'
      ..files['$base/$apkName'] = apkBytes;

    await tester.ensureVisible(find.text('检查更新'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('检查更新'));
    await tester.pumpAndSettle();
    expect(find.text('发现新版本 v3.3.0'), findsOneWidget);
    expect(find.text('下载并安装'), findsOneWidget);

    await tester.tap(find.text('下载并安装'));
    await tester.pump();
    await _waitForUpdaterIdle(tester, updater);
    expect(installer.installedPaths.single, endsWith(apkName));
    expect(find.textContaining('已下载并通过 SHA-256 校验'), findsOneWidget);
    expect(find.text('立即安装'), findsWidgets);
  });

  testWidgets('设置页：缺少安装权限时引导前往系统设置并支持跳转发布页', (tester) async {
    final apkBytes = utf8.encode('perm-test-apk');
    final apkHash = sha256.convert(apkBytes).toString().toLowerCase();
    const base =
        'https://github.com/dreamlonglll/mini-todo/releases/download/v3.3.0';
    const apkName = 'mini-todo_3.3.0_android-arm64-v8a.apk';

    final transport = FakeTransport()
      ..texts[kReleasesApiUrl] = jsonEncode([
        {
          'tag_name': 'v3.3.0',
          'html_url':
              'https://github.com/dreamlonglll/mini-todo/releases/tag/v3.3.0',
          'body': '- 权限测试',
          'assets': [
            {
              'name': apkName,
              'browser_download_url': '$base/$apkName',
              'size': apkBytes.length,
            },
            {
              'name': 'SHA256SUMS.txt',
              'browser_download_url': '$base/SHA256SUMS.txt',
              'size': 128,
            },
          ],
        },
      ])
      ..texts['$base/SHA256SUMS.txt'] = '$apkHash  $apkName\n'
      ..files['$base/$apkName'] = apkBytes;
    final installer = FakeInstaller(tempDir)..installGranted = false;
    final services = FakeServices();
    final updater = AppUpdateController(
      installer: installer,
      transport: transport,
      currentVersionProvider: () => '3.2.0',
    );
    addTearDown(updater.dispose);

    final state = await loadedState(FakeRepository());
    await pumpPage(
      tester,
      state,
      const SettingsPage(),
      services: services,
      updater: updater,
    );

    await tester.scrollUntilVisible(
      find.text('检查更新'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.ensureVisible(find.text('检查更新'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('检查更新'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('下载并安装'));
    await tester.pump();
    await _waitForUpdaterIdle(tester, updater);

    expect(find.text('前往开启安装权限'), findsOneWidget);
    await tester.tap(find.text('前往开启安装权限'));
    await tester.pumpAndSettle();
    expect(installer.openSettingsCalls, 1);

    await tester.tap(find.text('前往发布页'));
    await tester.pumpAndSettle();
    expect(
      services.opened.single.toString(),
      'https://github.com/dreamlonglll/mini-todo/releases/tag/v3.3.0',
    );
  });

  testWidgets('设置页：该版本无适配本机 ABI 的 APK 时明确提示并可前往发布页', (tester) async {
    // 只有模拟器用的 x86_64 包，设备是 arm64 / armeabi-v7a
    final transport = FakeTransport()
      ..texts[kReleasesApiUrl] = jsonEncode([
        {
          'tag_name': 'v3.3.0',
          'html_url':
              'https://github.com/dreamlonglll/mini-todo/releases/tag/v3.3.0',
          'body': '- 只有模拟器包',
          'assets': [
            {
              'name': 'mini-todo_3.3.0_android-x86_64.apk',
              'browser_download_url': 'https://github.com/dreamlonglll/mini-todo/releases/download/v3.3.0/mini-todo_3.3.0_android-x86_64.apk',
              'size': 29300000,
            },
          ],
        },
      ]);
    final services = FakeServices();
    final updater = AppUpdateController(
      installer: FakeInstaller(tempDir),
      transport: transport,
      currentVersionProvider: () => '3.2.0',
    );
    addTearDown(updater.dispose);

    final state = await loadedState(FakeRepository());
    await pumpPage(
      tester,
      state,
      const SettingsPage(),
      services: services,
      updater: updater,
    );

    await tester.scrollUntilVisible(
      find.text('检查更新'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.ensureVisible(find.text('检查更新'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('检查更新'));
    await tester.pumpAndSettle();

    expect(find.textContaining('当前版本暂未提供适配本设备'), findsOneWidget);
    expect(find.text('下载并安装'), findsNothing);
    await tester.tap(find.text('前往发布页'));
    await tester.pumpAndSettle();
    expect(
      services.opened.single.toString(),
      'https://github.com/dreamlonglll/mini-todo/releases/tag/v3.3.0',
    );
  });
}
