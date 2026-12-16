"""Isolated NVENC HEVC alpha-item compatibility experiment; no product support claim."""
from pathlib import Path
import argparse
import ctypes as C
import hashlib
import json
import re
import struct
import zlib

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / 'out/v29-heic-alpha-experiment'
W, H = 512, 320

def box(tag, data):
    return struct.pack('>I4s', len(data) + 8, tag) + data

def full(tag, data, version=0, flags=0):
    return box(tag, bytes([version]) + flags.to_bytes(3, 'big') + data)

def boxes(data):
    pos = 0
    while pos < len(data):
        size, tag = struct.unpack_from('>I4s', data, pos)
        assert size >= 8 and pos + size <= len(data)
        yield tag, data[pos + 8:pos + size]
        pos += size
    assert pos == len(data)

def one(data, tag):
    found = [body for kind, body in boxes(data) if kind == tag]
    assert len(found) == 1, tag
    return found[0]

class Bits:
    def __init__(self, data):
        self.data, self.pos = data, 0
    def get(self, n):
        assert self.pos + n <= len(self.data) * 8
        value = 0
        for _ in range(n):
            value = value * 2 + ((self.data[self.pos // 8] >> (7 - self.pos % 8)) & 1)
            self.pos += 1
        return value
    def ue(self):
        zeros = 0
        while not self.get(1):
            zeros += 1
            assert zeros < 32
        return (1 << zeros) - 1 + self.get(zeros)

def sps_fields(nal):
    rbsp = re.sub(b'\x00\x00\x03', b'\x00\x00', nal[2:])
    bits = Bits(rbsp)
    bits.get(4)
    sublayers, nested = bits.get(3), bits.get(1)
    profile = bits.get(8)
    compat = bits.get(32)
    constraints = bits.get(48)
    level = bits.get(8)
    present = [(bits.get(1), bits.get(1)) for _ in range(sublayers)]
    if sublayers:
        bits.get((8 - sublayers) * 2)
    for p, l in present:
        if p: bits.get(88)
        if l: bits.get(8)
    sps_id, chroma = bits.ue(), bits.ue()
    if chroma == 3: bits.get(1)
    width, height = bits.ue(), bits.ue()
    crop = [bits.ue() for _ in range(4)] if bits.get(1) else [0]*4
    luma, chroma_depth = bits.ue() + 8, bits.ue() + 8
    return dict(profile=profile, compatibility=compat, constraints=constraints, level=level,
                temporal_layers=sublayers+1, temporal_nested=nested, sps_id=sps_id,
                chroma_format_idc=chroma, coded_width=width, coded_height=height,
                conformance_window=crop, luma_bits=luma, chroma_bits=chroma_depth)

def hvcc(template, nals, depth):
    params = {kind: [n for n in nals if (n[0] >> 1) & 63 == kind] for kind in (32,33,34)}
    assert all(len(v) == 1 for v in params.values())
    f = sps_fields(params[33][0])
    assert f['chroma_format_idc'] == 1 and f['luma_bits'] == f['chroma_bits'] == depth
    assert (f['coded_width'],f['coded_height']) == (W,H)
    assert f['conformance_window'] == [0]*4
    assert template[0] == 1 and len(template) >= 23
    scalar = bytearray(template[:23])
    scalar[1] = f['profile']
    scalar[2:6] = f['compatibility'].to_bytes(4,'big')
    scalar[6:12] = f['constraints'].to_bytes(6,'big')
    scalar[12] = f['level']
    # No tiles/WPP restriction, no fixed average frame-rate. Four-byte NAL lengths.
    scalar[13:17] = b'\xf0\x00\xfc' + bytes([0xfc | f['chroma_format_idc']])
    scalar[17:19] = bytes([0xf8 | (depth-8)]) * 2
    scalar[19:21] = b'\x00\x00'
    scalar[21] = (f['temporal_layers'] << 3) | (f['temporal_nested'] << 2) | 3
    scalar[22] = 3
    differences = {str(i): {'template':template[i], 'derived':scalar[i]} for i in range(23) if template[i] != scalar[i]}
    arrays = b''.join(bytes([0x80 | k]) + struct.pack('>H',len(v)) + b''.join(struct.pack('>H',len(n))+n for n in v) for k,v in params.items())
    return bytes(scalar) + arrays, f, differences

def make(depth):
    source = ROOT / f'out/v29-alpha-probe-verified/nvidia-heic-{depth}/encoded/alpha-grayscale-proxy_encoded.heic'
    original = source.read_bytes()
    props = one(one(one(original,b'meta')[4:],b'iprp'),b'ipco')
    template = one(props,b'hvcC')
    primary = one(original,b'mdat')
    raw_path = ROOT / f'out/v29-alpha-raw/nv-{depth}.hevc'
    raw = raw_path.read_bytes()
    chunks = re.split(b'\x00\x00\x00\x01|\x00\x00\x01',raw)
    assert not chunks[0]
    nals = [n.rstrip(b'\x00') for n in chunks[1:] if n]
    config, fields, differences = hvcc(template,nals,depth)
    payload_nals = [n for n in nals if (n[0] >> 1) & 63 not in (32,33,34)]
    assert any((n[0] >> 1) & 63 in (19,20) for n in payload_nals)
    alpha = b''.join(struct.pack('>I',len(n))+n for n in payload_nals)
    # Keep original primary properties, assign explicit auxiliary properties.
    orig_props = list(boxes(props))
    assert [t for t,b in orig_props] == [b'ispe',b'pixi',b'hvcC',b'colr']
    assert one(props,b'ispe') == b'\x00'*4 + struct.pack('>II',W,H)
    auxprops = full(b'ispe',struct.pack('>II',W,H)) + full(b'pixi',bytes([3,depth,depth,depth])) + box(b'hvcC',config)
    auxprops += full(b'auxC',b'urn:mpeg:hevc:2015:auxid:1\x00')
    # Full-range nclx on the auxiliary agrees with the existing raw stream VUI.
    auxprops += box(b'colr',b'nclx'+struct.pack('>HHHB',1,13,1,128))
    ipma = full(b'ipma',struct.pack('>IHB',2,1,4)+bytes([1,2,0x83,4])+struct.pack('>HB',2,5)+bytes([5,6,0x87,0x88,9]))
    iprp = box(b'iprp',box(b'ipco',props+auxprops)+ipma)
    iinf = full(b'iinf',struct.pack('>H',2)+b''.join(full(b'infe',struct.pack('>HH',i,0)+b'hvc1\x00',2,1 if i==2 else 0) for i in (1,2)))
    iref = full(b'iref',box(b'auxl',struct.pack('>HHH',2,1,1)))
    ftyp = box(b'ftyp',one(original,b'ftyp'))
    hdlr = full(b'hdlr',b'\x00'*4+b'pict'+b'\x00'*13)
    def meta(offset):
        iloc = full(b'iloc',b'\x44\x00'+struct.pack('>H',2)+b''.join(struct.pack('>HHHII',i,0,1,off,len(data)) for i,off,data in ((1,offset,primary),(2,offset+len(primary),alpha))))
        return full(b'meta',hdlr+full(b'pitm',struct.pack('>H',1))+iloc+iinf+iref+iprp)
    offset = len(ftyp)+len(meta(0))+8
    packed = ftyp+meta(offset)+box(b'mdat',primary+alpha)
    path = OUT / f'alpha-aux-{depth}.heic'
    path.write_bytes(packed)
    return path, dict(depth=depth, heic_bytes=len(packed), heic_sha256=hashlib.sha256(packed).hexdigest(),
                     raw_sha256=hashlib.sha256(raw).hexdigest(), sps=fields,
                     template_scalar_differences=differences, aux_pixi=[depth]*3,
                     nal_types=[(n[0]>>1)&63 for n in nals], auxl={'from':2,'to':1},
                     auxC='urn:mpeg:hevc:2015:auxid:1', extents=[{'item':1,'offset':offset,'length':len(primary)}, {'item':2,'offset':offset+len(primary),'length':len(alpha)}])

class Error(C.Structure):
    _fields_=[('code',C.c_int),('subcode',C.c_int),('message',C.c_char_p)]
    def check(self):
        if self.code: raise RuntimeError(f'libheif {self.code}.{self.subcode}: {self.message!r}')
class Options(C.Structure):
    _fields_=[('version',C.c_uint8),('ignore',C.c_uint8),('progress',C.c_void_p*4),('convert',C.c_uint8),('strict',C.c_uint8),('decoder',C.c_char_p)]

class Heif:
    def __init__(self):
        self.lib=C.CDLL(str(ROOT/'third_party/heif-verify/bin/heif.dll'),winmode=0x1100)
        P=C.c_void_p; I=C.c_int
        defs={'context_alloc':(P,[]),'context_free':(None,[P]),'context_read_from_memory_without_copy':(Error,[P,P,C.c_size_t,P]),
              'context_get_primary_image_handle':(Error,[P,C.POINTER(P)]),'context_get_image_handle':(Error,[P,C.c_uint32,C.POINTER(P)]),
              'image_handle_release':(None,[P]),'image_handle_has_alpha_channel':(I,[P]),'image_handle_get_luma_bits_per_pixel':(I,[P]),
              'decoding_options_alloc':(P,[]),'decoding_options_free':(None,[P]),'decode_image':(Error,[P,C.POINTER(P),I,I,P]),
              'image_release':(None,[P]),'image_get_plane_readonly2':(P,[P,I,C.POINTER(C.c_size_t)]),
              'image_get_width':(I,[P,I]),'image_get_height':(I,[P,I]),'image_get_bits_per_pixel':(I,[P,I]),
              'image_get_bits_per_pixel_range':(I,[P,I]),'image_get_decoding_warnings':(I,[P,I,P,I]),'get_version':(C.c_char_p,[])}
        for name,(rest,args) in defs.items():
            fn=getattr(self.lib,'heif_'+name); fn.restype=rest; fn.argtypes=args; setattr(self,name,fn)
    def decode(self,path,rgba=False,aux=False):
        ctx=self.context_alloc(); handle=C.c_void_p(); image=C.c_void_p(); opts=None
        assert ctx
        data=C.create_string_buffer(path.read_bytes())
        try:
            self.context_read_from_memory_without_copy(ctx,data,len(data)-1,None).check()
            if aux: self.context_get_image_handle(ctx,2,C.byref(handle)).check()
            else: self.context_get_primary_image_handle(ctx,C.byref(handle)).check()
            has_alpha=bool(self.image_handle_has_alpha_channel(handle))
            opts=self.decoding_options_alloc(); assert opts
            option=C.cast(opts,C.POINTER(Options)).contents
            assert option.version>=4
            option.strict=1; option.decoder=b'libde265'
            self.decode_image(handle,C.byref(image),1 if rgba else 99,11 if rgba else 99,opts).check()
            channel=10 if rgba else 0 if aux else 6
            width=self.image_get_width(image,channel); height=self.image_get_height(image,channel)
            storage=self.image_get_bits_per_pixel(image,channel); depth=self.image_get_bits_per_pixel_range(image,channel)
            assert (width,height)==(W,H), (width,height,channel)
            assert storage in ((32,) if rgba else (8,16))
            stride=C.c_size_t(); pointer=self.image_get_plane_readonly2(image,channel,C.byref(stride))
            rowbytes=width*storage//8
            assert pointer and stride.value>=rowbytes
            pixels=b''.join(C.string_at(pointer+y*stride.value,rowbytes) for y in range(height))
            values=list(pixels[3::4]) if rgba else list(pixels) if storage==8 else list(struct.unpack('<'+'H'*(W*H),pixels))
            warnings=self.image_get_decoding_warnings(image,0,None,0)
            return values,pixels,dict(has_alpha=has_alpha,depth=depth,storage_bits=storage,stride_bytes=stride.value,width=width,height=height,warnings=warnings)
        finally:
            if image: self.image_release(image)
            if opts: self.decoding_options_free(opts)
            if handle: self.image_handle_release(handle)
            self.context_free(ctx)

def png(path,data,channels):
    def chunk(tag,body):
        return struct.pack('>I',len(body))+tag+body+struct.pack('>I',zlib.crc32(tag+body)&0xffffffff)
    rows=b''.join(b'\x00'+data[y*W*channels:(y+1)*W*channels] for y in range(H))
    path.write_bytes(b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',W,H,8,6 if channels==4 else 0,0,0,0))+chunk(b'IDAT',zlib.compress(rows))+chunk(b'IEND',b''))

def compare(values,reference,depth):
    assert depth in (8,10)
    errors=[abs(v-(r if depth==8 else r*4+r//64)) for v,r in zip(values,reference)]
    result={'max_error_native':max(errors),'mae_native':sum(errors)/len(errors)}
    for name,predicate in [('transparent',lambda r:r==0),('opaque',lambda r:r==255),('gradient',lambda r:0<r<255)]:
        pairs=[(v,e) for v,r,e in zip(values,reference,errors) if predicate(r)]
        assert pairs
        result[name]={'count':len(pairs),'range':[min(v for v,e in pairs),max(v for v,e in pairs)],'max_error_native':max(e for v,e in pairs),'mae_native':sum(e for v,e in pairs)/len(pairs)}
    return result

def direct_de265(path):
    """Decode Annex B directly, bypassing HEIF entirely, to isolate decoder differences."""
    lib=C.CDLL(str(ROOT/'third_party/heif-verify/bin/libde265.dll'),winmode=0x1100)
    P=C.c_void_p; I=C.c_int
    definitions={'new_decoder':(P,[]),'free_decoder':(I,[P]),'push_data':(I,[P,P,I,C.c_int64,P]),
                 'flush_data':(I,[P]),'decode':(I,[P,C.POINTER(I)]),'peek_next_picture':(P,[P]),
                 'release_next_picture':(None,[P]),'get_image_plane':(P,[P,I,C.POINTER(I)]),
                 'get_image_width':(I,[P,I]),'get_image_height':(I,[P,I]),'get_bits_per_pixel':(I,[P,I]),
                 'get_image_full_range_flag':(I,[P]),'get_warning':(I,[P])}
    f={}
    for name,(result,args) in definitions.items():
        fn=getattr(lib,'de265_'+name); fn.restype=result; fn.argtypes=args; f[name]=fn
    ctx=f['new_decoder'](); assert ctx
    data=C.create_string_buffer(path.read_bytes())
    try:
        assert f['push_data'](ctx,data,len(data)-1,0,None)==0
        assert f['flush_data'](ctx)==0
        for _ in range(100):
            more=I(); error=f['decode'](ctx,C.byref(more))
            assert error==0, error
            picture=f['peek_next_picture'](ctx)
            if picture: break
            assert more.value
        assert picture
        assert (f['get_image_width'](picture,0),f['get_image_height'](picture,0))==(W,H)
        depth=f['get_bits_per_pixel'](picture,0)
        stride=I(); plane=f['get_image_plane'](picture,0,C.byref(stride))
        bytes_per_pixel=1 if depth==8 else 2
        assert plane and stride.value>=W*bytes_per_pixel
        raw=b''.join(C.string_at(plane+y*stride.value,W*bytes_per_pixel) for y in range(H))
        result=list(raw) if depth==8 else list(struct.unpack('<'+'H'*(W*H),raw))
        meta={'depth':depth,'stride':stride.value,'full_range':f['get_image_full_range_flag'](picture),'warning':f['get_warning'](ctx)}
        f['release_next_picture'](ctx)
        return result,raw,meta
    finally:
        f['free_decoder'](ctx)

def compare_existing():
    old=ROOT/'out/v29-heic-alpha-experiment'
    checked=ROOT/'out/v29-alpha-raw-checked'
    reference=(checked/'reference.gray').read_bytes()
    assert reference==(ROOT/'out/v29-alpha-raw/reference.gray').read_bytes()
    report={'scope':'Integer-reference comparison of preserved libheif alpha, independently decoded FFmpeg raw Y, and direct libde265 Annex B Y. Compatibility experiment only.',
            'reference_definition':'8-bit: ref. 10-bit: ref*4 + ref//64 (bit replication), matching the raw encoder input.',
            'original_report_sha256':hashlib.sha256((old/'report.json').read_bytes()).hexdigest(),'rows':[]}
    def load(path,depth):
        raw=path.read_bytes(); assert len(raw)==W*H*(1 if depth==8 else 2)
        return list(raw) if depth==8 else list(struct.unpack('<'+'H'*(W*H),raw))
    def stats(a,b):
        errors=[abs(x-y) for x,y in zip(a,b)]
        return {'max_error':max(errors),'mae':sum(errors)/len(errors),'different_pixels':sum(e!=0 for e in errors)}
    for depth in (8,10):
        expected=[r if depth==8 else r*4+r//64 for r in reference]
        assert (checked/f'nv-{depth}.hevc').read_bytes()==(ROOT/f'out/v29-alpha-raw/nv-{depth}.hevc').read_bytes()
        alpha=load(old/f'readback-alpha-{depth}.raw',depth)
        ffmpeg=load(checked/f'nv-{depth}.hevc.y.raw',depth)
        direct,raw,metadata=direct_de265(checked/f'nv-{depth}.hevc')
        (OUT/f'direct-libde265-{depth}.raw').write_bytes(raw)
        row={'depth':depth,'libheif_vs_integer_reference':stats(alpha,expected),
             'ffmpeg_vs_integer_reference':stats(ffmpeg,expected),'libheif_vs_ffmpeg':stats(alpha,ffmpeg),
             'direct_de265_vs_libheif':stats(direct,alpha),'direct_de265':metadata,'regions':{}}
        for name,predicate in [('all_reference_zero',lambda i,r:r==0),('all_reference_255',lambda i,r:r==255),
                               ('rectangle_x_lt_64',lambda i,r:i%W<64),('rectangle_x_64_to_127',lambda i,r:64<=i%W<128),
                               ('all_gradient',lambda i,r:0<r<255)]:
            indices=[i for i,r in enumerate(reference) if predicate(i,r)]
            region={'count':len(indices)}
            for decoder,values in [('libheif',alpha),('ffmpeg',ffmpeg),('direct_de265',direct)]:
                vals=[values[i] for i in indices]
                region[decoder]={'range':[min(vals),max(vals)],**stats(vals,[expected[i] for i in indices])}
            row['regions'][name]=region
        report['rows'].append(row)
        print(f"comparison depth={depth} direct_de265_equals_heif={direct==alpha} ffmpeg_diff_pixels={row['libheif_vs_ffmpeg']['different_pixels']}",flush=True)
    report['conclusion']='Direct Annex B libde265 output exactly equals the preserved HEIF alpha plane for both depths; any FFmpeg difference measured here occurs without HEIF muxing. Rectangle versus whole-image endpoint statistics are reported separately.' if all(r['direct_de265_vs_libheif']['different_pixels']==0 for r in report['rows']) else 'Direct decoder and HEIF output differ; investigate before attributing differences.'
    (OUT/'comparison.json').write_text(json.dumps(report,indent=2),encoding='utf-8')
    return 0

def main():
    global OUT
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out',type=Path,required=True,help='New output directory; existing directories are rejected.')
    parser.add_argument('--compare-existing',action='store_true',help='Compare preserved original evidence without rerunning or modifying it.')
    args=parser.parse_args()
    OUT=(ROOT/args.out).resolve()
    assert OUT.is_relative_to(ROOT/'out/v29-heic-alpha-experiment'), 'Output must remain inside isolated experiment directory'
    OUT.mkdir(parents=True,exist_ok=False)
    if args.compare_existing:
        return compare_existing()
    print('HEIC alpha aux probe: strict independent libheif readback',flush=True)
    reference=(ROOT/'out/v29-alpha-raw/reference.gray').read_bytes(); assert len(reference)==W*H
    lib=Heif()
    report={'scope':'Isolated libheif compatibility only; no HEIF standards-compliance or product-support claim.',
            'libheif':lib.get_version().decode(),
            'libheif_sha256':hashlib.sha256((ROOT/'third_party/heif-verify/bin/heif.dll').read_bytes()).hexdigest(),
            'reference_sha256':hashlib.sha256(reference).hexdigest(),
            'comparison_definition':'Native 10-bit error uses integer reference8*4 + reference8//64, matching encoder input. Native 8-bit and RGBA errors compare directly with reference8.',
            'acceptance':{'native_max_error_at_most':2,'rgba8_max_error_at_most':1,
                          'required':'has_alpha, native depth, no warnings, primary alpha exactly equals auxiliary Y'},
            'limitations':['Only the supplied 512x320 NVENC streams and this libheif/libde265 build were tested.',
                           '4:2:0 auxiliary is intentional, with three-channel pixi; conformance to HEIF alpha coding constraints is not established.',
                           '10-bit native alpha may have endpoint errors; tolerance pass does not mean lossless or exact transparency.',
                           'Raw HEVC full-range VUI was independently inspected in out/v29-alpha-raw/inspection.json; this script parses SPS through bit depths, not the VUI.'],
            'rows':[]}
    for depth in (8,10):
        row={'depth':depth,'passed':False}
        try:
            path,row=make(depth)
            native,_,meta=lib.decode(path)
            auxiliary,_,auxmeta=lib.decode(path,aux=True)
            alpha,rgba,rgba_meta=lib.decode(path,rgba=True)
            row.update(native_alpha=meta,auxiliary_y=auxmeta,rgba=rgba_meta)
            row['native_comparison']=compare(native,reference,meta['depth'])
            row['rgba_comparison']=compare(alpha,reference,8)
            row['alpha_equals_auxiliary_y']=native==auxiliary
            row['passed']=meta['has_alpha'] and rgba_meta['has_alpha'] and native==auxiliary and meta['depth']==depth and meta['warnings']==rgba_meta['warnings']==auxmeta['warnings']==0 and row['native_comparison']['max_error_native']<=2 and row['rgba_comparison']['max_error_native']<=1
            png(OUT/f'readback-rgba-{depth}.png',rgba,4)
            png(OUT/f'readback-alpha-{depth}.png',bytes(round(v*255/((1<<depth)-1)) for v in native),1)
            (OUT/f'readback-alpha-{depth}.raw').write_bytes(bytes(native) if depth==8 else struct.pack('<'+'H'*len(native),*native))
        except Exception as exc:
            row['error']=repr(exc); row['passed']=False
        report['rows'].append(row)
        (OUT/'report.json').write_text(json.dumps(report,indent=2),encoding='utf-8')
        print(f"depth={depth} passed={row['passed']} error={row.get('error','none')}",flush=True)
    report['passed']=all(r['passed'] for r in report['rows'])
    (OUT/'report.json').write_text(json.dumps(report,indent=2),encoding='utf-8')
    return 0 if report['passed'] else 1

if __name__=='__main__':
    raise SystemExit(main())
