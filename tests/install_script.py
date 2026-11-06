"""下载与原子安装回归：真实归档/校验，curl 与 uname 仅使用临时替身。"""
from __future__ import annotations

import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
STUB = r'''#!/usr/bin/env python3
import json, os, pathlib, plistlib, shutil, sys
name = pathlib.Path(sys.argv[0]).name
args = sys.argv[1:]
if name == 'uname':
    print(os.environ.get('TEST_OS', 'Darwin') if args == ['-s'] else os.environ.get('TEST_ARCH', 'arm64'))
    raise SystemExit(0)
if name == 'plutil':
    try:
        data = json.loads(pathlib.Path(args[-1]).read_text())
        value = data[args[args.index('-extract') + 1]]
        assert args[args.index('-extract') + 2] == 'xml1'
        sys.stdout.buffer.write(plistlib.dumps(value))
    except (ValueError, KeyError, TypeError):
        raise SystemExit(1)
    raise SystemExit(0)
url = args[-1]
with open(os.environ['TEST_CALLS'], 'a') as log:
    log.write(json.dumps(args) + '\n')
base = os.environ.get('TEST_BASE', 'https://gitcode.com/pjc/svnui/releases')
assert args[args.index('--proto') + 1] == '=https'
assert args[args.index('--proto-redir') + 1] == '=https'
if url == 'https://api.gitcode.com/api/v5/repos/pjc/svnui/releases/latest?type=latest':
    if os.environ.get('TEST_METADATA_FAIL') == '1':
        raise SystemExit(22)
    metadata = os.environ.get('TEST_GITCODE_LATEST', json.dumps(
        dict(tag_name='0.7.1', release_status='latest', prerelease=False)))
    pathlib.Path(args[args.index('--output') + 1]).write_text(metadata)
    raise SystemExit(0)
assert url.startswith(base + '/')
if url.endswith('/latest'):
    print(os.environ.get('TEST_LATEST', 'https://github.com/jc-p/svnui/releases/tag/0.7.1'), end='')
    raise SystemExit(0)
if os.environ.get('TEST_DOWNLOAD_FAIL') == '1':
    raise SystemExit(22)
source = pathlib.Path(os.environ['TEST_RELEASE']) / url.rsplit('/', 1)[1]
shutil.copyfile(source, args[args.index('--output') + 1])
'''


