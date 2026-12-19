// SPDX-License-Identifier: GPL-2.0-only
// 仅在图片发送和 Windows 请求渲染时调用。输入全部在内存，限定系统 PNG/JPEG 编解码器。
// 所有指针只借用到函数返回，关闭 COM 前释放引用。
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <wincodec.h>
#include <wrl/client.h>
#include <cstdint>
using Microsoft::WRL::ComPtr;
namespace {
struct Apartment {
    HRESULT hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    ~Apartment() { if (SUCCEEDED(hr)) CoUninitialize(); }
    bool usable() const { return SUCCEEDED(hr) || hr == RPC_E_CHANGED_MODE; }
};
bool safe_size(UINT w, UINT h) {
    return w && h && uint64_t(w) * h <= UINT32_MAX / 4u;
}
WICBitmapTransformOptions orientation(IWICBitmapFrameDecode* frame) {
    ComPtr<IWICMetadataQueryReader> meta;
    if (FAILED(frame->GetMetadataQueryReader(&meta))) return WICBitmapTransformRotate0;
    PROPVARIANT value{};
    unsigned code = 1;
    if (SUCCEEDED(meta->GetMetadataByName(L"/app1/ifd/{ushort=274}", &value)) && value.vt == VT_UI2)
        code = value.uiVal;
    PropVariantClear(&value);
    constexpr unsigned transforms[] = {0,0,8,2,16,9,1,17,3};
    return static_cast<WICBitmapTransformOptions>(code < 9 ? transforms[code] : 0);
}
}
// 空输出时只读取尺寸。第二次调用重新核对用户提供的目标长度。
extern "C" int nc_decode(const BYTE* input, UINT size, int jpeg,
                         BYTE* dst, UINT capacity, UINT* width, UINT* height) noexcept {
    if (!input || !size || !width || !height) return 0;
    Apartment com;
    if (!com.usable()) return 0;
    ComPtr<IWICImagingFactory> wic;
    ComPtr<IWICStream> stream;
    ComPtr<IWICBitmapDecoder> decoder;
    ComPtr<IWICBitmapFrameDecode> frame;
    UINT count=0,w=0,h=0;
    const CLSID& cls = jpeg ? CLSID_WICJpegDecoder : CLSID_WICPngDecoder;
    if (FAILED(CoCreateInstance(CLSID_WICImagingFactory,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&wic))) ||
        FAILED(wic->CreateStream(&stream)) ||
        FAILED(stream->InitializeFromMemory(const_cast<BYTE*>(input),size)) ||
        FAILED(CoCreateInstance(cls,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&decoder))) ||
        FAILED(decoder->Initialize(stream.Get(),WICDecodeMetadataCacheOnDemand)) ||
        FAILED(decoder->GetFrameCount(&count)) || count != 1 ||
        FAILED(decoder->GetFrame(0,&frame)) || FAILED(frame->GetSize(&w,&h)) || !safe_size(w,h)) return 0;
    const auto transform = jpeg ? orientation(frame.Get()) : WICBitmapTransformRotate0;
    const bool transpose = (static_cast<unsigned>(transform) & 1) != 0;
    *width = transpose ? h : w;
    *height = transpose ? w : h;
    if (!dst) return 1;
    if (capacity != 4*w*h) return 0;
    ComPtr<IWICFormatConverter> pixels;
    if (FAILED(wic->CreateFormatConverter(&pixels)) ||
        FAILED(pixels->Initialize(frame.Get(),GUID_WICPixelFormat32bppBGRA,WICBitmapDitherTypeNone,
                                  nullptr,0,WICBitmapPaletteTypeCustom))) return 0;
    if (transform == WICBitmapTransformRotate0)
        return SUCCEEDED(pixels->CopyPixels(nullptr,w*4,capacity,dst));
    ComPtr<IWICBitmapFlipRotator> rotated;
    return SUCCEEDED(wic->CreateBitmapFlipRotator(&rotated)) &&
           SUCCEEDED(rotated->Initialize(pixels.Get(),transform)) &&
           SUCCEEDED(rotated->CopyPixels(nullptr,*width*4,capacity,dst));
}
// 按行写入。没有磁盘缓存，使用按像素数申请的内存流，目标长度须能用 UINT 表示。
extern "C" UINT nc_encode(BYTE* src, UINT size, UINT w, UINT h, BYTE* dst, UINT capacity) noexcept {
    if (!safe_size(w,h) || !src || size != w*h*4 || !dst || !capacity) return 0;
    Apartment com;
    if (!com.usable()) return 0;
    ComPtr<IWICImagingFactory> wic;
    ComPtr<IWICStream> stream;
    ComPtr<IWICBitmapEncoder> encoder;
    ComPtr<IWICBitmapFrameEncode> frame;
    WICPixelFormatGUID format = GUID_WICPixelFormat32bppBGRA;
    ULARGE_INTEGER pos{};
    if (FAILED(CoCreateInstance(CLSID_WICImagingFactory,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&wic))) ||
        FAILED(wic->CreateStream(&stream)) || FAILED(stream->InitializeFromMemory(dst,capacity)) ||
        FAILED(CoCreateInstance(CLSID_WICPngEncoder,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&encoder))) ||
        FAILED(encoder->Initialize(stream.Get(),WICBitmapEncoderNoCache)) ||
        FAILED(encoder->CreateNewFrame(&frame,nullptr)) || FAILED(frame->Initialize(nullptr)) ||
        FAILED(frame->SetSize(w,h)) || FAILED(frame->SetPixelFormat(&format)) ||
        format != GUID_WICPixelFormat32bppBGRA ||
        FAILED(frame->WritePixels(h,w*4,size,src)) || FAILED(frame->Commit()) ||
        FAILED(encoder->Commit()) || FAILED(stream->Seek({},STREAM_SEEK_CUR,&pos)) ||
        pos.QuadPart > capacity) return 0;
    return pos.LowPart;
}
