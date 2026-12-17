// Standalone hardware-only JPEG probe. Built independently; never linked into imag2.
#include "../crates/imag2-adapters/native/intel.cpp"
#include <vpl/mfxjpeg.h>
#include <wincodec.h>
#include <fstream>
#include <sstream>
#include <iomanip>
#include <stdexcept>
using Microsoft::WRL::ComPtr;
namespace jpeg_probe {
constexpr int W=512,H=288;
void hr(HRESULT h) { if(FAILED(h)) throw Failure{"WIC HRESULT",int(h)}; }
struct Extra {
 const Api& api;
 decltype(&::MFXVideoENCODE_Query) eq=api.resolve<decltype(eq)>("MFXVideoENCODE_Query");
 decltype(&::MFXVideoDECODE_Query) dq=api.resolve<decltype(dq)>("MFXVideoDECODE_Query");
 decltype(&::MFXQueryIMPL) impl=api.resolve<decltype(impl)>("MFXQueryIMPL");
 decltype(&::MFXQueryVersion) ver=api.resolve<decltype(ver)>("MFXQueryVersion");
};
std::ofstream report;
void val(const char* key,int v) { report << ",\"" << key << "\":" << v; report.flush(); }
void text(const char* key,const char* v) { report << ",\"" << key << "\":\"" << v << "\""; report.flush(); }
std::vector<unsigned char> rgb() {
 std::vector<unsigned char> p(W*H*3);
 const unsigned char colors[4][3]={{220,40,40},{40,200,40},{40,40,220},{210,210,210}};
 for(int y=0;y<H;++y) for(int x=0;x<W;++x) for(int c=0;c<3;++c) p[(y*W+x)*3+c]=colors[(y>=H/2)*2+(x>=W/2)][c];
 return p;
}
void fixture(const wchar_t* path) {
 ComPtr<IWICImagingFactory> f; hr(CoCreateInstance(CLSID_WICImagingFactory,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&f)));
 ComPtr<IWICStream> stream; hr(f->CreateStream(&stream)); hr(stream->InitializeFromFilename(path,GENERIC_WRITE));
 ComPtr<IWICBitmapEncoder> enc; hr(f->CreateEncoder(GUID_ContainerFormatJpeg,nullptr,&enc)); hr(enc->Initialize(stream.Get(),WICBitmapEncoderNoCache));
 ComPtr<IWICBitmapFrameEncode> frame; ComPtr<IPropertyBag2> bag; hr(enc->CreateNewFrame(&frame,&bag));
 PROPBAG2 option{}; option.pstrName=const_cast<wchar_t*>(L"ImageQuality"); VARIANT v{}; v.vt=VT_R4; v.fltVal=0.95f; hr(bag->Write(1,&option,&v));
 hr(frame->Initialize(bag.Get())); hr(frame->SetSize(W,H)); auto fmt=GUID_WICPixelFormat24bppRGB; hr(frame->SetPixelFormat(&fmt));
 if(fmt!=GUID_WICPixelFormat24bppRGB&&fmt!=GUID_WICPixelFormat24bppBGR) throw Failure{"WIC RGB fixture format"};
 auto pixels=rgb(); if(fmt==GUID_WICPixelFormat24bppBGR)for(size_t i=0;i<pixels.size();i+=3)std::swap(pixels[i],pixels[i+2]);
 hr(frame->WritePixels(H,W*3,UINT(pixels.size()),pixels.data())); hr(frame->Commit()); hr(enc->Commit());
}
void wic_verify(const wchar_t* path) {
 ComPtr<IWICImagingFactory> f; hr(CoCreateInstance(CLSID_WICImagingFactory,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&f)));
 ComPtr<IWICBitmapDecoder> d; hr(f->CreateDecoderFromFilename(path,nullptr,GENERIC_READ,WICDecodeMetadataCacheOnLoad,&d));
 ComPtr<IWICBitmapFrameDecode> frame; hr(d->GetFrame(0,&frame)); UINT w=0,h=0; hr(frame->GetSize(&w,&h)); val("wic_width",w); val("wic_height",h);
 ComPtr<IWICFormatConverter> c; hr(f->CreateFormatConverter(&c)); hr(c->Initialize(frame.Get(),GUID_WICPixelFormat24bppRGB,WICBitmapDitherTypeNone,nullptr,0,WICBitmapPaletteTypeCustom));
 std::vector<unsigned char> p(w*h*3); hr(c->CopyPixels(nullptr,w*3,UINT(p.size()),p.data()));
 auto expected=rgb(); double total=0; int maximum=0;
 for(int q=0;q<4;++q) { int x=(q%2)*W/2+W/4,y=(q/2)*H/2+H/4; for(int k=0;k<3;++k) { int ix=(y*W+x)*3+k; int diff=abs(int(p[ix])-expected[ix]); maximum=std::max(maximum,diff); total+=diff; }}
 val("wic_center_max_rgb_error",maximum); val("wic_color_pass",w==W&&h==H&&maximum<=20);
}
std::vector<mfxU8> load(const char* path) { std::ifstream f(path,std::ios::binary); return {std::istreambuf_iterator<char>(f),std::istreambuf_iterator<char>()}; }
mfxVideoParam base(bool video,bool encode) {
 auto p=params(0,W,H,8,16); p.mfx.CodecId=MFX_CODEC_JPEG; p.mfx.CodecProfile=MFX_PROFILE_JPEG_BASELINE;
 p.IOPattern=encode?(video?MFX_IOPATTERN_IN_VIDEO_MEMORY:MFX_IOPATTERN_IN_SYSTEM_MEMORY):(video?MFX_IOPATTERN_OUT_VIDEO_MEMORY:MFX_IOPATTERN_OUT_SYSTEM_MEMORY);
 if(encode) { p.mfx.Interleaved=MFX_SCANTYPE_INTERLEAVED; p.mfx.Quality=95; }
 return p;
}
std::vector<mfxU8> nv12() {
 auto pixels=rgb(); std::vector<mfxU8> p(W*H*3/2);
 for(int y=0;y<H;++y) for(int x=0;x<W;++x) {
  auto ix=(y*W+x)*3; double r=pixels[ix],g=pixels[ix+1],b=pixels[ix+2];
  p[y*W+x]=mfxU8(std::clamp(int(std::round(.299*r+.587*g+.114*b)),0,255));
  if(!(x%2)&&!(y%2)) { auto uv=W*H+(y/2)*W+x; p[uv]=mfxU8(std::clamp(int(std::round(-.168736*r-.331264*g+.5*b+128)),0,255)); p[uv+1]=mfxU8(std::clamp(int(std::round(.5*r-.418688*g-.081312*b+128)),0,255)); }
 }
 return p;
}
void encode(const Api& api,const Extra& a,bool video) {
 Session s(api); s.open(); auto p=base(video,true),q=p; text("operation","encode"); text("memory",video?"video":"system");
 val("query",a.eq(s.handle,&p,&q)); auto st=api.MFXVideoENCODE_Init(s.handle,&p); s.encoding=st>=0; val("init",st); if(st<0)return;
 auto bytes=nv12(); Surface owned; mfxFrameSurface1 sys{}; mfxFrameSurface1* frame=&sys;
 if(video) { st=api.MFXMemory_GetSurfaceForEncode(s.handle,&owned.frame); val("allocate",st); check(st,"JPEG allocate"); owned.transfer(bytes.data(),nullptr); frame=owned.frame; }
 else { sys.Info=p.mfx.FrameInfo; sys.Data.Y=bytes.data(); sys.Data.UV=bytes.data()+W*H; sys.Data.Pitch=W; }
 std::vector<mfxU8> out(4*W*H); mfxBitstream bs{}; bs.Data=out.data(); bs.MaxLength=mfxU32(out.size()); mfxSyncPoint sync{};
 st=submit([&]{return api.MFXVideoENCODE_EncodeFrameAsync(s.handle,nullptr,frame,&bs,&sync);}); val("submit",st);
 if(st==MFX_ERR_MORE_DATA) { st=submit([&]{return api.MFXVideoENCODE_EncodeFrameAsync(s.handle,nullptr,nullptr,&bs,&sync);}); val("flush",st); }
 check(st,"JPEG encode"); st=api.MFXVideoCORE_SyncOperation(s.handle,sync,10000); val("sync",st); check(st,"JPEG encode sync"); val("bytes",bs.DataLength);
 const char* path=video?"intel-jpeg-video.jpg":"intel-jpeg-system.jpg"; std::ofstream image(path,std::ios::binary); image.write(reinterpret_cast<char*>(bs.Data+bs.DataOffset),bs.DataLength); image.close();
 wic_verify(video?L"intel-jpeg-video.jpg":L"intel-jpeg-system.jpg");
}
void decode(const Api& api,const Extra& a,bool video,const char* path) {
 Session s(api); s.open(); auto bytes=load(path); text("operation","decode"); text("memory",video?"video":"system"); text("input",path);
 mfxBitstream bs{}; bs.Data=bytes.data(); bs.DataLength=bs.MaxLength=mfxU32(bytes.size()); bs.DataFlag=MFX_BITSTREAM_COMPLETE_FRAME;
 auto p=base(video,false); auto st=api.MFXVideoDECODE_DecodeHeader(s.handle,&bs,&p); val("header",st); if(st<0)return;
 val("header_width",p.mfx.FrameInfo.CropW); val("header_height",p.mfx.FrameInfo.CropH); val("header_chroma",p.mfx.JPEGChromaFormat); val("header_color",p.mfx.JPEGColorFormat);
 // Request NV12 explicitly, independently of the JPEG's native chroma sampling.
 p.mfx.FrameInfo.FourCC=MFX_FOURCC_NV12; p.mfx.FrameInfo.ChromaFormat=MFX_CHROMAFORMAT_YUV420;
 auto q=p; val("query",a.dq(s.handle,&p,&q)); st=api.MFXVideoDECODE_Init(s.handle,&p); s.decoding=st>=0; val("init",st); if(st<0)return;
 Surface owned; mfxFrameSurface1 sys{},*out=nullptr; std::vector<mfxU8> raw(size_t(p.mfx.FrameInfo.Width)*p.mfx.FrameInfo.Height*3/2);
 sys.Info=p.mfx.FrameInfo; sys.Data.Y=raw.data(); sys.Data.UV=raw.data()+size_t(sys.Info.Width)*sys.Info.Height; sys.Data.Pitch=sys.Info.Width;
 mfxSyncPoint sync{}; st=submit([&]{return api.MFXVideoDECODE_DecodeFrameAsync(s.handle,&bs,video?nullptr:&sys,&out,&sync);}); val("submit",st);
 if(st==MFX_ERR_MORE_DATA) { st=submit([&]{return api.MFXVideoDECODE_DecodeFrameAsync(s.handle,nullptr,video?nullptr:&sys,&out,&sync);}); val("flush",st); }
 check(st,"JPEG decode"); if(video)owned.frame=out;
 st=api.MFXVideoCORE_SyncOperation(s.handle,sync,10000); val("sync",st); check(st,"JPEG decode sync"); if(!out)throw Failure{"JPEG output surface absent"};
 val("decoded_width",out->Info.CropW); val("decoded_height",out->Info.CropH); val("corrupt",out->Data.Corrupted);
 if(video) { check(out->FrameInterface->Map(out,MFX_MAP_READ),"JPEG decode Map"); owned.mapped=true; }
 auto expected=nv12(); int maxerr=0; auto pitch=(size_t(out->Data.PitchHigh)<<16)|out->Data.PitchLow;
 if(!out->Data.Y||!out->Data.UV)throw Failure{"JPEG missing NV12 planes"};
 for(int qx=0;qx<4;++qx) { int x=(qx%2)*W/2+W/4,y=(qx/2)*H/2+H/4; maxerr=std::max(maxerr,abs(int(out->Data.Y[y*pitch+x])-expected[y*W+x])); for(int c=0;c<2;++c)maxerr=std::max(maxerr,abs(int(out->Data.UV[(y/2)*pitch+x+c])-expected[W*H+(y/2)*W+x+c])); }
 val("center_max_yuv_error",maxerr); val("color_pass",out->Info.CropW==W&&out->Info.CropH==H&&maxerr<=20&&!out->Data.Corrupted);
}
void production(bool encode) {
 text("operation",encode?"production_encode":"production_decode");
 auto input=encode?nv12():load("fixture-wic.jpg"); std::vector<mfxU8> output(encode?size_t(W)*H*8+65536:size_t(W)*H*3/2); size_t written=0; char error[256]{};
 LARGE_INTEGER frequency{},start{},end{}; QueryPerformanceFrequency(&frequency); QueryPerformanceCounter(&start);
 int status=imag2_vpl_jpeg(encode?1:0,W,H,95,input.data(),input.size(),output.data(),output.size(),&written,error,sizeof(error));
 QueryPerformanceCounter(&end); val("status",status);val("microseconds",int((end.QuadPart-start.QuadPart)*1000000/frequency.QuadPart)); val("bytes",int(written));
 if(status) {text("failure",error);return;}
 if(encode) {std::ofstream f("production-jpeg.jpg",std::ios::binary);f.write(reinterpret_cast<char*>(output.data()),written);f.close();wic_verify(L"production-jpeg.jpg");}
 else {auto expected=nv12();int maxerr=0;for(int q=0;q<4;++q){int x=q%2*W/2+W/4,y=q/2*H/2+H/4;maxerr=std::max(maxerr,abs(int(output[y*W+x])-expected[y*W+x]));for(int c=0;c<2;++c){int i=W*H+y/2*W+x+c;maxerr=std::max(maxerr,abs(int(output[i])-expected[i]));}}val("center_max_yuv_error",maxerr);val("color_pass",maxerr<=20&&written==output.size());}
}
}
int main() {
 using namespace jpeg_probe; report.open("intel-jpeg-report.json",std::ios::binary); report << "{\"schema\":1,\"hardware_only\":true,\"vendor\":32902,\"acceleration\":\"D3D11\",\"cases\":["; report.flush();
 HRESULT co=CoInitializeEx(nullptr,COINIT_MULTITHREADED); bool comma=false;
 try { fixture(L"fixture-wic.jpg"); Api api; Extra extra{api};
  {Session s(api); s.open(); mfxIMPL impl=0;mfxVersion version{};check(extra.impl(s.handle,&impl),"QueryIMPL");check(extra.ver(s.handle,&version),"QueryVersion");report<<"{\"operation\":\"session\"";val("implementation",impl);val("api_major",version.Major);val("api_minor",version.Minor);report<<"}";comma=true;}
  auto run_case=[&](auto f){if(comma)report<<",";comma=true;report<<"{\"case\":true";report.flush();try{f();}catch(const Failure& e){text("failure",e.stage);val("code",e.code);}catch(...){text("failure","unknown exception");}report<<"}";report.flush();};
  for(bool video:{false,true})run_case([&]{encode(api,extra,video);});
  for(bool video:{false,true})run_case([&]{decode(api,extra,video,"fixture-wic.jpg");});
  for(auto path:{"intel-jpeg-system.jpg","intel-jpeg-video.jpg"})if(GetFileAttributesA(path)!=INVALID_FILE_ATTRIBUTES)for(bool video:{false,true})run_case([&]{decode(api,extra,video,path);});
  for(bool encode:{true,false})run_case([&]{production(encode);});
 }catch(const Failure& e){if(comma)report<<",";report<<"{\"operation\":\"setup\"";text("failure",e.stage);val("code",e.code);report<<"}";}
 report<<"]}\n"; report.close();if(SUCCEEDED(co))CoUninitialize();std::puts("JPEG probe completed: intel-jpeg-report.json");return 0;
}
