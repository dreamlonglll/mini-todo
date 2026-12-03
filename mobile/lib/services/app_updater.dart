// 应用内检查更新、流式下载 APK、SHA-256 校验与调起系统安装器的编排控制器（经 Provider 全局共享）：
//
// - 启动静默检查（[checkOnStartup]）：清理过期临时文件；开发版跳过；联网列出 GitHub 最近的 Release，取带 APK 的正式版里
//   版本号最大的（手机版 tag `mobile-v*` 与 PC 分开发布，Latest 留给 PC，见 `logic/update_logic.dart` 文件头）并匹配本机 ABI，
//   失败静默只记日志。首页设置图标仅在发现适配本机的可安装新版本时亮红点。
// - 手动检查（[checkNow]）：设置页「检查更新」调用，开发版也可触发以便真机/模拟器验证全流程。
// - 下载与安装（[downloadAndInstall]）：
//   1. 解析预期 SHA-256（来自 Release 资产 `digest` 和/或 `SHA256SUMS.txt`；两者同时存在时须一致；缺失则拒绝安装并引导去发布页）
//   2. 若缓存目录已有同名 APK 且 SHA-256 与大小一致，直接复用，避免用户授权返回后重复下载
//   3. 否则流式下载到 `.part` 并增量计算 SHA-256，校验大小与摘要通过后清理旧版本包并原子重命名
//   4. 调起系统安装器；若 Android 8+ 未授安装权限，标记 [needsInstallPermission] 并在用户从系统设置返回（[onAppResumed]）
//      且权限生效后自动继续调起安装

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../logic/todo_logic.dart';
import '../logic/update_logic.dart';
import 'platform_services.dart';
import 'update_installer.dart';

/// 调试覆盖最新版本号（仅 debug 构建有效，类似 PC 的 `MINI_TODO_DEBUG_LATEST_VERSION`）
const String _kDebugLatestVersionDefine = String.fromEnvironment(
  'MINI_TODO_DEBUG_LATEST_VERSION',
);

/// 用户主动取消下载时抛出的异常
class UpdateCancelledException implements Exception {
  const UpdateCancelledException();

  @override
  String toString() => '已取消下载';
}

/// 可取消句柄（给在途下载流用）
class UpdateCancelToken {
  bool _cancelled = false;
  final List<void Function()> _listeners = [];

  bool get isCancelled => _cancelled;

  void onCancel(void Function() listener) {
    if (_cancelled) {
      listener();
    } else {
      _listeners.add(listener);
    }
  }

  void cancel() {
    if (_cancelled) return;
    _cancelled = true;
    final copy = List<void Function()>.of(_listeners);
    _listeners.clear();
    for (final fn in copy) {
      fn();
    }
  }
}

/// 下载回调
typedef DownloadProgressCallback = void Function(int received, int total);

/// 下载结果（实际字节数与流式算出的 SHA-256 小写十六进制摘要）
class DownloadedFileInfo {
  const DownloadedFileInfo({required this.bytes, required this.sha256Hex});

  final int bytes;
  final String sha256Hex;
}

/// 网络传输抽象（生产走 `dart:io` [HttpClient]；测试用假实现或本地回环）
abstract class UpdateTransport {
  Future<String> getText(Uri uri, {Map<String, String>? headers});

  Future<DownloadedFileInfo> downloadFile(
    Uri uri,
    String tempFilePath, {
    required DownloadProgressCallback onProgress,
    required UpdateCancelToken cancelToken,
    Map<String, String>? headers,
  });

  void close() {}
}

class HttpUpdateTransport implements UpdateTransport {
  HttpUpdateTransport({
    required this.userAgent,
    this.connectTimeout = const Duration(seconds: 15),
    this.textReadTimeout = const Duration(seconds: 15),
    this.chunkTimeout = const Duration(seconds: 30),
    this.maxRedirects = 5,
    this.allowInsecureLocalhost = false,
  });

  final String userAgent;
  final Duration connectTimeout;
  final Duration textReadTimeout;
  final Duration chunkTimeout;
  final int maxRedirects;
  final bool allowInsecureLocalhost;

  HttpClient _createClient() => HttpClient()
    ..connectionTimeout = connectTimeout
    ..userAgent = userAgent;

