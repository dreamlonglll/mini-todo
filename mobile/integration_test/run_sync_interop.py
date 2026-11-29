"""手机端 ⇄ 宿主机 peer 的 WebDAV 同步互通测试编排。

前提：
- 一个**测试用**的 WebDAV（例如 wsgidav，数据放临时目录），宿主机与模拟器都能访问；**绝不**指向真实的 WebDAV
- 模拟器在线（默认 MuMu `127.0.0.1:16416`）；模拟器里访问宿主机用 `10.0.2.2`
- 在 `mobile/` 的上一级或任意目录运行均可：

    python mobile/integration_test/run_sync_interop.py --password <测试密码> \
        --dav-root <WebDAV 根目录的本地路径> --peer-dir <peer 的临时数据目录>

步骤：
1. 清空 `<dav-root>/mini-todo/` 与 peer 数据目录，编译 `rust/examples/peer.rs`
2. 手机 phase 1（`integration_test/sync_interop_test.dart`，`SYNC_PHASE=1`）：建数据并上传
3. peer：setup → sync → verify-phone → mutate → sync
4. 手机 phase 2：拉取并检查宿主机的改动（含墓碑），再改一组上传
5. peer：sync → verify-final
任何一步失败立即停下（退出码非 0）。
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path
from urllib.parse import urlparse

HERE = Path(__file__).resolve().parent
MOBILE = HERE.parent
RUST = MOBILE / "rust"
TEST_FILE = "integration_test/sync_interop_test.dart"


def run(cmd: list[str], cwd: Path, env: dict[str, str] | None = None) -> None:
    print(f"\n>> {' '.join(cmd)}", flush=True)
    result = subprocess.run(cmd, cwd=cwd, env=env)
    if result.returncode != 0:
        sys.exit(f"失败（退出码 {result.returncode}）：{' '.join(cmd)}")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--device", default="127.0.0.1:16416")
    ap.add_argument("--phone-url", default="http://10.0.2.2:18765/", help="手机端用的 WebDAV 地址")
    ap.add_argument("--host-url", default="http://127.0.0.1:18765/", help="peer 用的 WebDAV 地址（必须是本机）")
    ap.add_argument("--user", default="mtsync")
    ap.add_argument("--password", required=True)
    ap.add_argument("--dav-root", required=True, type=Path, help="测试 WebDAV 根目录的本地路径（开始前清空其中的 mini-todo/）")
    ap.add_argument("--peer-dir", required=True, type=Path, help="peer 的临时数据目录（开始前删除）")
    ap.add_argument("--flutter", default=shutil.which("flutter") or "flutter")
    args = ap.parse_args()

    if urlparse(args.host_url).hostname not in ("127.0.0.1", "localhost"):
        sys.exit("--host-url 必须是本机的测试 WebDAV")
    real_data = Path(os.environ.get("LOCALAPPDATA", "~")).expanduser() / "mini-todo"
    peer_dir = args.peer_dir.resolve()
    if peer_dir == real_data.resolve() or real_data.resolve() in peer_dir.parents:
        sys.exit(f"--peer-dir 不能是真实数据目录 {real_data}")

    remote = args.dav_root.resolve() / "mini-todo"
    if remote.exists():
        shutil.rmtree(remote)
    if peer_dir.exists():
        shutil.rmtree(peer_dir)

    peer_env = dict(os.environ)
    # 宿主机上可能设了 HTTP(S)_PROXY：peer 访问本机 WebDAV 不走代理
    peer_env["NO_PROXY"] = peer_env["no_proxy"] = "127.0.0.1,localhost"
    run(["cargo", "build", "--example", "peer"], cwd=RUST)
    peer_exe = RUST / "target" / "debug" / "examples" / ("peer.exe" if os.name == "nt" else "peer")

    def peer(*cmd: str) -> None:
        run([str(peer_exe), str(peer_dir), *cmd], cwd=RUST, env=peer_env)

    def phone(phase: int) -> None:
        run(
            [
                args.flutter,
                "test",
                TEST_FILE,
                "-d",
                args.device,
                "--no-uninstall",
                f"--dart-define=SYNC_PHASE={phase}",
                f"--dart-define=WEBDAV_URL={args.phone_url}",
                f"--dart-define=WEBDAV_USER={args.user}",
                f"--dart-define=WEBDAV_PASSWORD={args.password}",
            ],
            cwd=MOBILE,
        )

    phone(1)
    peer("setup", args.host_url, args.user, args.password)
    peer("sync")
    peer("verify-phone")
    peer("dump")
    peer("mutate")
    peer("sync")
    phone(2)
    peer("sync")
    peer("verify-final")
    peer("dump")
    print("\n同步互通测试全部通过", flush=True)


if __name__ == "__main__":
    main()
