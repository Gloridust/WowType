#!/usr/bin/env python3
"""更新器回归测试：只加载实际脚本中的纯函数，不依赖 GTK 或显示服务器。"""

import ast
from functools import lru_cache
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
import urllib.error
import urllib.parse
import urllib.request


SCRIPT = Path(__file__).resolve().parents[1] / "settings" / "wowtype-config"
source = SCRIPT.read_text(encoding="utf-8")
compile(source, str(SCRIPT), "exec")
tree = ast.parse(source, filename=str(SCRIPT))
functions = {
    "current_version", "development_build", "dpkg_version", "read_os_release", "update_platform",
    "package_version", "install_commands", "plan_update", "download_updates", "http_open",
    "release_info", "pick_release", "fetch_latest", "fetch_latest_api", "fetch_latest_web", "web_release",
    "release_notes", "parse_version", "release_highlights", "require_network", "network_allowed",
}
constants = {"VERSION", "HOMEPAGE", "INSTALL_GUIDE", "REPO", "ENGINE_PKG", "RELEASE_API", "RELEASES_API",
             "RELEASES_PAGE", "RELEASES_LATEST_PAGE", "RELEASES_ATOM", "RELEASES_DOWNLOAD", "APP_TAG",
             "RELEASE_NOTES_FILE", "RELEASE_TAG_API", "OFFLINE_NOTE"}
nodes = [node for node in tree.body if
         isinstance(node, ast.FunctionDef) and node.name in functions or
         isinstance(node, ast.Assign) and any(
             isinstance(target, ast.Name) and target.id in constants for target in node.targets)]
window = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "SettingsWindow")
nodes.append(next(node for node in window.body if isinstance(node, ast.FunctionDef) and node.name == "run_installer"))
updater = dict(hashlib=hashlib, json=json, os=os, re=re, shlex=shlex, subprocess=subprocess, time=time, urllib=urllib,
               lru_cache=lru_cache, __file__=str(SCRIPT))
exec(compile(ast.Module(body=nodes, type_ignores=[]), str(SCRIPT), "exec"), updater)
policy_check = updater["network_allowed"]
updater["network_allowed"] = lambda: True


