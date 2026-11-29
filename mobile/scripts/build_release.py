"""手机版发版构建（本机与 CI 的 release.yml 共用）。

- 版本号取自 pc-gpui/Cargo.toml 的 [workspace.package] version（手机版与 PC 同一个版本号、同一个 tag，版本号只有这一处）：
  versionName = 版本号，versionCode = 主 × 10000 + 次 × 100 + 修订（次、修订都要 < 100；预发布 `3.2.0-pre` 与 `3.2.0` 同一个
  versionCode，正式版可以覆盖安装预发布版）。按 ABI 分包时 Flutter 再加 ABI 号 × 1000（armeabi-v7a 1、arm64-v8a 2、x86_64 4），
  同一个 ABI 的包随版本单调递增
- 按 ABI 分包：输出 <out>/mini-todo_<版本>_android-<abi>.apk
- 签名（两种，最后都用 apksigner 核对每个包的证书 SHA-256 是不是正式证书，防止误用别的密钥签出没法升级的包）：
  - 本机：gradle 读 mobile/android/key.properties（不提交）直接签；`--require-release-key` 时没有它就失败
  - CI：构建作业不碰密钥（构建期会执行几百个依赖的 build.rs，都读得到工作区里的文件），打出的是 debug 签名的包；
    另一个只跑本脚本与 apksigner 的作业用 `--sign-only --keystore <路径>` 重新签名（口令从环境变量 ANDROID_KEYSTORE_PASSWORD 读，
    不进命令行）

用法（仓库根目录）：
  python mobile/scripts/build_release.py --require-release-key            # 本机发版：三个 ABI，gradle 用正式密钥签
  python mobile/scripts/build_release.py --abi x86_64                     # 只打模拟器用的包
  python mobile/scripts/build_release.py --sign-only --keystore ks.jks    # 给 --out 里已有的包重新签名并核对（CI）
  FLUTTER=E:/SDK/FlutterSDK/bin/flutter.bat python mobile/scripts/build_release.py   # flutter 不在 PATH 时
"""

from __future__ import annotations

import argparse
import glob
import hashlib
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MOBILE = ROOT / "mobile"
CARGO_TOML = ROOT / "pc-gpui" / "Cargo.toml"
KEY_PROPERTIES = MOBILE / "android" / "key.properties"
APK_DIR = MOBILE / "build" / "app" / "outputs" / "flutter-apk"

# 正式密钥的别名与证书 SHA-256 指纹，同 mobile/README.md「release 签名」
RELEASE_KEY_ALIAS = "mini-todo"
RELEASE_CERT_SHA256 = "FF:F5:A7:1A:C7:28:71:20:9D:B9:21:77:2D:4B:7D:F1:F8:E4:55:CB:F7:79:EE:29:23:28:03:13:D2:3F:D0:0A"

# ABI → flutter --target-platform
ABIS = {
    "arm64-v8a": "android-arm64",
    "armeabi-v7a": "android-arm",
    "x86_64": "android-x64",
}


def workspace_version() -> str:
    section = None
    for line in CARGO_TOML.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line.startswith("["):
            section = line
            continue
        if section == "[workspace.package]":
            m = re.match(r'version\s*=\s*"([^"]+)"', line)
            if m:
                return m.group(1)
    sys.exit(f"{CARGO_TOML} 里没有 [workspace.package] version")


def version_code(version: str) -> int:
    m = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-[0-9A-Za-z.-]+)?", version)
    if not m:
        sys.exit(f"版本号 {version} 不是 主.次.修订[-预发布] 的形式")
    major, minor, patch = (int(x) for x in m.groups())
    if minor >= 100 or patch >= 100:
        sys.exit(f"版本号 {version}：次版本与修订号必须 < 100（versionCode = 主 × 10000 + 次 × 100 + 修订）")
    return major * 10000 + minor * 100 + patch


