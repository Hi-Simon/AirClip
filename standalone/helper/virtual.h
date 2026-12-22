// SPDX-License-Identifier: GPL-2.0-only
// 从项目内 2026-12-17 的合成流实验提取 OLE 接口。描述、查询、克隆不会主动索取正文。
#pragma once
namespace nc {
using Microsoft::WRL::ComPtr;
using Microsoft::WRL::RuntimeClass;
using Microsoft::WRL::RuntimeClassFlags;
using Microsoft::WRL::ClassicCom;

// 所有方法在建立剪贴板的 STA 中执行。即使消费方保留 IStream，也不能在撤销后使用旧的管道。
struct Grant{
    Channel* link{};
    std::vector<std::weak_ptr<Content>> cached;
    // 只保留同一代已验证的小文件。大文件由下一次粘贴重新按需取流。
    static constexpr DWORD warmLimit=2u*1024u*1024u;
    std::vector<std::shared_ptr<Content>> warm;
    DWORD held=0;
    void revoke(){
        link=nullptr;
        for(auto& entry:cached)if(auto p=entry.lock())p->erase();
        warm.clear();held=0;
    }
    bool live()const{return link && link->live();}
    bool fill(DWORD index,std::shared_ptr<Content>& data){
        if(!live()||index>=cached.size())return false;
        if(!data)data=cached[index].lock();
        if(data)return data->verified;
        try{data=std::make_shared<Content>();}catch(...){return false;}
        if(!link->fetch(index,*data)){data.reset();link->failed();return false;}
        cached[index]=data;
        if(data->verified && data->size<=warmLimit-held && index<warm.size()){
            warm[index]=data;held+=data->size;
        }
        return data->verified && live();
    }
};
class VirtualStream final : public RuntimeClass<RuntimeClassFlags<ClassicCom>, IStream> {
    ULONGLONG pos=0;
public:
    DWORD index=0;
private:
    std::shared_ptr<Content> data;
    bool length(ULONGLONG& size){
        if(!permit->live())return false;
        const auto n=permit->link->files[index].size;
        if(n!=MAXDWORD){size=n;return true;}
        // 长度未知时，Stat / 从末尾 Seek 本身就需要知道真实的流长度。
        if(!permit->fill(index,data))return false;
        size=data->size;return true;
    }
public:
    std::shared_ptr<Grant> permit;
    HRESULT STDMETHODCALLTYPE Read(void* target,ULONG size,ULONG* got) override {
        if(got)*got=0;
        if(!size)return permit->live()?S_OK:STG_E_REVERTED;
        if(!permit->link)return STG_E_REVERTED;
        if(!target)return STG_E_INVALIDPOINTER;
        if(!permit->fill(index,data)||pos>data->size)return STG_E_READFAULT;
        ULONG n=std::min(size,static_cast<ULONG>(data->size-pos));
        if(n&&!data->read(static_cast<DWORD>(pos),static_cast<BYTE*>(target),n))return STG_E_READFAULT;
        pos+=n;
        if(got)*got=n;
        return n==size?S_OK:S_FALSE;
    }
    HRESULT STDMETHODCALLTYPE Seek(LARGE_INTEGER step,DWORD from,ULARGE_INTEGER* now) override {
        if(!permit->live())return STG_E_REVERTED;
        if(from>STREAM_SEEK_END)return STG_E_INVALIDFUNCTION;
        ULONGLONG size=0;
        if((from==STREAM_SEEK_END||step.QuadPart>0)&&!length(size))return STG_E_READFAULT;
        LONGLONG base=static_cast<LONGLONG>(from==STREAM_SEEK_END?size:(from==STREAM_SEEK_CUR?pos:0));
        if(step.QuadPart < -base ||
           (step.QuadPart>0 && step.QuadPart>static_cast<LONGLONG>(size)-base))return STG_E_INVALIDFUNCTION;
        pos=static_cast<ULONGLONG>(base+step.QuadPart);
        if(now)now->QuadPart=pos;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE Stat(STATSTG* stat,DWORD) override {
        if(!stat)return E_POINTER;
        *stat={};stat->type=STGTY_STREAM;
        return length(stat->cbSize.QuadPart)?S_OK:STG_E_READFAULT;
    }
    HRESULT STDMETHODCALLTYPE Write(const void*,ULONG,ULONG*) override{return STG_E_ACCESSDENIED;}
    HRESULT STDMETHODCALLTYPE SetSize(ULARGE_INTEGER) override{return STG_E_ACCESSDENIED;}
    HRESULT STDMETHODCALLTYPE CopyTo(IStream* dest,ULARGE_INTEGER total,ULARGE_INTEGER* consumed,ULARGE_INTEGER* produced) override{
        if(consumed)*consumed={};
        if(produced)*produced={};
        if(!dest||dest==static_cast<IStream*>(this))return STG_E_INVALIDPOINTER;
        if(!permit->live())return STG_E_REVERTED;
        if(!total.QuadPart)return S_OK;
        Scratch scratch;
        if(!scratch.data)return E_OUTOFMEMORY;
        auto* tmp=scratch.data.get();ULONGLONG sent=0;
        while(sent<total.QuadPart){
            ULONG n=0,wrote=0;
            ULONG ask=static_cast<ULONG>(std::min<ULONGLONG>(blockSize,total.QuadPart-sent));
            auto rc=Read(tmp,ask,&n);
            if(consumed)consumed->QuadPart+=n;
            if(FAILED(rc))return rc;
            if(!n)return S_FALSE;
            rc=dest->Write(tmp,n,&wrote);
            SecureZeroMemory(tmp,n);
            if(produced)produced->QuadPart+=wrote;
            if(FAILED(rc))return rc;
            if(wrote!=n)return STG_E_MEDIUMFULL;
            sent+=n;
            if(n!=ask)return S_FALSE;
        }
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE Commit(DWORD) override{return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE Revert() override{return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE LockRegion(ULARGE_INTEGER,ULARGE_INTEGER,DWORD) override{return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE UnlockRegion(ULARGE_INTEGER,ULARGE_INTEGER,DWORD) override{return E_NOTIMPL;}
    // Shell 在 GetData 时可索取流的副本。位置相互独立，权限撤回必须共享。
    HRESULT STDMETHODCALLTYPE Clone(IStream** copy) override{
        if(!copy)return E_POINTER;
        *copy=nullptr;
        if(!permit->live())return STG_E_REVERTED;
        auto next=Microsoft::WRL::Make<VirtualStream>();
        if(!next)return E_OUTOFMEMORY;
        next->permit=permit;
        next->data=data;
        next->pos=pos;next->index=index;
        *copy=next.Detach();
        return S_OK;
    }
};

HRESULT block(STGMEDIUM* out, const void* source, SIZE_T n) {
    HGLOBAL h=GlobalAlloc(GMEM_MOVEABLE|GMEM_ZEROINIT,n);
    if(!h)return E_OUTOFMEMORY;
    void* ptr=GlobalLock(h);
    if(!ptr){GlobalFree(h);return E_OUTOFMEMORY;}
    memcpy(ptr,source,n); GlobalUnlock(h);
    out->tymed=TYMED_HGLOBAL; out->hGlobal=h;
    return S_OK;
}
#ifdef NC_PHOTO_DIB
// 仅桌面版链接此转换器。输入为同一代已校验的只读页文件映射，输出的所有权交给 OLE。
extern "C" HGLOBAL nc_photo_block(DWORD kind,const BYTE* bytes,DWORD size,UINT format) noexcept;
#endif
struct Source final:RuntimeClass<RuntimeClassFlags<ClassicCom>,IDataObject>{
    std::shared_ptr<Grant> permit;
    ULONGLONG nonce=0;
    static constexpr UINT baseCount=7;
    FORMATETC f[baseCount+4]{};
    UINT count=baseCount;
    bool init(Channel& channel){
        if(channel.files.empty()||channel.files.size()>maxItems)return false;
        try{permit=std::make_shared<Grant>();permit->cached.resize(channel.files.size());permit->warm.resize(channel.files.size());}catch(...){return false;}
        permit->link=&channel;
        if(!BCRYPT_SUCCESS(BCryptGenRandom(nullptr,reinterpret_cast<PUCHAR>(&nonce),sizeof(nonce),BCRYPT_USE_SYSTEM_PREFERRED_RNG)))return false;
        const wchar_t* names[]={CFSTR_FILEDESCRIPTORW,CFSTR_FILECONTENTS,
            L"ExcludeClipboardContentFromMonitorProcessing",L"CanIncludeInClipboardHistory",
            L"CanUploadToCloudClipboard",L"Preferred DropEffect",marker};
        for(UINT i=0;i<baseCount;i++){
            auto format=(CLIPFORMAT)RegisterClipboardFormatW(names[i]);
            if(!format)return false;
            f[i]={format,nullptr,DVASPECT_CONTENT,i==1?0:-1,static_cast<DWORD>(i==1?TYMED_ISTREAM:TYMED_HGLOBAL)};
        }
#ifdef NC_PHOTO_DIB
        // 文件和像素必须由同一 IDataObject 同时提供。不能用第二次发布覆盖第一个格式。
        if(channel.files.size()==1){
            const DWORD kind=channel.files.front().kind;
            if(channel.files.front().valid() && (kind==7||kind==8||kind==9||kind==10||kind==18)){
                auto add=[&](UINT id){
                    if(id && id<=MAXWORD && count<std::size(f))
                        f[count++]={static_cast<CLIPFORMAT>(id),nullptr,DVASPECT_CONTENT,-1,TYMED_HGLOBAL};
                };
                add(CF_DIBV5);
                add(CF_DIB);
                if(kind==9||kind==10||kind==18){
                    add(RegisterClipboardFormatW(kind==9?L"GIF":kind==10?L"HEIC":L"HEIF"));
                    add(RegisterClipboardFormatW(kind==9?L"image/gif":kind==10?L"image/heic":L"image/heif"));
                }
            }
        }
#endif
        return true;
    }
#ifdef NC_PHOTO_DIB
    HRESULT picture(UINT format,STGMEDIUM* out){
        std::shared_ptr<Content> data;
        if(!permit->fill(0,data)||!data||!data->verified||!data->size||!permit->live())return STG_E_READFAULT;
        const auto bytes=static_cast<const BYTE*>(MapViewOfFile(data->data.h,FILE_MAP_READ,0,0,data->size));
        if(!bytes)return E_OUTOFMEMORY;
        HGLOBAL result=nc_photo_block(permit->link->files[0].kind,bytes,data->size,format);
        UnmapViewOfFile(bytes);
        if(!result)return DV_E_FORMATETC;
        if(!permit->live()){
            if(auto mem=GlobalLock(result)){
                SecureZeroMemory(mem,GlobalSize(result));
                GlobalUnlock(result);
            }
            GlobalFree(result);
            return STG_E_REVERTED;
        }
        out->tymed=TYMED_HGLOBAL;out->hGlobal=result;
        return S_OK;
    }
#endif
    HRESULT STDMETHODCALLTYPE QueryGetData(FORMATETC* a) override{
        if(!a)return E_INVALIDARG;
        if(!permit || !permit->link)return STG_E_REVERTED;
        if(a->dwAspect!=DVASPECT_CONTENT)return DV_E_DVASPECT;
        for(const auto& entry:std::span(f,count))if(a->cfFormat==entry.cfFormat){
            if(a->lindex!=-1 && (entry.cfFormat!=f[1].cfFormat || a->lindex<0 ||
                static_cast<size_t>(a->lindex)>=permit->link->files.size()))return DV_E_LINDEX;
            return (a->tymed&entry.tymed)?S_OK:DV_E_TYMED;
        }
        return DV_E_FORMATETC;
    }
    HRESULT STDMETHODCALLTYPE GetData(FORMATETC* a,STGMEDIUM* out) override{
        if(!out)return E_POINTER; *out={};
        auto hr=QueryGetData(a);
        if(FAILED(hr))return hr;
        if(a->cfFormat==f[0].cfFormat){
            const auto& files=permit->link->files;
            auto length=offsetof(FILEGROUPDESCRIPTORW,fgd)+files.size()*sizeof(FILEDESCRIPTORW);
            std::unique_ptr<BYTE[]> buffer(new(std::nothrow) BYTE[length]());
            if(!buffer)return E_OUTOFMEMORY;
            auto g=reinterpret_cast<FILEGROUPDESCRIPTORW*>(buffer.get());
            g->cItems=static_cast<UINT>(files.size());
            for(UINT i=0;i<g->cItems;++i){
                auto& d=g->fgd[i];auto file=files[i];
                if(!file.valid())return DV_E_FORMATETC;
                d.dwFlags=static_cast<DWORD>(FD_ATTRIBUTES|FD_UNICODE);
                d.dwFileAttributes=FILE_ATTRIBUTE_NORMAL;
                if(file.size!=MAXDWORD){d.dwFlags|=FD_FILESIZE;d.nFileSizeLow=file.size;}
                auto ext=kinds[file.kind-1].ext;
                // 一对实况素材共用一个随机文件名主体，保留两份原始内容和原有配对元数据。
                auto still=[](DWORD k){return k==8||k==10||k==18;};
                const bool pair=files.size()==2&&((still(files[0].kind)&&files[1].kind==12)||
                    (still(files[1].kind)&&files[0].kind==12));
                if(files.size()>1&&!pair)swprintf_s(d.cFileName,L"AirClip-%016llX-%03u.%s",nonce,i+1,ext);
                else swprintf_s(d.cFileName,L"AirClip-%016llX.%s",nonce,ext);
            }
            return block(out,buffer.get(),length);
        }
        if(a->cfFormat==f[1].cfFormat){
            if(!permit->live())return STG_E_REVERTED;
            auto stream=Microsoft::WRL::Make<VirtualStream>();
            if(!stream)return E_OUTOFMEMORY;
            stream->permit=permit;
            stream->index=static_cast<DWORD>(a->lindex<0?0:a->lindex);
            out->pstm=stream.Detach();
            out->tymed=TYMED_ISTREAM;
            return S_OK;
        }
#ifdef NC_PHOTO_DIB
        for(UINT i=baseCount;i<count;++i)if(a->cfFormat==f[i].cfFormat)return picture(a->cfFormat,out);
#endif
        DWORD flag=(a->cfFormat==f[2].cfFormat||a->cfFormat==f[5].cfFormat||a->cfFormat==f[6].cfFormat)?1:0;
        return block(out,&flag,sizeof(flag));
    }
    HRESULT STDMETHODCALLTYPE EnumFormatEtc(DWORD direction,IEnumFORMATETC** result)override{
        if(direction!=DATADIR_GET)return E_NOTIMPL;
        return SHCreateStdEnumFmtEtc(count,f,result);
    }
    HRESULT STDMETHODCALLTYPE GetDataHere(FORMATETC*,STGMEDIUM*)override{return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE GetCanonicalFormatEtc(FORMATETC*,FORMATETC* out)override{if(out)out->ptd=nullptr;return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE SetData(FORMATETC*,STGMEDIUM*,BOOL)override{return E_NOTIMPL;}
    HRESULT STDMETHODCALLTYPE DAdvise(FORMATETC*,DWORD,IAdviseSink*,DWORD*)override{return OLE_E_ADVISENOTSUPPORTED;}
    HRESULT STDMETHODCALLTYPE DUnadvise(DWORD)override{return OLE_E_ADVISENOTSUPPORTED;}
    HRESULT STDMETHODCALLTYPE EnumDAdvise(IEnumSTATDATA**)override{return OLE_E_ADVISENOTSUPPORTED;}
};
}
