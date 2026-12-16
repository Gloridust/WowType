// DLL 入口：DllMain、COM 的类工厂、regsvr32 用的注册函数。

#include <windows.h>

#include <olectl.h>

#include <cwchar>
#include <new>
#include <string>

#include "globals.h"
#include "text_service.h"

namespace wowtype::tsf {

HRESULT registerServer();
void unregisterServer();
HRESULT registerProfile();
void unregisterProfile();
HRESULT registerCategories();
void unregisterCategories();

namespace {

class ClassFactory final : public IClassFactory {
public:
    STDMETHODIMP QueryInterface(REFIID riid, void **ppv) override {
        if (!ppv) {
            return E_INVALIDARG;
        }
        *ppv = nullptr;
        if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_IClassFactory)) {
            *ppv = static_cast<IClassFactory *>(this);
            AddRef();
            return S_OK;
        }
        return E_NOINTERFACE;
    }
    // 静态对象：引用计数只算 DLL 的
    STDMETHODIMP_(ULONG) AddRef() override {
        dllAddRef();
        return 2;
    }
    STDMETHODIMP_(ULONG) Release() override {
        dllRelease();
        return 1;
    }
    STDMETHODIMP CreateInstance(IUnknown *outer, REFIID riid, void **ppv) override {
        if (!ppv) {
            return E_INVALIDARG;
        }
        *ppv = nullptr;
        if (outer) {
            return CLASS_E_NOAGGREGATION;
        }
        auto *service = new (std::nothrow) TextService();
        if (!service) {
            return E_OUTOFMEMORY;
        }
        const HRESULT hr = service->QueryInterface(riid, ppv);
        service->Release();
        return hr;
    }
    STDMETHODIMP LockServer(BOOL lock) override {
        if (lock) {
            dllAddRef();
        } else {
            dllRelease();
        }
        return S_OK;
    }
};

ClassFactory g_factory;

/// 是不是 64 位 Windows 上的 32 位 DLL（安装目录里的 wowtype32.dll，给 32 位的应用用）。
///
/// COM 类（HKCR\CLSID）32、64 位各一份：64 位的 regsvr32 写的指向 wowtype.dll，32 位的写进 32 位视图、指向
/// wowtype32.dll，32 位的应用就载入它。TSF 的输入法配置和能力类别（HKLM\SOFTWARE\Microsoft\CTF\TIP）是两边
/// 共用的一份，只让 64 位的 wowtype.dll 注册、注销：不然注销 32 位的（或者它注册失败往回撤）会把 64 位那边的
/// 输入法一起删掉，图标也一直指着 wowtype.dll。
bool underWow64() {
#if defined(_WIN64)
    return false;
#else
    BOOL wow64 = FALSE;
    return IsWow64Process(GetCurrentProcess(), &wow64) && wow64;
#endif
}

/// regsvr32 有时没初始化 COM：自己初始化一下（已经初始化过也没关系）。
struct ComScope {
    HRESULT hr = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    ~ComScope() {
        if (SUCCEEDED(hr)) {
            CoUninitialize();
        }
    }
};

} // namespace

} // namespace wowtype::tsf

using namespace wowtype::tsf;

BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) {
        g_module = instance;
        DisableThreadLibraryCalls(instance);
    }
    return TRUE;
}

STDAPI DllGetClassObject(REFCLSID clsid, REFIID riid, void **ppv) {
    if (!ppv) {
        return E_INVALIDARG;
    }
    *ppv = nullptr;
    if (!IsEqualCLSID(clsid, kClsidTextService)) {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    return g_factory.QueryInterface(riid, ppv);
}

STDAPI DllCanUnloadNow() { return dllRefCount() == 0 ? S_OK : S_FALSE; }

STDAPI DllRegisterServer() {
    ComScope com;
    // 64 位 Windows 上的 32 位 DLL 只注册自己的 COM 类（见 underWow64）
    const bool tsf = !underWow64();
    HRESULT hr = registerServer();
    if (SUCCEEDED(hr) && tsf) {
        hr = registerProfile();
    }
    if (SUCCEEDED(hr) && tsf) {
        hr = registerCategories();
    }
    if (FAILED(hr)) {
        wchar_t code[16] = {};
        swprintf_s(code, L"%08lX", static_cast<unsigned long>(hr));
        wowtype::tsf::log(std::wstring(L"注册失败 0x") + code);
        if (tsf) {
            unregisterCategories();
            unregisterProfile();
        }
        unregisterServer();
    }
    return hr;
}

STDAPI DllUnregisterServer() {
    ComScope com;
    if (!underWow64()) {
        unregisterCategories();
        unregisterProfile();
    }
    unregisterServer();
    return S_OK;
}
