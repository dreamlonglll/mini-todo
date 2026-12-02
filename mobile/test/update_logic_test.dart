// 应用更新纯逻辑单测：版本比较（对齐 PC util/version.rs）、Release 解析、ABI 选择、SHA256SUMS 解析、URL 白名单。

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:mini_todo/logic/update_logic.dart';

void main() {
  group('compareVersions', () {
    test('按数值段比较并去掉 v 前缀', () {
      expect(compareVersions('v3.2.1', '3.2.0'), 1);
      expect(compareVersions('v2.5', '2.5.0'), 0);
      expect(compareVersions('2.10.0', '2.9.9'), 1);
      expect(compareVersions('v2.4.9', '2.5.0'), -1);
      expect(compareVersions('V3.2.0', '3.2.0'), 0);
      expect(compareVersions('vX', '0'), 0);
    });

    test('预发布号与构建元数据规则（与 PC 一致）', () {
      expect(compareVersions('v3.2.0', '3.2.0-pre'), 1);
      expect(compareVersions('v3.2.0-pre', '3.2.0'), -1);
      expect(compareVersions('v3.1.2', '3.2.0-pre'), -1);
      expect(compareVersions('v3.2.1-pre', '3.2.0'), 1);
      expect(compareVersions('v3.2.0-pre', '3.2.0-pre'), 0);
      expect(compareVersions('v3.2.0-pre.2', '3.2.0-pre'), 1);
      expect(compareVersions('v3.2.0-pre.10', '3.2.0-pre.9'), 1);
      expect(compareVersions('v3.2.0-rc', '3.2.0-pre'), 1);
      expect(compareVersions('v3.2.0-1', '3.2.0-pre'), -1);
      expect(compareVersions('v3.2.0+abc', '3.2.0'), 0);
    });
  });

  group('isDevVersion / formatVersionTag / formatByteSize', () {
    test('识别开发构建版本', () {
      expect(isDevVersion(null), isTrue);
      expect(isDevVersion(''), isTrue);
      expect(isDevVersion('0.0.0'), isTrue);
      expect(isDevVersion('0.0.0+1'), isTrue);
      expect(isDevVersion('开发版'), isTrue);
      expect(isDevVersion('3.2.0'), isFalse);
      expect(isDevVersion('v3.2.0-pre'), isFalse);
    });

    test('统一版本前缀与字节格式化', () {
      expect(formatVersionTag('3.2.1'), 'v3.2.1');
      expect(formatVersionTag('v3.2.1'), 'v3.2.1');
      expect(formatVersionTag('V3.2.1'), 'v3.2.1');
      expect(formatByteSize(512), '512 B');
      expect(formatByteSize(2048), '2.0 KB');
      expect(formatByteSize(28 * 1024 * 1024), '28.0 MB');
    });
  });

  group('安全校验', () {
    test('APK 文件名与 GitHub URL 白名单', () {
      expect(isSafeApkFileName('mini-todo_3.2.1_android-arm64-v8a.apk'), isTrue);
      expect(isSafeApkFileName('../evil.apk'), isFalse);
      expect(isSafeApkFileName('sub/a.apk'), isFalse);
      expect(isSafeApkFileName('a..b.apk'), isFalse);
      expect(isSafeApkFileName('mini-todo.exe'), isFalse);

      expect(
        isTrustedGithubUri(
          Uri.parse('https://api.github.com/repos/dreamlonglll/mini-todo/releases/latest'),
        ),
        isTrue,
      );
      expect(
        isTrustedGithubUri(
          Uri.parse('https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.1/a.apk'),
        ),
        isTrue,
      );
      expect(
        isTrustedGithubUri(
          Uri.parse('https://objects.githubusercontent.com/file'),
        ),
        isTrue,
      );
      expect(
        isTrustedGithubUri(Uri.parse('http://github.com/a.apk')),
        isFalse,
      );
      expect(
        isTrustedGithubUri(Uri.parse('https://evil.example.com/a.apk')),
        isFalse,
      );
      expect(
        isSafeDownloadRedirectUri(
          Uri.parse('https://release-assets.githubusercontent.com/abc'),
        ),
        isTrue,
      );
      expect(
        isSafeDownloadRedirectUri(
          Uri.parse('http://release-assets.githubusercontent.com/abc'),
        ),
        isFalse,
      );
    });
  });

  group('Release 解析与 ABI 匹配', () {
    const assets = [
      ReleaseAsset(
        name: 'mini-todo_3.2.1_x64-setup.exe',
        downloadUrl: 'https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.1/mini-todo_3.2.1_x64-setup.exe',
        size: 10000000,
      ),
      ReleaseAsset(
        name: 'mini-todo_3.2.1_android-armeabi-v7a.apk',
        downloadUrl: 'https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.1/mini-todo_3.2.1_android-armeabi-v7a.apk',
        size: 24000000,
      ),
      ReleaseAsset(
        name: 'mini-todo_3.2.1_android-arm64-v8a.apk',
        downloadUrl: 'https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.1/mini-todo_3.2.1_android-arm64-v8a.apk',
        size: 27400000,
      ),
      ReleaseAsset(
        name: 'mini-todo_3.2.1_android-x86_64.apk',
        downloadUrl: 'https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.1/mini-todo_3.2.1_android-x86_64.apk',
        size: 29300000,
      ),
      ReleaseAsset(
        name: 'SHA256SUMS.txt',
        downloadUrl: 'https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.1/SHA256SUMS.txt',
        size: 512,
      ),
    ];

    test('按设备 SUPPORTED_ABIS 优先顺序选择 APK', () {
      final arm64 = selectAndroidApk(assets, ['arm64-v8a', 'armeabi-v7a']);
      expect(arm64?.matchedAbi, 'arm64-v8a');
      expect(arm64?.asset.name, 'mini-todo_3.2.1_android-arm64-v8a.apk');

      final emu = selectAndroidApk(assets, ['x86_64', 'arm64-v8a']);
      expect(emu?.matchedAbi, 'x86_64');
      expect(emu?.asset.name, 'mini-todo_3.2.1_android-x86_64.apk');

      final fallback32 = selectAndroidApk(assets, ['riscv64', 'armeabi-v7a']);
      expect(fallback32?.matchedAbi, 'armeabi-v7a');
      expect(fallback32?.asset.name, 'mini-todo_3.2.1_android-armeabi-v7a.apk');

      final none = selectAndroidApk(assets, ['mips64']);
      expect(none, isNull);
    });

    test('存在未分 ABI 通用 APK 时可回退，且拦截不可信 URL', () {
      const mixed = [
        ReleaseAsset(
          name: 'mini-todo_3.2.1_android-arm64-v8a.apk',
          downloadUrl: 'https://evil.example.com/fake.apk',
          size: 100,
        ),
        ReleaseAsset(
          name: 'mini-todo_3.2.1_android.apk',
          downloadUrl: 'https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.1/mini-todo_3.2.1_android.apk',
          size: 78000000,
        ),
      ];
      final matched = selectAndroidApk(mixed, ['arm64-v8a']);
      expect(matched?.asset.name, 'mini-todo_3.2.1_android.apk');
      expect(matched?.matchedAbi, isNull);
    });

    test('解析最新 Release JSON 与 SHA256SUMS.txt', () {
      final json = jsonEncode({
        'tag_name': 'v3.2.1',
        'html_url': 'https://github.com/dreamlonglll/mini-todo/releases/tag/v3.2.1',
        'body': '## 更新内容\n- 支持应用内升级',
        'assets': [
          {
            'name': 'mini-todo_3.2.1_android-arm64-v8a.apk',
            'browser_download_url':
                'https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.1/mini-todo_3.2.1_android-arm64-v8a.apk',
            'size': 27400000,
            'digest': 'sha256:${'A' * 64}',
          },
          {
            'name': 'SHA256SUMS.txt',
            'browser_download_url':
                'https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.1/SHA256SUMS.txt',
            'size': 200,
          },
        ],
      });
      final release = parseLatestReleaseJson(json);
      expect(release.tagName, 'v3.2.1');
      expect(release.body, contains('支持应用内升级'));
      expect(parseAssetDigestSha256(release.assets.first.digest), 'a' * 64);
      expect(findChecksumsAsset(release.assets)?.name, 'SHA256SUMS.txt');

      final sums =
          '# comment\n'
          '${'b' * 64}  mini-todo_3.2.1_x64-setup.exe\r\n'
          '${'A' * 64} *./mini-todo_3.2.1_android-arm64-v8a.apk\r\n';
      expect(
        parseSha256ForFile(sums, 'mini-todo_3.2.1_android-arm64-v8a.apk'),
        'a' * 64,
      );
      expect(parseSha256ForFile(sums, 'not-found.apk'), isNull);
    });
  });
}
