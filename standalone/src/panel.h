// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include <gdiplus.h>
#include <array>
namespace panel {
using namespace Gdiplus;
constexpr int width=484,height=524;
constexpr unsigned enabled=1,fileSync=2,paused=4,online=8,trusted=16,paired=32,pending=64,error=0x8000;
constexpr int toggle=101,files=102,suspend=103,retry=104,quit=105;
struct Item {int id,x,y,w,h;};
constexpr std::array<Item,5> items{{
    {toggle,390,269,54,36},{files,390,349,54,36},
    {suspend,24,426,160,44},{retry,194,426,156,44},{quit,360,426,100,44}
}};
struct State {
    unsigned flags{},tone{};
    std::wstring version,network,detail;
    bool closing{},tray{};
    bool has(unsigned bit)const {return (flags&bit)!=0;}
    bool needTrust()const {return has(online)&&!has(trusted)&&(has(enabled)||has(pending));}
    bool can(int id)const {
        if(closing)return false;
        if(id==files)return has(enabled);
        if(id==toggle)return has(enabled)||has(online);
        if(id==suspend && !has(enabled))return tray;
        return true;
    }
    const wchar_t* button(int id)const {
        switch(id){
            case toggle:return has(enabled)?L"关闭同步并保留配对":L"开启同步并配对";
            case files:return has(fileSync)?L"关闭双向文件同步":L"开启双向文件同步";
            case suspend:return !has(enabled)?L"收至托盘":(has(paused)?L"继续同步":L"暂停同步");
            case retry:return needTrust()?L"确认网络":(has(enabled)&&has(trusted)?L"重新连接":L"刷新网络");
            default:return L"退出";
        }
    }
    const wchar_t* badge()const{
        if(closing)return L"正在退出";
        if(has(error))return L"请检查";
        if(!has(enabled))return has(pending)?L"待复核":L"未开启";
        if(has(paused))return L"已暂停";
        if(!has(online))return L"等待网络";
        if(!has(trusted))return L"待确认";
        return tone==1?L"已连接":(tone==2?L"请检查":(has(paired)?L"准备中":L"配对中"));
    }
    std::wstring description()const{
        if(closing)return L"已停止新的同步，正在释放会话并核对临时映像。";
        if(has(error)&&!detail.empty())return detail;
        if(!has(enabled)&&!has(pending))return has(paired)?L"已保留手机配对。开启后将自动连接这部 iPhone。":L"将两台设备接入同一可信局域网，开启同步后按提示配对。";
        if(!has(online))return L"请连接可信 Wi-Fi 或有线局域网，等待网络就绪。";
        if(!has(trusted))return L"网络已变化。请先确认当前局域网可信，再点「确认网络」。";
        if(has(paused)&&!has(pending))return L"同步已暂停，点「继续同步」即可恢复。";
        if(!detail.empty())return detail;
        return !has(enabled)?L"正在检查上一次会话的临时映像。":L"请保持 iPhone 解锁，等待建立连接。";
    }
};
constexpr DWORD paper=0xfff3f6fa, ink=0xff16283f, dim=0xff576b84, white=0xffffffff;
void roundPath(GraphicsPath& p,RectF r,float radius){
    const auto d=radius*2;
    p.AddArc(r.X,r.Y,d,d,180,90);
    p.AddArc(r.GetRight()-d,r.Y,d,d,270,90);
    p.AddArc(r.GetRight()-d,r.GetBottom()-d,d,d,0,90);
    p.AddArc(r.X,r.GetBottom()-d,d,d,90,90);
    p.CloseFigure();
}
void box(Graphics& g,RectF r,float radius,DWORD bg,DWORD stroke=0){
    GraphicsPath p;roundPath(p,r,radius);SolidBrush b{Color(bg)};g.FillPath(&b,&p);
    if(stroke){Pen line(Color(stroke),1.0f);g.DrawPath(&line,&p);}
}
void text(Graphics& g,const std::wstring& s,RectF r,float size,DWORD color,bool bold=false,bool center=false,bool wrap=false){
    Font font(L"Microsoft YaHei UI",size,bold?FontStyleBold:FontStyleRegular,UnitPixel);
    StringFormat fmt;
    fmt.SetAlignment(center?StringAlignmentCenter:StringAlignmentNear);
    fmt.SetLineAlignment(StringAlignmentCenter);
    fmt.SetTrimming(StringTrimmingEllipsisCharacter);
    if(!wrap)fmt.SetFormatFlags(StringFormatFlagsNoWrap);
    SolidBrush brush{Color(color)};
    g.DrawString(s.c_str(),static_cast<INT>(s.size()),&font,r,&fmt,&brush);
}
void arrows(Graphics& g,float x,float y,float d,DWORD color){
    Pen pen(Color(color),d*.084f);
    pen.SetLineJoin(LineJoinRound);pen.SetStartCap(LineCapRound);pen.SetEndCap(LineCapRound);
    for(int i=0;i<2;++i){
        const auto a=i?x+d:x,b=i?x:x+d,yy=i?y+d*.71f:y+d*.29f,t=(i?-1.0f:1.0f)*d*.19f;
        g.DrawLine(&pen,a,yy,b,yy);
        PointF arrow[]={{b-t,yy-t},{b,yy},{b-t,yy+t}};
        g.DrawLines(&pen,arrow,3);
    }
}
void configure(Graphics& g,float scale){
    g.SetPageUnit(UnitPixel);g.ScaleTransform(scale,scale);
    g.SetSmoothingMode(SmoothingModeAntiAlias);g.SetTextRenderingHint(TextRenderingHintAntiAliasGridFit);
}
void logo(Graphics& g,float x,float y,float size){
    RectF r(x,y,size,size);
    LinearGradientBrush b(r,Color(0xff295cc5),Color(0xff077f89),42.0f);
    GraphicsPath p;roundPath(p,r,size*.28f);g.FillPath(&b,&p);
    arrows(g,x+size*.22f,y+size*.22f,size*.56f,white);
}
HICON makeIcon(int d){
    Bitmap bm(d,d,PixelFormat32bppARGB);
    {Graphics g(&bm);configure(g,1);g.Clear(Color(0x00000000));logo(g,0,0,float(d));}
    HICON icon{};bm.GetHICON(&icon);return icon;
}
void draw(Graphics& g,const State& s){
    g.Clear(Color(paper));
    logo(g,24,21,38);
    text(g,L"NekoClip",{72,14,206,50},24,ink,true);
    box(g,{328,24,132,31},15,0xffe5ecf6);
    text(g,L"独立版  ·  "+s.version,{328,23,132,31},13,0xff395779,false,true);
    RectF r{24,80,436,148};
    GraphicsPath p;roundPath(p,r,19);
    LinearGradientBrush b(r,Color(0xff132d54),Color(0xff135b73),17.0f);g.FillPath(&b,&p);
    text(g,L"iPhone",{43,94,82,32},19,white,true);
    arrows(g,125,101,18,0xff74e6da);
    text(g,L"Windows",{153,94,130,32},19,white,true);
    box(g,{342,96,99,28},14,0x22ffffff);
    DWORD color=s.has(enabled)&&s.has(trusted)&&!s.has(paused)&&s.tone==1?0xff6be8bb:0xffcad9ed;
    if(s.has(error)||s.needTrust()||(s.has(enabled)&&s.tone==2))color=0xffffce80;
    SolidBrush dot{Color(color)};g.FillEllipse(&dot,354,106,8,8);
    text(g,s.badge(),{365,95,71,29},13,white,true,true);
    text(g,s.description(),{43,129,398,48},14.0f,white,false,false,true);
    Pen rule(Color(0x3fffffff));g.DrawLine(&rule,44,182,440,182);
    text(g,L"当前网络",{43,186,71,35},13,0xffbcd3e4);
    text(g,s.has(online)?s.network:L"未检测到可用的本地网络",{114,186,330,35},13,white);
    box(g,{24,244,436,160},17,white,0xffdfe6f0);
    Pen divider(Color(0xffe6ebf2));g.DrawLine(&divider,44,324,440,324);
    text(g,L"配对并同步",{43,257,340,28},16,ink,true);
    text(g,L"文字、富文本和图片，锁屏时暂停",{43,285,343,26},13,dim);
    text(g,L"双向同步文件",{43,337,345,28},16,ink,true);
    text(g,L"支持 PDF 等，复制后手机可能立即取用",{43,365,345,26},13,dim);
    text(g,s.tray?L"最小化可收至托盘  ·  退出后停止同步":L"退出后停止同步  ·  下次打开保留配对",
         {18,475,448,39},12.5f,dim,false,true);
}
void button(Graphics& g,const State& s,int id,bool pressed,bool focus){
    const auto& m=items.at(id-toggle);bool active=s.can(id);
    float w=float(m.w),h=float(m.h);
    if(id==toggle||id==files){
        g.Clear(Color(white));const bool on=s.has(id==toggle?enabled:fileSync);
        DWORD base=on?(active?0xff007f74:0xff83b7b4):(active?0xff95a5b9:0xffd7dfe9);
        box(g,{4,5,46,26},13,base);
        SolidBrush knob{Color(white)};
        g.FillEllipse(&knob,on?27:7,8,20,20);
    }else{
        g.Clear(Color(paper));bool primary=id==suspend;
        DWORD bg=!active?0xffe6ebf4:primary?(pressed?0xff164391:0xff2358b6):(pressed?0xffdce6f6:white);
        box(g,{1,1,w-2,h-2},12,bg,primary?0:0xffd9e1ee);
        text(g,s.button(id),{0,0,w,h},14,!active?dim:primary?white:ink,true,true);
    }
    if(focus&&active){
        Pen border(Color(id==suspend?white:0xff346ece),1.3f);
        border.SetDashStyle(DashStyleDash);
        GraphicsPath p;roundPath(p,{2.5f,2.5f,w-5,h-5},11);g.DrawPath(&border,&p);
    }
}
}
