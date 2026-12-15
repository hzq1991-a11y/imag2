"""Cross-check imag2 DNG exports with tifffile and imagecodecs. Trusted test files only."""
import argparse
import hashlib
import json
import sys
from pathlib import Path


def pages_of(tiff):
    pages = list(tiff.pages)
    for page in pages:
        if page.subifds:
            pages.extend(page.pages)
    return pages


def raw_page(tiff):
    raw, = [page for page in pages_of(tiff) if page.photometric == 34892 and page.subfiletype == 0]
    return raw


def block(tiff, offset, length):
    tiff.filehandle.seek(offset)
    data = tiff.filehandle.read(length)
    if len(data) != length:
        raise ValueError('short TIFF read')
    return data


def check_tags(src, dst, x, y, primary, root):
    # Compare uninterpreted payloads too (e.g. XMP, Adobe private data, opcodes).
    # Offsets move. Check their targets separately instead of comparing addresses.
    skip = {273, 279, 324, 325, 330, 34665, 34853}
    if root:
        skip.update((50706, 50707))
    if primary:
        skip.update((259, 278, 339))
    if root:
        skip.update((50972, 51111))
        for code in (50972, 51111):
            if (code in x.tags) != (code in y.tags):
                raise ValueError(f'RAW digest {code} presence changed')
    if len(x.subifds or ()) != len(y.subifds or ()):
        raise ValueError('SubIFD count changed')
    for code in (set(x.tags.keys()) | set(y.tags.keys())) - skip:
        a, b = x.tags.get(code), y.tags.get(code)
        if (a is None or b is None or (a.dtype, a.count) != (b.dtype, b.count)
                or block(src, a.valueoffset, a.valuebytecount)
                != block(dst, b.valueoffset, b.valuebytecount)):
            raise ValueError(f'metadata tag {code} differs in IFD {x.offset}')


def check_auxiliary(src, dst, raw):
    if src.byteorder != dst.byteorder:
        raise ValueError('TIFF byte order changed')
    previews = 0
    for x, y in zip(pages_of(src), pages_of(dst), strict=True):
        primary = x.offset == raw.offset
        check_tags(src, dst, x, y, primary, x.offset == src.pages[0].offset)
        if primary:
            continue
        if x.shape != y.shape or x.databytecounts != y.databytecounts:
            raise ValueError('auxiliary image layout changed')
        for a, b, size in zip(x.dataoffsets, y.dataoffsets, x.databytecounts, strict=True):
            if block(src, a, size) != block(dst, b, size):
                raise ValueError('auxiliary image payload changed')
        previews += 1
    x, y = src.pages[0].tags, dst.pages[0].tags
    for tag in (34665, 34853):
        if tag not in x and tag not in y:
            continue
        left, right = dict(x[tag].value), dict(y[tag].value)
        if 'InteroperabilityTag' in left:
            # The Sigma fixture's interoperability directory has two inline fields.
            a, b = left.pop('InteroperabilityTag'), right.pop('InteroperabilityTag')
            data = block(src, a, 30)
            if data[:2] != b'\x02\0' or data != block(dst, b, 30):
                raise ValueError('interoperability directory differs')
        if left != right:
            raise ValueError(f'metadata tag {tag} differs')
    profiles = 0
    if 50933 in x or 50933 in y:
        if x[50933].value != y[50933].value:
            raise ValueError('camera profiles moved')
        for offset in x[50933].value:
            if block(src, offset, 2490) != block(dst, offset, 2490):
                raise ValueError('Sigma camera profile differs')
            profiles += 1
    return dict(auxiliary_images=previews, sigma_profiles=profiles, metadata_equal=True)


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def compressed_digest(tiff, raw):
    # The compressed-image digest is MD5 of the concatenated binary
    # block MD5s in logical order, including any encoded edge padding.
    tags = [tiff.pages[0].tags[code] for code in (50972, 51111) if code in tiff.pages[0].tags]
    if not tags:
        return None
    md5 = hashlib.md5()
    for offset, size in zip(raw.dataoffsets, raw.databytecounts, strict=True):
        md5.update(hashlib.md5(block(tiff, offset, size)).digest())
    if any(tag.value != md5.digest() for tag in tags):
        raise ValueError(f'compressed RAW digest mismatch in {tiff.filename}')
    return md5.hexdigest()


def jpeg_blocks(tiff, page):
    height, width, _ = page.shape
    rows, cols = ((page.tilelength, page.tilewidth) if page.is_tiled
                  else (page.rowsperstrip, width))
    offsets = iter(zip(page.dataoffsets, page.databytecounts, strict=True))
    for y in range(0, height, rows):
        for x in range(0, width, cols):
            h, w = min(rows, height - y), min(cols, width - x)
            shape = (rows if page.is_tiled else h, cols, 3)
            item = next(offsets, None)
            if item is None:
                raise ValueError('missing RAW block')
            yield shape, h, w, block(tiff, *item)
    if next(offsets, None) is not None:
        raise ValueError('unexpected extra RAW block')