class UpdateTests(unittest.TestCase):
    def test_policy_query_uses_installed_sibling_and_fails_closed(self):
        self.addCleanup(updater.__setitem__, "OFFLINE_NOTE", updater["OFFLINE_NOTE"])
        self.addCleanup(policy_check.cache_clear)
        policy_check.cache_clear()
        sibling = os.path.join(os.path.dirname(os.path.realpath(SCRIPT)), "wowtype-sync")
        with patch.object(os, "access", side_effect=lambda path, mode: path == sibling), \
             patch.object(subprocess, "run", return_value=SimpleNamespace(returncode=0)) as run, \
             patch.dict(os.environ, {"WOWTYPE_SYNC_BIN": "/untrusted/tool"}):
            self.assertTrue(policy_check())
            self.assertEqual(run.call_args.args[0], [sibling, "network-policy"])
        policy_check.cache_clear()
        with patch.object(os, "access", return_value=False), patch.object(subprocess, "run") as run:
            self.assertFalse(policy_check())
            self.assertIn("网络策略不可用", updater["OFFLINE_NOTE"])
            run.assert_not_called()
        policy_check.cache_clear()
        with patch.object(os, "access", side_effect=lambda path, mode: path == sibling), \
             patch.object(subprocess, "run", return_value=SimpleNamespace(returncode=2)):
            self.assertFalse(policy_check())
            self.assertIn("网络策略不可用", updater["OFFLINE_NOTE"])
        policy_check.cache_clear()
        with patch.object(os, "access", side_effect=lambda path, mode: path == sibling), \
             patch.object(subprocess, "run", return_value=SimpleNamespace(returncode=1)):
            self.assertFalse(policy_check())
            self.assertIn("强制离线", updater["OFFLINE_NOTE"])
        policy_check.cache_clear()

    def test_policy_query_shares_timeout_across_candidates(self):
        self.addCleanup(updater.__setitem__, "OFFLINE_NOTE", updater["OFFLINE_NOTE"])
        self.addCleanup(policy_check.cache_clear)
        policy_check.cache_clear()
        with patch.object(os, "access", return_value=True), \
             patch.object(time, "monotonic", side_effect=[10.0, 10.0, 12.0]), \
             patch.object(subprocess, "run", side_effect=subprocess.TimeoutExpired("policy", 2)) as run:
            self.assertFalse(policy_check())
            self.assertEqual(run.call_count, 1)
            self.assertEqual(run.call_args.kwargs["timeout"], 2.0)
            self.assertIn("网络策略不可用", updater["OFFLINE_NOTE"])

    def test_offline_policy_blocks_update_before_web_access(self):
        with patch.dict(updater, network_allowed=lambda: False, OFFLINE_NOTE="当前系统强制离线，联网功能不可用"), \
             patch.object(urllib.request, "urlopen") as opener:
            with self.assertRaisesRegex(PermissionError, "强制离线"):
                updater["fetch_latest"](False)
            opener.assert_not_called()

    def platform(self, info, machine="x86_64", immutable=False):
        return updater["update_platform"](info, machine, immutable)

    def test_supported_platforms(self):
        cases = [
            ({"ID": "ubuntu", "VERSION_ID": "22.04"}, "apt-get", "ubuntu22.04", "amd64"),
            ({"ID": "linuxmint", "VERSION_ID": "21.3", "UBUNTU_CODENAME": "jammy"}, "apt-get", "ubuntu22.04", "amd64"),
            ({"ID": "deepin", "VERSION_ID": "25", "VERSION_CODENAME": "crimson"}, "apt-get", "deepin25", "amd64"),
            ({"ID": "deepin", "VERSION_ID": "25.0.9"}, "apt-get", "deepin25", "amd64"),
            ({"ID": "deepin", "VERSION_ID": "23", "VERSION_CODENAME": "beige"}, "apt-get", "deepin23", "amd64"),
            ({"ID": "ubuntu", "VERSION_ID": "24.04"}, "apt-get", "ubuntu24.04", "amd64"),
            ({"ID": "ubuntu", "VERSION_ID": "26.04"}, "apt-get", "ubuntu26.04", "amd64"),
            ({"ID": "debian", "VERSION_ID": "13"}, "apt-get", "debian13", "amd64"),
            ({"ID": "debian", "VERSION_ID": "13.1"}, "apt-get", "debian13", "amd64"),
            ({"ID": "linuxmint", "VERSION_ID": "22.2", "UBUNTU_CODENAME": "noble"}, "apt-get", "ubuntu24.04", "amd64"),
            ({"ID": "pop", "ID_LIKE": "ubuntu debian", "VERSION_CODENAME": "noble"}, "apt-get", "ubuntu24.04", "amd64"),
            ({"ID": "derivative", "UBUNTU_CODENAME": "resolute"}, "apt-get", "ubuntu26.04", "amd64"),
            ({"ID": "lmde", "DEBIAN_CODENAME": "trixie"}, "apt-get", "debian13", "amd64"),
            ({"ID": "derivative", "ID_LIKE": "debian", "VERSION_CODENAME": "trixie"}, "apt-get", "debian13", "amd64"),
            ({"ID": "arch"}, "pacman", "archlinux", "x86_64"),
            ({"ID": "endeavouros", "ID_LIKE": "arch"}, "pacman", "archlinux", "x86_64"),
            ({"ID": "garuda"}, "pacman", "archlinux", "x86_64"),
            ({"ID": "cachyos", "ID_LIKE": "arch"}, "pacman", "archlinux", "x86_64"),
            ({"ID": "fedora", "VERSION_ID": "44"}, "dnf", "fc44", "x86_64"),
        ]
        for info, manager, distro, arch in cases:
            with self.subTest(info=info):
                self.assertEqual(self.platform(info), (manager, distro, arch, ""))

    def test_arm64_platforms(self):
        cases = [
            ({"ID": "ubuntu", "VERSION_ID": "24.04"}, "aarch64", ("apt-get", "ubuntu24.04", "arm64", "")),
            ({"ID": "debian", "VERSION_ID": "13"}, "arm64", ("apt-get", "debian13", "arm64", "")),
            ({"ID": "pop", "ID_LIKE": "ubuntu debian", "VERSION_CODENAME": "noble"}, "aarch64",
             ("apt-get", "ubuntu24.04", "arm64", "")),
            ({"ID": "fedora", "VERSION_ID": "44"}, "aarch64", ("dnf", "fc44", "aarch64", "")),
        ]
        for info, machine, expected in cases:
            with self.subTest(info=info, machine=machine):
                self.assertEqual(self.platform(info, machine=machine), expected)
        # Arch 只有 x86_64 的包；其他架构没有发布包
        manager, _distro, _arch, reason = self.platform({"ID": "arch"}, machine="aarch64")
        self.assertEqual(manager, "")
        self.assertIn("package-arch.sh", reason)
        manager, _distro, _arch, reason = self.platform({"ID": "ubuntu", "VERSION_ID": "24.04"}, machine="riscv64")
        self.assertEqual(manager, "")
        self.assertIn("riscv64", reason)

    def test_unsupported_platforms_have_guidance(self):
        cases = [
            {"ID": "ubuntu", "VERSION_ID": "20.04"},
            {"ID": "Deepin", "VERSION_ID": "20.8", "VERSION_CODENAME": "apricot"},
            {"ID": "debian", "VERSION_ID": "12"},
            {"ID": "debian", "VERSION_ID": "130.1"},
            {"ID": "linuxmint", "VERSION_ID": "22"},
            {"ID": "manjaro", "ID_LIKE": "arch"},
            {"ID": "derivative", "ID_LIKE": "arch manjaro"},
            {"ID": "rhel", "ID_LIKE": "fedora", "VERSION_ID": "10"},
            {"ID": "opensuse-tumbleweed", "ID_LIKE": "suse"},
            {"ID": "alpine", "VERSION_ID": "3.22"},
            {"ID": "nixos", "VERSION_ID": "26.05"},
            {"ID": "fedora", "VERSION_ID": "rawhide"},
            {},
        ]
        for info in cases:
            with self.subTest(info=info):
                manager, distro, arch, reason = self.platform(info)
                self.assertEqual((manager, distro, arch), ("", "", ""))
                self.assertIn(updater["INSTALL_GUIDE"], reason)
        self.assertIn("x86_64", self.platform({"ID": "arch"}, machine="aarch64")[3])

    def test_immutable_fedora_never_calls_dnf(self):
        for variant in ("silverblue", "kinoite", "sericea", "onyx", "coreos", "sway-atomic"):
            with self.subTest(variant=variant):
                info = {"ID": "fedora", "VERSION_ID": "44", "VARIANT_ID": variant}
                self.assertEqual(self.platform(info)[0], "")
                self.assertIn("rpm-ostree", self.platform(info)[3])
        self.assertEqual(self.platform({"ID": "fedora", "VERSION_ID": "44"}, immutable=True)[0], "")

    def test_deepin_solid_still_uses_apt(self):
        # deepin 25 的磐石系统基于 OSTree，apt-get install 照常能用
        info = {"ID": "deepin", "VERSION_ID": "25", "VERSION_CODENAME": "crimson"}
        self.assertEqual(self.platform(info, immutable=True), ("apt-get", "deepin25", "amd64", ""))
        manager, _distro, _arch, reason = self.platform(info, machine="aarch64")
        self.assertEqual(manager, "")
        self.assertIn("x86_64", reason)

    def test_os_release_is_data(self):
        data = "ID='linuxmint'\nID_LIKE=\"ubuntu debian\"\nUBUNTU_CODENAME=noble # base\nBAD='unterminated\n"
        with patch("builtins.open", return_value=io.StringIO(data)):
            info = updater["read_os_release"]()
        self.assertEqual(info, {"ID": "linuxmint", "ID_LIKE": "ubuntu debian", "UBUNTU_CODENAME": "noble"})

    def plan(self, info, assets, installed="0.3.8", machine="x86_64"):
        release = {"version": "0.3.9", "assets": assets}
        platform = self.platform(info, machine=machine)
        with patch.dict(updater, update_platform=lambda: platform, package_version=lambda _m: installed):
            return updater["plan_update"](release)

    def test_exact_assets_and_installed_package_required(self):
        cases = [
            ({"ID": "ubuntu", "VERSION_ID": "24.04"}, "wowtype_0.3.9_ubuntu24.04_amd64.deb"),
            ({"ID": "linuxmint", "UBUNTU_CODENAME": "noble"}, "wowtype_0.3.9_ubuntu24.04_amd64.deb"),
            ({"ID": "ubuntu", "VERSION_ID": "22.04"}, "wowtype_0.3.9_ubuntu22.04_amd64.deb"),
            ({"ID": "deepin", "VERSION_ID": "25"}, "wowtype_0.3.9_deepin25_amd64.deb"),
            ({"ID": "arch"}, "wowtype-0.3.9-1-x86_64.pkg.tar.zst"),
            ({"ID": "fedora", "VERSION_ID": "44"}, "wowtype-0.3.9-1.fc44.x86_64.rpm"),
        ]
        for info, name in cases:
            with self.subTest(info=info):
                assets = {name: "https://example.invalid/package", "SHA256SUMS": "https://example.invalid/sums"}
                self.assertEqual(self.plan(info, assets)[0], [(name, assets[name])])
                self.assertEqual(self.plan(info, assets, installed=None)[0], [])
                self.assertEqual(self.plan(info, {name: assets[name]})[0], [])
                self.assertEqual(self.plan(info, {"SHA256SUMS": assets["SHA256SUMS"]})[0], [])
        self.assertEqual(self.plan({"ID": "fedora", "VERSION_ID": "43"},
                                  {"wowtype-0.3.9-1.fc44.x86_64.rpm": "x", "SHA256SUMS": "s"})[0], [])
        # arm64 只认 arm64 的包，不拿 x86_64 的凑数
        for info, name, other in [
            ({"ID": "ubuntu", "VERSION_ID": "24.04"}, "wowtype_0.3.9_ubuntu24.04_arm64.deb",
             "wowtype_0.3.9_ubuntu24.04_amd64.deb"),
            ({"ID": "fedora", "VERSION_ID": "44"}, "wowtype-0.3.9-1.fc44.aarch64.rpm",
             "wowtype-0.3.9-1.fc44.x86_64.rpm"),
        ]:
            with self.subTest(info=info, arch="aarch64"):
                assets = {name: "https://example.invalid/arm", other: "https://example.invalid/x86",
                          "SHA256SUMS": "s"}
                self.assertEqual(self.plan(info, assets, machine="aarch64")[0], [(name, assets[name])])
                files, reason = self.plan(info, {other: "x", "SHA256SUMS": "s"}, machine="aarch64")
                self.assertEqual(files, [])
                self.assertIn("aarch64" if "fc44" in name else "arm64", reason)

    def test_package_query_uses_native_manager(self):
        for manager, output, command, expected in [
            ("apt-get", "install ok installed\t0.3.8", "dpkg-query", "0.3.8"),
            ("pacman", "wowtype 0.3.8-1\n", "pacman", "0.3.8-1"),
            ("dnf", "0.3.8-1.fc44", "rpm", "0.3.8-1.fc44"),
        ]:
            with self.subTest(manager=manager), patch.object(subprocess, "run") as run:
                run.return_value = SimpleNamespace(returncode=0, stdout=output)
                self.assertEqual(updater["package_version"](manager), expected)
                self.assertEqual(run.call_args.args[0][0], command)
                run.return_value = SimpleNamespace(returncode=1, stdout="")
                self.assertIsNone(updater["package_version"](manager))

    def test_install_commands_use_argv_and_full_arch_upgrade(self):
        paths = ["/tmp/wow type; echo not-a-command.pkg.tar.zst"]
        self.assertEqual(updater["install_commands"]("pacman", paths), [
            ["pkexec", "pacman", "-U", "--noconfirm", *paths],
        ])
        for manager in ("apt-get", "dnf"):
            self.assertEqual(updater["install_commands"](manager, paths), [["pkexec", manager, "install", "-y", *paths]])
        for manager, paths in (("dnf", []), ("pacman", ["relative.pkg"]), ("unknown", ["/tmp/package"])):
            with self.assertRaises(ValueError):
                updater["install_commands"](manager, paths)

    def test_checksum_enforcement(self):
        name, payload = "wowtype-0.3.9-1-x86_64.pkg.tar.zst", b"fixture package"
        digest = hashlib.sha256(payload).hexdigest()
        release = {"tag": "v0.3.9", "assets": {"SHA256SUMS": "sums"}}
        class Response(io.BytesIO):
            headers = {}
        for sums, ok in ((f"{digest}  {name}\n", True),
                         (f"{digest.upper()} *{name}\n", True),
                         (f"{'0' * 64}  {name}\n", False),
                         (f"{'0' * 64}  {name}\n{digest}  {name}\n", False),
                         (f"{digest}  {name}\n{digest}  {name}\n", False),
                         (f"invalid  {name}\n{digest}  {name}\n", False),
                         (f"{digest}  other-package\n", False),
                         (f"invalid  {name}\n", False)):
            with self.subTest(sums=sums), tempfile.TemporaryDirectory() as folder:
                def fetch(url, **_kwargs):
                    return Response(sums.encode() if url == "sums" else payload)
                with patch.dict(updater, UPDATE_DIR=folder, http_open=fetch):
                    if ok:
                        paths = updater["download_updates"](release, [(name, "package")], lambda *_: None)
                        self.assertEqual(Path(paths[0]).read_bytes(), payload)
                    else:
                        with self.assertRaises(RuntimeError):
                            updater["download_updates"](release, [(name, "package")], lambda *_: None)
                        self.assertFalse((Path(folder) / release["tag"] / name).exists())

    def test_update_check_uses_web_not_api(self):
        """检查更新走网页（不登录时接口每个 IP 每小时只能问 60 次）：releases/latest 的跳转、releases.atom、
        SHA256SUMS；更新说明下发布页上的 RELEASE-NOTES.md，更早的版本没有这个文件才问一次接口。"""
        home = updater["HOMEPAGE"]
        sha = "a" * 64
        sums = {
            "v0.6.0": f"{sha}  wowtype_0.6.0_ubuntu26.04_amd64.deb\n{sha} *WowType-0.6.0-macos.pkg\n",
            "v0.7.0": f"{sha}  wowtype_0.7.0_ubuntu26.04_amd64.deb\n",
            "v0.7.1": f"{sha}  wowtype_0.7.1_ubuntu26.04_amd64.deb\n",
        }
        notes_files = {"v0.7.1": "## 这一版要注意\n\n- 网页取说明\n\n"}
        # v0.8.0 只推了 tag、还没发出来：atom 里有，SHA256SUMS 是 404
        feed = "".join(f'<link href="{home}/releases/tag/{t}"/>'
                       for t in ("v0.8.0", "v0.7.1", "v0.7.0", "lm-2026.11.09", "v0.6.0"))

        class Response(io.BytesIO):
            def __init__(self, body=b"", url=""):
                super().__init__(body)
                self.url = url
            def geturl(self):
                return self.url

        def site(api, latest="v0.6.0"):
            calls = []
            def fetch(url, **_kwargs):
                calls.append(url)
                if "api.github.com" in url:
                    return api(url)
                if url == updater["RELEASES_LATEST_PAGE"]:
                    return Response(url=f"{home}/releases/tag/{latest}")
                if url == updater["RELEASES_ATOM"]:
                    return Response(feed.encode())
                for tag, body in sums.items():
                    if url == f"{updater['RELEASES_DOWNLOAD']}/{tag}/SHA256SUMS":
                        return Response(body.encode())
                    if url == f"{updater['RELEASES_DOWNLOAD']}/{tag}/RELEASE-NOTES.md" and tag in notes_files:
                        return Response(notes_files[tag].encode())
                raise urllib.error.HTTPError(url, 404, "Not Found", {}, None)
            return fetch, calls

        def limited(url):
            raise urllib.error.HTTPError(url, 403, "rate limit exceeded", {}, None)

        def tag_api(url):
            self.assertTrue(url.endswith("/releases/tags/v0.7.0"), url)
            return Response(json.dumps({"body": "## 这一版要注意\n\n- 接口取说明\n"}).encode())

        # 现在装的是 0.6.0：正式版没有更新，不取说明，一次接口都不问
        fetch, calls = site(limited)
        with patch.dict(updater, http_open=fetch, VERSION="0.6.0"):
            stable = updater["fetch_latest"](False)
        self.assertEqual((stable["tag"], stable["prerelease"], stable["notes"]), ("v0.6.0", False, ""))
        self.assertEqual(stable["assets"]["WowType-0.6.0-macos.pkg"],
                         f"{home}/releases/download/v0.6.0/WowType-0.6.0-macos.pkg")
        self.assertIn("SHA256SUMS", stable["assets"])
        self.assertFalse([u for u in calls if "api.github.com" in u])

        # Beta：跳过还没发出来的 v0.8.0，挑 v0.7.1，说明从 RELEASE-NOTES.md 来，也不问接口
        fetch, calls = site(limited)
        with patch.dict(updater, http_open=fetch, VERSION="0.6.0"):
            beta = updater["fetch_latest"](True)
        self.assertEqual((beta["tag"], beta["prerelease"]), ("v0.7.1", True))
        self.assertIn("wowtype_0.7.1_ubuntu26.04_amd64.deb", beta["assets"])
        self.assertEqual(updater["release_highlights"](beta["notes"]), "- 网页取说明")
        self.assertFalse([u for u in calls if "api.github.com" in u])

        # 更早的版本没有 RELEASE-NOTES.md：问一次接口要说明；接口也限流了就指向发布页，检查照样成功
        del notes_files["v0.7.1"]
        sums.pop("v0.7.1")
        fetch, calls = site(tag_api)
        with patch.dict(updater, http_open=fetch, VERSION="0.6.0"):
            beta = updater["fetch_latest"](True)
        self.assertEqual(beta["tag"], "v0.7.0")
        self.assertEqual(updater["release_highlights"](beta["notes"]), "- 接口取说明")
        fetch, _ = site(limited)
        with patch.dict(updater, http_open=fetch, VERSION="0.6.0"):
            beta = updater["fetch_latest"](True)
        self.assertIn("发布页", beta["notes"])

        # 网页那条路走不通（页面改了）时退回接口
        def api_only(url, **_kwargs):
            if url == updater["RELEASE_API"]:
                return Response(json.dumps({"tag_name": "v0.6.0", "body": "x", "assets": []}).encode())
            raise urllib.error.HTTPError(url, 500, "Server Error", {}, None)
        with patch.dict(updater, http_open=api_only, VERSION="0.6.0"):
            self.assertEqual(updater["fetch_latest"](False)["tag"], "v0.6.0")
        # 两条路都不通：报网页那条路的错
        def broken(url, **_kwargs):
            raise urllib.error.HTTPError(url, 500, "Server Error", {}, None)
        with patch.dict(updater, http_open=broken), self.assertRaises(urllib.error.HTTPError):
            updater["fetch_latest"](False)

    def test_download_rejects_path_traversal(self):
        with tempfile.TemporaryDirectory() as folder, patch.dict(updater, UPDATE_DIR=folder):
            with self.assertRaises(RuntimeError):
                updater["download_updates"]({"tag": "../elsewhere", "assets": {}}, [], lambda *_: None)
            with self.assertRaises(RuntimeError):
                updater["download_updates"]({"tag": "v0.3.9", "assets": {}}, [("../escape", "x")], lambda *_: None)

    def test_development_build(self):
        # 开发版不能说「已经是最新版本」：0.3.12~git… 可能在 0.3.12 之前，也可能之后
        for version, dev in [("0.3.12", False), ("0.3.12~git20261114.f99b1d4", True), ("@VERSION@", True)]:
            with patch.dict(updater, VERSION=version):
                self.assertEqual(updater["development_build"](), dev, version)

    def test_arch_installer_single_command(self):
        # Arch 只跑一条 pacman -U：成功就更新了，失败（依赖不满足、取消授权）就停
        for codes, expected_calls, updated in [([0], 1, True), ([1], 1, False), ([126], 1, False)]:
            with self.subTest(codes=codes):
                commands = []
                results = iter(codes)
                def start(command, _flags):
                    commands.append(command)
                    code = next(results)
                    proc = SimpleNamespace(
                        communicate_utf8_finish=lambda _r: (True, "package-manager output", None),
                        get_if_exited=lambda: True, get_exit_status=lambda: code)
                    proc.communicate_utf8_async = lambda _i, _c, cb: cb(proc, None)
                    return proc
                gui = SimpleNamespace(Subprocess=SimpleNamespace(new=start),
                                      SubprocessFlags=SimpleNamespace(STDOUT_PIPE=1, STDERR_MERGE=2))
                glib = SimpleNamespace(Error=RuntimeError, SOURCE_REMOVE=False)
                window = SimpleNamespace(progress=Mock(), install_row=Mock(), restart_row=Mock(),
                                         latest_row=Mock(), release={"version": "0.3.9"},
                                         install_failed=Mock(), toast=Mock(), updated=False,
                                         ask_restart_after_update=Mock())
                with patch.dict(updater, Gio=gui, GLib=glib, log=lambda _m: None,
                                update_platform=lambda: ("pacman", "archlinux", "x86_64", "")):
                    updater["run_installer"](window, ["/tmp/wowtype.pkg.tar.zst"])
                self.assertEqual(len(commands), expected_calls)
                self.assertEqual(window.updated, updated)
                self.assertEqual(window.install_failed.called, not updated)
                # 装好了马上问要不要重启输入法
                self.assertEqual(window.ask_restart_after_update.called, updated)


if __name__ == "__main__":
    unittest.main(verbosity=2)
