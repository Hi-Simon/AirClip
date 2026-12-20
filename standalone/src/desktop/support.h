// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include <memory>
#include <vector>
#include <wincrypt.h>

namespace support_ui {
using namespace panel;

// 资源和程序一同发布，不接受网页、插件、环境变量或应用目录提供的运行时收款地址。
// GDI+ 要求流在图像使用期间有效。收起或关闭时先释放图像，再释放流。
class Picture {
    struct Release {void operator()(IStream* stream) const {stream->Release();}};
    std::unique_ptr<IStream,Release> source;
    std::unique_ptr<Bitmap> pixels;
public:
    void clear(){pixels.reset();source.reset();}
    bool load(WORD id){
        clear();
        const auto module=GetModuleHandleW(nullptr);
        const auto res=FindResourceW(module,MAKEINTRESOURCEW(id),MAKEINTRESOURCEW(10));
        if(!res)return false;
        const auto n=SizeofResource(module,res);
        if(!n||n>1024*1024)return false;
        const auto encoded=static_cast<const char*>(LockResource(LoadResource(module,res)));
        DWORD size{};
        if(!encoded||!CryptStringToBinaryA(encoded,n,CRYPT_STRING_BASE64,nullptr,&size,nullptr,nullptr)||!size)return false;
        std::vector<BYTE> bytes(size);
        if(!CryptStringToBinaryA(encoded,n,CRYPT_STRING_BASE64,bytes.data(),&size,nullptr,nullptr))return false;
        IStream* stream=nullptr;
        if(FAILED(CreateStreamOnHGlobal(nullptr,TRUE,&stream)))return false;
        source.reset(stream);
        ULONG written{};
        if(FAILED(stream->Write(bytes.data(),size,&written))||written!=size||
           FAILED(stream->Seek({},STREAM_SEEK_SET,nullptr)))return false;
        pixels.reset(Bitmap::FromStream(stream,FALSE));
        return pixels&&pixels->GetLastStatus()==Ok&&pixels->GetWidth()==pixels->GetHeight()&&
               pixels->GetWidth()>=128&&pixels->GetWidth()<=2048;
    }
    bool draw(Graphics& g,RectF area)const{
        if(!pixels)return false;
        const auto saved=g.Save();
        g.SetInterpolationMode(InterpolationModeHighQualityBicubic);
        g.SetPixelOffsetMode(PixelOffsetModeHalf);
        const auto result=g.DrawImage(pixels.get(),area,0,0,static_cast<REAL>(pixels->GetWidth()),
                                      static_cast<REAL>(pixels->GetHeight()),UnitPixel);
        g.Restore(saved);
        return result==Ok;
    }
};

class Codes {
    Picture wx,ali;
    bool loaded{};
public:
    static bool bundled(){
        const auto app=GetModuleHandleW(nullptr);
        static const bool present=FindResourceW(app,MAKEINTRESOURCEW(103),MAKEINTRESOURCEW(10))&&
                                  FindResourceW(app,MAKEINTRESOURCEW(104),MAKEINTRESOURCEW(10));
        return present;
    }
    bool visible()const{return loaded;}
    void clear(){wx.clear();ali.clear();loaded=false;}
    void load(){
        loaded=wx.load(103)&&ali.load(104);
        if(!loaded)clear();
    }
    void card(Graphics& g,bool wechat)const{
        box(g,{1,1,212,232},16,white,0xffdce5ef);
        const DWORD accent=wechat?0xff007a4c:0xff115fd2;
        text(g,wechat?L"微信":L"支付宝",{0,8,214,26},15,accent,true,true);
        if(!(wechat?wx:ali).draw(g,{19,40,176,176}))
            text(g,L"二维码暂不可用",{16,50,182,148},13,dim,false,true);
    }
};
}