def compare_jpeg(src, dst, raw, packed):
    if raw.is_tiled != packed.is_tiled or raw.rowsperstrip != packed.rowsperstrip:
        raise ValueError('JPEG block layout changed')
    lossless = raw.compression == 7
    samples = padding = different = maximum = total = 0
    pairs = zip(jpeg_blocks(src, raw), jpeg_blocks(dst, packed), strict=True)
    for i, ((shape, h, w, jpeg), (out_shape, oh, ow, jxl)) in enumerate(pairs):
        if (shape, h, w) != (out_shape, oh, ow):
            raise ValueError(f'RAW block {i} dimensions changed')
        if lossless:
            a = imagecodecs.ljpeg_decode(jpeg)
            other = imagecodecs.jpegsof3_decode(jpeg)
            if not np.array_equal(a, other):
                raise ValueError(f'SOF3 decoders disagree in block {i}')
            # DNG may group the same interleaved samples into JPEG frames
            # with a different component count or lower coding precision.
            a = a.reshape(shape).astype(raw.dtype, casting='safe', copy=False)
        else:
            # libjxl's JPEG reconstruction API returns the original bitstream.
            # This is the strict check, independent of IDCT and RGB rounding.
            if imagecodecs.jpegxl_decode_jpeg(jxl, numthreads=1) != jpeg:
                raise ValueError(f'reconstructed JPEG differs in block {i}')
            a = imagecodecs.jpeg_decode(jpeg)
        b = imagecodecs.jpegxl_decode(jxl, numthreads=1)
        if a.shape != shape or b.shape != shape or a.dtype != raw.dtype or b.dtype != a.dtype:
            raise ValueError(f'unexpected decoded shape or dtype in block {i}')
        samples += h * w * 3
        padding += a.size - h * w * 3
        if lossless:
            if not np.array_equal(a, b):
                raise ValueError(f'RAW samples differ in block {i}')
        else:
            delta = np.abs(a[:h, :w].astype(np.int16) - b[:h, :w])
            different += int(np.count_nonzero(delta))
            maximum = max(maximum, int(delta.max()))
            total += int(delta.sum())
    result = dict(padding_samples=padding)
    if lossless:
        result.update(equal_samples=samples, sof3_decoders=['ljpeg', 'jpegsof3'])
    else:
        result.update(reconstructed_jpeg_blocks=len(raw.dataoffsets),
                      reconstructed_jpeg_bytes=sum(raw.databytecounts),
                      direct_rgb=dict(samples=samples, different_samples=different,
                                      max_abs_error=maximum, mean_abs_error=total / samples))
    return result


def compare(job):
    source, output = Path(job['source']), Path(job['output'])
    if digest(source) != job['source_hash'] or digest(output) != job['hash']:
        raise ValueError('files changed since export')
    with tf.TiffFile(source) as src, tf.TiffFile(output) as dst:
        raw, packed = raw_page(src), raw_page(dst)
        if raw.compression not in (1, 7, 34892) or packed.compression != 52546:
            raise ValueError('unexpected compression')
        if (raw.shape != packed.shape or raw.dtype != packed.dtype
                or raw.sampleformat != packed.sampleformat or raw.samplesperpixel != 3):
            raise ValueError('unexpected RAW sample layout')
        if any(dst.pages[0].tags[tag].value != bytes([1, 7, 0, 0]) for tag in (50706, 50707)):
            raise ValueError('unexpected DNG version')
        if raw.compression == 1:
            a, b = raw.asarray(), packed.asarray()
            if a.dtype != b.dtype or not np.array_equal(a, b):
                raise ValueError(f'RAW samples differ in {output.name}')
            checks = dict(equal_samples=int(a.size))
        else:
            checks = compare_jpeg(src, dst, raw, packed)
        after = compressed_digest(dst, packed)
        if after is not None:
            checks['output_compressed_digest'] = after
            if raw.compression == 34892:
                checks['source_compressed_digest'] = compressed_digest(src, raw)
        checks['tiles' if packed.is_tiled else 'strips'] = len(packed.dataoffsets)
        return dict(name=source.name, shape=list(raw.shape), dtype=str(raw.dtype),
                    source_compression=int(raw.compression), source_bytes=source.stat().st_size,
                    output_bytes=output.stat().st_size, **checks, **check_auxiliary(src, dst, raw))


def noise(source, target):
    # Add repeatable low-bit noise only to the synthetic little-endian ramp.
    data = bytearray(source.read_bytes())
    rng = np.random.default_rng(52546)
    with tf.TiffFile(source) as tiff:
        page = raw_page(tiff)
        if (tiff.byteorder != '<' or page.shape != (1536, 2048, 3) or page.compression != 1
                or page.bitspersample != 16 or tiff.pages[0].tags[50708].value != 'imag2 synthetic RGB'):
            raise ValueError('need the synthetic smooth16-le fixture')
        for offset, length in zip(page.dataoffsets, page.databytecounts, strict=True):
            samples = np.frombuffer(data, '<u2', length // 2, offset)
            samples ^= rng.integers(0, 256, size=samples.shape, dtype=np.uint16)
    target.parent.mkdir(parents=True, exist_ok=True)
    with target.open('xb') as stream:
        stream.write(data)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('inputs', nargs='+', type=Path)
    parser.add_argument('--tools', type=Path)
    parser.add_argument('--noise', type=Path, help='make a noisy fixture instead of reading reports')
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    if args.tools:
        sys.path.insert(0, str(args.tools.resolve()))
    import imagecodecs
    import numpy as np
    import tifffile as tf
    if args.noise:
        noise(args.inputs[0], args.noise)
    else:
        results = []
        for path in args.inputs:
            jobs = json.loads(path.read_text(encoding='utf-8'))['jobs']
            if not jobs or any(j['state'] != 'succeeded' for j in jobs):
                raise ValueError('expected a successful compression report')
            results.extend(compare(job) for job in jobs)
        summary = dict(tifffile=tf.__version__, imagecodecs=imagecodecs.__version__,
                       jpegxl=imagecodecs.jpegxl_version(), verified=results)
        text = json.dumps(summary, indent=2)
        print(text)
        if args.output:
            with args.output.open('x', encoding='utf-8') as report:
                report.write(text + '\n')
