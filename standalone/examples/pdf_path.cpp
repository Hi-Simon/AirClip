// SPDX-License-Identifier: GPL-2.0-only
// 仅供 pdf_path 调试示例。使用生产通道、数据对象和流，桌面登记操作只改下方内存标志。
#define NC_EMBEDDED
#include "../helper/transfer.h"
#include <atomic>

namespace nc {
enum Phase : unsigned { Ready=1, Owned=2, Read=4, Revoked=8, Failed=16 };
std::atomic<unsigned> phase{};
std::atomic<bool> requested{};
DWORD sampleSize{};
bool own(){return (phase.load() & Owned)!=0;}
struct MemoryTarget {
    ComPtr<IStream> stream;
    bool ready() const {return true;}
    bool publish(DWORD expected,Source* s) const {
        if(expected!=71 || !s || !s->permit)return false;
        phase|=Owned;
        return true;
    }
    bool wait(Channel& c,Source& source) {
        STGMEDIUM bytes{};
        if(source.GetData(&source.f[1],&bytes)!=S_OK)return false;
        stream.Attach(bytes.pstm);
        if(c.files[0].size!=MAXDWORD){
            STATSTG stat{};
            if(stream->Stat(&stat,STATFLAG_NONAME)!=S_OK || stat.cbSize.QuadPart!=sampleSize)return false;
        }
        // 预先取得文件描述和流。只有模拟消费方请求后才真正 Read。
        const auto limit=GetTickCount64()+5000;
        while(!requested.load()){
            if(WaitForSingleObject(c.ready.h,5)==WAIT_OBJECT_0)return true;
            if(GetTickCount64()>=limit)return false;
        }
        std::array<BYTE,16381> block{};
        ULONG pos=0;
        while(pos<sampleSize){
            ULONG got=0;
            if(FAILED(stream->Read(block.data(),static_cast<ULONG>(block.size()),&got)) ||
                !got || got>sampleSize-pos)return false;
            for(ULONG i=0;i<got;++i,++pos){
                const BYTE b=pos<9?"%PDF-1.7\n"[pos]:pos>=sampleSize-6?"%%EOF\n"[pos-(sampleSize-6)]:' ';
                if(b!=block[i])return false;
            }
        }
        phase|=Read;
        return WaitForSingleObject(c.ready.h,5000)==WAIT_OBJECT_0;
    }
    DWORD clear(){
        phase&=~Owned;
        BYTE sample=0;
        ULONG n=0;
        if(stream && stream->Read(&sample,1,&n)==STG_E_REVERTED && !n)phase|=Revoked;
        else phase|=Failed;
        return 73;
    }
};
// 由本机 Shell 为合成文件构造真正的多项 IDataObject。只在内存取 HDROP，不设置剪贴板。
bool fromShell(const std::wstring& name,std::vector<Selection>& entries){
    if(FAILED(OleInitialize(nullptr)))return false;
    struct End {~End(){OleUninitialize();}} end;
    struct Paths{
        PIDLIST_ABSOLUTE data[2]{};
        ~Paths(){for(auto p:data)if(p)ILFree(p);}
    } paths;
    PCUITEMID_CHILD children[2]{};
    ComPtr<IShellFolder> folder;
    for(int i=0;i<2;++i){
        paths.data[i]=ILCreateFromPathW((name+(i?L".csv":L".pdf")).c_str());
        if(!paths.data[i])return false;
        children[i]=ILFindLastID(paths.data[i]);
        if(!children[i])return false;
    }
    if(FAILED(SHBindToParent(paths.data[0],IID_PPV_ARGS(&folder),nullptr)))return false;
    ComPtr<IDataObject> source;
    if(FAILED(folder->GetUIObjectOf(nullptr,2,children,IID_IDataObject,nullptr,reinterpret_cast<void**>(source.GetAddressOf()))))return false;
    FORMATETC fmt{CF_HDROP,nullptr,DVASPECT_CONTENT,-1,TYMED_HGLOBAL};
    STGMEDIUM medium{};
    if(FAILED(source->GetData(&fmt,&medium)))return false;
    bool valid=medium.tymed==TYMED_HGLOBAL&&collectItems(entries,static_cast<HDROP>(medium.hGlobal));
    ReleaseStgMedium(&medium);
    return valid && entries.size()==2 && entries[0].path==name+L".pdf" && entries[1].path==name+L".csv";
}
// 只接受本次进程在自身编译目录生成的固定样本。
// 不打开系统剪贴板，不读取用户路径或从管道接受路径。
extern "C" int nc_test_send_files() noexcept {
    try{
        phase=0;Identity identity;
        if(!identity.init())return 1;
        Handle stop(CreateEventW(nullptr,TRUE,FALSE,nullptr));
        Channel c(identity,stop.h);
        if(!stop||!c.create())return 2;
        phase=Ready;
        if(!c.accept())return 3;
        BYTE req[12]{};
        if(!c.transfer(false,req,12,GetTickCount64()+2500)||memcmp(req,"NCS2",4)||load32(req+4)!=71||load32(req+8))return 4;
        wchar_t path[MAX_PATH]{};
        auto len=GetModuleFileNameW(nullptr,path,MAX_PATH);
        if(!len||len>=MAX_PATH)return 5;
        auto dir=std::wstring(path);
        dir.resize(dir.find_last_of(L'\\')+1);
        auto name=dir+L"NC-Synthetic-"+std::to_wstring(GetCurrentProcessId());
        std::vector<Selection> entries;
        if(!fromShell(name,entries))return 8;
        sendSelection(c,entries,[]{return true;});
        phase=Read;
        return entries[0].used&&entries[1].used?0:9;
    }catch(...){return 10;}
}
extern "C" unsigned nc_test_pdf_state() noexcept {return phase.load();}
extern "C" void nc_test_pdf_request() noexcept {requested=true;}
extern "C" int nc_test_pdf_run(DWORD size) noexcept {
    try {
        sampleSize=size;requested=false;phase=0;
        Identity identity;
        if(!identity.init() || FAILED(OleInitialize(nullptr)))return 1;
        struct Release { ~Release(){OleUninitialize();} } apartment;
        Handle stop(CreateEventW(nullptr,TRUE,FALSE,nullptr));
        Channel c(identity,stop.h);
        if(!stop || !c.create())return 2;
        phase=Ready;
        if(!c.accept())return 3;
        serve<MemoryTarget>(c);
        phase&=~Ready;
        return 0;
    }catch(...){return 4;}
}
}
