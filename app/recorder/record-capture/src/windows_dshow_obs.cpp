// OBS' registered DirectShow software moniker only. This file never enumerates
// or binds a physical camera and never presents a device consent UI.
#include "windows_dshow_obs.h"

#include <windows.h>
#include <dshow.h>
#include <olectl.h>
#include <stdint.h>
#include <new>

// qedit.h is absent from maintained Windows SDKs. These are the published
// Sample Grabber COM vtables and IDs; no qedit or third-party binary is used.
struct __declspec(uuid("0579154A-2B53-4994-B0D0-E773148EFF85")) ISampleGrabberCB : IUnknown {
    virtual HRESULT STDMETHODCALLTYPE SampleCB(double, IMediaSample*) = 0;
    virtual HRESULT STDMETHODCALLTYPE BufferCB(double, BYTE*, long) = 0;
};
struct __declspec(uuid("6B652FFF-11FE-4fce-92AD-0266B5D7C78F")) ISampleGrabber : IUnknown {
    virtual HRESULT STDMETHODCALLTYPE SetOneShot(BOOL) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetMediaType(const AM_MEDIA_TYPE*) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetConnectedMediaType(AM_MEDIA_TYPE*) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetBufferSamples(BOOL) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetCurrentBuffer(long*, long*) = 0;
    virtual HRESULT STDMETHODCALLTYPE GetCurrentSample(IMediaSample**) = 0;
    virtual HRESULT STDMETHODCALLTYPE SetCallback(ISampleGrabberCB*, long) = 0;
};

namespace {
constexpr GUID kObs = {0xA3FCE0F5, 0x3493, 0x419F, {0x95, 0x8A, 0xAB, 0xA1, 0x25, 0x0E, 0xC2, 0x0B}};
constexpr GUID kGrabber = {0xC1F400A0, 0x3F08, 0x11D3, {0x9F, 0x0B, 0x00, 0x60, 0x08, 0x03, 0x9E, 0x37}};
constexpr GUID kNull = {0xC1F400A4, 0x3F08, 0x11D3, {0x9F, 0x0B, 0x00, 0x60, 0x08, 0x03, 0x9E, 0x37}};
constexpr GUID kNv12 = {0x3231564E, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71}};
constexpr wchar_t kMoniker[] = L"@device:sw:{860BB310-5D01-11D0-BD3B-00A0C911CE86}\\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}";
constexpr wchar_t kInstance[] = L"CLSID\\{860BB310-5D01-11D0-BD3B-00A0C911CE86}\\Instance\\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}";
constexpr wchar_t kClass[] = L"CLSID\\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}\\InprocServer32";

template <typename T> struct Ref {
    T* p = nullptr;
    ~Ref() { if (p) p->Release(); }
    Ref(const Ref&) = delete;
    Ref& operator=(const Ref&) = delete;
    Ref() = default;
    T** put() { return &p; }
    T* operator->() const { return p; }
    explicit operator bool() const { return p != nullptr; }
};

int registry_string(HKEY key, const wchar_t* name, const wchar_t* expected) {
    wchar_t text[256] = {};
    DWORD type = 0, bytes = sizeof(text);
    const LONG status = RegQueryValueExW(key, name, nullptr, &type, reinterpret_cast<BYTE*>(text), &bytes);
    if (status == ERROR_FILE_NOT_FOUND) return 0;
    if (status != ERROR_SUCCESS) return HRESULT_FROM_WIN32(status);
    if (type != REG_SZ || bytes < sizeof(wchar_t) || bytes > sizeof(text) ||
        text[bytes / sizeof(wchar_t) - 1] != L'\0') return 0;
    return wcscmp(text, expected) == 0 ? 1 : 0;
}

