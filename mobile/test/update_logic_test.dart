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
      expect(
        isSafeApkFileName('mini-todo_3.2.1_android-arm64-v8a.apk'),
        isTrue,
      );
      expect(isSafeApkFileName('../evil.apk'), isFalse);
      expect(isSafeApkFileName('sub/a.apk'), isFalse);
      expect(isSafeApkFileName('a..b.apk'), isFalse);
      expect(isSafeApkFileName('mini-todo.exe'), isFalse);

      expect(
        isTrustedGithubUri(
          Uri.parse(
            'https://api.github.com/repos/dreamlonglll/mini-todo/releases?per_page=30',
          ),
        ),
        isTrue,
      );
      expect(
        isTrustedGithubUri(
          Uri.parse(
            'https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.1/a.apk',
          ),
        ),
        isTrue,
      );
      expect(
        isTrustedGithubUri(
          Uri.parse('https://objects.githubusercontent.com/file'),
        ),
        isTrue,
      );
      expect(isTrustedGithubUri(Uri.parse('http://github.com/a.apk')), isFalse);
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

    test('解析 Release 列表 JSON 与 SHA256SUMS.txt', () {
      final json = jsonEncode([
        {
          'tag_name': 'v3.2.1',
          'html_url':
              'https://github.com/dreamlonglll/mini-todo/releases/tag/v3.2.1',
          'body': '## 更新内容\n- 支持应用内升级',
          'draft': false,
          'prerelease': false,
          'assets': [
            {
              'name': 'mini-todo_3.2.1_android-arm64-v8a.apk',
              'browser_download_url': 'https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.1/mini-todo_3.2.1_android-arm64-v8a.apk',
              'size': 27400000,
              'digest': 'sha256:${'A' * 64}',
            },
            {
              'name': 'SHA256SUMS.txt',
              'browser_download_url': 'https://github.com/dreamlonglll/mini-todo/releases/download/v3.2.1/SHA256SUMS.txt',
              'size': 200,
            },
          ],
        },
        // 预发布、草稿、坏数据都跳过
        {'tag_name': 'v3.3.0-pre', 'prerelease': true, 'assets': const []},
        {'tag_name': 'v3.3.0', 'draft': true, 'assets': const []},
        {'tag_name': 42, 'assets': const []},
        'not-a-release',
      ]);
      final releases = parseReleaseListJson(json);
      expect(releases, hasLength(1));
      final release = releases.single;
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

    test('Release 列表整体不是数组时报错', () {
      expect(
        () => parseReleaseListJson('{"tag_name":"v3.2.1"}'),
        throwsFormatException,
      );
      expect(() => parseReleaseListJson('<html>'), throwsFormatException);
    });
  });

  group('手机版 Release 挑选（与 PC 分开发布）', () {
    ReleaseInfo release(String tag, List<String> assetNames) => ReleaseInfo(
      tagName: tag,
      htmlUrl: 'https://github.com/dreamlonglll/mini-todo/releases/tag/$tag',
      body: '',
      assets: [
        for (final name in assetNames)
          ReleaseAsset(
            name: name,
            downloadUrl:
                'https://github.com/dreamlonglll/mini-todo/releases/download/$tag/$name',
            size: 1,
          ),
      ],
    );

    test('tag 去掉 mobile- 前缀得到版本号', () {
      expect(releaseVersionOfTag('mobile-v3.2.2'), 'v3.2.2');
      expect(releaseVersionOfTag('Mobile-v3.2.2-pre'), 'v3.2.2-pre');
      expect(releaseVersionOfTag('v3.2.1'), 'v3.2.1');
      expect(release('mobile-v3.10.0', const []).version, 'v3.10.0');
      expect(
        formatVersionTag(release('mobile-v3.2.2', const []).version),
        'v3.2.2',
      );
    });

    test('只在带 APK 的 Release 里按版本号取最大的', () {
      final releases = [
        release('v3.4.0', ['mini-todo_3.4.0_x64-setup.exe', 'SHA256SUMS.txt']),
        release('mobile-v3.2.10', ['mini-todo_3.2.10_android-arm64-v8a.apk']),
        release('mobile-v3.2.9', ['mini-todo_3.2.9_android-arm64-v8a.apk']),
        release('v3.2.1', [
          'mini-todo_3.2.1_android-arm64-v8a.apk',
          'mini-todo_3.2.1_x64-setup.exe',
        ]),
      ];
      expect(selectLatestMobileRelease(releases)?.tagName, 'mobile-v3.2.10');
      // 列表顺序不影响结果（按版本号，不按发布时间）
      expect(
        selectLatestMobileRelease(releases.reversed.toList())?.tagName,
        'mobile-v3.2.10',
      );
      // 只有旧的同 tag 发布带 APK 时取它
      expect(
        selectLatestMobileRelease([releases.first, releases.last])?.tagName,
        'v3.2.1',
      );
    });

    test('没有带可信 APK 的 Release 时返回 null', () {
      expect(selectLatestMobileRelease(const []), isNull);
      expect(
        selectLatestMobileRelease([
          release('v3.4.0', ['mini-todo_3.4.0_x64-setup.exe']),
        ]),
        isNull,
      );
      const untrusted = ReleaseInfo(
        tagName: 'mobile-v9.0.0',
        htmlUrl: 'https://github.com/dreamlonglll/mini-todo/releases',
        body: '',
        assets: [
          ReleaseAsset(
            name: 'mini-todo_9.0.0_android-arm64-v8a.apk',
            downloadUrl: 'https://evil.example.com/a.apk',
            size: 1,
          ),
        ],
      );
      expect(selectLatestMobileRelease([untrusted]), isNull);
    });
  });
}
