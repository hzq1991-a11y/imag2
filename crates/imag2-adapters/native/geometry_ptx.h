// CUDA Driver JIT, no Toolkit dependency. One thread per Y sample or UV pair.
// Both source steps are signed byte offsets, so the same kernel handles all
// eight orientations without swapping channels or quantizing P010.
static constexpr char geometry_ptx[] = R"ptx(
.version 7.0
.target sm_75
.address_size 64
.visible .entry orient(
    .param .u64 src, .param .u64 dst, .param .s32 du, .param .s32 dv,
    .param .u32 pitch, .param .u32 width, .param .u32 height, .param .u32 bytes
) {
    .reg .pred p;
    .reg .b32 u, v, a, b, w, h, dx, dy, stride, n, value;
    .reg .b64 inptr, outptr, offset;
    mov.u32 u, %tid.x;
    mov.u32 a, %ctaid.x;
    mov.u32 b, %ntid.x;
    mad.lo.u32 u, a, b, u;
    mov.u32 v, %tid.y;
    mov.u32 a, %ctaid.y;
    mov.u32 b, %ntid.y;
    mad.lo.u32 v, a, b, v;
    ld.param.u32 w, [width];
    ld.param.u32 h, [height];
    setp.ge.u32 p, u, w;
    @p ret;
    setp.ge.u32 p, v, h;
    @p ret;
    ld.param.u64 inptr, [src];
    ld.param.u64 outptr, [dst];
    ld.param.s32 dx, [du];
    ld.param.s32 dy, [dv];
    ld.param.u32 stride, [pitch];
    ld.param.u32 n, [bytes];
    mul.lo.s32 a, u, dx;
    mad.lo.s32 a, v, dy, a;
    cvt.s64.s32 offset, a;
    add.u64 inptr, inptr, offset;
    mul.lo.u32 b, v, stride;
    mad.lo.u32 b, u, n, b;
    cvt.u64.u32 offset, b;
    add.u64 outptr, outptr, offset;
    setp.eq.u32 p, n, 1;
    @p ld.global.u8 value, [inptr];
    @p st.global.u8 [outptr], value;
    setp.eq.u32 p, n, 2;
    @p ld.global.u16 value, [inptr];
    @p st.global.u16 [outptr], value;
    setp.eq.u32 p, n, 4;
    @p ld.global.u32 value, [inptr];
    @p st.global.u32 [outptr], value;
    ret;
}
)ptx";
