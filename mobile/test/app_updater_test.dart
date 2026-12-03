// AppUpdateController 单元测试 + 基于本机 HttpServer 的真实流式下载与 SHA-256 校验测试。

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mini_todo/logic/update_logic.dart';
import 'package:mini_todo/services/app_updater.dart';
import 'package:mini_todo/services/update_installer.dart';

class FakeInstaller implements UpdateInstaller {
  FakeInstaller(
    this.cacheDir, {
    this.abis = const ['arm64-v8a', 'armeabi-v7a'],
  });

  final Directory cacheDir;
  List<String> abis;
  bool installGranted = true;
  bool openSettingsOk = true;
  final List<String> installedPaths = [];
  int openSettingsCalls = 0;

  @override
  Future<List<String>> supportedAbis() async => abis;

  @override
  Future<bool> canInstallPackages() async => installGranted;

  @override
  Future<bool> openInstallPermissionSettings() async {
    openSettingsCalls++;
    return openSettingsOk;
  }

  @override
  Future<InstallApkOutcome> installApk(String apkPath) async {
    if (!installGranted) return InstallApkOutcome.permissionRequired;
    installedPaths.add(apkPath);
    return InstallApkOutcome.started;
  }

  @override
  Future<Directory> updatesCacheDir() async {
    if (!await cacheDir.exists()) {
      await cacheDir.create(recursive: true);
    }
    return cacheDir;
  }
}

class FakeTransport implements UpdateTransport {
  final Map<String, String> texts = {};
  final Map<String, List<int>> files = {};
  int downloadCalls = 0;
  int textCalls = 0;
  Completer<void>? pauseDownload;
  Object? nextTextError;

  @override
  Future<String> getText(Uri uri, {Map<String, String>? headers}) async {
    textCalls++;
    if (nextTextError != null) throw nextTextError!;
    final body = texts[uri.toString()];
    if (body == null) throw StateError('HTTP 404: $uri');
    return body;
  }

  @override
  Future<DownloadedFileInfo> downloadFile(
    Uri uri,
    String tempFilePath, {
    required DownloadProgressCallback onProgress,
    required UpdateCancelToken cancelToken,
    Map<String, String>? headers,
  }) async {
    downloadCalls++;
    final bytes = files[uri.toString()];
    if (bytes == null) throw StateError('HTTP 404: $uri');
    onProgress(0, bytes.length);
    if (pauseDownload != null) {
      cancelToken.onCancel(() {
        if (!pauseDownload!.isCompleted) pauseDownload!.complete();
      });
      await pauseDownload!.future;
    }
    if (cancelToken.isCancelled) throw const UpdateCancelledException();
    await File(tempFilePath).writeAsBytes(bytes);
    onProgress(bytes.length, bytes.length);
    final hash = sha256.convert(bytes).toString().toLowerCase();
    return DownloadedFileInfo(bytes: bytes.length, sha256Hex: hash);
  }

  @override
  void close() {}
}

/// GitHub `/releases` 里的一条 Release（手机版：带 arm64 APK 与 SHA256SUMS.txt）
Map<String, Object?> _release({
  required String tag,
  required String baseUrl,
  required int apkSize,
  String? apkDigest,
  bool includeSums = true,
  bool includeArm64 = true,
  bool prerelease = false,
}) {
  final version = releaseVersionOfTag(tag).replaceFirst('v', '');
  final assets = <Map<String, Object?>>[
    if (includeArm64)
      {
        'name': 'mini-todo_${version}_android-arm64-v8a.apk',
        'browser_download_url':
            '$baseUrl/mini-todo_${version}_android-arm64-v8a.apk',
        'size': apkSize,
        'digest': ?apkDigest,
      },
    if (includeSums)
      {
        'name': 'SHA256SUMS.txt',
        'browser_download_url': '$baseUrl/SHA256SUMS.txt',
        'size': 128,
      },
  ];
  return {
    'tag_name': tag,
    'html_url': '$baseUrl/releases/tag/$tag',
    'body': '## 更新内容\n- 应用内更新',
    'draft': false,
    'prerelease': prerelease,
    'assets': assets,
  };
}

