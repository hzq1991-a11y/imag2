"""Windows x64 opt-in smoke test. Downloads the two pinned runtimes via localhost."""
import hashlib
import json
import os
from pathlib import Path
import select
import shutil
import socket
import socketserver
import subprocess
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[1]
ALLOWED = {'github.com:443', 'release-assets.githubusercontent.com:443', 'objects.githubusercontent.com:443'}


class Tunnel(socketserver.StreamRequestHandler):
    def handle(self):
        self.connection.settimeout(15)
        method, host, _ = self.rfile.readline(1024).decode('ascii').split()
        if method != 'CONNECT' or host not in ALLOWED:
            return
        for _ in range(32):
            if self.rfile.readline(4096) == b'\r\n':
                break
        else:
            return
        self.server.contacts.append(host)
        if self.server.reject:
            self.wfile.write(b'HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n')
            return
        with socket.create_connection((host.split(':')[0], 443), timeout=15) as origin:
            self.wfile.write(b'HTTP/1.1 200 Connection established\r\n\r\n')
            while active := select.select([origin, self.connection], [], [], 35)[0]:
                for stream in active:
                    chunk = stream.recv(65536)
                    if not chunk:
                        return
                    (origin if stream is self.connection else self.connection).sendall(chunk)


def main():
    print('Checking GitHub releases via a temporary loopback HTTP proxy', flush=True)
    base = Path(tempfile.mkdtemp(prefix='all-proxy-', dir=ROOT / 'out'))
    exe = base / 'imag2.exe'
    shutil.copyfile(ROOT / 'target/release/imag2.exe', exe)
    env = dict(os.environ, LOCALAPPDATA=str(base / 'local'), PATH=str(Path(os.environ['SystemRoot']) / 'System32'))
    for key in ['IMAG2_VIPS_DLL', 'IMAG2_JXL_DLL', 'VIPSHOME', 'IMAG2_FFMPEG']:
        env.pop(key, None)

    def run(name, *args, expected=0):
        print(name, flush=True)
        output = base / (name + '.json')
        with output.open('xb') as stdout, (base / (name + '.log')).open('xb') as stderr:
            status = subprocess.run([exe, *args], stdout=stdout, stderr=stderr, env=env, timeout=105).returncode
        assert status == expected, (status, output)
        return json.loads(output.read_text(encoding='utf-8'))

    with socketserver.ThreadingTCPServer(('127.0.0.1', 0), Tunnel) as server:
        server.daemon_threads = True
        server.contacts = []
        server.reject = True
        endpoint = f'http://127.0.0.1:{server.server_address[1]}'
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            env['IMAG2_PROXY'] = endpoint
            run('offline-empty', 'deps', '--install', '--offline', expected=1)
            assert not server.contacts
            run('rejected', 'deps', '--install', expected=1)
            assert server.contacts == ['github.com:443'] * 2, server.contacts
            server.contacts.clear()
            server.reject = False
            env['IMAG2_PROXY'] = 'invalid://'
            result = run('installed', 'deps', '--install', '--proxy', endpoint)
            assert not result['message'] and all(i['installed'] for i in result['items'] if i['required'])
            items = {item['name']: item for item in result['items']}
            runtime = Path(result['runtime_dir'])
            vips = runtime / 'libvips-all-8.19.0/vips-dev-8.19/bin'
            assert (vips / 'libvips-42.dll').samefile(items['libvips']['path'])
            assert (runtime / 'libjxl-0.13.0/x64-windows/bin/jxl.dll').samefile(items['libjxl']['path'])
            for name in ('pdfload', 'fwfft', 'jxlload', 'openslideload', 'magickload'):
                assert f'{name}=registered' in items['libvips']['detail'], items['libvips']
            assert server.contacts.count('github.com:443') == 2 and len(server.contacts) >= 4
            print('CONNECT', server.contacts)
            server.contacts.clear()
            run('reuse', 'deps', '--install', '--proxy', endpoint)
            assert not server.contacts
        finally:
            server.shutdown()
    source = ROOT / '5k_jxl/03439_sunsetofthegods_5120x2880.jxl'
    digest = lambda path: hashlib.sha256(path.read_bytes()).hexdigest()
    expected_hash = digest(source)
    images = []
    for folder in ['a', 'b']:
        dst = base / folder / 'photo.jxl'
        dst.parent.mkdir()
        shutil.copyfile(source, dst)
        images.append(dst)
    args = ['run', '--workflow', ROOT / 'examples/web-images.json', *images]
    plan = run('dry', *args, '--dry-run')
    assert not any(Path(j['output']).exists() for j in plan['jobs'])
    for label, suffix in [('first', '_web.jpg'), ('second', '_web_2.jpg')]:
        result = run(label, *args)
        assert result['summary']['succeeded'] == 2
        for src, job in zip(images, result['jobs'], strict=True):
            dst = src.with_name(src.stem + suffix)
            assert dst.samefile(job['output']) and digest(src) == expected_hash
            assert digest(dst) == job['hash']
    result = run('custom', *args, '--output', base / 'custom', '--collision', 'number')
    assert all(Path(j['output']).parent.samefile(base / 'custom') for j in result['jobs'])
    print('PASS', base, digest(images[0].with_name('photo_web.jpg')))


if __name__ == '__main__':
    main()