// A direct category-instance lookup avoids walking any physical-camera entries.
int registered_obs() {
    HKEY instance = nullptr, cls = nullptr;
    LONG status = RegOpenKeyExW(HKEY_CLASSES_ROOT, kInstance, 0, KEY_READ, &instance);
    if (status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND) return 0;
    if (status != ERROR_SUCCESS) return HRESULT_FROM_WIN32(status);
    const int name = registry_string(instance, L"FriendlyName", L"OBS Virtual Camera");
    const int id = registry_string(instance, L"CLSID", L"{A3FCE0F5-3493-419F-958A-ABA1250EC20B}");
    RegCloseKey(instance);
    if (name < 0) return name;
    if (id < 0) return id;
    if (name != 1 || id != 1) return 0;
    status = RegOpenKeyExW(HKEY_CLASSES_ROOT, kClass, 0, KEY_READ, &cls);
    if (status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND) return 0;
    if (status != ERROR_SUCCESS) return HRESULT_FROM_WIN32(status);
    RegCloseKey(cls);
    return 1;
}

HRESULT obs_moniker(IMoniker** out) {
    *out = nullptr;
    const int registered = registered_obs();
    if (registered < 0) return registered;
    if (!registered) return HRESULT_FROM_WIN32(ERROR_NOT_FOUND);
    Ref<IBindCtx> context;
    HRESULT hr = CreateBindCtx(0, context.put());
    if (FAILED(hr)) return hr;
    ULONG parsed = 0;
    hr = MkParseDisplayName(context.p, const_cast<wchar_t*>(kMoniker), &parsed, out);
    if (FAILED(hr)) return hr;
    if (parsed != wcslen(kMoniker)) { (*out)->Release(); *out = nullptr; return E_FAIL; }
    Ref<IPropertyBag> bag;
    hr = (*out)->BindToStorage(context.p, nullptr, __uuidof(IPropertyBag), reinterpret_cast<void**>(bag.put()));
    if (FAILED(hr)) { (*out)->Release(); *out = nullptr; return hr; }
    VARIANT value;
    VariantInit(&value);
    hr = bag->Read(L"FriendlyName", &value, nullptr);
    const bool matches = SUCCEEDED(hr) && value.vt == VT_BSTR && wcscmp(value.bstrVal, L"OBS Virtual Camera") == 0;
    VariantClear(&value);
    if (!matches) { (*out)->Release(); *out = nullptr; return SUCCEEDED(hr) ? HRESULT_FROM_WIN32(ERROR_NOT_FOUND) : hr; }
    return S_OK;
}

void free_media_type(AM_MEDIA_TYPE& type) {
    CoTaskMemFree(type.pbFormat);
    if (type.pUnk) type.pUnk->Release();
}

HRESULT pin(IBaseFilter* filter, PIN_DIRECTION direction, IPin** out) {
    *out = nullptr;
    Ref<IEnumPins> pins;
    HRESULT hr = filter->EnumPins(pins.put());
    if (FAILED(hr)) return hr;
    IPin* current = nullptr;
    while (pins->Next(1, &current, nullptr) == S_OK) {
        PIN_DIRECTION found;
        hr = current->QueryDirection(&found);
        if (SUCCEEDED(hr) && found == direction) { *out = current; return S_OK; }
        current->Release();
        if (FAILED(hr)) return hr;
    }
    return VFW_E_NOT_FOUND;
}

struct Frames final : ISampleGrabberCB {
    LONG refs = 1;
    CRITICAL_SECTION lock;
    CONDITION_VARIABLE drained;
    bool accepting = false;
    LONG in_flight = 0;
    HRESULT failure = S_OK;
    size_t bytes = 0;
    int32_t(__cdecl* callback)(void*, const uint8_t*, size_t, int64_t) = nullptr;
    void* opaque = nullptr;

