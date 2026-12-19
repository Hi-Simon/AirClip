// SPDX-License-Identifier: GPL-2.0-only
// 桌面适配器。除本机路由选择和窗口消息外不实现设备或同步协议。
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#define UNICODE
#define _UNICODE
#include <winsock2.h>
#include <windows.h>
#include <ws2tcpip.h>
#include <shellapi.h>
#include <dwmapi.h>
#include <objidl.h>
#include <cstdint>
#include <algorithm>
#include <mutex>
#include "network.h"
#include "panel.h"

namespace ui {
using namespace panel;
constexpr wchar_t title[]=L"NekoClip · 无线剪贴板";
constexpr wchar_t windowClass[]=L"NekoClip.Desktop.Panel.v1";
constexpr UINT trayEvent=WM_APP+31,update=WM_APP+32,finished=WM_APP+33;
constexpr UINT refreshTimer=54,missingTimer=55;
enum Request:UINT{Init,Refresh,Enable,Disable,FilesOn,FilesOff,Pause,Resume,Retry,Trust,Quit,Snapshot,Idle};
using Command=unsigned(*)(UINT,const network::Route*);
struct Inbox {
    std::atomic<HWND> window{};
    std::mutex lock;
    wchar_t message[320]{};
    unsigned tone{};
} inbox;
extern "C" void nc_status(const wchar_t* text,unsigned level) noexcept {
    const auto hwnd=inbox.window.load();
    if(!hwnd)return;
    std::lock_guard guard(inbox.lock);
    wcsncpy_s(inbox.message,text,_TRUNCATE);
    inbox.tone=level;
    PostMessageW(hwnd,update,0,0);
}
extern "C" void nc_done(unsigned result) noexcept {
    if(auto hwnd=inbox.window.load())PostMessageW(hwnd,finished,result,0);
}
struct App {
    Command command{};
    HWND main{};
    HICON icon{};
    float scale=1.0f;
    State state;
    network::Route route{};
    network::Watch watch;
    UINT taskbar{},show{};
    bool modal{};
    NOTIFYICONDATAW notify{};
    int px(int n)const{return MulDiv(n,static_cast<int>(scale*96+0.5f),96);}
    RECT rect()const{
        RECT r{0,0,px(width),px(height)};
        AdjustWindowRectExForDpi(&r,style,FALSE,0,static_cast<UINT>(scale*96+0.5f));
        return r;
    }
    static constexpr DWORD style=WS_OVERLAPPED|WS_CAPTION|WS_SYSMENU|WS_MINIMIZEBOX|WS_CLIPCHILDREN;
    void layout(){
        for(auto& item:items){
            auto btn=GetDlgItem(main,item.id);
            if(btn)MoveWindow(btn,px(item.x),px(item.y),px(item.w),px(item.h),FALSE);
        }
    }
    void redraw(){
        for(auto& item:items){
            HWND child=GetDlgItem(main,item.id);
            SetWindowTextW(child,state.button(item.id));
            EnableWindow(child,state.can(item.id));
        }
        RedrawWindow(main,nullptr,nullptr,RDW_INVALIDATE|RDW_ALLCHILDREN);
        if(state.tray){
            swprintf_s(notify.szTip,L"NekoClip · %s",state.badge());
            Shell_NotifyIconW(NIM_MODIFY,&notify);
        }
    }
    void tray(){
        notify.cbSize=sizeof(notify);
        notify.hWnd=main;notify.uID=1;
        notify.uFlags=NIF_MESSAGE|NIF_ICON|NIF_TIP;
        notify.uCallbackMessage=trayEvent;
        notify.hIcon=icon;
        wcscpy_s(notify.szTip,L"NekoClip");
        state.tray=Shell_NotifyIconW(NIM_ADD,&notify)!=FALSE;
        if(!state.tray&&!IsWindowVisible(main)&&state.flags)restore();
    }
    void restore()const{
        ShowWindow(main,SW_RESTORE);SetForegroundWindow(main);
    }
    void menu(){
        if(state.closing||modal)return;
        const auto popup=CreatePopupMenu();
        if(!popup)return;
        AppendMenuW(popup,MF_STRING,107,L"打开 NekoClip");
        if(state.has(enabled))AppendMenuW(popup,MF_STRING,suspend,state.button(suspend));
        AppendMenuW(popup,MF_SEPARATOR,0,nullptr);
        AppendMenuW(popup,MF_STRING,quit,L"退出");
        POINT at{};GetCursorPos(&at);
        SetForegroundWindow(main);
        int id=TrackPopupMenu(popup,TPM_RETURNCMD|TPM_RIGHTBUTTON,at.x,at.y,0,main,nullptr);
        DestroyMenu(popup);
        PostMessageW(main,WM_NULL,0,0);
        if(id==107)restore();else if(id)click(id);
    }
    bool sync(Request reason){
        if(state.closing)return true;
        std::wstring label;
        const auto before=route;
        route=network::inspect(watch.ready,label);
        if((reason==Enable||reason==Trust) && (!route.epoch||route.epoch!=before.epoch||
           before.index!=route.index||before.id!=route.id||before.kind!=route.kind)){
            reason=Refresh;
            MessageBoxW(main,L"网络已变化，本次未授权。请重新确认。",title,MB_OK|MB_ICONINFORMATION);
        }
        auto type=route.kind==3?L"NekoDrop":route.kind==2?L"有线网络":L"Wi-Fi";
        state.network=label.empty()?type:std::wstring(type)+L"  ·  "+label;
        if(reason!=Refresh){
            state.detail.clear();state.tone=0;
        }
        const unsigned old=state.flags;
        state.flags=command(reason,&route);
        if(reason==Init&&state.has(error))return false;
        if((old^state.flags)&(online|trusted)){
            state.detail.clear();state.tone=0;
        }
        // 网络中心可能比 DHCP 晚就绪。仅在缺少配置时低频复查。
        if(!state.has(online)&&watch.ready)SetTimer(main,missingTimer,15000,nullptr);
        else KillTimer(main,missingTimer);
        redraw();return true;
    }
    bool confirm(const std::wstring& question,bool sameNetwork=true){
        auto epoch=route.epoch;
        modal=true;
        bool yes=MessageBoxW(main,question.c_str(),title,MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2)==IDYES;
        modal=false;
        if(!yes||state.closing)return false;
        if(sameNetwork&&(!epoch||epoch!=network::revision.load()||route.epoch!=epoch)){
            sync(Refresh);
            MessageBoxW(main,L"当前网络已改变。请重新确认。",title,MB_OK|MB_ICONINFORMATION);
            return false;
        }
        return true;
    }
    void close(){
        if(state.closing)return;
        state.closing=true;
        redraw();command(Quit,&route);
    }
    void click(int id){
        if(modal||state.closing||id<toggle||id>quit||!state.can(id))return;
        switch(id){
        case toggle:
            if(state.has(enabled))sync(Disable);
            else if(confirm(L"只在本人可信的局域网启用。当前网络为\n"+state.network+
                L"\n\n首次配对需要 iPhone 开发者模式。开发配对的访问范围大于剪贴板。"
                L"系统会识别已配对手机，缺少资源时从 GitHub 社区仓库 DeveloperDiskImage 及 Apple 证书仓库下载约 17 MiB。"
                L"仅在有权使用时开启。设备个性化签名按需提交至 Apple，开发者映像临时加载。"
                L"\n\n两端解锁时自动双向替换新复制的纯文本、富文本和图片。未标记的密码、验证码和截图也可能同步。"
                L"以后打开本程序会在此网络自动重连。关闭同步保留配对。\n\n确认开启吗？"))sync(Enable);
            break;
        case files:
            if(state.has(fileSync))sync(FilesOff);
            else if(confirm(L"允许双向同步文件吗？\n\n在资源管理器复制支持的本地文件（包括 PDF、Office 和 ZIP）后，iPhone 可能立即取得内容，即使没有点粘贴。\n\n手机复制的受支持附件会替换电脑剪贴板。2 分钟内在资源管理器粘贴，预览也可能触发下载。仅打开可信文件。",false))
                sync(FilesOn);
            break;
        case suspend:
            if(!state.has(enabled)){if(state.tray)ShowWindow(main,SW_HIDE);}
            else sync(state.has(paused)?Resume:Pause);
            break;
        case retry:
            if(state.needTrust()){
                if(confirm(L"将这台电脑信任的同步网络更换为\n"+state.network+
                        L"\n\n新网络将取代原记录，已启用时会自动重连。请确认是你本人可信的局域网。"))sync(Trust);
            }else sync(state.has(enabled)?Retry:Refresh);
            break;
        case quit:close();break;
        }
    }
    void dispose(){
        inbox.window=nullptr;watch.stop();
        if(state.tray)Shell_NotifyIconW(NIM_DELETE,&notify);
        if(icon){DestroyIcon(icon);icon=nullptr;}
    }
    void paint(){
        PAINTSTRUCT ps{};
        HDC dc=BeginPaint(main,&ps);
        RECT r{};GetClientRect(main,&r);
        HDC copy=CreateCompatibleDC(dc);
        HBITMAP bm=CreateCompatibleBitmap(dc,r.right,r.bottom);
        HGDIOBJ old=SelectObject(copy,bm);
        {Graphics canvas(copy);configure(canvas,scale);draw(canvas,state);}
        BitBlt(dc,0,0,r.right,r.bottom,copy,0,0,SRCCOPY);
        SelectObject(copy,old);DeleteObject(bm);DeleteDC(copy);EndPaint(main,&ps);
    }
    LRESULT message(UINT msg,WPARAM wp,LPARAM lp){
        if(msg==taskbar&&taskbar){tray();redraw();return 0;}
        if(msg==show&&show){restore();return 0;}
        switch(msg){
        case WM_CREATE:{
            taskbar=RegisterWindowMessageW(L"TaskbarCreated");
            show=RegisterWindowMessageW(L"NekoClip.Desktop.Activate.v1");
            scale=GetDpiForWindow(main)/96.0f;
            icon=makeIcon(48);
            SendMessageW(main,WM_SETICON,ICON_SMALL,reinterpret_cast<LPARAM>(icon));
            SendMessageW(main,WM_SETICON,ICON_BIG,reinterpret_cast<LPARAM>(icon));
            for(auto& item:items){
                if(!CreateWindowExW(0,L"BUTTON",state.button(item.id),WS_CHILD|WS_VISIBLE|WS_TABSTOP|BS_OWNERDRAW,
                    0,0,0,0,main,reinterpret_cast<HMENU>(INT_PTR(item.id)),GetModuleHandleW(nullptr),nullptr))return -1;
            }
            layout();return 0;
        }
        case WM_DPICHANGED:{
            scale=HIWORD(wp)/96.0f;
            auto r=rect();
            auto pos=reinterpret_cast<RECT*>(lp);
            SetWindowPos(main,nullptr,pos->left,pos->top,r.right-r.left,r.bottom-r.top,SWP_NOZORDER|SWP_NOACTIVATE);
            layout();redraw();return 0;
        }
        case WM_ERASEBKGND:return 1;
        case WM_PAINT:paint();return 0;
        case WM_DRAWITEM:{
            auto item=reinterpret_cast<DRAWITEMSTRUCT*>(lp);
            if(item&&item->CtlID>=toggle&&item->CtlID<=quit){
                Graphics g(item->hDC);configure(g,scale);
                button(g,state,int(item->CtlID),item->itemState&ODS_SELECTED,(item->itemState&ODS_FOCUS)&&!(item->itemState&ODS_NOFOCUSRECT));
                return TRUE;
            }
            break;
        }
        case WM_COMMAND:
            if(HIWORD(wp)==BN_CLICKED && lp && GetDlgItem(main,LOWORD(wp))==reinterpret_cast<HWND>(lp))click(LOWORD(wp));
            return 0;
        case WM_SYSCOMMAND:
            if((wp&0xfff0)==SC_MINIMIZE&&state.tray){ShowWindow(main,SW_HIDE);return 0;}
            break;
        case WM_CLOSE:
            if(!modal){if(state.has(enabled)&&state.tray&&!state.closing)ShowWindow(main,SW_HIDE);else close();}
            return 0;
        case WM_QUERYENDSESSION:return TRUE;
        case WM_ENDSESSION:if(wp)close();return 0;
        case WM_DESTROY:dispose();PostQuitMessage(0);return 0;
        case trayEvent:
            if(lp==WM_LBUTTONUP)restore();
            if(lp==WM_RBUTTONUP)menu();
            return 0;
        case WM_POWERBROADCAST:
            if(wp==PBT_APMRESUMEAUTOMATIC||wp==PBT_APMSUSPEND)network::dirty();
            return TRUE;
        case network::changed:
            network::sent=false;
            SetTimer(main,refreshTimer,400,nullptr);return 0;
        case WM_TIMER:
            if(wp==refreshTimer||wp==missingTimer){KillTimer(main,wp);sync(Refresh);}
            return 0;
        case update:{
            {std::lock_guard guard(inbox.lock);state.detail=inbox.message;state.tone=inbox.tone;}
            // 配对或回执可能已改变。只刷新指示，不触发新的网络选择或授权。
            state.flags=command(Snapshot,&route)|(state.flags&error);
            redraw();return 0;
        }
        case finished:
            if(wp==3){state.flags=command(Idle,&route);redraw();return 0;}
            if(!state.closing&&wp!=2)return 0;
            if(wp)MessageBoxW(main,wp==1?
                L"已停止同步，仍有临时映像待复核。下次启动时请连接原网络并解锁 iPhone。":
                L"同步服务已意外停止，独立版将退出。",title,MB_OK|MB_ICONWARNING);
            DestroyWindow(main);return 0;
        }
        return DefWindowProcW(main,msg,wp,lp);
    }
    static LRESULT CALLBACK wnd(HWND w,UINT msg,WPARAM wp,LPARAM lp) noexcept{
        auto app=reinterpret_cast<App*>(GetWindowLongPtrW(w,GWLP_USERDATA));
        if(msg==WM_NCCREATE){
            app=static_cast<App*>(reinterpret_cast<CREATESTRUCTW*>(lp)->lpCreateParams);
            app->main=w;
            SetWindowLongPtrW(w,GWLP_USERDATA,reinterpret_cast<LONG_PTR>(app));
        }
        try{return app?app->message(msg,wp,lp):DefWindowProcW(w,msg,wp,lp);}
        catch(...){return msg==WM_CREATE?-1:0;}
    }
    int run(){
        WNDCLASSW wc{};wc.lpfnWndProc=wnd;wc.lpszClassName=windowClass;
        wc.hInstance=GetModuleHandleW(nullptr);wc.hCursor=LoadCursorW(nullptr,IDC_ARROW);
        if(!RegisterClassW(&wc))return 1;
        scale=GetDpiForSystem()/96.0f;
        auto r=rect();
        RECT area{};SystemParametersInfoW(SPI_GETWORKAREA,0,&area,0);
        const int w=r.right-r.left,h=r.bottom-r.top;
        if(!CreateWindowExW(0,windowClass,title,style,std::max(area.left,(area.left+area.right-w)/2),
            std::max(area.top,(area.top+area.bottom-h)/2),w,h,nullptr,nullptr,wc.hInstance,this))return 1;
        DWORD corners=2;DwmSetWindowAttribute(main,33,&corners,sizeof(corners));
        watch.begin(main);
        if(!watch.ready){DestroyWindow(main);return 1;}
        inbox.window=main;
        tray();
        if(!sync(Init)){DestroyWindow(main);return 0;}
        ShowWindow(main,SW_SHOWNORMAL);
        MSG m{};
        while(GetMessageW(&m,nullptr,0,0)>0){
            if(m.message==WM_KEYDOWN&&m.wParam==VK_ESCAPE){
                if(state.tray)ShowWindow(main,SW_HIDE);continue;
            }
            if(!IsDialogMessageW(main,&m)){TranslateMessage(&m);DispatchMessageW(&m);}
        }
        if(IsWindow(main))DestroyWindow(main);
        return 0;
    }
};
extern "C" int nc_window(Command callback,const wchar_t* version) noexcept {
    HANDLE single=CreateMutexW(nullptr,FALSE,L"Local\\NekoClip.Desktop.1");
    if(!single)return 1;
    if(GetLastError()==ERROR_ALREADY_EXISTS){
        auto other=FindWindowW(windowClass,nullptr);
        if(other)PostMessageW(other,RegisterWindowMessageW(L"NekoClip.Desktop.Activate.v1"),0,0);
        CloseHandle(single);return 0;
    }
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    int rc=1;ULONG_PTR token{};
    if(SUCCEEDED(CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED))){
        GdiplusStartupInput input;
        input.SuppressBackgroundThread=TRUE;
        input.SuppressExternalCodecs=TRUE;
        GdiplusStartupOutput output;
        if(GdiplusStartup(&token,&input,&output)==Ok){
            ULONG_PTR hook{};
            if(output.NotificationHook(&hook)==Ok){
                try{
                    App app;app.command=callback;app.state.version=version;rc=app.run();
                }catch(...){rc=1;}
                output.NotificationUnhook(hook);
            }
            GdiplusShutdown(token);
        }
        CoUninitialize();
    }
    CloseHandle(single);return rc;
}
}
