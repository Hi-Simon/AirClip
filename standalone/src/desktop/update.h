// SPDX-License-Identifier: GPL-2.0-only
#pragma once
// 同步面板和关于页共用主窗口的更新状态和计时器。打开关于不会发起网络请求。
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
}
