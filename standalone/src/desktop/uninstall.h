// SPDX-License-Identifier: GPL-2.0-only
#pragma once
// 仅供正式安装的独立版使用。便携副本、测试程序及更新探针都不能触发卸载。
namespace removal {
constexpr auto key=LR"(Software\Microsoft\Windows\CurrentVersion\Uninstall\AirClip)";
constexpr auto name=L"AirClip · 卸载";
constexpr unsigned released=42;
using Step=unsigned(*)(unsigned,const network::Route*);

inline std::wstring value(const wchar_t* field) {
    wchar_t buffer[520]{};
    DWORD bytes=sizeof(buffer);
    auto result=RegGetValueW(HKEY_CURRENT_USER,key,field,RRF_RT_REG_SZ|RRF_SUBKEY_WOW6464KEY,
                             nullptr,buffer,&bytes);
    if(result!=ERROR_SUCCESS||bytes!=(wcslen(buffer)+1)*sizeof(wchar_t))return {};
    return buffer;
}
inline bool file(const std::wstring& path){
    auto attr=GetFileAttributesW(path.c_str());
    return attr!=INVALID_FILE_ATTRIBUTES&&!(attr&(FILE_ATTRIBUTE_REPARSE_POINT|FILE_ATTRIBUTE_DIRECTORY|FILE_ATTRIBUTE_OFFLINE));
}
struct Setup {
    std::wstring dir,uninstaller,entry;
    bool legacy{};
    bool current(){
        // login::command 已检查当前程序路径下各级目录，拒绝网络盘、重解析点以及不规范路径。
        dir=value(L"InstallLocation");
        if(dir.empty()||login::command()!=L"\""+dir+L"\\AirClip.exe\" --tray")return false;
        uninstaller=dir+L"\\Uninstall.exe";
        const auto marker=dir+L"\\AirClip.install";
        if(!file(uninstaller)||!file(marker))return false;
        wchar_t package[64]{};
        GetPrivateProfileStringW(L"AirClip",L"Package",L"",package,64,marker.c_str());
        if(wcscmp(package,L"Desktop-stable-1")!=0)return false;
        legacy=GetPrivateProfileIntW(L"AirClip",L"ReleaseImage",0,marker.c_str())!=1;
        entry=L"\""+dir+L"\\AirClip.exe\" --uninstall";
        return true;
    }
};
// 增量更新只替换应用文件，不能覆写旧版 NSIS。只迁移完全匹配的本用户卸载入口。
inline void migrate() noexcept {
    try{
        Setup app;
        if(!app.current()||!app.legacy||value(L"UninstallString")!=L"\""+app.uninstaller+L"\"")return;
        HKEY registration{};
        if(RegOpenKeyExW(HKEY_CURRENT_USER,key,0,KEY_SET_VALUE|KEY_WOW64_64KEY,&registration)!=ERROR_SUCCESS)return;
        RegSetValueExW(registration,L"UninstallString",0,REG_SZ,reinterpret_cast<const BYTE*>(app.entry.c_str()),
                       static_cast<DWORD>((app.entry.size()+1)*sizeof(wchar_t)));
        RegCloseKey(registration);
    }catch(...){}
}

inline unsigned prepare(Step callback,unsigned mode) {
    Setup app;
    if(!app.current() || (mode==2)!=app.legacy || mode>2)return 0;
    if(app.legacy&&value(L"UninstallString")!=app.entry)return 0;
    auto status=callback(0,nullptr);
    if(status!=released){
        // 静默请求不能自动访问手机。普通卸载由用户明确确认后才查询当前受信任的路由。
        if(status!=1||mode==1)return 0;
        if(MessageBoxW(nullptr,L"卸载前，释放 AirClip 为这部 iPhone 加载的开发者映像吗？\n\n请在同一可信网络解锁手机并保持连接。仅核对并释放本机的映像，不读取剪贴板。取消会保留当前安装。",
                       name,MB_OKCANCEL|MB_ICONQUESTION|MB_DEFBUTTON2)!=IDOK)return 0;
        std::wstring label;
        network::Watch watch;
        watch.begin(nullptr);
        auto route=network::inspect(watch.ready,label);
        if(!route.epoch||callback(1,&route)!=released)return 0;
    }
    if(app.legacy){
        if(!file(app.uninstaller))return 0;
        auto code=reinterpret_cast<INT_PTR>(ShellExecuteW(nullptr,L"open",app.uninstaller.c_str(),nullptr,
                                                           app.dir.c_str(),SW_SHOWNORMAL));
        if(code<=32)return 0;
    }
    return released;
}
extern "C" unsigned nc_release_for_uninstall(Step callback,unsigned mode) noexcept {
    unsigned result=0;
    auto single=CreateMutexW(nullptr,FALSE,L"Local\\NekoClip.Desktop.1");
    if(single&&GetLastError()!=ERROR_ALREADY_EXISTS&&SUCCEEDED(CoInitializeEx(nullptr,COINIT_MULTITHREADED))){
        try{result=prepare(callback,mode);}catch(...){}
        CoUninitialize();
    }
    if(single)CloseHandle(single);
    if(mode==2&&!result)MessageBoxW(nullptr,
        L"尚未卸载。请从托盘退出 AirClip，在可信网络解锁手机，再从 Windows「已安装的应用」重试。",
        name,MB_OK|MB_ICONINFORMATION);
    return result;
}
}
