"""Build the isolated HEVC verifier on Windows with Python >= 3.12 and VS 2022."""

import ctypes as ct
import hashlib
import subprocess
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
THIRD = ROOT / 'third_party'
BUILD = ROOT / 'out' / 'm5-heic'
PREFIX = THIRD / 'heif-verify'
DE265 = 'libde265-1.1.3'
HEIF = 'libheif-1.23.7'
ARCHIVES = {
    DE265: '554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905',
    HEIF: 'f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475',
}


def sha256(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def extract(name):
    archive = THIRD / 'downloads' / (name + '.tar.gz')
    if sha256(archive) != ARCHIVES[name]:
        raise ValueError(f'Unexpected SHA-256 for {archive}')
    sources = THIRD / 'sources'
    source = sources / name
    if not source.exists():
        print(f'Extracting {archive}', flush=True)
        with tarfile.open(archive, 'r:gz') as package:
            if any(Path(m.name).parts[0] != name for m in package):
                raise ValueError(f'Unexpected root in {archive}')
            package.extractall(sources, filter='data')
    if not (source / 'CMakeLists.txt').is_file():
        raise ValueError(f'Incomplete source tree: {source}')
    return source


def cmake(*args):
    subprocess.run(['cmake', *args], cwd=ROOT, check=True)


def build(name, disabled, *options):
    source = extract(name)
    output = BUILD / name
    print(f'Building {name} in {output}', flush=True)
    cmake('-S', source, '-B', output, '-G', 'Visual Studio 17 2022', '-A', 'x64',
          f'-DCMAKE_INSTALL_PREFIX={PREFIX.as_posix()}', '-DBUILD_SHARED_LIBS=ON',
          '-DCMAKE_CXX_FLAGS=/EHsc /utf-8 /MP', '-DCMAKE_C_FLAGS=/utf-8',
          *(f'-D{feature}=OFF' for feature in disabled.split()), *options)
    # Keep MSBuild in-process (worker nodes require named pipes).
    cmake('--build', output, '--config', 'Release', '--parallel', '1')
    cmake('--install', output, '--config', 'Release')


def rebuild():
    # ENABLE_DECODER in libde265 only controls the dec265 CLI.
    build(DE265, '''ENABLE_SDL ENABLE_DECODER ENABLE_ENCODER ENABLE_SHERLOCK265
          ENABLE_INTERNAL_DEVELOPMENT_TOOLS WITH_FUZZERS''')
    build(HEIF, '''ENABLE_PLUGIN_LOADING WITH_LIBDE265_PLUGIN WITH_X265 WITH_KVAZAAR
          WITH_UVG266 WITH_VVDEC WITH_VVENC WITH_X264 WITH_OpenH264_DECODER
          WITH_DAV1D WITH_AOM_DECODER WITH_AOM_ENCODER WITH_SvtEnc WITH_RAV1E
          WITH_JPEG_DECODER WITH_JPEG_ENCODER WITH_OpenJPEG_ENCODER WITH_OpenJPEG_DECODER
          WITH_FFMPEG_DECODER WITH_OPENJPH_ENCODER WITH_UNCOMPRESSED_CODEC WITH_WEBCODECS
          WITH_LIBSHARPYUV WITH_HEADER_COMPRESSION WITH_EXAMPLES WITH_EXAMPLE_HEIF_THUMB
          WITH_EXAMPLE_HEIF_VIEW WITH_GDK_PIXBUF BUILD_TESTING BUILD_DEVELOPMENT_TOOLS
          BUILD_DOCUMENTATION WITH_FUZZERS ENABLE_PARALLEL_TILE_DECODING''',
          '-DWITH_LIBDE265=ON',
          f'-DLIBDE265_LIBRARY:FILEPATH={PREFIX.as_posix()}/lib/de265.lib',
          f'-DLIBDE265_INCLUDE_DIR:PATH={PREFIX.as_posix()}/include')


class HeifError(ct.Structure):
    _fields_ = [('code', ct.c_int), ('subcode', ct.c_int), ('message', ct.c_char_p)]

    def check(self):
        if self.code:
            raise RuntimeError(f'libheif {self.code}/{self.subcode}: {self.message!r}')


def verify():
    directory = PREFIX / 'bin'
    if {p.name for p in directory.iterdir()} != {'libde265.dll', 'heif.dll'}:
        raise RuntimeError(f'Unexpected files in {directory}')
    for filename, symbol, version in [('libde265.dll', 'de265_get_version', '1.1.3'),
                                      ('heif.dll', 'heif_get_version', '1.23.7')]:
        path = directory / filename
        # LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32
        dll = ct.CDLL(str(path), winmode=0x900)
        get_version = getattr(dll, symbol)
        get_version.restype = ct.c_char_p
        if get_version().decode('ascii') != version:
            raise RuntimeError(f'Unexpected version of {path}')
        print(f'{path} {version} SHA256 {sha256(path)}', flush=True)

    ptr, integer = ct.c_void_p, ct.c_int

    def api(name, result, *args):
        func = getattr(dll, 'heif_' + name)
        func.argtypes = args
        func.restype = result
        return func

    api('init', HeifError, ptr)(None).check()
    context = api('context_alloc', ptr)()
    handle, image = ptr(), ptr()
    try:
        if not context:
            raise MemoryError('heif_context_alloc failed')
        decoders = api('get_decoder_descriptors', integer, integer, ct.POINTER(ptr), integer)
        descriptor = ptr()
        if (decoders(0, None, 0) != 1 or decoders(1, ct.byref(descriptor), 1) != 1
                or api('have_encoder_for_format', integer, integer)(1)):
            raise RuntimeError('Expected only an HEVC decoder and no HEVC encoder')
        decoder = api('decoder_descriptor_get_name', ct.c_char_p, ptr)(descriptor)
        print(f'HEVC decoder: {decoder.decode()}', flush=True)
        sample = (THIRD / 'sources' / HEIF / 'examples' / 'example.heic').read_bytes()
        read = api('context_read_from_memory_without_copy', HeifError, ptr, ptr, ct.c_size_t, ptr)
        read(context, sample, len(sample), None).check()
        primary = api('context_get_primary_image_handle', HeifError, ptr, ct.POINTER(ptr))
        primary(context, ct.byref(handle)).check()
        decode = api('decode_image', HeifError, ptr, ct.POINTER(ptr), integer, integer, ptr)
        decode(handle, ct.byref(image), 1, 10, None).check()  # RGB, interleaved RGB8
        width = api('image_get_primary_width', integer, ptr)(image)
        height = api('image_get_primary_height', integer, ptr)(image)
        stride = integer()
        plane = api('image_get_plane_readonly', ptr, ptr, integer, ct.POINTER(integer))
        rgb = plane(image, 10, ct.byref(stride))
        if not rgb or min(width, height) < 1 or stride.value < 3 * width:
            raise RuntimeError('Invalid RGB plane')
        digest = hashlib.sha256()
        for row in range(height):
            digest.update(ct.string_at(rgb + row * stride.value, width * 3))
        print(f'example.heic: {width}x{height} RGB8 SHA256 {digest.hexdigest()}')
    finally:
        if image:
            api('image_release', None, ptr)(image)
        if handle:
            api('image_handle_release', None, ptr)(handle)
        if context:
            api('context_free', None, ptr)(context)
        api('deinit', None)()


if __name__ == '__main__':
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--verify-only', action='store_true', help='skip extraction and build')
    if not parser.parse_args().verify_only:
        rebuild()
    verify()
