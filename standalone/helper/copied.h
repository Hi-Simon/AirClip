// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include <shellapi.h>
// 反向文件提供器。只接受管道传入的剪贴板序号，不接受路径、句柄、文件名或偏移量。
namespace nc {
struct Folder;
struct Selection{
    std::shared_ptr<Folder> folder;
    std::wstring path;
    File meta{};
    BY_HANDLE_FILE_INFORMATION info{};
    bool used{};
    ~Selection(){if(!path.empty())SecureZeroMemory(path.data(),path.size()*sizeof(wchar_t));}
};
bool safePath(const std::wstring& path){
    if(path.size()<4||path[1]!=L':'||path[2]!=L'\\'||
       !((path[0]>=L'a'&&path[0]<=L'z')||(path[0]>=L'A'&&path[0]<=L'Z'))||
       path.find_first_of(L":/*?\"<>|",2)!=std::wstring::npos)return false;
    size_t start=3;
    while(start<path.size()){
        auto slash=path.find(L'\\',start);
        auto end=slash==std::wstring::npos?path.size():slash;
        if(end==start||path[end-1]==L'.'||path[end-1]==L' ')return false;
        if(end==path.size())break;
        start=end+1;
    }
    return start<path.size() && path.size()<=32767 &&
        std::none_of(path.begin(),path.end(),[](wchar_t c){return c<32;});
}
bool supportedPath(const std::wstring& path, DWORD& kind){
    if(!safePath(path))return false;
    auto start=path.rfind(L'\\')+1;
    auto dot=path.rfind(L'.');
    if(dot==std::wstring::npos||dot<start||dot+1==path.size())return false;
    auto ext=path.c_str()+dot+1;
    if(!_wcsicmp(ext,L"jpeg"))ext=L"jpg";
    for(DWORD i=0;i<std::size(kinds);i++){
        if(!_wcsicmp(ext,kinds[i].ext)){kind=i+1;return true;}
    }
    return false;
}
bool localPath(const std::wstring& path,bool* directory=nullptr){
    if(!safePath(path))return false;
    wchar_t root[]={path[0],L':',L'\\',0};
    if(GetDriveTypeW(root)!=DRIVE_FIXED)return false;
    // 先检查各级目录，避免跟随联接、符号链接、网络共享和云端占位项。
    for(size_t start=3;;){
        auto end=path.find(L'\\',start);
        DWORD attr=GetFileAttributesW(path.substr(0,end).c_str());
        if(attr==INVALID_FILE_ATTRIBUTES ||
            (attr&(FILE_ATTRIBUTE_REPARSE_POINT|FILE_ATTRIBUTE_OFFLINE|FILE_ATTRIBUTE_SYSTEM|
                   FILE_ATTRIBUTE_DEVICE|FILE_ATTRIBUTE_RECALL_ON_OPEN|FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)))return false;
        if(end==std::wstring::npos){
            if(!directory)return !(attr&FILE_ATTRIBUTE_DIRECTORY);
            *directory=(attr&FILE_ATTRIBUTE_DIRECTORY)!=0;
            return true;
        }
        if(!(attr&FILE_ATTRIBUTE_DIRECTORY))return false;
        start=end+1;
    }
}
bool exactPath(HANDLE h,const std::wstring& path){
    auto actual=std::wstring(path.size()+5,L'\0');
    auto n=GetFinalPathNameByHandleW(h,actual.data(),static_cast<DWORD>(actual.size()),FILE_NAME_NORMALIZED|VOLUME_NAME_DOS);
    return n==path.size()+4&&actual.starts_with(L"\\\\?\\")&&!_wcsicmp(actual.c_str()+4,path.c_str());
}
bool sameInfo(const BY_HANDLE_FILE_INFORMATION& old,const BY_HANDLE_FILE_INFORMATION& info){
    return old.dwVolumeSerialNumber==info.dwVolumeSerialNumber && old.nFileIndexLow==info.nFileIndexLow &&
        old.nFileIndexHigh==info.nFileIndexHigh && old.nFileSizeLow==info.nFileSizeLow &&
        old.nFileSizeHigh==info.nFileSizeHigh && old.dwFileAttributes==info.dwFileAttributes &&
        CompareFileTime(&old.ftLastWriteTime,&info.ftLastWriteTime)==0;
}
bool matchFile(Selection& entry,Handle& file,bool contents){
    if(!localPath(entry.path))return false;
    file.reset(CreateFileW(entry.path.c_str(),contents?GENERIC_READ:FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ,nullptr,OPEN_EXISTING,FILE_FLAG_OPEN_REPARSE_POINT|FILE_FLAG_SEQUENTIAL_SCAN,nullptr));
    BY_HANDLE_FILE_INFORMATION info{};
    if(!file||GetFileType(file.h)!=FILE_TYPE_DISK||!GetFileInformationByHandle(file.h,&info)||
       info.nFileSizeHigh||info.nFileSizeLow>maxBytes||
       (info.dwFileAttributes&(FILE_ATTRIBUTE_REPARSE_POINT|FILE_ATTRIBUTE_DIRECTORY|FILE_ATTRIBUTE_OFFLINE|
        FILE_ATTRIBUTE_SYSTEM|FILE_ATTRIBUTE_DEVICE|FILE_ATTRIBUTE_RECALL_ON_OPEN|FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)))return false;
    // 防止路径检查后被替换、换盘、短路径别名指向另一个文件。
    if(!exactPath(file.h,entry.path))return false;
    if(contents)return sameInfo(entry.info,info);
    entry.info=info;
    entry.meta.size=info.nFileSizeLow;
    return entry.meta.valid();
}
#include "folder.h"
bool explorerOwner(){
    DWORD pid=0;
    auto owner=GetClipboardOwner();
    if(!owner||!GetWindowThreadProcessId(owner,&pid)||!pid)return false;
    Handle p(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,FALSE,pid));
    wchar_t path[MAX_PATH]{},root[MAX_PATH]{};
    DWORD n=MAX_PATH;
    if(!p||!QueryFullProcessImageNameW(p.h,0,path,&n))return false;
    const auto count=GetWindowsDirectoryW(root,MAX_PATH);
    return count && count<MAX_PATH && !_wcsicmp(path,(std::wstring(root)+L"\\explorer.exe").c_str());
}
// 从不通知 Explorer 已完成 MOVE，也从不改动本机 Preferred DropEffect。
bool remoteCopy(DWORD effect){
    return effect==DROPEFFECT_COPY||effect==DROPEFFECT_MOVE||effect==(DROPEFFECT_COPY|DROPEFFECT_LINK);
}
bool allowFiles(){
    // 资源管理器可同时提供虚拟文件描述。只解析由 explorer.exe 发布的真实 CF_HDROP。
    if(!IsClipboardFormatAvailable(CF_HDROP)||IsClipboardFormatAvailable(CF_UNICODETEXT)||!explorerOwner())return false;
    const wchar_t* excluded[]={marker,L"NekoClip.RemoteText.v1",L"ExcludeClipboardContentFromMonitorProcessing",
        L"Clipboard Viewer Ignore",L"KeePassExcludeFromClipboardHistory",L"KeePassXC.Password",
        L"org.nspasteboard.ConcealedType",L"org.nspasteboard.TransientType",L"1Password"};
    for(auto text:excluded){
        auto fmt=RegisterClipboardFormatW(text);
        if(!fmt||IsClipboardFormatAvailable(fmt))return false;
    }
    const wchar_t* flags[]={L"CanIncludeInClipboardHistory",L"CanUploadToCloudClipboard",L"Preferred DropEffect"};
    for(unsigned i=0;i<3;++i){
        auto fmt=RegisterClipboardFormatW(flags[i]);if(!fmt)return false;
        if(!IsClipboardFormatAvailable(fmt)){if(i==2)return false;continue;}
        auto block=GetClipboardData(fmt);if(!block||GlobalSize(block)<4)return false;
        auto p=static_cast<const BYTE*>(GlobalLock(block));
        if(!p)return false;
        DWORD v=load32(p);GlobalUnlock(block);
        if(i==2?!remoteCopy(v):v!=1)return false;
    }
    return true;
}
bool collectItems(std::vector<Selection>& entries,HDROP h){
    if(!h)return false;
    UINT count=DragQueryFileW(h,0xffffffffu,nullptr,0);
    if(!count||count>maxItems)return false;
    entries.resize(count);
    for(UINT i=0;i<count;++i){
        UINT len=DragQueryFileW(h,i,nullptr,0);
        if(!len||len>32767)return false;
        auto& item=entries[i];item.path.resize(len+1);
        if(DragQueryFileW(h,i,item.path.data(),len+1)!=len)return false;
        item.path.resize(len);
        if(!safePath(item.path))return false;
        supportedPath(item.path,item.meta.kind); // 无扩展名的文件夹在释放剪贴板锁后确认
    }
    return true;
}
bool selected(std::vector<Selection>& entries,DWORD seq){
    if(GetClipboardSequenceNumber()!=seq||!OpenClipboard(nullptr))return false;
    struct Close{~Close(){CloseClipboard();}} close;
    if(GetClipboardSequenceNumber()!=seq||!allowFiles())return false;
    return collectItems(entries,static_cast<HDROP>(GetClipboardData(CF_HDROP)))&&GetClipboardSequenceNumber()==seq;
}
// 只有经过文件序号、身份与类型校验的 RESOLVE 才会打开正文。内容验证失败时不交付摘要。
template<class Current>
bool sendFile(Channel& c,Selection& entry,Current current){
    Handle file;
    if(entry.used||(!entry.folder&&!matchFile(entry,file,true)))return false;
    entry.used=true;
    Scratch work(!entry.folder);
    auto buf=work.data.get();
    if(!entry.folder&&!buf)return false;
    auto live=[&]{return c.active() && current() && unlocked();};
    Digest sha;Hash digest{};
    Inspect check(entry.meta.kind);
    BYTE start='D';
    if(!live()||!c.transfer(true,&start,1,GetTickCount64()+readMs))return false;
    if(entry.folder){
        auto push=[&](BYTE* p,DWORD n){
            return check.update(p,n)&&sha.update(p,n)&&c.transfer(true,p,n,GetTickCount64()+readMs);
        };
        if(!streamFolder(*entry.folder,live,push))return false;
    }else for(DWORD left=entry.meta.size;left;){
        DWORD n=0;
        auto take=std::min(left,blockSize);
        if(!live()||!ReadFile(file.h,buf,take,&n,nullptr)||n!=take||
            !check.update(buf,n)||(left==entry.meta.size && !check.valid(false))||
            !sha.update(buf,n)||!live()||
            !c.transfer(true,buf,n,GetTickCount64()+readMs))return false;
        left-=n;
    }
    BYTE ack{};
    return live()&&check.valid()&&sha.finish(digest)&&
        c.transfer(true,digest.data(),static_cast<DWORD>(digest.size()),GetTickCount64()+readMs)&&
        c.transfer(false,&ack,1,GetTickCount64()+readMs)&&ack=='V';
}
template<class Current>
void sendSelection(Channel& c,std::vector<Selection>& entries,Current current){
    if(entries.empty()||entries.size()>maxItems)return;
    DWORD budget=maxItems;
    auto active=[&]{return c.active()&&current()&&unlocked();};
    for(auto& item:entries){
        if(!active()||!prepareItem(item,budget,active))return;
    }
    BYTE start[5]{'S'};
    DWORD count=static_cast<DWORD>(entries.size());memcpy(start+1,&count,4);
    if(!unlocked()||!c.transfer(true,start,sizeof start,GetTickCount64()+1800))return;
    for(auto& e:entries)
        if(!c.transfer(true,reinterpret_cast<BYTE*>(&e.meta),sizeof(File),GetTickCount64()+1800))return;
    for(DWORD i=0;i<count;++i){
        BYTE ask[5]{};
        if(!c.transfer(false,ask,5,GetTickCount64()+readMs)||ask[0]!='F')return;
        const auto id=load32(ask+1);
        if(id>=count||!sendFile(c,entries[id],current))return;
    }
}

void provideCopied(Channel& c,DWORD seq){
    if(!seq||!unlocked())return;
    std::vector<Selection> entries;
    if(!selected(entries,seq))return;
#ifdef NC_ONLY_PDF71_TEST
    if(entries.size()!=1 || _wcsicmp(entries[0].path.c_str(),NC_ONLY_PDF71_TEST))return;
#endif
    sendSelection(c,entries,[seq]{return GetClipboardSequenceNumber()==seq;});
}
}
