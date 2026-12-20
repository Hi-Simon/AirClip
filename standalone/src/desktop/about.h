// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include "support.h"

// 关于页只创建主窗口的子控件。坐标、DPI 和返回导航均由同一个主窗口管理。
namespace about {
using namespace panel;
enum Id:int {back=501,product,version,subtitle,author,updateTitle,status,check,automatic,
    supportTitle,star,resources,project,history,feedback,privacy,copyrightLine,license,notices,wechat,alipay};
struct Field {int id,x,y,w,h; const wchar_t* name; bool action=false;};
constexpr Field fields[]={
    {back,22,13,41,41,L"返回同步面板",true},
    {product,75,6,144,32,L"关于 AirClip"},
    {version,221,9,77,27,L""},
    {subtitle,76,39,222,21,L"无线剪贴板  ·  Windows x64"},
    {author,305,12,157,42,L"作者  @Hi-Simon",true},
    {updateTitle,41,75,238,24,L"版本更新"},
    {status,41,99,268,40,L""},
    {check,320,86,123,41,L"检查更新",true},
    {automatic,37,143,410,45,L"自动检查并下载更新",true},
    {supportTitle,22,201,316,42,L"支持作者",true},
    {star,348,201,114,42,L"为项目点 Star",true},
    {resources,24,251,422,32,L"帮助与开源"},
    {project,30,294,424,51,L"项目主页",true},
    {history,30,348,424,51,L"更新日志",true},
    {feedback,30,402,424,51,L"问题反馈",true},
    {privacy,30,456,424,51,L"隐私与权限",true},
    {copyrightLine,24,522,180,34,L"© 2026 Hi-Simon"},
    {license,212,521,123,36,L"GPL-2.0-only",true},
    {notices,338,521,124,36,L"第三方许可",true},
    {wechat,22,251,214,234,L"微信收款二维码"},
    {alipay,248,251,214,234,L"支付宝收款二维码"}
};
static_assert(sizeof(fields)/sizeof(fields[0])==alipay-back+1);
inline bool owns(UINT id){return id>=back&&id<=alipay;}
inline bool shown(const Field& f,const support_ui::Codes& codes){
    if(f.id==resources)return !codes.visible();
    return f.id<wechat||codes.visible();
}
inline bool actionable(const Field& f){
    return f.action&&(f.id!=supportTitle||support_ui::Codes::bundled());
}
inline Field placed(Field f,const support_ui::Codes& codes){
    // 展开后链接仍可用。只改变下面的排版，入口、页脚和窗口位置保持不变。
    if(codes.visible()&&f.id>=project&&f.id<=privacy){
        f.x=24+(f.id-project)*110;f.y=488;f.w=106;f.h=31;
    }
    return f;
}
inline const wchar_t* link(int id){
    // 仅明确点击的外链使用固定 HTTPS 地址。
    switch(id){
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
    return id==back||(!s.closing&&!s.diagnostic&&!s.locked&&(id!=check||!s.checking()));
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
inline void backdrop(Graphics& g,const support_ui::Codes& codes){
    g.Clear(Color(paper));
    box(g,{22,68,440,124},16,white,0xffdee6f0);
    Pen line(Color(0xffe3eaf2));
    g.DrawLine(&line,42,141,442,141);
    if(!codes.visible()){
        box(g,{22,288,440,225},16,white,0xffdee6f0);
        for(int y:{346,400,454})g.DrawLine(&line,43,y,441,y);
    }
}
inline void paintField(Graphics& g,const State& s,const Field& f,const std::wstring& content,UINT flags,
                       const support_ui::Codes& codes){
    const auto w=static_cast<float>(f.w),h=static_cast<float>(f.h);
    const auto id=f.id;
    const bool active=!(flags&ODS_DISABLED),down=(flags&ODS_SELECTED)!=0;
    const DWORD blue=active?(down?0xff123d78:0xff2059aa):dim;
    const DWORD fg=active?ink:dim;
    const bool card=id>=updateTitle&&id<=automatic;
    const bool resource=id>=project&&id<=privacy;
    g.Clear(Color(card||(resource&&!codes.visible())?white:paper));
    const RectF area(0,0,w,h);
    if(id==back){
        box(g,{1,1,w-2,h-2},12,down?0xffd4e2fa:white,0xffdce5ef);
        Pen arrow(Color(blue),2.0f);
        arrow.SetLineCap(LineCapRound,LineCapRound,DashCapRound);
        arrow.SetLineJoin(LineJoinRound);
        PointF shape[]={{20,13},{12,21},{20,29}};
        g.DrawLines(&arrow,shape,3);g.DrawLine(&arrow,13,21,29,21);
    }else if(id==product)text(g,content,area,20,ink,true);
    else if(id==version){
        box(g,{0,2,w,23},11,0xffdcefef);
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
    }else if(resource&&codes.visible()){
        if(down)box(g,{1,1,w-2,h-2},8,0xffe1eaf7);
        text(g,content,{0,0,w-14,h},13,blue,false,true);
        external(g,w-21,12,blue);
    }else if(resource){
        if(down)box(g,{1,2,w-2,h-4},9,0xffebf1fa);
        const auto saved=g.Save();g.TranslateTransform(0,3);symbol(g,id,blue);g.Restore(saved);
        text(g,content,{41,0,w-72,h},14,fg);
        external(g,w-25,21,blue);
    }else if(id==supportTitle){
        const bool expanded=codes.visible();
        if(actionable(f))box(g,{1,1,w-2,h-2},11,down?0xffdce8fc:expanded?0xffe6effe:white,0xffdce5ef);
        GraphicsPath heart;
        heart.AddBezier(23,29,4,17,17,4,23,14);
        heart.AddBezier(23,14,29,4,42,17,23,29);
        SolidBrush pink{Color(active?0xffd44c67:dim)};g.FillPath(&pink,&heart);
        text(g,L"支持作者",{43,0,100,h},15,fg,true);
        if(actionable(f)){
            const bool failed=content==L"二维码暂不可用，请重试";
            text(g,failed?L"点击重试":expanded?L"收起二维码":L"微信 · 支付宝",{w-146,0,110,h},13,blue,false,true);
            Pen chevron(Color(blue),1.7f);
            chevron.SetLineJoin(LineJoinRound);
            const float center=h/2,offset=expanded?2.5f:-2.5f;
            PointF arrow[]={{w-29,center+offset},{w-24,center-offset},{w-19,center+offset}};
            g.DrawLines(&chevron,arrow,3);
        }
    }else if(id==star){
        box(g,{1,1,w-2,h-2},11,down?0xffd8e4f4:white,0xffdce5ef);
        text(g,L"去点 Star",{1,0,w-19,h},13.5f,blue,true,true);
        external(g,w-22,17,blue);
    }else if(id==wechat||id==alipay){
        codes.card(g,id==wechat);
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
class Page {
    HWND host{};
    const State* model{};
    support_ui::Codes codes;
    float scale=1.f;
    int px(int value)const{return MulDiv(value,static_cast<int>(scale*96+0.5f),96);}
    bool create(const Field& field){
        const auto button=actionable(field);
        const DWORD type=button?WS_TABSTOP|BS_OWNERDRAW:SS_OWNERDRAW;
        const auto name=field.id==supportTitle&&button?L"支持作者，展开微信和支付宝二维码":field.name;
        return CreateWindowExW(0,button?L"BUTTON":L"STATIC",name,WS_CHILD|type,0,0,1,1,
            host,reinterpret_cast<HMENU>(INT_PTR(field.id)),GetModuleHandleW(nullptr),nullptr)!=nullptr;
    }
    void panelVisible(bool show)const{
        const UINT options=SWP_NOZORDER|SWP_NOSIZE|SWP_NOMOVE|SWP_NOACTIVATE|SWP_NOREDRAW|
                           (show?SWP_SHOWWINDOW:SWP_HIDEWINDOW);
        for(auto& item:items)SetWindowPos(GetDlgItem(host,item.id),nullptr,0,0,0,0,options);
    }
    void put(int id,const wchar_t* value)const{
        auto child=GetDlgItem(host,id);
        wchar_t prior[256]{};GetWindowTextW(child,prior,256);
        if(wcscmp(prior,value)!=0){
            SetWindowTextW(child,value);InvalidateRect(child,nullptr,FALSE);
        }
    }
    void discardPictures(){
        for(int id:{wechat,alipay})if(auto picture=GetDlgItem(host,id))DestroyWindow(picture);
        codes.clear();
    }
public:
    bool active()const{return host!=nullptr;}
    const support_ui::Codes& pictures()const{return codes;}
    void layout(float dpiScale){
        if(!host)return;
        scale=dpiScale;
        for(auto& field:fields){
            auto child=GetDlgItem(host,field.id);
            if(!child)continue;
            const auto f=placed(field,codes);
            const auto visibility=shown(f,codes)?SWP_SHOWWINDOW:SWP_HIDEWINDOW;
            SetWindowPos(child,nullptr,px(f.x),px(f.y),px(f.w),px(f.h),
                SWP_NOZORDER|SWP_NOACTIVATE|SWP_NOREDRAW|visibility);
        }
        RedrawWindow(host,nullptr,nullptr,RDW_INVALIDATE|RDW_ALLCHILDREN);
    }
    void setExpanded(bool expand){
        if(!host||expand==codes.visible()||!support_ui::Codes::bundled())return;
        if(expand){
            if(!available(*model,supportTitle))return;
            try{
                codes.load();
                if(codes.visible()&&(!create(fields[wechat-back])||!create(fields[alipay-back])))discardPictures();
            }catch(...){discardPictures();}
        }else discardPictures();
        put(supportTitle,codes.visible()?L"支持作者，收起二维码":
            expand?L"二维码暂不可用，请重试":L"支持作者，展开微信和支付宝二维码");
        layout(scale);
    }
    void refresh(){
        if(!host)return;
        if(!available(*model,supportTitle))setExpanded(false);
        put(status,model->updateText.empty()?L"从 GitHub 获取正式版本":model->updateText.c_str());
        put(check,label(*model,check));put(automatic,label(*model,automatic));
        for(const auto& f:fields)if(actionable(f)){
            const auto child=GetDlgItem(host,f.id);
            const bool allow=available(*model,f.id);
            if(bool(IsWindowEnabled(child))!=allow){
                if(!allow&&GetFocus()==child)SetFocus(GetDlgItem(host,back));
                EnableWindow(child,allow);
            }
        }
    }
    // 离开时只销毁本页创建的子控件。主窗口、会话、更新计时器和托盘均保持原状。
    void leave(bool focus=true){
        if(!host)return;
        HWND main=host;
        if(focus)SetFocus(main);
        for(const auto& f:fields)if(auto child=GetDlgItem(main,f.id))DestroyWindow(child);
        codes.clear();panelVisible(true);
        host=nullptr;model=nullptr;
        if(focus)SetFocus(GetDlgItem(main,upgrades));
        RedrawWindow(main,nullptr,nullptr,RDW_INVALIDATE|RDW_ALLCHILDREN);
    }
    void detached(){host=nullptr;model=nullptr;codes.clear();}
    bool enter(HWND main,const State& s,float dpiScale){
        if(host){refresh();return true;}
        host=main;model=&s;
        for(const auto& f:fields)if(shown(f,codes)&&!create(f)){
            leave();return false;
        }
        put(version,(L"v"+s.version).c_str());
        refresh();
        panelVisible(false);
        layout(dpiScale);
        SetFocus(GetDlgItem(main,back));
        return true;
    }
    void cancel(){
        if(codes.visible())setExpanded(false);
        else leave();
    }
    bool drawItem(const DRAWITEMSTRUCT& item)const{
        if(!host||!owns(item.CtlID)||item.hwndItem!=GetDlgItem(host,item.CtlID))return false;
        auto f=placed(fields[item.CtlID-back],codes);
        if(!shown(f,codes))return false;
        wchar_t content[256]{};
        GetWindowTextW(item.hwndItem,content,256);
        Graphics g(item.hDC);configure(g,scale);
        paintField(g,*model,f,content,item.itemState,codes);
        return true;
    }
    bool route(MSG& m){
        if(!host||!(m.hwnd==host||IsChild(host,m.hwnd)))return false;
        if(m.message==WM_SYSKEYDOWN&&m.wParam==VK_LEFT&&(m.lParam&(1L<<29))){leave();return true;}
        if(m.message!=WM_KEYDOWN)return false;
        if(m.wParam==VK_BROWSER_BACK){leave();return true;}
        if(m.wParam==VK_ESCAPE){if(!(m.lParam&(1L<<30)))cancel();return true;}
        if(m.wParam==VK_RETURN){
            const auto id=GetDlgCtrlID(m.hwnd);
            if(!(m.lParam&(1L<<30))&&owns(id)&&actionable(fields[id-back])&&IsWindowEnabled(m.hwnd))
                SendMessageW(m.hwnd,BM_CLICK,0,0);
            return true;
        }
        return false;
    }
};
}
