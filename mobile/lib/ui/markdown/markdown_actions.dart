// Markdown 里的点击：链接按白名单交给系统程序；图片打开全屏预览（Hero 过渡 + 双击平滑缩放 + 单击显隐顶栏）。

import 'package:material_ui/material_ui.dart';
import 'package:provider/provider.dart';

import '../../logic/markdown_refs.dart';
import '../../services/platform_services.dart';
import '../ep_icon.dart';
import '../feedback.dart';
import '../motion.dart';
import 'markdown_view.dart';

/// 链接点击（只放行 http / https / mailto）
Future<void> openMarkdownLink(BuildContext context, String href) async {
  switch (resolveLinkTarget(href)) {
    case ExternalLink(:final uri):
      final services = context.read<PlatformServices>();
      final ok = await services.openExternal(uri);
      if (!ok && context.mounted) {
        showMessage(context, '无法打开链接：$uri', kind: MessageKind.warning);
      }
    case BlockedLink():
      showMessage(context, '已拦截不支持的链接', kind: MessageKind.warning);
  }
}

/// 图片全屏预览（双指 / 双击缩放 + Hero 飞入过渡）
void openImagePreview(BuildContext context, MarkdownImage image) {
  final reduce = MediaQuery.disableAnimationsOf(context);
  Navigator.of(context).push(
    PageRouteBuilder<void>(
      opaque: true,
      transitionDuration: reduce ? Duration.zero : AppMotion.medium,
      reverseTransitionDuration: reduce ? Duration.zero : AppMotion.fast,
      pageBuilder: (_, _, _) => ImagePreviewPage(image: image),
      transitionsBuilder: (_, animation, _, child) =>
          reduce ? child : FadeTransition(opacity: animation, child: child),
    ),
  );
}

class ImagePreviewPage extends StatefulWidget {
  const ImagePreviewPage({super.key, required this.image});

  final MarkdownImage image;

  @override
  State<ImagePreviewPage> createState() => _ImagePreviewPageState();
}

class _ImagePreviewPageState extends State<ImagePreviewPage>
    with SingleTickerProviderStateMixin {
  final TransformationController _transform = TransformationController();
  late final AnimationController _zoomAnim =
      AnimationController(vsync: this, duration: AppMotion.medium)
        ..addListener(() {
          final anim = _matrixAnim;
          if (anim != null) _transform.value = anim.value;
        });
  Animation<Matrix4>? _matrixAnim;
  bool _chromeVisible = true;
  Offset? _doubleTapPos;

  @override
  void dispose() {
    _zoomAnim.dispose();
    _transform.dispose();
    super.dispose();
  }

  void _handleDoubleTap() {
    final currentScale = _transform.value.getMaxScaleOnAxis();
    final Matrix4 target;
    if (currentScale > 1.1) {
      target = Matrix4.identity();
    } else {
      const zoom = 2.5;
      final pos = _doubleTapPos ?? Offset.zero;
      target = Matrix4.identity()
        ..translateByDouble(-pos.dx * (zoom - 1), -pos.dy * (zoom - 1), 0, 1)
        ..scaleByDouble(zoom, zoom, 1, 1);
    }
    if (MediaQuery.disableAnimationsOf(context)) {
      _transform.value = target;
      return;
    }
    _matrixAnim = Matrix4Tween(
      begin: _transform.value,
      end: target,
    ).animate(CurvedAnimation(parent: _zoomAnim, curve: AppMotion.standard));
    _zoomAnim.forward(from: 0);
  }

  @override
  Widget build(BuildContext context) {
    final reduce = MediaQuery.disableAnimationsOf(context);
    final file = widget.image.file;
    final url = widget.image.url;
    Widget broken(BuildContext context, Object _, StackTrace? _) => Text(
      widget.image.alt.isEmpty ? '图片无法显示' : widget.image.alt,
      style: const TextStyle(color: Colors.white70),
    );
    Widget picture = file != null
        ? Image.file(file, errorBuilder: broken)
        : Image.network(url ?? '', errorBuilder: broken);
    final heroTag = widget.image.heroTag;
    if (heroTag != null) {
      picture = Hero(tag: heroTag, child: picture);
    }
    final dur = reduce ? Duration.zero : AppMotion.fast;
    return Scaffold(
      backgroundColor: Colors.black,
      extendBodyBehindAppBar: true,
      appBar: PreferredSize(
        preferredSize: const Size.fromHeight(kToolbarHeight),
        child: AnimatedSlide(
          offset: _chromeVisible ? Offset.zero : const Offset(0, -1),
          duration: dur,
          curve: AppMotion.standard,
          child: AnimatedOpacity(
            opacity: _chromeVisible ? 1.0 : 0.0,
            duration: dur,
            child: IgnorePointer(
              ignoring: !_chromeVisible,
              child: AppBar(
                backgroundColor: Colors.black.withValues(alpha: 0.55),
                foregroundColor: Colors.white,
                iconTheme: const IconThemeData(color: Colors.white),
                leading: IconButton(
                  tooltip: '关闭',
                  icon: const EpIcon(Ep.close, color: Colors.white),
                  onPressed: () => Navigator.of(context).pop(),
                ),
                title: Text(
                  widget.image.alt,
                  style: const TextStyle(color: Colors.white, fontSize: 15),
                  overflow: TextOverflow.ellipsis,
                ),
              ),
            ),
          ),
        ),
      ),
      body: GestureDetector(
        onTap: () => setState(() => _chromeVisible = !_chromeVisible),
        onDoubleTapDown: (d) => _doubleTapPos = d.localPosition,
        onDoubleTap: _handleDoubleTap,
        child: InteractiveViewer(
          transformationController: _transform,
          maxScale: 6,
          child: Center(child: picture),
        ),
      ),
    );
  }
}
