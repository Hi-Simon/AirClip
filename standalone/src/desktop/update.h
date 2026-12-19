// SPDX-License-Identifier: GPL-2.0-only
#pragma once
// 该菜单独立于同步状态栏。检查更新时不改变设备和传输进度，也不显示远端任意字符串。
namespace software {
using Control=unsigned(*)(UINT,wchar_t*,UINT);
constexpr UINT poll=0,automatic=1,manual=2,toggleAuto=3,restart=4;
constexpr UINT wake=WM_APP+34, timer=57;
inline void read(panel::State& s,Control fn,UINT request=poll){
    if(s.diagnostic||!fn)return;
    wchar_t text[200]{};
    s.updateFlags=fn(request,text,200);
    s.updateText=text;
}
inline void schedule(HWND hwnd,const panel::State& s,bool first){
    KillTimer(hwnd,timer);
    if(!s.diagnostic&&!s.closing&&s.autoUpdate()&&!s.staged())
        SetTimer(hwnd,timer,first?18000u:2u*60*60*1000,nullptr);
}
inline UINT choose(HWND main,const panel::State& s){
    const auto menu=CreatePopupMenu();
    if(!menu)return 0;
    const auto label=L"NekoClip  "+s.version+L"  ·  Windows x64";
    AppendMenuW(menu,MF_GRAYED,0,label.c_str());
    AppendMenuW(menu,MF_GRAYED,0,s.updateText.c_str());
    AppendMenuW(menu,MF_SEPARATOR,0,nullptr);
    if(s.staged()){
        AppendMenuW(menu,MF_STRING|(s.locked?MF_GRAYED:0),restart,L"重启安装更新…");
    }else{
        AppendMenuW(menu,MF_STRING|(s.checking()?MF_GRAYED:0),manual,L"立即检查并下载更新");
    }
    AppendMenuW(menu,MF_STRING|(s.autoUpdate()?MF_CHECKED:0),toggleAuto,L"自动检查并下载更新");
    AppendMenuW(menu,MF_SEPARATOR,0,nullptr);
    AppendMenuW(menu,MF_GRAYED,0,L"GitHub · Hi-Simon/NekoClip · 正式版");
    AppendMenuW(menu,MF_GRAYED,0,L"每天检查一次，验签通过后下次启动安装");
    RECT r{};
    GetWindowRect(GetDlgItem(main,panel::upgrades),&r);
    const UINT id=TrackPopupMenu(menu,TPM_RETURNCMD|TPM_RIGHTALIGN|TPM_RIGHTBUTTON,
                                  r.right,r.bottom,0,main,nullptr);
    DestroyMenu(menu);
    return id;
}
}
