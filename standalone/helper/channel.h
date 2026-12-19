// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include "storage.h"
namespace nc {
bool own();
DWORD load32(const BYTE* p){ DWORD n;memcpy(&n,p,4);return n; }
struct Channel {
    Identity& identity;
    HANDLE stop;
    Handle socket,ready{CreateEventW(nullptr,TRUE,FALSE,nullptr)},io{CreateEventW(nullptr,TRUE,FALSE,nullptr)};
    OVERLAPPED pending{};
    BYTE signal{};
    bool watching=false,quit=false,cancelled=false;
    std::vector<File> files;
    ULONGLONG until{};
    explicit Channel(Identity& app,HANDLE closing):identity(app),stop(closing){}
    ~Channel(){disconnect();}
    void disconnect(){
        if(watching){cancel(pending);watching=false;}
        if(socket)DisconnectNamedPipe(socket.h);
        cancelled=false;until=0;files.clear();signal=0;
    }
    bool active()const{
        return !quit && !cancelled && WaitForSingleObject(stop,0)==WAIT_TIMEOUT &&
            WaitForSingleObject(identity.plugin.h,0)==WAIT_TIMEOUT;
    }
    bool live()const{
        return active() && GetTickCount64()<until && own() && unlocked() &&
            (!watching||WaitForSingleObject(ready.h,0)==WAIT_TIMEOUT);
    }
    void cancel(OVERLAPPED& op){
        CancelIoEx(socket.h,&op);
        DWORD ignored=0;
        GetOverlappedResult(socket.h,&op,&ignored,TRUE);
    }
    bool create(){
        if(!ready || !io)return false;
        socket.reset(CreateNamedPipeW(identity.pipe.c_str(),PIPE_ACCESS_DUPLEX|FILE_FLAG_FIRST_PIPE_INSTANCE|FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE|PIPE_READMODE_BYTE|PIPE_REJECT_REMOTE_CLIENTS,1,4096,65536,0,&identity.access));
        return static_cast<bool>(socket);
    }
    // 空闲时没有定时器。只在接到连接、失去所有权、到期、锁屏或插件退出时醒来。
    bool pump(HANDLE event,bool published){
        HANDLE set[]={stop,identity.plugin.h,event};
        for(;;){
            if(!active() || (published && (GetTickCount64()>=until||!own()||!unlocked())))return false;
            ULONGLONG now=GetTickCount64();
            DWORD wait=published ? static_cast<DWORD>(until>now?until-now:0) : INFINITE;
            DWORD rc=MsgWaitForMultipleObjectsEx(3,set,wait,QS_ALLINPUT,MWMO_INPUTAVAILABLE);
            if(rc==WAIT_OBJECT_0+2)return true;
            if(rc!=WAIT_OBJECT_0+3)return false;
            MSG msg{};
            for(int i=0;i<32&&PeekMessageW(&msg,nullptr,0,0,PM_REMOVE);++i){
                if(msg.message==WM_QUIT){quit=true;return false;}
                TranslateMessage(&msg);DispatchMessageW(&msg);
            }
        }
    }
    bool accept(){
        OVERLAPPED ov{};ov.hEvent=io.h; ResetEvent(io.h);
        if(!ConnectNamedPipe(socket.h,&ov)){
            DWORD err=GetLastError(),n=0;
            if(err==ERROR_IO_PENDING){
                if(!pump(io.h,false)){
                    cancel(ov);
                    // 锁屏、断开会话或挂起只取消本次等待，保留进入下一次接收的能力。
                    // 停止事件和宿主退出由 listen 在清理后再次核实。
                    if(!cancelled)quit=true;
                    return false;
                }
                if(!GetOverlappedResult(socket.h,&ov,&n,FALSE))return false;
            }else if(err!=ERROR_PIPE_CONNECTED){
                // 客户端可以在接受之前断开。遇到永久句柄错误时退出，防止空转。
                if(err!=ERROR_NO_DATA&&err!=ERROR_BROKEN_PIPE)quit=true;
                return false;
            }
        }
        return identity.matches(socket.h)&&active();
    }
    // 同步等待有绝对期限。IStream 的回调中不二次派发 COM 请求。
    bool finish(OVERLAPPED& ov,DWORD& got,ULONGLONG end){
        auto now=GetTickCount64();
        HANDLE set[]={stop,identity.plugin.h,ov.hEvent};
        if(now>=end || WaitForMultipleObjects(3,set,FALSE,static_cast<DWORD>(end-now))!=WAIT_OBJECT_0+2){
            cancel(ov);return false;
        }
        return GetOverlappedResult(socket.h,&ov,&got,FALSE)!=FALSE;
    }
    bool transfer(bool write,BYTE* p,DWORD length,ULONGLONG end){
        while(length){
            if(!active()||GetTickCount64()>=end)return false;
            DWORD n=0,count=std::min<DWORD>(length,65536);
            OVERLAPPED ov{}; ov.hEvent=io.h;ResetEvent(io.h);
            BOOL ok=write?WriteFile(socket.h,p,count,&n,&ov):ReadFile(socket.h,p,count,&n,&ov);
            if(!ok && (GetLastError()!=ERROR_IO_PENDING || !finish(ov,n,end)))return false;
            if(!n||n>count)return false;
            p+=n;length-=n;
        }
        return true;
    }
    bool arm(){
        if(watching)return false;
        pending={};pending.hEvent=ready.h; ResetEvent(ready.h);
        signal=0;
        if(ReadFile(socket.h,&signal,1,nullptr,&pending))SetEvent(ready.h);
        else if(GetLastError()!=ERROR_IO_PENDING)return false;
        watching=true;
        return true;
    }
    bool consume(ULONGLONG end){
        if(!watching)return false;
        watching=false;
        DWORD n=0;
        return finish(pending,n,end)&&n==1;
    }
    bool fetch(DWORD index,Content& output){
        if(!live() || !watching || index>=files.size())return false;
        BYTE ask[5]{'F'};memcpy(ask+1,&index,4);
        auto deadline=GetTickCount64()+readMs;
        until=GetTickCount64()+lifeMs;
        if(!transfer(true,ask,sizeof ask,deadline)||!consume(deadline)||signal!='D')return false;
        BYTE hdr[8]{'D'};
        if(!transfer(false,hdr+1,7,deadline) || memcmp(hdr,"DAT2",4))return false;
        DWORD len=load32(hdr+4);
        auto file=files[index];
        if(len>maxBytes||(file.size!=MAXDWORD && len!=file.size)||!live())return false;
        file.size=len;
        if(!file.valid()||!output.prepare(len))return false;
        Digest digest;
        Inspect check(file.kind);
        Scratch scratch;
        BYTE* block=scratch.data.get();
        if(!block)return false;
        for(DWORD at=0;at<len;){
            auto count=std::min<DWORD>(len-at,blockSize);
            if(!live() || !transfer(false,block,count,GetTickCount64()+readMs)||
                !digest.update(block,count)||!check.update(block,count)||!output.put(at,block,count))return false;
            at+=count;
            until=GetTickCount64()+lifeMs;
        }
        Hash got{},claimed{};
        if(!transfer(false,claimed.data(),static_cast<DWORD>(claimed.size()),GetTickCount64()+readMs)
            ||!digest.finish(got)||got!=claimed||!check.valid()||!arm()||!live())return false;
        BYTE verified='V';
        if(!transfer(true,&verified,1,GetTickCount64()+1500)||!live())return false;
        output.verified=true;
        return true;
    }
    void failed(){cancelled=true;if(watching){cancel(pending);watching=false;}SetEvent(ready.h);}
};
}
