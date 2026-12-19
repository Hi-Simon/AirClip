// SPDX-License-Identifier: GPL-2.0-only
#pragma once
// 只读写当前用户的一个值。启动参数不含网络、设备或访问凭据。
#include <string>
namespace login {
constexpr wchar_t key[]=LR"(Software\Microsoft\Windows\CurrentVersion\Run)";
constexpr wchar_t name[]=L"NekoClipDesktop";
enum class State { off, on, conflict, unavailable };
inline std::wstring make(const std::wstring& path) {
    if(path.size()<4 || path[1]!=L':' || path[2]!=L'\\' ||
       path.find_first_of(L"\"\r\n")!=std::wstring::npos)return {};
    auto result=L"\""+path+L"\" --tray";
    return result.size()<260?result:std::wstring{};
}
inline std::wstring command(){
    wchar_t raw[260]{};
    auto len=GetModuleFileNameW(nullptr,raw,260);
    if(len<4||len>=260)return {};
    auto result=make(raw);
    if(result.empty())return {};
    const wchar_t drive[]={raw[0],L':',L'\\',0};
    if(GetDriveTypeW(drive)!=DRIVE_FIXED)return {};
    // 拒绝离线和重解析路径，避免登录时指向可变的共享位置。
    for(DWORD n=3;n<=len;++n) {
        if(raw[n]&&raw[n]!=L'\\')continue;
        auto saved=raw[n];raw[n]=0;
        DWORD attr=GetFileAttributesW(raw);
        raw[n]=saved;
        if(attr==INVALID_FILE_ATTRIBUTES||(attr&(FILE_ATTRIBUTE_REPARSE_POINT|FILE_ATTRIBUTE_OFFLINE)))return {};
    }
    return result;
}
struct Registry {
    LSTATUS read(wchar_t* data,DWORD& bytes)const{
        return RegGetValueW(HKEY_CURRENT_USER,key,name,RRF_RT_REG_SZ|RRF_NOEXPAND,nullptr,data,&bytes);
    }
    bool write(const std::wstring& value)const{
        return RegSetKeyValueW(HKEY_CURRENT_USER,key,name,REG_SZ,value.c_str(),
            static_cast<DWORD>((value.size()+1)*sizeof(wchar_t)))==ERROR_SUCCESS;
    }
    bool clear()const{return RegDeleteKeyValueW(HKEY_CURRENT_USER,key,name)==ERROR_SUCCESS;}
};
template<typename Store> State read(const Store& reg,const std::wstring& cmd){
    if(cmd.empty())return State::unavailable;
    wchar_t saved[260]{};
    DWORD bytes=sizeof(saved);
    const auto result=reg.read(saved,bytes);
    if(result==ERROR_FILE_NOT_FOUND || result==ERROR_PATH_NOT_FOUND)return State::off;
    if(result==ERROR_MORE_DATA || result==ERROR_UNSUPPORTED_TYPE)return State::conflict;
    if(result!=ERROR_SUCCESS)return State::unavailable;
    return bytes==(cmd.size()+1)*sizeof(wchar_t)&&_wcsicmp(saved,cmd.c_str())==0?
           State::on:State::conflict;
}
template<typename Store> bool set(Store& reg,const std::wstring& cmd,bool enable){
    auto before=read(reg,cmd);
    if(before==State::unavailable||before==State::conflict)return false;
    if(enable==(before==State::on))return true;
    if(!(enable?reg.write(cmd):reg.clear()))return false;
    return read(reg,cmd)==(enable?State::on:State::off);
}
}