def check_release_key() -> None:
    if not KEY_PROPERTIES.is_file():
        sys.exit(f"没有 {KEY_PROPERTIES}：发版必须用正式密钥签名（模板见 key.properties.example）")
    props = {}
    for line in KEY_PROPERTIES.read_text(encoding="utf-8").splitlines():
        if "=" in line and not line.lstrip().startswith("#"):
            k, v = line.split("=", 1)
            props[k.strip()] = v.strip()
    missing = [k for k in ("storeFile", "storePassword", "keyAlias", "keyPassword") if not props.get(k)]
    if missing:
        sys.exit(f"{KEY_PROPERTIES} 缺少：{', '.join(missing)}")
    if not Path(props["storeFile"]).is_file():
        sys.exit(f"密钥库不存在：{props['storeFile']}")


def find_apksigner() -> str:
    sdk = os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT")
    local = MOBILE / "android" / "local.properties"
    if not sdk and local.is_file():
        for line in local.read_text(encoding="utf-8").splitlines():
            if line.startswith("sdk.dir="):
                sdk = line.split("=", 1)[1].replace("\\:", ":").replace("\\\\", "\\")
    if not sdk:
        sys.exit("找不到 Android SDK（ANDROID_HOME / local.properties），没法用 apksigner 核对签名")
    name = "apksigner.bat" if os.name == "nt" else "apksigner"
    found = sorted(glob.glob(str(Path(sdk) / "build-tools" / "*" / name)))
    if not found:
        sys.exit(f"{sdk}/build-tools 下没有 {name}")
    return found[-1]


def verify_signature(apksigner: str, apk: Path) -> None:
    out = subprocess.run(
        [apksigner, "verify", "--print-certs", str(apk)], capture_output=True, text=True
    )
    if out.returncode != 0:
        sys.exit(f"{apk.name} 签名校验失败：\n{out.stdout}{out.stderr}")
    digests = re.findall(r"certificate SHA-256 digest: ([0-9a-f]+)", out.stdout)
    expected = RELEASE_CERT_SHA256.replace(":", "").lower()
    if digests != [expected]:
        sys.exit(f"{apk.name} 的签名证书不是正式证书：{digests}（应为 {RELEASE_CERT_SHA256}）")
    print(f"  签名 OK（正式证书）：{apk.name}")


# Gradle 下载依赖失败的特征：CI runner 的共享 IP 常被 Maven Central / Gradle 插件仓库限流（HTTP 429），过一会儿再试就好。
# 只有输出里出现这些时才重试；编译错误等其它失败直接退出
NETWORK_ERROR_MARKERS = (
    "Gradle threw an error while downloading artifacts from the network",
    "Received status code 429",
    "Too Many Requests",
    "Could not GET 'http",
    "Could not HEAD 'http",
    "Connection reset",
    "Read timed out",
)
BUILD_ATTEMPTS = 3
RETRY_WAIT_SECONDS = 90


def run_build(cmd: list[str]) -> None:
    """执行 flutter build：输出照常打印，遇到网络错误等一会儿重试（最多 BUILD_ATTEMPTS 次）"""
    for attempt in range(1, BUILD_ATTEMPTS + 1):
        print("$", " ".join(cmd), flush=True)
        network_error = False
        # Windows 上 flutter 是 .bat：经 shell 才能执行
        with subprocess.Popen(
            cmd, cwd=MOBILE, shell=os.name == "nt",
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, encoding="utf-8", errors="replace",
        ) as proc:
            assert proc.stdout is not None
            for line in proc.stdout:
                print(line, end="", flush=True)
                if any(marker in line for marker in NETWORK_ERROR_MARKERS):
                    network_error = True
        if proc.returncode == 0:
            return
        if not network_error or attempt == BUILD_ATTEMPTS:
            sys.exit(f"flutter build 失败（退出码 {proc.returncode}，第 {attempt} 次）")
        print(f"下载依赖时网络出错（多半是限流），{RETRY_WAIT_SECONDS} 秒后重试（第 {attempt + 1} / {BUILD_ATTEMPTS} 次）", flush=True)
        time.sleep(RETRY_WAIT_SECONDS)