  /// 手动跟随重定向，确保不会从 HTTPS 降级到 HTTP
  Future<HttpClientResponse> _getFollowingSafeRedirects(
    HttpClient client,
    Uri initialUri, {
    required bool requireTrustedInitialHost,
    Map<String, String>? headers,
  }) async {
    var current = initialUri;
    if (requireTrustedInitialHost &&
        !isTrustedGithubUri(
          current,
          allowInsecureLocalhost: allowInsecureLocalhost,
        )) {
      throw StateError('不支持的更新地址：${current.scheme}://${current.host}');
    }
    for (var hop = 0; hop <= maxRedirects; hop++) {
      final request = await client.getUrl(current).timeout(connectTimeout);
      request.followRedirects = false;
      request.headers.set(HttpHeaders.userAgentHeader, userAgent);
      headers?.forEach((k, v) => request.headers.set(k, v));
      final response = await request.close().timeout(connectTimeout);
      final code = response.statusCode;
      if (code == HttpStatus.movedPermanently ||
          code == HttpStatus.found ||
          code == HttpStatus.seeOther ||
          code == HttpStatus.temporaryRedirect ||
          code == HttpStatus.permanentRedirect) {
        final location = response.headers.value(HttpHeaders.locationHeader);
        await response.drain<void>();
        if (location == null || location.isEmpty) {
          throw StateError('服务器重定向缺少 Location 头（HTTP $code）');
        }
        final next = current.resolve(location);
        if (!isSafeDownloadRedirectUri(
          next,
          allowInsecureLocalhost: allowInsecureLocalhost,
        )) {
          throw StateError('已拦截不安全的重定向地址：${next.scheme}://${next.host}');
        }
        current = next;
        continue;
      }
      if (code < 200 || code >= 300) {
        await response.drain<void>();
        throw StateError('服务器返回 HTTP $code');
      }
      return response;
    }
    throw StateError('重定向次数过多');
  }

  @override
  Future<String> getText(Uri uri, {Map<String, String>? headers}) async {
    final client = _createClient();
    try {
      final response = await _getFollowingSafeRedirects(
        client,
        uri,
        requireTrustedInitialHost: true,
        headers: headers,
      );
      return await response
          .transform(utf8.decoder)
          .join()
          .timeout(textReadTimeout);
    } finally {
      client.close(force: true);
    }
  }

  @override
  Future<DownloadedFileInfo> downloadFile(
    Uri uri,
    String tempFilePath, {
    required DownloadProgressCallback onProgress,
    required UpdateCancelToken cancelToken,
    Map<String, String>? headers,
  }) async {
    if (cancelToken.isCancelled) throw const UpdateCancelledException();
    final client = _createClient();
    cancelToken.onCancel(() => client.close(force: true));
    final file = File(tempFilePath);
    IOSink? sink;
    try {
      final response = await _getFollowingSafeRedirects(
        client,
        uri,
        requireTrustedInitialHost: true,
        headers: headers,
      );
      if (cancelToken.isCancelled) throw const UpdateCancelledException();

      final total = response.contentLength;
      sink = file.openWrite();
      final digestSink = _SingleDigestSink();
      final hashInput = sha256.startChunkedConversion(digestSink);
      var received = 0;
      var lastNotifyMs = 0;
      final sw = Stopwatch()..start();

      onProgress(0, total);
      await for (final chunk in response.timeout(chunkTimeout)) {
        if (cancelToken.isCancelled) throw const UpdateCancelledException();
        sink.add(chunk);
        hashInput.add(chunk);
        received += chunk.length;
        final nowMs = sw.elapsedMilliseconds;
        if (nowMs - lastNotifyMs >= 80) {
          lastNotifyMs = nowMs;
          onProgress(received, total);
        }
      }
      if (cancelToken.isCancelled) throw const UpdateCancelledException();
      await sink.flush();
      await sink.close();
      sink = null;
      hashInput.close();
      onProgress(received, total);
      return DownloadedFileInfo(
        bytes: received,
        sha256Hex: digestSink.value.toString().toLowerCase(),
      );
    } catch (e) {
      try {
        await sink?.close();
      } catch (_) {}
      try {
        if (await file.exists()) await file.delete();
      } catch (_) {}
      if (cancelToken.isCancelled) throw const UpdateCancelledException();
      rethrow;
    } finally {
      client.close(force: true);
    }
  }

