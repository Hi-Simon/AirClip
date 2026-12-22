// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include <gdiplus.h>
#include <array>
namespace panel {
using namespace Gdiplus;
constexpr int width=484,height=564;
constexpr unsigned enabled=1,fileSync=2,paused=4,online=8,trusted=16,paired=32,imageRecord=64,unpairing=128,error=0x8000;
constexpr int toggle=101,files=102,suspend=103,retry=104,quit=105,autostart=106,networks=107,upgrades=108;
struct Item {int id,x,y,w,h;};
constexpr std::array<Item,8> items{{
    {toggle,390,257,54,36},{files,390,325,54,36},
    {suspend,24,472,160,44},{retry,194,472,156,44},{quit,360,472,100,44},
    {autostart,390,393,54,36},{networks,322,186,120,34},{upgrades,308,20,152,38}
}};
struct State {
    unsigned flags{},tone{};
    std::wstring version,network,detail,updateText;
    unsigned updateFlags{};
    bool autoUpdate()const{return (updateFlags&1)!=0;}
    bool checking()const{return (updateFlags&2)!=0;}
    bool staged()const{return (updateFlags&4)!=0;}
    bool checkFailed()const{return (updateFlags&8)!=0;}
    bool closing{},tray{},loginOn{},loginUnavailable{},loginConflict{},locked{},diagnostic{},monitoring{true};
    unsigned count()const{return (flags>>16)&63;}
    bool has(unsigned bit)const {return (flags&bit)!=0;}
    bool needTrust()const {return has(online)&&!has(trusted)&&(has(enabled)||has(imageRecord));}
    bool can(int id)const {
        if(closing)return false;
        if(has(unpairing))return id==quit;
        if(diagnostic && id!=suspend && id!=retry && id!=quit)return false;
        if(id==networks)return count() || has(online|paired);
        if(id==autostart)return !loginUnavailable&&!loginConflict;
        if(id==files)return has(enabled)&&has(paired);
        if(id==toggle)return has(enabled)||has(online);
        if(id==suspend && !has(enabled))return tray;
        return true;
    }
    const wchar_t* button(int id)const {
        switch(id){
            case upgrades:return staged()?L"关于 AirClip，更新已就绪":L"关于 AirClip";
            case networks:return L"管理网络与配对";
            case autostart:return loginOn?L"取消登录时启动":L"登录时启动并收到托盘";
            case toggle:return has(enabled)?L"关闭同步并保留配对":L"开启同步并配对";
            case files:return has(fileSync)?L"关闭双向文件同步":L"开启双向文件同步";
            case suspend:return !has(enabled)?L"收至托盘":(has(paused)?L"继续同步":L"暂停同步");
            case retry:return needTrust()?L"确认网络":(has(enabled)&&has(trusted)&&!has(paused)?
                (has(paired)?L"重新连接":L"重新配对"):L"刷新网络");
            default:return L"退出";
        }
    }
    const wchar_t* badge()const{
        if(closing)return L"正在退出";
        if(diagnostic)return L"仅诊断";
        if(!monitoring)return L"等待系统";
        if(locked && has(enabled))return L"已锁定";
        if(has(error))return L"请检查";
        if(has(unpairing))return L"解除中";
        if(!has(enabled))return tone==2?L"请检查":L"未开启";
        if(has(paused))return L"已暂停";
        if(!has(online))return L"等待网络";
        if(!has(trusted))return L"待确认";
        if(tone==4)return L"待解锁";
        if(tone==5)return L"上传中";
        if(tone==6)return L"确认中";
        return (tone==1||tone==3)?L"已连接":(tone==2?L"请检查":(has(paired)?L"准备中":L"配对中"));
    }
    std::wstring description()const{
        if(closing)return L"正在关闭同步连接，保留配对和映像记录。";
        if(diagnostic)return L"托盘自检模式，未读取设置或连接手机。完成后可直接退出。";
        if(!monitoring)return L"等待 Windows 网络及会话服务就绪，当前已停止同步。";
        if(locked && has(enabled))return L"Windows 已锁定，解锁后自动检查连接。";
        if(has(error)&&!detail.empty())return detail;
        if(has(unpairing))return L"正在核实并释放映像，请保持 iPhone 解锁。";
        if(!has(enabled)&&(tone==1||tone==2)&&!detail.empty())return detail;
        if(!has(enabled)&&has(imageRecord))return L"同步已关闭，配对与映像记录保留。开启时会重新核实手机状态。";
        if(!has(enabled))return has(paired)?L"已保留手机配对。开启后将自动连接这部 iPhone。":L"将两台设备接入同一可信局域网，开启同步后按提示配对。";
        if(!has(online))return L"请连接可信 Wi-Fi 或有线局域网，等待网络就绪。";
        if(!has(trusted))return L"网络已变化。请先确认当前局域网可信，再点「确认网络」。";
        if(has(paused))return L"同步已暂停，保留配对和映像。点「继续同步」后自动核实并重连。";
        if(!detail.empty())return detail;
        return L"请保持 iPhone 解锁，等待建立连接。";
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
    // 嵌入的预乘透明像素可直接由 GDI+ 缩放，不需要图片解码器或常驻缓存。
    const auto instance=GetModuleHandleW(nullptr);
    constexpr int edge=128;
    const auto res=FindResourceW(instance,MAKEINTRESOURCEW(102),MAKEINTRESOURCEW(10));
    if(res && SizeofResource(instance,res)==edge*edge*4){
        if(auto pixels=static_cast<BYTE*>(LockResource(LoadResource(instance,res)))){
            Bitmap image(edge,edge,edge*4,PixelFormat32bppPARGB,pixels);
            const auto saved=g.Save();
            g.SetInterpolationMode(InterpolationModeHighQualityBicubic);
            g.SetPixelOffsetMode(PixelOffsetModeHalf);
            auto ok=g.DrawImage(&image,RectF(x,y,size,size),0,0,edge,edge,UnitPixel);
            g.Restore(saved);
            if(ok==Ok)return;
        }
    }
    // 直接用 Cargo 构建的无资源调试版仍能显示同步标识。
    RectF r(x,y,size,size);
    LinearGradientBrush b(r,Color(0xff295cc5),Color(0xff077f89),42.0f);
    GraphicsPath p;roundPath(p,r,size*.28f);g.FillPath(&b,&p);
    arrows(g,x+size*.22f,y+size*.22f,size*.56f,white);
}
HICON makeIcon(int d){
    if(auto installed=LoadImageW(GetModuleHandleW(nullptr),MAKEINTRESOURCEW(101),IMAGE_ICON,d,d,LR_DEFAULTCOLOR))
        return static_cast<HICON>(installed);
    Bitmap bm(d,d,PixelFormat32bppARGB);
    {Graphics g(&bm);configure(g,1);g.Clear(Color(0x00000000));logo(g,0,0,float(d));}
    HICON icon{};bm.GetHICON(&icon);return icon;
}
void draw(Graphics& g,const State& s){
    g.Clear(Color(paper));
    logo(g,24,21,38);
    text(g,L"AirClip",{72,14,206,50},24,ink,true);
    RectF r{24,80,436,148};
    GraphicsPath p;roundPath(p,r,19);
    LinearGradientBrush b(r,Color(0xff132d54),Color(0xff135b73),17.0f);g.FillPath(&b,&p);
    text(g,L"iPhone",{43,94,82,32},19,white,true);
    arrows(g,125,101,18,0xff74e6da);
    text(g,L"Windows",{153,94,130,32},19,white,true);
    box(g,{342,96,99,28},14,0x22ffffff);
    DWORD color=s.has(enabled)&&s.has(trusted)&&!s.has(paused)&&s.tone==1?0xff6be8bb:0xffcad9ed;
    if(s.has(error)||s.needTrust()||(s.has(enabled)&&(s.tone==2||s.tone==3)))color=0xffffce80;
    SolidBrush dot{Color(color)};g.FillEllipse(&dot,354,106,8,8);
    text(g,s.badge(),{365,95,71,29},13,white,true,true);
    text(g,s.description(),{43,129,398,48},14.0f,white,false,false,true);
    Pen rule(Color(0x3fffffff));g.DrawLine(&rule,44,182,440,182);
    text(g,s.has(online)?s.network:L"暂无可用局域网",{43,186,267,35},13,white);
    box(g,{24,240,436,206},17,white,0xffdfe6f0);
    Pen divider(Color(0xffe6ebf2));g.DrawLine(&divider,44,309,440,309);g.DrawLine(&divider,44,377,440,377);
    text(g,L"配对并同步",{43,248,340,27},16,ink,true);
    text(g,L"文字、富文本和图片，锁屏时暂停",{43,275,343,24},13,dim);
    text(g,L"双向同步文件",{43,316,345,27},16,ink,true);
    text(g,L"支持 PDF 等，复制后手机可能立即取用",{43,343,345,24},13,dim);
    text(g,L"登录时启动",{43,384,345,27},16,ink,true);
    text(g,s.loginConflict?L"另一份独立版已登记，请先在原程序中关闭":
           s.loginUnavailable?L"请将程序保存在本机固定磁盘的较短路径":
           L"仅显示托盘图标，沿用同步开关和可信网络",{43,411,345,24},13,dim);
    text(g,s.tray?L"最小化可收至托盘  ·  退出后停止同步":L"退出后停止同步  ·  下次打开保留配对",
         {18,519,448,39},12.5f,dim,false,true);
}
void button(Graphics& g,const State& s,int id,bool pressed,bool focus){
    const auto& m=items.at(id-toggle);bool active=s.can(id);
    float w=float(m.w),h=float(m.h);
    if(id==upgrades){
        g.Clear(Color(paper));
        const auto label=s.diagnostic?L"独立版":L"关于";
        const DWORD fg=s.staged()?0xff00645a:0xff315b86;
        box(g,{1,1,w-2,h-2},16,pressed?0xffccddef:s.staged()?0xffd1f2e7:0xffe3edf8);
        text(g,L"v"+s.version+L"   ·   "+label,{0,0,w,h},13,fg,true,true);
        if(s.staged()||s.checking()||s.checkFailed()){
            SolidBrush status{Color(s.staged()?0xff007f74:s.checking()?0xff2358b6:0xffaf6000)};
            g.FillEllipse(&status,w-19,15.0f,7.0f,7.0f);
        }
    }else if(id==networks){
        g.Clear(Color(0xff164968));
        box(g,{1,1,w-2,h-2},10,pressed?0xff154264:0xff24607b,active?0xff6a99b1:0xff416e88);
        text(g,L"网络与配对  ·  "+std::to_wstring(s.count()),{0,0,w,h},13,active?white:0xffabc6dc,false,true);
    }else if(id==toggle||id==files||id==autostart){
        g.Clear(Color(white));const bool on=id==autostart?s.loginOn:s.has(id==toggle?enabled:fileSync);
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
        Pen border(Color(id==suspend||id==networks?white:0xff346ece),1.3f);
        border.SetDashStyle(DashStyleDash);
        GraphicsPath p;roundPath(p,{2.5f,2.5f,w-5,h-5},11);g.DrawPath(&border,&p);
    }
}
}
