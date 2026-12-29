#pragma once
#include <windows.h>
#include <string>

namespace tools3000::ui {

// Controls added at runtime to the vault dialog only.
inline constexpr int IDC_PW_ARCHIVE = 701;
inline constexpr int IDC_PW_BACKUP_NOW = 702;
inline constexpr int IDC_PW_DISABLE_BACKUP = 703;
inline constexpr int IDC_PW_RESTORE = 704;
inline constexpr int IDC_PW_BROWSE = 705;
inline constexpr int IDC_PW_CONFIRM = 706;
inline constexpr int IDC_PW_PIN = 707;
inline constexpr int IDC_PW_HIDE = 708;
inline constexpr int IDC_PW_EDIT_ENTRY = 709;

// Native edit controls handle IME, caret, keyboard navigation and password masking.
// The surrounding chrome uses the clipboard popup's surface, radius and accent tokens.
class PasswordDialogStyle final {
public:
    enum class Page { List, Create, Transfer, Backup, Restore };
    ~PasswordDialogStyle();
    void attach(HWND window, bool dark, COLORREF accent, const wchar_t* family);
    void layout(Page page);
    void feedback(const std::wstring& message, bool error = false);
    void setLocked(bool locked);

private:
    static LRESULT CALLBACK windowProc(HWND, UINT, WPARAM, LPARAM, UINT_PTR, DWORD_PTR);
    static LRESULT CALLBACK buttonProc(HWND, UINT, WPARAM, LPARAM, UINT_PTR, DWORD_PTR);
    HWND child(int id) const { return GetDlgItem(window_, id); }
    int dip(int v) const { return MulDiv(v, dpi_, 96); }
    void fonts();
    void arrange(const RECT* suggested = nullptr);
    void paint(HDC dc) const;
    void drawItem(const DRAWITEMSTRUCT& item) const;
    int measure(const std::wstring& text, int width, HFONT font) const;
    HWND window_ = nullptr;
    ULONG_PTR gdip_ = 0;
    int dpi_ = 96;
    bool dark_ = false, locked_ = true, error_ = false, ready_ = false;
    Page page_ = Page::List;
    std::wstring family_;
    HFONT title_ = nullptr, body_ = nullptr, bold_ = nullptr, small_ = nullptr;
    HBRUSH input_ = nullptr, paper_ = nullptr;
    COLORREF bg_{}, inputBg_{}, text_{}, secondary_{}, line_{}, accent_{}, hover_{}, danger_{};
    RECT frame_{}, second_{}, third_{}, hint_{}, status_{}, list_{};
    int footer_ = 0;
};

}  // namespace tools3000::ui
