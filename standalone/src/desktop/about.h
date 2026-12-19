// SPDX-License-Identifier: GPL-2.0-only
#pragma once
// 仅在打开时创建。复用主窗口的线程、图标、绘图和更新状态。
namespace about {
using namespace panel;
constexpr UINT perform=WM_APP+35;
constexpr wchar_t className[]=L"AirClip.Desktop.About.v1";
constexpr int pageWidth=484,pageHeight=518;
enum Id:int {product=501,version,subtitle,author,updateTitle,status,check,automatic,
    resources,project,history,feedback,privacy,support,star,copyrightLine,license,notices};
struct Field {int id,x,y,w,h; const wchar_t* name; bool action=false;};
constexpr Field fields[]={
    {product,88,16,100,35,L"AirClip"},
    {version,190,19,102,30,L""},
    {subtitle,89,52,216,22,L"无线剪贴板  ·  Windows x64"},
    {author,309,22,153,44,L"作者  @Hi-Simon",true},
    {updateTitle,41,100,241,26,L"版本更新"},
    {status,41,127,268,42,L""},
    {check,320,110,123,41,L"检查更新",true},
    {automatic,37,177,410,45,L"自动检查并下载更新",true},
    {resources,24,236,410,28,L"帮助与开源"},
    {project,31,272,207,45,L"项目主页",true},
    {history,246,272,207,45,L"更新日志",true},
    {feedback,31,319,207,45,L"问题反馈",true},
    {privacy,246,319,207,45,L"隐私与权限",true},
    {support,30,390,290,68,L"支持作者，查看 GitHub Sponsors",true},
    {star,326,402,117,43,L"为项目点 Star",true},
    {copyrightLine,24,476,180,34,L"© 2026 Hi-Simon"},
    {license,212,475,123,36,L"GPL-2.0-only",true},
    {notices,338,475,124,36,L"第三方许可",true}
};
static_assert(sizeof(fields)/sizeof(fields[0])==notices-product+1);
inline const wchar_t* link(int id){
    // 仅使用固定 HTTPS 地址。赞助页面未公开时 GitHub 将访客带回作者主页。
    switch(id){
    case support:return L"https://github.com/sponsors/Hi-Simon";
    case author:return L"https://github.com/Hi-Simon";
    case star:case project:return L"https://github.com/Hi-Simon/AirClip";
    case history:return L"https://github.com/Hi-Simon/AirClip/releases";
    case feedback:return L"https://github.com/Hi-Simon/AirClip/issues";
    case privacy:return L"https://github.com/Hi-Simon/AirClip/blob/main/standalone/NOTICE.txt";
    case license:return L"https://github.com/Hi-Simon/AirClip/blob/main/LICENSE";
    case notices:return L"https://github.com/Hi-Simon/AirClip/blob/main/licenses/DESKTOP_DEPENDENCIES.txt";
    default:return nullptr;
    }
}
inline bool available(const State& s,int id){
    return !s.closing&&!s.diagnostic&&!s.locked&&(id!=check||!s.checking());
}
inline const wchar_t* label(const State& s,int id){
    if(id==check)return s.checking()?L"请稍候…":s.staged()?L"重启安装":s.checkFailed()?L"重新检查":L"检查更新";
    return s.autoUpdate()?L"关闭自动检查并下载更新":L"开启自动检查并下载更新";
}
inline void external(Graphics& g,float x,float y,DWORD color){
    Pen p(Color(color),1.5f);
    p.SetLineCap(LineCapRound,LineCapRound,DashCapRound);
    g.DrawLine(&p,x,y+8,x+8,y);g.DrawLine(&p,x+1,y,x+8,y);g.DrawLine(&p,x+8,y,x+8,y+7);
}
inline void symbol(Graphics& g,int id,DWORD color){
    Pen p(Color(color),1.6f);
    p.SetLineCap(LineCapRound,LineCapRound,DashCapRound);p.SetLineJoin(LineJoinRound);
    switch(id){
    case project:{
        PointF path[]={{12,22},{21,14},{30,22},{28,22},{28,30},{14,30},{14,22},{12,22}};
        g.DrawLines(&p,path,8);g.DrawLine(&p,21,25,21,30);break;
    }
    case history:
        g.DrawEllipse(&p,13,14,16,16);g.DrawLine(&p,21,17,21,22);g.DrawLine(&p,21,22,25,24);break;
    case feedback:{
        PointF path[]={{13,15},{29,15},{29,26},{21,26},{16,30},{16,26},{13,26},{13,15}};
        g.DrawLines(&p,path,8);g.DrawLine(&p,17,20,25,20);break;
    }
    case privacy:{
        PointF path[]={{21,13},{28,16},{28,23},{26,27},{21,31},{16,27},{14,23},{14,16},{21,13}};
        g.DrawLines(&p,path,9);g.DrawLine(&p,18,22,20,24);g.DrawLine(&p,20,24,24,20);break;
    }
    }
}
constexpr DWORD supportBg=0xffe6effe;
inline void backdrop(Graphics& g){
    g.Clear(Color(paper));logo(g,23,19,52);
    box(g,{22,88,440,140},16,white,0xffdee6f0);
    box(g,{22,268,440,100},16,white,0xffdee6f0);
    box(g,{22,382,440,84},16,supportBg,0xffcfdff4);
    Pen line(Color(0xffe3eaf2));
    g.DrawLine(&line,42,174,442,174);g.DrawLine(&line,42,318,442,318);g.DrawLine(&line,242,280,242,356);
}
inline void paintField(Graphics& g,const State& s,const Field& f,const std::wstring& content,UINT flags){
    const auto w=static_cast<float>(f.w),h=static_cast<float>(f.h);
    const auto id=f.id;
    const bool active=!(flags&ODS_DISABLED),down=(flags&ODS_SELECTED)!=0;
    const DWORD blue=active?(down?0xff123d78:0xff2059aa):dim;
    const DWORD fg=active?ink:dim;
    const bool card=id>=updateTitle&&id<=automatic;
    const bool resource=id>=project&&id<=privacy;
    g.Clear(Color(card||resource?white:id==support||id==star?supportBg:paper));
    const RectF area(0,0,w,h);
    if(id==product)text(g,content,area,25,ink,true);
    else if(id==version){
        box(g,{0,3,w,24},12,0xffdcefef);
        text(g,content,area,13,0xff086660,true,true);
    }else if(id==author){
        box(g,{1,3,w-2,h-6},12,down?0xffd8e4f4:0xffe6eef9);
        text(g,content,{2,0,w-19,h},13,blue,true,true);
        external(g,w-23,18,blue);
    }else if(id==updateTitle||id==resources)text(g,content,area,16,ink,true);
    else if(id==status){
        const DWORD color=s.checkFailed()?0xff995005:s.staged()?0xff006e5c:dim;
        text(g,content,area,13,color,false,false,true);
    }else if(id==check){
        const DWORD fill=!active?0xffe6ecf4:s.staged()?(down?0xff00645a:0xff00796c):(down?0xff164391:0xff2358b6);
        box(g,{1,1,w-2,h-2},11,fill);
        text(g,content,area,14,active?white:dim,true,true);
    }else if(id==automatic){
        text(g,L"自动检查并下载更新",{4,0,w-64,h},14,fg);
        const bool on=s.autoUpdate();
        box(g,{w-50,10,46,26},13,!active?0xffbdc8d5:on?(down?0xff00665d:0xff007f74):0xff95a5b9);
        SolidBrush knob{Color(white)};
        g.FillEllipse(&knob,on?w-27:w-47,13.0f,20.0f,20.0f);
    }else if(resource){
        if(down)box(g,{1,2,w-2,h-4},9,0xffebf1fa);
        symbol(g,id,blue);
        text(g,content,{41,0,w-72,h},14,fg);
        external(g,w-25,18,blue);
    }else if(id==support){
        if(down)box(g,{1,2,w-2,h-4},9,0xffd9e6fd);
        GraphicsPath heart;
        heart.AddBezier(25,44,5,31,18,17,25,27);
        heart.AddBezier(25,27,32,17,45,31,25,44);
        SolidBrush pink{Color(0xffd44c67)};g.FillPath(&pink,&heart);
        text(g,L"支持作者",{47,7,115,25},15,fg,true);
        external(g,119,16,blue);
        text(g,L"通过 GitHub Sponsors 了解赞助",{47,32,242,26},13,blue);
    }else if(id==star){
        box(g,{1,1,w-2,h-2},11,down?0xffd8e4f4:white);
        text(g,L"去点 Star",{0,0,w-16,h},14,blue,true,true);
        external(g,w-25,17,blue);
    }else if(id==license||id==notices){
        text(g,content,{0,0,w-15,h},12.5f,blue,false,true);
        external(g,w-22,14,blue);
    }else text(g,content,area,13,dim);
    if(active&&(flags&ODS_FOCUS)&&!(flags&ODS_NOFOCUSRECT)){
        Pen line(Color(id==check?white:0xff336bc0),1.4f);
        line.SetDashStyle(DashStyleDash);
        GraphicsPath border;roundPath(border,{3,3,w-6,h-6},8);g.DrawPath(&line,&border);
    }
}
class Window {
    HWND hwnd{};
    const State* state{};
    float scale=1.0f;
    static constexpr DWORD style=WS_OVERLAPPED|WS_CAPTION|WS_SYSMENU|WS_CLIPCHILDREN;
    static constexpr DWORD exStyle=WS_EX_CONTROLPARENT;
    int px(int n) const {return static_cast<int>(scale*static_cast<float>(n)+0.5f);}
    void position(HWND owner,UINT dpi,const RECT* desired){
        RECT anchor{};
        if(desired)anchor=*desired;
        else if(IsWindowVisible(owner)&&!IsIconic(owner))GetWindowRect(owner,&anchor);
        else{POINT pt{};GetCursorPos(&pt);anchor={pt.x,pt.y,pt.x+1,pt.y+1};}
        MONITORINFO mi{sizeof(mi)};
        if(!GetMonitorInfoW(MonitorFromRect(&anchor,MONITOR_DEFAULTTONEAREST),&mi))return;
        auto a=mi.rcWork;
        if(!desired&&(!IsWindowVisible(owner)||IsIconic(owner)))anchor=a;
        RECT frame{};
        AdjustWindowRectExForDpi(&frame,style,FALSE,exStyle,dpi);
        // 标题栏和边框可能仍按前一个屏幕的 DPI 计算。按实际客户区再校正一次。
        auto fit=[&](int dx,int dy){
            scale=std::min({dpi/96.0f,(a.right-a.left-dx-4)/float(pageWidth),(a.bottom-a.top-dy-4)/float(pageHeight)});
            if(scale<=0)scale=1;
            const int w=px(pageWidth)+dx,h=px(pageHeight)+dy;
            LONG x=desired?anchor.left:(anchor.left+anchor.right-w)/2;
            LONG y=desired?anchor.top:(anchor.top+anchor.bottom-h)/2;
            x=std::max(a.left,std::min(x,a.right-w));y=std::max(a.top,std::min(y,a.bottom-h));
            SetWindowPos(hwnd,nullptr,x,y,w,h,SWP_NOZORDER|SWP_NOACTIVATE);
        };
        fit(frame.right-frame.left,frame.bottom-frame.top);
        RECT client{},actual{};
        if(GetClientRect(hwnd,&client)&&GetWindowRect(hwnd,&actual)&&
           (client.right!=px(pageWidth)||client.bottom!=px(pageHeight)))
            fit(actual.right-actual.left-client.right,actual.bottom-actual.top-client.bottom);
        for(const auto& f:fields)
            MoveWindow(GetDlgItem(hwnd,f.id),px(f.x),px(f.y),px(f.w),px(f.h),FALSE);
        RedrawWindow(hwnd,nullptr,nullptr,RDW_INVALIDATE|RDW_ALLCHILDREN);
    }
    void click(int id){
        if(!available(*state,id))return;
        if(id==check||id==automatic){
            const auto cmd=id==automatic?software::toggleAuto:state->staged()?software::restart:software::manual;
            SendMessageW(GetWindow(hwnd,GW_OWNER),perform,cmd,reinterpret_cast<LPARAM>(hwnd));
        }else if(auto url=link(id)){
            if(reinterpret_cast<INT_PTR>(ShellExecuteW(hwnd,L"open",url,nullptr,nullptr,SW_SHOWNORMAL))<=32)
                MessageBoxW(hwnd,L"无法打开链接，请检查默认浏览器设置。",L"关于 AirClip",MB_OK|MB_ICONWARNING);
        }
    }
    LRESULT message(UINT msg,WPARAM wp,LPARAM lp){
        switch(msg){
        case WM_CREATE:
            for(const auto& f:fields){
                const auto type=f.action?WS_TABSTOP|BS_OWNERDRAW:SS_OWNERDRAW;
                if(!CreateWindowExW(0,f.action?L"BUTTON":L"STATIC",f.name,WS_CHILD|WS_VISIBLE|type,0,0,1,1,
                    hwnd,reinterpret_cast<HMENU>(INT_PTR(f.id)),GetModuleHandleW(nullptr),nullptr))return -1;
            }
            SetWindowTextW(GetDlgItem(hwnd,version),(L"v"+state->version).c_str());
            return 0;
        case WM_DPICHANGED:
            position(GetWindow(hwnd,GW_OWNER),HIWORD(wp),reinterpret_cast<RECT*>(lp));return 0;
        case WM_ERASEBKGND:return 1;
        case WM_PAINT:{
            PAINTSTRUCT ps{};
            HDC dc=BeginPaint(hwnd,&ps);
            {Graphics g(dc);configure(g,scale);backdrop(g);}
            EndPaint(hwnd,&ps);return 0;
        }
        case WM_DRAWITEM:{
            auto item=reinterpret_cast<DRAWITEMSTRUCT*>(lp);
            if(!item||item->CtlID<product||item->CtlID>notices)break;
            const auto& f=fields[item->CtlID-product];
            wchar_t content[256]{};
            GetWindowTextW(item->hwndItem,content,256);
            Graphics g(item->hDC);configure(g,scale);paintField(g,*state,f,content,item->itemState);
            return TRUE;
        }
        case WM_COMMAND:{
            const auto id=LOWORD(wp);
            if(id==IDCANCEL){destroy();return 0;}
            if(HIWORD(wp)==BN_CLICKED&&id>=product&&id<=notices&&fields[id-product].action&&lp&&
               GetDlgItem(hwnd,id)==reinterpret_cast<HWND>(lp))click(id);
            return 0;
        }
        case WM_CLOSE:destroy();return 0;
        case WM_NCDESTROY:{
            auto previous=hwnd;hwnd=nullptr;state=nullptr;
            SetWindowLongPtrW(previous,GWLP_USERDATA,0);
            return DefWindowProcW(previous,msg,wp,lp);
        }
        }
        return DefWindowProcW(hwnd,msg,wp,lp);
    }
    static LRESULT CALLBACK wnd(HWND w,UINT msg,WPARAM wp,LPARAM lp) noexcept{
        auto self=reinterpret_cast<Window*>(GetWindowLongPtrW(w,GWLP_USERDATA));
        if(msg==WM_NCCREATE){
            self=static_cast<Window*>(reinterpret_cast<CREATESTRUCTW*>(lp)->lpCreateParams);
            self->hwnd=w;
            SetWindowLongPtrW(w,GWLP_USERDATA,reinterpret_cast<LONG_PTR>(self));
        }
        try{return self?self->message(msg,wp,lp):DefWindowProcW(w,msg,wp,lp);}
        catch(...){return msg==WM_CREATE?-1:0;}
    }
public:
    HWND handle()const{return hwnd;}
    void destroy(){if(hwnd)DestroyWindow(hwnd);}
    void refresh(){
        if(!hwnd)return;
        auto put=[&](int id,const wchar_t* value){
            auto child=GetDlgItem(hwnd,id);
            wchar_t old[256]{};GetWindowTextW(child,old,256);
            if(wcscmp(old,value)!=0){
                SetWindowTextW(child,value);InvalidateRect(child,nullptr,FALSE);
            }
        };
        put(status,state->updateText.empty()?L"从 GitHub 获取正式版本":state->updateText.c_str());
        put(check,label(*state,check));put(automatic,label(*state,automatic));
        for(const auto& f:fields)if(f.action){
            const auto child=GetDlgItem(hwnd,f.id);
            const bool active=available(*state,f.id);
            if(bool(IsWindowEnabled(child))!=active){
                if(!active&&GetFocus()==child)SetFocus(GetDlgItem(hwnd,automatic));
                EnableWindow(child,active);
            }
        }
    }
    bool open(HWND owner,const State& model,HICON icon,HICON smallIcon){
        if(hwnd){ShowWindow(hwnd,SW_SHOWNORMAL);SetForegroundWindow(hwnd);return true;}
        WNDCLASSW wc{};wc.hInstance=GetModuleHandleW(nullptr);wc.lpfnWndProc=wnd;
        wc.lpszClassName=className;wc.hCursor=LoadCursorW(nullptr,IDC_ARROW);
        if(!RegisterClassW(&wc)&&GetLastError()!=ERROR_CLASS_ALREADY_EXISTS)return false;
        state=&model;
        if(!CreateWindowExW(exStyle,className,L"关于 AirClip",style,0,0,pageWidth,pageHeight,
            owner,nullptr,wc.hInstance,this))return false;
        SendMessageW(hwnd,WM_SETICON,ICON_SMALL,reinterpret_cast<LPARAM>(smallIcon?smallIcon:icon));
        SendMessageW(hwnd,WM_SETICON,ICON_BIG,reinterpret_cast<LPARAM>(icon));
        DWORD corners=2;DwmSetWindowAttribute(hwnd,33,&corners,sizeof(corners));
        position(owner,GetDpiForWindow(owner),nullptr);
        refresh();
        ShowWindow(hwnd,SW_SHOWNORMAL);SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        return true;
    }
    bool route(MSG& m){
        if(!hwnd||!(m.hwnd==hwnd||IsChild(hwnd,m.hwnd)))return false;
        if(m.message==WM_KEYDOWN){
            if(m.wParam==VK_ESCAPE){destroy();return true;}
            if(m.wParam==VK_RETURN){
                auto id=GetDlgCtrlID(m.hwnd);
                if(id>=product&&id<=notices&&fields[id-product].action)SendMessageW(m.hwnd,BM_CLICK,0,0);
                return true;
            }
        }
        if(!IsDialogMessageW(hwnd,&m)){TranslateMessage(&m);DispatchMessageW(&m);}
        return true;
    }
};
}
