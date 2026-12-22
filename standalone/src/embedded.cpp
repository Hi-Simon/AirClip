// SPDX-License-Identifier: GPL-2.0-only
// 只在用户开启文件同步且复制受支持的文件时启动。OLE 对象在同一 STA 线程释放。
#define NC_EMBEDDED
#define NC_PHOTO_DIB
#include "../helper/provider.h"

extern "C" int nc_files_run(HANDLE stop,HANDLE ready) noexcept {
    try {
        nc::Identity endpoint;
        if (!endpoint.init() || FAILED(OleInitialize(nullptr))) return 1;
        struct Apartment { ~Apartment() { OleUninitialize(); } } apartment;
        return nc::listen(endpoint,stop,ready);
    } catch (...) { return 2; }
}
