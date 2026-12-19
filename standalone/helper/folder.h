// SPDX-License-Identifier: GPL-2.0-only
#pragma once
// 引入点在 copied.h 的 nc 命名空间内。只保存当前选择的目录清单，正文按 RESOLVE 分块读取。
// ZIP STORE + 数据描述符。无临时文件、无压缩线程、无网络路径或隐式解压。
struct Member {
    Selection local;
    std::string name;
    DWORD offset{},crc{};
    bool directory{};
    ~Member(){if(!name.empty())SecureZeroMemory(name.data(),name.size());}
};
struct Folder{
    std::vector<Member> rows;
    ULONGLONG length=22; // EOCD
};
constexpr DWORD blockedAttrs=FILE_ATTRIBUTE_REPARSE_POINT|FILE_ATTRIBUTE_OFFLINE|FILE_ATTRIBUTE_HIDDEN|
    FILE_ATTRIBUTE_SYSTEM|FILE_ATTRIBUTE_DEVICE|FILE_ATTRIBUTE_RECALL_ON_OPEN|FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
bool memberName(const std::wstring& path,std::string& result){
    if(path.empty()||path.size()>32767)return false;
    auto n=WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,path.data(),static_cast<int>(path.size()),nullptr,0,nullptr,nullptr);
    if(n<=0||n>65535)return false;
    result.resize(n);
    if(WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,path.data(),static_cast<int>(path.size()),result.data(),n,nullptr,nullptr)!=n)return false;
    std::replace(result.begin(),result.end(),'\\','/');
    return true;
}
bool directoryHandle(Selection& entry,Handle& h,bool verify){
    bool dir=false;
    if(!localPath(entry.path,&dir)||!dir)return false;
    h.reset(CreateFileW(entry.path.c_str(),FILE_READ_ATTRIBUTES,FILE_SHARE_READ|FILE_SHARE_WRITE,
        nullptr,OPEN_EXISTING,FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT,nullptr));
    BY_HANDLE_FILE_INFORMATION info{};
    if(!h||!GetFileInformationByHandle(h.h,&info)||!(info.dwFileAttributes&FILE_ATTRIBUTE_DIRECTORY)||
       (info.dwFileAttributes&blockedAttrs)||!exactPath(h.h,entry.path))return false;
    if(verify)return sameInfo(info,entry.info);
    entry.info=info;
    return true;
}
struct Search {
    HANDLE value;
    ~Search(){if(value!=INVALID_HANDLE_VALUE)FindClose(value);}
};
template<class Current>
bool inventory(Folder& folder,const std::wstring& path,size_t prefix,unsigned depth,DWORD& budget,Current& current){
    // 限制的是目录项和栈深，防止超深目录或无效元数据拖住文件线程。
    if(depth>48||!budget||!current()||!safePath(path))return false;
    --budget;
    Member row;
    row.local.path=path;
    if(!localPath(path,&row.directory))return false;
    Handle guard;
    if(row.directory){
        if(!directoryHandle(row.local,guard,false))return false;
        row.local.meta.size=0;
    }else if(!supportedPath(path,row.local.meta.kind)||!matchFile(row.local,guard,false)
             ||(row.local.info.dwFileAttributes&blockedAttrs))return false;
    auto relative=path.substr(prefix);
    if(row.directory)relative.push_back(L'\\');
    if(!memberName(relative,row.name))return false;
    folder.length+=30+46+2*row.name.size()+row.local.meta.size+(row.directory?0:16);
    if(folder.length>maxBytes)return false;
    const auto index=folder.rows.size();
    folder.rows.push_back(row);
    if(!row.directory)return true;
    WIN32_FIND_DATAW item{};
    Search search{FindFirstFileExW((path+L"\\*").c_str(),FindExInfoBasic,&item,FindExSearchNameMatch,nullptr,0)};
    if(search.value==INVALID_HANDLE_VALUE)return GetLastError()==ERROR_FILE_NOT_FOUND;
    do{
        if(!wcscmp(item.cFileName,L".")||!wcscmp(item.cFileName,L".."))continue;
        if((item.dwFileAttributes&blockedAttrs)||!inventory(folder,path+L"\\"+item.cFileName,prefix,depth+1,budget,current))
            return false;
    }while(FindNextFileW(search.value,&item));
    return GetLastError()==ERROR_NO_MORE_FILES && directoryHandle(folder.rows[index].local,guard,true);
}
template<class Current>
bool prepareItem(Selection& item,DWORD& budget,Current& current){
    bool dir=false;
    if(!budget||!safePath(item.path)||!localPath(item.path,&dir))return false;
    if(!dir){
        --budget;
        Handle metadata;
        return supportedPath(item.path,item.meta.kind)&&matchFile(item,metadata,false);
    }
    auto archive=std::make_shared<Folder>();
    auto prefix=item.path.rfind(L'\\');
    if(prefix==std::wstring::npos||!inventory(*archive,item.path,prefix+1,0,budget,current))return false;
    item.meta={5,static_cast<DWORD>(archive->length)};
    item.folder=std::move(archive);
    return item.meta.valid();
}

