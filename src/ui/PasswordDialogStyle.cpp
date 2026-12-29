#include "ui/PasswordDialogStyle.h"
#include "core/utils/DpiUtils.h"
#include "resource.h"
#include <commctrl.h>
#include <dwmapi.h>
#include <gdiplus.h>
#include <windowsx.h>
#include <algorithm>
#include <cmath>

namespace tools3000::ui {
namespace {
using namespace Gdiplus;
using Page = PasswordDialogStyle::Page;
COLORREF mix(COLORREF bg, COLORREF fg, int alpha) {
    auto blend = [=](int a, int b) { return (a * (100 - alpha) + b * alpha) / 100; };
    return RGB(blend(GetRValue(bg), GetRValue(fg)), blend(GetGValue(bg), GetGValue(fg)),
               blend(GetBValue(bg), GetBValue(fg)));
}

Color color(COLORREF c) { return Color(GetRValue(c), GetGValue(c), GetBValue(c)); }

std::wstring caption(HWND control) {
    std::wstring s(GetWindowTextLengthW(control) + 1, 0);
    s.resize(GetWindowTextW(control, s.data(), static_cast<int>(s.size())));
    return s;
}

void drawText(HDC dc, const std::wstring& value, RECT rect, HFONT font, COLORREF fg, UINT flags) {
    const auto old = SelectObject(dc, font);
    SetTextColor(dc, fg);
    SetBkMode(dc, TRANSPARENT);
    DrawTextW(dc, value.c_str(), -1, &rect, flags | DT_NOPREFIX);
    SelectObject(dc, old);
}

void roundBox(HDC dc, RECT rect, int radius, COLORREF fill, COLORREF stroke = CLR_INVALID, int width = 1) {
    Graphics g(dc);
    g.SetSmoothingMode(SmoothingModeAntiAlias);
    const float inset = width * .5f;
    const float l = rect.left + inset, t = rect.top + inset;
    const float r = rect.right - inset, b = rect.bottom - inset;
    const auto d = static_cast<float>(radius * 2);
    GraphicsPath path;
    path.AddArc(l, t, d, d, 180.f, 90.f);
    path.AddArc(r - d, t, d, d, 270.f, 90.f);
    path.AddArc(r - d, b - d, d, d, 0.f, 90.f);
    path.AddArc(l, b - d, d, d, 90.f, 90.f);
    path.CloseFigure();
    SolidBrush brush(color(fill));
    g.FillPath(&brush, &path);
    if (stroke != CLR_INVALID) {
        Pen pen(color(stroke), static_cast<float>(width));
        g.DrawPath(&pen, &path);
    }
}

enum class Icon { Lock, Close, Search, Add, Import, Check, Info, Copy };
void glyph(HDC dc, Icon icon, int x, int y, int size, COLORREF fg) {
    Graphics g(dc);
    g.SetSmoothingMode(SmoothingModeAntiAlias);
    g.TranslateTransform(static_cast<float>(x), static_cast<float>(y));
    g.ScaleTransform(size / 24.f, size / 24.f);
    Pen pen(color(fg), 2.f);
    pen.SetLineCap(LineCapRound, LineCapRound, DashCapRound);
    pen.SetLineJoin(LineJoinRound);
    switch (icon) {
    case Icon::Lock:
        g.DrawArc(&pen, 7, 2, 10, 10, 180.f, 180.f);
        g.DrawLine(&pen, 7, 7, 7, 10);
        g.DrawLine(&pen, 17, 7, 17, 10);
        g.DrawRectangle(&pen, 4, 10, 16, 12);
        g.DrawLine(&pen, 12, 15, 12, 17);
        break;
    case Icon::Close:
        g.DrawLine(&pen, 6, 6, 18, 18);
        g.DrawLine(&pen, 18, 6, 6, 18);
        break;
    case Icon::Search:
        g.DrawEllipse(&pen, 3, 3, 14, 14);
        g.DrawLine(&pen, 15, 15, 21, 21);
        break;
    case Icon::Add:
        g.DrawLine(&pen, 5, 12, 19, 12);
        g.DrawLine(&pen, 12, 5, 12, 19);
        break;
    case Icon::Import:
        g.DrawLine(&pen, 12, 16, 12, 4);
        g.DrawLine(&pen, 7, 9, 12, 4);
        g.DrawLine(&pen, 17, 9, 12, 4);
        g.DrawLine(&pen, 4, 15, 4, 19);
        g.DrawLine(&pen, 4, 19, 20, 19);
        g.DrawLine(&pen, 20, 19, 20, 15);
        break;
    case Icon::Check:
        g.DrawLine(&pen, 4, 13, 9, 18);
        g.DrawLine(&pen, 9, 18, 20, 6);
        break;
    case Icon::Info:
        g.DrawEllipse(&pen, 2, 2, 20, 20);
        g.DrawLine(&pen, 12, 11, 12, 16);
        g.DrawLine(&pen, 12.f, 7.5f, 12.f, 7.6f);
        break;
    case Icon::Copy:
        g.DrawRectangle(&pen, 8, 8, 13, 13);
        g.DrawLine(&pen, 4, 15, 3, 15);
        g.DrawLine(&pen, 3, 15, 3, 3);
        g.DrawLine(&pen, 3, 3, 15, 3);
        g.DrawLine(&pen, 15, 3, 15, 4);
        break;
    }
}

void releaseFont(HFONT& font) {
    if (font) DeleteObject(font);
    font = nullptr;
}
}  // namespace

PasswordDialogStyle::~PasswordDialogStyle() {
    releaseFont(body_);
    releaseFont(bold_);
    releaseFont(title_);
    releaseFont(small_);
    if (input_) DeleteObject(input_);
    if (paper_) DeleteObject(paper_);
    if (gdip_) GdiplusShutdown(gdip_);
}

namespace {
LRESULT sendDialogMsg(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) noexcept {
    if (!hwnd) return 0;
    DWORD_PTR out = 0;
    return SendMessageTimeoutW(hwnd, msg, wp, lp, SMTO_ABORTIFHUNG, 500, &out) ? static_cast<LRESULT>(out) : 0;
}
}  // namespace

void PasswordDialogStyle::attach(HWND window, bool dark, COLORREF accent, const wchar_t* family) {
    window_ = window;
    dark_ = dark;
    accent_ = accent;
    family_ = family;
    GdiplusStartupInput input;
    GdiplusStartup(&gdip_, &input, nullptr);
    bg_ = dark ? RGB(23,25,31) : RGB(255,255,255);
    inputBg_ = dark ? RGB(31,34,44) : RGB(248,249,251);
    text_ = dark ? RGB(244,244,246) : RGB(24,24,27);
    secondary_ = dark ? RGB(172,177,193) : RGB(94,99,115);
    line_ = dark ? RGB(57,60,72) : RGB(226,229,235);
    hover_ = dark ? RGB(38,41,54) : RGB(240,241,244);
    danger_ = dark ? RGB(251,113,133) : RGB(190,34,60);
    input_ = CreateSolidBrush(inputBg_);
    paper_ = CreateSolidBrush(bg_);
    sendDialogMsg(child(IDC_PW_SECRET), EM_SETPASSWORDCHAR, 0x25CF, 0);
    sendDialogMsg(child(IDC_PW_CONFIRM), EM_SETPASSWORDCHAR, 0x25CF, 0);
    SetDialogDpiChangeBehavior(window_, DDC_DISABLE_ALL, DDC_DISABLE_ALL);
    SetWindowSubclass(window_, windowProc, 1, reinterpret_cast<DWORD_PTR>(this));
    for (int id : {IDC_PW_DISMISS, IDC_PW_LOCK, IDC_PW_PIN, IDC_PW_HIDE, IDC_PW_IMPORT, IDC_PW_NEW, IDC_PW_DELETE, IDOK, IDCANCEL,
                   IDC_PW_EDIT_ENTRY, IDC_PW_ARCHIVE, IDC_PW_BACKUP_NOW, IDC_PW_DISABLE_BACKUP, IDC_PW_RESTORE, IDC_PW_BROWSE}) {
        SetWindowSubclass(child(id), buttonProc, 1, 0);
    }
    const MARGINS margins{1, 1, 1, 1};
    DwmExtendFrameIntoClientArea(window_, &margins);
    dpi_ = (std::max)(96, static_cast<int>(tools3000::core::dpi::effectiveDpiForWindow(window_)));
    fonts();
    sendDialogMsg(window_, DM_SETDEFID, IDOK, 0);
}

void PasswordDialogStyle::fonts() {
    auto font = [this](int size, int weight) {
        return CreateFontW(-dip(size), 0, 0, 0, weight, FALSE, FALSE, FALSE, DEFAULT_CHARSET,
                           OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY,
                           DEFAULT_PITCH | FF_DONTCARE, family_.c_str());
    };
    releaseFont(title_); releaseFont(body_); releaseFont(small_); releaseFont(bold_);
    title_ = font(17, FW_SEMIBOLD);
    body_ = font(14, FW_MEDIUM);
    small_ = font(13, FW_MEDIUM);
    bold_ = font(14, FW_SEMIBOLD);
    for (int id : {IDC_PW_SEARCH, IDC_PW_NAME, IDC_PW_SECRET, IDC_PW_CONFIRM, IDC_PW_LIST, IDC_PW_EMPTY,
                   IDC_PW_NAME_LABEL, IDC_PW_SECRET_LABEL, IDC_PW_CAT_LABEL,
                   IDC_PW_CAT_FILTER, IDC_PW_CAT_EDIT}) {
        const bool label = id == IDC_PW_NAME_LABEL || id == IDC_PW_SECRET_LABEL || id == IDC_PW_CAT_LABEL;
        sendDialogMsg(child(id), WM_SETFONT, reinterpret_cast<WPARAM>(label ? bold_ : body_), FALSE);
    }
    sendDialogMsg(child(IDC_PW_LIST), LB_SETITEMHEIGHT, 0, dip(40));
}

int PasswordDialogStyle::measure(const std::wstring& text, int width, HFONT font) const {
    HDC dc = GetDC(window_);
    auto old = SelectObject(dc, font);
    RECT r{0, 0, width, 0};
    DrawTextW(dc, text.c_str(), -1, &r, DT_WORDBREAK | DT_NOPREFIX | DT_CALCRECT);
    SelectObject(dc, old);
    ReleaseDC(window_, dc);
    return r.bottom;
}

void PasswordDialogStyle::layout(Page page) {
    page_ = page;
    error_ = false;
    arrange();
}

void PasswordDialogStyle::feedback(const std::wstring& message, bool error) {
    SetWindowTextW(child(IDC_PW_STATUS), message.c_str());
    const bool changed = error_ != error;
    error_ = error;
    if (ready_ && (changed || error)) arrange();
    InvalidateRect(window_, nullptr, FALSE);
}

void PasswordDialogStyle::setLocked(bool locked) {
    locked_ = locked;
    InvalidateRect(window_, nullptr, FALSE);
}

void PasswordDialogStyle::arrange(const RECT* suggested) {
    const bool list = page_ == Page::List, create = page_ == Page::Create;
    const bool archive = page_ == Page::Backup || page_ == Page::Restore;
    const int w = dip(list || archive ? 568 : 472), pad = dip(22), r = w - pad;
    auto place = [&](int id, int x, int y, int width, int height) {
        SetWindowPos(child(id), nullptr, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
    };
    auto field = [&](int id, RECT& box, int top, int right) {
        box = {pad, top, right, top + dip(40)};
        const int lead = dip(id == IDC_PW_SEARCH ? 36 : 13);
        place(id, pad + lead, top + dip(10), right - pad - lead - dip(13), dip(21));
    };
    place(IDC_PW_DISMISS, w - dip(49), dip(17), dip(32), dip(32));
    int y = dip(76);
    if (list) {
        field(IDC_PW_SEARCH, frame_, y, r - dip(198));
        place(IDC_PW_IMPORT, r - dip(188), y, dip(88), dip(40));
        place(IDC_PW_NEW, r - dip(92), y, dip(92), dip(40));
        y += dip(48);
        place(IDC_PW_CAT_FILTER, pad, y, r - pad - dip(306), dip(240));
        place(IDC_PW_EDIT_ENTRY, r - dip(296), y, dip(128), dip(30));
        place(IDC_PW_ARCHIVE, r - dip(158), y, dip(158), dip(30));
        y += dip(38);
        list_ = {pad, y, r, y + dip(210)};
        place(IDC_PW_LIST, pad + dip(5), y + dip(5), r - pad - dip(10), dip(200));
        place(IDC_PW_EMPTY, pad + dip(12), y + dip(95), r - pad - dip(24), dip(22));
        y = list_.bottom;
    } else if (archive) {
        if (page_ == Page::Backup) {
            place(IDC_PW_BACKUP_NOW, pad, y, dip(154), dip(36));
            place(IDC_PW_DISABLE_BACKUP, pad + dip(162), y, dip(174), dip(36));
            place(IDC_PW_RESTORE, r - dip(180), y, dip(180), dip(36));
            y += dip(50);
        }
        place(IDC_PW_NAME_LABEL, pad, y, r - pad, dip(21));
        field(IDC_PW_NAME, frame_, y + dip(26), r - dip(110));
        place(IDC_PW_BROWSE, r - dip(100), y + dip(26), dip(100), dip(40));
        y = frame_.bottom + dip(14);
        place(IDC_PW_SECRET_LABEL, pad, y, r - pad, dip(21));
        field(IDC_PW_SECRET, second_, y + dip(26), r);
        y = second_.bottom;
        if (page_ == Page::Backup) {
            y += dip(14);
            place(IDC_PW_CAT_LABEL, pad, y, r - pad, dip(21));
            field(IDC_PW_CONFIRM, third_, y + dip(26), r);
            y = third_.bottom;
        }
    } else {
        place(IDC_PW_NAME_LABEL, pad, y, r - pad, dip(21));
        field(IDC_PW_NAME, frame_, y + dip(26), r);
        y = frame_.bottom + dip(14);
        place(IDC_PW_CAT_LABEL, pad, y, r - pad, dip(21));
        place(IDC_PW_CAT_EDIT, pad, y + dip(26), r - pad, dip(220));
        third_ = {pad, y + dip(26), r, y + dip(56)};
        y = third_.bottom;
        if (create) {
            y += dip(14);
            place(IDC_PW_SECRET_LABEL, pad, y, r - pad, dip(21));
            field(IDC_PW_SECRET, second_, y + dip(26), r);
            y = second_.bottom;
        }
    }
    y += dip(14);
    hint_ = {pad + dip(23), y, r, y};
    hint_.bottom += measure(caption(child(IDC_PW_HINT)), r - hint_.left, small_);
    y = hint_.bottom;
    if (error_) {
        y += dip(10);
        status_ = {pad, y, r, y + measure(caption(child(IDC_PW_STATUS)), r - pad, small_)};
        y = status_.bottom;
    }
    footer_ = y + dip(18);
    const int buttonY = footer_ + dip(14);
    const int h = buttonY + dip(36) + dip(16);
    if (list) {
        place(IDC_PW_LOCK, pad, buttonY, dip(104), dip(36));
        place(IDC_PW_PIN, pad + dip(112), buttonY, dip(86), dip(36));
        place(IDC_PW_HIDE, pad + dip(206), buttonY, dip(86), dip(36));
        place(IDC_PW_DELETE, r - dip(224), buttonY, dip(80), dip(36));
        place(IDOK, r - dip(136), buttonY, dip(136), dip(36));
    } else {
        const int submit = dip(archive ? 152 : 108);
        place(IDCANCEL, r - submit - dip(114), buttonY, dip(104), dip(36));
        place(IDOK, r - submit, buttonY, submit, dip(36));
    }
    if (!error_) status_ = {pad, buttonY, r - dip(archive ? 276 : 232), buttonY + dip(36)};
    RECT old{};
    GetWindowRect(window_, &old);
    if (suggested) old = *suggested;
    MONITORINFO mon{sizeof(mon)};
    GetMonitorInfoW(MonitorFromRect(&old, MONITOR_DEFAULTTONEAREST), &mon);
    RECT work = mon.rcWork;
    const int x = (old.left + old.right - w) / 2;
    const int top = (old.top + old.bottom - h) / 2;
    ready_ = true;
    SetWindowPos(window_, nullptr,
        std::clamp<int>(x, work.left, (std::max<int>)(work.left, work.right - w)),
        std::clamp<int>(top, work.top, (std::max<int>)(work.top, work.bottom - h)),
        w, h, SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED);
    RedrawWindow(window_, nullptr, nullptr, RDW_INVALIDATE | RDW_ALLCHILDREN);
}

void PasswordDialogStyle::paint(HDC dc) const {
    RECT all{};
    GetClientRect(window_, &all);
    FillRect(dc, &all, paper_);
    const int right = all.right - dip(22);
    auto rule = [&](int y) {
        RECT rc{0, y, all.right, y + 1};
        SetDCBrushColor(dc, line_);
        FillRect(dc, &rc, static_cast<HBRUSH>(GetStockObject(DC_BRUSH)));
    };
    const bool list = page_ == Page::List;
    roundBox(dc, {dip(22),dip(16),dip(56),dip(50)}, dip(10), mix(bg_, accent_, dark_ ? 22 : 10));
    glyph(dc, Icon::Lock, dip(30), dip(24), dip(18), accent_);
    const auto single = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
    drawText(dc, caption(window_), {dip(67), 0, right - dip(list ? 198 : 44), dip(66)},
             title_, text_, single);
    rule(dip(65));
    auto field = [&](int id, RECT box) {
        const bool focused = GetFocus() == child(id);
        if (focused) {
            RECT halo = box;
            InflateRect(&halo, dip(3), dip(3));
            roundBox(dc, halo, dip(12), mix(bg_, accent_, 14));
        }
        roundBox(dc, box, dip(9), inputBg_, focused ? accent_ : line_, focused ? dip(2) : dip(1));
    };
    field(list ? IDC_PW_SEARCH : IDC_PW_NAME, frame_);
    if (page_ == Page::Create || page_ == Page::Backup || page_ == Page::Restore) field(IDC_PW_SECRET, second_);
    if (page_ == Page::Backup) field(IDC_PW_CONFIRM, third_);
    if (list) {
        glyph(dc, Icon::Search, frame_.left + dip(12), frame_.top + dip(12), dip(16), secondary_);
        roundBox(dc, list_, dip(10), bg_, GetFocus() == child(IDC_PW_LIST) ? accent_ : line_);
    }
    glyph(dc, Icon::Info, dip(22), hint_.top + dip(2), dip(15), secondary_);
    drawText(dc, caption(child(IDC_PW_HINT)), hint_, small_, secondary_, DT_WORDBREAK);
    rule(footer_);
    const auto note = caption(child(IDC_PW_STATUS));
    if (error_) {
        drawText(dc, note, status_, small_, danger_, DT_WORDBREAK);
    } else {
        RECT rc = list ? RECT{right - dip(191), dip(16), right - dip(38), dip(50)} : status_;
        const auto ink = locked_ ? secondary_ : accent_;
        if (!list) {
            glyph(dc, locked_ ? Icon::Lock : Icon::Check, rc.left, rc.top + dip(10), dip(16), ink);
            rc.left += dip(22);
        }
        drawText(dc, note, rc, small_, ink, single | (list ? DT_RIGHT : DT_LEFT));
    }
}

void PasswordDialogStyle::drawItem(const DRAWITEMSTRUCT& item) const {
    const auto dc = item.hDC;
    auto rect = item.rcItem;
    const int id = item.CtlID;
    const UINT center = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
    FillRect(dc, &rect, paper_);
    if (id == IDC_PW_LIST) {
        if (item.itemID == static_cast<UINT>(-1)) return;
        const auto length = sendDialogMsg(item.hwndItem, LB_GETTEXTLEN, item.itemID, 0);
        if (length < 0 || length > 64 + 1 + 2 + 512) return;
        std::wstring raw(length + 1, 0);
        sendDialogMsg(item.hwndItem, LB_GETTEXT, item.itemID, reinterpret_cast<LPARAM>(raw.data()));
        raw.resize(length);
        std::wstring cat, label = raw;
        if (const auto tab = raw.find(L'\t'); tab != std::wstring::npos) {
            cat = raw.substr(0, tab);
            label = raw.substr(tab + 1);
        }
        const bool selected = (item.itemState & ODS_SELECTED) != 0;
        InflateRect(&rect, 0, -dip(1));
        if (selected) roundBox(dc, rect, dip(7), mix(bg_, accent_, dark_ ? 22 : 9));
        glyph(dc, Icon::Lock, rect.left + dip(11), rect.top + dip(11), dip(16), selected ? accent_ : secondary_);
        if (selected) glyph(dc, Icon::Check, rect.right - dip(27), rect.top + dip(10), dip(17), accent_);
        rect.left += dip(36);
        rect.right -= dip(34);
        if (!cat.empty()) {
            SIZE cs{};
            auto old = SelectObject(dc, small_);
            GetTextExtentPoint32W(dc, cat.c_str(), static_cast<int>(cat.size()), &cs);
            SelectObject(dc, old);
            const int maxBadgeW = (std::max)(dip(52), static_cast<int>((rect.right - rect.left) / 3));
            const int badgeW = (std::min)(static_cast<int>(cs.cx) + dip(16), maxBadgeW);
            const int badgeH = dip(22);
            const int by = rect.top + (rect.bottom - rect.top - badgeH) / 2;
            RECT badge{rect.right - badgeW - dip(4), by, rect.right - dip(4), by + badgeH};
            roundBox(dc, badge, dip(6), mix(bg_, accent_, dark_ ? 26 : 12), mix(bg_, accent_, dark_ ? 48 : 28), 1);
            drawText(dc, cat, badge, small_, accent_, center | DT_CENTER);
            rect.right = badge.left - dip(8);
        }
        drawText(dc, label, rect, selected ? bold_ : body_, text_, center);
        return;
    }

    const bool primary = id == IDOK, close = id == IDC_PW_DISMISS;
    const bool disabled = item.itemState & ODS_DISABLED;
    const bool pressed = item.itemState & ODS_SELECTED;
    POINT pt{};
    GetCursorPos(&pt);
    ScreenToClient(item.hwndItem, &pt);
    const bool hovered = !disabled && PtInRect(&rect, pt);
    const bool action = id == IDC_PW_EDIT_ENTRY || id == IDC_PW_PIN || id == IDC_PW_HIDE || id == IDC_PW_NEW || id == IDC_PW_IMPORT || id == IDC_PW_ARCHIVE ||
                        id == IDC_PW_BACKUP_NOW || id == IDC_PW_RESTORE || id == IDC_PW_BROWSE;
    auto fill = primary ? accent_ : action ? mix(bg_, accent_, 12) : bg_;
    auto ink = primary ? RGB(255,255,255) : (id == IDC_PW_DELETE || id == IDC_PW_DISABLE_BACKUP) ? danger_ :
               action ? accent_ : text_;
    if (primary && GetRValue(fill)*299 + GetGValue(fill)*587 + GetBValue(fill)*114 > 155000)
        ink = RGB(20,24,29);
    if (disabled) { fill = hover_; ink = mix(bg_, secondary_, 72); }
    else if (pressed || hovered) fill = primary ? mix(fill, 0, pressed ? 19 : 9) : hover_;
    const bool focus = (item.itemState & ODS_FOCUS) && !(item.itemState & ODS_NOFOCUSRECT);
    auto border = id == IDCANCEL ? line_ : CLR_INVALID;
    if (focus) border = primary ? text_ : accent_;
    roundBox(dc, rect, dip(9), fill, border, dip(1));
    if (close) {
        glyph(dc, Icon::Close, dip(7), dip(7), dip(18), ink);
        return;
    }
    const auto title = caption(item.hwndItem);
    if (primary || id == IDC_PW_NEW || id == IDC_PW_IMPORT) {
        SIZE size{};
        auto old = SelectObject(dc, bold_);
        GetTextExtentPoint32W(dc, title.c_str(), static_cast<int>(title.size()), &size);
        SelectObject(dc, old);
        const int start = (rect.right - size.cx - dip(22)) / 2;
        if (start > dip(6)) {
            const Icon icon = id == IDC_PW_IMPORT ? Icon::Import : !primary ? Icon::Add : page_ == Page::List ? Icon::Copy : Icon::Check;
            glyph(dc, icon, start, (rect.bottom - dip(16)) / 2, dip(16), ink);
            rect.left += dip(22);
        }
    }
    drawText(dc, title, rect, bold_, ink, center | DT_CENTER);
}

LRESULT CALLBACK PasswordDialogStyle::buttonProc(HWND w, UINT msg, WPARAM wp, LPARAM lp,
                                                UINT_PTR id, DWORD_PTR) {
    if (msg == WM_MOUSEMOVE) {
        TRACKMOUSEEVENT track{sizeof(track), TME_LEAVE, w, 0};
        TrackMouseEvent(&track);
        InvalidateRect(w, nullptr, FALSE);
    }
    if (msg == WM_MOUSELEAVE) InvalidateRect(w, nullptr, FALSE);
    if (msg == WM_SETCURSOR && IsWindowEnabled(w)) {
        SetCursor(LoadCursorW(nullptr, IDC_HAND));
        return TRUE;
    }
    if (msg == WM_NCDESTROY) RemoveWindowSubclass(w, buttonProc, id);
    return DefSubclassProc(w, msg, wp, lp);
}

LRESULT CALLBACK PasswordDialogStyle::windowProc(HWND w, UINT msg, WPARAM wp, LPARAM lp,
                                                UINT_PTR id, DWORD_PTR context) {
    auto& self = *reinterpret_cast<PasswordDialogStyle*>(context);
    switch (msg) {
    case WM_NCCALCSIZE: return 0;
    case WM_NCHITTEST: {
        POINT pt{GET_X_LPARAM(lp), GET_Y_LPARAM(lp)};
        ScreenToClient(w, &pt);
        if (pt.y < self.dip(64) && pt.x < self.dip(self.page_ == Page::List ? 507 : 411))
            return HTCAPTION;
        return HTCLIENT;
    }
    case WM_LBUTTONDOWN: {
        POINT pt{GET_X_LPARAM(lp), GET_Y_LPARAM(lp)};
        if (PtInRect(&self.frame_, pt))
            SetFocus(self.child(self.page_ == Page::List ? IDC_PW_SEARCH : IDC_PW_NAME));
        else if ((self.page_ == Page::Create || self.page_ == Page::Backup || self.page_ == Page::Restore) &&
                 PtInRect(&self.second_, pt))
            SetFocus(self.child(IDC_PW_SECRET));
        else if (self.page_ == Page::Backup && PtInRect(&self.third_, pt))
            SetFocus(self.child(IDC_PW_CONFIRM));
        break;
    }
    case WM_ERASEBKGND: return TRUE;
    case WM_PAINT: {
        PAINTSTRUCT ps{};
        HDC dc = BeginPaint(w, &ps);
        RECT r{};
        GetClientRect(w, &r);
        HDC buffer = CreateCompatibleDC(dc);
        HBITMAP image = CreateCompatibleBitmap(dc, r.right, r.bottom);
        auto old = SelectObject(buffer, image);
        self.paint(buffer);
        BitBlt(dc, 0, 0, r.right, r.bottom, buffer, 0, 0, SRCCOPY);
        SelectObject(buffer, old);
        DeleteObject(image);
        DeleteDC(buffer);
        EndPaint(w, &ps);
        return 0;
    }
    case WM_PRINTCLIENT:
        self.paint(reinterpret_cast<HDC>(wp));
        return 0;
    case WM_COMMAND:
        if (HIWORD(wp) == EN_SETFOCUS || HIWORD(wp) == EN_KILLFOCUS ||
            HIWORD(wp) == LBN_SETFOCUS || HIWORD(wp) == LBN_KILLFOCUS)
            InvalidateRect(w, nullptr, FALSE);
        break;
    case WM_DRAWITEM:
        if (wp) {
            self.drawItem(*reinterpret_cast<const DRAWITEMSTRUCT*>(lp));
            return TRUE;
        }
        break;
    case WM_CTLCOLORDLG: return reinterpret_cast<LRESULT>(self.paper_);
    case WM_CTLCOLORSTATIC:
    case WM_CTLCOLOREDIT:
    case WM_CTLCOLORLISTBOX: {
        const auto dc = reinterpret_cast<HDC>(wp);
        const int control = GetDlgCtrlID(reinterpret_cast<HWND>(lp));
        const bool edit = control == IDC_PW_NAME || control == IDC_PW_SECRET || control == IDC_PW_CONFIRM || control == IDC_PW_SEARCH;
        SetTextColor(dc, control == IDC_PW_EMPTY ? self.secondary_ : self.text_);
        SetBkColor(dc, edit ? self.inputBg_ : self.bg_);
        return reinterpret_cast<LRESULT>(edit ? self.input_ : self.paper_);
    }
    case WM_DPICHANGED:
        self.dpi_ = HIWORD(wp);
        self.fonts();
        self.arrange(reinterpret_cast<RECT*>(lp));
        return 0;
    case WM_NCDESTROY:
        RemoveWindowSubclass(w, windowProc, id);
        break;
    }
    return DefSubclassProc(w, msg, wp, lp);
}

}  // namespace tools3000::ui
