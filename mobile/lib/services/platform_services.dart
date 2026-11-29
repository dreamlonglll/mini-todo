// 平台能力（从相册选图、用系统程序打开链接、读图片尺寸）的一层接口：真实实现用 image_picker / url_launcher /
// dart:ui，widget 测试换成假的（不需要平台插件）。

import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:image_picker/image_picker.dart';
import 'package:url_launcher/url_launcher.dart';

/// 选到的一张图片
class PickedImage {
  const PickedImage({required this.bytes, required this.name, this.mimeType});

  final Uint8List bytes;
  final String name;
  final String? mimeType;
}

abstract class PlatformServices {
  /// 从相册选一张图片；取消返回 `null`
  Future<PickedImage?> pickImage();

  /// 用系统默认程序打开（只会收到白名单放行的地址）；打不开返回 `false`
  Future<bool> openExternal(Uri uri);

  /// 已编码图片的像素尺寸；读不出时 `null`
  Future<(int, int)?> imageDimensions(Uint8List bytes);
}

class DefaultPlatformServices implements PlatformServices {
  DefaultPlatformServices();

  final ImagePicker _picker = ImagePicker();

  @override
  Future<PickedImage?> pickImage() async {
    final file = await _picker.pickImage(source: ImageSource.gallery);
    if (file == null) return null;
    return PickedImage(
      bytes: await file.readAsBytes(),
      name: file.name,
      mimeType: file.mimeType,
    );
  }

  @override
  Future<bool> openExternal(Uri uri) async {
    try {
      return await launchUrl(uri, mode: LaunchMode.externalApplication);
    } catch (_) {
      return false;
    }
  }

  @override
  Future<(int, int)?> imageDimensions(Uint8List bytes) async {
    ui.ImmutableBuffer? buffer;
    ui.ImageDescriptor? descriptor;
    try {
      buffer = await ui.ImmutableBuffer.fromUint8List(bytes);
      descriptor = await ui.ImageDescriptor.encoded(buffer);
      return (descriptor.width, descriptor.height);
    } catch (_) {
      return null;
    } finally {
      descriptor?.dispose();
      buffer?.dispose();
    }
  }
}