  @override
  void close() {}
}

class _SingleDigestSink implements Sink<Digest> {
  Digest? _value;

  Digest get value => _value!;

  @override
  void add(Digest data) => _value = data;

  @override
  void close() {}
}

/// 可用更新的完整信息
class AvailableUpdate {
  const AvailableUpdate({
    required this.release,
    required this.apkAsset,
    required this.matchedAbi,
    required this.deviceAbis,
    required this.checksumsAsset,
  });

  final ReleaseInfo release;
  final ReleaseAsset? apkAsset;
  final String? matchedAbi;
  final List<String> deviceAbis;
  final ReleaseAsset? checksumsAsset;

  /// 是否具备可直接下载安装的 Android APK
  bool get hasInstallableApk => apkAsset != null;
}

/// 更新状态机的当前阶段
enum UpdatePhase {
  idle,
  checking,
  upToDate,
  available,
  downloading,
  verifying,
  readyToInstall,
  installing,
  error,
}

/// 手动检查更新的结果类型
enum UpdateCheckStatus { updateAvailable, upToDate, failed, busy }

class UpdateCheckOutcome {
  const UpdateCheckOutcome(this.status, {this.error});

  final UpdateCheckStatus status;
  final String? error;
}

/// 下载并调起安装的结果类型
enum UpdateInstallStatus { started, permissionRequired, cancelled, failed }

class UpdateInstallOutcome {
  const UpdateInstallOutcome(this.status, {this.error});

  final UpdateInstallStatus status;
  final String? error;
}

/// 全局应用更新控制器
class AppUpdateController extends ChangeNotifier {
  AppUpdateController({
    UpdateInstaller? installer,
    UpdateTransport? transport,
    String? Function()? currentVersionProvider,
    Uri? releasesUri,
    bool allowInsecureLocalhost = false,
  }) : _installer = installer ?? AndroidUpdateInstaller(),
       _currentVersionProvider =
           currentVersionProvider ?? (() => appBuildName),
       _releasesUri = releasesUri ?? Uri.parse(kReleasesApiUrl),
       _allowInsecureLocalhost = allowInsecureLocalhost {
    _transport =
        transport ??
        HttpUpdateTransport(
          userAgent: 'mini-todo/${currentVersion ?? 'dev'}',
          allowInsecureLocalhost: allowInsecureLocalhost,
        );
  }

  final UpdateInstaller _installer;
  late final UpdateTransport _transport;
  final String? Function() _currentVersionProvider;
  final Uri _releasesUri;
  final bool _allowInsecureLocalhost;

  UpdatePhase _phase = UpdatePhase.idle;
  AvailableUpdate? _availableUpdate;
  int _downloadedBytes = 0;
  int _totalBytes = 0;
  String? _downloadedApkPath;
  String? _downloadedApkTag;
  String? _expectedSha256;
  bool _needsInstallPermission = false;
  String? _errorMessage;
  UpdateCancelToken? _cancelToken;
  bool _disposed = false;
  bool _startupChecked = false;
  Future<UpdateCheckOutcome>? _checkingFuture;

  /// 当前构建版本号（如 `3.2.0`；开发构建可能是 `null` 或 `0.0.0`）
  String? get currentVersion => _currentVersionProvider();

  /// 用于界面显示的版本文案
  String get currentVersionLabel {
    final v = currentVersion?.trim();
    return (v == null || v.isEmpty) ? '开发版' : v;
  }

  UpdatePhase get phase => _phase;
  AvailableUpdate? get availableUpdate => _availableUpdate;
  int get downloadedBytes => _downloadedBytes;
  int get totalBytes => _totalBytes;
  String? get downloadedApkPath => _downloadedApkPath;
  bool get needsInstallPermission => _needsInstallPermission;
  String? get errorMessage => _errorMessage;

  /// 下载进度（`0.0..1.0`，总大小未知时返回 `null`）
  double? get progress {
    if (_totalBytes <= 0) return null;
    return (_downloadedBytes / _totalBytes).clamp(0.0, 1.0);
  }

