// SPDX-License-Identifier: GPL-2.0-only
// 仅插件模式使用单独的文件助手。纯桌面模式在本进程按需启动同一份提供器。
#include "provider.h"
namespace nc {
constexpr auto title=L"NekoClip 文件助手 0.9.4";
int report(int code,const wchar_t* msg,bool quiet){
    if(!quiet)MessageBoxW(nullptr,msg,title,MB_ICONINFORMATION|MB_OK|MB_SETFOREGROUND);
    return code;
}
int start(std::wstring args){
    const bool quiet=args==L"--quiet"||args==L"--stop";
    if(!args.empty() && !quiet)return 2;
    Identity instance;
    if(!instance.init())return report(10,L"请以普通 Windows 用户运行文件助手。不要选择「以管理员身份运行」。",quiet);
    if(args==L"--stop"){
        Handle signal(OpenEventW(EVENT_MODIFY_STATE,FALSE,instance.eventName.c_str()));
        if(!signal && GetLastError()==ERROR_FILE_NOT_FOUND)return 0;
        return signal && SetEvent(signal.h)?0:11;
    }
    Handle stop(CreateEventW(nullptr,TRUE,FALSE,instance.eventName.c_str()));
    DWORD existing=GetLastError();
    if(!stop)return report(12,L"无法创建本机停止信号。请确认当前登录用户。",quiet);
    if(existing==ERROR_ALREADY_EXISTS){
        if(!quiet && MessageBoxW(nullptr,L"助手正在运行。是否停止文件同步？\n文字、图片和已配对的手机不受影响。",
            title,MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2)==IDYES)SetEvent(stop.h);
        return 0;
    }
    if(!instance.find())return report(13,
        L"未找到唯一且匹配的 NekoClip 插件进程。\n请先在 NekoDrop 3.2.0 中安装并启用同一批次的插件，勾选「配对并同步」和「双向同步文件」，再运行文件助手。",quiet);
    if(FAILED(OleInitialize(nullptr)))return report(14,L"Windows 文件剪贴板初始化失败。",quiet);
    if(!quiet)report(0,L"助手已核对插件。开启双向文件后，复制支持的本地文件可能立即把内容传给 iPhone。手机复制的附件请在 2 分钟内到资源管理器粘贴。\n\n再次双击本程序可停止，插件进程退出时助手也会结束。",false);
    int rc=listen(instance,stop.h);
    OleUninitialize();
    if(rc)return report(rc,L"无法在当前会话创建文件同步通道，助手已停止。",quiet);
    return 0;
}
}
int WINAPI wWinMain(HINSTANCE,HINSTANCE,LPWSTR args,int){
    try{return nc::start(args?args:L"");}
    catch(...){return 31;}
}
