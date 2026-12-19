// SPDX-License-Identifier: GPL-2.0-only
// 直接调用正式绘图函数。只生成固定状态的界面，不启动配对或访问剪贴板。
#include "../standalone/src/desktop.cpp"
int main(){
    using namespace panel;
    ULONG_PTR token{};
    GdiplusStartupInput input;
    if(GdiplusStartup(&token,&input,nullptr)!=Ok)return 1;
    const CLSID png={0x557cf406,0x1a04,0x11d3,{0x9a,0x73,0x00,0x00,0xf8,0x1e,0xf3,0x2e}};
    for(int i=0;i<4;++i){
        State s;s.tray=true;s.version=L"0.9.4";
        s.network=L"Wi-Fi  ·  家庭网络";s.flags=online;
        if(i==1){s.flags|=enabled|fileSync|trusted|paired;s.tone=1;s.detail=L"已连接 iPhone · 双向同步中";}
        if(i==2){s.flags|=enabled|paired;}
        if(i==3){s.flags|=enabled|trusted;s.detail=L"在 iPhone 的「设置 → 开发者 → 配对的电脑」选择 NekoClip Desktop (Windows)";}
        float scale=1+i*.25f;
        Bitmap bmp(int(width*scale),int(height*scale),PixelFormat32bppARGB);
        {
            Graphics g(&bmp);configure(g,scale);draw(g,s);
            for(const auto& m:items){
                Bitmap btn(int(m.w*scale),int(m.h*scale),PixelFormat32bppARGB);
                {Graphics b(&btn);configure(b,scale);button(b,s,m.id,false,false);}
                g.DrawImage(&btn,RectF(float(m.x),float(m.y),float(m.w),float(m.h)));
            }
        }
        if(bmp.Save((std::wstring(L"state")+std::to_wstring(i)+L".png").c_str(),&png,nullptr)!=Ok)return 2;
    }
    GdiplusShutdown(token);
    return 0;
}
