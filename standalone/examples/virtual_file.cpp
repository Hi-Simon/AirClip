// SPDX-License-Identifier: GPL-2.0-only
// 独立沙箱调试程序的内存试验。没有真实路径、系统剪贴板对象、目录枚举或网络请求。
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#define UNICODE
#define _UNICODE
#include <windows.h>
#include <shlobj.h>
#include <wrl.h>
#include <algorithm>
#include <cstdint>

using Microsoft::WRL::ComPtr;
using Microsoft::WRL::RuntimeClass;
using Microsoft::WRL::RuntimeClassFlags;
using Microsoft::WRL::ClassicCom;
namespace {
constexpr ULONGLONG kSize=5ull*1024*1024*1024;
constexpr size_t kPage=64*1024;
constexpr BYTE pattern(ULONGLONG n) {
    return static_cast<BYTE>((n*37+(n>>32)+3)&255);
}
// 稀疏的虚构字节源。统计生成量，绝不分配声明大小的缓存。
class VirtualStream final : public RuntimeClass<RuntimeClassFlags<ClassicCom>, IStream> {
    ULONGLONG pos=0;
    ComPtr<VirtualStream> origin;
    VirtualStream* shared(){return origin ? origin.Get():this;}
public:
    bool enabled=true;
    bool wantsCopy=false;
    ULONGLONG generated=0;
    HRESULT STDMETHODCALLTYPE Read(void* target,ULONG size,ULONG* got) override {
        if(got)*got=0;
        if(!shared()->enabled)return STG_E_REVERTED;
        if(!target && size)return STG_E_INVALIDPOINTER;
        ULONG n=static_cast<ULONG>(std::min<ULONGLONG>(size,kSize-pos));
        for(ULONG i=0;i<n;++i)static_cast<BYTE*>(target)[i]=pattern(pos+i);
        shared()->generated+=n;
        pos+=n;
        if(got)*got=n;
        return n==size ? S_OK:S_FALSE;
    }
    HRESULT STDMETHODCALLTYPE Seek(LARGE_INTEGER step,DWORD from,ULARGE_INTEGER* now) override {
        if(!shared()->enabled)return STG_E_REVERTED;
        if(from>STREAM_SEEK_END)return STG_E_INVALIDFUNCTION;
        LONGLONG base=from==STREAM_SEEK_END?kSize:(from==STREAM_SEEK_CUR?pos:0);
        if(step.QuadPart < -base || step.QuadPart > static_cast<LONGLONG>(kSize)-base)return STG_E_INVALIDFUNCTION;
        pos=static_cast<ULONGLONG>(base+step.QuadPart);
        if(now)now->QuadPart=pos;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE Stat(STATSTG* stat,DWORD) override {
        if(!stat)return E_POINTER;
        *stat={};stat->type=STGTY_STREAM;stat->cbSize.QuadPart=kSize;
        return shared()->enabled ? S_OK:STG_E_REVERTED;
    }
    HRESULT STDMETHODCALLTYPE Write(const void*,ULONG,ULONG*) override{return STG_E_ACCESSDENIED;}
    HRESULT STDMETHODCALLTYPE SetSize(ULARGE_INTEGER) override{return STG_E_ACCESSDENIED;}
    HRESULT STDMETHODCALLTYPE CopyTo(IStream*,ULARGE_INTEGER,ULARGE_INTEGER*,ULARGE_INTEGER*) override{shared()->wantsCopy=true;return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE Commit(DWORD) override{return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE Revert() override{return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE LockRegion(ULARGE_INTEGER,ULARGE_INTEGER,DWORD) override{return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE UnlockRegion(ULARGE_INTEGER,ULARGE_INTEGER,DWORD) override{return E_NOTIMPL;}
    // Shell 在 GetData 时可索取流的副本。位置相互独立，权限撤回与计量必须共享。
    HRESULT STDMETHODCALLTYPE Clone(IStream** copy) override{
        if(!copy)return E_POINTER;
        *copy=nullptr;
        if(!shared()->enabled)return STG_E_REVERTED;
        auto next=Microsoft::WRL::Make<VirtualStream>();
        if(!next)return E_OUTOFMEMORY;
        next->origin=shared();
        next->pos=pos;
        *copy=next.Detach();
        return S_OK;
    }
};
// 不能把 IStream 预存到 Shell 默认对象。对该路径 GetData 会主动调用 CopyTo。
// 用按需提供方返回只读流，让消费端决定读取范围。
struct Provider final : RuntimeClass<RuntimeClassFlags<ClassicCom>,IDataObject>{
    ComPtr<VirtualStream> source;
    FORMATETC only{};
    HRESULT STDMETHODCALLTYPE QueryGetData(FORMATETC* f) override {
        if(!f)return E_INVALIDARG;
        if(f->cfFormat!=only.cfFormat)return DV_E_FORMATETC;
        if(f->lindex!=0)return DV_E_LINDEX;
        if(f->dwAspect!=DVASPECT_CONTENT)return DV_E_DVASPECT;
        if(!(f->tymed&TYMED_ISTREAM))return DV_E_TYMED;
        return source->enabled ? S_OK:STG_E_REVERTED;
    }
    HRESULT STDMETHODCALLTYPE GetData(FORMATETC* f,STGMEDIUM* result) override {
        if(!result)return E_POINTER;
        *result={};
        HRESULT hr=QueryGetData(f);
        if(FAILED(hr))return hr;
        hr=source->Clone(&result->pstm);
        if(SUCCEEDED(hr))result->tymed=TYMED_ISTREAM;
        return hr;
    }
    HRESULT STDMETHODCALLTYPE EnumFormatEtc(DWORD direction,IEnumFORMATETC** result) override{
        if(direction!=DATADIR_GET)return E_NOTIMPL;
        return SHCreateStdEnumFmtEtc(1,&only,result);
    }
    HRESULT STDMETHODCALLTYPE GetDataHere(FORMATETC*,STGMEDIUM*) override{return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE GetCanonicalFormatEtc(FORMATETC*,FORMATETC*) override{return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE SetData(FORMATETC*,STGMEDIUM*,BOOL) override{return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE DAdvise(FORMATETC*,DWORD,IAdviseSink*,DWORD*) override{return OLE_E_ADVISENOTSUPPORTED;}
    HRESULT STDMETHODCALLTYPE DUnadvise(DWORD) override{return OLE_E_ADVISENOTSUPPORTED;}
    HRESULT STDMETHODCALLTYPE EnumDAdvise(IEnumSTATDATA**) override{return OLE_E_ADVISENOTSUPPORTED;}
};
struct Medium {
    STGMEDIUM value{};
    ~Medium(){if(value.tymed!=TYMED_NULL)ReleaseStgMedium(&value);}
    HRESULT put(IDataObject* object, FORMATETC* format) {
        HRESULT hr=object->SetData(format,&value,TRUE);
        if(SUCCEEDED(hr))value={};
        return hr;
    }
};
int run() {
    // 注册格式名以及在进程内使用 Shell 数据对象，完全不打开用户剪贴板。
    FORMATETC descriptor{static_cast<CLIPFORMAT>(RegisterClipboardFormatW(CFSTR_FILEDESCRIPTORW)),
        nullptr,DVASPECT_CONTENT,-1,TYMED_HGLOBAL};
    FORMATETC contents{static_cast<CLIPFORMAT>(RegisterClipboardFormatW(CFSTR_FILECONTENTS)),
        nullptr,DVASPECT_CONTENT,0,TYMED_ISTREAM};
    if(!descriptor.cfFormat||!contents.cfFormat)return 2;
    auto src=Microsoft::WRL::Make<VirtualStream>();
    auto source=Microsoft::WRL::Make<Provider>();
    if(!src || !source)return 4;
    source->source=src;source->only=contents;
    ComPtr<IDataObject> object;
    if(FAILED(SHCreateDataObject(nullptr,0,nullptr,source.Get(),IID_PPV_ARGS(&object))))return 3;
    Medium info;
    HGLOBAL block=GlobalAlloc(GMEM_MOVEABLE|GMEM_ZEROINIT,sizeof(FILEGROUPDESCRIPTORW));
    if(!block)return 5;
    info.value.tymed=TYMED_HGLOBAL;info.value.hGlobal=block;
    auto* group=static_cast<FILEGROUPDESCRIPTORW*>(GlobalLock(block));
    if(!group)return 6;
    group->cItems=1;
    auto& file=group->fgd[0];
    file.dwFlags=static_cast<DWORD>(FD_FILESIZE|FD_ATTRIBUTES|FD_UNICODE);
    file.dwFileAttributes=FILE_ATTRIBUTE_NORMAL;
    file.nFileSizeHigh=static_cast<DWORD>(kSize>>32);
    file.nFileSizeLow=static_cast<DWORD>(kSize);
    wcscpy_s(file.cFileName,L"NekoClip-离线样本.bin");
    GlobalUnlock(block);
    if(FAILED(info.put(object.Get(),&descriptor)))return 7;
    FORMATETC invalid=contents;
    invalid.lindex=1;
    if(SUCCEEDED(object->QueryGetData(&invalid)))return 8;
    if(object->QueryGetData(&descriptor)!=S_OK||object->QueryGetData(&contents)!=S_OK)return 9;
    Medium a,b;
    if(FAILED(object->GetData(&descriptor,&a.value))||a.value.tymed!=TYMED_HGLOBAL||
        GlobalSize(a.value.hGlobal)<sizeof(FILEGROUPDESCRIPTORW))return 10;
    auto* received=static_cast<FILEGROUPDESCRIPTORW*>(GlobalLock(a.value.hGlobal));
    if(!received)return 11;
    const auto& f=received->fgd[0];
    bool good=received->cItems==1 && wcscmp(f.cFileName,L"NekoClip-离线样本.bin")==0 &&
        ((static_cast<ULONGLONG>(f.nFileSizeHigh)<<32)|f.nFileSizeLow)==kSize;
    GlobalUnlock(a.value.hGlobal);
    if(!good||src->generated!=0)return 12;
    auto hr=object->GetData(&contents,&b.value);
    if(src->wantsCopy)return 21;
    if(FAILED(hr))return static_cast<int>(hr);
    if(b.value.tymed!=TYMED_ISTREAM||!b.value.pstm)return 13;
    IStream* consume=b.value.pstm;
    STATSTG stat{};
    if(FAILED(consume->Stat(&stat,STATFLAG_NONAME))||stat.cbSize.QuadPart!=kSize||src->generated!=0)return 14;
    BYTE page[kPage]{};
    ULONG got=0;
    if(consume->Read(page,static_cast<ULONG>(kPage),&got)!=S_OK||got!=kPage)return 15;
    for(ULONG i=0;i<got;++i)if(page[i]!=pattern(i))return 16;
    LARGE_INTEGER end{};end.QuadPart=-32;
    if(FAILED(consume->Seek(end,STREAM_SEEK_END,nullptr)))return 17;
    if(consume->Read(page,64,&got)!=S_FALSE||got!=32||src->generated!=kPage+32)return 18;
    for(ULONG i=0;i<got;++i)if(page[i]!=pattern(kSize-32+i))return 19;
    Medium again;
    if(FAILED(object->GetData(&contents,&again.value))||again.value.tymed!=TYMED_ISTREAM||!again.value.pstm)return 22;
    LARGE_INTEGER zero{};ULARGE_INTEGER pos{};
    if(FAILED(again.value.pstm->Seek(zero,STREAM_SEEK_CUR,&pos))||pos.QuadPart!=0)return 23;
    src->enabled=false;
    if(again.value.pstm->Read(page,1,&got)!=STG_E_REVERTED||got)return 24;
    if(consume->Read(page,1,&got)!=STG_E_REVERTED||got||src->generated!=kPage+32)return 20;
    return 0;
}
}
extern "C" int nc_test_virtual_file() {
    HRESULT hr=CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED|COINIT_DISABLE_OLE1DDE);
    if(FAILED(hr)&&hr!=RPC_E_CHANGED_MODE)return 1;
    int code=run();
    if(SUCCEEDED(hr))CoUninitialize();
    return code;
}
