# ./python-package/tests/test_installer.py
"""Unit tests for release URL resolution and install-command planning."""

from __future__ import annotations

import hashlib
import json
import os
import tarfile
import tempfile
import unittest
from unittest import mock
from pathlib import Path

from enchi_bootstrap.bundle import BundleManifest
from enchi_bootstrap.installer import (
    InstallRequest,
    build_self_install_command,
    default_cache_dir,
    plan_install,
    resolve_bundle_path,
    resolve_release_urls,
)
from enchi_bootstrap.platforms import PlatformTarget, normalize_operating_system


class InstallerTests(unittest.TestCase):
    """Covers command planning without invoking PowerShell."""

    def test_platform_targets_choose_expected_bundle_extensions(self) -> None:
        self.assertEqual(
            PlatformTarget("windows", "x64").bundle_file_name,
            "enchi-windows-x64.zip",
        )
        self.assertEqual(
            PlatformTarget("linux", "x64").bundle_file_name,
            "enchi-linux-x64.tar.gz",
        )
        self.assertEqual(
            PlatformTarget("android", "arm64").bundle_file_name,
            "enchi-android-arm64.tar.gz",
        )

    def test_normalize_operating_system_detects_termux_as_android(self) -> None:
        with mock.patch.dict(
            "os.environ",
            {"TERMUX_VERSION": "0.118.0", "PREFIX": "/data/data/com.termux/files/usr"},
            clear=False,
        ):
            self.assertEqual(normalize_operating_system("linux"), "android")

    def test_resolve_release_urls_uses_inferred_bundle_name(self) -> None:
        bundle_url, checksum_url = resolve_release_urls(
            PlatformTarget("windows", "x64"),
            "https://example.com/releases/download/v0.1.0",
        )
        self.assertEqual(
            bundle_url,
            "https://example.com/releases/download/v0.1.0/enchi-windows-x64.zip",
        )
        self.assertEqual(
            checksum_url,
            "https://example.com/releases/download/v0.1.0/enchi-windows-x64.zip.sha256",
        )

    def test_build_self_install_command_runs_the_bundled_binary(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            extracted_dir = Path(temp_dir)
            executable = extracted_dir / "enchi"
            executable.write_text("binary", encoding="utf-8")
            manifest = BundleManifest(
                bundle_name="enchi-linux-x64",
                bundle_version="0.8.0",
                platform="linux",
                architecture="x64",
                executable="enchi",
            )
            command = build_self_install_command(
                extracted_dir,
                InstallRequest(
                    install_root=Path(temp_dir) / "portable",
                    shell="zsh",
                    add_to_user_path=False,
                    update_powershell_profile=False,
                    refresh_shims=True,
                    force=True,
                ),
                manifest,
            )
            self.assertEqual(command[0], str(executable))
            self.assertEqual(command[1], "self-install")
            self.assertEqual(command[command.index("--source-dir") + 1], str(extracted_dir))
            self.assertEqual(command[command.index("--shell") + 1], "zsh")
            self.assertEqual(command[command.index("--add-to-user-path") + 1], "false")
            self.assertEqual(command[command.index("--refresh-shims") + 1], "true")
            self.assertIn("--force", command)
            self.assertIn("--install-root", command)

    def test_resolve_bundle_path_uses_environment_release_base_url(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            bundle_path = Path(temp_dir) / "dist" / "enchi-windows-x64.zip"
            bundle_path.parent.mkdir(parents=True, exist_ok=True)
            bundle_path.write_bytes(b"placeholder")

            def fake_download(_: str, destination: Path) -> Path:
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_bytes(b"bundle")
                return destination

            with mock.patch.dict(
                "os.environ",
                {"ENCHI_BOOTSTRAP_RELEASE_BASE_URL": "https://example.invalid/releases/v0.1.0"},
                clear=False,
            ), mock.patch(
                "enchi_bootstrap.installer.download_file",
                side_effect=fake_download,
            ):
                resolved_bundle_path, checksum_url, bundle_source = resolve_bundle_path(
                    InstallRequest(cache_dir=Path(temp_dir) / "cache"),
                    PlatformTarget("windows", "x64"),
                )

            self.assertEqual(resolved_bundle_path.name, "enchi-windows-x64.zip")
            self.assertTrue(checksum_url.endswith(".zip.sha256"))
            self.assertIn("release base url", bundle_source)

    def test_default_cache_dir_is_named_enchi(self) -> None:
        self.assertEqual(default_cache_dir().parts[-1] in {"enchi", "cache"}, True)
        self.assertIn("enchi", default_cache_dir().parts)

    def test_github_resolution_prefers_the_enchi_asset(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            calls: list[str] = []

            def fake_resolve(repo: str, name: str, tag: object = None) -> tuple[str, str, str]:
                calls.append(name)
                return f"https://example.invalid/{name}", f"https://example.invalid/{name}.sha256", "v0.8.0"

            def fake_download(_: str, destination: Path) -> Path:
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_bytes(b"bundle")
                return destination

            with mock.patch(
                "enchi_bootstrap.installer.resolve_release_asset_urls", side_effect=fake_resolve
            ), mock.patch("enchi_bootstrap.installer.download_file", side_effect=fake_download):
                path, checksum_url, source = resolve_bundle_path(
                    InstallRequest(github_repo="o/r", cache_dir=Path(temp_dir) / "cache"),
                    PlatformTarget("macos", "arm64"),
                )
            self.assertEqual(calls, ["enchi-macos-arm64.tar.gz"])
            self.assertEqual(path.name, "enchi-macos-arm64.tar.gz")
            self.assertIn("github release o/r@v0.8.0", source)
            self.assertTrue(checksum_url.endswith(".tar.gz.sha256"))

    def test_resolve_release_urls_supports_linux_bundle_names(self) -> None:
        bundle_url, checksum_url = resolve_release_urls(
            PlatformTarget("linux", "x64"),
            "https://example.com/releases/download/v0.1.0",
        )
        self.assertEqual(
            bundle_url,
            "https://example.com/releases/download/v0.1.0/enchi-linux-x64.tar.gz",
        )
        self.assertEqual(
            checksum_url,
            "https://example.com/releases/download/v0.1.0/enchi-linux-x64.tar.gz.sha256",
        )
    def test_plan_install_runs_self_install_from_the_bundle(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            temp_root = Path(temp_dir)
            bundle_path = temp_root / "enchi-linux-x64.tar.gz"
            manifest_path = temp_root / "bundle-manifest.json"
            executable_path = temp_root / "enchi"
            manifest = {
                "bundle_name": "enchi-linux-x64",
                "bundle_version": "1.0.0",
                "platform": "linux",
                "architecture": "x64",
                "executable": "enchi",
            }
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            executable_path.write_text("binary", encoding="utf-8")
            with tarfile.open(bundle_path, "w:gz") as archive:
                archive.add(manifest_path, arcname="bundle-manifest.json")
                archive.add(executable_path, arcname="enchi")

            request = InstallRequest(
                bundle_path=bundle_path,
                checksum=hashlib.sha256(bundle_path.read_bytes()).hexdigest(),
                cache_dir=temp_root / "cache",
            )
            with mock.patch(
                "enchi_bootstrap.installer.current_target",
                return_value=PlatformTarget("linux", "x64"),
            ):
                plan = plan_install(request)

            self.assertEqual(plan.install_command[1], "self-install")


if __name__ == "__main__":
    unittest.main()