def resign(apksigner: str, keystore: Path, apk: Path) -> None:
    """用正式密钥重新签名（替换掉 debug 签名；minSdk 24 只有 v2 / v3 签名，不生成 v4 的 .idsig）"""
    if not os.environ.get("ANDROID_KEYSTORE_PASSWORD"):
        sys.exit("没有环境变量 ANDROID_KEYSTORE_PASSWORD（密钥库口令 = 密钥口令）")
    tmp = apk.with_suffix(".signed.apk")
    subprocess.run(
        [
            apksigner, "sign",
            "--ks", str(keystore), "--ks-key-alias", RELEASE_KEY_ALIAS,
            "--ks-pass", "env:ANDROID_KEYSTORE_PASSWORD", "--key-pass", "env:ANDROID_KEYSTORE_PASSWORD",
            "--v4-signing-enabled", "false",
            "--out", str(tmp), str(apk),
        ],
        check=True,
    )
    tmp.replace(apk)


def sign_only(out_dir: Path, keystore: Path) -> None:
    if not keystore.is_file():
        sys.exit(f"密钥库不存在：{keystore}")
    version = workspace_version()
    apks = sorted(out_dir.glob(f"mini-todo_{version}_android-*.apk"))
    if not apks:
        sys.exit(f"{out_dir} 下没有 mini-todo_{version}_android-*.apk")
    apksigner = find_apksigner()
    for apk in apks:
        resign(apksigner, keystore, apk)
        verify_signature(apksigner, apk)
        digest = hashlib.sha256(apk.read_bytes()).hexdigest()
        print(f"{apk}  {apk.stat().st_size / 1024 / 1024:.1f} MB  sha256 {digest}")


def main() -> None:
    # Windows 控制台默认 GBK：统一按 UTF-8 输出（CI 的 Linux 本来就是）
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--abi", default=",".join(ABIS), help=f"逗号分隔，可选 {', '.join(ABIS)}")
    ap.add_argument("--out", default=str(ROOT / "dist"), help="输出目录（默认仓库根目录的 dist/）")
    ap.add_argument("--require-release-key", action="store_true", help="必须用正式密钥签名，并核对证书")
    ap.add_argument("--flutter", default=os.environ.get("FLUTTER") or shutil.which("flutter") or "flutter")
    ap.add_argument("--sign-only", action="store_true", help="不构建：给 --out 里已有的包用 --keystore 重新签名并核对证书")
    ap.add_argument("--keystore", type=Path, help="--sign-only 用的正式密钥库（口令在环境变量 ANDROID_KEYSTORE_PASSWORD）")
    args = ap.parse_args()

    if args.sign_only:
        if args.keystore is None:
            sys.exit("--sign-only 需要 --keystore")
        sign_only(Path(args.out), args.keystore)
        return

    abis = [a.strip() for a in args.abi.split(",") if a.strip()]
    unknown = [a for a in abis if a not in ABIS]
    if unknown or not abis:
        sys.exit(f"未知 ABI：{unknown}（可选 {', '.join(ABIS)}）")

    version = workspace_version()
    code = version_code(version)
    print(f"版本 {version}，versionCode {code}（分包后再加 ABI 号 × 1000），ABI：{', '.join(abis)}")
    if args.require_release_key:
        check_release_key()

    for old in APK_DIR.glob("app-*-release.apk"):
        old.unlink()
    cmd = [
        args.flutter, "build", "apk", "--release", "--split-per-abi",
        "--target-platform", ",".join(ABIS[a] for a in abis),
        "--build-name", version, "--build-number", str(code),
    ]
    run_build(cmd)

    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    apksigner = find_apksigner() if args.require_release_key else None
    for abi in abis:
        src = APK_DIR / f"app-{abi}-release.apk"
        if not src.is_file():
            sys.exit(f"没有产出 {src}")
        dst = out_dir / f"mini-todo_{version}_android-{abi}.apk"
        shutil.copyfile(src, dst)
        digest = hashlib.sha256(dst.read_bytes()).hexdigest()
        print(f"{dst}  {dst.stat().st_size / 1024 / 1024:.1f} MB  sha256 {digest}")
        if apksigner:
            verify_signature(apksigner, dst)


if __name__ == "__main__":
    main()