    explicit Frames(size_t expected) : bytes(expected) { InitializeCriticalSection(&lock); InitializeConditionVariable(&drained); }
    ~Frames() { DeleteCriticalSection(&lock); }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID id, void** out) override {
        if (!out) return E_POINTER;
        *out = nullptr;
        if (id == IID_IUnknown || id == __uuidof(ISampleGrabberCB)) {
            *out = static_cast<ISampleGrabberCB*>(this); AddRef(); return S_OK;
        }
        return E_NOINTERFACE;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return static_cast<ULONG>(InterlockedIncrement(&refs)); }
    ULONG STDMETHODCALLTYPE Release() override {
        const ULONG left = static_cast<ULONG>(InterlockedDecrement(&refs));
        if (!left) delete this;
        return left;
    }
    HRESULT STDMETHODCALLTYPE SampleCB(double, IMediaSample* sample) override {
        EnterCriticalSection(&lock);
        if (!accepting || FAILED(failure)) {
            const HRESULT result = FAILED(failure) ? failure : S_FALSE;
            LeaveCriticalSection(&lock);
            return result;
        }
        ++in_flight;
        LeaveCriticalSection(&lock);
        BYTE* data = nullptr;
        REFERENCE_TIME start = 0, end = 0;
        HRESULT hr = sample ? sample->GetPointer(&data) : E_POINTER;
        if (SUCCEEDED(hr)) hr = sample->GetTime(&start, &end);
        if (SUCCEEDED(hr) && (!data || sample->GetActualDataLength() < 0 ||
                              static_cast<size_t>(sample->GetActualDataLength()) != bytes || start < 0)) hr = E_INVALIDARG;
        if (SUCCEEDED(hr)) {
            const int32_t delivered = callback(opaque, data, bytes, start);
            if (delivered != 0) hr = delivered < 0 ? delivered : E_FAIL;
        }
        EnterCriticalSection(&lock);
        if (FAILED(hr)) { if (SUCCEEDED(failure)) failure = hr; accepting = false; }
        --in_flight;
        if (!in_flight) WakeAllConditionVariable(&drained);
        LeaveCriticalSection(&lock);
        return hr;
    }
    HRESULT STDMETHODCALLTYPE BufferCB(double, BYTE*, long) override { return E_NOTIMPL; }
    void stop_accepting() {
        EnterCriticalSection(&lock);
        accepting = false;
        LeaveCriticalSection(&lock);
    }
    void drain() {
        EnterCriticalSection(&lock);
        while (in_flight) SleepConditionVariableCS(&drained, &lock, INFINITE);
        LeaveCriticalSection(&lock);
    }
    HRESULT status() {
        EnterCriticalSection(&lock);
        const HRESULT result = failure;
        LeaveCriticalSection(&lock);
        return result;
    }
};

struct Owner {
    Ref<IGraphBuilder> graph;
    Ref<IBaseFilter> source, grabber_filter, sink;
    Ref<ISampleGrabber> grabber;
    Ref<IMediaControl> control;
    Frames* frames = nullptr;
    bool callback_attached = false;
    bool needs_stop = false;
    bool stop_finished = false;
    HRESULT stop_hresult = S_OK;
    HRESULT detach_hresult = S_OK;
    HRESULT result = S_OK;
#ifdef CUT_OBS_STOP_TEST
    bool force_stop_hresult = false;
    HRESULT forced_stop_hresult = S_OK;
#endif

    HRESULT stop_control() {
#ifdef CUT_OBS_STOP_TEST
        if (force_stop_hresult) return forced_stop_hresult;
#endif
        return control ? control->Stop() : E_UNEXPECTED;
    }

    HRESULT stop() {
        if (!frames) return E_UNEXPECTED;
        if (stop_finished) return result;
        // Close admission before Stop and wait for every callback already in
        // flight before inspecting its first error or detaching the pointer.
        frames->stop_accepting();
        stop_hresult = needs_stop ? stop_control() : S_OK;
        frames->drain();
        const HRESULT callback_hresult = frames->status();
        detach_hresult = callback_attached
            ? (grabber ? grabber->SetCallback(nullptr, 0) : E_UNEXPECTED) : S_OK;
        if (SUCCEEDED(detach_hresult)) callback_attached = false;
        result = FAILED(stop_hresult) ? stop_hresult
            : FAILED(callback_hresult) ? callback_hresult
            : FAILED(detach_hresult) ? detach_hresult : S_OK;
        stop_finished = true;
        return result;
    }
    ~Owner() {
        if (frames) {
            if (!stop_finished) stop();
            // An explicit stop error was already reported to Rust. Retry only
            // the failed cleanup operations before releasing COM ownership.
            if (FAILED(stop_hresult) && control) control->Stop();
            if (FAILED(detach_hresult) && grabber) grabber->SetCallback(nullptr, 0);
            frames->drain();
            frames->Release();
        }
    }
};
} // namespace

