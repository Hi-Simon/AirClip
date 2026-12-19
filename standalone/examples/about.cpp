// SPDX-License-Identifier: GPL-2.0-only
// 编译真实窗口事件处理器。替换外部打开、显示和更新回调，不接触同步、手机或用户数据。
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#define UNICODE
#define _UNICODE
#include <winsock2.h>
#include <windows.h>
#include <shellapi.h>
#include <objidl.h>
#include <gdiplus.h>
#include <cassert>
#include <cstdio>
#include <string>
#include <vector>
#include <wincrypt.h>
static std::wstring lastLink;
static int confirmations{};
static HINSTANCE TestOpen(HWND,LPCWSTR verb,LPCWSTR url,LPCWSTR,LPCWSTR,int){
    assert(wcscmp(verb,L"open")==0);lastLink=url;
    return reinterpret_cast<HINSTANCE>(INT_PTR(42));
}
static int TestBox(HWND,LPCWSTR,LPCWSTR,UINT type){
    assert(type&MB_YESNO);++confirmations;return IDNO;
}
#define ShellExecuteW TestOpen
#define MessageBoxW TestBox
#define ShowWindow(w,x) ((void)0)
#define SetForegroundWindow(w) ((void)0)
#include "../src/desktop.cpp"
#undef ShowWindow
#undef SetForegroundWindow
#undef ShellExecuteW
#undef MessageBoxW

