// SPDX-License-Identifier: GPL-2.0-only
// 仅离线实验。直接使用内存 IDataObject，不打开、读取或更改系统剪贴板。
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#define UNICODE
#define _UNICODE
#include <windows.h>
#include <wtsapi32.h>
#include <sddl.h>
#include <userenv.h>
#include <tlhelp32.h>
#include <shlobj.h>
#include <bcrypt.h>
#include <wrl.h>
#include <algorithm>
#include <array>
#include <memory>
#include <span>
#include <string>
#include <utility>
#ifndef NC_EMBEDDED
#include "pin.h"
#endif
#include "identity.h"
#include "channel.h"
#include "virtual.h"
#include "copied.h"
#include <thread>
#include <vector>
#include <atomic>
#include <cstdio>
#include <stdexcept>
namespace nc {
bool ours=true;
bool own(){return ours;}
void check(bool ok,int line){
    if(!ok)throw std::runtime_error(std::to_string(line));
}
#define CHECK(v) check((v),__LINE__)
enum class Mode { Normal, BadSha, BadType, ShortBody, Oversize, Close, Denied, WrongSize, Truncated };
std::vector<BYTE> sample(DWORD n){
    std::vector<BYTE> result(n,0x20);
    memcpy(result.data(),"%PDF-1.7\n",9);
    memcpy(result.data()+n-6,"%%EOF\n",6);
    return result;
}
// 客户端只返回合成数据，覆盖跨管道缓冲区、摘要不符、截断及提前退出。
void client(HANDLE f,Mode mode,const std::vector<BYTE>& body,std::atomic<int>& requests){
    Handle pipe(f);
    DWORD n=0;
    BYTE v=0;
    if(!ReadFile(f,&v,1,&n,nullptr)||n!=1||v!='F')return;
    DWORD index=0;
    if(!ReadFile(f,&index,4,&n,nullptr)||n!=4||index!=0)return;
    ++requests;
    if(mode==Mode::Close)return;
    Hash digest{};
    if(!hash(body,digest))return;
    BYTE h[8]={'D','A','T','2'};
    DWORD size=mode==Mode::Oversize?maxBytes+1:static_cast<DWORD>(body.size());
    if(mode==Mode::WrongSize)++size;
    if(mode==Mode::BadSha)digest[9]^=1;
    memcpy(h+4,&size,4);
    if(!WriteFile(f,h,3,&n,nullptr)||!WriteFile(f,h+3,5,&n,nullptr))return;
    if(mode==Mode::ShortBody){WriteFile(f,body.data(),77,&n,nullptr);return;}
    if(mode!=Mode::Oversize && mode!=Mode::WrongSize && !WriteFile(f,body.data(),size,&n,nullptr))return;
    if(!WriteFile(f,digest.data(),32,&n,nullptr))return;
    if(ReadFile(f,&v,1,&n,nullptr) && n==1 && v=='V')ReadFile(f,&v,1,&n,nullptr);
}
struct Medium{
    STGMEDIUM m{};
    ~Medium(){ReleaseStgMedium(&m);}
};
struct Waiter{
    Channel& server;
    std::thread thread;
    ~Waiter(){server.disconnect();thread.join();}
};
void run(Identity& i,Mode mode,bool sized,DWORD size){
    auto body=sample(size);
    if(mode==Mode::BadType)body[0]='X';
    if(mode==Mode::Truncated)body[size-2]='X';
    Handle stop(CreateEventW(nullptr,TRUE,FALSE,nullptr));
    Channel c(i,stop.h);
    CHECK(c.create());
    Handle f(CreateFileW(i.pipe.c_str(),GENERIC_READ|FILE_WRITE_DATA|SYNCHRONIZE,0,nullptr,OPEN_EXISTING,
        SECURITY_SQOS_PRESENT|SECURITY_IDENTIFICATION,nullptr));
    CHECK(f && c.accept());
    c.until=GetTickCount64()+20000;c.files.push_back({1,sized?size:MAXDWORD});
    CHECK(c.arm());
    std::atomic<int> count{0};
    Waiter peer{c,std::thread(client,std::exchange(f.h,nullptr),mode,std::cref(body),std::ref(count))};
    auto source=Microsoft::WRL::Make<Source>();
    CHECK(source && source->init(c));
    ComPtr<IEnumFORMATETC> formats;
    CHECK(SUCCEEDED(source->EnumFormatEtc(DATADIR_GET,&formats)));
    FORMATETC fm{};ULONG total=0;
    while(formats->Next(1,&fm,nullptr)==S_OK){CHECK(fm.cfFormat!=CF_HDROP);total++;}
    CHECK(total==7);
    auto other=source->f[1]; other.lindex=1;
    CHECK(source->QueryGetData(&other)==DV_E_LINDEX);
    other.lindex=0;other.tymed=TYMED_HGLOBAL;
    CHECK(source->QueryGetData(&other)==DV_E_TYMED);
    Medium fd;
    CHECK(source->GetData(source->f,&fd.m)==S_OK);
    auto group=static_cast<FILEGROUPDESCRIPTORW*>(GlobalLock(fd.m.hGlobal));
    CHECK(group && group->cItems==1);
    const auto& desc=group->fgd[0];
    CHECK(((desc.dwFlags&FD_FILESIZE)!=0)==sized && desc.nFileSizeLow==(sized?size:0));
    std::wstring name=desc.cFileName;
    CHECK(name.starts_with(L"NekoClip-")&&name.ends_with(L".pdf")&&name.find_first_of(L"\\/:")==std::wstring::npos);
    GlobalUnlock(fd.m.hGlobal);
    for(unsigned k=2;k<7;k++){
        Medium attr;
        CHECK(source->GetData(&source->f[k],&attr.m)==S_OK);
        auto n=static_cast<DWORD*>(GlobalLock(attr.m.hGlobal));
        CHECK(n && *n==((k==3||k==4)?0U:1U));GlobalUnlock(attr.m.hGlobal);
    }
    Medium data;
    CHECK(source->GetData(&source->f[1],&data.m)==S_OK);
    IStream* in=data.m.pstm;
    ComPtr<IStream> clone;
    CHECK(in->Clone(&clone)==S_OK);
    CHECK(in->Seek({},STREAM_SEEK_SET,nullptr)==S_OK);
    CHECK(in->Read(nullptr,0,nullptr)==S_OK);
    STATSTG stat{};
    if(sized)CHECK(in->Stat(&stat,STATFLAG_NONAME)==S_OK && stat.cbSize.QuadPart==size);
    CHECK(count==0);
    if(mode==Mode::Denied){
        source->permit->revoke();
        BYTE b{};
        CHECK(clone->Read(&b,1,nullptr)==STG_E_REVERTED && !count);
        return;
    }
    BYTE start[9]{};ULONG got=0;
    if(mode!=Mode::Normal){
        CHECK(FAILED(in->Read(start,9,&got)) && !got && count==1);
        source->permit->revoke();
        return;
    }
    if(!sized)CHECK(in->Stat(&stat,STATFLAG_NONAME)==S_OK&&stat.cbSize.QuadPart==size);
    CHECK(in->Read(start,9,&got)==S_OK && got==9 && !memcmp(start,body.data(),9));
    CHECK(count==1);
    ComPtr<IStream> sink;
    CHECK(SUCCEEDED(CreateStreamOnHGlobal(nullptr,TRUE,&sink)));
    ULARGE_INTEGER asked{},taken{},out{};
    asked.QuadPart=size;
    CHECK(clone->CopyTo(sink.Get(),asked,&taken,&out)==S_OK && taken.QuadPart==size && out.QuadPart==size);
    HGLOBAL mem=nullptr;
    CHECK(SUCCEEDED(GetHGlobalFromStream(sink.Get(),&mem)));
    auto p=GlobalLock(mem);CHECK(p&&!memcmp(p,body.data(),size));GlobalUnlock(mem);
    CHECK(clone->Read(start,1,&got)==S_FALSE&&!got);
    LARGE_INTEGER end{};end.QuadPart=-6;
    CHECK(in->Seek(end,STREAM_SEEK_END,nullptr)==S_OK);
    CHECK(in->Read(start,9,&got)==S_FALSE&&got==6&&!memcmp(start,"%%EOF\n",6));
    CHECK(count==1);
    ours=false;
    CHECK(FAILED(in->Read(start,1,&got))&&!got);
    ours=true;
    auto retained=source->permit->cached[0].lock();CHECK(retained&&retained->size==size);
    source->permit->revoke();
    CHECK(!retained->size&&!retained->data && clone->Read(start,1,&got)==STG_E_REVERTED);
}
// 多条目独立取用，同一个索引的克隆必须共享缓存和撤销状态。
void multi(Identity& i){
    Handle stop(CreateEventW(nullptr,TRUE,FALSE,nullptr));
    Channel c(i,stop.h);CHECK(c.create());
    Handle pipe(CreateFileW(i.pipe.c_str(),GENERIC_READ|FILE_WRITE_DATA|SYNCHRONIZE,0,nullptr,OPEN_EXISTING,
        SECURITY_SQOS_PRESENT|SECURITY_IDENTIFICATION,nullptr));
    CHECK(pipe&&c.accept());c.until=GetTickCount64()+20000;
    c.files={{1,1811},{5,MAXDWORD},{15,0}};CHECK(c.arm());
    std::atomic<int> seen{0};
    Waiter clientSide{c,std::thread([f=std::exchange(pipe.h,nullptr),&seen]{
        Handle guard(f);
        DWORD n=0;
        for(DWORD expected:{1u,0u,2u}){
            BYTE request[5]{};if(!ReadFile(f,request,5,&n,nullptr)||n!=5||request[0]!='F'||load32(request+1)!=expected)return;
            ++seen;
            auto bytes=expected==0?sample(1811):std::vector<BYTE>{};
            if(expected==1){bytes.resize(170031,0x83);memcpy(bytes.data(),"PK\3\4",4);}
            DWORD size=static_cast<DWORD>(bytes.size());
            Hash digest{};
            Digest sha;
            if((size&&!sha.update(bytes.data(),size))||!sha.finish(digest))return;
            BYTE header[8]{'D','A','T','2'};memcpy(header+4,&size,4);
            if(!WriteFile(f,header,sizeof header,&n,nullptr))return;
            if(size&&!WriteFile(f,bytes.data(),size,&n,nullptr))return;
            if(!WriteFile(f,digest.data(),32,&n,nullptr))return;
            BYTE v{};if(!ReadFile(f,&v,1,&n,nullptr)||n!=1||v!='V')return;
        }
        BYTE v{};ReadFile(f,&v,1,&n,nullptr);
    })};
    auto src=Microsoft::WRL::Make<Source>();CHECK(src&&src->init(c));
    Medium desc;CHECK(src->GetData(&src->f[0],&desc.m)==S_OK);
    auto group=static_cast<FILEGROUPDESCRIPTORW*>(GlobalLock(desc.m.hGlobal));
    CHECK(group && group->cItems==3 && group->fgd[0].nFileSizeLow==1811);
    CHECK(std::wstring(group->fgd[1].cFileName).ends_with(L"-002.zip"));
    CHECK(!(group->fgd[1].dwFlags&FD_FILESIZE)&&(group->fgd[2].dwFlags&FD_FILESIZE));
    GlobalUnlock(desc.m.hGlobal);
    auto fmt=src->f[1];fmt.lindex=3;CHECK(src->QueryGetData(&fmt)==DV_E_LINDEX);
    fmt.lindex=-2;CHECK(src->QueryGetData(&fmt)==DV_E_LINDEX);
    Medium streams[3];
    for(LONG idx=0;idx<3;idx++){fmt.lindex=idx;CHECK(src->GetData(&fmt,&streams[idx].m)==S_OK);}
    CHECK(!seen);
    ULONG got=0;BYTE buf[12]{};
    CHECK(streams[1].m.pstm->Read(buf,4,&got)==S_OK&&got==4&&!memcmp(buf,"PK\3\4",4));
    LARGE_INTEGER mid{};mid.QuadPart=65531;
    CHECK(streams[1].m.pstm->Seek(mid,STREAM_SEEK_SET,nullptr)==S_OK);
    CHECK(streams[1].m.pstm->Read(buf,12,&got)==S_OK&&got==12&&buf[11]==0x83&&seen==1);
    CHECK(streams[0].m.pstm->Read(buf,5,&got)==S_OK&&got==5&&!memcmp(buf,"%PDF-",5)&&seen==2);
    CHECK(streams[2].m.pstm->Read(buf,1,&got)==S_FALSE&&!got&&seen==3);
    src->permit->revoke();CHECK(streams[1].m.pstm->Read(buf,1,&got)==STG_E_REVERTED);
}
void pathPolicy(){
    DWORD id=0;
    CHECK(supportedPath(L"E:\\文档\\测试.PDF",id)&&id==1);
    CHECK(supportedPath(L"E:\\文件\\图片.JPEG",id)&&id==8);
    for(auto bad:{L"\\\\host\\a.pdf",L"C:\\x.pdf:secret.pdf",L"file:///D:/a.txt",L"D:\\..\\x.pdf",
        L"D:\\a.exe",L"D:\\a.pdf.lnk",L"\\\\?\\C:\\a.pdf",L"D:\\x\\abc.pdf ",L"D:\\x\\a.pdf\\",L"C:relative.pdf"}){
        CHECK(!supportedPath(bad,id));
    }
    BYTE utf[]{0xf0,0x9f,0x8d,0x8e};
    Inspect valid(15);CHECK(valid.update(utf,2)&&!valid.valid()&&valid.update(utf+2,2)&&valid.valid());
    BYTE invalid[]{0xed,0xa0,0x82};Inspect invalidText(15);CHECK(!invalidText.update(invalid,3));
    Inspect split(1);
    const BYTE left[]="%PDF-1.7\n%%E \n",right[]="OF";
    CHECK(split.update(left,sizeof(left)-1)&&split.update(right,sizeof(right)-1)&&!split.valid());
    Inspect file(1);
    auto bytes=sample(52);CHECK(file.update(bytes.data(),49)&&file.update(bytes.data()+49,3)&&file.valid());
}
void interruptedWait(Identity& i){
    Handle stop(CreateEventW(nullptr,TRUE,FALSE,nullptr));
    Channel c(i,stop.h);
    CHECK(c.create());
    // 模拟通知线程已设置锁屏标记。被取消的等待必须能重新进入 accept。
    c.cancelled=true;
    CHECK(!c.accept()&&!c.quit);
    c.disconnect();
    CHECK(c.active());
    // DisconnectNamedPipe 后先由服务端重新等待，客户端等到可用实例出现再连接。
    Handle f;
    std::jthread open([&]{
        if(WaitNamedPipeW(i.pipe.c_str(),3000))
            f.reset(CreateFileW(i.pipe.c_str(),GENERIC_READ|FILE_WRITE_DATA|SYNCHRONIZE,0,nullptr,
                OPEN_EXISTING,SECURITY_SQOS_PRESENT|SECURITY_IDENTIFICATION,nullptr));
        if(!f)SetEvent(stop.h);
    });
    const bool accepted=c.accept();
    open.join();
    CHECK(f&&accepted);
    CHECK(SetEvent(stop.h)&&!c.active());
}
int tests(){
    Identity i;
    CHECK(i.init());
    i.pid=GetCurrentProcessId();
    i.plugin.reset(OpenProcess(SYNCHRONIZE,FALSE,i.pid));CHECK(bool(i.plugin));
    i.pipe=LR"(\\.\pipe\NekoClip.ObjectTest.)"+std::to_wstring(i.pid);
    const auto ms=GetTickCount64();
    interruptedWait(i);
    multi(i);
    pathPolicy();
    int count=3;
    for(bool known:{false,true}){
        for(DWORD size:std::array<DWORD,4>{1811,65573,1048583,17*1024*1024+31}){
            run(i,Mode::Normal,known,size);count++;
        }
        for(auto m:{Mode::BadSha,Mode::BadType,Mode::ShortBody,Mode::Oversize,Mode::Close,Mode::Denied,Mode::Truncated}){
            run(i,m,known,1811);count++;
        }
    }
    run(i,Mode::WrongSize,true,1811);count++;
    printf("{\"cases\":%d,\"ms\":%llu,\"maxBytes\":%lu,\"systemClipboard\":false}\n",count,GetTickCount64()-ms,maxBytes);
    return 0;
}
}
int wmain(){
    try{return nc::tests();}catch(const std::exception& ex){fprintf(stderr,"校验失败，行 %s\n",ex.what());return 1;}
}