/// 只有一条 Release 的 `/releases` 响应
String _releaseJson({
  required String tag,
  required String baseUrl,
  required int apkSize,
  String? apkDigest,
  bool includeSums = true,
  bool includeArm64 = true,
}) => jsonEncode([
  _release(
    tag: tag,
    baseUrl: baseUrl,
    apkSize: apkSize,
    apkDigest: apkDigest,
    includeSums: includeSums,
    includeArm64: includeArm64,
  ),
]);

void main() {
  late Directory tempDir;

  setUp(() async {
    tempDir = await Directory.systemTemp.createTemp('mini_todo_updater_test_');
  });

  tearDown(() async {
    if (await tempDir.exists()) {
      await tempDir.delete(recursive: true);
    }
  });

  test('启动检查：开发版跳过联网；正式版静默发现新版本；失败不抛异常', () async {
    final transport = FakeTransport();
    final installer = FakeInstaller(tempDir);

    final devUpdater = AppUpdateController(
      installer: installer,
      transport: transport,
      currentVersionProvider: () => '0.0.0',
    );
    await devUpdater.checkOnStartup();
    expect(transport.textCalls, 0);
    expect(devUpdater.hasUpdate, isFalse);
    devUpdater.dispose();

    const base =
        'https://github.com/dreamlonglll/mini-todo/releases/download/v3.3.0';
    transport.texts[kReleasesApiUrl] = _releaseJson(
      tag: 'v3.3.0',
      baseUrl: base,
      apkSize: 1024,
    );
    final prodUpdater = AppUpdateController(
      installer: installer,
      transport: transport,
      currentVersionProvider: () => '3.2.0',
    );
    await prodUpdater.checkOnStartup();
    expect(transport.textCalls, 1);
    expect(prodUpdater.hasInstallableUpdate, isTrue);
    expect(prodUpdater.availableUpdate?.matchedAbi, 'arm64-v8a');
    prodUpdater.dispose();

    transport.nextTextError = const SocketException('offline');
    final offlineUpdater = AppUpdateController(
      installer: installer,
      transport: transport,
      currentVersionProvider: () => '3.2.0',
    );
    await offlineUpdater.checkOnStartup();
    expect(offlineUpdater.hasUpdate, isFalse);
    expect(offlineUpdater.phase, UpdatePhase.idle);
    offlineUpdater.dispose();
  });

  test('手机版与 PC 分开发布：只看带 APK 的正式版，PC 专用版本与预发布不提示', () async {
    const gh = 'https://github.com/dreamlonglll/mini-todo/releases/download';
    final releases = jsonEncode([
      // 最新的是 PC 专用版本（只有 exe）：手机版忽略
      {
        'tag_name': 'v3.3.0',
        'html_url':
            'https://github.com/dreamlonglll/mini-todo/releases/tag/v3.3.0',
        'body': 'PC',
        'draft': false,
        'prerelease': false,
        'assets': [
          {
            'name': 'mini-todo_3.3.0_x64-setup.exe',
            'browser_download_url': '$gh/v3.3.0/mini-todo_3.3.0_x64-setup.exe',
            'size': 10000000,
          },
        ],
      },
      _release(
        tag: 'mobile-v3.4.0-pre',
        baseUrl: '$gh/mobile-v3.4.0-pre',
        apkSize: 1024,
        prerelease: true,
      ),
      _release(
        tag: 'mobile-v3.2.2',
        baseUrl: '$gh/mobile-v3.2.2',
        apkSize: 1024,
      ),
      // 3.2.1 及以前 PC 与手机同一个 tag
      _release(tag: 'v3.2.1', baseUrl: '$gh/v3.2.1', apkSize: 1024),
    ]);
    final transport = FakeTransport()..texts[kReleasesApiUrl] = releases;
    final installer = FakeInstaller(tempDir);

    final oldClient = AppUpdateController(
      installer: installer,
      transport: transport,
      currentVersionProvider: () => '3.2.1',
    );
    addTearDown(oldClient.dispose);
    final outcome = await oldClient.checkNow();
    expect(outcome.status, UpdateCheckStatus.updateAvailable);
    expect(oldClient.availableUpdate?.release.tagName, 'mobile-v3.2.2');
    expect(oldClient.availableUpdate?.release.version, 'v3.2.2');
    expect(
      oldClient.availableUpdate?.apkAsset?.name,
      'mini-todo_3.2.2_android-arm64-v8a.apk',
    );

    final current = AppUpdateController(
      installer: installer,
      transport: transport,
      currentVersionProvider: () => '3.2.2',
    );
    addTearDown(current.dispose);
    expect(
      (await current.checkNow()).status,
      UpdateCheckStatus.upToDate,
      reason: 'PC 的 v3.3.0 没有 APK、mobile-v3.4.0-pre 是预发布，都不算手机版新版本',
    );
  });

  test('下载校验、清理旧包、权限不足后授权恢复自动复用缓存安装', () async {
    final apkBytes = List<int>.generate(2048, (i) => i % 251);
    final apkHash = sha256.convert(apkBytes).toString().toLowerCase();
    const base =
        'https://github.com/dreamlonglll/mini-todo/releases/download/v3.3.0';
    const apkName = 'mini-todo_3.3.0_android-arm64-v8a.apk';

    // 预置一个旧版缓存包，验证下载新包后会清理
    final oldApk = File(
      '${tempDir.path}${Platform.pathSeparator}mini-todo_3.1.0_android-arm64-v8a.apk',
    );
    await oldApk.writeAsString('old');

    final transport = FakeTransport()
      ..texts[kReleasesApiUrl] = _releaseJson(
        tag: 'v3.3.0',
        baseUrl: base,
        apkSize: apkBytes.length,
      )
      ..texts['$base/SHA256SUMS.txt'] = '$apkHash  $apkName\n'
      ..files['$base/$apkName'] = apkBytes;
    final installer = FakeInstaller(tempDir)..installGranted = false;

    final updater = AppUpdateController(
      installer: installer,
      transport: transport,
      currentVersionProvider: () => '3.2.0',
    );
    addTearDown(updater.dispose);

    final check = await updater.checkNow();
    expect(check.status, UpdateCheckStatus.updateAvailable);

    final firstInstall = await updater.downloadAndInstall();
    expect(firstInstall.status, UpdateInstallStatus.permissionRequired);
    expect(updater.needsInstallPermission, isTrue);
    expect(updater.hasDownloadedApk, isTrue);
    expect(transport.downloadCalls, 1);
    expect(await oldApk.exists(), isFalse, reason: '旧版缓存包应被清理');
    expect(installer.installedPaths, isEmpty);

    // 用户前往系统设置开启安装权限并返回前台 → 自动复用已校验 APK 调起安装，不再重下
    installer.installGranted = true;
    await updater.onAppResumed();
    expect(updater.needsInstallPermission, isFalse);
    expect(transport.downloadCalls, 1, reason: '应复用本地缓存，不重复下载');
    expect(installer.installedPaths.single, endsWith(apkName));
  });

  test('SHA-256 不一致或缺少校验信息时拒绝安装并删除临时文件', () async {
    final apkBytes = utf8.encode('fake-apk-payload');
    const base =
        'https://github.com/dreamlonglll/mini-todo/releases/download/v3.3.0';
    const apkName = 'mini-todo_3.3.0_android-arm64-v8a.apk';

    final transport = FakeTransport()
      ..texts[kReleasesApiUrl] = _releaseJson(
        tag: 'v3.3.0',
        baseUrl: base,
        apkSize: apkBytes.length,
      )
      ..texts['$base/SHA256SUMS.txt'] = '${'0' * 64}  $apkName\n'
      ..files['$base/$apkName'] = apkBytes;
    final installer = FakeInstaller(tempDir);

    final updater = AppUpdateController(
      installer: installer,
      transport: transport,
      currentVersionProvider: () => '3.2.0',
    );
    addTearDown(updater.dispose);

    await updater.checkNow();
    final outcome = await updater.downloadAndInstall();
    expect(outcome.status, UpdateInstallStatus.failed);
    expect(outcome.error, contains('SHA-256'));
    expect(installer.installedPaths, isEmpty);
    expect(await tempDir.list().isEmpty, isTrue, reason: '失败后不残留 .part 或 .apk');
  });

  test('取消下载回到 available 状态', () async {
    final apkBytes = utf8.encode('cancel-me');
    final apkHash = sha256.convert(apkBytes).toString().toLowerCase();
    const base =
        'https://github.com/dreamlonglll/mini-todo/releases/download/v3.3.0';
    const apkName = 'mini-todo_3.3.0_android-arm64-v8a.apk';

    final transport = FakeTransport()
      ..pauseDownload = Completer<void>()
      ..texts[kReleasesApiUrl] = _releaseJson(
        tag: 'v3.3.0',
        baseUrl: base,
        apkSize: apkBytes.length,
      )
      ..texts['$base/SHA256SUMS.txt'] = '$apkHash  $apkName\n'
      ..files['$base/$apkName'] = apkBytes;
    final installer = FakeInstaller(tempDir);

    final updater = AppUpdateController(
      installer: installer,
      transport: transport,
      currentVersionProvider: () => '3.2.0',
    );
    addTearDown(updater.dispose);

    await updater.checkNow();
    final future = updater.downloadAndInstall();
    // 让下载执行到等待暂停点
    await Future<void>.delayed(Duration.zero);
    expect(updater.isDownloading, isTrue);
    updater.cancelDownload();

    final outcome = await future;
    expect(outcome.status, UpdateInstallStatus.cancelled);
    expect(updater.phase, UpdatePhase.available);
    expect(installer.installedPaths, isEmpty);
  });

  test('HttpUpdateTransport 端到端本机回环：支持 302 重定向、流式进度与 SHA-256 校验', () async {
    final apkBytes = List<int>.generate(65536, (i) => (i * 13) % 256);
    final apkHash = sha256.convert(apkBytes).toString().toLowerCase();
    const apkName = 'mini-todo_3.3.0_android-arm64-v8a.apk';

    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => server.close(force: true));
    final base = 'http://127.0.0.1:${server.port}';

    server.listen((req) async {
      if (req.uri.path == '/releases') {
        req.response
          ..headers.contentType = ContentType.json
          ..write(
            _releaseJson(
              tag: 'v3.3.0',
              baseUrl: base,
              apkSize: apkBytes.length,
            ),
          );
        await req.response.close();
      } else if (req.uri.path == '/SHA256SUMS.txt') {
        req.response.write('$apkHash  $apkName\n');
        await req.response.close();
      } else if (req.uri.path == '/$apkName') {
        // 模拟 GitHub 302 重定向到 CDN
        req.response.statusCode = HttpStatus.found;
        req.response.headers.set(HttpHeaders.locationHeader, '/cdn/$apkName');
        await req.response.close();
      } else if (req.uri.path == '/cdn/$apkName') {
        req.response.contentLength = apkBytes.length;
        req.response.add(apkBytes.sublist(0, 16384));
        await req.response.flush();
        req.response.add(apkBytes.sublist(16384));
        await req.response.close();
      } else {
        req.response.statusCode = HttpStatus.notFound;
        await req.response.close();
      }
    });

    final installer = FakeInstaller(tempDir);
    final updater = AppUpdateController(
      installer: installer,
      currentVersionProvider: () => '3.2.0',
      releasesUri: Uri.parse('$base/releases?per_page=30'),
      allowInsecureLocalhost: true,
    );
    addTearDown(updater.dispose);

    final check = await updater.checkNow();
    expect(check.status, UpdateCheckStatus.updateAvailable);

    final install = await updater.downloadAndInstall();
    expect(install.status, UpdateInstallStatus.started);
    expect(updater.downloadedBytes, apkBytes.length);
    expect(updater.totalBytes, apkBytes.length);
    expect(installer.installedPaths.single, endsWith(apkName));
    expect(await File(installer.installedPaths.single).readAsBytes(), apkBytes);
  });
}