class Installer(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory(prefix='svnui installer tests ')
        self.root = Path(self.tmp.name)
        self.release = self.root / 'release'
        self.release.mkdir()
        self.bin = self.root / 'user bin'
        self.bin.mkdir()
        self.destination = self.bin / 'svnui'
        self.destination.write_bytes(b'OLD_BINARY')
        self.stubs = self.root / 'stubs'
        self.stubs.mkdir()
        for command in ['curl', 'uname', 'plutil']:
            path = self.stubs / command
            path.write_text(STUB)
            path.chmod(0o755)
        self.env = dict(os.environ, PATH=f'{self.stubs}{os.pathsep}{os.environ["PATH"]}',
                        TEST_RELEASE=str(self.release), TEST_CALLS=str(self.root / 'calls'))
        self.package()

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def package(self, architecture: str = 'aarch64', *, version: str = '0.7.1',
                member: str = 'svnui', link: bool = False,
                release_version: str = '0.7.1', payload: bytes | None = None) -> Path:
        asset = self.release / f'svnui-{release_version}-{architecture}-apple-darwin.tar.gz'
        if payload is None:
            payload = f'#!/bin/sh\necho "svnui {version}"\n'.encode()
        with tarfile.open(asset, 'w:gz') as archive:
            entry = tarfile.TarInfo(member)
            entry.mode = 0o755
            if link:
                entry.type = tarfile.SYMTYPE
                entry.linkname = '/bin/sh'
                archive.addfile(entry)
            else:
                entry.size = len(payload)
                archive.addfile(entry, io.BytesIO(payload))
        digest = hashlib.sha256(asset.read_bytes()).hexdigest()
        (self.release / 'SHA256SUMS').write_text(f'{digest}  {asset.name}\n')
        return asset

    def run_installer(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(['bash', str(ROOT / 'install.sh'), '--bin-dir', str(self.bin), *args],
                              env=self.env, text=True, capture_output=True, timeout=20)

    def assert_preserved(self, result: subprocess.CompletedProcess[str]) -> None:
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.destination.read_bytes(), b'OLD_BINARY')
        self.assertFalse(list(self.bin.glob('.svnui-install.*')))

    def test_explicit_github_latest_installs_and_reports_path_without_editing_shell(self) -> None:
        self.env['TEST_BASE'] = 'https://github.com/jc-p/svnui/releases'
        result = self.run_installer('--source', 'github')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(subprocess.check_output([self.destination, '--version'], text=True).strip(), 'svnui 0.7.1')
        calls = [json.loads(line) for line in (self.root / 'calls').read_text().splitlines()]
        self.assertTrue(any(call[-1].endswith('/latest') for call in calls))
        self.assertIn('export PATH=', result.stdout)
        self.assertFalse(list(self.bin.glob('.svnui-install.*')))

    def test_intel_and_explicit_version_skip_latest_query(self) -> None:
        self.package('x86_64')
        self.env['TEST_ARCH'] = 'x86_64'
        result = self.run_installer('--version', '0.7.1')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        calls = (self.root / 'calls').read_text()
        self.assertNotIn('/latest', calls)
        self.assertIn('x86_64-apple-darwin', calls)
        self.assertIn('https://gitcode.com/pjc/svnui/releases/', calls)
        self.assertNotIn('github.com', calls)

    def test_gitcode_downloads_only_from_domestic_release(self) -> None:
        for architecture in ['aarch64', 'x86_64']:
            with self.subTest(architecture=architecture):
                self.package(architecture)
                self.env['TEST_ARCH'] = 'arm64' if architecture == 'aarch64' else 'x86_64'
                self.env['TEST_BASE'] = 'https://gitcode.com/pjc/svnui/releases'
                result = self.run_installer('--source', 'gitcode', '--version', '0.7.1')
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(subprocess.check_output([self.destination, '--version'], text=True).strip(),
                                 'svnui 0.7.1')
        calls = [json.loads(line) for line in (self.root / 'calls').read_text().splitlines()]
        self.assertEqual(len(calls), 4)
        self.assertTrue(all(call[-1].startswith(self.env['TEST_BASE'] + '/download/0.7.1/')
                            for call in calls))

    def test_gitcode_defaults_to_latest_stable_without_a_version(self) -> None:
        for args in [(), ('--source', 'gitcode'), ('--version', 'latest')]:
            with self.subTest(args=args):
                result = self.run_installer(*args)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(subprocess.check_output([self.destination, '--version'], text=True).strip(),
                                 'svnui 0.7.1')
        calls = [json.loads(line) for line in (self.root / 'calls').read_text().splitlines()]
        self.assertEqual(len(calls), 9)
        self.assertEqual(sum('/releases/latest?type=latest' in call[-1] for call in calls), 3)
        self.assertFalse(any('github.com' in call[-1] for call in calls))

    def test_invalid_latest_metadata_preserves_old_binary(self) -> None:
        for metadata in [
            'not JSON', '[]', '{}',
            json.dumps(dict(tag_name='0.7.1', release_status='latest', prerelease=True)),
            json.dumps(dict(tag_name='0.7.1', release_status='pre', prerelease=False)),
            json.dumps(dict(tag_name='0.7.1-rc.1', release_status='latest', prerelease=False)),
            json.dumps(dict(tag_name='../invalid', release_status='latest', prerelease=False)),
            json.dumps(dict(tag_name=7, release_status='latest', prerelease=False)),
            json.dumps(dict(tag_name='0.7.1', release_status='latest', prerelease='false')),
        ]:
            with self.subTest(metadata=metadata):
                self.env['TEST_GITCODE_LATEST'] = metadata
                self.assert_preserved(self.run_installer())
        calls = [json.loads(line) for line in (self.root / 'calls').read_text().splitlines()]
        self.assertTrue(all('/releases/latest?type=latest' in call[-1] for call in calls))

    def test_latest_query_failure_preserves_old_binary(self) -> None:
        self.env['TEST_METADATA_FAIL'] = '1'
        self.assert_preserved(self.run_installer())

    def test_unknown_source_is_rejected_before_download(self) -> None:
        for args in [('--source', 'unknown'), ('--source',)]:
            with self.subTest(args=args):
                self.assert_preserved(self.run_installer(*args))
        self.assertFalse((self.root / 'calls').exists())

    def test_gitcode_checksum_failure_preserves_old_binary(self) -> None:
        self.env['TEST_BASE'] = 'https://gitcode.com/pjc/svnui/releases'
        sums = self.release / 'SHA256SUMS'
        sums.write_text('0' * 64 + '  ' + sums.read_text().split()[1] + '\n')
        self.assert_preserved(self.run_installer('--source', 'gitcode', '--version', '0.7.1'))

    def test_invalid_platform_architecture_and_version_do_not_write(self) -> None:
        for overrides, args in [({'TEST_OS': 'Linux'}, []), ({'TEST_ARCH': 'riscv64'}, []),
                                ({}, ['--version', '../invalid']), ({}, ['--version'])]:
            with self.subTest(overrides=overrides, args=args):
                before = self.env.copy()
                self.env.update(overrides)
                self.assert_preserved(self.run_installer(*args))
                self.env = before
        self.assertFalse((self.root / 'calls').exists())

    def test_download_failure_and_unexpected_latest_redirect_preserve_old_binary(self) -> None:
        self.env['TEST_DOWNLOAD_FAIL'] = '1'
        self.assert_preserved(self.run_installer('--version', '0.7.1'))
        self.env.pop('TEST_DOWNLOAD_FAIL')
        self.env['TEST_LATEST'] = 'https://example.com/tag/0.7.1'
        self.env['TEST_BASE'] = 'https://github.com/jc-p/svnui/releases'
        self.assert_preserved(self.run_installer('--source', 'github'))

    def test_wrong_missing_and_duplicate_checksums_preserve_old_binary(self) -> None:
        sums = self.release / 'SHA256SUMS'
        original = sums.read_text()
        for checksum in ['0' * 64 + '  ' + original.split()[1] + '\n', '', original * 2]:
            with self.subTest(checksum=checksum):
                sums.write_text(checksum)
                self.assert_preserved(self.run_installer('--version', '0.7.1'))

    def test_archive_traversal_and_symlink_are_rejected(self) -> None:
        self.package(member='../escape')
        self.assert_preserved(self.run_installer('--version', '0.7.1'))
        self.package(link=True)
        self.assert_preserved(self.run_installer('--version', '0.7.1'))

    def test_wrong_binary_version_preserves_old_binary(self) -> None:
        self.package(version='0.7.0')
        self.assert_preserved(self.run_installer('--version', '0.7.1'))

    def test_binary_startup_failure_preserves_old_binary(self) -> None:
        self.package(payload=b'#!/bin/sh\nexit 42\n')
        result = self.run_installer('--version', '0.7.1')
        self.assert_preserved(result)
        self.assertIn('新程序无法运行', result.stderr)

    @unittest.skipUnless(os.environ.get('SVNUI_TEST_BINARY'), '设置 SVNUI_TEST_BINARY 后验证真实 macOS 二进制')
    def test_native_binary_fresh_install_and_upgrade(self) -> None:
        self.assertEqual(sys.platform, 'darwin', '原生安装验证必须在 macOS 运行')
        binary = Path(os.environ['SVNUI_TEST_BINARY']).resolve(strict=True)
        reported = subprocess.check_output([binary, '--version'], text=True, timeout=10).strip()
        match = re.fullmatch(r'svnui ([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.]+)?)', reported)
        self.assertIsNotNone(match, reported)
        assert match is not None
        version = match[1]
        # uname 的替身与真实二进制架构对齐，Rosetta 终端也沿用实际进程架构。
        architecture = subprocess.check_output(['/usr/bin/uname', '-m'], text=True, timeout=10).strip()
        self.env['TEST_ARCH'] = architecture
        target = 'aarch64' if architecture == 'arm64' else architecture
        payload = binary.read_bytes()
        self.package(target, release_version=version, payload=payload)
        for upgrade in [False, True]:
            with self.subTest(upgrade=upgrade):
                if upgrade:
                    self.destination.write_bytes(b'OLD_BINARY')
                else:
                    self.destination.unlink()
                result = self.run_installer('--source', 'gitcode', '--version', version)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(self.destination.read_bytes(), payload)
                installed = subprocess.check_output([self.destination, '--version'], text=True, timeout=10).strip()
                self.assertEqual(installed, reported)
                self.assertFalse(list(self.bin.glob('.svnui-install.*')))


if __name__ == '__main__':
    unittest.main()