  bool get isChecking => _phase == UpdatePhase.checking;
  bool get isDownloading => _phase == UpdatePhase.downloading;
  bool get isVerifying => _phase == UpdatePhase.verifying;
  bool get isInstalling => _phase == UpdatePhase.installing;
  bool get isBusyDownloadOrInstall =>
      isDownloading || isVerifying || isInstalling;

  /// 已发现新版本（无论是否包含适配 APK）
  bool get hasUpdate => _availableUpdate != null;

  /// 存在可直接下载安装的适配 APK（首页设置按钮小红点用它）
  bool get hasInstallableUpdate =>
      _availableUpdate?.hasInstallableApk ?? false;

  /// 当前新版本对应的 APK 是否已经下载完成并校验通过
  bool get hasDownloadedApk =>
      _downloadedApkPath != null &&
      _availableUpdate != null &&
      _downloadedApkTag == _availableUpdate!.release.tagName;

  /// 发布页链接（用于手动下载兜底）
  String get releasePageUrl =>
      _availableUpdate?.release.htmlUrl ?? kReleasesPageUrl;

  /// 启动时静默检查更新（开发版自动跳过；失败静默只记日志）
  Future<void> checkOnStartup() async {
    if (_startupChecked || _disposed) return;
    _startupChecked = true;
    unawaited(_cleanupStalePartFiles());
    final hasDebugOverride =
        kDebugMode && _kDebugLatestVersionDefine.trim().isNotEmpty;
    if (!hasDebugOverride && isDevVersion(currentVersion)) {
      return;
    }
    final outcome = await _performCheck(silent: true);
    if (outcome.status == UpdateCheckStatus.updateAvailable) {
      debugPrint(
        '[update] 发现新版本 ${_availableUpdate?.release.tagName}'
        '（APK: ${_availableUpdate?.apkAsset?.name ?? '无适配包'}）',
      );
    } else if (outcome.status == UpdateCheckStatus.upToDate) {
      debugPrint('[update] 已是最新版本 $currentVersionLabel');
    } else if (outcome.error != null) {
      debugPrint('[update] 启动检查更新失败（忽略）：${outcome.error}');
    }
  }

  /// 手动检查更新（设置页「检查更新」触发）
  Future<UpdateCheckOutcome> checkNow() => _performCheck(silent: false);

  Future<UpdateCheckOutcome> _performCheck({required bool silent}) {
    if (isBusyDownloadOrInstall) {
      return Future.value(const UpdateCheckOutcome(UpdateCheckStatus.busy));
    }
    final inFlight = _checkingFuture;
    if (inFlight != null) return inFlight;
    final future = _checkingFuture = _doCheck(silent: silent).whenComplete(() {
      _checkingFuture = null;
    });
    return future;
  }

  Future<UpdateCheckOutcome> _doCheck({required bool silent}) async {
    final prevPhase = _phase;
    if (!silent) {
      _phase = UpdatePhase.checking;
      _errorMessage = null;
      _notify();
    }
    try {
      final release = await _fetchLatestRelease();
      if (_disposed) {
        return const UpdateCheckOutcome(UpdateCheckStatus.upToDate);
      }
      final localVersion = currentVersion ?? '0.0.0';
      if (release == null ||
          compareVersions(release.version, localVersion) <= 0) {
        _availableUpdate = null;
        _downloadedApkPath = null;
        _downloadedApkTag = null;
        _expectedSha256 = null;
        _needsInstallPermission = false;
        _errorMessage = null;
        _phase = UpdatePhase.upToDate;
        _notify();
        return const UpdateCheckOutcome(UpdateCheckStatus.upToDate);
      }

      List<String> abis;
      try {
        abis = await _installer.supportedAbis();
      } catch (_) {
        abis = const [];
      }
      final matched = selectAndroidApk(
        release.assets,
        abis,
        allowInsecureLocalhost: _allowInsecureLocalhost,
      );
      final checksums = findChecksumsAsset(
        release.assets,
        allowInsecureLocalhost: _allowInsecureLocalhost,
      );
      final update = AvailableUpdate(
        release: release,
        apkAsset: matched?.asset,
        matchedAbi: matched?.matchedAbi,
        deviceAbis: abis,
        checksumsAsset: checksums,
      );

      final sameTagDownloaded =
          _downloadedApkTag == release.tagName &&
          _downloadedApkPath != null &&
          await File(_downloadedApkPath!).exists();

      _availableUpdate = update;
      _errorMessage = null;
      if (sameTagDownloaded) {
        _phase = UpdatePhase.readyToInstall;
      } else {
        _downloadedApkPath = null;
        _downloadedApkTag = null;
        _expectedSha256 = null;
        _needsInstallPermission = false;
        _downloadedBytes = 0;
        _totalBytes = update.apkAsset?.size ?? 0;
        _phase = UpdatePhase.available;
      }
      _notify();
      return const UpdateCheckOutcome(UpdateCheckStatus.updateAvailable);
    } catch (e) {
      final msg = errorDetail(e);
      if (!silent) {
        _errorMessage = msg;
        _phase = _availableUpdate != null ? prevPhase : UpdatePhase.error;
        _notify();
      }
      return UpdateCheckOutcome(UpdateCheckStatus.failed, error: msg);
    }
  }

