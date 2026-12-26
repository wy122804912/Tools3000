#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <objbase.h>
#include <wincodec.h>
#include <wrl/client.h>

#include "clipboard/LanSyncRemote.h"

#include <algorithm>
#include <cctype>
#include <system_error>
#include <utility>
#include <vector>

#include "core/logger/Logger.h"

namespace tools3000::clipboard::lan_sync {
namespace {

namespace fs = std::filesystem;
using Microsoft::WRL::ComPtr;

class ScopedComInit {
public:
    ScopedComInit() : m_hr(CoInitializeEx(nullptr, COINIT_MULTITHREADED)) {}
    ~ScopedComInit() {
        if (m_hr == S_OK || m_hr == S_FALSE) {
            CoUninitialize();
        }
    }
    ScopedComInit(const ScopedComInit&) = delete;
    ScopedComInit& operator=(const ScopedComInit&) = delete;

    bool ok() const noexcept {
        return SUCCEEDED(m_hr) || m_hr == RPC_E_CHANGED_MODE;
    }

private:
    HRESULT m_hr;
};

struct ScreenDcGuard {
    HDC screenDc = nullptr;
    HDC memDc = nullptr;
    HBITMAP bitmap = nullptr;
    HGDIOBJ oldObj = nullptr;

    ~ScreenDcGuard() {
        if (memDc && oldObj) {
            SelectObject(memDc, oldObj);
        }
        if (bitmap) {
            DeleteObject(bitmap);
        }
        if (memDc) {
            DeleteDC(memDc);
        }
        if (screenDc) {
            ReleaseDC(nullptr, screenDc);
        }
    }
};

std::string toLowerExtension(const fs::path& p) {
    std::string ext = p.extension().string();
    std::transform(ext.begin(), ext.end(), ext.begin(), [](unsigned char ch) {
        return static_cast<char>(std::tolower(ch));
    });
    return ext;
}

bool pathsMatch(const fs::path& a, const fs::path& b) {
    if (a.empty() || b.empty()) return false;
    std::error_code ec;
    const auto ca = fs::weakly_canonical(a, ec);
    if (ec) return a == b;
    ec.clear();
    const auto cb = fs::weakly_canonical(b, ec);
    if (ec) return a == b;
    return ca == cb;
}

}  // namespace

uint16_t virtualKeyForRemoteAction(std::string_view action) {
    if (action == "media_play_pause") return VK_MEDIA_PLAY_PAUSE;
    if (action == "media_prev") return VK_MEDIA_PREV_TRACK;
    if (action == "media_next") return VK_MEDIA_NEXT_TRACK;
    if (action == "volume_down") return VK_VOLUME_DOWN;
    if (action == "volume_up") return VK_VOLUME_UP;
    if (action == "volume_mute") return VK_VOLUME_MUTE;
    if (action == "slide_prev") return VK_PRIOR;
    if (action == "slide_next") return VK_NEXT;
    if (action == "esc") return VK_ESCAPE;
    return 0;
}

bool isAllowedRemoteAction(std::string_view action) {
    return virtualKeyForRemoteAction(action) != 0 ||
           action == "lock_screen" ||
           action == "screenshot_to_phone";
}

bool executeRemoteKeyAction(std::string_view action) {
    const uint16_t vk = virtualKeyForRemoteAction(action);
    if (vk == 0) return false;

    const DWORD extFlag = (vk == VK_ESCAPE) ? 0 : KEYEVENTF_EXTENDEDKEY;
    INPUT inputs[2]{};
    inputs[0].type = INPUT_KEYBOARD;
    inputs[0].ki.wVk = vk;
    inputs[0].ki.dwFlags = extFlag;

    inputs[1].type = INPUT_KEYBOARD;
    inputs[1].ki.wVk = vk;
    inputs[1].ki.dwFlags = extFlag | KEYEVENTF_KEYUP;

    const UINT sent = SendInput(2, inputs, sizeof(INPUT));
    if (sent != 2) {
        LOG_WARN("LanSyncRemote: SendInput returned {} for action={}", sent, std::string(action));
        return false;
    }
    return true;
}

bool executeLockScreenAction() {
    const BOOL ok = LockWorkStation();
    if (!ok) {
        LOG_WARN("LanSyncRemote: LockWorkStation failed (err={})", GetLastError());
        return false;
    }
    return true;
}

bool capturePrimaryScreenToPng(const fs::path& outPngPath, std::string& outError) {
    outError.clear();
    if (outPngPath.empty()) {
        outError = "empty_output_path";
        return false;
    }

    const int width = GetSystemMetrics(SM_CXSCREEN);
    const int height = GetSystemMetrics(SM_CYSCREEN);
    if (width <= 0 || height <= 0) {
        outError = "invalid_screen_metrics";
        return false;
    }

    std::error_code ec;
    const fs::path parent = outPngPath.parent_path();
    if (!parent.empty()) {
        fs::create_directories(parent, ec);
        if (ec) {
            outError = "mkdir_failed";
            return false;
        }
    }

    ScreenDcGuard gdi;
    gdi.screenDc = GetDC(nullptr);
    if (!gdi.screenDc) {
        outError = "get_dc_failed";
        return false;
    }
    gdi.memDc = CreateCompatibleDC(gdi.screenDc);
    if (!gdi.memDc) {
        outError = "create_mem_dc_failed";
        return false;
    }
    gdi.bitmap = CreateCompatibleBitmap(gdi.screenDc, width, height);
    if (!gdi.bitmap) {
        outError = "create_bitmap_failed";
        return false;
    }
    gdi.oldObj = SelectObject(gdi.memDc, gdi.bitmap);
    if (!gdi.oldObj || gdi.oldObj == HGDI_ERROR) {
        gdi.oldObj = nullptr;
        outError = "select_bitmap_failed";
        return false;
    }
    if (!BitBlt(gdi.memDc, 0, 0, width, height, gdi.screenDc, 0, 0, SRCCOPY | CAPTUREBLT)) {
        outError = "bitblt_failed";
        return false;
    }

    ScopedComInit com;
    if (!com.ok()) {
        outError = "com_init_failed";
        return false;
    }

    ComPtr<IWICImagingFactory> factory;
    if (FAILED(CoCreateInstance(CLSID_WICImagingFactory, nullptr, CLSCTX_INPROC_SERVER,
                                IID_PPV_ARGS(factory.GetAddressOf())))) {
        outError = "wic_factory_failed";
        return false;
    }

    ComPtr<IWICBitmap> wicBitmap;
    if (FAILED(factory->CreateBitmapFromHBITMAP(gdi.bitmap, nullptr, WICBitmapIgnoreAlpha,
                                                wicBitmap.GetAddressOf()))) {
        outError = "wic_bitmap_failed";
        return false;
    }

    ComPtr<IWICStream> stream;
    if (FAILED(factory->CreateStream(stream.GetAddressOf()))) {
        outError = "wic_stream_create_failed";
        return false;
    }
    const std::wstring outW = outPngPath.wstring();
    if (FAILED(stream->InitializeFromFilename(outW.c_str(), GENERIC_WRITE))) {
        outError = "wic_stream_open_failed";
        return false;
    }

    ComPtr<IWICBitmapEncoder> encoder;
    if (FAILED(factory->CreateEncoder(GUID_ContainerFormatPng, nullptr, encoder.GetAddressOf()))) {
        outError = "wic_encoder_create_failed";
        return false;
    }
    if (FAILED(encoder->Initialize(stream.Get(), WICBitmapEncoderNoCache))) {
        outError = "wic_encoder_init_failed";
        return false;
    }

    ComPtr<IWICBitmapFrameEncode> frame;
    if (FAILED(encoder->CreateNewFrame(frame.GetAddressOf(), nullptr))) {
        outError = "wic_frame_create_failed";
        return false;
    }
    if (FAILED(frame->Initialize(nullptr)) ||
        FAILED(frame->SetSize(static_cast<UINT>(width), static_cast<UINT>(height)))) {
        outError = "wic_frame_init_failed";
        return false;
    }

    WICPixelFormatGUID format = GUID_WICPixelFormat24bppBGR;
    if (FAILED(frame->SetPixelFormat(&format)) ||
        FAILED(frame->WriteSource(wicBitmap.Get(), nullptr)) ||
        FAILED(frame->Commit()) ||
        FAILED(encoder->Commit())) {
        stream.Reset();
        std::error_code rmEc;
        fs::remove(outPngPath, rmEc);
        outError = "wic_encode_commit_failed";
        return false;
    }

    return true;
}

void pruneOldRemoteScreenshots(const fs::path& dir, size_t maxKeep, const fs::path& keepPath) {
    std::error_code ec;
    if (dir.empty() || !fs::is_directory(dir, ec)) return;

    struct ShotEntry {
        fs::path path;
        fs::file_time_type mtime;
    };

    std::vector<ShotEntry> entries;
    for (const auto& entry : fs::directory_iterator(dir, ec)) {
        if (ec) break;
        std::error_code itemEc;
        if (!entry.is_regular_file(itemEc) || itemEc) continue;
        if (toLowerExtension(entry.path()) != ".png") continue;
        const auto mtime = entry.last_write_time(itemEc);
        entries.push_back({entry.path(), itemEc ? fs::file_time_type::min() : mtime});
    }

    std::sort(entries.begin(), entries.end(), [](const ShotEntry& a, const ShotEntry& b) {
        if (a.mtime != b.mtime) return a.mtime > b.mtime;
        return a.path.filename().wstring() > b.path.filename().wstring();
    });

    size_t kept = 0;
    for (const auto& item : entries) {
        const bool mustKeep = pathsMatch(item.path, keepPath);
        if (mustKeep || kept < maxKeep) {
            ++kept;
            continue;
        }
        std::error_code rmEc;
        fs::remove(item.path, rmEc);
    }
}

}  // namespace tools3000::clipboard::lan_sync