using namespace Gdiplus;
static std::wstring line=L"每天自动检查，下载后下次启动安装";
static unsigned bits=1,manuals=0,changes=0;
static unsigned fakeUpdate(UINT command,wchar_t* dest,UINT size){
    if(command==software::manual){
        ++manuals;bits|=2;line=L"正在从 GitHub 检查独立版更新…";
    }else if(command==software::toggleAuto){
        ++changes;bits^=1;line=(bits&1)?L"已开启每天自动检查和下载":L"自动更新已关闭，可手动检查";
    }else assert(command==software::poll);
    wcsncpy_s(dest,size,line.c_str(),_TRUNCATE);
    return bits;
}
static std::wstring readText(HWND w,int id){
    wchar_t value[256]{};GetDlgItemTextW(w,id,value,256);return value;
}
// 在内存中绘制同一组控件。预览只编码测试程序生成的像素，不读取桌面。
static void render(HWND w,const panel::State& model,float scale){
    Bitmap pic(int(about::pageWidth*scale),int(about::pageHeight*scale),PixelFormat32bppARGB);
    {
        Graphics view(&pic);
        {auto saved=view.Save();panel::configure(view,scale);about::backdrop(view);view.Restore(saved);}
        for(auto& f:about::fields){
            Bitmap part(int(f.w*scale+0.5f),int(f.h*scale+0.5f),PixelFormat32bppARGB);
            {
                Graphics g(&part);panel::configure(g,scale);
                about::paintField(g,model,f,readText(w,f.id),IsWindowEnabled(GetDlgItem(w,f.id))?0:ODS_DISABLED);
            }
            view.DrawImage(&part,int(f.x*scale+0.5f),int(f.y*scale+0.5f),part.GetWidth(),part.GetHeight());
        }
    }
    IStream* stream=nullptr;
    assert(CreateStreamOnHGlobal(nullptr,TRUE,&stream)==S_OK);
    CLSID png={0x557cf406,0x1a04,0x11d3,{0x9a,0x73,0,0,0xf8,0x1e,0xf3,0x2e}};
    assert(pic.Save(stream,&png,nullptr)==Ok);
    STATSTG stat{};assert(stream->Stat(&stat,STATFLAG_NONAME)==S_OK);
    assert(stream->Seek({},STREAM_SEEK_SET,nullptr)==S_OK);
    auto len=stat.cbSize.LowPart;assert(len&&len<2000000);
    std::vector<BYTE> data(len);assert(stream->Read(data.data(),len,nullptr)==S_OK);stream->Release();
    DWORD n=0;
    const auto flags=CRYPT_STRING_BASE64|CRYPT_STRING_NOCRLF;
    assert(CryptBinaryToStringA(data.data(),len,flags,nullptr,&n));
    std::vector<char> buf(n);assert(CryptBinaryToStringA(data.data(),len,flags,buf.data(),&n));
    printf("PNG=%s\n",buf.data());
}
static void run(const wchar_t* version,const wchar_t* shot){
    ui::App host;host.state.version=version;host.initialized=true;host.upgrade=fakeUpdate;
    WNDCLASSW wc{};wc.hInstance=GetModuleHandleW(nullptr);
    wc.lpszClassName=L"AirClip.About.OfflineTest";wc.lpfnWndProc=ui::App::wnd;
    assert(RegisterClassW(&wc));
    HWND main=CreateWindowExW(0,wc.lpszClassName,L"",ui::App::style,0,0,500,620,nullptr,nullptr,wc.hInstance,&host);
    assert(main&&host.main==main&&!host.info.handle());
    assert(host.icon&&host.smallIcon&&host.smallIcon!=host.icon);
    assert(FindResourceW(wc.hInstance,MAKEINTRESOURCEW(101),MAKEINTRESOURCEW(14)));
    assert(FindResourceW(wc.hInstance,MAKEINTRESOURCEW(102),MAKEINTRESOURCEW(10)));
    assert(readText(main,panel::upgrades)==L"关于 AirClip");
    SendDlgItemMessageW(main,panel::upgrades,BM_CLICK,0,0);
    auto w=host.info.handle();assert(w&&!IsWindowVisible(main));
    assert(HICON(SendMessageW(w,WM_GETICON,ICON_SMALL,0))==host.smallIcon);
    assert(HICON(SendMessageW(w,WM_GETICON,ICON_BIG,0))==host.icon);
    assert(!manuals&&!changes&&lastLink.empty());
    host.click(panel::upgrades);assert(w==host.info.handle());
    assert(readText(w,about::author)==L"作者  @Hi-Simon");
    assert(readText(w,about::version)==L"v"+host.state.version);
    assert(readText(w,about::status)==line);
    auto click=[&](int id){SendDlgItemMessageW(w,id,BM_CLICK,0,0);};
    auto wake=[&](unsigned flags,const wchar_t* text){
        bits=flags;line=text;SendMessageW(main,software::wake,0,0);
        assert(readText(w,about::status)==text);
    };
    if(shot){
        if(wcscmp(shot,L"ready")==0)wake(5,L"新版已下载并验签，下次启动自动安装");
        if(wcscmp(shot,L"error")==0)wake(9,L"未能完全恢复旧版，请保留 .airclip-update 目录并重新安装独立版");
        render(w,host.state,wcscmp(shot,L"large")==0?1.5f:1.f);
        DestroyWindow(main);return;
    }
    for(UINT dpi:{96u,120u,144u,192u}){
        RECT pos{0,0,640,680};
        SendMessageW(w,WM_DPICHANGED,MAKELONG(dpi,dpi),reinterpret_cast<LPARAM>(&pos));
        RECT full{};GetClientRect(w,&full);
        for(const auto& f:about::fields){
            auto item=GetDlgItem(w,f.id);assert(item&&GetWindowTextLengthW(item)>0);
            RECT r{};GetWindowRect(item,&r);MapWindowPoints(nullptr,w,(POINT*)&r,2);
            if(r.left<0||r.right>full.right||r.top<0||r.bottom>full.bottom){
                fprintf(stderr,"dpi %u field %d bounds %ld,%ld .. %ld,%ld client %ldx%ld\n",
                    dpi,f.id,r.left,r.top,r.right,r.bottom,full.right,full.bottom);
                assert(false);
            }
            for(auto& prior:about::fields){
                if(prior.id>=f.id)break;
                RECT other{},intersection{};GetWindowRect(GetDlgItem(w,prior.id),&other);MapWindowPoints(nullptr,w,(POINT*)&other,2);
                assert(!IntersectRect(&intersection,&r,&other));
            }
        }
    }
    for(int id:{about::author,about::project,about::feedback,about::history,about::license,about::privacy,about::notices,about::support,about::star}){
        lastLink.clear();click(id);
        assert(lastLink==about::link(id));
        if(id==about::support)assert(lastLink==L"https://github.com/sponsors/Hi-Simon");
        else assert(lastLink==L"https://github.com/Hi-Simon"||lastLink.starts_with(L"https://github.com/Hi-Simon/AirClip"));
    }
    assert(!about::link(666));
    click(about::automatic);assert(changes==1&&!host.state.autoUpdate());
    click(about::automatic);assert(changes==2&&host.state.autoUpdate());
    click(about::check);assert(manuals==1&&host.state.checking());
    click(about::check);assert(manuals==1&&!IsWindowEnabled(GetDlgItem(w,about::check)));
    wake(9,L"暂时无法访问 GitHub，请稍后重试");
    assert(readText(w,about::check)==L"重新检查");
    wake(1,L"当前已是最新版");
    assert(readText(w,about::check)==L"检查更新");
    wake(5,L"新版已就绪，可重启安装");assert(readText(w,about::check)==L"重启安装");
    host.state.locked=true;host.redraw();
    assert(!IsWindowEnabled(GetDlgItem(w,about::check)));click(about::check);assert(!confirmations);
    host.state.locked=false;host.redraw();
    click(about::check);assert(confirmations==1&&!host.restartRequested&&!host.state.closing);
    MSG msg{};msg.hwnd=GetDlgItem(w,about::author);msg.message=WM_KEYDOWN;msg.wParam=VK_RETURN;
    lastLink.clear();assert(host.info.route(msg));assert(lastLink==about::link(about::author));
    msg.wParam=VK_ESCAPE;assert(host.info.route(msg));assert(!host.info.handle());
    auto initial=GetGuiResources(GetCurrentProcess(),GR_USEROBJECTS);
    const auto gdi=GetGuiResources(GetCurrentProcess(),GR_GDIOBJECTS);
    for(int i=0;i<50;++i){
        host.click(panel::upgrades);assert(host.info.handle());
        SendMessageW(host.info.handle(),WM_CLOSE,0,0);assert(!host.info.handle());
    }
    assert(GetGuiResources(GetCurrentProcess(),GR_USEROBJECTS)<=initial+1);
    assert(GetGuiResources(GetCurrentProcess(),GR_GDIOBJECTS)<=gdi+1);
    host.click(panel::upgrades);DestroyWindow(main);assert(!host.info.handle());
    puts("PASS about: owner, keyboard, links, state, lock, restart, DPI, 50 close cycles");
}
int wmain(int argc,wchar_t** argv){
    _set_error_mode(_OUT_TO_STDERR);
    assert(argc>=2);
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    ULONG_PTR token{};GdiplusStartupInput in;assert(GdiplusStartup(&token,&in,nullptr)==Ok);
    run(argv[1],argc>2?argv[2]:nullptr);
    GdiplusShutdown(token);
    return 0;
}