  /// 手机版最新的 Release（带 APK 的正式版里版本号最大的）；一个都没有时 `null`（视为已是最新）
  Future<ReleaseInfo?> _fetchLatestRelease() async {
    if (kDebugMode && _kDebugLatestVersionDefine.trim().isNotEmpty) {
      final tag = _kDebugLatestVersionDefine.trim();
      return ReleaseInfo(
        tagName: tag,
        htmlUrl: kReleasesPageUrl,
        body: '调试覆盖版本：$tag',
        assets: const [],
      );
    }
    final text = await _transport.getText(
      _releasesUri,
      headers: const {'Accept': 'application/vnd.github.v3+json'},
    );
    return selectLatestMobileRelease(
      parseReleaseListJson(text),
      allowInsecureLocalhost: _allowInsecureLocalhost,
    );
  }

  /// 下载对应 ABI 的 APK、核对 SHA-256 并调起系统安装器
  Future<UpdateInstallOutcome> downloadAndInstall() async {
    if (isBusyDownloadOrInstall) {
      return const UpdateInstallOutcome(
        UpdateInstallStatus.failed,
        error: '更新任务正在进行中',
      );
    }
    final update = _availableUpdate;
    final apk = update?.apkAsset;
    if (update == null || apk == null) {
      return const UpdateInstallOutcome(
        UpdateInstallStatus.failed,
        error: '当前版本没有适配本机的 Android 安装包',
      );
    }
    if (!isSafeApkFileName(apk.name)) {
      return UpdateInstallOutcome(
        UpdateInstallStatus.failed,
        error: '安装包文件名非法：${apk.name}',
      );
    }

    _errorMessage = null;
    _needsInstallPermission = false;
    _downloadedBytes = 0;
    _totalBytes = apk.size;
    _phase = UpdatePhase.downloading;
    final cancelToken = _cancelToken = UpdateCancelToken();
    _notify();

    try {
      final expectedSha = await _resolveExpectedSha256(update, apk);
      if (cancelToken.isCancelled) throw const UpdateCancelledException();

      final dir = await _installer.updatesCacheDir();
      final sep = Platform.pathSeparator;
      final targetPath = '${dir.path}$sep${apk.name}';
      final targetFile = File(targetPath);

      // 若本地已有同名且校验通过的 APK（例如刚开启安装权限返回），直接复用
      if (await targetFile.exists()) {
        _phase = UpdatePhase.verifying;
        _notify();
        final cachedValid = await _verifyExistingFile(
          targetFile,
          expectedSha: expectedSha,
          expectedSize: apk.size,
        );
        if (cancelToken.isCancelled) throw const UpdateCancelledException();
        if (cachedValid) {
          _downloadedApkPath = targetPath;
          _downloadedApkTag = update.release.tagName;
          _expectedSha256 = expectedSha;
          _downloadedBytes = apk.size;
          _totalBytes = apk.size;
          return await _launchInstaller();
        }
        try {
          await targetFile.delete();
        } catch (_) {}
        _phase = UpdatePhase.downloading;
        _notify();
      }

      final tempPath = '$targetPath.part';
      final result = await _transport.downloadFile(
        Uri.parse(apk.downloadUrl),
        tempPath,
        cancelToken: cancelToken,
        onProgress: (received, total) {
          if (_disposed || cancelToken.isCancelled) return;
          _downloadedBytes = received;
          if (total > 0) {
            _totalBytes = total;
          } else if (apk.size > 0) {
            _totalBytes = apk.size;
          }
          _notify();
        },
      );
      if (cancelToken.isCancelled) throw const UpdateCancelledException();

      _phase = UpdatePhase.verifying;
      _notify();

      if (apk.size > 0 && result.bytes != apk.size) {
        await _deleteQuietly(tempPath);
        throw StateError(
          '安装包大小不匹配（实际 ${formatByteSize(result.bytes)}，'
          '预期 ${formatByteSize(apk.size)}），请重试',
        );
      }
      if (result.sha256Hex.toLowerCase() != expectedSha) {
        await _deleteQuietly(tempPath);
        throw StateError('安装包完整性校验失败（SHA-256 不一致），请重试或前往发布页手动下载');
      }

      // 清理旧版本 APK / 残留临时文件，避免反复占用存储空间
      await _cleanupCacheDirectory(dir, keepName: '${apk.name}.part');
      if (await targetFile.exists()) {
        await targetFile.delete();
      }
      await File(tempPath).rename(targetPath);

      _downloadedApkPath = targetPath;
      _downloadedApkTag = update.release.tagName;
      _expectedSha256 = expectedSha;
      _downloadedBytes = result.bytes;
      _totalBytes = result.bytes;

      return await _launchInstaller();
    } on UpdateCancelledException {
      _downloadedBytes = 0;
      _errorMessage = null;
      _phase = UpdatePhase.available;
      _notify();
      return const UpdateInstallOutcome(UpdateInstallStatus.cancelled);
    } catch (e) {
      final msg = errorDetail(e);
      _errorMessage = msg;
      _phase = UpdatePhase.error;
      _notify();
      return UpdateInstallOutcome(UpdateInstallStatus.failed, error: msg);
    } finally {
      if (identical(_cancelToken, cancelToken)) {
        _cancelToken = null;
      }
    }
  }

