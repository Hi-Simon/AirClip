// SPDX-License-Identifier: GPL-2.0-only
// 真实窗口事件处理器。外部链接和更新使用替身，只有 preview 模式显示窗口。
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
static bool preview{};
static void display(HWND w,int command){
    if(!preview)return;
    ShowWindow(w,command);
    if(command==SW_SHOWNORMAL&&!IsWindowVisible(w))ShowWindow(w,SW_SHOWNORMAL);
}
static void activate(HWND w){if(preview)SetForegroundWindow(w);}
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
#define ShowWindow(w,x) display(w,x)
#define SetForegroundWindow(w) activate(w)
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
static void render(ui::App& app,float scale){
    Bitmap pic(int(panel::width*scale+0.5f),int(panel::height*scale+0.5f),PixelFormat32bppARGB);
    {
        Graphics view(&pic);
        const auto& codes=app.info.pictures();
        auto saved=view.Save();panel::configure(view,scale);
        if(app.info.active())about::backdrop(view,codes);else panel::draw(view,app.state);
        view.Restore(saved);
        auto item=[&](const auto& f,auto paint){
            Bitmap part(int(f.w*scale+0.5f),int(f.h*scale+0.5f),PixelFormat32bppARGB);
            {Graphics g(&part);panel::configure(g,scale);paint(g);}
            view.DrawImage(&part,int(f.x*scale+0.5f),int(f.y*scale+0.5f),part.GetWidth(),part.GetHeight());
        };
        if(app.info.active()){
            for(auto spec:about::fields)if(about::shown(spec,codes)){
                auto f=about::placed(spec,codes);
                item(f,[&](Graphics& g){
                    const UINT flags=IsWindowEnabled(GetDlgItem(app.main,f.id))?0:ODS_DISABLED;
                    about::paintField(g,app.state,f,readText(app.main,f.id),flags,codes);
                });
            }
        }else for(const auto& f:panel::items)
            item(f,[&](Graphics& g){panel::button(g,app.state,f.id,false,false);});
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
// 同一主窗口的离线预览。只允许导航和展开，未注册托盘、网络、更新或设备回调。
static LRESULT CALLBACK previewWnd(HWND w,UINT msg,WPARAM wp,LPARAM lp){
    if(msg==WM_COMMAND){
        const auto id=LOWORD(wp);
        if(id!=panel::upgrades&&id!=about::back&&id!=about::supportTitle&&id!=IDCANCEL)return 0;
    }
    if(msg==WM_CLOSE){DestroyWindow(w);return 0;}
    if(msg==WM_CREATE||msg==WM_NCCREATE||msg==WM_DESTROY||msg==WM_ERASEBKGND||
       msg==WM_PAINT||msg==WM_DRAWITEM||msg==WM_COMMAND||msg==WM_DPICHANGED||
       msg==WM_SHOWWINDOW||msg==WM_SIZE)
        return ui::App::wnd(w,msg,wp,lp);
    return DefWindowProcW(w,msg,wp,lp);
}
static void showPreview(const wchar_t* version){
    preview=true;
    ui::App app;app.upgrade=fakeUpdate;
    app.state.version=version;
    app.state.detail=L"本地预览。点击右上角「关于」查看新版页面。";
    line=L"本地预览 · 更新和外链已停用";
    WNDCLASSW wc{};wc.hInstance=GetModuleHandleW(nullptr);wc.lpfnWndProc=previewWnd;
    wc.lpszClassName=L"AirClip.Preview.Navigation";wc.hCursor=LoadCursorW(nullptr,IDC_ARROW);
    if(!RegisterClassW(&wc))return;
    app.scale=GetDpiForSystem()/96.f;
    auto r=app.rect();const int w=r.right-r.left,h=r.bottom-r.top;
    RECT area{};SystemParametersInfoW(SPI_GETWORKAREA,0,&area,0);
    auto main=CreateWindowExW(0,wc.lpszClassName,L"AirClip · 本地交互预览",ui::App::style,
        std::max(area.left,(area.left+area.right-w)/2),std::max(area.top,(area.top+area.bottom-h)/2),
        w,h,nullptr,nullptr,wc.hInstance,&app);
    if(!main)return;
    display(main,SW_SHOWNORMAL);activate(main);
    MSG m{};
    while(GetMessageW(&m,nullptr,0,0)>0){
        if(app.info.route(m))continue;
        if(!IsDialogMessageW(main,&m)){TranslateMessage(&m);DispatchMessageW(&m);}
    }
}
static BOOL CALLBACK countWindow(HWND win,LPARAM param){
    // 聚焦首个按钮后，系统可能首次创建隐藏的输入法窗口。任何可见窗口和其他隐藏窗口仍计入。
    wchar_t cls[256]{};GetClassNameW(win,cls,256);
    if(!IsWindowVisible(win)&&(!wcscmp(cls,L"IME")||!wcscmp(cls,L"MSCTFIME UI")))return TRUE;
    ++*reinterpret_cast<int*>(param);return TRUE;
}
static int topLevels(){
    int n=0;EnumThreadWindows(GetCurrentThreadId(),countWindow,reinterpret_cast<LPARAM>(&n));return n;
}
static RECT bounds(HWND win){RECT r{};assert(GetWindowRect(win,&r));return r;}
static bool visibleStyle(HWND win){return win&&(GetWindowLongPtrW(win,GWL_STYLE)&WS_VISIBLE)!=0;}
static void run(const wchar_t* version,const wchar_t* shot){
    ui::App host;host.state.version=version;host.initialized=true;host.upgrade=fakeUpdate;
    WNDCLASSW wc{};wc.hInstance=GetModuleHandleW(nullptr);
    wc.lpszClassName=L"AirClip.About.OfflineTest";wc.lpfnWndProc=ui::App::wnd;
    assert(RegisterClassW(&wc));
    HWND main=CreateWindowExW(0,wc.lpszClassName,L"",ui::App::style,0,0,500,620,nullptr,nullptr,wc.hInstance,&host);
    assert(main&&host.main==main&&!host.info.active());
    assert(host.icon&&host.smallIcon&&host.smallIcon!=host.icon);
    assert(FindResourceW(wc.hInstance,MAKEINTRESOURCEW(101),MAKEINTRESOURCEW(14)));
    assert(FindResourceW(wc.hInstance,MAKEINTRESOURCEW(102),MAKEINTRESOURCEW(10)));
    assert(readText(main,panel::upgrades)==L"关于 AirClip");
    const HWND w=main;
    auto click=[&](int id){SendDlgItemMessageW(main,id,BM_CLICK,0,0);};
    auto panelShown=[&](bool home){
        assert(host.main==main&&IsWindow(main)&&host.info.active()!=home);
        for(const auto& f:panel::items)assert(visibleStyle(GetDlgItem(main,f.id))==home);
        assert(visibleStyle(GetDlgItem(main,about::back))!=home);
    };
    panelShown(true);
    if(shot&&wcsncmp(shot,L"home",4)==0){
        render(host,wcscmp(shot,L"home-large")==0?1.5f:1.f);
        DestroyWindow(main);return;
    }
    const int before=topLevels();assert(before==1);
    auto stable=[&](RECT original){
        auto now=bounds(main);
        const int after=topLevels();
        if(!EqualRect(&original,&now)||before!=after){
            fprintf(stderr,"frame %ld,%ld %ld,%ld -> %ld,%ld %ld,%ld, windows %d -> %d\n",
                original.left,original.top,original.right,original.bottom,
                now.left,now.top,now.right,now.bottom,before,after);
            EnumThreadWindows(GetCurrentThreadId(),[](HWND win,LPARAM)->BOOL{
                wchar_t cls[256]{};GetClassNameW(win,cls,256);
                fprintf(stderr,"class %ls, visible %d\n",cls,IsWindowVisible(win));return TRUE;
            },0);
            assert(false);
        }
    };
    const auto initialFrame=bounds(main);
    click(panel::upgrades);panelShown(false);stable(initialFrame);
    assert(readText(w,about::back)==L"返回同步面板");
    assert(HICON(SendMessageW(main,WM_GETICON,ICON_SMALL,0))==host.smallIcon);
    assert(HICON(SendMessageW(main,WM_GETICON,ICON_BIG,0))==host.icon);
    assert(!manuals&&!changes&&lastLink.empty());
    // 托盘命令和主窗口入口重复触发，窗口和按钮都不重复创建。
    auto originalBack=GetDlgItem(main,about::back);
    host.click(panel::upgrades);panelShown(false);stable(initialFrame);
    assert(GetDlgItem(main,about::back)==originalBack);
    click(panel::toggle);assert(!confirmations);
    assert(readText(w,about::author)==L"作者  @Hi-Simon");
    assert(readText(w,about::version)==L"v"+host.state.version);
    assert(readText(w,about::status)==line);
    auto wake=[&](unsigned flags,const wchar_t* text){
        bits=flags;line=text;SendMessageW(main,software::wake,0,0);
        assert(readText(w,about::status)==text);
    };
    const auto& codes=host.info.pictures();
    const bool included=FindResourceW(wc.hInstance,MAKEINTRESOURCEW(103),MAKEINTRESOURCEW(10))!=nullptr;
    assert(included==(FindResourceW(wc.hInstance,MAKEINTRESOURCEW(104),MAKEINTRESOURCEW(10))!=nullptr));
    auto collapsed=[&]{
        assert(!codes.visible()&&!GetDlgItem(w,about::wechat)&&!GetDlgItem(w,about::alipay));
        panelShown(false);
    };
    collapsed();
    assert(support_ui::Codes::bundled()==included);
    assert(bool(GetWindowLongPtrW(GetDlgItem(w,about::supportTitle),GWL_STYLE)&WS_TABSTOP)==included);
    const bool expandedShot=shot&&wcsncmp(shot,L"expanded-",9)==0;
    auto entry=bounds(GetDlgItem(w,about::supportTitle));
    if(!shot||expandedShot)click(about::supportTitle);
    stable(initialFrame);auto anchored=bounds(GetDlgItem(w,about::supportTitle));assert(EqualRect(&entry,&anchored));
    if(expandedShot)shot+=9;
    const bool expected=included&&(!shot||expandedShot);
    assert(codes.visible()==expected&&host.info.active());
    for(int id:{about::wechat,about::alipay}){
        auto item=GetDlgItem(w,id);
        assert(bool(item)==expected&&!about::link(id));
        if(item){
            assert(GetWindowLongPtrW(item,GWL_STYLE)&WS_VISIBLE);
            assert(!(GetWindowLongPtrW(item,GWL_STYLE)&WS_TABSTOP));
            SendMessageW(w,WM_COMMAND,MAKEWPARAM(id,BN_CLICKED),reinterpret_cast<LPARAM>(item));
        }
    }
    assert(!about::link(about::supportTitle)&&lastLink.empty());
    if(shot){
        if(wcscmp(shot,L"ready")==0)wake(5,L"新版已下载并验签，下次启动自动安装");
        if(wcscmp(shot,L"error")==0)wake(9,L"未能完全恢复旧版，请保留 .airclip-update 目录并重新安装独立版");
        const auto scale=wcscmp(shot,L"large")==0?1.5f:wcscmp(shot,L"dpi125")==0?1.25f:
            wcscmp(shot,L"dpi200")==0?2.f:wcscmp(shot,L"compact")==0?0.85f:1.f;
        render(host,scale);
        DestroyWindow(main);return;
    }
    auto checkBounds=[&]{
        for(UINT dpi:{96u,120u,144u,192u,96u}){
            RECT pos{0,0,640,680};
            SendMessageW(w,WM_DPICHANGED,MAKELONG(dpi,dpi),reinterpret_cast<LPARAM>(&pos));
            // 合成的 WM_DPICHANGED 只改变应用的缩放，不会让系统改变真实显示器的标题栏厚度。
            // 仅在模拟另一块屏幕时补偿这部分差值，真实 DPI 直接检验生产代码的窗口尺寸。
            const auto width=MulDiv(panel::width,dpi,96),height=MulDiv(panel::height,dpi,96);
            RECT full{};GetClientRect(w,&full);
            if(GetDpiForWindow(w)!=dpi){
                const auto frame=bounds(w);
                assert(SetWindowPos(w,nullptr,0,0,width+frame.right-frame.left-full.right,
                    height+frame.bottom-frame.top-full.bottom,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE));
                GetClientRect(w,&full);
            }
            assert(full.right==width&&full.bottom==height);
            for(const auto& f:about::fields)if(about::shown(f,codes)){
                auto item=GetDlgItem(w,f.id);assert(item&&GetWindowTextLengthW(item)>0);
                RECT r{};GetWindowRect(item,&r);MapWindowPoints(nullptr,w,(POINT*)&r,2);
                if(r.left<0||r.right>full.right||r.top<0||r.bottom>full.bottom){
                    fprintf(stderr,"dpi %u field %d bounds %ld,%ld .. %ld,%ld client %ldx%ld\n",
                        dpi,f.id,r.left,r.top,r.right,r.bottom,full.right,full.bottom);
                    assert(false);
                }
                for(auto& prior:about::fields){
                    if(prior.id>=f.id)break;
                    if(!about::shown(prior,codes))continue;
                    RECT other{},intersection{};GetWindowRect(GetDlgItem(w,prior.id),&other);MapWindowPoints(nullptr,w,(POINT*)&other,2);
                    if(IntersectRect(&intersection,&r,&other)){
                        fprintf(stderr,"dpi %u overlap %d and %d\n",dpi,f.id,prior.id);
                        assert(false);
                    }
                }
            }
        }
    };
    checkBounds();
    if(included){
        assert(readText(w,about::supportTitle).find(L"收起")!=std::wstring::npos);
        host.redraw();assert(codes.visible());
        click(about::supportTitle);collapsed();checkBounds();
        assert(readText(w,about::supportTitle).find(L"展开")!=std::wstring::npos);
        MSG key{};key.hwnd=GetDlgItem(w,about::supportTitle);key.message=WM_KEYDOWN;key.wParam=VK_RETURN;
        assert(host.info.route(key)&&codes.visible());
        key.wParam=VK_ESCAPE;assert(host.info.route(key));collapsed();
        assert(host.info.active());
        click(about::supportTitle);assert(codes.visible());
        SendMessageW(w,WM_COMMAND,IDCANCEL,0);collapsed();
        assert(host.info.active()&&lastLink.empty()&&!manuals&&!changes);
    }
    for(int id:{about::author,about::project,about::feedback,about::history,about::license,about::privacy,about::notices,about::star}){
        lastLink.clear();click(id);
        assert(lastLink==about::link(id));
        assert(lastLink==L"https://github.com/Hi-Simon"||lastLink.starts_with(L"https://github.com/Hi-Simon/AirClip"));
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
    click(about::supportTitle);assert(codes.visible()==included);
    host.state.locked=true;host.redraw();
    collapsed();click(about::supportTitle);collapsed();
    assert(!IsWindowEnabled(GetDlgItem(w,about::check)));click(about::check);assert(!confirmations);
    host.state.locked=false;host.redraw();collapsed();
    click(about::check);assert(confirmations==1&&!host.restartRequested&&!host.state.closing);
    MSG msg{};msg.hwnd=GetDlgItem(w,about::author);msg.message=WM_KEYDOWN;msg.wParam=VK_RETURN;
    lastLink.clear();assert(host.info.route(msg));assert(lastLink==about::link(about::author));
    msg.wParam=VK_ESCAPE;assert(host.info.route(msg));panelShown(true);
    assert(!codes.visible());
    auto reopen=[&]{
        auto frame=bounds(main);
        click(panel::upgrades);collapsed();stable(frame);
        click(about::supportTitle);assert(codes.visible()==included);stable(frame);
    };
    reopen();click(about::back);panelShown(true);assert(!codes.visible());
    reopen();SendMessageW(main,WM_SHOWWINDOW,FALSE,0);panelShown(true);assert(!codes.visible());
    reopen();SendMessageW(main,WM_SIZE,SIZE_MINIMIZED,0);collapsed();
    MSG left{};left.hwnd=GetDlgItem(main,about::back);left.message=WM_SYSKEYDOWN;
    left.wParam=VK_LEFT;left.lParam=1L<<29;assert(host.info.route(left));panelShown(true);
    host.state.flags=panel::enabled|panel::paired|panel::fileSync|panel::trusted|panel::online;
    const auto currentFlags=host.state.flags;
    auto initial=GetGuiResources(GetCurrentProcess(),GR_USEROBJECTS);
    const auto gdi=GetGuiResources(GetCurrentProcess(),GR_GDIOBJECTS);
    for(int i=0;i<50;++i){
        auto frame=bounds(main);
        reopen();
        if(i%2){click(about::supportTitle);collapsed();}
        click(about::back);panelShown(true);stable(frame);
        assert(!codes.visible()&&host.state.flags==currentFlags);
        for(const auto& f:about::fields)assert(!GetDlgItem(main,f.id));
    }
    assert(GetGuiResources(GetCurrentProcess(),GR_USEROBJECTS)<=initial+1);
    assert(GetGuiResources(GetCurrentProcess(),GR_GDIOBJECTS)<=gdi+1);
    reopen();DestroyWindow(main);assert(!host.info.active()&&!codes.visible());
    puts(included?"通过 单窗口、双码、位置、键盘、锁屏、四档缩放、更新与 50 轮导航":"通过 单窗口无双码布局、托盘、键盘、更新和 50 轮导航");
}
int wmain(int argc,wchar_t** argv){
    _set_error_mode(_OUT_TO_STDERR);
    _set_abort_behavior(0,_CALL_REPORTFAULT);
    if(argc<2)return 2;
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    ULONG_PTR token{};GdiplusStartupInput in;assert(GdiplusStartup(&token,&in,nullptr)==Ok);
    if(argc>2&&wcscmp(argv[2],L"preview")==0)showPreview(argv[1]);
    else run(argv[1],argc>2?argv[2]:nullptr);
    GdiplusShutdown(token);
    return 0;
}