extern "C" int32_t __cdecl cut_obs_present(void) {
    Ref<IMoniker> moniker;
    const HRESULT hr = obs_moniker(moniker.put());
    if (hr == HRESULT_FROM_WIN32(ERROR_NOT_FOUND) || hr == MK_E_NOOBJECT) return 0;
    return FAILED(hr) ? hr : 1;
}

extern "C" int32_t __cdecl cut_obs_prepare(void** out, uint32_t* width, uint32_t* height,
                                             int64_t* frame_duration_100ns) {
    if (!out || !width || !height || !frame_duration_100ns) return E_POINTER;
    *out = nullptr; *width = 0; *height = 0; *frame_duration_100ns = 0;
    Ref<IMoniker> moniker;
    HRESULT hr = obs_moniker(moniker.put());
    if (FAILED(hr)) return hr;
    Owner* owner = new (std::nothrow) Owner();
    if (!owner) return E_OUTOFMEMORY;
    do {
        hr = moniker->BindToObject(nullptr, nullptr, __uuidof(IBaseFilter), reinterpret_cast<void**>(owner->source.put()));
        if (FAILED(hr)) break;
        hr = CoCreateInstance(CLSID_FilterGraph, nullptr, CLSCTX_INPROC_SERVER, __uuidof(IGraphBuilder), reinterpret_cast<void**>(owner->graph.put()));
        if (FAILED(hr)) break;
        hr = owner->graph->QueryInterface(__uuidof(IMediaControl), reinterpret_cast<void**>(owner->control.put()));
        if (FAILED(hr)) break;
        hr = CoCreateInstance(kGrabber, nullptr, CLSCTX_INPROC_SERVER, __uuidof(IBaseFilter), reinterpret_cast<void**>(owner->grabber_filter.put()));
        if (FAILED(hr)) break;
        hr = owner->grabber_filter->QueryInterface(__uuidof(ISampleGrabber), reinterpret_cast<void**>(owner->grabber.put()));
        if (FAILED(hr)) break;
        hr = CoCreateInstance(kNull, nullptr, CLSCTX_INPROC_SERVER, __uuidof(IBaseFilter), reinterpret_cast<void**>(owner->sink.put()));
        if (FAILED(hr)) break;
        hr = owner->graph->AddFilter(owner->source.p, L"OBS Virtual Camera"); if (FAILED(hr)) break;
        hr = owner->graph->AddFilter(owner->grabber_filter.p, L"Sample Grabber"); if (FAILED(hr)) break;
        hr = owner->graph->AddFilter(owner->sink.p, L"Null Renderer"); if (FAILED(hr)) break;
        AM_MEDIA_TYPE requested = {};
        requested.majortype = MEDIATYPE_Video;
        requested.subtype = kNv12;
        requested.formattype = FORMAT_VideoInfo;
        hr = owner->grabber->SetMediaType(&requested); if (FAILED(hr)) break;
        hr = owner->grabber->SetBufferSamples(FALSE); if (FAILED(hr)) break;
        hr = owner->grabber->SetOneShot(FALSE); if (FAILED(hr)) break;
        Ref<IPin> source_out, grabber_in, grabber_out, sink_in;
        hr = pin(owner->source.p, PINDIR_OUTPUT, source_out.put()); if (FAILED(hr)) break;
        hr = pin(owner->grabber_filter.p, PINDIR_INPUT, grabber_in.put()); if (FAILED(hr)) break;
        hr = pin(owner->grabber_filter.p, PINDIR_OUTPUT, grabber_out.put()); if (FAILED(hr)) break;
        hr = pin(owner->sink.p, PINDIR_INPUT, sink_in.put()); if (FAILED(hr)) break;
        // Direct connections forbid a color converter or a physical-device fallback.
        hr = owner->graph->ConnectDirect(source_out.p, grabber_in.p, nullptr); if (FAILED(hr)) break;
        hr = owner->graph->ConnectDirect(grabber_out.p, sink_in.p, nullptr); if (FAILED(hr)) break;
        // OBS paces its live source. Its sample PTS can begin at a large
        // nonzero value; a renderer clock would wait for that absolute time
        // and block the source after the first queued sample.
        Ref<IMediaFilter> media_filter;
        hr = owner->graph->QueryInterface(__uuidof(IMediaFilter), reinterpret_cast<void**>(media_filter.put()));
        if (FAILED(hr)) break;
        hr = media_filter->SetSyncSource(nullptr);
        if (FAILED(hr)) break;
        AM_MEDIA_TYPE actual = {};
        hr = owner->grabber->GetConnectedMediaType(&actual);
        if (FAILED(hr)) break;
        const bool format_ok = actual.majortype == MEDIATYPE_Video && actual.subtype == kNv12 &&
                               actual.formattype == FORMAT_VideoInfo && actual.cbFormat >= sizeof(VIDEOINFOHEADER) && actual.pbFormat;
        if (!format_ok) { free_media_type(actual); hr = VFW_E_TYPE_NOT_ACCEPTED; break; }
        const auto* video = reinterpret_cast<const VIDEOINFOHEADER*>(actual.pbFormat);
        const int32_t w = video->bmiHeader.biWidth, h = video->bmiHeader.biHeight;
        const int64_t duration = video->AvgTimePerFrame;
        const uint64_t expected = w > 0 && h > 0 ? uint64_t(w) * uint64_t(h) * 3 / 2 : 0;
        const bool valid = w >= 2 && w <= 8192 && h >= 2 && h <= 8192 &&
                           (w & 1) == 0 && (h & 1) == 0 && duration > 0 && duration <= 100000000 &&
                           video->bmiHeader.biCompression == kNv12.Data1 &&
                           video->bmiHeader.biSizeImage == expected && expected <= 8192ull * 8192ull * 3 / 2;
        free_media_type(actual);
        if (!valid) { hr = VFW_E_INVALIDMEDIATYPE; break; }
        owner->frames = new (std::nothrow) Frames(static_cast<size_t>(expected));
        if (!owner->frames) { hr = E_OUTOFMEMORY; break; }
        *width = static_cast<uint32_t>(w);
        *height = static_cast<uint32_t>(h);
        *frame_duration_100ns = duration;
    } while (false);
    if (FAILED(hr)) { delete owner; return hr; }
    *out = owner;
    return S_OK;
}

extern "C" int32_t __cdecl cut_obs_start(void* raw,
    int32_t(__cdecl* callback)(void*, const uint8_t*, size_t, int64_t), void* opaque) {
    if (!raw || !callback) return E_POINTER;
    auto* owner = static_cast<Owner*>(raw);
    auto* frames = owner->frames;
    EnterCriticalSection(&frames->lock);
    if (frames->callback || FAILED(frames->failure)) { LeaveCriticalSection(&frames->lock); return E_UNEXPECTED; }
    frames->callback = callback;
    frames->opaque = opaque;
    frames->accepting = true;
    LeaveCriticalSection(&frames->lock);
    HRESULT hr = owner->grabber->SetCallback(frames, 0); // SampleCB, with exact IMediaSample time.
    if (SUCCEEDED(hr)) {
        owner->callback_attached = true;
        owner->needs_stop = true;
        hr = owner->control->Run();
    }
    if (FAILED(hr)) {
        owner->stop();
    }
    return hr;
}

extern "C" int32_t __cdecl cut_obs_stop(void* owner) {
    return owner ? static_cast<Owner*>(owner)->stop() : E_POINTER;
}

extern "C" void __cdecl cut_obs_destroy(void* owner) { delete static_cast<Owner*>(owner); }