  /// 对已下载的 APK 重新校验并调起系统安装器（无需重新下载）
  Future<UpdateInstallOutcome> installDownloaded() async {
    if (isBusyDownloadOrInstall) {
      return const UpdateInstallOutcome(
        UpdateInstallStatus.failed,
        error: '更新任务正在进行中',
      );
    }
    final path = _downloadedApkPath;
    final expectedSha = _expectedSha256;
    final apk = _availableUpdate?.apkAsset;
    if (path == null || expectedSha == null || apk == null) {
      return downloadAndInstall();
    }
    final file = File(path);
    if (!await file.exists()) {
      _downloadedApkPath = null;
      _downloadedApkTag = null;
      _expectedSha256 = null;
      _needsInstallPermission = false;
      _phase = UpdatePhase.available;
      _notify();
      return downloadAndInstall();
    }
    _phase = UpdatePhase.verifying;
    _errorMessage = null;
    _notify();
    try {
      final valid = await _verifyExistingFile(
        file,
        expectedSha: expectedSha,
        expectedSize: apk.size,
      );
      if (!valid) {
        await _deleteQuietly(path);
        _downloadedApkPath = null;
        _downloadedApkTag = null;
        _expectedSha256 = null;
        _errorMessage = '缓存的安装包已损坏，请重新下载';
        _phase = UpdatePhase.error;
        _notify();
        return UpdateInstallOutcome(
          UpdateInstallStatus.failed,
          error: _errorMessage,
        );
      }
      return await _launchInstaller();
    } catch (e) {
      final msg = errorDetail(e);
      _errorMessage = msg;
      _phase = UpdatePhase.error;
      _notify();
      return UpdateInstallOutcome(UpdateInstallStatus.failed, error: msg);
    }
  }

