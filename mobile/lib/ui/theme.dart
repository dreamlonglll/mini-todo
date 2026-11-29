// 颜色 / 字号的唯一来源（同 PC `theme.rs` 的角色）：主色 #409EFF，优先级色 高 #EF4444 / 中 #F59E0B / 低 #10B981，
// 文字与边框取 PC 主窗口的浅色调色板；深色跟随系统。设计：简洁、去卡片边框、极简列表。

import 'package:material_ui/material_ui.dart';

import '../logic/todo_logic.dart';

const Color kPrimary = Color(0xFF409EFF);
const Color kDanger = Color(0xFFEF4444);
const Color kWarning = Color(0xFFF59E0B);
const Color kSuccess = Color(0xFF10B981);

/// 节假日角标：休 / 班
const Color kHolidayOff = Color(0xFFEF4444);
const Color kHolidayWork = Color(0xFFF59E0B);

/// 应用自己的颜色 token（Material 的 ColorScheme 之外）
@immutable
class AppColors extends ThemeExtension<AppColors> {
  const AppColors({
    required this.textPrimary,
    required this.textSecondary,
    required this.textTertiary,
    required this.border,
    required this.background,
    required this.bgSecondary,
    required this.bgTertiary,
    required this.rowHighlight,
  });

  final Color textPrimary;
  final Color textSecondary;
  final Color textTertiary;
  final Color border;
  final Color background;
  final Color bgSecondary;
  final Color bgTertiary;

  /// 选中 / 拖动中的行底色
  final Color rowHighlight;

  static const AppColors light = AppColors(
    textPrimary: Color(0xFF1E293B),
    textSecondary: Color(0xFF64748B),
    textTertiary: Color(0xFF94A3B8),
    border: Color(0xFFE2E8F0),
    background: Color(0xFFFFFFFF),
    bgSecondary: Color(0xFFF8FAFC),
    bgTertiary: Color(0xFFF1F5F9),
    rowHighlight: Color(0xFFECF5FF),
  );

  static const AppColors dark = AppColors(
    textPrimary: Color(0xFFE5EAF3),
    textSecondary: Color(0xFFA3A6AD),
    textTertiary: Color(0xFF8D9095),
    border: Color(0xFF363637),
    background: Color(0xFF141414),
    bgSecondary: Color(0xFF1D1E1F),
    bgTertiary: Color(0xFF262727),
    rowHighlight: Color(0xFF18222C),
  );

  static AppColors of(BuildContext context) =>
      Theme.of(context).extension<AppColors>() ??
      (Theme.of(context).brightness == Brightness.dark ? dark : light);

  @override
  AppColors copyWith({
    Color? textPrimary,
    Color? textSecondary,
    Color? textTertiary,
    Color? border,
    Color? background,
    Color? bgSecondary,
    Color? bgTertiary,
    Color? rowHighlight,
  }) => AppColors(
    textPrimary: textPrimary ?? this.textPrimary,
    textSecondary: textSecondary ?? this.textSecondary,
    textTertiary: textTertiary ?? this.textTertiary,
    border: border ?? this.border,
    background: background ?? this.background,
    bgSecondary: bgSecondary ?? this.bgSecondary,
    bgTertiary: bgTertiary ?? this.bgTertiary,
    rowHighlight: rowHighlight ?? this.rowHighlight,
  );

  @override
  AppColors lerp(AppColors? other, double t) {
    if (other == null) return this;
    return AppColors(
      textPrimary: Color.lerp(textPrimary, other.textPrimary, t)!,
      textSecondary: Color.lerp(textSecondary, other.textSecondary, t)!,
      textTertiary: Color.lerp(textTertiary, other.textTertiary, t)!,
      border: Color.lerp(border, other.border, t)!,
      background: Color.lerp(background, other.background, t)!,
      bgSecondary: Color.lerp(bgSecondary, other.bgSecondary, t)!,
      bgTertiary: Color.lerp(bgTertiary, other.bgTertiary, t)!,
      rowHighlight: Color.lerp(rowHighlight, other.rowHighlight, t)!,
    );
  }
}

