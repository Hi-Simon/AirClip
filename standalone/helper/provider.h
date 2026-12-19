// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include "transfer.h"
namespace nc {
bool own(){
    DWORD pid=0;
    auto w=GetClipboardOwner();
    static const UINT tag=RegisterClipboardFormatW(marker);
    return w && GetWindowThreadProcessId(w,&pid) && pid==GetCurrentProcessId() && tag && IsClipboardFormatAvailable(tag);
}
Channel* current=nullptr;
HWND observer{};
LRESULT CALLBACK receive(HWND w,UINT msg,WPARAM wp,LPARAM lp){
    if(current){
        if(msg==WM_WTSSESSION_CHANGE && (wp==WTS_SESSION_LOCK || wp==WTS_SESSION_LOGOFF ||
            wp==WTS_CONSOLE_DISCONNECT || wp==WTS_REMOTE_DISCONNECT))current->cancelled=true;
        if(msg==WM_POWERBROADCAST&&wp==PBT_APMSUSPEND)current->cancelled=true;
        if(msg==WM_ENDSESSION || msg==WM_CLOSE)current->quit=true;
    }
    return DefWindowProcW(w,msg,wp,lp);
}
bool observe(){
    WNDCLASSW wc{};
    wc.hInstance=GetModuleHandleW(nullptr);
    wc.lpfnWndProc=receive;wc.lpszClassName=L"NekoClip.Files.Desktop.1";
    if(!RegisterClassW(&wc)&&GetLastError()!=ERROR_CLASS_ALREADY_EXISTS)return false;
    observer=CreateWindowExW(WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE,wc.lpszClassName,L"",WS_POPUP,0,0,0,0,nullptr,nullptr,wc.hInstance,nullptr);
    return observer && WTSRegisterSessionNotification(observer,NOTIFY_FOR_THIS_SESSION);
}
void unobserve(){
    if(observer){
        WTSUnRegisterSessionNotification(observer);
        DestroyWindow(observer);observer=nullptr;
    }
}
DWORD clearOwn(){
    for(int i=0;i<18 && own();++i){
        if(OpenClipboard(observer)){
            DWORD seq=0;
            if(own()&&EmptyClipboard())seq=GetClipboardSequenceNumber();
            CloseClipboard();
            return seq;
        }
        Sleep(12);
    }
    return 0;
}
struct DesktopTarget {
    bool watching=AddClipboardFormatListener(observer)!=FALSE;
    ~DesktopTarget(){if(watching)RemoveClipboardFormatListener(observer);}
    bool ready()const{return watching;}
    bool publish(DWORD expected,IDataObject* source) const {
        return GetClipboardSequenceNumber()==expected && OleSetClipboard(source)==S_OK;
    }
    bool wait(Channel& c,Source&)const{return c.pump(c.ready.h,true);}
    DWORD clear()const{return clearOwn();}
};
int listen(Identity& identity,HANDLE stop,HANDLE ready=nullptr){
    if(!observe()){unobserve();return 21;}
    int code=0;
    Channel c(identity,stop);
    if(!c.create()){unobserve();return 22;}
    if(ready)SetEvent(ready);
    for(;;){
        current=&c;
        if(c.accept())serve<DesktopTarget>(c);
        current=nullptr;c.disconnect();
        if(c.quit||WaitForSingleObject(stop,0)!=WAIT_TIMEOUT ||
            WaitForSingleObject(identity.plugin.h,0)!=WAIT_TIMEOUT)break;
    }
    unobserve();return code;
}
}
