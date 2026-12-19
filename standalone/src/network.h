// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include <iphlpapi.h>
#include <netlistmgr.h>
#include <ocidl.h>
#include <new>
#include <wrl/client.h>
#include <atomic>
#include <limits>
#include <string>
namespace network {
using Microsoft::WRL::ComPtr;
struct Route { DWORD index{},kind{}; GUID id{}; std::uint64_t epoch{}; wchar_t label[48]{}; };
static_assert(sizeof(Route)==128 && offsetof(Route,epoch)==24 && offsetof(Route,label)==32);
constexpr UINT changed=WM_APP+30;
std::atomic<HWND> sink{};
std::atomic<std::uint64_t> revision{1};
std::atomic<bool> sent{},blocked{};
extern "C" std::uint64_t nc_route_epoch() noexcept { return blocked.load()?0:revision.load(); }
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
// 同一网卡切换到同地址段的另一网络时，地址变化通知可能缺席。
struct Events final: INetworkEvents {
    std::atomic<ULONG> refs{1};
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID which,void** out) override {
        if(!out)return E_POINTER;
        *out=nullptr;
        if(which!=IID_IUnknown && which!=__uuidof(INetworkEvents))return E_NOINTERFACE;
        *out=static_cast<INetworkEvents*>(this);AddRef();return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override {return ++refs;}
    ULONG STDMETHODCALLTYPE Release() override {
        auto n=--refs;if(!n)delete this;return n;
    }
    HRESULT STDMETHODCALLTYPE NetworkAdded(GUID) override {dirty();return S_OK;}
    HRESULT STDMETHODCALLTYPE NetworkDeleted(GUID) override {dirty();return S_OK;}
    HRESULT STDMETHODCALLTYPE NetworkConnectivityChanged(GUID,NLM_CONNECTIVITY) override {dirty();return S_OK;}
    HRESULT STDMETHODCALLTYPE NetworkPropertyChanged(GUID,NLM_NETWORK_PROPERTY_CHANGE props) override {
        if(props&(NLM_NETWORK_PROPERTY_CHANGE_NAME|NLM_NETWORK_PROPERTY_CHANGE_CONNECTION))dirty();
        return S_OK;
    }
};
struct Watch {
    ComPtr<IConnectionPoint> point;
    DWORD cookie{};
    bool profiles(){
        ComPtr<IConnectionPointContainer> container;
        if(FAILED(CoCreateInstance(CLSID_NetworkListManager,nullptr,CLSCTX_ALL,IID_PPV_ARGS(container.GetAddressOf()))) ||
           FAILED(container->FindConnectionPoint(__uuidof(INetworkEvents),point.GetAddressOf())))return false;
        ComPtr<INetworkEvents> handler;
        handler.Attach(new(std::nothrow) Events);
        return handler && SUCCEEDED(point->Advise(handler.Get(),&cookie)) && cookie;
    }
    HANDLE routes{},addresses{},links{};
    bool ready{};
    void begin(HWND w) {
        sink=w;
        ready=NotifyRouteChange2(AF_INET,route,this,FALSE,&routes)==NO_ERROR &&
              NotifyUnicastIpAddressChange(AF_INET,address,this,FALSE,&addresses)==NO_ERROR &&
              NotifyIpInterfaceChange(AF_INET,link,this,FALSE,&links)==NO_ERROR && profiles();
    }
    void stop(){
        sink=nullptr;
        if(point&&cookie)point->Unadvise(cookie);
        cookie=0;point.Reset();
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
                for (auto& ch:label)if(ch<0x20 || ch==0x200e || ch==0x200f || (ch>=0x7f&&ch<=0x9f) || (ch>=0x2028&&ch<=0x202e) ||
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
    if(!monitoring || blocked.load() || !candidate.best() || !candidate.profile(id,label) || epoch!=revision.load()){
        label.clear();return {};
    }
    Route result{candidate.index,candidate.kind,id,epoch,{}};
    if(!label.empty() && IS_HIGH_SURROGATE(label.back()))label.pop_back();
    std::copy_n(label.data(),std::min<std::size_t>(label.size(),48),result.label);
    return result;
}
}
