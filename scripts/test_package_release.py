"""Exercise packaging in a disposable tree with synthetic x64 binaries."""
import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import package_release as release


class PackageTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.output = self.root / '测试 目录' / 'test.zip'
        pe = b'MZ' + bytes(58) + (64).to_bytes(4, 'little') + b'PE\0\0\x64\x86'
        self.put('Cargo.toml', b'[workspace.package]\nversion="1.0.0"\n')
        self.put('Cargo.lock')
        self.put('COPYING')
        self.put('THIRD_PARTY_NOTICES.md')
        self.put('SOURCE-OFFER.md')
        self.put('docs/LIBVIPS.md')
        self.put('docs/RECOVERY.md')
        self.put('docs/GPU-ALPHA.md')
        self.put('docs/LARGE-IMAGES.md')
        self.put('target/release/imag2.exe', pe + bytes(86) + b'\x03\x00')
        self.put('target/release/imag2-desktop.exe', pe + bytes(86) + b'\x02\x00')
        for name in release.VIPS_CONFIG:
            self.put(f'{release.VIPS}/{name}')
        for directory, names in release.RUNTIMES.items():
            for name in names.split():
                self.put(f'{directory}/bin/{name}.dll', pe)
        lock = json.loads((release.ROOT / release.LOCK).read_text(encoding='utf-8'))
        for item in lock['dependencies']:
            if item['name'] in ('libheif-verify', 'libde265', 'jpegli'):
                item['binary']['sha256'] = hashlib.sha256(pe).hexdigest()
        self.put(release.LOCK, json.dumps(lock).encode('utf-8'))
        self.put(f'{release.VIPS}/versions.json')
        self.put(f'{release.VIPS}/LICENSE')
        self.put('third_party/libvpl/LICENSE')
        for name in release.JXL_LICENSES.split():
            self.put(f'{release.JXL}/licenses/LICENSE.{name}')
        for name in release.JPEGLI_LICENSES:
            self.put(f'{release.JPEGLI}/{name}')
        for name in release.SOURCE_NOTICES:
            self.put(f'third_party/sources/{name}')
        for name in release.NV_HEADERS:
            self.put(f'third_party/nv-codec-headers/include/ffnvcodec/{name}',
                     b'/* Permission is hereby granted */\n#define OMIT')
        for name in release.EXAMPLES.split():
            self.put(f'examples/{name}.json')

    def put(self, relative, data=b'fixture'):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    def test_portable_layout_and_digest(self):
        for name in ('examples/private.json', '5k_jxl/photo.jxl', 'target/release/tool.exe',
                     f'{release.JXL}/bin/tool.dll', f'{release.VIPS}/bin/vips.exe',
                     'third_party/sources/private.c', 'third_party/old/jxl.dll'):
            self.put(name)
        path, digest = release.package(self.root, self.output)
        self.assertEqual(path, self.output)
        self.assertEqual(digest, hashlib.sha256(path.read_bytes()).hexdigest())
        with zipfile.ZipFile(path) as archive:
            self.assertIsNone(archive.testzip())
            self.assertEqual(len(archive.namelist()), len(set(archive.namelist())))
            self.assertFalse(any('private' in n or 'tool.' in n or '/sources/' in n
                                 for n in archive.namelist()))
            self.assertEqual(sum(n.endswith('.dll') for n in archive.namelist()), 73)
            self.assertNotIn(f'{release.VIPS}/bin/libvips-cpp-42.dll', archive.namelist())
            self.assertEqual({Path(n).stem for n in archive.namelist() if n.startswith(f'{release.JXL}/bin/')},
                             {'brotlicommon', 'brotlidec', 'brotlienc', 'jxl', 'jxl_cms', 'jxl_threads'})
            for module in ('jxl', 'magick', 'openslide', 'poppler'):
                self.assertIn(f'{release.VIPS}/bin/vips-modules-8.19/vips-{module}.dll', archive.namelist())
            self.assertIn(f'{release.VIPS}/bin/libjxl.dll', archive.namelist())
            self.assertIn(f'{release.JXL}/bin/jxl.dll', archive.namelist())
            self.assertIn(f'{release.JPEGLI}/bin/jpegli.dll', archive.namelist())
            self.assertIn(f'{release.VIPS}/etc/ImageMagick-7/policy.xml', archive.namelist())
            self.assertEqual({n for n in archive.namelist() if n.startswith('examples/')},
                             {f'examples/{name}.json' for name in release.EXAMPLES.split()})
            self.assertIn('imag2-desktop.exe', archive.namelist())
            self.assertIn('imag2.exe', archive.namelist())
            self.assertIn('docs/RECOVERY.md', archive.namelist())
            self.assertIn('docs/LARGE-IMAGES.md', archive.namelist())
            self.assertIn('resume batch.jsonl', archive.read('README.txt').decode('utf-8-sig'))
            self.assertIn('v44', archive.read('README.txt').decode('utf-8-sig'))
            self.assertIn('third_party/heif-verify/bin/libde265.dll', archive.namelist())
            self.assertNotIn(b'#define', archive.read('licenses/nv-codec-headers.txt'))
            self.assertIn('GPL-3.0-or-later', archive.read('README.txt').decode('utf-8-sig'))
            self.assertIn('COPYING', archive.namelist())
            self.assertIn('THIRD_PARTY_NOTICES.md', archive.namelist())
            self.assertIn('SOURCE-OFFER.md', archive.namelist())

    def test_existing_default_output_untouched(self):
        path, _ = release.package(self.root)
        self.assertEqual(path, self.root / 'out/imag2-1.0.0-windows-x64-test.zip')
        original = path.read_bytes()
        with self.assertRaises(FileExistsError):
            release.package(self.root)
        self.assertEqual(path.read_bytes(), original)

    def test_release_label_and_alpha_documentation(self):
        path, _ = release.package(self.root, self.output, 'v32')
        with zipfile.ZipFile(path) as archive:
            self.assertTrue(archive.read('README.txt').decode('utf-8-sig').startswith('imag2 v32'))
            self.assertIn('docs/GPU-ALPHA.md', archive.namelist())

    def test_bad_input_never_produces_zip(self):
        for name, data in [('target/release/imag2.exe', b'wrong architecture'),
                           (f'{release.VIPS}/bin/vips-modules-8.19/vips-poppler.dll', None),
                           (f'{release.VIPS}/bin/libfftw3-3.dll', None),
                           ('third_party/heif-verify/bin/heif.dll', b''),
                           (f'{release.JXL}/bin/brotlicommon.dll', None)]:
            with self.subTest(name=name):
                path = self.root / name
                original = path.read_bytes()
                if data is None:
                    path.unlink()
                else:
                    self.put(name, data or original + b'wrong digest')
                with self.assertRaisesRegex(ValueError, path.name):
                    release.package(self.root, self.output)
                self.assertFalse(self.output.exists())
                self.put(name, original)

    def test_write_error_removes_partial_zip(self):
        with patch.object(zipfile.ZipFile, 'write', side_effect=OSError('write error')):
            with self.assertRaisesRegex(OSError, 'write error'):
                release.package(self.root, self.output)
        self.assertFalse(self.output.exists())


if __name__ == '__main__':
    unittest.main()