constexpr auto crcTable=[]{
    std::array<DWORD,256> table{};
    DWORD start=0;
    for(auto& value:table){
        auto v=start++;
        for(int bit=0;bit<8;++bit)v=(v>>1)^((v&1u)?0xedb88320u:0u);
        value=v;
    }
    return table;
}();
struct ZipHeader{
    BYTE bytes[46]{};
    DWORD pos{};
    void u16(DWORD n){bytes[pos++]=static_cast<BYTE>(n);bytes[pos++]=static_cast<BYTE>(n>>8);}
    void u32(DWORD n){u16(n);u16(n>>16);}
};
template<class Current,class Write>
bool streamFolder(Folder& archive,Current current,Write write){
    if(archive.rows.empty()||archive.rows.size()>maxItems)return false;
    Scratch scratch;
    if(!scratch.data)return false;
    ULONGLONG written=0;
    auto put=[&](BYTE* p,DWORD n){
        if(!current()||written+n>archive.length||!write(p,n))return false;
        written+=n;return true;
    };
    auto header=[&](ZipHeader& h){return put(h.bytes,h.pos);};
    auto named=[&](ZipHeader& h,Member& row){
        return header(h)&&put(reinterpret_cast<BYTE*>(row.name.data()),static_cast<DWORD>(row.name.size()));
    };
    auto fields=[](ZipHeader& h,const Member& m,bool final){
        h.u16(20);h.u16(m.directory?0x800:0x808);h.u16(0); // UTF-8, STORE
        h.u16(0);h.u16(0x21); // 不传递本地时间
        h.u32(final?m.crc:0);
        h.u32(final?m.local.meta.size:0);h.u32(final?m.local.meta.size:0);
        h.u16(static_cast<DWORD>(m.name.size()));h.u16(0);
    };
    for(auto& row:archive.rows){
        if(!current())return false;
        Handle file;
        if(row.directory){
            if(!directoryHandle(row.local,file,true))return false;
        }else if(!matchFile(row.local,file,true))return false;
        row.offset=static_cast<DWORD>(written);
        ZipHeader local;local.u32(0x04034b50);fields(local,row,false);
        if(!named(local,row))return false;
        if(row.directory)continue;
        Inspect check(row.local.meta.kind);
        DWORD crc=MAXDWORD;
        for(DWORD left=row.local.meta.size;left;){
            auto buf=scratch.data.get();
            DWORD count=std::min(blockSize,left),got=0;
            if(!current()||!ReadFile(file.h,buf,count,&got,nullptr)||got!=count||
               !check.update(buf,count)||(left==row.local.meta.size&&!check.valid(false)))return false;
            for(DWORD j=0;j<count;++j)crc=crcTable[(crc^buf[j])&255]^(crc>>8);
            if(!put(buf,count))return false;
            left-=count;
        }
        if(!check.valid())return false;
        row.crc=crc^MAXDWORD;
        ZipHeader descriptor;descriptor.u32(0x08074b50);descriptor.u32(row.crc);
        descriptor.u32(row.local.meta.size);descriptor.u32(row.local.meta.size);
        if(!header(descriptor))return false;
    }
    DWORD start=static_cast<DWORD>(written);
    for(auto& row:archive.rows){
        ZipHeader h;h.u32(0x02014b50);h.u16(20);fields(h,row,true);
        h.u16(0);h.u16(0);h.u16(0);h.u32(row.directory?16:0);h.u32(row.offset);
        if(!named(h,row))return false;
    }
    auto total=static_cast<DWORD>(archive.rows.size());
    ZipHeader end;end.u32(0x06054b50);end.u16(0);end.u16(0);end.u16(total);end.u16(total);
    end.u32(static_cast<DWORD>(written)-start);end.u32(start);end.u16(0);
    return header(end)&&written==archive.length;
}
