// SPDX-License-Identifier: GPL-2.0-only
// 旧版更新不会替换 NSIS。用内存中的注册表、安装标记、网络和手机核实升级后的卸载入口。
#define UNICODE
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <objbase.h>
#include <shellapi.h>
#include <string>
#include <cstdio>

namespace fixture {
const std::wstring path=LR"(X:\空格 测试\AirClip)";
std::wstring location=path;
const auto previous=L"\""+path+L"\\Uninstall.exe\"";
const auto expected=L"\""+path+L"\\AirClip.exe\" --uninstall";
std::wstring entry=previous;
unsigned writes{},prompt{},devices{},launches{},marker{};
bool active=true,consent=false,success=false,linked=false,valid=true,ready=true;
DWORD attributes(LPCWSTR target){
    if(target!=path+L"\\Uninstall.exe"&&target!=path+L"\\AirClip.install")return INVALID_FILE_ATTRIBUTES;
    return linked?FILE_ATTRIBUTE_REPARSE_POINT:FILE_ATTRIBUTE_NORMAL;
}
LSTATUS open(HKEY,LPCWSTR,DWORD,REGSAM access,PHKEY handle) {
    if(access!=(KEY_SET_VALUE|KEY_WOW64_64KEY))return ERROR_ACCESS_DENIED;
    *handle=HKEY_CURRENT_USER;
    return ERROR_SUCCESS;
}
LSTATUS get(HKEY,LPCWSTR,LPCWSTR field,DWORD,LPDWORD,PVOID out,LPDWORD bytes) {
    auto& s=wcscmp(field,L"InstallLocation")==0?location:entry;
    auto len=static_cast<DWORD>((s.size()+1)*sizeof(wchar_t));
    if(len>*bytes)return ERROR_MORE_DATA;
    memcpy(out,s.c_str(),len);
    *bytes=len;
    return ERROR_SUCCESS;
}
LSTATUS set(HKEY,LPCWSTR field,DWORD,DWORD kind,const BYTE* bytes,DWORD count){
    if(wcscmp(field,L"UninstallString")||kind!=REG_SZ||count<2)return ERROR_ACCESS_DENIED;
    ++writes;
    entry.assign(reinterpret_cast<const wchar_t*>(bytes),count/2-1);
    return ERROR_SUCCESS;
}
DWORD profile(LPCWSTR,LPCWSTR,LPCWSTR,wchar_t* out,DWORD n,LPCWSTR){
    wcscpy_s(out,n,valid?L"Desktop-stable-1":L"foreign");
    return static_cast<DWORD>(wcslen(out));
}
int ask(){++prompt;return consent?IDOK:IDCANCEL;}
HINSTANCE execute(){++launches;return reinterpret_cast<HINSTANCE>(static_cast<INT_PTR>(33));}
}
namespace login {std::wstring command(){return L"\""+fixture::path+L"\\AirClip.exe\" --tray";}}
namespace network {
struct Route {unsigned epoch;};
struct Watch {bool ready=true;void begin(HWND){}};
Route inspect(bool,std::wstring&){return {fixture::ready?1u:0u};}
}
#define RegGetValueW fixture::get
#define RegOpenKeyExW fixture::open
#define RegSetValueExW fixture::set
#define RegCloseKey(...) ((void)0)
#define GetFileAttributesW fixture::attributes
#define GetPrivateProfileStringW fixture::profile
#define GetPrivateProfileIntW(...) fixture::marker
#define MessageBoxW(...) fixture::ask()
#define ShellExecuteW(...) fixture::execute()
#include "../src/desktop/uninstall.h"

unsigned verify(unsigned step,const network::Route* route){
    using namespace fixture;
    if(!step)return active?1:removal::released;
    ++devices;
    return success&&route&&route->epoch?removal::released:0;
}
int main(){
    using namespace fixture;
    using removal::prepare;
    using removal::released;
    location=L"X:\\another";
    removal::migrate();
    if(writes||prepare(verify,2))return 1;
    location=path;linked=true;removal::migrate();linked=false;
    valid=false;removal::migrate();valid=true;
    entry=L"another";removal::migrate();
    if(writes||entry!=L"another")return 2;
    entry=previous;
    removal::migrate();removal::migrate();
    if(writes!=1||entry!=expected||prepare(verify,0)||prepare(verify,1))return 3;
    if(prepare(verify,2)||devices||launches||prompt!=1)return 4;
    consent=true;
    ready=false;
    if(prepare(verify,2)||devices||launches)return 5;
    ready=true;
    if(prepare(verify,2)||devices!=1||launches)return 6;
    success=true;
    if(prepare(verify,2)!=released||devices!=2||launches!=1)return 7;
    marker=1;entry=previous;removal::migrate();
    if(writes!=1||entry!=previous||prepare(verify,2))return 8;
    if(prepare(verify,1)||devices!=2||launches!=1)return 9;
    if(prepare(verify,0)!=released||devices!=3||launches!=1)return 10;
    active=false;
    if(prepare(verify,1)!=released||prepare(verify,0)!=released||devices!=3||launches!=1)return 11;
    std::puts("卸载入口检查通过，未访问真实安装记录和手机");
    return 0;
}
