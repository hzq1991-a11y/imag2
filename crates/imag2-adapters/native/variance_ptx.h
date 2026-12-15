// One thread per visible 8x8 luma tile. Store n*sum(Y^2)-sum(Y)^2,
// exactly representable in u32 even for 64 samples of 10-bit luma.
static constexpr char variance_ptx[] = R"ptx(
.version 7.0
.target sm_75
.address_size 64
.visible .entry variance8(
    .param .u64 src, .param .u64 dst, .param .u32 pitch,
    .param .u32 width, .param .u32 height, .param .u32 bytes
) {
    .reg .pred p, wide;
    .reg .b32 u,v,x,y,x0,x1,y1,w,h,stride,b,a,t,n,s,ss,value;
    .reg .b64 inputptr,outputptr,ptr;
    mov.u32 u, %tid.x;
    mov.u32 a, %ctaid.x;
    mov.u32 t, %ntid.x;
    mad.lo.u32 u, a, t, u;
    mov.u32 v, %tid.y;
    mov.u32 a, %ctaid.y;
    mov.u32 t, %ntid.y;
    mad.lo.u32 v, a, t, v;
    ld.param.u32 w, [width];
    ld.param.u32 h, [height];
    shl.b32 x0, u, 3;
    shl.b32 y, v, 3;
    setp.ge.u32 p, x0, w;
    @p ret;
    setp.ge.u32 p, y, h;
    @p ret;
    add.u32 x1, x0, 8;
    min.u32 x1, x1, w;
    add.u32 y1, y, 8;
    min.u32 y1, y1, h;
    ld.param.u64 inputptr, [src];
    ld.param.u64 outputptr, [dst];
    ld.param.u32 stride, [pitch];
    ld.param.u32 b, [bytes];
    setp.eq.u32 wide, b, 2;
    mov.u32 n, 0;
    mov.u32 s, 0;
    mov.u32 ss, 0;
row:
    mov.u32 x, x0;
    mul.lo.u32 t, y, stride;
pixel:
    mad.lo.u32 a, x, b, t;
    cvt.u64.u32 ptr, a;
    add.u64 ptr, inputptr, ptr;
    @!wide ld.global.u8 value, [ptr];
    @wide ld.global.u16 value, [ptr];
    @wide shr.u32 value, value, 6;
    add.u32 n, n, 1;
    add.u32 s, s, value;
    mad.lo.u32 ss, value, value, ss;
    add.u32 x, x, 1;
    setp.lt.u32 p, x, x1;
    @p bra pixel;
    add.u32 y, y, 1;
    setp.lt.u32 p, y, y1;
    @p bra row;
    mul.lo.u32 ss, n, ss;
    mul.lo.u32 s, s, s;
    sub.u32 ss, ss, s;
    add.u32 w, w, 7;
    shr.u32 w, w, 3;
    mad.lo.u32 a, v, w, u;
    mul.wide.u32 ptr, a, 4;
    add.u64 ptr, outputptr, ptr;
    st.global.u32 [ptr], ss;
    ret;
}
)ptx";