  Future<UpdateInstallOutcome> _launchInstaller() async {
    final path = _downloadedApkPath!;
    _phase = UpdatePhase.installing;
    _errorMessage = null;
    _notify();
    final outcome = await _installer.installApk(path);
    if (outcome == InstallApkOutcome.permissionRequired) {
      _needsInstallPermission = true;
      _phase = UpdatePhase.readyToInstall;
      _notify();
      return const UpdateInstallOutcome(UpdateInstallStatus.permissionRequired);
    }
    _needsInstallPermission = false;
    _phase = UpdatePhase.readyToInstall;
    _notify();
    return const UpdateInstallOutcome(UpdateInstallStatus.started);
  }

  /// 取消正在进行的下载
  void cancelDownload() {
    _cancelToken?.cancel();
  }

  /// 打开系统「安装未知应用」权限设置页
  Future<bool> openInstallPermissionSettings() =>
      _installer.openInstallPermissionSettings();

  /// App 回到前台时调用：若此前因缺少安装权限而暂停，现已授权则自动继续调起安装器
  Future<void> onAppResumed() async {
    if (_disposed || !_needsInstallPermission || !hasDownloadedApk) return;
    if (isBusyDownloadOrInstall) return;
    try {
      final granted = await _installer.canInstallPackages();
      if (!granted || _disposed || !_needsInstallPermission) return;
      _needsInstallPermission = false;
      _notify();
      await installDownloaded();
    } catch (e) {
      debugPrint('[update] 恢复检查安装权限失败：$e');
    }
  }

  /// 兜底：使用系统浏览器打开发布页
  Future<bool> openReleasePage(PlatformServices services) async {
    final uri = Uri.tryParse(releasePageUrl);
    if (uri == null ||
        !isTrustedGithubUri(
          uri,
          allowInsecureLocalhost: _allowInsecureLocalhost,
        )) {
      return false;
    }
    return services.openExternal(uri);
  }

  Future<String> _resolveExpectedSha256(
    AvailableUpdate update,
    ReleaseAsset apk,
  ) async {
    final fromDigest = parseAssetDigestSha256(apk.digest);
    String? fromSums;
    final sumsAsset = update.checksumsAsset;
    if (sumsAsset != null) {
      final content = await _transport.getText(
        Uri.parse(sumsAsset.downloadUrl),
      );
      fromSums = parseSha256ForFile(content, apk.name);
      if (fromSums == null) {
        throw StateError('SHA256SUMS.txt 中未找到 ${apk.name} 的校验记录，请前往发布页手动核对下载');
      }
    }
    if (fromDigest != null && fromSums != null && fromDigest != fromSums) {
      throw StateError('安装包校验信息不一致（Release digest 与 SHA256SUMS.txt 冲突）');
    }
    final resolved = fromSums ?? fromDigest;
    if (resolved == null) {
      throw StateError('该版本缺少 SHA-256 校验信息，请前往发布页手动核对后下载');
    }
    return resolved;
  }

  Future<bool> _verifyExistingFile(
    File file, {
    required String expectedSha,
    required int expectedSize,
  }) async {
    final length = await file.length();
    if (expectedSize > 0 && length != expectedSize) return false;
    final digest = await sha256.bind(file.openRead()).first;
    return digest.toString().toLowerCase() == expectedSha;
  }

  Future<void> _cleanupStalePartFiles() async {
    try {
      final dir = await _installer.updatesCacheDir();
      if (!await dir.exists()) return;
      await for (final entity in dir.list()) {
        if (entity is File && entity.path.endsWith('.part')) {
          await _deleteQuietly(entity.path);
        }
      }
    } catch (_) {}
  }

  Future<void> _cleanupCacheDirectory(Directory dir, {String? keepName}) async {
    try {
      if (!await dir.exists()) return;
      await for (final entity in dir.list()) {
        if (entity is! File) continue;
        final parts = entity.path.split(RegExp(r'[/\\]'));
        final name = parts.isEmpty ? '' : parts.last;
        if (keepName != null && name == keepName) continue;
        if (name.endsWith('.apk') || name.endsWith('.part')) {
          await _deleteQuietly(entity.path);
        }
      }
    } catch (_) {}
  }

  Future<void> _deleteQuietly(String path) async {
    try {
      final f = File(path);
      if (await f.exists()) await f.delete();
    } catch (_) {}
  }

  void _notify() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _cancelToken?.cancel();
    _transport.close();
    super.dispose();
  }
}
