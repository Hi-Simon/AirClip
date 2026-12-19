// SPDX-License-Identifier: GPL-2.0-only
#pragma once
// Windows 桌面端提供按需文件流。反向只读取用户刚刚在资源管理器中复制的本地文件。
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#define UNICODE
#define _UNICODE
#include <windows.h>
#include <wtsapi32.h>
#include <sddl.h>
#include <userenv.h>
#include <tlhelp32.h>
#include <shlobj.h>
#include <bcrypt.h>
#include <wrl.h>
#include <algorithm>
#include <array>
#include <memory>
#include <span>
#include <string>
#include <utility>
#ifndef NC_EMBEDDED
#include "pin.h"
#endif
#include "identity.h"
#include "channel.h"
#include "virtual.h"
#include "copied.h"

namespace nc {
// 本机两种运行方式共用同一段交付协议，系统剪贴板的登记操作只由调用者实现。
bool receiveRequest(Channel& c,BYTE (&hello)[12]){
    if(!c.transfer(false,hello,sizeof(hello),GetTickCount64()+1800))return false;
    if(!memcmp(hello,"NCT2",4)&&!load32(hello+4)&&!load32(hello+8)){
        BYTE ack='P',closed{};
        if(c.transfer(true,&ack,1,GetTickCount64()+500))c.transfer(false,&closed,1,GetTickCount64()+300);
        return false;
    }
#ifdef NC_ONLY_PDF71_TEST
    if(!memcmp(hello,"NCW2",4)&&!load32(hello+4)&&!load32(hello+8))return true;
#endif
    return (!memcmp(hello,"NCS2",4)||!memcmp(hello,"NCP2",4))&&load32(hello+4);
}
template<class Target>
void serveRequest(Channel& c,BYTE (&hello)[12]){
    DWORD expected=load32(hello+4),count=load32(hello+8);
    if(!expected||!unlocked())return;
    if(!memcmp(hello,"NCS2",4) && !count){
        try{provideCopied(c,expected);}catch(...){c.failed();}
        return;
    }
    if(memcmp(hello,"NCP2",4)||!count||count>maxItems)return;
    try{c.files.resize(count);}catch(...){return;}
    if(!c.transfer(false,reinterpret_cast<BYTE*>(c.files.data()),count*static_cast<DWORD>(sizeof(File)),GetTickCount64()+1800))return;
    for(auto v:c.files)if(!v.valid())return;
    // 握手和待机不需要观察系统剪贴板。只在持有一个文件时接收失效通知。
    Target target;
    if(!target.ready())return;
    auto source=Microsoft::WRL::Make<Source>();
    if(!source||!source->init(c)||!c.arm())return;

    // OLE 没有原子式条件发布。精确检查最后一个已知版本，忙时丢弃，不对新版重试。
    if(!c.active() || WaitForSingleObject(c.ready.h,0)!=WAIT_TIMEOUT ||
       !target.publish(expected,source.Get())){
        source->permit->revoke();return;
    }
    BYTE ack='A';
    bool retire=false;
    if(c.live()&&c.transfer(true,&ack,1,GetTickCount64()+600) && target.wait(c,*source.Get()) && c.active() &&
       c.consume(GetTickCount64()+350) && c.signal=='X'){
        retire=true;
    }
    source->permit->revoke();
    DWORD version=target.clear();
    if(retire && version){
        BYTE result[5]={'R'};memcpy(result+1,&version,4);
        if(c.transfer(true,result,5,GetTickCount64()+300)){
            BYTE close{};
            // 等到客户端确认接收或超时，避免断管丢弃尚未读取的撤销回执。
            c.transfer(false,&close,1,GetTickCount64()+300);
        }
    }
}
template<class Target>
void serve(Channel& c){
    BYTE hello[12]{};
    if(receiveRequest(c,hello))serveRequest<Target>(c,hello);
}
}