/// 字号
abstract final class FontSizes {
  static const double title = 17;
  static const double body = 15;
  static const double meta = 12;
  static const double small = 11;
  static const double detailTitle = 22;
}

/// 圆角
abstract final class Radii {
  static const double sm = 4;
  static const double base = 6;
  static const double md = 8;
}

/// 等宽字体（代码）
const List<String> kMonospaceFallback = ['monospace', 'Roboto Mono', 'Menlo'];

ThemeData buildTheme(Brightness brightness) {
  final colors = brightness == Brightness.dark
      ? AppColors.dark
      : AppColors.light;
  final scheme =
      ColorScheme.fromSeed(
        seedColor: kPrimary,
        brightness: brightness,
      ).copyWith(
        primary: kPrimary,
        onPrimary: Colors.white,
        error: kDanger,
        onError: Colors.white,
        surface: colors.background,
        onSurface: colors.textPrimary,
        onSurfaceVariant: colors.textSecondary,
        outline: colors.border,
        outlineVariant: colors.border,
        surfaceContainerLowest: colors.background,
        surfaceContainerLow: colors.bgSecondary,
        surfaceContainer: colors.bgSecondary,
        surfaceContainerHigh: colors.bgTertiary,
        surfaceContainerHighest: colors.bgTertiary,
      );
  final border = OutlineInputBorder(
    borderRadius: BorderRadius.circular(Radii.md),
    borderSide: BorderSide(color: colors.border),
  );
  return ThemeData(
    useMaterial3: true,
    brightness: brightness,
    colorScheme: scheme,
    scaffoldBackgroundColor: colors.background,
    canvasColor: colors.background,
    dividerColor: colors.border,
    extensions: [colors],
    appBarTheme: AppBarTheme(
      backgroundColor: colors.background,
      foregroundColor: colors.textPrimary,
      surfaceTintColor: Colors.transparent,
      elevation: 0,
      scrolledUnderElevation: 0,
      centerTitle: false,
      titleTextStyle: TextStyle(
        fontSize: FontSizes.title,
        fontWeight: FontWeight.w600,
        color: colors.textPrimary,
      ),
      iconTheme: IconThemeData(color: colors.textSecondary, size: 20),
      actionsIconTheme: IconThemeData(color: colors.textSecondary, size: 20),
    ),
    iconTheme: IconThemeData(color: colors.textSecondary, size: 20),
    dividerTheme: DividerThemeData(color: colors.border, thickness: 0.5),
    floatingActionButtonTheme: const FloatingActionButtonThemeData(
      backgroundColor: kPrimary,
      foregroundColor: Colors.white,
      shape: CircleBorder(),
      elevation: 2,
    ),
    inputDecorationTheme: InputDecorationTheme(
      isDense: true,
      contentPadding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      border: border,
      enabledBorder: border,
      focusedBorder: border.copyWith(
        borderSide: const BorderSide(color: kPrimary, width: 1.2),
      ),
      hintStyle: TextStyle(color: colors.textTertiary),
    ),
    snackBarTheme: const SnackBarThemeData(behavior: SnackBarBehavior.floating),
    drawerTheme: DrawerThemeData(
      backgroundColor: colors.background,
      surfaceTintColor: Colors.transparent,
    ),
    bottomSheetTheme: BottomSheetThemeData(
      backgroundColor: colors.background,
      surfaceTintColor: Colors.transparent,
      showDragHandle: true,
    ),
    dialogTheme: DialogThemeData(
      backgroundColor: colors.background,
      surfaceTintColor: Colors.transparent,
    ),
    listTileTheme: ListTileThemeData(
      iconColor: colors.textSecondary,
      textColor: colors.textPrimary,
    ),
  );
}

/// 待办颜色（非法时按主色）
Color todoColor(String hex) {
  final v = parseHexColor(hex);
  return v == null ? kPrimary : Color(v);
}
