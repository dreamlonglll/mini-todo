// Android 应用内更新的平台抽象（ABI 查询、未知来源安装权限检查/跳转、调起系统安装器、缓存目录）：
// 真实实现经 MethodChannel 调用 MainActivity；单测 / widget 测试可替换为假实现。

import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:path_provider/path_provider.dart';

/// 调起系统安装器的结果
enum InstallApkOutcome {
  /// 已成功拉起系统安装界面
  started,

  /// Android 8+ 未开启"允许安装未知应用"权限，需先引导用户前往系统设置开启
  permissionRequired,
}

abstract class UpdateInstaller {
  /// 设备支持的 ABI 列表（按系统优先级从高到低，如 `['arm64-v8a', 'armeabi-v7a']`）
  Future<List<String>> supportedAbis();

  /// 是否已具备安装应用包的权限（Android 8+ `canRequestPackageInstalls`）
  Future<bool> canInstallPackages();

  /// 打开系统「安装未知应用」授权页；成功拉起返回 `true`
  Future<bool> openInstallPermissionSettings();

  /// 调起系统安装器安装已校验通过的本地 APK
  Future<InstallApkOutcome> installApk(String apkPath);

  /// 存放下载中 / 已校验 APK 的缓存子目录（Android 下对应 `cacheDir/updates`）
  Future<Directory> updatesCacheDir();
}

class AndroidUpdateInstaller implements UpdateInstaller {
  AndroidUpdateInstaller({MethodChannel? channel})
    : _channel = channel ?? const MethodChannel(_channelName);

  static const String _channelName = 'com.minitodo.mini_todo/updater';

  final MethodChannel _channel;

  bool get _isAndroid => !kIsWeb && Platform.isAndroid;

  @override
  Future<List<String>> supportedAbis() async {
    if (!_isAndroid) return const [];
    final raw = await _channel.invokeListMethod<String>('supportedAbis');
    return raw ?? const [];
  }

  @override
  Future<bool> canInstallPackages() async {
    if (!_isAndroid) return false;
    final ok = await _channel.invokeMethod<bool>('canInstallPackages');
    return ok ?? false;
  }

  @override
  Future<bool> openInstallPermissionSettings() async {
    if (!_isAndroid) return false;
    final ok = await _channel.invokeMethod<bool>(
      'openInstallPermissionSettings',
    );
    return ok ?? false;
  }

  @override
  Future<InstallApkOutcome> installApk(String apkPath) async {
    if (!_isAndroid) {
      throw StateError('当前平台不支持应用内安装 APK');
    }
    try {
      final result = await _channel.invokeMethod<String>('installApk', {
        'path': apkPath,
      });
      if (result == 'permission_required') {
        return InstallApkOutcome.permissionRequired;
      }
      if (result == 'started') {
        return InstallApkOutcome.started;
      }
      throw StateError('调起安装器返回未知状态：$result');
    } on PlatformException catch (e) {
      throw StateError(e.message ?? '调起系统安装器失败');
    }
  }

  @override
  Future<Directory> updatesCacheDir() async {
    final base = await getTemporaryDirectory();
    final dir = Directory('${base.path}${Platform.pathSeparator}updates');
    if (!await dir.exists()) {
      await dir.create(recursive: true);
    }
    return dir;
  }
}
