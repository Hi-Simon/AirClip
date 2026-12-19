// SPDX-License-Identifier: GPL-2.0-only
#pragma once
// 只为本登录会话内的一份发布程序服务。测试构建使用单独的容器和摘要。
namespace nc {
using Hash = std::array<BYTE,32>;
// XPC DATA 的字典长度字段为 32 位，包含 44 字节固定字段与四字节对齐。
constexpr DWORD maxBytes=(MAXDWORD&~3u)-44u;
constexpr DWORD maxItems=1024;
constexpr DWORD blockSize=65536;
constexpr DWORD lifeMs=120000;
constexpr DWORD readMs=39000;
constexpr wchar_t marker[]=L"NekoClip.Files.2";
struct Handle {
    HANDLE h{};
    explicit Handle(HANDLE value=nullptr):h(value){}
    Handle(const Handle&)=delete;
    Handle& operator=(const Handle&)=delete;
    ~Handle(){reset();}
    explicit operator bool() const {return h && h!=INVALID_HANDLE_VALUE;}
    void reset(HANDLE next=nullptr){if(*this)CloseHandle(h);h=next;}
};
bool hash(std::span<const BYTE> bytes,Hash& out){
    BCRYPT_ALG_HANDLE alg=nullptr;
    if(!BCRYPT_SUCCESS(BCryptOpenAlgorithmProvider(&alg,BCRYPT_SHA256_ALGORITHM,nullptr,0)))return false;
    const bool ok=bytes.size()<=MAXDWORD && BCRYPT_SUCCESS(BCryptHash(alg,nullptr,0,
        const_cast<BYTE*>(bytes.data()),static_cast<ULONG>(bytes.size()),out.data(),static_cast<ULONG>(out.size())));
    BCryptCloseAlgorithmProvider(alg,0);
    return ok;
}
bool unlocked(){
    HDESK d=OpenInputDesktop(0,FALSE,DESKTOP_READOBJECTS);
    if(!d)return false;
    DWORD n=0;
    wchar_t name[32]{};
    const bool ok=GetUserObjectInformationW(d,UOI_NAME,name,sizeof(name),&n) && !_wcsicmp(name,L"Default");
    CloseDesktop(d);
    return ok;
}
struct Identity {
    alignas(void*) BYTE user[512]{};
    DWORD session{},pid{};
    Handle plugin;
    PSID sid{};
    PSECURITY_DESCRIPTOR descriptor{};
    SECURITY_ATTRIBUTES access{sizeof(SECURITY_ATTRIBUTES),nullptr,FALSE};
    std::wstring pipe;
    std::wstring eventName;
    ~Identity(){
        if(descriptor)LocalFree(descriptor);
        if(sid)FreeSid(sid);
    }
    PSID me()const{return reinterpret_cast<const TOKEN_USER*>(user)->User.Sid;}
    bool init(){
        DWORD n=0,ac=0;
        TOKEN_ELEVATION elevated{};
        auto self=GetCurrentProcessToken();
        if(!GetTokenInformation(self,TokenUser,user,sizeof(user),&n) ||
           !GetTokenInformation(self,TokenElevation,&elevated,sizeof(elevated),&n)||elevated.TokenIsElevated ||
           !GetTokenInformation(self,TokenIsAppContainer,&ac,sizeof(ac),&n)||ac ||
           !ProcessIdToSessionId(GetCurrentProcessId(),&session)||!session)return false;
#ifdef NC_EMBEDDED
        // 仅供同进程使用。仍限制同一 Windows 用户、会话和 PID。
        pid=GetCurrentProcessId();
        plugin.reset(OpenProcess(SYNCHRONIZE,FALSE,pid));
        LPWSTR who=nullptr;
        if(!plugin||!ConvertSidToStringSidW(me(),&who))return false;
        auto dacl=std::wstring(L"D:P(A;;0x12008b;;;")+who+L")";
        LocalFree(who);
        pipe=LR"(\\.\pipe\NekoClip.Files.2.)"+std::to_wstring(session)+L"."+std::to_wstring(pid);
#else
        auto profile=std::wstring(L"nekodrop.module.")+pluginId;
        if(FAILED(DeriveAppContainerSidFromAppContainerName(profile.c_str(),&sid)))return false;
        LPWSTR who=nullptr,package=nullptr;
        if(!ConvertSidToStringSidW(me(),&who))return false;
        if(!ConvertSidToStringSidW(sid,&package)){LocalFree(who);return false;}
        // 低完整性标签只用于本实例的管道。客户端仅能读取、写入数据，不授予创建实例的权限。
        auto dacl=std::wstring(L"D:P(A;;0x12008b;;;")+who+L")(A;;0x12008b;;;"+package+L")S:(ML;;NW;;;LW)";
        eventName=std::wstring(L"Local\\NekoClip.Files.Stop.2.")+who+L"."+pluginId;
        LocalFree(who);LocalFree(package);
        #endif
        if(!ConvertStringSecurityDescriptorToSecurityDescriptorW(dacl.c_str(),SDDL_REVISION_1,&descriptor,nullptr))return false;
        access.lpSecurityDescriptor=descriptor;
        return true;
    }
#ifndef NC_EMBEDDED
    bool isolated(HANDLE p)const{
        Handle token;
        if(!OpenProcessToken(p,TOKEN_QUERY,&token.h))return false;
        DWORD ac=0,n=0;
        alignas(void*) BYTE data[512]{};
        if(!GetTokenInformation(token.h,TokenIsAppContainer,&ac,sizeof(ac),&n)||!ac ||
           !GetTokenInformation(token.h,TokenUser,data,sizeof(data),&n)||
           !EqualSid(reinterpret_cast<TOKEN_USER*>(data)->User.Sid,me())||
           !GetTokenInformation(token.h,TokenAppContainerSid,data,sizeof(data),&n))return false;
        auto app=reinterpret_cast<TOKEN_APPCONTAINER_INFORMATION*>(data)->TokenAppContainer;
        return app && EqualSid(app,sid);
    }
    bool program(HANDLE p)const{
        wchar_t path[2048]{};
        DWORD n=static_cast<DWORD>(std::size(path));
        if(!QueryFullProcessImageNameW(p,0,path,&n))return false;
        auto suffix=std::wstring(L"\\plugins\\")+pluginId+L"\\"+pluginName;
        if(n<=suffix.size() || _wcsicmp(path+n-suffix.size(),suffix.c_str()))return false;
        Handle file(CreateFileW(path,GENERIC_READ,FILE_SHARE_READ|FILE_SHARE_DELETE,nullptr,OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,nullptr));
        BY_HANDLE_FILE_INFORMATION info{};
        if(!file||!GetFileInformationByHandle(file.h,&info)||info.nFileSizeHigh||info.nFileSizeLow!=programLength ||
           (info.dwFileAttributes&(FILE_ATTRIBUTE_REPARSE_POINT|FILE_ATTRIBUTE_DIRECTORY)))return false;
        Handle map(CreateFileMappingW(file.h,nullptr,PAGE_READONLY,0,0,nullptr));
        if(!map)return false;
        auto view=static_cast<const BYTE*>(MapViewOfFile(map.h,FILE_MAP_READ,0,0,info.nFileSizeLow));
        if(!view)return false;
        Hash digest{};
        bool matches=hash({view,info.nFileSizeLow},digest)&&digest==programSha;
        UnmapViewOfFile(view);
        return matches;
    }
    // 只遍历一次进程快照。后续以进程句柄等待插件结束。
    bool find(){
        Handle snapshot(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0));
        PROCESSENTRY32W item{};
        item.dwSize=sizeof(item);
        if(!snapshot||!Process32FirstW(snapshot.h,&item))return false;
        do{
            DWORD where=0;
            if(_wcsicmp(item.szExeFile,pluginName) || !ProcessIdToSessionId(item.th32ProcessID,&where)||where!=session)continue;
            Handle p(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION|SYNCHRONIZE,FALSE,item.th32ProcessID));
            if(!p||!isolated(p.h)||!program(p.h)||WaitForSingleObject(p.h,0)!=WAIT_TIMEOUT)continue;
            if(plugin)return false;
            pid=item.th32ProcessID;
            std::swap(plugin.h,p.h);
        }while(Process32NextW(snapshot.h,&item));
        if(!plugin)return false;
        pipe=LR"(\\.\pipe\NekoClip.Files.2.)"+std::to_wstring(session)+L"."+std::to_wstring(pid);
        return true;
    }
#endif
    bool matches(HANDLE connection)const{
        DWORD actual=0,where=0;
        return GetNamedPipeClientProcessId(connection,&actual) && actual==pid &&
            GetNamedPipeClientSessionId(connection,&where) && where==session &&
            WaitForSingleObject(plugin.h,0)==WAIT_TIMEOUT;
    }
};
}
