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
#include <wtsapi32.h>
#include <dwmapi.h>
#include <objidl.h>
#include <cstdint>
#include <algorithm>
#include <mutex>
#include "network.h"
#include "panel.h"
#include "desktop/login.h"
#include "desktop/uninstall.h"
#include "desktop/update.h"
#include "desktop/about.h"

namespace ui {
using namespace panel;
constexpr wchar_t title[]=L"AirClip · 无线剪贴板";
constexpr wchar_t windowClass[]=L"NekoClip.Desktop.Panel.v1";
constexpr wchar_t checkClass[]=L"NekoClip.Desktop.Check.v1";
constexpr UINT trayEvent=WM_APP+31,update=WM_APP+32,finished=WM_APP+33;
constexpr UINT refreshTimer=54,missingTimer=55,monitorTimer=56;
enum Request:UINT{Init,Refresh,Enable,Disable,FilesOn,FilesOff,Pause,Resume,Retry,Trust,Quit,Snapshot,Idle,ForgetAll,Unpair,ForgetBase=0x100,ForgetLast=0x11f};
using Known=unsigned(*)(UINT,wchar_t*,UINT);
using Command=unsigned(*)(UINT,const network::Route*);
struct Inbox {
    std::atomic<HWND> window{};
    std::mutex lock;
    wchar_t message[320]{};
    unsigned tone{};
    bool signaled{};
} inbox;
extern "C" void nc_status(const wchar_t* text,unsigned level) noexcept {
    const auto hwnd=inbox.window.load();
    if(!hwnd)return;
    std::lock_guard guard(inbox.lock);
    wcsncpy_s(inbox.message,text,_TRUNCATE);
    inbox.tone=level;
    if(!inbox.signaled)inbox.signaled=PostMessageW(hwnd,update,0,0)!=FALSE;
}
extern "C" void nc_done(unsigned result) noexcept {
    if(auto hwnd=inbox.window.load())PostMessageW(hwnd,finished,result,0);
}
extern "C" void nc_update_wake() noexcept {
    if(auto hwnd=inbox.window.load())PostMessageW(hwnd,software::wake,0,0);
}
struct App {
    software::Control upgrade{};
    bool restartRequested{},restartSafe{},probe{};
    about::Page info;
    Command command{};
    Known known{};
    login::Registry runKey;
    std::wstring path;
    UINT retryMillis=2000;
    bool initialized{},quiet{},registered{},suspended{},locked{},disconnected{};
    std::wstring tag;
    void readLogin(){
        auto current=login::read(runKey,path);
        state.loginOn=current==login::State::on;
        state.loginConflict=current==login::State::conflict;
        state.loginUnavailable=current==login::State::unavailable;
    }
    HWND main{};
    HICON icon{},smallIcon{};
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
        info.layout(scale);
        for(auto& item:items){
            auto btn=GetDlgItem(main,item.id);
            if(btn)MoveWindow(btn,px(item.x),px(item.y),px(item.w),px(item.h),FALSE);
        }
    }
    void monitor(){
        KillTimer(main,monitorTimer);
        if(!registered)registered=WTSRegisterSessionNotification(main,NOTIFY_FOR_THIS_SESSION)!=FALSE;
        if(!watch.ready){
            watch.stop();
            watch.begin(main);
        }
        state.monitoring=registered&&watch.ready;
        if(!state.monitoring){
            SetTimer(main,monitorTimer,retryMillis,nullptr);
            retryMillis=std::min(60000u,retryMillis*2);
        }
    }
    void redraw(){
        info.refresh();
        EnableWindow(GetDlgItem(main,201),state.has(online));
        // 仅对辅助技术公开固定状态，不带网络名、配对码或剪贴板内容。
        auto summary=std::wstring(state.badge());
        if(summary!=tag){
            tag=summary;
            SetWindowTextW(GetDlgItem(main,201),tag.c_str());
        }
        for(auto& item:items){
            HWND child=GetDlgItem(main,item.id);
            SetWindowTextW(child,state.button(item.id));
            EnableWindow(child,state.can(item.id));
        }
        // 后台同步消息只更新托盘和状态，避免每次复制都重绘关于页和二维码。
        if(!info.active()&&IsWindowVisible(main))RedrawWindow(main,nullptr,nullptr,RDW_INVALIDATE|RDW_ALLCHILDREN);
        if(state.tray){
            wchar_t tip[128]{};
            swprintf_s(tip,L"AirClip · %s",state.badge());
            if(wcscmp(tip,notify.szTip)!=0){
                wcscpy_s(notify.szTip,tip);
                Shell_NotifyIconW(NIM_MODIFY,&notify);
            }
        }
    }
    void tray(){
        notify.cbSize=sizeof(notify);
        notify.hWnd=main;notify.uID=1;
        notify.uFlags=NIF_MESSAGE|NIF_ICON|NIF_TIP;
        notify.uCallbackMessage=trayEvent;
        notify.hIcon=smallIcon?smallIcon:icon;
        wcscpy_s(notify.szTip,L"AirClip");
        state.tray=Shell_NotifyIconW(NIM_ADD,&notify)!=FALSE;
        if(!state.tray&&!IsWindowVisible(main)&&!state.closing&&initialized)restore();
    }
    void restore(){
        info.leave(false);
        if(!state.diagnostic)readLogin();
        ShowWindow(main,SW_RESTORE);SetForegroundWindow(main);sync(Refresh);
    }
    void menu(){
        if(state.closing||modal)return;
        const auto popup=CreatePopupMenu();
        if(!popup)return;
        AppendMenuW(popup,MF_STRING,4001,L"打开 AirClip");
        AppendMenuW(popup,MF_GRAYED,0,state.badge());
        if(state.has(enabled)){
            AppendMenuW(popup,MF_STRING,suspend,state.button(suspend));
            if(!state.has(paused))AppendMenuW(popup,MF_STRING,retry,state.button(retry));
        }
        AppendMenuW(popup,MF_SEPARATOR,0,nullptr);
        if(!state.diagnostic)AppendMenuW(popup,MF_STRING,upgrades,state.staged()?L"关于 AirClip（更新已就绪）":L"关于 AirClip");
        if(state.has(paired)&&!state.has(unpairing)&&!state.diagnostic)
            AppendMenuW(popup,MF_STRING,4002,L"解除 iPhone 配对…");
        AppendMenuW(popup,MF_STRING,quit,L"退出");
        POINT at{};GetCursorPos(&at);
        SetForegroundWindow(main);
        int id=TrackPopupMenu(popup,TPM_RETURNCMD|TPM_RIGHTBUTTON,at.x,at.y,0,main,nullptr);
        DestroyMenu(popup);
        PostMessageW(main,WM_NULL,0,0);
        if(id==4001)restore();else if(id==4002)unpairPhone();else if(id)click(id);
    }
    bool sync(Request reason){
        if(state.closing||(!initialized&&reason!=Init))return true;
        std::wstring label;
        const auto before=route;
        route=network::inspect(state.monitoring,label);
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
        if(!state.has(online)&&state.monitoring&&!state.locked&&((state.has(enabled)&&!state.has(paused))||IsWindowVisible(main)))
            SetTimer(main,missingTimer,15000,nullptr);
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
        info.leave(false);
        KillTimer(main,software::timer);
        redraw();command(Quit,&route);
    }
    void trustCurrent(){
        if(!state.has(online)||state.has(trusted))return;
        if(confirm(L"将以下网络加入可信列表吗？\n\n"+state.network+
            L"\n\n开启同步时，返回任一已确认网络会自动连接已配对的手机。已有记录保持不变。"))sync(Trust);
    }
    void unpairPhone(){
        if(state.closing||modal||state.diagnostic||state.locked||!state.has(paired)||state.has(unpairing))return;
        if(state.has(imageRecord)&&!state.has(trusted)){
            MessageBoxW(main,L"请先在可信局域网解锁 iPhone，以便核实并释放本机加载的映像。",title,MB_OK|MB_ICONINFORMATION);
            return;
        }
        if(confirm(L"解除这部 iPhone 在 AirClip 中的配对吗？\n\n将关闭同步，核实并卸载 AirClip 加载的映像，然后删除本机配对。无法核实时保留配对。下次使用需要重新输入配对码。\n\n如需移除手机上的记录，请在 iPhone「设置 → 开发者 → 配对的电脑」中操作。",state.has(imageRecord)))
            sync(Unpair);
    }
    void manage(){
        if(state.closing||modal)return;
        const auto popup=CreatePopupMenu();
        if(!popup)return;
        AppendMenuW(popup,MF_STRING|((state.has(online)&&!state.has(trusted))?0:MF_GRAYED),Trust,
                    state.has(trusted)?L"当前网络已受信任":L"添加当前网络…");
        if(state.count()){
            AppendMenuW(popup,MF_SEPARATOR,0,nullptr);
            AppendMenuW(popup,MF_GRAYED,0,L"点选移除，配对保留");
        }
        for(UINT i=0;i<state.count();++i){
            wchar_t name[49]{};
            auto kind=known(i,name,49);
            if(!kind)break;
            std::wstring label=std::to_wstring(i+1)+L"   ";
            if(kind==2)label+=L"当前  ·  ";
            if(!name[0])label+=L"已保存的网络";
            for(const wchar_t* cp=name;*cp;++cp){
                if(*cp==L'&')label+=L'&';
                label+=*cp;
            }
            AppendMenuW(popup,MF_STRING,ForgetBase+i,label.c_str());
        }
        if(state.count()>1){
            AppendMenuW(popup,MF_SEPARATOR,0,nullptr);
            AppendMenuW(popup,MF_STRING,ForgetAll,L"移除全部可信网络…");
        }
        if(state.has(paired)){
            AppendMenuW(popup,MF_SEPARATOR,0,nullptr);
            AppendMenuW(popup,MF_STRING,Unpair,L"解除 iPhone 配对…");
        }
        RECT r{};GetWindowRect(GetDlgItem(main,networks),&r);
        modal=true;
        UINT id=TrackPopupMenu(popup,TPM_RETURNCMD|TPM_RIGHTALIGN|TPM_RIGHTBUTTON,r.right,r.bottom,0,main,nullptr);
        modal=false;
        DestroyMenu(popup);
        if(!id||state.closing)return;
        if(id==Trust){trustCurrent();return;}
        if(id==Unpair){unpairPhone();return;}
        bool all=id==ForgetAll;
        if(!all && (id<ForgetBase || id>ForgetLast))return;
        wchar_t name[49]{};
        auto which=all?0:known(id-ForgetBase,name,49);
        if(!all&&!which)return;
        std::wstring prompt=all?L"移除全部可信网络并关闭同步吗？":
            L"移除已保存的网络 "+std::to_wstring(id-ForgetBase+1)+L"  "+name+L" 吗？";
        if((which==2||all)&&state.has(imageRecord))
            prompt+=L"\n\n此操作会保留开发者映像。以后解除配对时需要连接可信网络。";
        if(confirm(prompt+L"\n\n移除后不会在该网络自动连接。手机配对保留。",false))
            sync(static_cast<Request>(id));
    }
    void sessionChanged(){
        state.locked=locked||suspended||disconnected;
        network::blocked=state.locked;
        network::dirty();
        if(state.locked){
            KillTimer(main,refreshTimer);KillTimer(main,missingTimer);
            sync(Refresh);
        }
    }
    void versions(){
        if(state.diagnostic||state.closing||state.locked||modal)return;
        software::read(state,upgrade);
        if(!info.enter(main,state,scale)){MessageBeep(MB_ICONWARNING);return;}
        if(!IsWindowVisible(main)||IsIconic(main))ShowWindow(main,SW_RESTORE);
        SetForegroundWindow(main);
    }
    void updateAction(UINT id){
        if(state.diagnostic||state.closing||state.locked||modal||!info.active())return;
        if(id==software::restart&&state.staged()&&!state.checking()){
            modal=true;
            const bool yes=MessageBoxW(main,L"现在安装已验证的独立版更新吗？\n\n请先完成文件粘贴。程序会停止同步并重启。映像、手机配对、可信网络和开关设置都会保留。",
                L"AirClip · 版本更新",MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2)==IDYES;
            modal=false;
            if(yes&&!state.closing&&!state.locked&&state.staged()&&info.active()){
                restartRequested=true;
                close();
            }
        }else if(id==software::manual||id==software::toggleAuto){
            if(id==software::manual&&(state.staged()||state.checking()))return;
            software::read(state,upgrade,id);
            software::schedule(main,state,id==software::toggleAuto);
            redraw();
        }
    }
    void aboutAction(int id){
        if(!info.active()||modal||!about::owns(id)||!about::available(state,id)||
           !about::actionable(about::fields[id-about::back]))return;
        switch(id){
        case about::back:info.leave();break;
        case about::supportTitle:info.setExpanded(!info.pictures().visible());break;
        case about::automatic:updateAction(software::toggleAuto);break;
        case about::check:updateAction(state.staged()?software::restart:software::manual);break;
        default:
            if(auto address=about::link(id)){
                if(reinterpret_cast<INT_PTR>(ShellExecuteW(main,L"open",address,nullptr,nullptr,SW_SHOWNORMAL))<=32)
                    MessageBoxW(main,L"无法打开链接，请检查默认浏览器设置。",title,MB_OK|MB_ICONWARNING);
            }
        }
    }
    void click(int id){
        if(modal||state.closing||id<toggle||id>upgrades||!state.can(id))return;
        switch(id){
        case upgrades:versions();break;
        case networks:manage();break;
        case autostart:{
            const bool enable=!state.loginOn;
            if(enable&& !confirm(L"登录 Windows 时自动启动 AirClip 吗？\n\n只在当前用户登录时收到托盘。沿用同步开关、暂停状态和可信网络。可在这里关闭。",false))break;
            auto result=login::set(runKey,path,enable);
            readLogin();redraw();
            if(!result)MessageBoxW(main,L"未能更改登录启动项，请核对程序路径和当前 Windows 用户权限。",title,MB_OK|MB_ICONWARNING);
            break;
        }
        case toggle:
            if(state.has(enabled))sync(Disable);
            else if(confirm(L"只在本人可信的局域网启用。当前网络为\n"+state.network+
                L"\n\n首次配对需要 iPhone 开发者模式。开发配对的访问范围大于剪贴板。"
                L"自动识别 iOS 版本。缺少资源时从 GitHub 社区仓库 DeveloperDiskImage 和 Apple 证书仓库下载约 17 MiB。仅在有权使用时开启。"
                L"按需向 Apple 提交设备签名信息并加载开发者映像。暂停、退出和升级会保留映像，主动解除配对或卸载时才会释放。"
                L"\n\n两端解锁时自动双向替换新复制的纯文本、富文本和图片。未标记的密码、验证码和截图也可能同步。原图和内嵌图片可能包含拍摄位置等元数据。"
                L"以后回到已确认的可信网络会自动重连。关闭同步保留配对。\n\n确认开启吗？"))sync(Enable);
            break;
        case files:
            if(state.has(fileSync))sync(FilesOff);
            else if(confirm(L"允许双向同步文件吗？\n\n在资源管理器复制或剪切支持的本地文件及文件夹（以 ZIP 发送，保留源文件）后，iPhone 可能立即取得内容，即使没有点粘贴。\n\n手机复制的受支持附件会替换电脑剪贴板。保持连接可在资源管理器重复粘贴，预览也可能触发下载。仅打开可信文件。",false))
                sync(FilesOn);
            break;
        case suspend:
            if(!state.has(enabled)){if(state.tray)ShowWindow(main,SW_HIDE);}
            else sync(state.has(paused)?Resume:Pause);
            break;
        case retry:
            if(state.needTrust())trustCurrent();
            else if(state.has(enabled)&&state.has(trusted)&&!state.has(paused)){
                if(state.has(paired)||confirm(L"要在当前网络重新发起一次无线开发配对吗？仅在自己的 iPhone 上输入本次配对码。开发配对权限大于剪贴板。"))sync(Retry);
            }else sync(Refresh);
            break;
        case quit:close();break;
        }
    }
    void dispose(){
        info.detached();
        inbox.window=nullptr;watch.stop();
        if(registered){WTSUnRegisterSessionNotification(main);registered=false;}
        if(state.tray)Shell_NotifyIconW(NIM_DELETE,&notify);
        if(smallIcon){DestroyIcon(smallIcon);smallIcon=nullptr;}
        if(icon){DestroyIcon(icon);icon=nullptr;}
    }
    void paint(){
        PAINTSTRUCT ps{};
        HDC dc=BeginPaint(main,&ps);
        RECT r{};GetClientRect(main,&r);
        HDC copy=CreateCompatibleDC(dc);
        HBITMAP bm=CreateCompatibleBitmap(dc,r.right,r.bottom);
        HGDIOBJ old=SelectObject(copy,bm);
        {
            Graphics canvas(copy);configure(canvas,scale);
            if(info.active())about::backdrop(canvas,info.pictures());else draw(canvas,state);
        }
        BitBlt(dc,0,0,r.right,r.bottom,copy,0,0,SRCCOPY);
        SelectObject(copy,old);DeleteObject(bm);DeleteDC(copy);EndPaint(main,&ps);
    }
    LRESULT message(UINT msg,WPARAM wp,LPARAM lp){
        if(msg==taskbar&&taskbar){tray();redraw();return 0;}
        if(msg==show&&show&&initialized){restore();return 0;}
        switch(msg){
        case WM_CREATE:{
            taskbar=RegisterWindowMessageW(L"TaskbarCreated");
            show=RegisterWindowMessageW(L"NekoClip.Desktop.Activate.v1");
            scale=GetDpiForWindow(main)/96.0f;
            icon=makeIcon(48);
            smallIcon=makeIcon(GetSystemMetricsForDpi(SM_CXSMICON,GetDpiForWindow(main)));
            SendMessageW(main,WM_SETICON,ICON_SMALL,reinterpret_cast<LPARAM>(smallIcon?smallIcon:icon));
            SendMessageW(main,WM_SETICON,ICON_BIG,reinterpret_cast<LPARAM>(icon));
            for(auto& item:items){
                if(!CreateWindowExW(0,L"BUTTON",state.button(item.id),WS_CHILD|WS_VISIBLE|WS_TABSTOP|BS_OWNERDRAW,
                    0,0,0,0,main,reinterpret_cast<HMENU>(INT_PTR(item.id)),GetModuleHandleW(nullptr),nullptr))return -1;
            }
            if(!CreateWindowExW(0,L"STATIC",L"",WS_CHILD,0,0,1,1,main,
                reinterpret_cast<HMENU>(INT_PTR(201)),GetModuleHandleW(nullptr),nullptr))return -1;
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
            if(item&&info.drawItem(*item))return TRUE;
            if(item&&item->CtlID>=toggle&&item->CtlID<=upgrades){
                Graphics g(item->hDC);configure(g,scale);
                button(g,state,int(item->CtlID),item->itemState&ODS_SELECTED,(item->itemState&ODS_FOCUS)&&!(item->itemState&ODS_NOFOCUSRECT));
                return TRUE;
            }
            break;
        }
        case WM_COMMAND:{
            const int id=LOWORD(wp);
            if(modal)return 0;
            if(id==IDCANCEL&&info.active()){info.cancel();return 0;}
            if(HIWORD(wp)!=BN_CLICKED||!lp||GetDlgItem(main,id)!=reinterpret_cast<HWND>(lp))return 0;
            // 隐藏的同步开关不响应旧的窗口消息。托盘命令仍走原有入口。
            if(info.active())aboutAction(id);else click(id);
            return 0;
        }
        case WM_SHOWWINDOW:
            if(!wp)info.leave(false);
            break;
        case WM_SIZE:
            if(wp==SIZE_MINIMIZED)info.setExpanded(false);
            break;
        case WM_SYSCOMMAND:
            if((wp&0xfff0)==SC_MINIMIZE&&state.tray){ShowWindow(main,SW_HIDE);return 0;}
            break;
        case WM_CLOSE:
            if(!modal){if(state.has(enabled)&&state.tray&&!state.closing)ShowWindow(main,SW_HIDE);else close();}
            return 0;
        case WM_QUERYENDSESSION:return TRUE;
        case WM_ENDSESSION:if(wp){restartRequested=false;close();}return 0;
        case WM_DESTROY:dispose();PostQuitMessage(0);return 0;
        case trayEvent:
            if(!initialized)return 0;
            if(lp==WM_LBUTTONUP)restore();
            if(lp==WM_RBUTTONUP)menu();
            return 0;
        case WM_WTSSESSION_CHANGE:
            switch(wp){
            case WTS_SESSION_LOCK:locked=true;break;
            case WTS_SESSION_UNLOCK:locked=false;break;
            case WTS_CONSOLE_DISCONNECT:case WTS_REMOTE_DISCONNECT:disconnected=true;break;
            case WTS_CONSOLE_CONNECT:case WTS_REMOTE_CONNECT:disconnected=false;break;
            default:return 0;
            }
            sessionChanged();return 0;
        case WM_POWERBROADCAST:
            if(wp==PBT_APMSUSPEND){suspended=true;sessionChanged();}
            if(wp==PBT_APMRESUMEAUTOMATIC||wp==PBT_APMRESUMESUSPEND){suspended=false;sessionChanged();}
            return TRUE;
        case network::changed:
            network::sent=false;
            if(!state.locked)SetTimer(main,refreshTimer,320,nullptr);
            return 0;
        case software::wake:
            if(!state.closing&&!state.diagnostic){
                software::read(state,upgrade);
                software::schedule(main,state,false);
                redraw();
            }
            return 0;
        case WM_TIMER:
            if(wp==software::timer&&!state.diagnostic&&!state.closing){
                software::read(state,upgrade,software::automatic);
                software::schedule(main,state,false);
                redraw();return 0;
            }
            if(wp==monitorTimer){monitor();sync(Refresh);return 0;}
            if(wp==refreshTimer||wp==missingTimer){KillTimer(main,wp);sync(Refresh);}
            return 0;
        case update:{
            {std::lock_guard guard(inbox.lock);state.detail=inbox.message;state.tone=inbox.tone;inbox.signaled=false;}
            // 配对或回执可能已改变。只刷新指示，不触发新的网络选择或授权。
            state.flags=command(Snapshot,&route)|(state.flags&error);
            redraw();return 0;
        }
        case finished:
            if(wp==3){state.flags=command(Idle,&route);redraw();return 0;}
            if(!state.closing&&wp!=2)return 0;
            restartSafe=restartRequested&&wp==0;
            // 载入途中直接退出时保留预留记录。只在本次更新需要推迟时提示。
            if(wp==2||(wp==1&&restartRequested))MessageBoxW(main,wp==1?
                L"同步已停止，映像记录尚未确认。下次请在可信网络解锁 iPhone，开启同步后再更新。":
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
        WNDCLASSW wc{};wc.lpfnWndProc=wnd;wc.lpszClassName=state.diagnostic?checkClass:windowClass;
        wc.hInstance=GetModuleHandleW(nullptr);wc.hCursor=LoadCursorW(nullptr,IDC_ARROW);
        if(!RegisterClassW(&wc))return 1;
        scale=GetDpiForSystem()/96.0f;
        auto r=rect();
        RECT area{};
        if(!SystemParametersInfoW(SPI_GETWORKAREA,0,&area,0))
            area={0,0,GetSystemMetrics(SM_CXSCREEN),GetSystemMetrics(SM_CYSCREEN)};
        const int w=r.right-r.left,h=r.bottom-r.top;
        if(!CreateWindowExW(0,wc.lpszClassName,state.diagnostic?L"AirClip · 托盘诊断":title,style,std::max(area.left,(area.left+area.right-w)/2),
            std::max(area.top,(area.top+area.bottom-h)/2),w,h,nullptr,nullptr,wc.hInstance,this))return 1;
        if(probe){DestroyWindow(main);return 0;}
        DWORD corners=2;DwmSetWindowAttribute(main,33,&corners,sizeof(corners));
        monitor();
        if(!state.diagnostic){path=login::command();readLogin();}
        inbox.window=main;
        tray();
        if(!sync(Init)){DestroyWindow(main);return 0;}
        initialized=true;
        if(!state.diagnostic){
            software::read(state,upgrade);
            software::schedule(main,state,true);
            redraw();
        }
        if(!quiet||!state.tray){
            ShowWindow(main,SW_SHOWNORMAL);redraw();
        }
        MSG m{};
        while(GetMessageW(&m,nullptr,0,0)>0){
            if(!modal&&info.route(m))continue;
            if(m.message==WM_KEYDOWN&&m.wParam==VK_ESCAPE){
                if(state.tray&&!(m.lParam&(1L<<30)))ShowWindow(main,SW_HIDE);continue;
            }
            if(!IsDialogMessageW(main,&m)){TranslateMessage(&m);DispatchMessageW(&m);}
        }
        if(IsWindow(main))DestroyWindow(main);
        return restartSafe?2:0;
    }
};
extern "C" int nc_window(Command callback,const wchar_t* version,Known names,unsigned mode,software::Control upgrade) noexcept {
    const bool probe=mode==3;
    const unsigned background=probe?2:(mode>=4?mode-4:mode);
    HANDLE single=CreateMutexW(nullptr,FALSE,probe?nullptr:background==2?L"Local\\NekoClip.Desktop.Check.1":L"Local\\NekoClip.Desktop.1");
    if(!single)return 1;
    if(!probe&&GetLastError()==ERROR_ALREADY_EXISTS){
        auto other=FindWindowW(background==2?checkClass:windowClass,nullptr);
        if(other && !background)PostMessageW(other,RegisterWindowMessageW(L"NekoClip.Desktop.Activate.v1"),0,0);
        CloseHandle(single);return 0;
    }
    if(background!=2&&upgrade&&(upgrade((mode>=4?12u:10u)+background,nullptr,0)&16)){
        CloseHandle(single);return 0;
    }
    if(!probe&&background!=2)removal::migrate();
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
                    App app;app.upgrade=upgrade;app.probe=probe;app.command=callback;app.known=names;app.quiet=background!=0;app.state.diagnostic=background==2;app.state.version=version;rc=app.run();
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
