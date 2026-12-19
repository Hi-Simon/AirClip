// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include <iphlpapi.h>
#include <netlistmgr.h>
#include <wrl/client.h>
#include <atomic>
#include <limits>
#include <string>
namespace network {
using Microsoft::WRL::ComPtr;
struct Route { DWORD index{},kind{}; GUID id{}; std::uint64_t epoch{}; };
static_assert(sizeof(Route)==32 && offsetof(Route,epoch)==24);
constexpr UINT changed=WM_APP+30;
std::atomic<HWND> sink{};
std::atomic<std::uint64_t> revision{1};
std::atomic<bool> sent{};
extern "C" std::uint64_t nc_route_epoch() noexcept { return revision.load(); }
void dirty() noexcept {
    revision.fetch_add(1);
    if (auto w=sink.load();w&&!sent.exchange(true)&&!PostMessageW(w,changed,0,0)) sent=false;
}
// 回调线程不访问 COM 和 UI。变化期间先令原授权失效，消息循环再重新取快照。
void CALLBACK route(void*,PMIB_IPFORWARD_ROW2 row,MIB_NOTIFICATION_TYPE) noexcept {
    if(!row||row->DestinationPrefix.PrefixLength==0)dirty();
}
void CALLBACK address(void*,PMIB_UNICASTIPADDRESS_ROW,MIB_NOTIFICATION_TYPE) noexcept {dirty();}
void CALLBACK link(void*,PMIB_IPINTERFACE_ROW,MIB_NOTIFICATION_TYPE) noexcept {dirty();}
struct Watch {
    HANDLE routes{},addresses{},links{};
    bool ready{};
    void begin(HWND w) {
        sink=w;
        ready=NotifyRouteChange2(AF_INET,route,nullptr,FALSE,&routes)==NO_ERROR &&
              NotifyUnicastIpAddressChange(AF_INET,address,nullptr,FALSE,&addresses)==NO_ERROR &&
              NotifyIpInterfaceChange(AF_INET,link,nullptr,FALSE,&links)==NO_ERROR;
    }
    void stop(){
        sink=nullptr;
        for (HANDLE event : {routes,addresses,links}) if(event)CancelMibChangeNotify2(event);
        routes=addresses=links=nullptr;
        ready=false;
    }
    ~Watch(){stop();}
};
// 保守选择出站默认路由。虚拟 VPN、同度量的多张局域网网卡均不猜测。
// 支持未运行 NekoDrop 的真实 Wi-Fi 和有线接口，及 NekoDrop 工作时的专用 TAP。
struct Candidate {
    DWORD index{},kind{};
    GUID adapter{};
    std::uint64_t metric=UINT64_MAX;
    bool tied{};
    void consider(const MIB_IF_ROW2& card,std::uint64_t cost) {
        if (card.OperStatus!=IfOperStatusUp || !card.InterfaceIndex || cost>metric)return;
        DWORD type=0;
        if (card.InterfaceAndOperStatusFlags.HardwareInterface){
            if (card.Type==IF_TYPE_IEEE80211) type=1;
            if (card.Type==IF_TYPE_ETHERNET_CSMACD) type=2;
        }
        if (!type&&_wcsicmp(card.Alias,L"nekodrop")==0&&
            wcsstr(card.Description,L"TAP-Windows Adapter")!=nullptr) type=3;
        if(!type)return;
        if(cost==metric){tied|=index!=card.InterfaceIndex;return;}
        metric=cost;index=card.InterfaceIndex;kind=type;adapter=card.InterfaceGuid;tied=false;
    }
    bool best(){
        PMIB_IPFORWARD_TABLE2 rows=nullptr;
        if (GetIpForwardTable2(AF_INET,&rows)!=NO_ERROR||!rows)return false;
        for (ULONG i=0;i<rows->NumEntries;++i){
            auto& item=rows->Table[i];
            if(item.DestinationPrefix.PrefixLength!=0 || !item.InterfaceIndex || item.Loopback)continue;
            MIB_IPINTERFACE_ROW ip{};
            ip.Family=AF_INET;ip.InterfaceIndex=item.InterfaceIndex;
            MIB_IF_ROW2 card{};card.InterfaceIndex=item.InterfaceIndex;
            if(GetIpInterfaceEntry(&ip)!=NO_ERROR||!ip.Connected||GetIfEntry2(&card)!=NO_ERROR)continue;
            consider(card,std::uint64_t(ip.Metric)+item.Metric);
        }
        FreeMibTable(rows);
        return index && !tied;
    }
    bool profile(GUID& id,std::wstring& label) const {
        // NetworkGuid 在某些适配器上不是 Windows 已保存的网络配置文件 ID。
        // 通过连接对应的 NLM 配置识别可信网络，不依据网卡名称或地址段授权。
        ComPtr<INetworkListManager> manager;
        ComPtr<IEnumNetworkConnections> list;
        if (FAILED(CoCreateInstance(CLSID_NetworkListManager,nullptr,CLSCTX_ALL,IID_PPV_ARGS(manager.GetAddressOf()))) ||
            FAILED(manager->GetNetworkConnections(list.GetAddressOf()))) return false;
        ComPtr<INetworkConnection> c;
        ULONG n=0;
        bool found=false;
        while(list->Next(1,c.ReleaseAndGetAddressOf(),&n)==S_OK && n==1){
            GUID iface{};
            VARIANT_BOOL online=VARIANT_FALSE;
            if(FAILED(c->GetAdapterId(&iface))||iface!=adapter ||
               FAILED(c->get_IsConnected(&online))||online!=VARIANT_TRUE)continue;
            ComPtr<INetwork> net;
            GUID profile{};
            if (FAILED(c->GetNetwork(net.GetAddressOf())) || FAILED(net->GetNetworkId(&profile))||
                profile==GUID_NULL || (found&&id!=profile))return false;
            id=profile;found=true;
            BSTR name=nullptr;
            if(SUCCEEDED(net->GetName(&name))&&name){
                label.assign(name,std::min<UINT>(SysStringLen(name),48));SysFreeString(name);
                for (auto& ch:label)if(ch<0x20 || (ch>=0x2028&&ch<=0x202e) ||
                    (ch>=0x2066&&ch<=0x2069)) ch=L' ';
            }
        }
        return found;
    }
};
inline Route inspect(bool monitoring,std::wstring& label){
    auto epoch=revision.load();
    Candidate candidate;
    GUID id{};
    label.clear();
    if(!monitoring || !candidate.best() || !candidate.profile(id,label) || epoch!=revision.load()){
        label.clear();return {};
    }
    return {candidate.index,candidate.kind,id,epoch};
}
}
