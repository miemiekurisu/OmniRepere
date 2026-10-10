#![allow(unsafe_op_in_unsafe_fn)]

mod settings;
mod shell;

use crate::suggestions::TextCandidate;
use crate::suggestions::{
    QuerySuggestion, QuerySuggestionKind, query_suggestions, revisit_suggestions,
};
use settings::{
    AppearanceMode, DEFAULT_DUPLICATE_HOVER_MS, DUPLICATE_HOVER_OPTIONS_MS, DefaultOpenAction,
    DefaultSearchScope, GuiSettings, HotkeySpec, LauncherQueryBehavior,
    QUERY_HISTORY_RETENTION_OPTIONS_DAYS, SettingsText, TerminalPreference, UiDensity, UiLanguage,
    current_hotkey_modifiers, default_gui_settings, default_open_action_label,
    duplicate_hover_ms_is_valid, gui_settings_path, hotkey_capture_label, hotkey_from_captured_key,
    launcher_query_behavior_label, load_gui_settings, parse_duplicate_hover_ms, parse_hotkey,
    save_gui_settings, set_login_startup, settings_text,
};
use shell::{
    copy_to_folder, custom_terminal_launch, display_shell_action, move_to_folder, move_to_trash,
    native_context_menu, normalize_terminal_command, open_terminal_here, reveal_in_explorer,
    save_text_file_dialog, shell_batch_outcome, shell_batch_status, shell_open, shell_open_with,
    shell_properties, wide_path,
};

use std::borrow::Cow;
use std::cell::Cell;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ps_config::Config;
use ps_ipc::messages::{
    FileNoteView, GroupSample, MAX_EXTENSION_LEN, MAX_FILE_TAG_LEN, MAX_LABEL_LEN, MAX_NOTE_BODY,
    MAX_PATH_LEN, MAX_QUERY_LEN, MAX_SEARCH_FILTER_EXPR_NODES, MAX_SEARCH_FILTERS,
    ScheduleEntryView,
};
use ps_ipc::{
    CollectionView, IndexAction, IndexMode, IndexStatus, MatchEvidence, ModelLaneStatus,
    ModelStatus, Request, Response, RootInfo, SceneView, SearchFilter, SearchFilterExpr, SearchHit,
    SearchOptions, SmartCollectionView,
};

use windows_sys::Win32::Foundation::{
    COLORREF, FILETIME, GlobalFree, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, SYSTEMTIME,
    WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateFontW, CreatePen, CreateRoundRectRgn, CreateSolidBrush, DT_CENTER,
    DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW,
    Ellipse, EndPaint, EnumDisplayMonitors, FillRect, GetMonitorInfoW, GetStockObject, HBITMAP,
    HBRUSH, HDC, HFONT, HMONITOR, InvalidateRect, LineTo, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, MonitorFromRect, MonitorFromWindow, MoveToEx, NULL_BRUSH, OUT_DEFAULT_PRECIS,
    PS_NULL, PS_SOLID, RoundRect, SRCCOPY, ScreenToClient, SelectObject, SetBkColor, SetBkMode,
    SetTextColor, SetWindowRgn, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    GdipCreateBitmapFromFile, GdipCreateBitmapFromScan0, GdipCreateHBITMAPFromBitmap,
    GdipDeleteGraphics, GdipDisposeImage, GdipDrawImageRectI, GdipGetImageGraphicsContext,
    GdipGetImageHeight, GdipGetImageWidth, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput,
    GpBitmap, GpGraphics,
};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::SystemServices::{MK_LBUTTON, SS_LEFT};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows_sys::Win32::UI::Controls::{
    DATETIMEPICK_CLASS, DTM_GETSYSTEMTIME, DTM_SETFORMAT, DTM_SETRANGE, DTM_SETSYSTEMTIME,
    DTN_DATETIMECHANGE, DTS_SHORTDATECENTURYFORMAT, EM_GETSEL, EM_SETLIMITTEXT, EM_SETSEL,
    GDT_VALID, GDTR_MIN, HIMAGELIST, ILC_COLOR32, ImageList_Create, ImageList_Destroy,
    ImageList_Replace, ImageList_SetImageCount, LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCFMT_LEFT,
    LVCOLUMNW, LVIF_IMAGE, LVIF_STATE, LVIF_TEXT, LVIS_FOCUSED, LVIS_SELECTED, LVITEMW,
    LVM_ENSUREVISIBLE, LVM_GETCOUNTPERPAGE, LVM_GETTOPINDEX, LVM_INSERTCOLUMNW,
    LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETIMAGELIST, LVM_SETITEM, LVM_SETITEMCOUNT,
    LVM_SETITEMSTATE, LVN_GETDISPINFOW, LVN_ITEMCHANGED, LVN_KEYDOWN, LVS_EX_DOUBLEBUFFER,
    LVS_EX_FULLROWSELECT, LVS_ICON, LVS_OWNERDATA, LVS_REPORT, LVS_SHOWSELALWAYS, LVS_SINGLESEL,
    LVSICF_NOINVALIDATEALL, LVSIL_NORMAL, NM_DBLCLK, NM_RETURN, NMDATETIMECHANGE, NMITEMACTIVATE,
    NMLISTVIEW, NMLVDISPINFOW, NMLVKEYDOWN, TCIF_TEXT, TCITEMW, TCM_DELETEALLITEMS, TCM_GETCURSEL,
    TCM_INSERTITEMW, TCM_SETCURSEL, TCN_SELCHANGE, WC_TABCONTROL, WM_MOUSELEAVE,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
    MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, RegisterHotKey, ReleaseCapture, SetFocus, TME_LEAVE,
    TRACKMOUSEEVENT, TrackMouseEvent, UnregisterHotKey, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F2,
    VK_K, VK_LEFT, VK_MENU, VK_P, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::Shell::{
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, FOLDERID_Desktop, FOLDERID_Documents,
    FOLDERID_Downloads, FOLDERID_Pictures, FOLDERID_Videos, NIF_ICON, NIF_MESSAGE, NIF_TIP,
    NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, SHBrowseForFolderW, SHCreateItemFromParsingName,
    SHGetKnownFolderPath, SHGetPathFromIDListW, SIIGBF_BIGGERSIZEOK, SIIGBF_RESIZETOFIT,
    Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging as Win;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CBN_SELCHANGE, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, EN_CHANGE, EN_KILLFOCUS, GWLP_USERDATA, GWLP_WNDPROC, GetClientRect,
    GetMessageW, GetPhysicalCursorPos, GetSystemMetrics, GetWindowLongPtrW, GetWindowTextLengthW,
    GetWindowTextW, IMAGE_ICON, IsWindowVisible, KillTimer, LB_ADDSTRING, LB_GETCURSEL,
    LB_GETSELCOUNT, LB_GETSELITEMS, LB_ITEMFROMPOINT, LB_RESETCONTENT, LB_SETCURSEL, LB_SETSEL,
    LB_SETTOPINDEX, LBN_DBLCLK, LBN_SELCHANGE, LBS_NOINTEGRALHEIGHT, LR_DEFAULTCOLOR, LoadCursorW,
    LoadImageW, PostMessageW, PostQuitMessage, RegisterClassExW, SM_CXSMICON, SM_CYSMICON, SW_HIDE,
    SW_SHOW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenuEx, TranslateMessage,
    WM_DPICHANGED, WNDCLASSEXW, WNDPROC,
};

const APP_ICON_RESOURCE: &[u16] = &[65, 80, 80, 73, 67, 79, 78, 0];

const WINDOW_CLASS: &[u16] = &[
    79, 109, 110, 105, 82, 101, 112, 101, 114, 101, 81, 117, 105, 99, 107, 83, 101, 97, 114, 99,
    104, 0,
];
const AUX_CLASS: &[u16] = &[
    79, 109, 110, 105, 82, 101, 112, 101, 114, 101, 65, 117, 120, 0,
];
const SETTINGS_CLASS: &[u16] = &[
    79, 109, 110, 105, 82, 101, 112, 101, 114, 101, 83, 101, 116, 116, 105, 110, 103, 115, 0,
];
const WELCOME_CLASS: &[u16] = &[
    79, 109, 110, 105, 82, 101, 112, 101, 114, 101, 87, 101, 108, 99, 111, 109, 101, 0,
];
const FULL_SEARCH_CLASS: &[u16] = &[
    79, 109, 110, 105, 82, 101, 112, 101, 114, 101, 70, 117, 108, 108, 83, 101, 97, 114, 99, 104, 0,
];
const APP_ACTION_PANEL_STATUS: u32 = Win::WM_APP + 25;
const HOTKEY_ID: i32 = 1;
const SEARCH_TIMER: usize = 2;
const ANIMATION_TIMER: usize = 3;
const DUPLICATE_TIMER: usize = 4;
const FULL_SEARCH_TIMER: usize = 5;
const INSPECTOR_PREVIEW_TIMER: usize = 6;
const APP_EVENT: u32 = Win::WM_APP + 1;
const APP_FULL_SEARCH_DATA: u32 = Win::WM_APP + 23;
const APP_FULL_SEARCH_STATUS: u32 = Win::WM_APP + 24;
const APP_FULL_SEARCH_SOURCES: u32 = Win::WM_APP + 26;
const APP_FULL_SEARCH_SMART_RUN: u32 = Win::WM_APP + 27;
const APP_AUX_SMART_COMMAND: u32 = Win::WM_APP + 28;
const APP_AUX_SCHEDULE_COMMAND: u32 = Win::WM_APP + 32;
const APP_FULL_SEARCH_TERMINAL_PREFERENCE_APPLIED: u32 = Win::WM_APP + 30;
const APP_FULL_SEARCH_TERMINAL_COMMAND_APPLIED: u32 = Win::WM_APP + 31;
const APP_ACTION_PANEL_NAVIGATION: u32 = Win::WM_APP + 33;
const APP_FULL_SEARCH_QUICKLOOK: u32 = Win::WM_APP + 34;
const APP_FULL_SEARCH_VIEW_MODE: u32 = Win::WM_APP + 35;
const APP_FULL_SEARCH_BUFFER_COLLECTIONS: u32 = Win::WM_APP + 42;
const APP_FULL_SEARCH_BUFFER_ADD: u32 = Win::WM_APP + 43;
const APP_FULL_SEARCH_APPEARANCE_APPLIED: u32 = Win::WM_APP + 47;
const APP_INSPECTOR_NOTES: u32 = Win::WM_APP + 50;
const SMOKE_ENV: &str = "PS_GUI_NATIVE_SMOKE";
const SMOKE_SETTINGS_ENV: &str = "PS_GUI_NATIVE_SMOKE_SETTINGS";
const FULL_SEARCH_METADATA_QUEUE_CAPACITY: usize = 4;
const INSPECTOR_PREVIEW_QUEUE_CAPACITY: usize = 2;
const GALLERY_THUMBNAIL_SIDE: i32 = 128;
const APP_AUX_DATA: u32 = Win::WM_APP + 2;
const APP_AUX_TOGGLE: u32 = Win::WM_APP + 3;
const APP_AUX_CLOSED: u32 = Win::WM_APP + 9;
const APP_FILTER_TAB: u32 = Win::WM_APP + 4;
const APP_DUPLICATE_CAN_TOGGLE: u32 = Win::WM_APP + 10;
const APP_TRAY_ICON: u32 = Win::WM_APP + 11;
const APP_SETTINGS_DATA: u32 = Win::WM_APP + 12;
const APP_SETTINGS_REFRESH: u32 = Win::WM_APP + 13;
const TRAY_ID: u32 = 1;
const TRAY_SHOW_HIDE: usize = 9001;
const TRAY_SETTINGS: usize = 9003;
const TRAY_QUIT: usize = 9002;
const TRAY_INDEX_CONTROL: usize = 9004;
const TRAY_FULL_SEARCH: usize = 9005;
const TRAY_SEARCH: usize = 9006;
const EDIT_ID: isize = 100;
const LIST_ID: isize = 101;
const FULL_SEARCH_EDIT_ID: isize = 400;
const FULL_SEARCH_LIST_ID: isize = 401;
const FULL_SEARCH_STATUS_ID: isize = 402;
const FULL_SEARCH_KIND_ID: isize = 403;
const FULL_SEARCH_SORT_ID: isize = 404;
const FULL_SEARCH_TAB_ID: isize = 405;
const FULL_SEARCH_TIME_ID: isize = 406;
const FULL_SEARCH_SIZE_ID: isize = 407;
const FULL_SEARCH_SOURCE_ID: isize = 408;
const FULL_SEARCH_EXTENSION_EDIT_ID: isize = 409;
const FULL_SEARCH_RELATION_ID: isize = 410;
const FULL_SEARCH_CONTENT_SOURCE_ID: isize = 411;
const FULL_SEARCH_CUSTOM_START_ID: isize = 412;
const FULL_SEARCH_CUSTOM_END_ID: isize = 413;
const FULL_SEARCH_BACK_ID: isize = 414;
const FULL_SEARCH_FORWARD_ID: isize = 415;
const FULL_SEARCH_PIN_ID: isize = 416;
const FULL_SEARCH_VIEW_ID: isize = 417;
const FULL_SEARCH_DETAILS_LIST_ID: isize = 418;
const FULL_SEARCH_GALLERY_LIST_ID: isize = 419;
const FULL_SEARCH_TIMELINE_LIST_ID: isize = 420;
const FULL_SEARCH_BUFFER_ID: isize = 421;
const FULL_SEARCH_INSPECTOR_ID: usize = 422;
const FULL_SEARCH_SCOPE_ID: isize = 423;
const FULL_SEARCH_SCOPE_PIN_ID: isize = 424;
const INSPECTOR_TAB_ID: isize = 510;
const INSPECTOR_PREVIEW_ID: isize = 511;
const INSPECTOR_LIST_ID: isize = 512;
const INSPECTOR_IMAGE_ID: isize = 513;
const INSPECTOR_NOTE_TITLE_ID: isize = 514;
const INSPECTOR_NOTE_BODY_ID: isize = 515;
const INSPECTOR_NOTE_SAVE_ID: isize = 516;
const INSPECTOR_NOTE_DELETE_ID: isize = 517;
const INSPECTOR_NOTE_STATUS_ID: isize = 518;
const INSPECTOR_FAVORITE_ID: isize = 519;
const INSPECTOR_TAG_EDIT_ID: isize = 520;
const INSPECTOR_TAG_ADD_ID: isize = 521;
const INSPECTOR_TAG_REMOVE_ID: isize = 522;
const INSPECTOR_TAG_LIST_ID: isize = 523;
const QUICKLOOK_TITLE_ID: isize = 620;
const QUICKLOOK_IMAGE_ID: isize = 621;
const QUICKLOOK_PREVIEW_ID: isize = 622;
const QUICKLOOK_WIDTH_DP: i32 = 620;
const QUICKLOOK_HEIGHT_DP: i32 = 460;
const QUICKLOOK_IMAGE_DP: i32 = 360;
const QUICKLOOK_TEXT_MAX_CHARS: usize = 4096;
const QUICKLOOK_SCENE_ROWS_MAX: usize = 6;
const QUICKLOOK_PREVIEW_PATH_MAX_BYTES: usize = 4096;
const SS_RIGHT_STYLE: u32 = 0x0000_0002;
const STATIC_BITMAP_STYLE: u32 = 0x0000_0080;
const STATIC_CENTER_IMAGE_STYLE: u32 = 0x0000_0200;
const STM_SETIMAGE: u32 = 0x0000_0172;
const IMAGE_BITMAP: usize = 0;
const ACTION_PANEL_TITLE_ID: isize = 500;
const ACTION_PANEL_EDIT_ID: isize = 501;
const ACTION_PANEL_LIST_ID: isize = 502;
const AUX_TITLE_EDIT_ID: isize = 600;
const AUX_QUERY_EDIT_ID: isize = 601;
const AUX_SMART_SAVE_ID: usize = 602;
const AUX_SMART_RUN_ID: usize = 603;
const AUX_SMART_DELETE_ID: usize = 604;
const AUX_BUILDER_EXPR_EDIT_ID: isize = 605;
const AUX_BUILDER_FIELD_ID: isize = 606;
const AUX_BUILDER_OPERATOR_ID: isize = 607;
const AUX_BUILDER_VALUE_ID: isize = 608;
const AUX_BUILDER_ADD_ID: usize = 609;
const AUX_CLOSE_ID: usize = 610;
const AUX_SCHEDULE_TITLE_LABEL_ID: isize = 611;
const AUX_SCHEDULE_START_LABEL_ID: isize = 612;
const AUX_SCHEDULE_END_LABEL_ID: isize = 613;
const AUX_SCHEDULE_NOTE_LABEL_ID: isize = 614;
const AUX_SCHEDULE_TITLE_EDIT_ID: isize = 615;
const AUX_SCHEDULE_START_EDIT_ID: isize = 616;
const AUX_SCHEDULE_END_EDIT_ID: isize = 617;
const AUX_SCHEDULE_NOTE_EDIT_ID: isize = 618;
const AUX_SCHEDULE_ADD_ID: usize = 619;
const AUX_SCHEDULE_DELETE_ID: usize = 620;
const SCHEDULE_ROW_MAX_CHARS: usize = 160;
const AUX_WIDTH_DP: i32 = 360;
const AUX_HEIGHT_DP: i32 = 640;
const AUX_HEADER_DP: i32 = 42;
const AUX_CLOSE_WIDTH_DP: i32 = 64;
const AUX_CLOSE_HEIGHT_DP: i32 = 30;
const TOP_K: usize = 200;
const MAX_VISIBLE_ROWS: usize = 7;
const EXPANDED_DUPLICATE_ROWS: usize = 2;
const BASE_DPI: i32 = 96;
const DEBOUNCE: Duration = Duration::from_millis(70);
const INSPECTOR_PREVIEW_DEBOUNCE: Duration = Duration::from_millis(100);
const HEIGHT_ANIMATION: Duration = Duration::from_millis(120);
const MENU_OPEN: usize = 1001;
const MENU_REVEAL: usize = 1002;
const MENU_NATIVE: usize = 1003;
const MENU_TERMINAL: usize = 1004;
const MENU_SAVE_SEARCH: usize = 1005;
const MENU_BUFFER_TOGGLE: usize = 1006;
const MENU_BUFFER_OPEN: usize = 1007;
const MENU_BUFFER_REVEAL: usize = 1008;
const MENU_BUFFER_COPY: usize = 1009;
const MENU_BUFFER_CLEAR: usize = 1010;
const MENU_BUFFER_EXPORT: usize = 1011;
const MENU_BUFFER_COPY_NAMES: usize = 1012;
const MENU_BUFFER_ADD_COLLECTION: usize = 1013;
const MENU_BUFFER_COLLECTION_FIRST: usize = 10200;
const MENU_BUFFER_COLLECTION_MAX: usize = 1000;

type FileBuffer = Arc<Mutex<Vec<SearchHit>>>;
const MENU_LOAD_SEARCH_FIRST: usize = 1100;
const SETTINGS_ROOTS_LIST: i32 = 200;
const SETTINGS_EXCLUDES_LIST: i32 = 201;
const SETTINGS_ROOT_EDIT: i32 = 202;
const SETTINGS_EXCLUDE_EDIT: i32 = 203;
const SETTINGS_ROOT_TOGGLE: i32 = 204;
const SETTINGS_ROOT_RECONCILE: i32 = 205;
const SETTINGS_ROOT_RESCAN: i32 = 206;
const SETTINGS_ROOT_REMOVE: i32 = 207;
const SETTINGS_ROOT_BROWSE: i32 = 208;
const SETTINGS_ROOT_ADD: i32 = 209;
const SETTINGS_EXCLUDE_ADD: i32 = 210;
const SETTINGS_EXCLUDE_REMOVE: i32 = 211;
const VK_T: u16 = 0x54;
const VK_B: u16 = 0x42;
const VK_W: u16 = 0x57;
const VK_S: u16 = 0x53;
const VK_L: u16 = 0x4C;
const SETTINGS_HOTKEY_CAPTURE: i32 = 213;
const SETTINGS_HOTKEY_RESET: i32 = 214;
const SETTINGS_DUPLICATE_COMBO: i32 = 215;
const SETTINGS_FUZZY_CHECK: i32 = 216;
const SETTINGS_SEMANTIC_CHECK: i32 = 217;
const SETTINGS_TERMINAL_COMBO: i32 = 218;
const SETTINGS_INDEX_CONTROL: i32 = 219;
const SETTINGS_GENERAL_LABEL: i32 = 220;
const SETTINGS_STARTUP_CHECK: i32 = 221;
const SETTINGS_QUERY_COMBO: i32 = 222;
const SETTINGS_OPEN_COMBO: i32 = 223;
const SETTINGS_PRIVACY_LABEL: i32 = 224;
const SETTINGS_CLEAR_NOTES: i32 = 225;
const SETTINGS_CLEAR_BOOKMARKS: i32 = 226;
const SETTINGS_CLEAR_PREVIEW_CACHE: i32 = 227;
const SETTINGS_APPEARANCE_LABEL: i32 = 228;
const SETTINGS_APPEARANCE_COMBO: i32 = 229;
const SETTINGS_DENSITY_COMBO: i32 = 230;
const SETTINGS_REDUCED_MOTION_CHECK: i32 = 231;
const SETTINGS_PERFORMANCE_LABEL: i32 = 232;
const SETTINGS_INDEX_MODE_COMBO: i32 = 233;
const SETTINGS_DIAGNOSTICS_LABEL: i32 = 234;
const SETTINGS_DIAGNOSTICS_LIST: i32 = 235;
const SETTINGS_DIAGNOSTICS_REBUILD: i32 = 236;
const SETTINGS_DIAGNOSTICS_EXPORT: i32 = 237;
const SETTINGS_TERMINAL_EDIT: i32 = 238;
const SETTINGS_TERMINAL_TEST: i32 = 239;
const SETTINGS_HIDDEN_CHECK: i32 = 240;
const SETTINGS_SCOPE_COMBO: i32 = 241;
const SETTINGS_DUPLICATE_BADGE_CHECK: i32 = 242;
const SETTINGS_DUPLICATE_EDIT: i32 = 243;
const SETTINGS_DIAGNOSTICS_OPEN_LOG: i32 = 244;
const SETTINGS_LANGUAGE_LABEL: i32 = 245;
const SETTINGS_LANGUAGE_COMBO: i32 = 246;
const SETTINGS_HISTORY_CHECK: i32 = 247;
const SETTINGS_HISTORY_RETENTION_COMBO: i32 = 248;
const SETTINGS_CLEAR_HISTORY: i32 = 249;
const SETTINGS_NATIVE_CONTEXT_CHECK: i32 = 250;
const SETTINGS_MACRO_LIST: i32 = 251;
const SETTINGS_MACRO_NAME_EDIT: i32 = 252;
const SETTINGS_MACRO_EXPANSION_EDIT: i32 = 253;
const SETTINGS_MACRO_ADD: i32 = 254;
const SETTINGS_MACRO_REMOVE: i32 = 255;
const INDEX_MODES: [IndexMode; 3] = [IndexMode::Auto, IndexMode::Quiet, IndexMode::Fast];
const APP_HOTKEY_APPLIED: u32 = Win::WM_APP + 14;
const APP_DUPLICATE_HOVER_APPLIED: u32 = Win::WM_APP + 15;
const APP_NATIVE_CONTEXT_MENU_APPLIED: u32 = Win::WM_APP + 49;
const APP_TERMINAL_PREFERENCE_APPLIED: u32 = Win::WM_APP + 19;
const APP_WELCOME_FINISHED: u32 = Win::WM_APP + 16;
const APP_WELCOME_DATA: u32 = Win::WM_APP + 17;
const APP_SEARCH_OPTIONS_APPLIED: u32 = Win::WM_APP + 18;
const APP_QUERY_BEHAVIOR_APPLIED: u32 = Win::WM_APP + 20;
const APP_DEFAULT_OPEN_APPLIED: u32 = Win::WM_APP + 21;
const APP_APPEARANCE_APPLIED: u32 = Win::WM_APP + 22;
const APP_TERMINAL_COMMAND_APPLIED: u32 = Win::WM_APP + 29;
const APP_SEARCH_SCOPE_APPLIED: u32 = Win::WM_APP + 34;
const APP_DUPLICATE_BADGE_APPLIED: u32 = Win::WM_APP + 35;
const APP_SMOKE_SEARCH: u32 = Win::WM_APP + 36;
const APP_SMOKE_QUIT: u32 = Win::WM_APP + 37;
const APP_SMOKE_SHELL: u32 = Win::WM_APP + 38;
const APP_SMOKE_AUX_OPEN: u32 = Win::WM_APP + 39;
const APP_SMOKE_HOTKEY: u32 = Win::WM_APP + 40;
const APP_SMOKE_AUX_CLICK: u32 = Win::WM_APP + 41;
const APP_SMOKE_BUFFER: u32 = Win::WM_APP + 44;
const APP_SMOKE_INSPECTOR: u32 = Win::WM_APP + 48;
const APP_SMOKE_CURSOR: u32 = Win::WM_APP + 52;
const APP_SMOKE_CONTEXT: u32 = Win::WM_APP + 53;
const APP_SMOKE_SETTINGS: u32 = Win::WM_APP + 54;
const APP_SMOKE_HOTKEY_TRANSACTION: u32 = Win::WM_APP + 55;
const APP_QUERY_HISTORY_APPLIED: u32 = Win::WM_APP + 45;
const APP_QUERY_HISTORY_CLEARED: u32 = Win::WM_APP + 46;
const APP_QUERY_MACROS_APPLIED: u32 = Win::WM_APP + 51;
const SMOKE_BACKEND_QUERY: &str = "7f31c9";
const CUSTOM_DUPLICATE_HOVER_INDEX: usize = 5;
const WELCOME_ROOTS_LIST: i32 = 300;
const WELCOME_START: i32 = 301;
const WELCOME_SKIP: i32 = 302;
const WELCOME_ROOT_LABELS: [&str; 5] = ["文档", "桌面", "下载", "图片", "视频"];
const WELCOME_ROOTS_MAX: usize = 5;
const WELCOME_READY_STATUS: &str =
    "文件名搜索已可用\r\n正在后台加入文档内容…\r\n图片和视频理解稍后逐步完善";
const FONT_TITLE_DP: i32 = 22;
const FONT_INPUT_DP: i32 = 20;
const DIAGNOSTICS_MAX_CAPABILITIES: usize = 64;
const DIAGNOSTICS_MAX_TEXT: usize = 256;
const FONT_BODY_DP: i32 = 18;
const FONT_SMALL_DP: i32 = 16;
const FULL_SEARCH_WIDTH_DP: i32 = 1180;
const FULL_SEARCH_HEIGHT_DP: i32 = 760;
const FULL_SEARCH_MIN_WIDTH_DP: i32 = 960;
const FULL_SEARCH_MIN_HEIGHT_DP: i32 = 640;
const FULL_SEARCH_QUERY_MAX_CHARS: usize = 4096;
const FULL_SEARCH_ROW_TEXT_MAX_CHARS: usize = 512;
const FULL_SEARCH_DETAIL_TEXT_MAX_CHARS: usize = 256;
const FULL_SEARCH_MAX_SESSIONS: usize = 8;
const FULL_SEARCH_TAB_LABEL_MAX_CHARS: usize = 32;
const FULL_SEARCH_SOURCE_LABEL_MAX_CHARS: usize = 96;
const FULL_SEARCH_EXTENSION_INPUT_MAX_CHARS: usize = 135;
const FULL_SEARCH_EXTENSION_MAX: usize = 8;
const FULL_SEARCH_EXTENSION_VALUE_MAX_CHARS: usize = 16;
const FULL_SEARCH_SAVED_MAX: usize = 16;
const FULL_SEARCH_SAVED_NAME_MAX_CHARS: usize = 64;
const FULL_SEARCH_SAVED_FILE_MAX_BYTES: u64 = 128 * 1024;
const QUERY_HISTORY_MAX: usize = 128;
const QUERY_HISTORY_ENTRY_MAX_CHARS: usize = 256;
const QUERY_HISTORY_FILE_MAX_BYTES: u64 = 64 * 1024;
const QUERY_HISTORY_DAY_MS: u64 = 24 * 60 * 60 * 1000;
const OPEN_HISTORY_MAX: usize = 96;
const OPEN_HISTORY_FILE_MAX_BYTES: u64 = 64 * 1024;
const FULL_SEARCH_HISTORY_MAX: usize = 64;
const FULL_SEARCH_SESSIONS_FILE_MAX_BYTES: u64 = 128 * 1024;
const FULL_SEARCH_KIND_LABELS: [&str; 6] = ["全部类型", "文件", "笔记", "书签", "集合", "日程"];
const FULL_SEARCH_TIME_LABELS: [&str; 6] = ["全部时间", "今天", "本周", "本月", "今年", "自定义"];
const FULL_SEARCH_SIZE_LABELS: [&str; 5] =
    ["全部大小", "<1 MB", "1–100 MB", "100 MB–1 GB", ">1 GB"];
const FULL_SEARCH_RELATION_LABELS: [&str; 4] = ["全部关系", "有重复", "有笔记", "收藏"];
const FULL_SEARCH_CONTENT_SOURCE_LABELS: [&str; 5] = ["全部内容", "OCR", "ASR", "图像语义", "笔记"];
const FULL_SEARCH_KIND_VALUES: [Option<&str>; 6] = [
    None,
    Some("file"),
    Some("note"),
    Some("bookmark"),
    Some("collection"),
    Some("schedule"),
];
const FULL_SEARCH_SORT_LABELS: [&str; 5] = ["相关度", "修改时间", "创建时间", "名称", "大小"];
const FULL_SEARCH_VIEW_LABELS: [&str; 4] = ["列表视图", "详情视图", "图库视图", "时间轴视图"];
const ACTION_PANEL_WIDTH_DP: i32 = 380;
const ACTION_PANEL_HEIGHT_DP: i32 = 520;
const ACTION_PANEL_MAX_ACTIONS: usize = 22;
const ACTION_PANEL_FILTER_MAX_CHARS: usize = 128;
const ACTION_PANEL_CLIPBOARD_MAX_CHARS: usize = 4096;
const FULL_SEARCH_TIME_NEIGHBOR_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
const INSPECTOR_WIDTH_DP: i32 = 520;
const INSPECTOR_HEIGHT_DP: i32 = 680;
const INSPECTOR_ROW_MAX: usize = 128;
const INSPECTOR_ROW_TEXT_MAX_CHARS: usize = 256;
const INSPECTOR_TEXT_MAX_CHARS: usize = 8192;
const INSPECTOR_PREVIEW_IMAGE_DP: i32 = 160;
const INSPECTOR_PREVIEW_PATH_MAX_BYTES: usize = 4096;
const INSPECTOR_NOTE_TITLE_MAX_CHARS: usize = 256;
const INSPECTOR_NOTE_BODY_MAX_CHARS: usize = 65_536;
const FILE_BUFFER_MAX_ITEMS: usize = 8;
const FILE_BUFFER_CLIPBOARD_MAX_CHARS: usize = 8192;
const SMART_FILTER_MAX_DEPTH: usize = MAX_SEARCH_FILTER_EXPR_NODES;
const SMART_FILTER_MAX_CONDITIONS: usize = 16;
const FILTER_CHIP_MAX: usize = 8;
const FILTER_CHIP_PER_ROW: usize = 4;
const FILTER_CHIP_WIDTH_DP: i32 = 118;
const FILTER_CHIP_HEIGHT_DP: i32 = 26;
const _: () = {
    assert!(FONT_TITLE_DP > FONT_INPUT_DP);
    assert!(FONT_INPUT_DP > FONT_BODY_DP);
    assert!(FONT_BODY_DP > FONT_SMALL_DP);
};

const COLOR_BACKGROUND: COLORREF = 0x00F7F7F7;
const COLOR_FIELD: COLORREF = 0x00FFFFFF;
const COLOR_TEXT: COLORREF = 0x001F1F1F;
const COLOR_MUTED: COLORREF = 0x00666666;
const COLOR_ACCENT: COLORREF = 0x00D15C1E;
const COLOR_TAB_ACTIVE: COLORREF = 0x00E7E7E7;
const SUGGESTION_ROW_HEIGHT_DP: i32 = 34;

#[derive(Clone, Copy)]
struct UiTarget(HWND);
unsafe impl Send for UiTarget {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Metrics {
    window_width: i32,
    box_height: i32,
    tab_height: i32,
    row_height: i32,
    footer_height: i32,
    status_height: i32,
    edge: i32,
    edit_left: i32,
    edit_right: i32,
    edit_top: i32,
    edit_height: i32,
}

impl Metrics {
    fn for_dpi_density(dpi: i32, density: UiDensity) -> Self {
        let edge = scaled(8, dpi);
        let compact = density == UiDensity::Compact;
        let box_height = scaled(if compact { 48 } else { 56 }, dpi);
        Self {
            window_width: scaled(740, dpi),
            box_height,
            tab_height: scaled(30, dpi),
            row_height: scaled(if compact { 54 } else { 62 }, dpi),
            footer_height: scaled(if compact { 38 } else { 44 }, dpi),
            status_height: scaled(if compact { 28 } else { 32 }, dpi),
            edge,
            edit_left: edge + scaled(52, dpi),
            edit_right: edge + scaled(12, dpi),
            edit_top: edge,
            edit_height: box_height - edge * 2,
        }
    }
}

const AUX_LABELS: [&str; 5] = ["日程", "收藏", "来源", "Builder", "筛选"];
const AUX_WIDTHS_DP: [i32; 5] = [64, 64, 64, 92, 64];
const COLOR_ROW_HOVER: COLORREF = 0x00F2F2F2;
const COLOR_SOFT_FILL: COLORREF = 0x00ECECEC;
const COLOR_SEPARATOR: COLORREF = 0x00E4E4E4;
const COLOR_FIELD_BORDER: COLORREF = 0x00D8D8D8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Palette {
    background: COLORREF,
    field: COLORREF,
    text: COLORREF,
    muted: COLORREF,
    accent: COLORREF,
    tab_active: COLORREF,
    row_hover: COLORREF,
    soft_fill: COLORREF,
    separator: COLORREF,
    field_border: COLORREF,
}

const LIGHT_PALETTE: Palette = Palette {
    background: COLOR_BACKGROUND,
    field: COLOR_FIELD,
    text: COLOR_TEXT,
    muted: COLOR_MUTED,
    accent: COLOR_ACCENT,
    tab_active: COLOR_TAB_ACTIVE,
    row_hover: COLOR_ROW_HOVER,
    soft_fill: COLOR_SOFT_FILL,
    separator: COLOR_SEPARATOR,
    field_border: COLOR_FIELD_BORDER,
};

const DARK_PALETTE: Palette = Palette {
    background: 0x00202020,
    field: 0x002D2D2D,
    text: 0x00F2F2F2,
    muted: 0x00A8A8A8,
    accent: 0x00F2934B,
    tab_active: 0x004A4A4A,
    row_hover: 0x003A3A3A,
    soft_fill: 0x00383838,
    separator: 0x00525252,
    field_border: 0x005F5F5F,
};

impl Palette {
    fn resolve(mode: AppearanceMode, system_dark: bool) -> Self {
        match mode {
            AppearanceMode::System if system_dark => DARK_PALETTE,
            AppearanceMode::Dark => DARK_PALETTE,
            _ => LIGHT_PALETTE,
        }
    }
}

fn system_prefers_dark() -> bool {
    let subkey = wide_utf16("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let value_name = wide_utf16("AppsUseLightTheme");
    let mut key: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut key) } != 0 {
        return false;
    }
    let mut data = 0_u32;
    let mut data_size = u32::try_from(std::mem::size_of::<u32>()).unwrap_or(4);
    let mut value_type = 0_u32;
    let result = unsafe {
        RegQueryValueExW(
            key,
            value_name.as_ptr(),
            std::ptr::null_mut(),
            &mut value_type,
            std::ptr::addr_of_mut!(data).cast(),
            &mut data_size,
        )
    };
    unsafe { RegCloseKey(key) };
    result == 0
        && value_type == REG_DWORD
        && data_size as usize == std::mem::size_of::<u32>()
        && data == 0
}

unsafe fn replace_full_search_field_brush(state: &mut FullSearchState, palette: Palette) -> bool {
    let brush = unsafe { CreateSolidBrush(palette.field) };
    if brush.is_null() {
        return false;
    }
    unsafe { DeleteObject(state.field_brush) };
    state.palette = palette;
    state.field_brush = brush;
    true
}

fn scaled(value: i32, dpi: i32) -> i32 {
    let product = i64::from(value) * i64::from(dpi.max(BASE_DPI));
    ((product + i64::from(BASE_DPI) / 2) / i64::from(BASE_DPI)) as i32
}

fn field_rect(metrics: Metrics) -> RECT {
    RECT {
        left: metrics.edge,
        top: metrics.edge,
        right: metrics.window_width - metrics.edge,
        bottom: metrics.edge + metrics.box_height,
    }
}

fn filter_chip_band_height_for_chips(chips: &[FilterChip], dpi: i32) -> i32 {
    let rows = chips.len().div_ceil(FILTER_CHIP_PER_ROW);
    let rows = i32::try_from(rows).unwrap_or(0);
    if rows == 0 {
        return 0;
    }
    let height = scaled(FILTER_CHIP_HEIGHT_DP, dpi);
    let gap = scaled(6, dpi);
    rows * height + (rows - 1) * gap + scaled(4, dpi)
}

fn filter_chip_band_height(query: &str, dpi: i32) -> i32 {
    filter_chip_band_height_for_chips(&parse_filter_chips(query), dpi)
}

fn filter_chip_rects_for_chips(
    chips: &[FilterChip],
    metrics: Metrics,
    dpi: i32,
    suggestion_band: i32,
) -> [Option<RECT>; FILTER_CHIP_MAX] {
    let mut rects = [None; FILTER_CHIP_MAX];
    for (index, slot) in rects.iter_mut().enumerate() {
        if chips.len() <= index {
            break;
        }
        let row = index / FILTER_CHIP_PER_ROW;
        let column = index % FILTER_CHIP_PER_ROW;
        let width = scaled(FILTER_CHIP_WIDTH_DP, dpi);
        let height = scaled(FILTER_CHIP_HEIGHT_DP, dpi);
        let column = i32::try_from(column).unwrap_or(0);
        let row = i32::try_from(row).unwrap_or(0);
        let left = metrics.edge + column * (width + scaled(6, dpi));
        let top = metrics.edge
            + metrics.box_height
            + suggestion_band
            + scaled(4, dpi)
            + row * (height + scaled(6, dpi));
        *slot = Some(RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        });
    }
    rects
}

fn filter_chip_rects(
    metrics: Metrics,
    dpi: i32,
    query: &str,
    suggestion_band: i32,
) -> [Option<RECT>; FILTER_CHIP_MAX] {
    filter_chip_rects_for_chips(&parse_filter_chips(query), metrics, dpi, suggestion_band)
}

fn tabs_rect(metrics: Metrics, dpi: i32, chip_band: i32) -> RECT {
    let top = metrics.edge + metrics.box_height + scaled(4, dpi) + chip_band;
    RECT {
        left: 0,
        top,
        right: metrics.window_width,
        bottom: top + metrics.tab_height,
    }
}

fn tab_rects(metrics: Metrics, dpi: i32, chip_band: i32) -> [RECT; 5] {
    let band = tabs_rect(metrics, dpi, chip_band);
    let gap = scaled(6, dpi);
    let width = (band.right - band.left - metrics.edge * 2 - gap * 4) / 5;
    let mut rects = [RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    }; 5];
    for (index, rect) in rects.iter_mut().enumerate() {
        let left = band.left + metrics.edge + index as i32 * (width + gap);
        *rect = RECT {
            left,
            top: band.top + scaled(3, dpi),
            right: left + width,
            bottom: band.bottom - scaled(3, dpi),
        };
    }
    rects
}

fn footer_rect(metrics: Metrics, client_bottom: i32) -> RECT {
    RECT {
        left: 0,
        top: client_bottom - metrics.footer_height,
        right: metrics.window_width,
        bottom: client_bottom,
    }
}

fn row_rect(state: &AppState, client: RECT, visible_index: usize) -> RECT {
    let metrics = state.metrics;
    let top = visible_row_top(state, visible_index);
    RECT {
        left: metrics.edge,
        top,
        right: client.right - metrics.edge,
        bottom: top + metrics.row_height,
    }
}

fn expanded_duplicate_rows(hit: &SearchHit, expanded: bool) -> usize {
    if expanded && hit.duplicates > 0 {
        hit.duplicate_sample.len().min(EXPANDED_DUPLICATE_ROWS)
    } else {
        0
    }
}

fn duplicate_badge_visible(settings_enabled: bool, duplicates: usize) -> bool {
    duplicates > 0 && settings_enabled
}

fn visible_row_extent(state: &AppState, visible_index: usize) -> i32 {
    let absolute = state.state.scroll + visible_index;
    let expanded = state
        .state
        .hits
        .get(absolute)
        .is_some_and(|hit| state.state.expanded_duplicate == Some(hit.object_id));
    let duplicate_height = state
        .state
        .hits
        .get(absolute)
        .map(|hit| expanded_duplicate_rows(hit, expanded) as i32)
        .unwrap_or(0)
        * scaled(36, state.dpi);
    state.metrics.row_height + duplicate_height
}

fn visible_row_top(state: &AppState, visible_index: usize) -> i32 {
    let chip_band = filter_chip_band_height(&state.state.query, state.dpi)
        + suggestions_band_height(state, state.dpi);
    let tabs_bottom = tabs_rect(state.metrics, state.dpi, chip_band).bottom;
    (0..visible_index)
        .map(|index| visible_row_extent(state, index))
        .sum::<i32>()
        .saturating_add(tabs_bottom)
}

fn aux_button_rects(state: &AppState, client: RECT) -> [RECT; 5] {
    let footer = footer_rect(state.metrics, client.bottom);
    let gap = scaled(4, state.dpi);
    let inset = scaled(4, state.dpi);
    let mut right = client.right - state.metrics.edge;
    let mut rects = [RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    }; 5];
    for index in (0..5).rev() {
        let width = scaled(AUX_WIDTHS_DP[index], state.dpi);
        rects[index] = RECT {
            left: right - width,
            top: footer.top + inset,
            right,
            bottom: footer.bottom - inset,
        };
        right = rects[index].left - gap;
    }
    rects
}

fn tab_at(state: &AppState, _client: RECT, point: POINT) -> Option<usize> {
    let chip_band = filter_chip_band_height(&state.state.query, state.dpi)
        + suggestions_band_height(state, state.dpi);
    tab_rects(state.metrics, state.dpi, chip_band)
        .iter()
        .position(|rect| {
            point.x >= rect.left
                && point.x < rect.right
                && point.y >= rect.top
                && point.y < rect.bottom
        })
}

fn suggestions_band_height(state: &AppState, dpi: i32) -> i32 {
    if state.query_suggestions.is_empty() {
        return 0;
    }
    let rows = i32::try_from(state.query_suggestions.len()).unwrap_or(0);
    scaled(4, dpi) + rows * scaled(SUGGESTION_ROW_HEIGHT_DP, dpi) + scaled(4, dpi)
}

fn suggestions_rect(state: &AppState, client: RECT) -> RECT {
    let field = field_rect(state.metrics);
    let height = suggestions_band_height(state, state.dpi);
    RECT {
        left: field.left,
        top: field.bottom + scaled(4, state.dpi),
        right: field.right,
        bottom: (field.bottom + scaled(4, state.dpi) + height).min(client.bottom),
    }
}

fn suggestion_rects(state: &AppState, client: RECT) -> Vec<RECT> {
    let band = suggestions_rect(state, client);
    let row_height = scaled(SUGGESTION_ROW_HEIGHT_DP, state.dpi);
    state
        .query_suggestions
        .iter()
        .enumerate()
        .map(|(index, _)| RECT {
            left: band.left + scaled(2, state.dpi),
            top: band.top + scaled(4, state.dpi) + index as i32 * row_height,
            right: band.right - scaled(2, state.dpi),
            bottom: band.top + scaled(4, state.dpi) + (index as i32 + 1) * row_height,
        })
        .collect()
}

fn suggestion_at(state: &AppState, client: RECT, point: POINT) -> Option<usize> {
    suggestion_rects(state, client)
        .into_iter()
        .position(|rect| {
            point.x >= rect.left
                && point.x < rect.right
                && point.y >= rect.top
                && point.y < rect.bottom
        })
}

fn filter_chip_at(state: &AppState, point: POINT) -> Option<(usize, bool)> {
    let rects = filter_chip_rects(
        state.metrics,
        state.dpi,
        &state.state.query,
        suggestions_band_height(state, state.dpi),
    );
    let close_width = scaled(18, state.dpi);
    rects
        .iter()
        .position(|rect| {
            rect.is_some_and(|rect| {
                point.x >= rect.left
                    && point.x < rect.right
                    && point.y >= rect.top
                    && point.y < rect.bottom
            })
        })
        .map(|index| {
            let rect = rects[index].unwrap_or_default();
            (index, point.x >= rect.right - close_width)
        })
}

fn filter_chip_utf16_span(query: &str, index: usize) -> Option<(i32, i32)> {
    let chips = parse_filter_chips(query);
    let chip = chips.get(index)?;
    let start = query
        .get(..chip.byte_start)?
        .chars()
        .map(char::len_utf16)
        .sum::<usize>();
    let length = query
        .get(chip.byte_start..chip.byte_end)?
        .chars()
        .map(char::len_utf16)
        .sum::<usize>();
    Some((
        start.try_into().unwrap_or(0),
        start.checked_add(length)?.try_into().unwrap_or(0),
    ))
}

fn visible_item_at(state: &AppState, client: RECT, point: POINT) -> Option<VisibleItem> {
    let metrics = state.metrics;
    let chip_band = filter_chip_band_height(&state.state.query, state.dpi)
        + suggestions_band_height(state, state.dpi);
    let tabs = tabs_rect(metrics, state.dpi, chip_band);
    let footer_top = client.bottom - metrics.footer_height;
    if point.y < tabs.bottom
        || point.y >= footer_top
        || point.x < metrics.edge
        || point.x >= client.right - metrics.edge
    {
        return None;
    }
    let mut top = tabs.bottom;
    for visible_index in 0..MAX_VISIBLE_ROWS {
        let absolute = state.state.scroll + visible_index;
        let hit = state.state.hits.get(absolute)?;
        let duplicate_row_height = scaled(36, state.dpi);
        let main_bottom = (top + metrics.row_height).min(footer_top);
        if point.y >= top && point.y < main_bottom {
            return Some(VisibleItem::Row(absolute));
        }
        let expanded = state.state.expanded_duplicate == Some(hit.object_id);
        let rows = expanded_duplicate_rows(hit, expanded);
        top += metrics.row_height;
        for sample_index in 0..rows {
            let bottom = (top + duplicate_row_height).min(footer_top);
            if point.y >= top && point.y < bottom {
                return Some(VisibleItem::Duplicate(absolute, sample_index));
            }
            top += duplicate_row_height;
        }
        if top >= footer_top {
            break;
        }
    }
    None
}

fn footer_button_at(state: &AppState, client: RECT, point: POINT) -> Option<usize> {
    aux_button_rects(state, client).iter().position(|rect| {
        point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
    })
}

unsafe fn apply_rounded_corners(hwnd: HWND, width: i32, height: i32, dpi: i32) {
    let preference = DWMWCP_ROUND as u32;
    let applied = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            std::ptr::from_ref(&preference).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    } == 0;
    if applied {
        unsafe { SetWindowRgn(hwnd, std::ptr::null_mut(), 1) };
        return;
    }
    let radius = scaled(16, dpi).max(1);
    let region = unsafe { CreateRoundRectRgn(0, 0, width + 1, height + 1, radius, radius) };
    unsafe { SetWindowRgn(hwnd, region, 1) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FilterKind {
    #[default]
    All,
    Documents,
    Images,
    Videos,
    Audio,
}

impl FilterKind {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Documents,
        Self::Images,
        Self::Videos,
        Self::Audio,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Documents => "文档",
            Self::Images => "图片",
            Self::Videos => "视频",
            Self::Audio => "音频",
        }
    }

    fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or(Self::All)
    }

    fn filters(self) -> Vec<SearchFilter> {
        let extensions: &[&str] = match self {
            Self::All => &[],
            Self::Documents => &["pdf", "doc", "docx", "md", "txt", "rtf", "xlsx", "pptx"],
            Self::Images => &[
                "jpg", "jpeg", "png", "gif", "webp", "bmp", "heic", "tif", "tiff",
            ],
            Self::Videos => &["mp4", "mkv", "mov", "avi", "webm", "m4v", "flv"],
            Self::Audio => &["mp3", "flac", "m4a", "wav", "aac", "ogg", "opus"],
        };
        extensions
            .iter()
            .map(|e| SearchFilter::Extension((*e).to_owned()))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FilterChip {
    label: String,
    byte_start: usize,
    byte_end: usize,
    filter: Option<SearchFilter>,
}

fn parse_filter_chips(query: &str) -> Vec<FilterChip> {
    let mut chips = Vec::new();
    let mut token_start: Option<usize> = None;
    for (index, character) in query
        .char_indices()
        .chain(std::iter::once((query.len(), '\0')))
    {
        if character.is_whitespace() && token_start.is_none() {
            continue;
        }
        if character == '\0' || character.is_whitespace() {
            let start = token_start.take().unwrap_or_default();
            if let Some(chip) = parse_filter_chip(query, start, index)
                && chips.len() < FILTER_CHIP_MAX
            {
                chips.push(chip);
            }
        } else if token_start.is_none() {
            token_start = Some(index);
        }
    }
    chips
}

fn parse_filter_chip(query: &str, start: usize, end: usize) -> Option<FilterChip> {
    let token = query.get(start..end)?;
    let (key, value) = token.split_once(':')?;
    if key.is_empty() || value.is_empty() {
        return None;
    }
    let normalized_key = key.to_ascii_lowercase();
    let normalized_value = value.trim();
    if normalized_value.is_empty() {
        return None;
    }
    let (label, filter) = match normalized_key.as_str() {
        "ext" => {
            let extension = normalized_value.to_ascii_lowercase();
            let valid = !extension.is_empty()
                && extension.len() <= MAX_EXTENSION_LEN
                && !extension.contains(['/', '\\', '.'])
                && !extension
                    .chars()
                    .any(|character| character.is_control() || character.is_whitespace());
            (
                format!("扩展 {normalized_value}"),
                valid.then_some(SearchFilter::Extension(extension)),
            )
        }
        "kind" => {
            let known_kind = matches!(
                normalized_value.to_ascii_lowercase().as_str(),
                "file" | "note" | "bookmark" | "collection" | "schedule" | "setting"
            );
            if known_kind {
                (
                    format!("类型 {normalized_value}"),
                    Some(SearchFilter::Kind(normalized_value.to_ascii_lowercase())),
                )
            } else {
                let extension = normalized_value.to_ascii_lowercase();
                let valid = !extension.is_empty()
                    && extension.len() <= MAX_EXTENSION_LEN
                    && !extension.contains(['/', '\\', '.'])
                    && !extension
                        .chars()
                        .any(|character| character.is_control() || character.is_whitespace());
                (
                    format!("类型 {normalized_value}"),
                    valid.then_some(SearchFilter::Extension(extension)),
                )
            }
        }
        "path" => {
            let valid = normalized_value.len() <= MAX_PATH_LEN && !normalized_value.contains('\0');
            (
                format!("路径 {normalized_value}"),
                valid.then(|| SearchFilter::PathPrefix(normalized_value.to_owned())),
            )
        }
        "after" => {
            let filter = parse_civil_date(normalized_value)
                .and_then(civil_date_at_midnight)
                .map(SearchFilter::MTimeStart);
            (format!("始于 {normalized_value}"), filter)
        }
        "before" => {
            let filter = parse_civil_date(normalized_value)
                .and_then(civil_date_at_midnight)
                .and_then(|millis| millis.checked_add(86_399_999))
                .map(SearchFilter::MTimeEnd);
            (format!("止于 {normalized_value}"), filter)
        }
        "tag" => (format!("标签 {normalized_value}"), None),
        _ => return None,
    };
    if filter.is_none() && normalized_key != "tag" {
        return None;
    }
    Some(FilterChip {
        label,
        byte_start: start,
        byte_end: end,
        filter,
    })
}

fn remove_filter_chip_token(query: &str, index: usize) -> Option<String> {
    let chips = parse_filter_chips(query);
    let chip = chips.get(index)?;
    let mut start = chip.byte_start;
    let mut end = chip.byte_end;
    if start > 0
        && query
            .as_bytes()
            .get(start - 1)
            .is_some_and(u8::is_ascii_whitespace)
    {
        start -= 1;
    } else if query
        .as_bytes()
        .get(end)
        .is_some_and(u8::is_ascii_whitespace)
    {
        end += 1;
    }
    Some(format!("{}{}", query.get(..start)?, query.get(end..)?))
}

fn filter_chip_filters(query: &str) -> Vec<SearchFilter> {
    parse_filter_chips(query)
        .into_iter()
        .filter_map(|chip| chip.filter)
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuxKind {
    Schedule,
    Collections,
    Sources,
    Builder,
    Filters,
}

impl AuxKind {
    fn label(self) -> &'static str {
        match self {
            Self::Schedule => "日程",
            Self::Collections => "收藏",
            Self::Sources => "来源",
            Self::Builder => "+Builder",
            Self::Filters => "更多筛选",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrivacyAction {
    Notes,
    Bookmarks,
    PreviewCache,
}

impl PrivacyAction {
    fn request(self) -> Request {
        match self {
            Self::Notes => Request::ClearNotes,
            Self::Bookmarks => Request::ClearBookmarks,
            Self::PreviewCache => Request::ClearPreviewCache,
        }
    }

    fn success_message(self) -> &'static str {
        match self {
            Self::Notes => "笔记已清理",
            Self::Bookmarks => "收藏已清理",
            Self::PreviewCache => "Preview 缓存已清理",
        }
    }
}

#[derive(Debug)]
enum WorkerJob {
    Search {
        query: String,
        generation: u64,
        filters: Vec<SearchFilter>,
        options: SearchOptions,
    },
    FullSearchSearch {
        query: String,
        generation: u64,
        filters: Vec<SearchFilter>,
        filter_expr: Option<SearchFilterExpr>,
        options: SearchOptions,
    },
    FullSearchCreatedMetadata {
        generation: u64,
        paths: Vec<PathBuf>,
    },
    FullSearchGalleryPreview {
        generation: u64,
        object_id: u64,
        path: String,
    },
    InspectorPreview {
        generation: u64,
        object_id: u64,
        path: String,
    },
    InspectorNoteGet {
        generation: u64,
        object_id: u64,
        path: String,
    },
    InspectorNoteSave {
        generation: u64,
        object_id: u64,
        path: String,
        title: String,
        body: String,
    },
    InspectorNoteDelete {
        generation: u64,
        object_id: u64,
        path: String,
    },
    QuickLookPreview {
        generation: u64,
        object_id: u64,
        path: String,
    },
    QuickLookNote {
        generation: u64,
        object_id: u64,
        path: String,
    },
    FullSearchSimilar {
        generation: u64,
        root_id: u64,
        object_id: u64,
        path: String,
    },
    FullSearchTimeNeighbors {
        generation: u64,
        root_id: u64,
        object_id: u64,
        source_path: String,
        source_name: String,
    },
    Aux(AuxKind),
    AuxSmartCreate {
        title: String,
        query: String,
        builder_expr: Option<String>,
    },
    AuxSmartDelete {
        id: i64,
    },
    AuxSmartRun {
        id: i64,
    },
    AuxScheduleCreate {
        title: String,
        starts_at_ms: i64,
        ends_at_ms: Option<i64>,
        note: String,
    },
    AuxScheduleDelete {
        id: i64,
    },
    SettingsLoad,
    SettingsAddRoot(String),
    SettingsRoot(i64, bool),
    SettingsRemoveRoot(i64),
    SettingsControl(IndexAction),
    SettingsPrivacy(PrivacyAction),
    SettingsShell(ShellAction, PathBuf),
    Shell(ShellAction, PathBuf),
    FullSearchShell(ShellAction, PathBuf),
    FullSearchShellBatch(ShellAction, Vec<PathBuf>),
    FullSearchBufferCollections,
    FullSearchBufferAddToCollection {
        collection_id: i64,
        paths: Vec<String>,
    },
    InspectorMetadataGet {
        object_id: u64,
        path: String,
        request_id: u64,
    },
    InspectorFavoritePut {
        object_id: u64,
        path: String,
        favorite: bool,
        request_id: u64,
    },
    InspectorTagPut {
        object_id: u64,
        path: String,
        tag: String,
        request_id: u64,
    },
    InspectorTagDelete {
        object_id: u64,
        path: String,
        tag: String,
        request_id: u64,
    },
    Exit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ShellAction {
    Open,
    OpenWith,
    Properties,
    Reveal,
    NativeMenu,
    Terminal(TerminalPreference),
    CustomTerminal(String),
    CopyTo(PathBuf),
    MoveTo(PathBuf),
    MoveToTrash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActionPanelAction {
    QuickLook,
    Open,
    OpenWith,
    Reveal,
    NativeMenu,
    Terminal,
    CopyPath,
    CopyName,
    CopyMatch,
    FindSimilar,
    TimeNeighbors,
    SearchFolder,
    Duplicates,
    Inspector,
    Properties,
    Favorite,
    AddToCollection,
    AddTag,
    PlayFromHit,
    FindVisuallySimilar,
    OpenUrl,
    CopyUrl,
    CopyToFolder,
    MoveToFolder,
    MoveToTrash,
}

impl ActionPanelAction {
    fn label(self) -> &'static str {
        match self {
            Self::QuickLook => "Quick Look",
            Self::Open => "打开",
            Self::OpenWith => "打开方式…",
            Self::Reveal => "在文件管理器中显示",
            Self::NativeMenu => "系统右键菜单",
            Self::Terminal => "在此处打开终端",
            Self::CopyPath => "复制路径",
            Self::CopyName => "复制名称",
            Self::CopyMatch => "复制匹配内容",
            Self::FindSimilar => "查找相似",
            Self::TimeNeighbors => "同时间附近",
            Self::SearchFolder => "搜索所在文件夹",
            Self::Duplicates => "显示重复文件",
            Self::Inspector => "详情",
            Self::Properties => "属性",
            Self::Favorite => "收藏",
            Self::AddToCollection => "加入收藏集…",
            Self::AddTag => "添加标签…",
            Self::PlayFromHit => "从命中处播放",
            Self::FindVisuallySimilar => "查找视觉相似",
            Self::OpenUrl => "打开 URL",
            Self::CopyUrl => "复制 URL",
            Self::CopyToFolder => "复制到…",
            Self::MoveToFolder => "移动到…",
            Self::MoveToTrash => "移到回收站…",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FullSearchNavigation {
    Folder(String),
    Duplicates,
}

const CF_UNICODETEXT_FORMAT: u32 = 13;
const ACTION_PANEL_COMMAND_EXECUTE: usize = 11;
const ACTION_PANEL_COMMAND_HIDE: usize = 12;
const ACTION_PANEL_COMMAND_MOVE: usize = 13;
const ACTION_PANEL_COMMAND_TOGGLE: usize = 14;

fn file_buffer_identity(hit: &SearchHit) -> (u64, &str) {
    (hit.object_id, hit.path.as_str())
}

fn file_buffer_contains(buffer: &[SearchHit], hit: &SearchHit) -> bool {
    let identity = file_buffer_identity(hit);
    buffer
        .iter()
        .any(|item| file_buffer_identity(item) == identity)
}

fn file_buffer_shared_contains(buffer: &FileBuffer, hit: &SearchHit) -> bool {
    buffer
        .lock()
        .map(|items| file_buffer_contains(&items, hit))
        .unwrap_or(false)
}

fn file_buffer_copy_text(buffer: &FileBuffer) -> Result<String, &'static str> {
    buffer
        .lock()
        .map(|guard| file_buffer_clipboard_text(&guard))
        .map_err(|_| "File Buffer 状态不可用")
}

fn file_buffer_copy_names(buffer: &FileBuffer) -> Result<String, &'static str> {
    buffer
        .lock()
        .map(|guard| file_buffer_names_text(&guard))
        .map_err(|_| "File Buffer 状态不可用")
}

fn file_buffer_paths(buffer: &FileBuffer) -> Result<Vec<PathBuf>, &'static str> {
    buffer
        .lock()
        .map(|guard| guard.iter().map(|hit| PathBuf::from(&hit.path)).collect())
        .map_err(|_| "File Buffer 状态不可用")
}

fn file_buffer_path_strings(buffer: &FileBuffer) -> Result<Vec<String>, &'static str> {
    buffer
        .lock()
        .map(|guard| guard.iter().map(|hit| hit.path.clone()).collect())
        .map_err(|_| "File Buffer 状态不可用")
}

fn full_search_buffer_add_collection_requests(
    collection_id: i64,
    paths: Vec<String>,
) -> Result<Vec<Request>, &'static str> {
    if collection_id <= 0 {
        return Err("收藏 ID 无效");
    }
    if paths.is_empty() || paths.len() > FILE_BUFFER_MAX_ITEMS {
        return Err("File Buffer 没有可添加的文件");
    }
    if paths
        .iter()
        .any(|path| path.is_empty() || path.len() > MAX_PATH_LEN || path.contains('\0'))
    {
        return Err("File Buffer 包含无效文件路径");
    }
    Ok(paths
        .into_iter()
        .map(|path| Request::AddFileToCollection {
            collection_id,
            path,
        })
        .collect())
}

fn full_search_collection_label(collection: &CollectionView) -> String {
    format!("{}（{} 项）", collection.title, collection.member_count)
}

fn file_buffer_path(data_dir: &Path) -> PathBuf {
    data_dir.join("file-buffer.toml")
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct FileBufferGroupSample {
    object_id: String,
    name: String,
    path: String,
}

impl From<&GroupSample> for FileBufferGroupSample {
    fn from(sample: &GroupSample) -> Self {
        Self {
            object_id: sample.object_id.to_string(),
            name: sample.name.clone(),
            path: sample.path.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct FileBufferHit {
    object_id: String,
    score: f64,
    kind: String,
    name: String,
    path: String,
    #[serde(default)]
    duplicates: u16,
    #[serde(default)]
    group_token: Option<[u8; 32]>,
    #[serde(default)]
    duplicate_sample: Vec<FileBufferGroupSample>,
    #[serde(default)]
    indexed_size: Option<u64>,
    #[serde(default)]
    indexed_mtime_ms: Option<u64>,
}

impl TryFrom<FileBufferHit> for SearchHit {
    type Error = &'static str;

    fn try_from(value: FileBufferHit) -> Result<Self, Self::Error> {
        let object_id = value.object_id.parse::<u64>().map_err(|_| "无效对象ID")?;
        let duplicate_sample = value
            .duplicate_sample
            .into_iter()
            .map(|sample| {
                sample
                    .object_id
                    .parse::<u64>()
                    .ok()
                    .map(|object_id| GroupSample {
                        object_id,
                        name: sample.name,
                        path: sample.path,
                    })
            })
            .collect::<Option<Vec<_>>>()
            .ok_or("无效重复样本ID")?;
        Ok(Self {
            object_id,
            score: value.score,
            kind: value.kind,
            name: value.name,
            path: value.path,
            duplicates: value.duplicates,
            group_token: value.group_token,
            duplicate_sample,
            evidence: None,
            indexed_size: value.indexed_size,
            indexed_mtime_ms: value.indexed_mtime_ms,
        })
    }
}

impl From<&SearchHit> for FileBufferHit {
    fn from(hit: &SearchHit) -> Self {
        Self {
            object_id: hit.object_id.to_string(),
            score: hit.score,
            kind: hit.kind.clone(),
            name: hit.name.clone(),
            path: hit.path.clone(),
            duplicates: hit.duplicates,
            group_token: hit.group_token,
            duplicate_sample: hit
                .duplicate_sample
                .iter()
                .map(FileBufferGroupSample::from)
                .collect(),
            indexed_size: hit.indexed_size,
            indexed_mtime_ms: hit.indexed_mtime_ms,
        }
    }
}

fn save_file_buffer(path: &Path, buffer: &[SearchHit]) -> Result<(), &'static str> {
    if buffer.len() > FILE_BUFFER_MAX_ITEMS {
        return Err("File Buffer 已满，最多保留 8 项");
    }
    if buffer.iter().any(|hit| {
        hit.object_id == 0
            || !hit.score.is_finite()
            || hit.path.is_empty()
            || hit.path.len() > MAX_PATH_LEN
            || hit.path.contains('\0')
    }) {
        return Err("File Buffer 包含无效文件标识、评分或路径");
    }
    let mut items = Vec::with_capacity(buffer.len());
    for hit in buffer {
        let item = match toml::Value::try_from(FileBufferHit::from(hit)) {
            Ok(item) => item,
            Err(_) => return Err("File Buffer 字段无法序列化"),
        };
        items.push(item);
    }
    let mut document = toml::map::Map::new();
    document.insert("buffer".to_owned(), toml::Value::Array(items));
    let raw = toml::to_string(&document).map_err(|_| "File Buffer 文档无法序列化")?;
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return Err("无法创建 File Buffer 存储目录");
    }
    let temp = path.with_extension("toml.tmp");
    if std::fs::write(&temp, raw.as_bytes()).is_err() {
        return Err("无法写入 File Buffer");
    }
    if std::fs::rename(&temp, path).is_err() {
        let _ = std::fs::remove_file(&temp);
        return Err("无法提交 File Buffer 存储");
    }
    Ok(())
}

fn load_file_buffer(path: &Path) -> Vec<SearchHit> {
    const FILE_BUFFER_MAX_DOCUMENT_BYTES: u64 = 256 * 1024;
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut raw = String::new();
    if std::io::Read::read_to_string(&mut file.take(FILE_BUFFER_MAX_DOCUMENT_BYTES), &mut raw)
        .is_err()
    {
        return Vec::new();
    }
    let Ok(document) = toml::from_str::<toml::Table>(&raw) else {
        return Vec::new();
    };
    let Some(toml::Value::Array(items)) = document.get("buffer") else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let buffered: FileBufferHit = item.clone().try_into().ok()?;
            SearchHit::try_from(buffered).ok()
        })
        .filter(|hit| {
            hit.object_id != 0
                && !hit.path.is_empty()
                && hit.path.len() <= MAX_PATH_LEN
                && !hit.path.contains('\0')
                && hit.score.is_finite()
        })
        .take(FILE_BUFFER_MAX_ITEMS)
        .collect()
}

fn file_buffer_clipboard_text(buffer: &[SearchHit]) -> String {
    let mut text = String::new();
    let mut remaining = FILE_BUFFER_CLIPBOARD_MAX_CHARS;
    for hit in buffer {
        if remaining <= "\r\n".chars().count() {
            break;
        }
        if !text.is_empty() {
            text.push_str("\r\n");
            remaining -= "\r\n".chars().count();
        }
        let prefix = hit.path.chars().take(remaining).collect::<String>();
        if prefix.is_empty() {
            break;
        }
        remaining -= prefix.chars().count();
        text.push_str(&prefix);
        if remaining == 0 {
            break;
        }
    }
    text
}

fn file_buffer_names_text(buffer: &[SearchHit]) -> String {
    let mut text = String::new();
    let mut remaining = FILE_BUFFER_CLIPBOARD_MAX_CHARS;
    for hit in buffer {
        if remaining <= "\r\n".chars().count() {
            break;
        }
        if !text.is_empty() {
            text.push_str("\r\n");
            remaining -= "\r\n".chars().count();
        }
        let name = hit.name.chars().take(remaining).collect::<String>();
        if name.is_empty() {
            break;
        }
        remaining -= name.chars().count();
        text.push_str(&name);
        if remaining == 0 {
            break;
        }
    }
    text
}

fn file_buffer_export_text(buffer: &[SearchHit]) -> String {
    const FILE_BUFFER_EXPORT_MAX_CHARS: usize = FILE_BUFFER_CLIPBOARD_MAX_CHARS * 2;
    let mut text = String::new();
    let mut remaining = FILE_BUFFER_EXPORT_MAX_CHARS;
    for hit in buffer {
        if remaining <= "\r\n".chars().count() {
            break;
        }
        if !text.is_empty() {
            text.push_str("\r\n");
            remaining -= "\r\n".chars().count();
        }
        let path = hit
            .path
            .chars()
            .take(remaining.saturating_sub(1))
            .collect::<String>();
        let name = hit
            .name
            .chars()
            .take(remaining.saturating_sub(path.chars().count() + 1))
            .collect::<String>();
        if path.is_empty() {
            break;
        }
        let used = path.chars().count() + name.chars().count() + 1;
        remaining = remaining.saturating_sub(used);
        text.push_str(&path);
        text.push('\t');
        text.push_str(&name);
        if remaining == 0 {
            break;
        }
    }
    text
}

fn file_buffer_toggle_batch(
    buffer: &mut Vec<SearchHit>,
    hits: Vec<SearchHit>,
) -> Result<usize, &'static str> {
    if !hits.is_empty() && hits.iter().all(|hit| file_buffer_contains(buffer, hit)) {
        buffer.retain(|item| {
            !hits
                .iter()
                .any(|hit| file_buffer_identity(hit) == file_buffer_identity(item))
        });
        return Ok(hits.len());
    }

    let mut additions = Vec::new();
    for hit in hits {
        if !file_buffer_contains(buffer, &hit)
            && !additions
                .iter()
                .any(|item| file_buffer_identity(item) == file_buffer_identity(&hit))
        {
            additions.push(hit);
        }
    }
    let total = buffer
        .len()
        .checked_add(additions.len())
        .ok_or("File Buffer 已满，最多保留 8 项")?;
    if total > FILE_BUFFER_MAX_ITEMS {
        return Err("File Buffer 已满，最多保留 8 项");
    }
    let added = additions.len();
    buffer.extend(additions);
    Ok(added)
}

fn full_search_buffer_label(count: usize) -> String {
    format!("Buffer · {count}")
}

fn full_search_status_with_buffer(
    buffer_count: usize,
    status: &str,
    path_prefix: Option<&str>,
) -> String {
    let mut parts = Vec::new();
    if buffer_count > 0 {
        parts.push(full_search_buffer_label(buffer_count));
    }
    parts.push(status.to_owned());
    if let Some(path_prefix) = path_prefix {
        parts.push(format!("路径筛选: {path_prefix}（Ctrl+P 清除）"));
    }
    parts.join(" · ")
}

unsafe fn update_full_search_buffer_button(state: &mut FullSearchState) {
    let count = state.buffer.lock().map(|buffer| buffer.len()).unwrap_or(0);
    let text = wide_utf16(&full_search_buffer_label(count));
    unsafe { Win::SetWindowTextW(state.buffer_button, text.as_ptr()) };
}

fn toggle_selected_file_buffer(state: &mut FullSearchState) -> Result<usize, &'static str> {
    let mut selected = full_search_selected_indices(&state.list);
    if selected.is_empty() {
        selected.push(state.selected);
    }
    let hits = selected
        .into_iter()
        .filter_map(|index| state.hits.get(index).cloned())
        .collect::<Vec<_>>();
    if hits.is_empty() {
        return Err("先选中一个搜索结果");
    }
    let mut buffer = state.buffer.lock().map_err(|_| "File Buffer 状态不可用")?;
    let added = file_buffer_toggle_batch(&mut buffer, hits)?;
    save_file_buffer(&state.file_buffer_path, &buffer)?;
    Ok(added)
}

unsafe fn request_full_search_buffer_collections(state: &mut FullSearchState) {
    if state
        .tx
        .try_send(WorkerJob::FullSearchBufferCollections)
        .is_err()
    {
        set_full_search_status(state, "IPC 请求队列已满");
    }
}

unsafe fn request_full_search_buffer_add_to_collection(
    state: &mut FullSearchState,
    collection_id: i64,
) {
    let paths = match file_buffer_path_strings(&state.buffer) {
        Ok(paths) => paths,
        Err(message) => {
            set_full_search_status(state, message);
            return;
        }
    };
    if state
        .tx
        .try_send(WorkerJob::FullSearchBufferAddToCollection {
            collection_id,
            paths,
        })
        .is_err()
    {
        set_full_search_status(state, "IPC 请求队列已满");
    }
}

unsafe fn run_full_search_buffer_smoke_step(state: &mut FullSearchState, step: usize) {
    let smoke_path = std::env::var_os(SMOKE_ENV).map(PathBuf::from);
    if step == 1 {
        state.query = SMOKE_BACKEND_QUERY.to_owned();
        let query = wide_utf16(&state.query);
        unsafe { Win::SetWindowTextW(state.edit, query.as_ptr()) };
        submit_full_search(state);
        if let Some(path) = smoke_path.as_deref() {
            smoke_merge(path, "full_search_submitted", serde_json::Value::from(true));
        }
        return;
    }
    if step == 2 {
        set_full_search_list_selection(state, 0);
        state.selected = 0;
        let toggle_result = toggle_selected_file_buffer(state);
        let added = toggle_result.is_ok();
        if let Some(path) = smoke_path.as_deref() {
            smoke_merge(path, "file_buffer_added", serde_json::Value::from(added));
            smoke_merge(
                path,
                "file_buffer_error",
                serde_json::Value::from(toggle_result.err()),
            );
        }
        if added {
            unsafe { request_full_search_buffer_collections(state) };
            if let Some(path) = smoke_path.as_deref() {
                smoke_merge(path, "file_buffer_requested", serde_json::Value::from(true));
            }
        }
    }
}

unsafe fn run_full_search_context_smoke_step(state: &mut FullSearchState, step: usize) {
    if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
        smoke_merge(
            path.as_path(),
            &format!("context_{step}_state"),
            serde_json::Value::from(format!(
                "hits={} selected={} roots={}",
                state.hits.len(),
                state.selected,
                state.source_roots.len()
            )),
        );
        smoke_merge(
            path.as_path(),
            &format!("context_{step}_roots"),
            serde_json::json!(
                state
                    .source_roots
                    .iter()
                    .map(|(root_id, root_path)| serde_json::json!({
                        "id": root_id,
                        "path": root_path,
                    }))
                    .collect::<Vec<_>>()
            ),
        );
        smoke_merge(
            path.as_path(),
            &format!("context_{step}_filter"),
            serde_json::json!(state.source_filter),
        );
    }
    let Some((hit, generation)) = state
        .hits
        .get(state.selected)
        .cloned()
        .map(|hit| (hit, state.generation))
    else {
        return;
    };
    let Some(root_id) =
        full_search_similar_root_id(&state.source_roots, state.source_filter, Some(&hit))
    else {
        if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
            smoke_merge(
                path.as_path(),
                &format!("context_{step}_root_error"),
                serde_json::Value::from(hit.path.clone()),
            );
        }
        set_full_search_status(state, "无法确定上下文搜索范围");
        return;
    };
    let job = match step {
        0 => WorkerJob::FullSearchSimilar {
            generation,
            root_id,
            object_id: hit.object_id,
            path: hit.path.clone(),
        },
        1 => WorkerJob::FullSearchTimeNeighbors {
            generation,
            root_id,
            object_id: hit.object_id,
            source_path: hit.path.clone(),
            source_name: hit.name.clone(),
        },
        _ => return,
    };
    let requested = state.tx.try_send(job).is_ok();
    if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
        smoke_merge(
            path.as_path(),
            &format!("context_{step}_requested"),
            serde_json::Value::from(requested),
        );
    }
}

unsafe fn execute_file_buffer_action(state: &mut FullSearchState, action: usize) -> bool {
    if action == MENU_BUFFER_CLEAR {
        let shared_buffer = state.buffer.clone();
        let mut buffer = match shared_buffer.lock() {
            Ok(buffer) => buffer,
            Err(_) => {
                set_full_search_status(state, "File Buffer 状态不可用");
                return true;
            }
        };
        buffer.clear();
        let save_result = save_file_buffer(&state.file_buffer_path, &buffer);
        drop(buffer);
        if save_result.is_err() {
            set_full_search_status(state, "File Buffer 已清空，但保存失败");
        } else {
            set_full_search_status(state, "File Buffer 已清空");
        }
        unsafe { update_full_search_buffer_button(state) };
        return true;
    }
    if action == MENU_BUFFER_COPY {
        let text = match file_buffer_copy_text(&state.buffer) {
            Ok(text) => text,
            Err(_) => {
                set_full_search_status(state, "File Buffer 状态不可用");
                return true;
            }
        };
        let result = copy_text_to_clipboard(state.hwnd, &text);
        match result {
            Ok(()) => set_full_search_status(state, "已复制 File Buffer 路径"),
            Err(error) => set_full_search_status(state, &format!("操作失败：{error}")),
        }
        return true;
    }
    if action == MENU_BUFFER_COPY_NAMES {
        let text = match file_buffer_copy_names(&state.buffer) {
            Ok(text) => text,
            Err(_) => {
                set_full_search_status(state, "File Buffer 状态不可用");
                return true;
            }
        };
        let result = copy_text_to_clipboard(state.hwnd, &text);
        match result {
            Ok(()) => set_full_search_status(state, "已复制 File Buffer 文件名"),
            Err(error) => set_full_search_status(state, &format!("复制文件名失败：{error}")),
        }
        return true;
    }
    if action == MENU_BUFFER_EXPORT {
        let shared_buffer = state.buffer.clone();
        let text = match shared_buffer
            .lock()
            .map(|buffer| file_buffer_export_text(&buffer))
            .map_err(|_| "File Buffer 状态不可用")
        {
            Ok(text) => text,
            Err(_) => {
                set_full_search_status(state, "File Buffer 状态不可用");
                return true;
            }
        };
        let Some(path) =
            save_text_file_dialog(state.hwnd, "导出 File Buffer", "personal-search-buffer.txt")
        else {
            set_full_search_status(state, "File Buffer 导出已取消");
            return true;
        };
        let result = std::fs::write(&path, text.as_bytes()).map_err(|error| error.to_string());
        match result {
            Ok(()) => {
                set_full_search_status(state, &format!("已导出 File Buffer：{}", path.display()))
            }
            Err(error) => set_full_search_status(state, &format!("导出 File Buffer 失败：{error}")),
        }
        return true;
    }
    if action == MENU_BUFFER_OPEN || action == MENU_BUFFER_REVEAL {
        let shell_action = if action == MENU_BUFFER_OPEN {
            ShellAction::Open
        } else {
            ShellAction::Reveal
        };
        let paths = match file_buffer_paths(&state.buffer) {
            Ok(paths) => paths,
            Err(_) => {
                set_full_search_status(state, "File Buffer 状态不可用");
                return true;
            }
        };
        if enqueue_shell_job(WorkerJob::FullSearchShellBatch(shell_action, paths)).is_err() {
            set_full_search_status(state, "操作队列已满");
        }
        return true;
    }
    if action == MENU_BUFFER_ADD_COLLECTION {
        unsafe { request_full_search_buffer_collections(state) };
        return true;
    }
    false
}

unsafe fn show_full_search_buffer_menu(state: &mut FullSearchState) {
    if state
        .buffer
        .lock()
        .map(|buffer| buffer.is_empty())
        .unwrap_or(true)
    {
        set_full_search_status(state, "File Buffer 是空的");
        return;
    }
    let menu = Win::CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    unsafe {
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_BUFFER_OPEN,
            wide_utf16("打开全部").as_ptr(),
        );
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_BUFFER_REVEAL,
            wide_utf16("在文件管理器中显示全部").as_ptr(),
        );
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_BUFFER_COPY,
            wide_utf16("复制全部路径").as_ptr(),
        );
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_BUFFER_COPY_NAMES,
            wide_utf16("复制全部文件名").as_ptr(),
        );
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_BUFFER_EXPORT,
            wide_utf16("导出结果列表…").as_ptr(),
        );
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_BUFFER_ADD_COLLECTION,
            wide_utf16("加入收藏…").as_ptr(),
        );
        Win::AppendMenuW(menu, Win::MF_SEPARATOR, 0, std::ptr::null());
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_BUFFER_CLEAR,
            wide_utf16("清空 File Buffer").as_ptr(),
        );
    }
    let mut cursor = POINT { x: 0, y: 0 };
    unsafe { Win::GetCursorPos(&mut cursor) };
    unsafe { Win::SetForegroundWindow(state.hwnd) };
    let command = unsafe {
        Win::TrackPopupMenuEx(
            menu,
            Win::TPM_RETURNCMD | Win::TPM_RIGHTBUTTON,
            cursor.x,
            cursor.y,
            state.hwnd,
            std::ptr::null(),
        )
    };
    unsafe { Win::DestroyMenu(menu) };
    let handled = unsafe { execute_file_buffer_action(state, command as usize) };
    if !handled {
        set_full_search_status(state, "File Buffer 操作已取消");
    }
}

unsafe fn show_full_search_buffer_collection_menu(state: &mut FullSearchState) {
    if state.collections.is_empty() {
        set_full_search_status(state, "没有可用收藏");
        return;
    }
    let menu = Win::CreatePopupMenu();
    if menu.is_null() {
        set_full_search_status(state, "创建收藏菜单失败");
        return;
    }
    let count = state.collections.len().min(MENU_BUFFER_COLLECTION_MAX);
    for (index, collection) in state.collections.iter().take(count).enumerate() {
        let command = MENU_BUFFER_COLLECTION_FIRST + index;
        let label = wide_utf16(&full_search_collection_label(collection));
        unsafe {
            Win::AppendMenuW(menu, Win::MF_STRING, command, label.as_ptr());
        }
    }
    let mut cursor = POINT { x: 0, y: 0 };
    unsafe { Win::GetCursorPos(&mut cursor) };
    unsafe { Win::SetForegroundWindow(state.hwnd) };
    let command = unsafe {
        Win::TrackPopupMenuEx(
            menu,
            Win::TPM_RETURNCMD | Win::TPM_RIGHTBUTTON,
            cursor.x,
            cursor.y,
            state.hwnd,
            std::ptr::null(),
        )
    };
    unsafe { Win::DestroyMenu(menu) };
    let index = (command as usize).wrapping_sub(MENU_BUFFER_COLLECTION_FIRST);
    if index < state.collections.len() {
        let collection_id = state.collections[index].id;
        unsafe { request_full_search_buffer_add_to_collection(state, collection_id) };
        set_full_search_status(state, "正在加入收藏…");
    } else {
        set_full_search_status(state, "加入收藏已取消");
    }
}

#[derive(Debug)]
enum SearchOutcome {
    Batch {
        generation: u64,
        hits: Vec<SearchHit>,
        evidence: Vec<Option<MatchEvidence>>,
        terminal: bool,
    },
    Error {
        generation: u64,
        message: String,
    },
    Context {
        generation: u64,
        kind: ContextLensKind,
        center_object_id: u64,
        center_path: String,
        center_name: String,
        hits: Vec<SearchHit>,
    },
    CreatedMetadata {
        generation: u64,
        created_ms: Vec<Option<u64>>,
    },
    GalleryPreview {
        generation: u64,
        object_id: u64,
        bitmap: HBITMAP,
    },
    InspectorPreview {
        generation: u64,
        object_id: u64,
        path: String,
        bitmap: Option<HBITMAP>,
    },
    QuickLookPreview {
        generation: u64,
        object_id: u64,
        path: String,
        bitmap: Option<HBITMAP>,
    },
}

#[derive(Debug)]
enum AuxOutcome {
    Schedule(Vec<ScheduleEntryView>),
    Collections(Vec<String>),
    Sources(Vec<(i64, String, bool)>),
    Builder(Vec<SmartCollectionView>),
    Filters(Vec<String>),
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContextLensKind {
    Similar,
    TimeNeighbors,
}

#[derive(Debug, Default)]
struct SettingsOutcome {
    roots: Vec<RootInfo>,
    status: IndexStatus,
    models: ModelStatus,
    capabilities: Vec<String>,
    error: Option<String>,
    notice: Option<String>,
}

#[derive(Debug)]
struct QuickLookNote {
    generation: u64,
    object_id: u64,
    path: String,
    note: Option<FileNoteView>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InspectorNoteOperation {
    Load,
    Save,
    Delete,
}

#[derive(Debug)]
struct InspectorNoteOutcome {
    operation: InspectorNoteOperation,
    generation: u64,
    object_id: u64,
    path: String,
    result: Result<Option<FileNoteView>, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct InspectorMetadata {
    favorite: bool,
    tags: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InspectorMetadataOperation {
    Load,
    Favorite,
    TagAdd,
    TagRemove,
}

#[derive(Debug)]
struct InspectorMetadataOutcome {
    operation: InspectorMetadataOperation,
    request_id: u64,
    object_id: u64,
    path: String,
    result: Result<InspectorMetadata, String>,
}

#[derive(Debug)]
enum UiEvent {
    Search(SearchOutcome),
    FullSearch(SearchOutcome),
    SmartRun(Box<SmartCollectionView>),
    Aux(AuxOutcome),
    Settings(Box<SettingsOutcome>),
    Shell(ShellAction, PathBuf, Result<(), String>),
    SettingsShell(ShellAction, Result<(), String>),
    FullSearchShell(ShellAction, PathBuf, Result<(), String>),
    FullSearchBufferCollections(Box<Result<Vec<CollectionView>, String>>),
    FullSearchBufferAdd(Box<Result<String, String>>),
    QuickLookNote(Box<QuickLookNote>),
    InspectorNote(Box<InspectorNoteOutcome>),
    InspectorMetadata(Box<InspectorMetadataOutcome>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fonts {
    title: HFONT,
    input: HFONT,
    body: HFONT,
    small: HFONT,
}

impl Fonts {
    fn new(dpi: i32) -> Self {
        Self {
            title: create_font(dpi, FONT_TITLE_DP, true),
            input: create_font(dpi, FONT_INPUT_DP, false),
            body: create_font(dpi, FONT_BODY_DP, false),
            small: create_font(dpi, FONT_SMALL_DP, false),
        }
    }

    unsafe fn delete(&mut self) {
        unsafe {
            if !self.title.is_null() {
                DeleteObject(self.title);
                self.title = std::ptr::null_mut();
            }
            if !self.input.is_null() {
                DeleteObject(self.input);
                self.input = std::ptr::null_mut();
            }
            if !self.body.is_null() {
                DeleteObject(self.body);
                self.body = std::ptr::null_mut();
            }
            if !self.small.is_null() {
                DeleteObject(self.small);
                self.small = std::ptr::null_mut();
            }
        }
    }

    unsafe fn delete_mut(&mut self) {
        unsafe { self.delete() };
        self.title = std::ptr::null_mut();
        self.input = std::ptr::null_mut();
        self.body = std::ptr::null_mut();
        self.small = std::ptr::null_mut();
    }
}

#[derive(Debug, Default)]
struct SearchState {
    query: String,
    submitted_query: String,
    filter: FilterKind,
    generation: u64,
    active_generation: u64,
    hits: Vec<SearchHit>,
    evidence: Vec<Option<MatchEvidence>>,
    selected: usize,
    scroll: usize,
    hover_item: Option<VisibleItem>,
    hover_button: Option<usize>,
    status: String,
    visible_order_locked: bool,
    expanded_duplicate: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VisibleItem {
    Row(usize),
    Duplicate(usize, usize),
}
struct AppState {
    hwnd: HWND,
    edit: HWND,
    quicklook: HWND,
    aux: [HWND; 5],
    settings: HWND,
    welcome: HWND,
    full_search: HWND,
    welcome_shown: bool,
    onboarding_completed: bool,
    active_aux: Option<AuxKind>,
    metrics: Metrics,
    dpi: i32,
    fonts: Fonts,
    palette: Palette,
    appearance_mode: AppearanceMode,
    ui_density: UiDensity,
    reduced_motion: bool,
    field_brush: HBRUSH,
    tx: SyncSender<WorkerJob>,
    metadata_tx: SyncSender<WorkerJob>,
    preview_tx: SyncSender<WorkerJob>,
    state: SearchState,
    extra_filters: Vec<SearchFilter>,
    time_preset: Option<FullSearchTimeRange>,
    selected_root: Option<i64>,
    source_root_ids: Vec<i64>,
    source_roots: Vec<(i64, String)>,
    index_paused: bool,
    search_options: SearchOptions,
    hotkey: HotkeySpec,
    duplicate_hover_ms: u32,
    duplicate_badge: bool,
    native_file_context_menu: bool,
    terminal: TerminalPreference,
    terminal_command: String,
    startup: bool,
    language: UiLanguage,
    query_behavior: LauncherQueryBehavior,
    default_open: DefaultOpenAction,
    default_scope: DefaultSearchScope,
    hover_started: Option<Instant>,
    gui_settings_path: PathBuf,
    full_search_saves_path: PathBuf,
    full_search_sessions_path: PathBuf,
    query_history_path: PathBuf,
    query_macro_path: PathBuf,
    open_history_path: PathBuf,
    query_history_entries: Vec<QueryHistoryEntry>,
    open_history_entries: Vec<OpenHistoryEntry>,
    query_history_enabled: bool,
    query_history_retention_days: u32,
    query_history: Vec<String>,
    query_macros: Vec<QueryMacro>,
    full_search_continue_query: String,
    saved_search_candidates: Vec<(String, String)>,
    pinned_scope_candidates: Vec<(String, String)>,
    file_buffer: FileBuffer,
    file_buffer_path: PathBuf,
    height_animation: Option<HeightAnimation>,
    smoke_aux_click: Option<usize>,
    virtual_cursor: Option<POINT>,
    query_suggestions: Vec<QuerySuggestion>,
    suggestion_index: usize,
}

const QUERY_MACRO_MAX: usize = 32;
const QUERY_MACRO_FILE_MAX_BYTES: usize = 64 * 1024;
const QUERY_MACRO_NAME_MAX_CHARS: usize = 32;
const QUERY_MACRO_EXPANSION_MAX_CHARS: usize = 512;
const PINNED_SCOPE_MAX: usize = 16;
const PINNED_SCOPE_FILE_MAX_BYTES: usize = 64 * 1024;
const PINNED_SCOPE_LABEL_MAX_CHARS: usize = 48;

#[derive(Clone, Debug, PartialEq, Eq)]
struct QueryMacro {
    name: String,
    expansion: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PinnedScope {
    label: String,
    root_id: Option<u64>,
    path_prefix: Option<String>,
}

struct FullSearchState {
    hwnd: HWND,
    tx: SyncSender<WorkerJob>,
    metadata_tx: SyncSender<WorkerJob>,
    preview_tx: SyncSender<WorkerJob>,
    edit: HWND,
    list: HWND,
    details_list: HWND,
    gallery_list: HWND,
    status: HWND,
    buffer_button: HWND,
    kind_combo: HWND,
    time_combo: HWND,
    size_combo: HWND,
    source_combo: HWND,
    extension_label: HWND,
    extension_edit: HWND,
    relation_label: HWND,
    relation_combo: HWND,
    content_source_label: HWND,
    content_source_combo: HWND,
    scope_combo: HWND,
    scope_pin_button: HWND,
    custom_start_label: HWND,
    custom_start: HWND,
    custom_end_label: HWND,
    custom_end: HWND,
    back_button: HWND,
    forward_button: HWND,
    pin_button: HWND,
    sort_combo: HWND,
    view_combo: HWND,
    tab: HWND,
    query: String,
    submitted_query: String,
    generation: u64,
    active_generation: u64,
    hits: Vec<SearchHit>,
    evidence: Vec<Option<MatchEvidence>>,
    created_meta: Vec<Option<u64>>,
    selected: usize,
    selected_object_id: Option<u64>,
    status_text: String,
    font: HFONT,
    palette: Palette,
    appearance_mode: AppearanceMode,
    field_brush: HBRUSH,
    kind_filter: Option<&'static str>,
    time_filter: FullSearchTimeRange,
    size_filter: FullSearchSizeRange,
    source_filter: Option<u64>,
    source_roots: Vec<(i64, String)>,
    extension_filter: String,
    path_prefix_filter: Option<String>,
    relation_filter: FullSearchRelationFilter,
    content_source_filter: FullSearchContentSource,
    pinned_scopes: Vec<PinnedScope>,
    pinned_scopes_path: PathBuf,
    custom_start_date: CivilDate,
    custom_end_date: CivilDate,
    sort: FullSearchSort,
    view: FullSearchView,
    relevance_order: Vec<usize>,
    sessions: Vec<FullSearchSession>,
    active_session: usize,
    history: Vec<FullSearchSession>,
    history_index: usize,
    pinned: bool,
    saved_searches: Vec<SavedSearch>,
    saved_searches_path: PathBuf,
    pinned_sessions_path: PathBuf,
    file_buffer_path: PathBuf,
    action_panel: HWND,
    inspector: HWND,
    inspector_visible: bool,
    gallery_images: HIMAGELIST,
    gallery_preview_cache: Vec<Option<u64>>,
    gallery_preview_requested: Vec<Option<u64>>,
    timeline_list: HWND,
    buffer: FileBuffer,
    smart_filter_query: String,
    smart_filter_expr: Option<SearchFilterExpr>,
    terminal: TerminalPreference,
    terminal_command: String,
    quicklook: HWND,
    collections: Vec<CollectionView>,
}

struct FullSearchWindowChannels {
    tx: SyncSender<WorkerJob>,
    metadata_tx: SyncSender<WorkerJob>,
    preview_tx: SyncSender<WorkerJob>,
}

struct FullSearchWindowResources {
    saved_searches_path: PathBuf,
    pinned_scopes_path: PathBuf,
    pinned_sessions_path: PathBuf,
    file_buffer: FileBuffer,
    file_buffer_path: PathBuf,
}

struct FullSearchTerminalConfig {
    terminal: TerminalPreference,
    terminal_command: String,
    appearance_mode: AppearanceMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FullSearchView {
    List,
    Details,
    Gallery,
    Timeline,
}

impl FullSearchView {
    fn key(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Details => "details",
            Self::Gallery => "gallery",
            Self::Timeline => "timeline",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == value)
    }

    const ALL: [Self; 4] = [Self::List, Self::Details, Self::Gallery, Self::Timeline];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FullSearchTimelineRow {
    Header { date: Option<CivilDate> },
    Result(usize),
}

#[derive(Clone, Debug, PartialEq)]
struct FullSearchSession {
    query: String,
    submitted_query: String,
    generation: u64,
    active_generation: u64,
    hits: Vec<SearchHit>,
    evidence: Vec<Option<MatchEvidence>>,
    created_meta: Vec<Option<u64>>,
    selected: usize,
    selected_object_id: Option<u64>,
    status_text: String,
    kind_filter: Option<&'static str>,
    time_filter: FullSearchTimeRange,
    size_filter: FullSearchSizeRange,
    source_filter: Option<u64>,
    extension_filter: String,
    path_prefix_filter: Option<String>,
    relation_filter: FullSearchRelationFilter,
    content_source_filter: FullSearchContentSource,
    custom_start_date: CivilDate,
    custom_end_date: CivilDate,
    sort: FullSearchSort,
    view: FullSearchView,
    relevance_order: Vec<usize>,
    pinned: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct SmartCollectionSearchInput {
    query: String,
    filter_expr: Option<SearchFilterExpr>,
    view: Option<FullSearchView>,
}

#[derive(Clone, Debug, PartialEq)]
struct PersistedFullSearchSession {
    query: String,
    kind_filter: String,
    time_filter: String,
    size_filter: String,
    source_filter: Option<u64>,
    extension_filter: String,
    path_prefix_filter: Option<String>,
    relation_filter: String,
    content_source_filter: String,
    custom_start_date: String,
    custom_end_date: String,
    sort: FullSearchSort,
    view: FullSearchView,
    selected_object_id: Option<u64>,
}

struct ActionPanelState {
    hwnd: HWND,
    owner: HWND,
    title: HWND,
    edit: HWND,
    list: HWND,
    tx: SyncSender<WorkerJob>,
    hit: Option<SearchHit>,
    evidence: Option<MatchEvidence>,
    root_id: Option<u64>,
    generation: u64,
    actions: Vec<ActionPanelAction>,
    filtered_actions: Vec<ActionPanelAction>,
    filter: String,
    selected: usize,
    font: HFONT,
    title_font: HFONT,
    background: HBRUSH,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InspectorTab {
    Preview,
    Matches,
    Info,
    Related,
    Notes,
}

impl InspectorTab {
    fn label(self) -> &'static str {
        match self {
            Self::Preview => "预览",
            Self::Matches => "匹配",
            Self::Info => "信息",
            Self::Related => "相关",
            Self::Notes => "笔记",
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0)
    }

    const ALL: [Self; 5] = [
        Self::Preview,
        Self::Matches,
        Self::Info,
        Self::Related,
        Self::Notes,
    ];
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct InspectorPreviewRequest {
    generation: u64,
    object_id: u64,
    path: String,
}

struct InspectorState {
    hwnd: HWND,
    tab: HWND,
    preview: HWND,
    image: HWND,
    list: HWND,
    note_title: HWND,
    note_body: HWND,
    note_save: HWND,
    note_delete: HWND,
    note_status_label: HWND,
    favorite_button: HWND,
    tag_edit: HWND,
    tag_add: HWND,
    tag_remove: HWND,
    tag_list: HWND,
    font: HFONT,
    title_font: HFONT,
    background: HBRUSH,
    active_tab: InspectorTab,
    hit: Option<SearchHit>,
    evidence: Option<MatchEvidence>,
    related_rows: Vec<String>,
    context_rows: Vec<String>,
    generation: u64,
    preview_request: Option<InspectorPreviewRequest>,
    preview_bitmap: Option<HBITMAP>,
    preview_failed: bool,
    note_request: Option<InspectorPreviewRequest>,
    note: Option<FileNoteView>,
    note_status: String,
    metadata_request: Option<InspectorPreviewRequest>,
    metadata_request_id: u64,
    metadata_mutation_in_flight: bool,
    metadata: InspectorMetadata,
    tx: SyncSender<WorkerJob>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct QueryHistoryEntry {
    query: String,
    created_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct OpenHistoryEntry {
    path: String,
    opened_at_ms: u64,
    open_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SavedSearch {
    name: String,
    query: String,
    kind_filter: String,
    time_filter: String,
    size_filter: String,
    source_filter: Option<u64>,
    extension_filter: String,
    relation_filter: String,
    content_source_filter: String,
    custom_start_date: String,
    custom_end_date: String,
    sort: FullSearchSort,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FullSearchRelationFilter {
    All,
    Duplicates,
    Notes,
    Collections,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FullSearchContentSource {
    All,
    Ocr,
    Asr,
    ImageSemantic,
    Notes,
}

impl FullSearchContentSource {
    fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Ocr => "ocr",
            Self::Asr => "asr",
            Self::ImageSemantic => "image-semantic",
            Self::Notes => "notes",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == value)
    }

    fn filter(self) -> Option<SearchFilter> {
        match self {
            Self::All => None,
            Self::Ocr => Some(SearchFilter::HasOcr),
            Self::Asr => Some(SearchFilter::HasAsr),
            Self::ImageSemantic => Some(SearchFilter::HasImageSemantic),
            Self::Notes => Some(SearchFilter::HasNotes),
        }
    }

    const ALL: [Self; 5] = [
        Self::All,
        Self::Ocr,
        Self::Asr,
        Self::ImageSemantic,
        Self::Notes,
    ];
}

impl FullSearchRelationFilter {
    fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Duplicates => "duplicates",
            Self::Notes => "notes",
            Self::Collections => "collections",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == value)
    }

    fn filter(self) -> Option<SearchFilter> {
        match self {
            Self::All => None,
            Self::Duplicates => Some(SearchFilter::HasDuplicates),
            Self::Notes => Some(SearchFilter::HasNotes),
            Self::Collections => Some(SearchFilter::InAnyCollection),
        }
    }

    const ALL: [Self; 4] = [Self::All, Self::Duplicates, Self::Notes, Self::Collections];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FullSearchTimeRange {
    All,
    Today,
    ThisWeek,
    ThisMonth,
    ThisYear,
    Custom,
}

impl FullSearchTimeRange {
    fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Today => "today",
            Self::ThisWeek => "week",
            Self::ThisMonth => "month",
            Self::ThisYear => "year",
            Self::Custom => "custom",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == value)
    }

    const ALL: [Self; 6] = [
        Self::All,
        Self::Today,
        Self::ThisWeek,
        Self::ThisMonth,
        Self::ThisYear,
        Self::Custom,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FullSearchSizeRange {
    All,
    Under1MiB,
    OneTo100MiB,
    HundredMiBToOneGiB,
    Over1GiB,
}

impl FullSearchSizeRange {
    fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Under1MiB => "under-1m",
            Self::OneTo100MiB => "1m-100m",
            Self::HundredMiBToOneGiB => "100m-1g",
            Self::Over1GiB => "over-1g",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == value)
    }

    const ALL: [Self; 5] = [
        Self::All,
        Self::Under1MiB,
        Self::OneTo100MiB,
        Self::HundredMiBToOneGiB,
        Self::Over1GiB,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FullSearchSort {
    Relevance,
    Modified,
    Created,
    Name,
    Size,
}

impl FullSearchSort {
    fn key(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::Modified => "modified",
            Self::Created => "created",
            Self::Name => "name",
            Self::Size => "size",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == value)
    }

    const ALL: [Self; 5] = [
        Self::Relevance,
        Self::Modified,
        Self::Created,
        Self::Name,
        Self::Size,
    ];
}

#[derive(Debug, Clone, Copy)]
struct HeightAnimation {
    from: i32,
    to: i32,
    started: Instant,
}

struct AuxState {
    kind: AuxKind,
    main: HWND,
    list: HWND,
    field_combo: HWND,
    operator_combo: HWND,
    value_edit: HWND,
    builder_add: HWND,
    title_edit: HWND,
    query_edit: HWND,
    builder_expr_edit: HWND,
    smart_save: HWND,
    smart_run: HWND,
    smart_delete: HWND,
    close: HWND,
    schedule_title_label: HWND,
    schedule_start_label: HWND,
    schedule_end_label: HWND,
    schedule_note_label: HWND,
    schedule_title_edit: HWND,
    schedule_start_edit: HWND,
    schedule_end_edit: HWND,
    schedule_note_edit: HWND,
    schedule_add: HWND,
    schedule_delete: HWND,
    schedule_entries: Vec<ScheduleEntryView>,
    selected_schedule: Option<usize>,
    smart_collections: Vec<SmartCollectionView>,
    selected_smart: Option<usize>,
    font: HFONT,
    white_brush: HBRUSH,
}

fn populate_smart_builder_operator_combo(combo: HWND, field: SmartBuilderField) {
    unsafe { Win::SendMessageW(combo, Win::CB_RESETCONTENT, 0, 0) };
    for operator in field.operators() {
        let label = wide_utf16(operator.label());
        unsafe {
            Win::SendMessageW(combo, Win::CB_ADDSTRING, 0, label.as_ptr() as LPARAM);
        }
    }
    unsafe { Win::SendMessageW(combo, Win::CB_SETCURSEL, 0, 0) };
}

struct SettingsState {
    hwnd: HWND,
    main: HWND,
    tx: SyncSender<WorkerJob>,
    title: HWND,
    roots_label: HWND,
    excludes_label: HWND,
    roots_list: HWND,
    excludes_list: HWND,
    root_edit: HWND,
    exclude_edit: HWND,
    hotkey_label: HWND,
    hotkey_value: HWND,
    capturing_hotkey: bool,
    duplicate_label: HWND,
    duplicate_combo: HWND,
    duplicate_edit: HWND,
    general_label: HWND,
    startup_check: HWND,
    query_label: HWND,
    query_combo: HWND,
    language_label: HWND,
    language_combo: HWND,
    privacy_label: HWND,
    query_history_check: HWND,
    query_history_retention_combo: HWND,
    query_history_retention_label: HWND,
    clear_history_button: HWND,
    macro_list: HWND,
    macro_name_edit: HWND,
    macro_expansion_edit: HWND,
    macro_add: HWND,
    macro_remove: HWND,
    open_label: HWND,
    open_combo: HWND,
    appearance_label: HWND,
    appearance_combo: HWND,
    density_combo: HWND,
    reduced_motion_check: HWND,
    terminal_label: HWND,
    terminal_combo: HWND,
    terminal_edit: HWND,
    terminal_test: HWND,
    search_label: HWND,
    fuzzy_check: HWND,
    semantic_check: HWND,
    hidden_check: HWND,
    scope_label: HWND,
    scope_combo: HWND,
    duplicate_badge_check: HWND,
    native_context_menu_check: HWND,
    performance_label: HWND,
    index_mode_combo: HWND,
    performance_status: HWND,
    diagnostics_label: HWND,
    diagnostics_list: HWND,
    index_control: HWND,
    status: HWND,
    roots: Vec<RootInfo>,
    excludes: Vec<String>,
    hotkey: HotkeySpec,
    duplicate_hover_ms: u32,
    default_scope: DefaultSearchScope,
    duplicate_badge: bool,
    native_file_context_menu: bool,
    fuzzy: bool,
    semantic: bool,
    include_hidden: bool,
    index_paused: bool,
    index_mode: IndexMode,
    models: ModelStatus,
    capabilities: Vec<String>,
    terminal: TerminalPreference,
    terminal_command: String,
    startup: bool,
    language: UiLanguage,
    query_behavior: LauncherQueryBehavior,
    query_history_enabled: bool,
    query_history_retention_days: u32,
    default_open: DefaultOpenAction,
    onboarding_completed: bool,
    appearance_mode: AppearanceMode,
    ui_density: UiDensity,
    reduced_motion: bool,
    palette: Palette,
    field_brush: HBRUSH,
    settings_path: PathBuf,
    query_history_path: PathBuf,
    query_macro_path: PathBuf,
    query_macros: Vec<QueryMacro>,
    font: HFONT,
    title_font: HFONT,
    background: HBRUSH,
}

struct WelcomeState {
    hwnd: HWND,
    main: HWND,
    tx: SyncSender<WorkerJob>,
    title: HWND,
    info: HWND,
    roots_label: HWND,
    roots_list: HWND,
    status: HWND,
    start: HWND,
    skip: HWND,
    paths: Vec<(usize, PathBuf)>,
    pending_adds: usize,
    last_error: Option<String>,
    font: HFONT,
    title_font: HFONT,
    background: HBRUSH,
}
thread_local! { static EDIT_PROC: Cell<isize> = const { Cell::new(0) }; }
static SHELL_TX: OnceLock<SyncSender<WorkerJob>> = OnceLock::new();
static SMOKE_JSON_LOCK: Mutex<()> = Mutex::new(());
thread_local! {
    static FULL_SEARCH_CLASS_REGISTERED: Cell<bool> = const { Cell::new(false) };
    static FULL_SEARCH_EDIT_PROC: Cell<isize> = const { Cell::new(0) };
    static ACTION_PANEL_CLASS_REGISTERED: Cell<bool> = const { Cell::new(false) };
    static ACTION_PANEL_EDIT_PROC: Cell<isize> = const { Cell::new(0) };
    static INSPECTOR_CLASS_REGISTERED: Cell<bool> = const { Cell::new(false) };
    static QUICKLOOK_CLASS_REGISTERED: Cell<bool> = const { Cell::new(false) };
}

pub fn run(config_path: Option<std::path::PathBuf>) {
    let smoke_path = std::env::var_os(SMOKE_ENV).map(PathBuf::from);
    if let Some(path) = smoke_path.as_deref() {
        smoke_write(
            path,
            1,
            [
                ("startup", false),
                ("visible", false),
                ("hotkey_registered", false),
            ],
        );
    }
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let config = Config::load(config_path.as_deref()).unwrap_or_default();
    let endpoint = config.ipc.endpoint_name.clone();
    let gui_settings_path_value = smoke_path
        .as_ref()
        .and_then(|_| std::env::var_os(SMOKE_SETTINGS_ENV).map(PathBuf::from))
        .unwrap_or_else(|| gui_settings_path(&config.data.data_dir));
    let full_search_saves_path_value = full_search_saves_path(&config.data.data_dir);
    let full_search_sessions_path_value = full_search_sessions_path(&config.data.data_dir);
    let query_history_path_value = query_history_path(&config.data.data_dir);
    let query_macro_path_value = query_macro_path(&config.data.data_dir);
    let open_history_path_value = open_history_path(&config.data.data_dir);
    let pinned_scope_path_value = pinned_scopes_path(&config.data.data_dir);
    let settings = load_gui_settings(&gui_settings_path_value);
    let query_history_retention_days = settings.query_history_retention_days;
    let query_history_entries =
        load_query_history(&query_history_path_value, query_history_retention_days);
    let open_history_entries =
        load_open_history(&open_history_path_value, query_history_retention_days);
    let query_macros = load_query_macros(&query_macro_path_value);
    let query_history = query_history_entries
        .iter()
        .map(|entry| entry.query.clone())
        .collect::<Vec<_>>();
    let saved_search_candidates = load_saved_searches(&full_search_saves_path_value)
        .into_iter()
        .map(|saved| (saved.name, saved.query))
        .collect::<Vec<_>>();
    let pinned_scope_candidates =
        pinned_scope_candidates(&load_pinned_scopes(&pinned_scope_path_value), &[]);
    let file_buffer_path_value = file_buffer_path(&config.data.data_dir);
    let file_buffer = Arc::new(Mutex::new(load_file_buffer(&file_buffer_path_value)));
    let (job_tx, job_rx) = sync_channel::<WorkerJob>(8);
    let (metadata_tx, metadata_rx) = sync_channel::<WorkerJob>(FULL_SEARCH_METADATA_QUEUE_CAPACITY);
    let (preview_tx, preview_rx) = sync_channel::<WorkerJob>(INSPECTOR_PREVIEW_QUEUE_CAPACITY);
    let (shell_tx, shell_rx) = sync_channel::<WorkerJob>(8);
    let _ = SHELL_TX.set(shell_tx.clone());
    let module: HMODULE = unsafe { GetModuleHandleW(std::ptr::null()) };
    let hwnd = unsafe {
        create_main_window(
            module,
            job_tx.clone(),
            metadata_tx.clone(),
            preview_tx.clone(),
            settings.clone(),
            gui_settings_path_value.clone(),
            full_search_saves_path_value.clone(),
            full_search_sessions_path_value.clone(),
            query_history_path_value.clone(),
            query_macro_path_value.clone(),
            open_history_path_value.clone(),
            query_history_entries,
            open_history_entries,
            settings.query_history_enabled,
            settings.query_history_retention_days,
            query_history,
            query_macros,
            saved_search_candidates,
            pinned_scope_candidates,
            file_buffer.clone(),
            file_buffer_path_value.clone(),
        )
    };
    if hwnd.is_null() {
        eprintln!("unable to create Quick Search window");
        if let Some(path) = smoke_path.as_deref() {
            smoke_write(path, 1, [("startup", false)]);
        }
        return;
    }
    if let Some(path) = smoke_path.as_deref() {
        let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppState;
        if !state_ptr.is_null() {
            unsafe {
                position_main(&mut *state_ptr);
                smoke_merge(
                    path,
                    "startup_window_diagnostics",
                    smoke_window_diagnostics(hwnd, virtual_cursor_position(&*state_ptr).point),
                );
            }
        }
        smoke_write(path, 2, [("startup", true), ("visible", true)]);
    }
    install_tray_icon(hwnd);
    let target = UiTarget(hwnd);
    let ipc_endpoint = endpoint.clone();
    std::thread::spawn(move || ipc_worker(job_rx, target, ipc_endpoint));
    std::thread::spawn(move || shell_worker(shell_rx, target));
    let metadata_endpoint = endpoint.clone();
    let preview_endpoint = endpoint.clone();
    std::thread::spawn(move || full_search_metadata_worker(metadata_rx, target, metadata_endpoint));
    std::thread::spawn(move || inspector_preview_worker(preview_rx, target, preview_endpoint));
    let _ = job_tx.try_send(WorkerJob::Aux(AuxKind::Sources));
    let hotkey_registered = register_hotkey(hwnd, settings.hotkey);
    if let Some(path) = smoke_path.as_deref() {
        smoke_write(path, 3, [("hotkey_registered", hotkey_registered)]);
    }
    let mut message = Win::MSG {
        hwnd: std::ptr::null_mut(),
        message: 0,
        wParam: 0,
        lParam: 0,
        time: 0,
        pt: POINT { x: 0, y: 0 },
    };
    while unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    if let Some(path) = smoke_path.as_deref() {
        smoke_write(path, 8, [("exit_requested", true)]);
    }
    let _ = job_tx.try_send(WorkerJob::Exit);
    let _ = metadata_tx.try_send(WorkerJob::Exit);
    let _ = preview_tx.try_send(WorkerJob::Exit);
    let _ = shell_tx.try_send(WorkerJob::Exit);
}

fn smoke_write<const STATUS_COUNT: usize>(
    path: &Path,
    phase: u64,
    statuses: [(&str, bool); STATUS_COUNT],
) {
    let Ok(_guard) = SMOKE_JSON_LOCK.lock() else {
        return;
    };
    let initial = serde_json::json!({
        "phase": 0_u64,
        "startup": false,
        "visible": false,
        "hotkey_registered": false,
        "hotkey_event": false,
        "hidden": false,
        "hidden_before_quit": false,
        "exit_requested": false,
        "failed": false,
        "aux_visible": false,
        "aux_closed": false,
        "aux_lifecycle_done": false,
        "hotkey_visible_after_aux": false,
        "aux_0_visible": false,
        "aux_1_visible": false,
        "aux_2_visible": false,
        "aux_3_visible": false,
        "aux_4_visible": false,
    });
    let mut value = match std::fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str::<serde_json::Value>(&raw).unwrap_or(initial),
        Err(_) => initial,
    };
    let Some(object) = value.as_object_mut() else {
        return;
    };
    object.insert("phase".to_owned(), serde_json::Value::from(phase));
    for (key, status) in statuses {
        object.insert(key.to_owned(), serde_json::Value::from(status));
    }
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let Ok(raw) = serde_json::to_string(&value) else {
        return;
    };
    let _ = std::fs::write(path, raw + "\n");
}

fn smoke_merge(path: &Path, key: &str, value: serde_json::Value) {
    let Ok(_guard) = SMOKE_JSON_LOCK.lock() else {
        return;
    };
    let initial = serde_json::json!({});
    let mut value_doc = match std::fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str::<serde_json::Value>(&raw).unwrap_or(initial.clone()),
        Err(_) => initial,
    };
    let Some(object) = value_doc.as_object_mut() else {
        return;
    };
    object.insert(key.to_owned(), value);
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let Ok(raw) = serde_json::to_string(&value_doc) else {
        return;
    };
    let _ = std::fs::write(path, raw + "\n");
}

unsafe fn run_hotkey_transaction_smoke(state: &mut AppState) {
    let Some(smoke_path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) else {
        return;
    };
    unsafe { show_settings(state) };
    if state.settings.is_null() {
        smoke_merge(
            &smoke_path,
            "hotkey_settings_visible",
            serde_json::Value::from(false),
        );
        return;
    }
    let settings_ptr =
        unsafe { GetWindowLongPtrW(state.settings, GWLP_USERDATA) } as *mut SettingsState;
    if settings_ptr.is_null() {
        smoke_merge(
            &smoke_path,
            "hotkey_settings_ready",
            serde_json::Value::from(false),
        );
        return;
    }
    let settings = unsafe { &mut *settings_ptr };
    let original = settings.hotkey;
    let Ok(next) = parse_hotkey("ctrl+alt+f7") else {
        return;
    };
    let Ok(conflict) = parse_hotkey("ctrl+alt+f24") else {
        return;
    };
    let Ok(persistence_failure) = parse_hotkey("ctrl+alt+f23") else {
        return;
    };

    let success = unsafe { apply_captured_hotkey(settings, next) }.is_ok();
    let saved = load_gui_settings(&settings.settings_path);
    smoke_merge(
        &smoke_path,
        "hotkey_success",
        serde_json::Value::from(success),
    );
    smoke_merge(
        &smoke_path,
        "hotkey_success_saved",
        serde_json::Value::from(saved.hotkey == next),
    );

    let Some(conflict_guard) = HOTKEY_ID.checked_add(1) else {
        return;
    };
    let conflict_registered = unsafe {
        RegisterHotKey(
            state.hwnd,
            conflict_guard,
            conflict.modifiers,
            u32::from(conflict.vk),
        ) != 0
    };
    let conflict_accepted = if conflict_registered {
        let accepted = unsafe { apply_captured_hotkey(settings, conflict) }.is_ok();
        unsafe { UnregisterHotKey(state.hwnd, conflict_guard) };
        accepted
    } else {
        false
    };
    smoke_merge(
        &smoke_path,
        "hotkey_conflict_registered",
        serde_json::Value::from(conflict_registered),
    );
    smoke_merge(
        &smoke_path,
        "hotkey_conflict_rejected",
        serde_json::Value::from(
            conflict_registered && !conflict_accepted && settings.hotkey == next,
        ),
    );

    let blocker = settings
        .settings_path
        .parent()
        .map(|parent| parent.join("hotkey-persistence-blocker"))
        .unwrap_or_else(|| PathBuf::from("hotkey-persistence-blocker"));
    let blocker_created = std::fs::write(&blocker, b"blocker").is_ok();
    let real_settings_path = settings.settings_path.clone();
    settings.settings_path = blocker.join("gui.toml");
    let persistence_accepted =
        unsafe { apply_captured_hotkey(settings, persistence_failure) }.is_ok();
    settings.settings_path = real_settings_path;
    if blocker_created {
        let _ = std::fs::remove_file(&blocker);
    }
    let saved = load_gui_settings(&settings.settings_path);
    smoke_merge(
        &smoke_path,
        "hotkey_persistence_blocker",
        serde_json::Value::from(blocker_created),
    );
    smoke_merge(
        &smoke_path,
        "hotkey_persistence_rejected",
        serde_json::Value::from(
            blocker_created && !persistence_accepted && settings.hotkey == next,
        ),
    );
    smoke_merge(
        &smoke_path,
        "hotkey_persistence_saved_unchanged",
        serde_json::Value::from(saved.hotkey == next),
    );

    let restored = unsafe { apply_captured_hotkey(settings, original) }.is_ok();
    smoke_merge(
        &smoke_path,
        "hotkey_original_restored",
        serde_json::Value::from(restored),
    );
    smoke_merge(
        &smoke_path,
        "hotkey_settings_visible",
        serde_json::Value::from(true),
    );
}

fn smoke_aux_statuses(state: &AppState) -> [(&'static str, bool); 6] {
    [
        (
            "aux_0_visible",
            unsafe { Win::IsWindowVisible(state.aux[0]) } != 0,
        ),
        (
            "aux_1_visible",
            unsafe { Win::IsWindowVisible(state.aux[1]) } != 0,
        ),
        (
            "aux_2_visible",
            unsafe { Win::IsWindowVisible(state.aux[2]) } != 0,
        ),
        (
            "aux_3_visible",
            unsafe { Win::IsWindowVisible(state.aux[3]) } != 0,
        ),
        (
            "aux_4_visible",
            unsafe { Win::IsWindowVisible(state.aux[4]) } != 0,
        ),
        ("aux_visible", state.active_aux.is_some()),
    ]
}

fn center_of_rect(rect: RECT) -> POINT {
    POINT {
        x: rect
            .left
            .saturating_add((rect.right.saturating_sub(rect.left)) / 2),
        y: rect
            .top
            .saturating_add((rect.bottom.saturating_sub(rect.top)) / 2),
    }
}

fn client_point_lparam(point: POINT) -> LPARAM {
    ((point.x & 0xFFFF) as LPARAM) | (((point.y & 0xFFFF) as LPARAM) << 16)
}

fn smoke_rect_json(rect: RECT) -> serde_json::Value {
    serde_json::json!({
        "left": rect.left,
        "top": rect.top,
        "right": rect.right,
        "bottom": rect.bottom,
    })
}

fn smoke_window_diagnostics(hwnd: HWND, point: POINT) -> serde_json::Value {
    let mut window_rect = RECT::default();
    let mut client_rect = RECT::default();
    let mut monitor_info = MONITORINFO {
        cbSize: u32::try_from(std::mem::size_of::<MONITORINFO>()).unwrap_or(u32::MAX),
        rcMonitor: RECT::default(),
        rcWork: RECT::default(),
        dwFlags: 0,
    };
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let cursor_monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let mut cursor_monitor_info = MONITORINFO {
        cbSize: u32::try_from(std::mem::size_of::<MONITORINFO>()).unwrap_or(u32::MAX),
        rcMonitor: RECT::default(),
        rcWork: RECT::default(),
        dwFlags: 0,
    };
    unsafe {
        Win::GetWindowRect(hwnd, &mut window_rect);
        Win::GetClientRect(hwnd, &mut client_rect);
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut monitor_info);
        GetMonitorInfoW(cursor_monitor, &mut cursor_monitor_info);
    }
    serde_json::json!({
        "point": { "x": point.x, "y": point.y },
        "dpi": dpi,
        "window_rect": smoke_rect_json(window_rect),
        "client_rect": smoke_rect_json(client_rect),
        "monitor_rect": smoke_rect_json(monitor_info.rcMonitor),
        "monitor_work_rect": smoke_rect_json(monitor_info.rcWork),
        "cursor_monitor_rect": smoke_rect_json(cursor_monitor_info.rcMonitor),
        "cursor_monitor_work_rect": smoke_rect_json(cursor_monitor_info.rcWork),
    })
}

fn install_tray_icon(hwnd: HWND) {
    let icon = unsafe { load_app_small_icon() };
    let mut data = NOTIFYICONDATAW {
        cbSize: u32::try_from(std::mem::size_of::<NOTIFYICONDATAW>()).unwrap_or(u32::MAX),
        hWnd: hwnd,
        uID: TRAY_ID,
        uFlags: NIF_MESSAGE | NIF_TIP | if icon.is_null() { 0 } else { NIF_ICON },
        uCallbackMessage: APP_TRAY_ICON,
        hIcon: icon,
        ..NOTIFYICONDATAW::default()
    };
    set_tray_tip(&mut data, "OmniRepere Personal Search");
    if unsafe { Shell_NotifyIconW(NIM_ADD, &data) } == 0 {
        eprintln!("unable to create tray icon");
    }
}

unsafe fn load_app_small_icon() -> Win::HICON {
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    unsafe {
        LoadImageW(
            module,
            APP_ICON_RESOURCE.as_ptr(),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        ) as Win::HICON
    }
}

fn set_tray_tip(data: &mut NOTIFYICONDATAW, tip: &str) {
    let values = wide_utf16(tip);
    let capacity = data.szTip.len();
    for (slot, value) in data.szTip.iter_mut().zip(values).take(capacity) {
        *slot = value;
    }
    if let Some(last) = data.szTip.last_mut() {
        *last = 0;
    }
}

fn remove_tray_icon(hwnd: HWND) {
    let data = NOTIFYICONDATAW {
        cbSize: u32::try_from(std::mem::size_of::<NOTIFYICONDATAW>()).unwrap_or(u32::MAX),
        hWnd: hwnd,
        uID: TRAY_ID,
        ..NOTIFYICONDATAW::default()
    };
    unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
}

unsafe fn show_tray_menu(state: &mut AppState) {
    let menu = Win::CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    for item in tray_menu_items(state.index_paused, state.language) {
        match item {
            TrayMenuItem::Action(id, label) => unsafe {
                Win::AppendMenuW(menu, Win::MF_STRING, id, wide_utf16(&label).as_ptr());
            },
            TrayMenuItem::Separator => unsafe {
                Win::AppendMenuW(menu, Win::MF_SEPARATOR, 0, std::ptr::null());
            },
        }
    }
    let mut point = POINT { x: 0, y: 0 };
    unsafe { Win::GetCursorPos(&mut point) };
    unsafe { Win::SetForegroundWindow(state.hwnd) };
    unsafe {
        Win::TrackPopupMenu(
            menu,
            Win::TPM_RIGHTBUTTON | Win::TPM_BOTTOMALIGN,
            point.x,
            point.y,
            0,
            state.hwnd,
            std::ptr::null(),
        );
    }
    unsafe { Win::DestroyMenu(menu) };
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TrayMenuItem {
    Action(usize, String),
    Separator,
}

fn tray_menu_items(paused: bool, language: UiLanguage) -> Vec<TrayMenuItem> {
    let text = settings_text(language);
    vec![
        TrayMenuItem::Action(TRAY_SEARCH, tray_search_label(language)),
        TrayMenuItem::Action(
            TRAY_FULL_SEARCH,
            if text.english {
                "Open full search"
            } else {
                "打开完整搜索"
            }
            .to_owned(),
        ),
        TrayMenuItem::Action(
            TRAY_SETTINGS,
            if text.english { "Settings" } else { "设置" }.to_owned(),
        ),
        TrayMenuItem::Separator,
        TrayMenuItem::Action(
            TRAY_INDEX_CONTROL,
            index_control_label(paused, text).to_owned(),
        ),
        TrayMenuItem::Separator,
        TrayMenuItem::Action(
            TRAY_QUIT,
            if text.english {
                "Quit OmniRepere GUI"
            } else {
                "退出 OmniRepere GUI"
            }
            .to_owned(),
        ),
    ]
}

fn tray_search_label(language: UiLanguage) -> String {
    if settings_text(language).english {
        "Search".to_owned()
    } else {
        "搜索".to_owned()
    }
}

fn register_hotkey(hwnd: HWND, hotkey: HotkeySpec) -> bool {
    unsafe { RegisterHotKey(hwnd, HOTKEY_ID, hotkey.modifiers, u32::from(hotkey.vk)) != 0 }
}

fn apply_hotkey(hwnd: HWND, next: HotkeySpec, current: HotkeySpec) -> bool {
    unsafe { UnregisterHotKey(hwnd, HOTKEY_ID) };
    if register_hotkey(hwnd, next) {
        return true;
    }
    register_hotkey(hwnd, current);
    false
}

fn full_search_saves_path(data_dir: &Path) -> PathBuf {
    data_dir.join("full-search-saves.toml")
}

fn full_search_sessions_path(data_dir: &Path) -> PathBuf {
    data_dir.join("full-search-sessions.toml")
}

fn query_history_path(data_dir: &Path) -> PathBuf {
    data_dir.join("query-history.toml")
}

fn query_macro_path(data_dir: &Path) -> PathBuf {
    data_dir.join("query-macros.toml")
}

fn pinned_scopes_path(data_dir: &Path) -> PathBuf {
    data_dir.join("pinned-scopes.toml")
}

fn pinned_scope_candidates(
    scopes: &[PinnedScope],
    source_roots: &[(i64, String)],
) -> Vec<(String, String)> {
    scopes
        .iter()
        .take(PINNED_SCOPE_MAX)
        .filter_map(|scope| {
            let path = scope.path_prefix.as_deref().or_else(|| {
                let root_id = scope.root_id?;
                source_roots
                    .iter()
                    .find(|(candidate, _)| u64::try_from(*candidate).ok() == Some(root_id))
                    .map(|(_, path)| path.as_str())
            })?;
            (!path.is_empty()
                && !path.contains('\0')
                && !path.chars().any(char::is_control)
                && !path.chars().any(char::is_whitespace))
            .then(|| (scope.label.clone(), format!("path:{path}")))
        })
        .collect()
}

fn open_history_path(data_dir: &Path) -> PathBuf {
    data_dir.join("open-history.toml")
}

fn parse_query_macros(raw: &str) -> Vec<QueryMacro> {
    toml::from_str::<toml::Table>(raw)
        .ok()
        .and_then(|table| table.get("macros").and_then(toml::Value::as_array).cloned())
        .map(|items| {
            items
                .into_iter()
                .filter_map(|item| {
                    let table = item.as_table()?;
                    let name = query_macro_name(table.get("name")?.as_str()?)?;
                    let expansion = table.get("expansion")?.as_str()?.trim();
                    if expansion.is_empty()
                        || expansion.chars().count() > QUERY_MACRO_EXPANSION_MAX_CHARS
                        || expansion.contains('\0')
                    {
                        return None;
                    }
                    Some(QueryMacro {
                        name: name.to_owned(),
                        expansion: expansion.to_owned(),
                    })
                })
                .fold(Vec::new(), |mut macros, entry| {
                    macros.retain(|macro_item: &QueryMacro| macro_item.name != entry.name);
                    macros.push(entry);
                    macros
                })
                .into_iter()
                .rev()
                .take(QUERY_MACRO_MAX)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect()
        })
        .unwrap_or_default()
}

fn query_macro_name(raw: &str) -> Option<&str> {
    let name = raw.trim();
    if name.is_empty()
        || name.chars().count() > QUERY_MACRO_NAME_MAX_CHARS
        || name.contains('\0')
        || name.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(name)
}

fn load_query_macros(path: &Path) -> Vec<QueryMacro> {
    std::fs::File::open(path)
        .ok()
        .and_then(|mut file| {
            let mut raw = Vec::with_capacity(QUERY_MACRO_FILE_MAX_BYTES + 1);
            (&mut file)
                .take(QUERY_MACRO_FILE_MAX_BYTES as u64 + 1)
                .read_to_end(&mut raw)
                .ok()?;
            if raw.len() > QUERY_MACRO_FILE_MAX_BYTES {
                return None;
            }
            String::from_utf8(raw).ok()
        })
        .map(|raw| parse_query_macros(&raw))
        .unwrap_or_default()
}

fn save_query_macros(path: &Path, macros: &[QueryMacro]) -> Result<(), &'static str> {
    if macros.len() > QUERY_MACRO_MAX {
        return Err("搜索宏数量超过上限");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| "无法创建搜索宏目录")?;
    }
    let items = macros
        .iter()
        .filter(|entry| {
            query_macro_name(&entry.name).is_some()
                && !entry.expansion.trim().is_empty()
                && entry.expansion.chars().count() <= QUERY_MACRO_EXPANSION_MAX_CHARS
                && !entry.expansion.contains('\0')
        })
        .map(|entry| {
            let mut table = toml::Table::new();
            table.insert("name".to_owned(), toml::Value::String(entry.name.clone()));
            table.insert(
                "expansion".to_owned(),
                toml::Value::String(entry.expansion.clone()),
            );
            toml::Value::Table(table)
        })
        .collect::<Vec<_>>();
    let mut root = toml::Table::new();
    root.insert("macros".to_owned(), toml::Value::Array(items));
    let raw = toml::to_string(&root).map_err(|_| "无法序列化搜索宏")?;
    let temporary = path.with_extension("toml.tmp");
    {
        let mut file = std::fs::File::create(&temporary).map_err(|_| "无法写入搜索宏")?;
        file.write_all(raw.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|_| "无法写入搜索宏")?;
    }
    std::fs::rename(&temporary, path).map_err(|_| "无法提交搜索宏")
}

fn parse_pinned_scopes(raw: &str) -> Vec<PinnedScope> {
    toml::from_str::<toml::Table>(raw)
        .ok()
        .and_then(|table| table.get("scopes").and_then(toml::Value::as_array).cloned())
        .map(|items| {
            items
                .into_iter()
                .filter_map(|item| {
                    let table = item.as_table()?;
                    let label = table.get("label")?.as_str()?.trim();
                    let root_id = table
                        .get("root_id")
                        .and_then(toml::Value::as_integer)
                        .and_then(|value| u64::try_from(value).ok());
                    let path_prefix = table
                        .get("path_prefix")
                        .and_then(toml::Value::as_str)
                        .and_then(full_search_bounded_path_prefix);
                    if label.is_empty()
                        || label.chars().count() > PINNED_SCOPE_LABEL_MAX_CHARS
                        || label.contains('\0')
                        || (root_id.is_none() && path_prefix.is_none())
                    {
                        return None;
                    }
                    Some(PinnedScope {
                        label: label.to_owned(),
                        root_id,
                        path_prefix,
                    })
                })
                .fold(Vec::new(), |mut scopes, scope| {
                    scopes.retain(|existing: &PinnedScope| {
                        existing.root_id != scope.root_id
                            || existing.path_prefix != scope.path_prefix
                    });
                    scopes.push(scope);
                    scopes
                })
                .into_iter()
                .rev()
                .take(PINNED_SCOPE_MAX)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect()
        })
        .unwrap_or_default()
}

fn load_pinned_scopes(path: &Path) -> Vec<PinnedScope> {
    std::fs::File::open(path)
        .ok()
        .and_then(|mut file| {
            let mut raw = Vec::with_capacity(PINNED_SCOPE_FILE_MAX_BYTES + 1);
            (&mut file)
                .take(PINNED_SCOPE_FILE_MAX_BYTES as u64 + 1)
                .read_to_end(&mut raw)
                .ok()?;
            if raw.len() > PINNED_SCOPE_FILE_MAX_BYTES {
                return None;
            }
            String::from_utf8(raw).ok()
        })
        .map(|raw| parse_pinned_scopes(&raw))
        .unwrap_or_default()
}

fn save_pinned_scopes(path: &Path, scopes: &[PinnedScope]) -> Result<(), &'static str> {
    if scopes.len() > PINNED_SCOPE_MAX {
        return Err("固定 Scope 数量超过上限");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| "无法创建固定 Scope 目录")?;
    }
    let items = scopes
        .iter()
        .filter(|scope| {
            !scope.label.trim().is_empty()
                && scope.label.chars().count() <= PINNED_SCOPE_LABEL_MAX_CHARS
                && !scope.label.contains('\0')
                && (scope.root_id.is_some() || scope.path_prefix.is_some())
                && scope
                    .path_prefix
                    .as_ref()
                    .map(|prefix| full_search_bounded_path_prefix(prefix).is_some())
                    .unwrap_or(true)
        })
        .map(|scope| {
            let mut table = toml::Table::new();
            table.insert(
                "label".to_owned(),
                toml::Value::String(scope.label.trim().to_owned()),
            );
            if let Some(root_id) = scope.root_id {
                table.insert(
                    "root_id".to_owned(),
                    toml::Value::Integer(i64::try_from(root_id).unwrap_or(i64::MAX)),
                );
            }
            if let Some(path_prefix) = scope.path_prefix.as_ref() {
                table.insert(
                    "path_prefix".to_owned(),
                    toml::Value::String(path_prefix.clone()),
                );
            }
            toml::Value::Table(table)
        })
        .collect::<Vec<_>>();
    let mut root = toml::Table::new();
    root.insert("scopes".to_owned(), toml::Value::Array(items));
    let raw = toml::to_string(&root).map_err(|_| "无法序列化固定 Scope")?;
    let temporary = path.with_extension("toml.tmp");
    {
        let mut file = std::fs::File::create(&temporary).map_err(|_| "无法写入固定 Scope")?;
        file.write_all(raw.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|_| "无法写入固定 Scope")?;
    }
    std::fs::rename(&temporary, path).map_err(|_| "无法提交固定 Scope")
}

fn full_search_kind_key(filter: Option<&str>) -> String {
    filter.unwrap_or("all").to_owned()
}

fn full_search_kind_from_key(value: &str) -> Option<&'static str> {
    FULL_SEARCH_KIND_VALUES
        .iter()
        .find(|item| item.map(|kind| kind) == Some(value))
        .copied()
        .flatten()
}

fn bounded_saved_search_text(value: String, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        value
    } else {
        value.chars().take(max_chars).collect()
    }
}

fn full_search_view_index(view: FullSearchView) -> usize {
    FullSearchView::ALL
        .iter()
        .position(|item| *item == view)
        .unwrap_or(0)
}

fn full_search_view(selected: usize) -> FullSearchView {
    FullSearchView::ALL
        .get(selected)
        .copied()
        .unwrap_or(FullSearchView::List)
}

unsafe fn set_full_search_view(state: &mut FullSearchState, view: FullSearchView) {
    state.view = view;
    Win::ShowWindow(
        state.list,
        if view == FullSearchView::List {
            SW_SHOW
        } else {
            SW_HIDE
        },
    );
    Win::ShowWindow(
        state.details_list,
        if view == FullSearchView::Details {
            SW_SHOW
        } else {
            SW_HIDE
        },
    );
    Win::ShowWindow(
        state.gallery_list,
        if view == FullSearchView::Gallery {
            SW_SHOW
        } else {
            SW_HIDE
        },
    );
    Win::ShowWindow(
        state.timeline_list,
        if view == FullSearchView::Timeline {
            SW_SHOW
        } else {
            SW_HIDE
        },
    );
    refresh_full_search_results(state);
}

unsafe fn populate_full_search_details_columns(list: HWND, dpi: i32) {
    let columns: [(&str, i32); 6] = [
        ("名称", 220),
        ("类型", 90),
        ("路径", 320),
        ("修改时间", 150),
        ("大小", 100),
        ("重复", 90),
    ];
    for (index, (title, width_dp)) in columns.into_iter().enumerate() {
        insert_full_search_details_column(list, index as i32, title, width_dp, dpi);
    }
}

unsafe fn insert_full_search_details_column(
    list: HWND,
    index: i32,
    title: &str,
    width_dp: i32,
    dpi: i32,
) {
    let mut title_buffer = wide_utf16(title);
    let column = LVCOLUMNW {
        mask: LVCF_FMT | LVCF_TEXT | LVCF_WIDTH,
        fmt: LVCFMT_LEFT,
        cx: scaled(width_dp, dpi),
        pszText: title_buffer.as_mut_ptr(),
        cchTextMax: title_buffer.len().saturating_sub(1) as i32,
        iSubItem: index,
        ..LVCOLUMNW::default()
    };
    Win::SendMessageW(
        list,
        LVM_INSERTCOLUMNW,
        index as usize,
        &column as *const LVCOLUMNW as LPARAM,
    );
}

fn full_search_size_text(size: Option<u64>) -> String {
    const UNIT: u64 = 1024;
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let Some(size) = size else {
        return "-".to_owned();
    };
    let mut value = size;
    let mut unit_index = 0;
    while value >= UNIT && unit_index + 1 < UNITS.len() {
        value /= UNIT;
        unit_index += 1;
    }
    if unit_index == 0 {
        format!("{value} {}", UNITS[0])
    } else {
        let fraction = (size % UNIT) as f64 / UNIT as f64;
        format!("{:.2} {}", value as f64 + fraction, UNITS[unit_index])
    }
}

fn full_search_modified_text(mtime_ms: Option<u64>) -> String {
    const FILETIME_TICKS_PER_MS: u64 = 10_000;
    const UNIX_EPOCH_FILETIME_TICKS: u64 = 116_444_736_000_000_000;
    let Some(mtime_ms) = mtime_ms else {
        return "-".to_owned();
    };
    let Some(ticks) = mtime_ms
        .checked_mul(FILETIME_TICKS_PER_MS)
        .and_then(|value| value.checked_add(UNIX_EPOCH_FILETIME_TICKS))
    else {
        return "-".to_owned();
    };
    let file_time = FILETIME {
        dwLowDateTime: (ticks & 0xFFFF_FFFF) as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    if unsafe { FileTimeToSystemTime(&file_time, &mut utc) } == 0
        || unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) } == 0
    {
        return "-".to_owned();
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute
    )
}

fn full_search_details_cell(hit: &SearchHit, column: usize) -> String {
    let value = match column {
        0 => hit.name.clone(),
        1 => type_badge_label(hit).to_owned(),
        2 => hit.path.clone(),
        3 => full_search_modified_text(hit.indexed_mtime_ms),
        4 => full_search_size_text(hit.indexed_size),
        5 => hit.duplicates.to_string(),
        _ => String::new(),
    };
    bounded_saved_search_text(value, FULL_SEARCH_DETAIL_TEXT_MAX_CHARS)
}

unsafe fn copy_utf16_to_display_buffer(dest: *mut u16, capacity: i32, text: &str) {
    if dest.is_null() || capacity <= 0 {
        return;
    }
    let capacity = capacity as usize;
    let copied = text.encode_utf16().take(capacity.saturating_sub(1));
    let mut written = 0usize;
    for unit in copied {
        unsafe {
            *dest.add(written) = unit;
        }
        written += 1;
    }
    unsafe {
        *dest.add(written) = 0;
    }
}

fn saved_search_name_from_query(query: &str) -> String {
    let name = bounded_saved_search_text(query.trim().to_owned(), FULL_SEARCH_SAVED_NAME_MAX_CHARS);
    if name.is_empty() {
        "未命名搜索".to_owned()
    } else {
        name
    }
}

fn parse_civil_date(value: &str) -> Option<CivilDate> {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = value.get(0..4)?.parse::<i64>().ok()?;
    let month = value.get(5..7)?.parse::<u32>().ok()?;
    let day = value.get(8..10)?.parse::<u32>().ok()?;
    let date = CivilDate { year, month, day };
    if !(1..=9999).contains(&year) || civil_date_to_epoch_days(date).is_none() {
        return None;
    }
    Some(date)
}

fn format_civil_date(date: CivilDate) -> String {
    format!("{:04}-{:02}-{:02}", date.year, date.month, date.day)
}

fn current_civil_date() -> CivilDate {
    let mut now = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut now) };
    CivilDate {
        year: i64::from(now.wYear),
        month: u32::from(now.wMonth),
        day: u32::from(now.wDay),
    }
}

fn default_custom_date_range() -> (CivilDate, CivilDate) {
    let end = current_civil_date();
    let start = civil_date_to_epoch_days(end)
        .and_then(|days| days.checked_sub(30))
        .and_then(epoch_days_to_civil_date)
        .unwrap_or(end);
    (start, end)
}

fn civil_date_to_system_time(date: CivilDate) -> Option<SYSTEMTIME> {
    let year = u16::try_from(date.year).ok()?;
    let month = u16::try_from(date.month).ok()?;
    let day = u16::try_from(date.day).ok()?;
    Some(SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDayOfWeek: 0,
        wDay: day,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    })
}

fn persisted_full_search_session_from_session(
    session: &FullSearchSession,
) -> Option<PersistedFullSearchSession> {
    session.pinned.then(|| PersistedFullSearchSession {
        query: bounded_saved_search_text(session.query.clone(), FULL_SEARCH_QUERY_MAX_CHARS),
        kind_filter: full_search_kind_key(session.kind_filter),
        time_filter: session.time_filter.key().to_owned(),
        size_filter: session.size_filter.key().to_owned(),
        source_filter: session.source_filter,
        extension_filter: full_search_extension_key(&session.extension_filter),
        path_prefix_filter: session
            .path_prefix_filter
            .as_deref()
            .and_then(full_search_bounded_path_prefix),
        relation_filter: session.relation_filter.key().to_owned(),
        content_source_filter: session.content_source_filter.key().to_owned(),
        custom_start_date: format_civil_date(session.custom_start_date),
        custom_end_date: format_civil_date(session.custom_end_date),
        sort: session.sort,
        view: session.view,
        selected_object_id: session.selected_object_id,
    })
}

fn parse_pinned_full_search_sessions(raw: &str) -> Vec<FullSearchSession> {
    toml::from_str::<toml::Table>(raw)
        .ok()
        .and_then(|table| {
            table
                .get("sessions")
                .and_then(toml::Value::as_array)
                .cloned()
        })
        .map(|items| {
            items
                .into_iter()
                .filter_map(|item| {
                    let item = item.as_table()?;
                    let query = item.get("query").and_then(toml::Value::as_str)?;
                    if query.trim().is_empty() {
                        return None;
                    }
                    let time_filter = item
                        .get("time_filter")
                        .and_then(toml::Value::as_str)
                        .and_then(FullSearchTimeRange::parse)
                        .unwrap_or(FullSearchTimeRange::All);
                    let (default_start, default_end) = default_custom_date_range();
                    let custom_start_date = item
                        .get("custom_start_date")
                        .and_then(toml::Value::as_str)
                        .and_then(parse_civil_date)
                        .unwrap_or(default_start);
                    let custom_end_date = item
                        .get("custom_end_date")
                        .and_then(toml::Value::as_str)
                        .and_then(parse_civil_date)
                        .unwrap_or(default_end);
                    let size_filter = item
                        .get("size_filter")
                        .and_then(toml::Value::as_str)
                        .and_then(FullSearchSizeRange::parse)
                        .unwrap_or(FullSearchSizeRange::All);
                    let source_filter = item
                        .get("source_filter")
                        .and_then(toml::Value::as_integer)
                        .and_then(|value| u64::try_from(value).ok())
                        .filter(|value| *value != 0);
                    let relation_filter = item
                        .get("relation_filter")
                        .and_then(toml::Value::as_str)
                        .and_then(FullSearchRelationFilter::parse)
                        .unwrap_or(FullSearchRelationFilter::All);
                    let content_source_filter = item
                        .get("content_source_filter")
                        .and_then(toml::Value::as_str)
                        .and_then(FullSearchContentSource::parse)
                        .unwrap_or(FullSearchContentSource::All);
                    let sort = item
                        .get("sort")
                        .and_then(toml::Value::as_str)
                        .and_then(FullSearchSort::parse)
                        .unwrap_or(FullSearchSort::Relevance);
                    let view = item
                        .get("view")
                        .and_then(toml::Value::as_str)
                        .and_then(FullSearchView::parse)
                        .unwrap_or(FullSearchView::List);
                    Some(FullSearchSession {
                        query: bounded_saved_search_text(
                            query.to_owned(),
                            FULL_SEARCH_QUERY_MAX_CHARS,
                        ),
                        submitted_query: String::new(),
                        generation: 0,
                        active_generation: 0,
                        hits: Vec::new(),
                        evidence: Vec::new(),
                        created_meta: Vec::new(),
                        selected: 0,
                        selected_object_id: item
                            .get("selected_object_id")
                            .and_then(toml::Value::as_str)
                            .and_then(|value| value.parse().ok()),
                        status_text: String::new(),
                        kind_filter: item
                            .get("kind_filter")
                            .and_then(toml::Value::as_str)
                            .map(full_search_kind_key_from_string)
                            .and_then(|key| full_search_kind_from_key(&key)),
                        time_filter,
                        size_filter,
                        source_filter,
                        extension_filter: item
                            .get("extension_filter")
                            .and_then(toml::Value::as_str)
                            .map(full_search_extension_key)
                            .unwrap_or_default(),
                        path_prefix_filter: item
                            .get("path_prefix_filter")
                            .and_then(toml::Value::as_str)
                            .and_then(full_search_bounded_path_prefix),
                        relation_filter,
                        content_source_filter,
                        custom_start_date,
                        custom_end_date,
                        sort,
                        view,
                        relevance_order: Vec::new(),
                        pinned: true,
                    })
                })
                .take(FULL_SEARCH_MAX_SESSIONS)
                .collect()
        })
        .unwrap_or_default()
}

fn load_pinned_full_search_sessions(path: &Path) -> Vec<FullSearchSession> {
    std::fs::metadata(path)
        .ok()
        .filter(|metadata| metadata.len() <= FULL_SEARCH_SESSIONS_FILE_MAX_BYTES)
        .and_then(|_| std::fs::read_to_string(path).ok())
        .map(|raw| parse_pinned_full_search_sessions(&raw))
        .unwrap_or_default()
}

fn save_pinned_full_search_sessions(
    path: &Path,
    sessions: &[FullSearchSession],
) -> Result<(), &'static str> {
    let pinned = sessions
        .iter()
        .filter(|session| session.pinned)
        .filter_map(persisted_full_search_session_from_session)
        .take(FULL_SEARCH_MAX_SESSIONS)
        .collect::<Vec<_>>();
    if pinned.len() > FULL_SEARCH_MAX_SESSIONS {
        return Err("固定搜索会话数量超过上限");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| "无法创建固定会话目录")?;
    }
    let items = pinned
        .iter()
        .map(|session| {
            let mut table = toml::Table::new();
            table.insert(
                "query".to_owned(),
                toml::Value::String(session.query.clone()),
            );
            table.insert(
                "kind_filter".to_owned(),
                toml::Value::String(full_search_kind_key_from_string(&session.kind_filter)),
            );
            table.insert(
                "time_filter".to_owned(),
                toml::Value::String(session.time_filter.clone()),
            );
            table.insert(
                "size_filter".to_owned(),
                toml::Value::String(session.size_filter.clone()),
            );
            if let Some(source_filter) = session.source_filter {
                table.insert(
                    "source_filter".to_owned(),
                    toml::Value::Integer(i64::try_from(source_filter).unwrap_or(i64::MAX)),
                );
            }
            table.insert(
                "extension_filter".to_owned(),
                toml::Value::String(session.extension_filter.clone()),
            );
            if let Some(path_prefix_filter) = session.path_prefix_filter.as_ref() {
                table.insert(
                    "path_prefix_filter".to_owned(),
                    toml::Value::String(path_prefix_filter.clone()),
                );
            }
            table.insert(
                "relation_filter".to_owned(),
                toml::Value::String(session.relation_filter.clone()),
            );
            table.insert(
                "content_source_filter".to_owned(),
                toml::Value::String(session.content_source_filter.clone()),
            );
            table.insert(
                "custom_start_date".to_owned(),
                toml::Value::String(session.custom_start_date.clone()),
            );
            table.insert(
                "custom_end_date".to_owned(),
                toml::Value::String(session.custom_end_date.clone()),
            );
            table.insert(
                "sort".to_owned(),
                toml::Value::String(session.sort.key().to_owned()),
            );
            if let Some(selected_object_id) = session.selected_object_id {
                table.insert(
                    "selected_object_id".to_owned(),
                    toml::Value::String(selected_object_id.to_string()),
                );
            }
            toml::Value::Table(table)
        })
        .collect::<toml::value::Array>();
    let mut root = toml::Table::new();
    root.insert("sessions".to_owned(), toml::Value::Array(items));
    let raw = toml::to_string(&root).map_err(|_| "无法序列化固定会话")?;
    let temporary = path.with_extension("toml.tmp");
    {
        let mut file = std::fs::File::create(&temporary).map_err(|_| "无法写入固定会话")?;
        file.write_all(raw.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|_| "无法写入固定会话")?;
    }
    std::fs::rename(&temporary, path).map_err(|_| "无法提交固定会话")?;
    Ok(())
}

fn parse_saved_searches(raw: &str) -> Vec<SavedSearch> {
    toml::from_str::<toml::Table>(raw)
        .ok()
        .and_then(|table| {
            table
                .get("saved_searches")
                .and_then(toml::Value::as_array)
                .cloned()
        })
        .map(|items| {
            items
                .into_iter()
                .filter_map(|item| {
                    let item = item.as_table()?;
                    let name = item.get("name").and_then(toml::Value::as_str)?;
                    let query = item.get("query").and_then(toml::Value::as_str)?;
                    if name.trim().is_empty() || query.trim().is_empty() {
                        return None;
                    }
                    let kind_filter = item
                        .get("kind_filter")
                        .and_then(toml::Value::as_str)
                        .map(full_search_kind_key_from_string)
                        .unwrap_or_else(|| "all".to_owned());
                    let time_filter = item
                        .get("time_filter")
                        .and_then(toml::Value::as_str)
                        .and_then(FullSearchTimeRange::parse)
                        .unwrap_or(FullSearchTimeRange::All);
                    let (default_start, default_end) = default_custom_date_range();
                    let custom_start_date = item
                        .get("custom_start_date")
                        .and_then(toml::Value::as_str)
                        .and_then(parse_civil_date)
                        .unwrap_or(default_start);
                    let custom_end_date = item
                        .get("custom_end_date")
                        .and_then(toml::Value::as_str)
                        .and_then(parse_civil_date)
                        .unwrap_or(default_end);
                    let size_filter = item
                        .get("size_filter")
                        .and_then(toml::Value::as_str)
                        .and_then(FullSearchSizeRange::parse)
                        .unwrap_or(FullSearchSizeRange::All);
                    let source_filter = item
                        .get("source_filter")
                        .and_then(toml::Value::as_integer)
                        .and_then(|value| u64::try_from(value).ok())
                        .filter(|value| *value != 0);
                    let extension_filter = item
                        .get("extension_filter")
                        .and_then(toml::Value::as_str)
                        .map(full_search_extension_key)
                        .unwrap_or_default();
                    let relation_filter = item
                        .get("relation_filter")
                        .and_then(toml::Value::as_str)
                        .and_then(FullSearchRelationFilter::parse)
                        .unwrap_or(FullSearchRelationFilter::All);
                    let content_source_filter = item
                        .get("content_source_filter")
                        .and_then(toml::Value::as_str)
                        .and_then(FullSearchContentSource::parse)
                        .unwrap_or(FullSearchContentSource::All);
                    let sort = item
                        .get("sort")
                        .and_then(toml::Value::as_str)
                        .and_then(FullSearchSort::parse)
                        .unwrap_or(FullSearchSort::Relevance);
                    Some(SavedSearch {
                        name: bounded_saved_search_text(
                            name.trim().to_owned(),
                            FULL_SEARCH_SAVED_NAME_MAX_CHARS,
                        ),
                        query: bounded_saved_search_text(
                            query.to_owned(),
                            FULL_SEARCH_QUERY_MAX_CHARS,
                        ),
                        kind_filter: kind_filter.to_owned(),
                        time_filter: time_filter.key().to_owned(),
                        size_filter: size_filter.key().to_owned(),
                        source_filter,
                        extension_filter,
                        relation_filter: relation_filter.key().to_owned(),
                        content_source_filter: content_source_filter.key().to_owned(),
                        custom_start_date: format_civil_date(custom_start_date),
                        custom_end_date: format_civil_date(custom_end_date),
                        sort,
                    })
                })
                .take(FULL_SEARCH_SAVED_MAX)
                .collect()
        })
        .unwrap_or_default()
}

fn load_saved_searches(path: &Path) -> Vec<SavedSearch> {
    std::fs::metadata(path)
        .ok()
        .filter(|metadata| metadata.len() <= FULL_SEARCH_SAVED_FILE_MAX_BYTES)
        .and_then(|_| std::fs::read_to_string(path).ok())
        .map(|raw| parse_saved_searches(&raw))
        .unwrap_or_default()
}

fn save_saved_searches(path: &Path, saved: &[SavedSearch]) -> Result<(), &'static str> {
    if saved.len() > FULL_SEARCH_SAVED_MAX {
        return Err("保存搜索数量超过上限");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| "无法创建保存搜索目录")?;
    }
    let items = saved
        .iter()
        .map(|item| {
            let mut table = toml::Table::new();
            table.insert("name".to_owned(), toml::Value::String(item.name.clone()));
            table.insert("query".to_owned(), toml::Value::String(item.query.clone()));
            table.insert(
                "kind_filter".to_owned(),
                toml::Value::String(full_search_kind_key_from_string(&item.kind_filter)),
            );
            table.insert(
                "time_filter".to_owned(),
                toml::Value::String(item.time_filter.clone()),
            );
            table.insert(
                "size_filter".to_owned(),
                toml::Value::String(item.size_filter.clone()),
            );
            table.insert(
                "extension_filter".to_owned(),
                toml::Value::String(item.extension_filter.clone()),
            );
            table.insert(
                "relation_filter".to_owned(),
                toml::Value::String(item.relation_filter.clone()),
            );
            table.insert(
                "content_source_filter".to_owned(),
                toml::Value::String(item.content_source_filter.clone()),
            );
            table.insert(
                "custom_start_date".to_owned(),
                toml::Value::String(item.custom_start_date.clone()),
            );
            table.insert(
                "custom_end_date".to_owned(),
                toml::Value::String(item.custom_end_date.clone()),
            );
            if let Some(source_filter) = item.source_filter {
                table.insert(
                    "source_filter".to_owned(),
                    toml::Value::Integer(i64::try_from(source_filter).unwrap_or(i64::MAX)),
                );
            }
            table.insert(
                "sort".to_owned(),
                toml::Value::String(item.sort.key().to_owned()),
            );
            toml::Value::Table(table)
        })
        .collect::<Vec<_>>();
    let mut root = toml::Table::new();
    root.insert("saved_searches".to_owned(), toml::Value::Array(items));
    let raw = toml::to_string(&root).map_err(|_| "无法序列化保存搜索")?;
    let temporary = path.with_extension("toml.tmp");
    {
        let mut file = std::fs::File::create(&temporary).map_err(|_| "无法写入保存搜索")?;
        file.write_all(raw.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|_| "无法写入保存搜索")?;
    }
    std::fs::rename(&temporary, path).map_err(|_| "无法提交保存搜索")
}

fn parse_query_history(raw: &str) -> Vec<QueryHistoryEntry> {
    toml::from_str::<toml::Table>(raw)
        .ok()
        .and_then(|table| {
            table
                .get("queries")
                .and_then(toml::Value::as_array)
                .cloned()
        })
        .map(|items| {
            items
                .into_iter()
                .filter_map(|item| {
                    let table = item.as_table()?;
                    let query = table.get("query")?.as_str()?;
                    let query = query.trim();
                    if query.is_empty() || query.chars().count() > QUERY_HISTORY_ENTRY_MAX_CHARS {
                        return None;
                    }
                    let created_at_ms = table
                        .get("created_at_ms")
                        .and_then(toml::Value::as_integer)
                        .and_then(|value| u64::try_from(value).ok())
                        .unwrap_or(0);
                    Some(QueryHistoryEntry {
                        query: query.to_owned(),
                        created_at_ms,
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .fold(Vec::new(), |mut items, entry| {
                    if items
                        .iter()
                        .all(|existing: &QueryHistoryEntry| existing.query != entry.query)
                    {
                        items.push(entry);
                    }
                    items
                })
        })
        .map(bounded_query_history)
        .unwrap_or_default()
}

fn bounded_query_history(mut entries: Vec<QueryHistoryEntry>) -> Vec<QueryHistoryEntry> {
    if entries.len() > QUERY_HISTORY_MAX {
        let excess = entries.len() - QUERY_HISTORY_MAX;
        entries.drain(..excess);
    }
    entries
}

fn query_history_retention_ms(days: u32) -> u64 {
    u64::from(days).saturating_mul(QUERY_HISTORY_DAY_MS)
}

fn load_query_history(path: &Path, retention_days: u32) -> Vec<QueryHistoryEntry> {
    std::fs::metadata(path)
        .ok()
        .filter(|metadata| metadata.len() <= QUERY_HISTORY_FILE_MAX_BYTES)
        .and_then(|_| std::fs::read_to_string(path).ok())
        .map(|raw| {
            prune_query_history(
                parse_query_history(&raw),
                current_time_ms(),
                query_history_retention_ms(retention_days),
            )
        })
        .unwrap_or_default()
}

fn save_query_history(path: &Path, entries: &[QueryHistoryEntry]) -> Result<(), &'static str> {
    if entries.len() > QUERY_HISTORY_MAX {
        return Err("搜索历史数量超过上限");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| "无法创建搜索历史目录")?;
    }
    let items = entries
        .iter()
        .map(|entry| {
            let mut table = toml::Table::new();
            table.insert("query".to_owned(), toml::Value::String(entry.query.clone()));
            table.insert(
                "created_at_ms".to_owned(),
                toml::Value::Integer(i64::try_from(entry.created_at_ms).unwrap_or(i64::MAX)),
            );
            toml::Value::Table(table)
        })
        .collect::<Vec<_>>();
    let mut root = toml::Table::new();
    root.insert("queries".to_owned(), toml::Value::Array(items));
    let raw = toml::to_string(&root).map_err(|_| "无法序列化搜索历史")?;
    let temporary = path.with_extension("toml.tmp");
    {
        let mut file = std::fs::File::create(&temporary).map_err(|_| "无法写入搜索历史")?;
        file.write_all(raw.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|_| "无法写入搜索历史")?;
    }
    std::fs::rename(&temporary, path).map_err(|_| "无法提交搜索历史")
}

fn current_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn prune_query_history(
    entries: Vec<QueryHistoryEntry>,
    now_ms: u64,
    retention_ms: u64,
) -> Vec<QueryHistoryEntry> {
    entries
        .into_iter()
        .filter(|entry| {
            entry.created_at_ms != 0 && now_ms.saturating_sub(entry.created_at_ms) <= retention_ms
        })
        .collect()
}

fn record_query_history(state: &mut AppState, query: &str) {
    if !state.query_history_enabled {
        return;
    }
    if query.trim().is_empty() || query.chars().count() > QUERY_HISTORY_ENTRY_MAX_CHARS {
        return;
    }
    let mut entries = std::mem::take(&mut state.query_history_entries);
    record_query_history_entry(&mut entries, query);
    state.query_history = entries.iter().map(|entry| entry.query.clone()).collect();
    let save_result = save_query_history(&state.query_history_path, &entries);
    state.query_history_entries = entries;
    if save_result.is_err() {
        state.state.status = "搜索历史保存失败".to_owned();
    }
}

fn record_query_history_entry(entries: &mut Vec<QueryHistoryEntry>, query: &str) -> bool {
    if query.trim().is_empty() || query.chars().count() > QUERY_HISTORY_ENTRY_MAX_CHARS {
        return false;
    }
    entries.retain(|entry| entry.query != query);
    entries.push(QueryHistoryEntry {
        query: query.to_owned(),
        created_at_ms: current_time_ms(),
    });
    if entries.len() > QUERY_HISTORY_MAX {
        let excess = entries.len() - QUERY_HISTORY_MAX;
        entries.drain(..excess);
    }
    true
}

fn parse_open_history(raw: &str) -> Vec<OpenHistoryEntry> {
    toml::from_str::<toml::Table>(raw)
        .ok()
        .and_then(|table| {
            table
                .get("entries")
                .and_then(toml::Value::as_array)
                .cloned()
        })
        .map(|items| {
            items
                .into_iter()
                .filter_map(|item| {
                    let table = item.as_table()?;
                    let path = table.get("path")?.as_str()?;
                    if path.is_empty()
                        || path.len() > MAX_PATH_LEN
                        || path.contains('\0')
                        || Path::new(path).as_os_str().is_empty()
                    {
                        return None;
                    }
                    let opened_at_ms = table
                        .get("opened_at_ms")
                        .and_then(toml::Value::as_integer)
                        .and_then(|value| u64::try_from(value).ok())
                        .unwrap_or(0);
                    let open_count = table
                        .get("open_count")
                        .and_then(toml::Value::as_integer)
                        .and_then(|value| u32::try_from(value).ok())
                        .filter(|value| *value != 0)
                        .unwrap_or(1);
                    Some(OpenHistoryEntry {
                        path: path.to_owned(),
                        opened_at_ms,
                        open_count,
                    })
                })
                .fold(Vec::<OpenHistoryEntry>::new(), |mut entries, entry| {
                    if let Some(existing) = entries
                        .iter_mut()
                        .find(|existing| existing.path == entry.path)
                    {
                        existing.open_count = existing.open_count.saturating_add(entry.open_count);
                        existing.opened_at_ms = existing.opened_at_ms.max(entry.opened_at_ms);
                    } else {
                        entries.push(entry);
                    }
                    entries
                })
        })
        .map(bounded_open_history)
        .unwrap_or_default()
}

fn bounded_open_history(mut entries: Vec<OpenHistoryEntry>) -> Vec<OpenHistoryEntry> {
    if entries.len() > OPEN_HISTORY_MAX {
        let excess = entries.len() - OPEN_HISTORY_MAX;
        entries.drain(..excess);
    }
    entries
}

fn prune_open_history(
    entries: Vec<OpenHistoryEntry>,
    now_ms: u64,
    retention_ms: u64,
) -> Vec<OpenHistoryEntry> {
    entries
        .into_iter()
        .filter(|entry| {
            entry.opened_at_ms != 0 && now_ms.saturating_sub(entry.opened_at_ms) <= retention_ms
        })
        .collect()
}

fn load_open_history(path: &Path, retention_days: u32) -> Vec<OpenHistoryEntry> {
    std::fs::metadata(path)
        .ok()
        .filter(|metadata| metadata.len() <= OPEN_HISTORY_FILE_MAX_BYTES)
        .and_then(|_| std::fs::read_to_string(path).ok())
        .map(|raw| {
            prune_open_history(
                parse_open_history(&raw),
                current_time_ms(),
                query_history_retention_ms(retention_days),
            )
        })
        .unwrap_or_default()
}

fn save_open_history(path: &Path, entries: &[OpenHistoryEntry]) -> Result<(), &'static str> {
    if entries.len() > OPEN_HISTORY_MAX {
        return Err("打开历史数量超过上限");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| "无法创建打开历史目录")?;
    }
    let items = entries
        .iter()
        .map(|entry| {
            let mut table = toml::Table::new();
            table.insert("path".to_owned(), toml::Value::String(entry.path.clone()));
            table.insert(
                "opened_at_ms".to_owned(),
                toml::Value::Integer(i64::try_from(entry.opened_at_ms).unwrap_or(i64::MAX)),
            );
            table.insert(
                "open_count".to_owned(),
                toml::Value::Integer(i64::from(entry.open_count)),
            );
            toml::Value::Table(table)
        })
        .collect::<Vec<_>>();
    let mut root = toml::Table::new();
    root.insert("entries".to_owned(), toml::Value::Array(items));
    let raw = toml::to_string(&root).map_err(|_| "无法序列化打开历史")?;
    let temporary = path.with_extension("toml.tmp");
    {
        let mut file = std::fs::File::create(&temporary).map_err(|_| "无法写入打开历史")?;
        file.write_all(raw.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|_| "无法写入打开历史")?;
    }
    std::fs::rename(&temporary, path).map_err(|_| "无法提交打开历史")
}

fn record_open_history(state: &mut AppState, path: &Path) {
    if !state.query_history_enabled {
        return;
    }
    let Some(path_text) = path.to_str() else {
        return;
    };
    if path_text.is_empty() || path_text.len() > MAX_PATH_LEN || path_text.contains('\0') {
        return;
    }
    let mut entries = std::mem::take(&mut state.open_history_entries);
    record_open_history_entry(&mut entries, path_text);
    let save_result = save_open_history(&state.open_history_path, &entries);
    state.open_history_entries = entries;
    if save_result.is_err() {
        state.state.status = "打开历史保存失败".to_owned();
    }
}

fn record_open_history_entry(entries: &mut Vec<OpenHistoryEntry>, path: &str) -> bool {
    if path.is_empty() || path.len() > MAX_PATH_LEN || path.contains('\0') {
        return false;
    }
    let previous_count = entries
        .iter()
        .find(|entry| entry.path == path)
        .map(|entry| entry.open_count)
        .unwrap_or(0);
    entries.retain(|entry| entry.path != path);
    entries.push(OpenHistoryEntry {
        path: path.to_owned(),
        opened_at_ms: current_time_ms(),
        open_count: previous_count.saturating_add(1).max(1),
    });
    if entries.len() > OPEN_HISTORY_MAX {
        let excess = entries.len() - OPEN_HISTORY_MAX;
        entries.drain(..excess);
    }
    true
}

fn full_search_kind_key_from_string(value: &str) -> String {
    full_search_kind_from_key(value)
        .map(str::to_owned)
        .unwrap_or_else(|| "all".to_owned())
}

fn duplicate_hover_index(value: u32) -> usize {
    DUPLICATE_HOVER_OPTIONS_MS
        .iter()
        .position(|option| *option == value)
        .unwrap_or(if duplicate_hover_ms_is_valid(value) {
            CUSTOM_DUPLICATE_HOVER_INDEX
        } else {
            DUPLICATE_HOVER_OPTIONS_MS
                .iter()
                .position(|option| *option == DEFAULT_DUPLICATE_HOVER_MS)
                .unwrap_or(0)
        })
}

unsafe fn apply_duplicate_hover_edit_visibility(state: &mut SettingsState) {
    let selected = unsafe { Win::SendMessageW(state.duplicate_combo, Win::CB_GETCURSEL, 0, 0) };
    let custom = usize::try_from(selected).ok() == Some(CUSTOM_DUPLICATE_HOVER_INDEX);
    unsafe {
        ShowWindow(
            state.duplicate_edit,
            if custom { Win::SW_SHOW } else { Win::SW_HIDE },
        )
    };
    if custom && unsafe { Win::GetWindowTextLengthW(state.duplicate_edit) } <= 0 {
        let value = if DUPLICATE_HOVER_OPTIONS_MS.contains(&state.duplicate_hover_ms) {
            state.duplicate_hover_ms
        } else {
            DEFAULT_DUPLICATE_HOVER_MS
        };
        unsafe {
            Win::SetWindowTextW(
                state.duplicate_edit,
                wide_utf16(&value.to_string()).as_ptr(),
            )
        };
    }
}

unsafe fn apply_fixed_duplicate_hover(state: &mut SettingsState, value: u32) {
    let next = GuiSettings {
        hotkey: state.hotkey,
        duplicate_hover_ms: value,
        terminal: state.terminal,
        terminal_command: state.terminal_command.clone(),
        fuzzy: state.fuzzy,
        semantic: state.semantic,
        startup: state.startup,
        language: state.language,
        query_behavior: state.query_behavior,
        default_open: state.default_open,
        appearance: state.appearance_mode,
        density: state.ui_density,
        reduced_motion: state.reduced_motion,
        native_file_context_menu: state.native_file_context_menu,
        onboarding_completed: state.onboarding_completed,
        ..default_gui_settings()
    }
    .with_search_defaults(state.default_scope, state.duplicate_badge)
    .with_query_history_defaults(
        state.query_history_enabled,
        state.query_history_retention_days,
    );
    if save_gui_settings(&state.settings_path, &next).is_ok() {
        state.duplicate_hover_ms = value;
        set_settings_status(state, "重复文件悬停展开已更新");
        unsafe { PostMessageW(state.main, APP_DUPLICATE_HOVER_APPLIED, value as usize, 0) };
    } else {
        unsafe {
            Win::SendMessageW(
                state.duplicate_combo,
                Win::CB_SETCURSEL,
                duplicate_hover_index(state.duplicate_hover_ms),
                0,
            )
        };
        set_settings_status(state, "设置保存失败");
    }
    unsafe { apply_duplicate_hover_edit_visibility(state) };
}

unsafe fn apply_custom_duplicate_hover(state: &mut SettingsState) {
    let raw = unsafe { read_edit_text(state.duplicate_edit) };
    let value = match parse_duplicate_hover_ms(&raw) {
        Ok(value) => value,
        Err(error) => {
            set_settings_status(state, error);
            return;
        }
    };
    let next = GuiSettings {
        hotkey: state.hotkey,
        duplicate_hover_ms: value,
        terminal: state.terminal,
        terminal_command: state.terminal_command.clone(),
        fuzzy: state.fuzzy,
        semantic: state.semantic,
        startup: state.startup,
        language: state.language,
        query_behavior: state.query_behavior,
        default_open: state.default_open,
        appearance: state.appearance_mode,
        density: state.ui_density,
        reduced_motion: state.reduced_motion,
        native_file_context_menu: state.native_file_context_menu,
        onboarding_completed: state.onboarding_completed,
        ..default_gui_settings()
    }
    .with_search_defaults(state.default_scope, state.duplicate_badge)
    .with_query_history_defaults(
        state.query_history_enabled,
        state.query_history_retention_days,
    );
    if save_gui_settings(&state.settings_path, &next).is_ok() {
        state.duplicate_hover_ms = value;
        set_settings_status(state, "重复文件悬停展开已更新");
        unsafe { PostMessageW(state.main, APP_DUPLICATE_HOVER_APPLIED, value as usize, 0) };
    } else {
        unsafe {
            Win::SendMessageW(
                state.duplicate_combo,
                Win::CB_SETCURSEL,
                duplicate_hover_index(state.duplicate_hover_ms),
                0,
            )
        };
        set_settings_status(state, "设置保存失败");
    }
    unsafe { apply_duplicate_hover_edit_visibility(state) };
}

fn search_scope_filter(scope: DefaultSearchScope) -> FilterKind {
    match scope {
        DefaultSearchScope::All => FilterKind::All,
        DefaultSearchScope::Documents => FilterKind::Documents,
        DefaultSearchScope::Images => FilterKind::Images,
        DefaultSearchScope::Videos => FilterKind::Videos,
        DefaultSearchScope::Audio => FilterKind::Audio,
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn create_main_window(
    module: HMODULE,
    tx: SyncSender<WorkerJob>,
    metadata_tx: SyncSender<WorkerJob>,
    preview_tx: SyncSender<WorkerJob>,
    settings: GuiSettings,
    gui_settings_path: PathBuf,
    full_search_saves_path: PathBuf,
    full_search_sessions_path: PathBuf,
    query_history_path: PathBuf,
    query_macro_path: PathBuf,
    open_history_path: PathBuf,
    query_history_entries: Vec<QueryHistoryEntry>,
    open_history_entries: Vec<OpenHistoryEntry>,
    query_history_enabled: bool,
    query_history_retention_days: u32,
    query_history: Vec<String>,
    query_macros: Vec<QueryMacro>,
    saved_search_candidates: Vec<(String, String)>,
    pinned_scope_candidates: Vec<(String, String)>,
    file_buffer: FileBuffer,
    file_buffer_storage_path: PathBuf,
) -> HWND {
    let class_name = wide(WINDOW_CLASS);
    let class = WNDCLASSEXW {
        cbSize: u32::try_from(std::mem::size_of::<WNDCLASSEXW>()).unwrap_or(u32::MAX),
        style: Win::CS_HREDRAW | Win::CS_VREDRAW,
        lpfnWndProc: Some(main_window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: module,
        hIcon: std::ptr::null_mut(),
        hCursor: LoadCursorW(std::ptr::null_mut(), Win::IDC_ARROW),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: std::ptr::null_mut(),
    };
    if RegisterClassExW(&class) == 0 {
        return std::ptr::null_mut();
    }
    let aux_class_name = wide(AUX_CLASS);
    let aux_class = WNDCLASSEXW {
        cbSize: u32::try_from(std::mem::size_of::<WNDCLASSEXW>()).unwrap_or(u32::MAX),
        style: Win::CS_HREDRAW | Win::CS_VREDRAW,
        lpfnWndProc: Some(aux_window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: module,
        hIcon: std::ptr::null_mut(),
        hCursor: LoadCursorW(std::ptr::null_mut(), Win::IDC_ARROW),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: aux_class_name.as_ptr(),
        hIconSm: std::ptr::null_mut(),
    };
    if RegisterClassExW(&aux_class) == 0 {
        return std::ptr::null_mut();
    }
    let cursor = cursor_position();
    let monitor = monitor_from_position(std::ptr::null_mut(), cursor);
    let mut dpi_x = 0_u32;
    let mut dpi_y = 0_u32;
    let monitor_dpi_ok =
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } == 0;
    let dpi = monitor_dpi(dpi_x, dpi_y, monitor_dpi_ok).unwrap_or(BASE_DPI);
    let initial_metrics = Metrics::for_dpi_density(dpi, settings.density);
    let initial_height = initial_metrics.box_height + initial_metrics.edge * 2;
    let (initial_left, initial_top) = monitor_work_area(monitor)
        .map(|info| centered_origin(info.rcMonitor, initial_metrics.window_width, initial_height))
        .unwrap_or((Win::CW_USEDEFAULT, Win::CW_USEDEFAULT));
    let full_search_continue_query = load_pinned_full_search_sessions(&full_search_sessions_path)
        .first()
        .map(|session| session.query.clone())
        .unwrap_or_default();
    let mut state = Box::new(AppState {
        hwnd: std::ptr::null_mut(),
        edit: std::ptr::null_mut(),
        quicklook: std::ptr::null_mut(),
        aux: [std::ptr::null_mut(); 5],
        settings: std::ptr::null_mut(),
        welcome: std::ptr::null_mut(),
        full_search: std::ptr::null_mut(),
        welcome_shown: false,
        onboarding_completed: settings.onboarding_completed,
        active_aux: None,
        metrics: initial_metrics,
        dpi,
        fonts: Fonts::new(dpi),
        palette: Palette::resolve(settings.appearance, system_prefers_dark()),
        appearance_mode: settings.appearance,
        ui_density: settings.density,
        reduced_motion: settings.reduced_motion,
        field_brush: CreateSolidBrush(
            Palette::resolve(settings.appearance, system_prefers_dark()).field,
        ),
        tx,
        metadata_tx,
        preview_tx,
        state: SearchState {
            filter: search_scope_filter(settings.default_scope),
            ..SearchState::default()
        },
        extra_filters: Vec::new(),
        time_preset: None,
        selected_root: None,
        source_root_ids: Vec::new(),
        source_roots: Vec::new(),
        index_paused: false,
        search_options: SearchOptions {
            fuzzy: settings.fuzzy,
            semantic: settings.semantic,
        },
        startup: settings.startup,
        language: settings.language,
        query_behavior: settings.query_behavior,
        default_open: settings.default_open,
        default_scope: settings.default_scope,
        hotkey: settings.hotkey,
        duplicate_hover_ms: settings.duplicate_hover_ms,
        duplicate_badge: settings.duplicate_badge,
        native_file_context_menu: settings.native_file_context_menu,
        terminal: settings.terminal,
        terminal_command: settings.terminal_command.clone(),
        hover_started: None,
        gui_settings_path,
        full_search_saves_path,
        full_search_sessions_path,
        query_history_path,
        query_macro_path,
        open_history_path,
        query_history_entries,
        open_history_entries,
        query_history_enabled,
        query_history_retention_days,
        query_history,
        query_macros,
        full_search_continue_query,
        saved_search_candidates,
        pinned_scope_candidates,
        file_buffer,
        file_buffer_path: file_buffer_storage_path,
        height_animation: None,
        smoke_aux_click: None,
        virtual_cursor: None,
        query_suggestions: Vec::new(),
        suggestion_index: 0,
    });
    set_virtual_cursor_from_env(&mut state);
    let state_ptr = Box::into_raw(state);
    let title = wide_utf16("OmniRepere Quick Search");
    let hwnd = CreateWindowExW(
        Win::WS_EX_TOOLWINDOW | Win::WS_EX_TOPMOST,
        class_name.as_ptr(),
        title.as_ptr(),
        Win::WS_POPUP,
        initial_left,
        initial_top,
        initial_metrics.window_width,
        initial_height,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        module,
        state_ptr.cast(),
    );
    if hwnd.is_null() {
        let mut state = Box::from_raw(state_ptr);
        state.fonts.delete_mut();
        DeleteObject(state.field_brush);
        return std::ptr::null_mut();
    }
    (*state_ptr).hwnd = hwnd;
    let edit_class = wide_utf16("EDIT");
    let edit = CreateWindowExW(
        Win::WS_EX_NOPARENTNOTIFY,
        edit_class.as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::ES_AUTOHSCROLL as u32 | Win::ES_LEFT as u32,
        (*state_ptr).metrics.edit_left,
        (*state_ptr).metrics.edit_top,
        100,
        (*state_ptr).metrics.edit_height,
        hwnd,
        EDIT_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if edit.is_null() {
        let mut state = Box::from_raw(state_ptr);
        state.fonts.delete_mut();
        DeleteObject(state.field_brush);
        return std::ptr::null_mut();
    }
    (*state_ptr).edit = edit;
    subclass_edit(edit);
    Win::SendMessageW(edit, Win::WM_SETFONT, (*state_ptr).fonts.input as WPARAM, 1);
    (*state_ptr).aux = [
        create_aux_window(module, hwnd, AuxKind::Schedule),
        create_aux_window(module, hwnd, AuxKind::Collections),
        create_aux_window(module, hwnd, AuxKind::Sources),
        create_aux_window(module, hwnd, AuxKind::Builder),
        create_aux_window(module, hwnd, AuxKind::Filters),
    ];
    apply_window_metrics(hwnd, state_ptr, dpi, false);
    position_main(&mut *state_ptr);
    hwnd
}

fn register_full_search_class(module: HMODULE) -> bool {
    FULL_SEARCH_CLASS_REGISTERED.with(|registered| {
        if registered.get() {
            return true;
        }
        let class_name = wide(FULL_SEARCH_CLASS);
        let class = WNDCLASSEXW {
            cbSize: u32::try_from(std::mem::size_of::<WNDCLASSEXW>()).unwrap_or(u32::MAX),
            style: Win::CS_HREDRAW | Win::CS_VREDRAW,
            lpfnWndProc: Some(full_search_window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: module,
            hIcon: std::ptr::null_mut(),
            hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), Win::IDC_ARROW) },
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        let success = unsafe { RegisterClassExW(&class) } != 0;
        registered.set(success);
        success
    })
}

unsafe fn create_full_search_window(
    module: HMODULE,
    channels: FullSearchWindowChannels,
    resources: FullSearchWindowResources,
    source_roots: Vec<(i64, String)>,
    terminal_config: FullSearchTerminalConfig,
) -> HWND {
    let FullSearchWindowChannels {
        tx,
        metadata_tx,
        preview_tx,
    } = channels;
    if !register_full_search_class(module) {
        return std::ptr::null_mut();
    }
    let cursor = cursor_position();
    let monitor = monitor_from_position(std::ptr::null_mut(), cursor);
    let mut dpi_x = 0_u32;
    let mut dpi_y = 0_u32;
    let monitor_dpi_ok =
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } == 0;
    let dpi = monitor_dpi(dpi_x, dpi_y, monitor_dpi_ok).unwrap_or(BASE_DPI);
    let width = scaled(FULL_SEARCH_WIDTH_DP, dpi);
    let height = scaled(FULL_SEARCH_HEIGHT_DP, dpi);
    let (left, top) = monitor_work_area(monitor)
        .map(|info| centered_origin(info.rcMonitor, width, height))
        .unwrap_or((Win::CW_USEDEFAULT, Win::CW_USEDEFAULT));
    let hwnd = CreateWindowExW(
        0,
        wide(FULL_SEARCH_CLASS).as_ptr(),
        wide_utf16("OmniRepere Full Search").as_ptr(),
        Win::WS_OVERLAPPEDWINDOW,
        left,
        top,
        width,
        height,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        module,
        std::ptr::null_mut(),
    );
    if hwnd.is_null() {
        return std::ptr::null_mut();
    }
    let font = create_font(dpi, FONT_BODY_DP, false);
    if font.is_null() {
        unsafe { DestroyWindow(hwnd) };
        return std::ptr::null_mut();
    }
    let edit_class = wide_utf16("EDIT");
    let edit = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        edit_class.as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::ES_AUTOHSCROLL as u32,
        scaled(16, dpi),
        scaled(60, dpi),
        scaled(FULL_SEARCH_WIDTH_DP - 32, dpi),
        scaled(34, dpi),
        hwnd,
        FULL_SEARCH_EDIT_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if edit.is_null() {
        DeleteObject(font);
        DestroyWindow(hwnd);
        return std::ptr::null_mut();
    }
    Win::SendMessageW(
        edit,
        EM_SETLIMITTEXT,
        FULL_SEARCH_QUERY_MAX_CHARS as WPARAM,
        0,
    );
    subclass_full_search_edit(edit);
    Win::SendMessageW(edit, Win::WM_SETFONT, font as WPARAM, 1);
    let list_class = wide_utf16("LISTBOX");
    let list = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        list_class.as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD
            | Win::WS_VISIBLE
            | Win::WS_TABSTOP
            | Win::WS_VSCROLL
            | Win::LBS_NOTIFY as u32
            | Win::LBS_WANTKEYBOARDINPUT as u32
            | Win::LBS_EXTENDEDSEL as u32
            | Win::LBS_NOINTEGRALHEIGHT as u32,
        scaled(16, dpi),
        scaled(104, dpi),
        scaled(FULL_SEARCH_WIDTH_DP - 32, dpi),
        scaled(FULL_SEARCH_HEIGHT_DP - 160, dpi),
        hwnd,
        FULL_SEARCH_LIST_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if list.is_null() {
        DeleteObject(font);
        DestroyWindow(hwnd);
        return std::ptr::null_mut();
    }
    Win::SendMessageW(list, Win::WM_SETFONT, font as WPARAM, 1);
    let details_list_class = wide_utf16("SysListView32");
    let details_list = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        details_list_class.as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD
            | Win::WS_TABSTOP
            | Win::WS_VSCROLL
            | LVS_REPORT
            | LVS_SINGLESEL
            | LVS_SHOWSELALWAYS
            | LVS_OWNERDATA,
        scaled(16, dpi),
        scaled(104, dpi),
        scaled(FULL_SEARCH_WIDTH_DP - 32, dpi),
        scaled(FULL_SEARCH_HEIGHT_DP - 160, dpi),
        hwnd,
        FULL_SEARCH_DETAILS_LIST_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if details_list.is_null() {
        DeleteObject(font);
        DestroyWindow(hwnd);
        return std::ptr::null_mut();
    }
    Win::SendMessageW(details_list, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(
        details_list,
        LVM_SETEXTENDEDLISTVIEWSTYLE,
        0,
        (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as LPARAM,
    );
    populate_full_search_details_columns(details_list, dpi);
    Win::ShowWindow(details_list, SW_HIDE);
    let gallery_list = CreateWindowExW(
        0,
        details_list_class.as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD
            | Win::WS_TABSTOP
            | Win::WS_VSCROLL
            | LVS_ICON
            | LVS_SINGLESEL
            | LVS_SHOWSELALWAYS
            | LVS_OWNERDATA,
        scaled(16, dpi),
        scaled(104, dpi),
        scaled(FULL_SEARCH_WIDTH_DP - 32, dpi),
        scaled(FULL_SEARCH_HEIGHT_DP - 160, dpi),
        hwnd,
        FULL_SEARCH_GALLERY_LIST_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if gallery_list.is_null() {
        DeleteObject(font);
        DestroyWindow(hwnd);
        return std::ptr::null_mut();
    }
    Win::SendMessageW(gallery_list, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(
        gallery_list,
        LVM_SETEXTENDEDLISTVIEWSTYLE,
        0,
        LVS_EX_DOUBLEBUFFER as LPARAM,
    );
    Win::ShowWindow(gallery_list, SW_HIDE);
    let timeline_list = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        list_class.as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD
            | Win::WS_TABSTOP
            | Win::WS_VSCROLL
            | Win::LBS_NOTIFY as u32
            | Win::LBS_WANTKEYBOARDINPUT as u32
            | Win::LBS_NOINTEGRALHEIGHT as u32,
        scaled(16, dpi),
        scaled(104, dpi),
        scaled(FULL_SEARCH_WIDTH_DP - 32, dpi),
        scaled(FULL_SEARCH_HEIGHT_DP - 160, dpi),
        hwnd,
        FULL_SEARCH_TIMELINE_LIST_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if timeline_list.is_null() {
        DeleteObject(font);
        DestroyWindow(hwnd);
        return std::ptr::null_mut();
    }
    Win::SendMessageW(timeline_list, Win::WM_SETFONT, font as WPARAM, 1);
    Win::ShowWindow(timeline_list, SW_HIDE);
    let status_class = wide_utf16("STATIC");
    let status = CreateWindowExW(
        0,
        status_class.as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | SS_LEFT,
        scaled(16, dpi),
        scaled(FULL_SEARCH_HEIGHT_DP - 50, dpi),
        scaled(FULL_SEARCH_WIDTH_DP - 32, dpi),
        scaled(26, dpi),
        hwnd,
        FULL_SEARCH_STATUS_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if status.is_null() {
        DeleteObject(font);
        DestroyWindow(hwnd);
        return std::ptr::null_mut();
    }
    Win::SendMessageW(status, Win::WM_SETFONT, font as WPARAM, 1);
    let button_class = wide_utf16("BUTTON");
    let buffer_button = CreateWindowExW(
        0,
        button_class.as_ptr(),
        wide_utf16("Buffer").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP,
        scaled(FULL_SEARCH_WIDTH_DP - 116, dpi),
        scaled(FULL_SEARCH_HEIGHT_DP - 50, dpi),
        scaled(100, dpi),
        scaled(26, dpi),
        hwnd,
        FULL_SEARCH_BUFFER_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if buffer_button.is_null() {
        DeleteObject(font);
        DestroyWindow(hwnd);
        return std::ptr::null_mut();
    }
    Win::SendMessageW(buffer_button, Win::WM_SETFONT, font as WPARAM, 1);
    let kind_combo = create_full_search_combo(module, hwnd, font, FULL_SEARCH_KIND_ID, 16, dpi);
    let time_combo = create_full_search_combo(
        module,
        hwnd,
        font,
        FULL_SEARCH_TIME_ID,
        FULL_SEARCH_WIDTH_DP - 336,
        dpi,
    );
    let sort_combo = create_full_search_combo(
        module,
        hwnd,
        font,
        FULL_SEARCH_SORT_ID,
        FULL_SEARCH_WIDTH_DP - 176,
        dpi,
    );
    let view_combo = create_full_search_combo(
        module,
        hwnd,
        font,
        FULL_SEARCH_VIEW_ID,
        FULL_SEARCH_WIDTH_DP - 808,
        dpi,
    );
    let size_combo = create_full_search_combo(
        module,
        hwnd,
        font,
        FULL_SEARCH_SIZE_ID,
        FULL_SEARCH_WIDTH_DP - 506,
        dpi,
    );
    let source_combo = create_full_search_combo(
        module,
        hwnd,
        font,
        FULL_SEARCH_SOURCE_ID,
        FULL_SEARCH_WIDTH_DP - 686,
        dpi,
    );
    let extension_label = CreateWindowExW(
        0,
        status_class.as_ptr(),
        wide_utf16("扩展名").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | SS_RIGHT_STYLE,
        scaled(16, dpi),
        scaled(60, dpi),
        scaled(58, dpi),
        scaled(34, dpi),
        hwnd,
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    let extension_edit = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        edit_class.as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::ES_AUTOHSCROLL as u32,
        scaled(84, dpi),
        scaled(60, dpi),
        scaled(180, dpi),
        scaled(34, dpi),
        hwnd,
        FULL_SEARCH_EXTENSION_EDIT_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let relation_label = CreateWindowExW(
        0,
        status_class.as_ptr(),
        wide_utf16("关系").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | SS_RIGHT_STYLE,
        scaled(276, dpi),
        scaled(60, dpi),
        scaled(34, dpi),
        scaled(34, dpi),
        hwnd,
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    let relation_combo =
        create_full_search_combo(module, hwnd, font, FULL_SEARCH_RELATION_ID, 320, dpi);
    let content_source_label = CreateWindowExW(
        0,
        status_class.as_ptr(),
        wide_utf16("内容来源").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | SS_RIGHT_STYLE,
        scaled(486, dpi),
        scaled(60, dpi),
        scaled(76, dpi),
        scaled(34, dpi),
        hwnd,
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    let content_source_combo =
        create_full_search_combo(module, hwnd, font, FULL_SEARCH_CONTENT_SOURCE_ID, 570, dpi);
    let scope_combo = create_full_search_combo(
        module,
        hwnd,
        font,
        FULL_SEARCH_SCOPE_ID,
        FULL_SEARCH_WIDTH_DP - 396,
        dpi,
    );
    let scope_pin_button = CreateWindowExW(
        0,
        button_class.as_ptr(),
        wide_utf16("Pin").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP,
        scaled(FULL_SEARCH_WIDTH_DP - 216, dpi),
        scaled(60, dpi),
        scaled(64, dpi),
        scaled(34, dpi),
        hwnd,
        FULL_SEARCH_SCOPE_PIN_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let button_class = wide_utf16("BUTTON");
    let back_button = CreateWindowExW(
        0,
        button_class.as_ptr(),
        wide_utf16("◀").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP,
        scaled(160, dpi),
        scaled(16, dpi),
        scaled(34, dpi),
        scaled(30, dpi),
        hwnd,
        FULL_SEARCH_BACK_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let forward_button = CreateWindowExW(
        0,
        button_class.as_ptr(),
        wide_utf16("▶").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP,
        scaled(196, dpi),
        scaled(16, dpi),
        scaled(34, dpi),
        scaled(30, dpi),
        hwnd,
        FULL_SEARCH_FORWARD_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let pin_button = CreateWindowExW(
        0,
        button_class.as_ptr(),
        wide_utf16("固定").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP,
        scaled(232, dpi),
        scaled(16, dpi),
        scaled(56, dpi),
        scaled(30, dpi),
        hwnd,
        FULL_SEARCH_PIN_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let custom_start_label = CreateWindowExW(
        0,
        status_class.as_ptr(),
        wide_utf16("自定义起").as_ptr(),
        Win::WS_CHILD | SS_RIGHT_STYLE,
        scaled(16, dpi),
        scaled(104, dpi),
        scaled(76, dpi),
        scaled(34, dpi),
        hwnd,
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    let (default_start, default_end) = default_custom_date_range();
    let default_start_time = civil_date_to_system_time(default_start);
    let default_end_time = civil_date_to_system_time(default_end);
    let custom_start = CreateWindowExW(
        0,
        DATETIMEPICK_CLASS,
        std::ptr::null(),
        Win::WS_CHILD | Win::WS_TABSTOP | DTS_SHORTDATECENTURYFORMAT,
        scaled(100, dpi),
        scaled(104, dpi),
        scaled(150, dpi),
        scaled(34, dpi),
        hwnd,
        FULL_SEARCH_CUSTOM_START_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let custom_end_label = CreateWindowExW(
        0,
        status_class.as_ptr(),
        wide_utf16("止").as_ptr(),
        Win::WS_CHILD | SS_RIGHT_STYLE,
        scaled(266, dpi),
        scaled(104, dpi),
        scaled(26, dpi),
        scaled(34, dpi),
        hwnd,
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    let custom_end = CreateWindowExW(
        0,
        DATETIMEPICK_CLASS,
        std::ptr::null(),
        Win::WS_CHILD | Win::WS_TABSTOP | DTS_SHORTDATECENTURYFORMAT,
        scaled(300, dpi),
        scaled(104, dpi),
        scaled(150, dpi),
        scaled(34, dpi),
        hwnd,
        FULL_SEARCH_CUSTOM_END_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let tab = CreateWindowExW(
        0,
        WC_TABCONTROL,
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_CLIPSIBLINGS,
        scaled(196, dpi),
        scaled(16, dpi),
        scaled(FULL_SEARCH_WIDTH_DP - 702, dpi),
        scaled(30, dpi),
        hwnd,
        FULL_SEARCH_TAB_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if kind_combo.is_null()
        || view_combo.is_null()
        || time_combo.is_null()
        || size_combo.is_null()
        || source_combo.is_null()
        || extension_label.is_null()
        || extension_edit.is_null()
        || relation_label.is_null()
        || relation_combo.is_null()
        || content_source_label.is_null()
        || content_source_combo.is_null()
        || scope_combo.is_null()
        || scope_pin_button.is_null()
        || custom_start_label.is_null()
        || custom_start.is_null()
        || custom_end_label.is_null()
        || custom_end.is_null()
        || sort_combo.is_null()
        || tab.is_null()
        || back_button.is_null()
        || forward_button.is_null()
        || pin_button.is_null()
        || timeline_list.is_null()
        || buffer_button.is_null()
    {
        DeleteObject(font);
        DestroyWindow(hwnd);
        return std::ptr::null_mut();
    }
    populate_full_search_combo(kind_combo, &FULL_SEARCH_KIND_LABELS);
    populate_full_search_combo(time_combo, &FULL_SEARCH_TIME_LABELS);
    populate_full_search_combo(sort_combo, &FULL_SEARCH_SORT_LABELS);
    populate_full_search_combo(view_combo, &FULL_SEARCH_VIEW_LABELS);
    populate_full_search_combo(size_combo, &FULL_SEARCH_SIZE_LABELS);
    populate_full_search_combo(source_combo, &["全部来源"]);
    populate_full_search_combo(relation_combo, &FULL_SEARCH_RELATION_LABELS);
    populate_full_search_combo(content_source_combo, &FULL_SEARCH_CONTENT_SOURCE_LABELS);
    let date_format = wide_utf16("yyyy-MM-dd");
    if let Some(start_time) = default_start_time {
        Win::SendMessageW(
            custom_start,
            DTM_SETFORMAT,
            0,
            date_format.as_ptr() as LPARAM,
        );
        Win::SendMessageW(
            custom_start,
            DTM_SETSYSTEMTIME,
            GDT_VALID as usize,
            &start_time as *const SYSTEMTIME as LPARAM,
        );
    }
    if let Some(end_time) = default_end_time {
        Win::SendMessageW(custom_end, DTM_SETFORMAT, 0, date_format.as_ptr() as LPARAM);
        Win::SendMessageW(
            custom_end,
            DTM_SETSYSTEMTIME,
            GDT_VALID as usize,
            &end_time as *const SYSTEMTIME as LPARAM,
        );
    }
    Win::SendMessageW(tab, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(extension_label, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(extension_edit, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(relation_label, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(relation_combo, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(content_source_label, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(content_source_combo, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(scope_combo, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(scope_pin_button, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(custom_start_label, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(custom_start, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(custom_end_label, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(custom_end, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(back_button, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(forward_button, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(pin_button, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(
        extension_edit,
        EM_SETLIMITTEXT,
        FULL_SEARCH_EXTENSION_INPUT_MAX_CHARS as WPARAM,
        0,
    );
    let gallery_images = ImageList_Create(
        GALLERY_THUMBNAIL_SIDE,
        GALLERY_THUMBNAIL_SIDE,
        ILC_COLOR32,
        0,
        i32::try_from(TOP_K).unwrap_or(i32::MAX),
    );
    if gallery_images == 0 || ImageList_SetImageCount(gallery_images, TOP_K as u32) == 0 {
        ImageList_Destroy(gallery_images);
        DeleteObject(font);
        DestroyWindow(hwnd);
        return std::ptr::null_mut();
    }
    Win::SendMessageW(
        gallery_list,
        LVM_SETIMAGELIST,
        LVSIL_NORMAL as WPARAM,
        gallery_images as LPARAM,
    );
    let mut state = Box::new(FullSearchState {
        hwnd,
        tx,
        metadata_tx,
        preview_tx,
        edit,
        list,
        details_list,
        gallery_list,
        status,
        buffer_button,
        kind_combo,
        time_combo,
        size_combo,
        sort_combo,
        view_combo,
        source_combo,
        extension_label,
        extension_edit,
        relation_label,
        relation_combo,
        content_source_label,
        content_source_combo,
        scope_combo,
        scope_pin_button,
        custom_start_label,
        custom_start,
        custom_end_label,
        custom_end,
        back_button,
        forward_button,
        pin_button,
        tab,
        query: String::new(),
        submitted_query: String::new(),
        generation: 0,
        active_generation: 0,
        hits: Vec::new(),
        evidence: Vec::new(),
        created_meta: Vec::new(),
        selected: 0,
        selected_object_id: None,
        status_text: "输入查询后开始 Full Search".to_owned(),
        font,
        palette: Palette::resolve(terminal_config.appearance_mode, system_prefers_dark()),
        appearance_mode: terminal_config.appearance_mode,
        field_brush: std::ptr::null_mut(),
        kind_filter: None,
        time_filter: FullSearchTimeRange::All,
        size_filter: FullSearchSizeRange::All,
        source_filter: None,
        source_roots,
        extension_filter: String::new(),
        path_prefix_filter: None,
        relation_filter: FullSearchRelationFilter::All,
        content_source_filter: FullSearchContentSource::All,
        pinned_scopes: Vec::new(),
        pinned_scopes_path: resources.pinned_scopes_path,
        custom_start_date: default_start,
        custom_end_date: default_end,
        sort: FullSearchSort::Relevance,
        view: FullSearchView::List,
        relevance_order: Vec::new(),
        sessions: Vec::new(),
        active_session: 0,
        history: Vec::new(),
        history_index: 0,
        pinned: false,
        saved_searches: Vec::new(),
        saved_searches_path: resources.saved_searches_path,
        pinned_sessions_path: resources.pinned_sessions_path,
        action_panel: std::ptr::null_mut(),
        inspector: std::ptr::null_mut(),
        inspector_visible: false,
        gallery_images,
        gallery_preview_cache: vec![None; TOP_K],
        gallery_preview_requested: vec![None; TOP_K],
        timeline_list,
        buffer: resources.file_buffer,
        file_buffer_path: resources.file_buffer_path,
        smart_filter_query: String::new(),
        smart_filter_expr: None,
        terminal: terminal_config.terminal,
        terminal_command: terminal_config.terminal_command,
        quicklook: std::ptr::null_mut(),
        collections: Vec::new(),
    });
    state.field_brush = unsafe { CreateSolidBrush(state.palette.field) };
    if state.field_brush.is_null() {
        DeleteObject(font);
        unsafe { DestroyWindow(hwnd) };
        return std::ptr::null_mut();
    }
    state.saved_searches = load_saved_searches(&state.saved_searches_path);
    let initial_source_roots = state.source_roots.clone();
    unsafe { set_full_search_source_roots(&mut state, initial_source_roots) };
    state.pinned_scopes = load_pinned_scopes(&state.pinned_scopes_path);
    unsafe { sync_full_search_scope_combo(&mut state) };
    let pinned_sessions = load_pinned_full_search_sessions(&state.pinned_sessions_path);
    if pinned_sessions.is_empty() {
        state.sessions.push(full_search_session_from_state(&state));
        insert_full_search_tab(state.tab, 0, "新搜索");
    } else {
        state.sessions = pinned_sessions;
        state.active_session = 0;
        state.pinned = true;
        if let Some(session) = state.sessions.first().cloned() {
            unsafe { load_full_search_session(&mut state, &session) };
        }
        unsafe { rebuild_full_search_tabs(&state) };
        unsafe { update_full_search_pin_button(&state) };
    }
    update_full_search_history_buttons(&state);
    let state_ptr = Box::into_raw(state);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    hwnd
}

unsafe fn create_full_search_combo(
    module: HMODULE,
    hwnd: HWND,
    font: HFONT,
    id: isize,
    x_dp: i32,
    dpi: i32,
) -> HWND {
    let class = wide_utf16("COMBOBOX");
    let combo = CreateWindowExW(
        0,
        class.as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::CBS_DROPDOWNLIST as u32,
        scaled(x_dp, dpi),
        scaled(16, dpi),
        scaled(160, dpi),
        scaled(34, dpi),
        hwnd,
        id as *mut _,
        module,
        std::ptr::null(),
    );
    if !combo.is_null() {
        Win::SendMessageW(combo, Win::WM_SETFONT, font as WPARAM, 1);
    }
    combo
}

fn available_action_panel_actions(
    hit: Option<&SearchHit>,
    evidence: Option<&MatchEvidence>,
    root_id: Option<u64>,
) -> Vec<ActionPanelAction> {
    let Some(hit) = hit else {
        return Vec::new();
    };
    let mut actions = vec![
        ActionPanelAction::QuickLook,
        ActionPanelAction::Open,
        ActionPanelAction::OpenWith,
        ActionPanelAction::Reveal,
        ActionPanelAction::NativeMenu,
        ActionPanelAction::Terminal,
        ActionPanelAction::CopyPath,
        ActionPanelAction::CopyName,
        ActionPanelAction::CopyToFolder,
        ActionPanelAction::MoveToFolder,
        ActionPanelAction::Favorite,
        ActionPanelAction::AddToCollection,
        ActionPanelAction::AddTag,
    ];
    if hit.kind == "file" {
        actions.push(ActionPanelAction::SearchFolder);
    }
    if hit.kind == "file" {
        actions.push(ActionPanelAction::MoveToTrash);
    }
    if hit.duplicates > 0 || hit.group_token.is_some() || !hit.duplicate_sample.is_empty() {
        actions.push(ActionPanelAction::Duplicates);
    }
    if evidence.is_some_and(|item| !item.snippet.is_empty()) {
        actions.push(ActionPanelAction::CopyMatch);
    }
    if root_id.is_some() {
        if hit.kind == "image" {
            actions.push(ActionPanelAction::FindVisuallySimilar);
        } else {
            actions.push(ActionPanelAction::FindSimilar);
        }
    }
    if hit.kind == "video" || hit.kind == "audio" {
        actions.push(ActionPanelAction::PlayFromHit);
    }
    if hit.kind == "bookmark" {
        actions.push(ActionPanelAction::OpenUrl);
        actions.push(ActionPanelAction::CopyUrl);
    }
    if hit.kind == "file" {
        actions.push(ActionPanelAction::TimeNeighbors);
    }
    actions.push(ActionPanelAction::Inspector);
    actions.push(ActionPanelAction::Properties);
    actions.truncate(ACTION_PANEL_MAX_ACTIONS);
    actions
}

fn full_search_bounded_path_prefix(value: &str) -> Option<String> {
    (!value.is_empty()
        && !value.trim().is_empty()
        && !value.contains('\0')
        && value.len() <= MAX_PATH_LEN)
        .then(|| value.to_owned())
}

fn action_panel_navigation(
    action: ActionPanelAction,
    hit: &SearchHit,
) -> Option<FullSearchNavigation> {
    match action {
        ActionPanelAction::SearchFolder if hit.kind == "file" => {
            let prefix = Path::new(&hit.path)
                .parent()
                .map(|parent| parent.to_string_lossy().into_owned())
                .unwrap_or_default();
            full_search_bounded_path_prefix(&prefix).map(FullSearchNavigation::Folder)
        }
        ActionPanelAction::Duplicates => Some(FullSearchNavigation::Duplicates),
        _ => None,
    }
}

fn action_panel_filter_matches(label: &str, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    let label = label.to_lowercase();
    let filter = filter.to_lowercase();
    label.contains(&filter)
}

fn action_panel_filtered_actions(
    actions: &[ActionPanelAction],
    filter: &str,
) -> Vec<ActionPanelAction> {
    actions
        .iter()
        .copied()
        .filter(|action| action_panel_filter_matches(action.label(), filter))
        .collect()
}

fn bounded_action_panel_filter(value: String) -> String {
    if value.chars().count() <= ACTION_PANEL_FILTER_MAX_CHARS {
        value
    } else {
        value.chars().take(ACTION_PANEL_FILTER_MAX_CHARS).collect()
    }
}

fn bounded_action_panel_clipboard(value: String) -> String {
    if value.chars().count() <= ACTION_PANEL_CLIPBOARD_MAX_CHARS {
        value
    } else {
        value
            .chars()
            .take(ACTION_PANEL_CLIPBOARD_MAX_CHARS)
            .collect()
    }
}

fn action_panel_clipboard_bytes(value: &str) -> Option<usize> {
    let units = value.encode_utf16().count().checked_add(1)?;
    units.checked_mul(2)
}

fn copy_text_to_clipboard(owner: HWND, value: &str) -> Result<(), String> {
    let value = bounded_action_panel_clipboard(value.to_owned());
    let units: Vec<u16> = value.encode_utf16().collect();
    let byte_count =
        action_panel_clipboard_bytes(&value).ok_or_else(|| "剪贴板内容过长".to_owned())?;
    let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_count) };
    if handle.is_null() {
        return Err("无法分配剪贴板内存".to_owned());
    }
    let mut locked = false;
    let mut clipboard_open = false;
    let result = (|| -> Result<(), String> {
        let pointer = unsafe { GlobalLock(handle) };
        if pointer.is_null() {
            return Err("无法锁定剪贴板内存".to_owned());
        }
        locked = true;
        unsafe {
            std::ptr::copy_nonoverlapping(units.as_ptr(), pointer.cast(), units.len());
            pointer.cast::<u16>().add(units.len()).write(0);
        }
        unsafe { GlobalUnlock(handle) };
        locked = false;
        if unsafe { OpenClipboard(owner) } == 0 {
            return Err("无法打开剪贴板".to_owned());
        }
        clipboard_open = true;
        if unsafe { EmptyClipboard() } == 0 {
            return Err("无法清空剪贴板".to_owned());
        }
        let copied = unsafe { SetClipboardData(CF_UNICODETEXT_FORMAT, handle.cast()) };
        if copied.is_null() {
            return Err("无法写入剪贴板".to_owned());
        }
        clipboard_open = false;
        unsafe { CloseClipboard() };
        Ok(())
    })();
    if result.is_err() {
        if clipboard_open {
            unsafe { CloseClipboard() };
        }
        if locked {
            unsafe { GlobalUnlock(handle) };
        }
        unsafe { GlobalFree(handle) };
    }
    result
}

fn action_panel_shell_action(action: ActionPanelAction) -> Option<ShellAction> {
    match action {
        ActionPanelAction::QuickLook => None,
        ActionPanelAction::Open => Some(ShellAction::Open),
        ActionPanelAction::OpenWith => Some(ShellAction::OpenWith),
        ActionPanelAction::Reveal => Some(ShellAction::Reveal),
        ActionPanelAction::NativeMenu => Some(ShellAction::NativeMenu),
        ActionPanelAction::Terminal => {
            Some(ShellAction::Terminal(TerminalPreference::SystemDefault))
        }
        ActionPanelAction::CopyPath
        | ActionPanelAction::CopyName
        | ActionPanelAction::CopyMatch => None,
        ActionPanelAction::FindSimilar => None,
        ActionPanelAction::FindVisuallySimilar => None,
        ActionPanelAction::PlayFromHit => Some(ShellAction::Open),
        ActionPanelAction::OpenUrl => Some(ShellAction::Open),
        ActionPanelAction::CopyUrl => None,
        ActionPanelAction::CopyToFolder => Some(ShellAction::CopyTo(PathBuf::new())),
        ActionPanelAction::MoveToFolder => Some(ShellAction::MoveTo(PathBuf::new())),
        ActionPanelAction::MoveToTrash => Some(ShellAction::MoveToTrash),
        ActionPanelAction::TimeNeighbors => None,
        ActionPanelAction::SearchFolder | ActionPanelAction::Duplicates => None,
        ActionPanelAction::Inspector => None,
        ActionPanelAction::Favorite
        | ActionPanelAction::AddToCollection
        | ActionPanelAction::AddTag => None,
        ActionPanelAction::Properties => Some(ShellAction::Properties),
    }
}

fn action_panel_requests_inspector_notes(action: ActionPanelAction) -> bool {
    matches!(
        action,
        ActionPanelAction::Favorite
            | ActionPanelAction::AddToCollection
            | ActionPanelAction::AddTag
    )
}

fn move_to_trash_confirmation_message(path: &str) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    Some(format!("确定要将以下物理路径移到回收站？\n\n{path}"))
}

fn confirm_move_to_trash(owner: HWND, path: &str) -> bool {
    let Some(message) = move_to_trash_confirmation_message(path) else {
        return false;
    };
    let text = wide_utf16(&message);
    let title = wide_utf16("移动到回收站");
    unsafe {
        Win::MessageBoxW(
            owner,
            text.as_ptr(),
            title.as_ptr(),
            Win::MB_YESNO | Win::MB_ICONWARNING | Win::MB_DEFBUTTON2,
        ) == Win::IDYES
    }
}

fn file_transfer_confirmation_message(path: &str, destination: &Path) -> Option<String> {
    (!path.is_empty() && !destination.as_os_str().is_empty()).then(|| {
        format!(
            "确定要处理以下物理路径？\n\n{path}\n\n目标：{}",
            destination.display()
        )
    })
}

fn confirm_file_transfer(owner: HWND, path: &str, destination: &Path) -> bool {
    let Some(message) = file_transfer_confirmation_message(path, destination) else {
        return false;
    };
    let text = wide_utf16(&message);
    let title = wide_utf16("复制或移动文件");
    unsafe {
        Win::MessageBoxW(
            owner,
            text.as_ptr(),
            title.as_ptr(),
            Win::MB_YESNO | Win::MB_ICONWARNING | Win::MB_DEFBUTTON2,
        ) == Win::IDYES
    }
}

fn action_panel_clipboard_text(
    action: ActionPanelAction,
    hit: &SearchHit,
    evidence: Option<&MatchEvidence>,
) -> Option<String> {
    match action {
        ActionPanelAction::CopyPath => Some(hit.path.clone()),
        ActionPanelAction::CopyName => Some(hit.name.clone()),
        ActionPanelAction::CopyUrl => Some(hit.path.clone()),
        ActionPanelAction::CopyMatch => evidence.map(|item| item.snippet.clone()),
        _ => None,
    }
}

fn bounded_inspector_row(value: String) -> String {
    if value.chars().count() <= INSPECTOR_ROW_TEXT_MAX_CHARS {
        value
    } else {
        let text: String = value.chars().take(INSPECTOR_ROW_TEXT_MAX_CHARS).collect();
        format!("{text}…")
    }
}

fn bounded_inspector_rows(rows: Vec<String>) -> Vec<String> {
    rows.into_iter()
        .take(INSPECTOR_ROW_MAX)
        .map(bounded_inspector_row)
        .collect()
}

fn bounded_inspector_text(value: String) -> String {
    let mut result = String::new();
    for character in value.chars() {
        if result.chars().count() == INSPECTOR_TEXT_MAX_CHARS {
            result.pop();
            result.push('…');
            break;
        }
        result.push(character);
    }
    result
}

fn inspector_preview_request(
    generation: u64,
    object_id: u64,
    path: &str,
    requested: Option<&InspectorPreviewRequest>,
) -> Option<InspectorPreviewRequest> {
    if generation == 0
        || object_id == 0
        || path.is_empty()
        || path.len() > INSPECTOR_PREVIEW_PATH_MAX_BYTES
        || !(is_gallery_photo_ext(Path::new(path)) || is_shell_preview_ext(Path::new(path)))
    {
        return None;
    }
    let request = InspectorPreviewRequest {
        generation,
        object_id,
        path: path.to_owned(),
    };
    if requested == Some(&request) {
        None
    } else {
        Some(request)
    }
}

fn inspector_preview_is_current(
    generation: u64,
    object_id: u64,
    path: &str,
    current_generation: u64,
    current_object_id: u64,
    current_path: &str,
) -> bool {
    generation == current_generation
        && object_id == current_object_id
        && object_id != 0
        && path == current_path
        && !path.is_empty()
}

fn inspector_note_request(
    generation: u64,
    object_id: u64,
    path: &str,
    requested: Option<&InspectorPreviewRequest>,
) -> Option<InspectorPreviewRequest> {
    if generation == 0 || object_id == 0 || path.is_empty() || path.len() > MAX_PATH_LEN {
        return None;
    }
    let request = InspectorPreviewRequest {
        generation,
        object_id,
        path: path.to_owned(),
    };
    (requested != Some(&request)).then_some(request)
}

fn inspector_note_is_current(
    generation: u64,
    object_id: u64,
    path: &str,
    current_generation: u64,
    current_object_id: u64,
    current_path: &str,
) -> bool {
    generation == current_generation
        && object_id == current_object_id
        && object_id != 0
        && path == current_path
        && !path.is_empty()
}

fn inspector_metadata_request_is_current(
    request_id: u64,
    object_id: u64,
    path: &str,
    current_request_id: u64,
    current_object_id: u64,
    current_path: &str,
) -> bool {
    request_id == current_request_id
        && object_id == current_object_id
        && object_id != 0
        && path == current_path
        && !path.is_empty()
}

fn inspector_note_input_error(title: &str, body: &str) -> Option<String> {
    if title.len() > MAX_LABEL_LEN {
        return Some(format!("备注标题最多 {MAX_LABEL_LEN} 字节"));
    }
    if body.len() > MAX_NOTE_BODY {
        return Some(format!("备注内容最多 {MAX_NOTE_BODY} 字节"));
    }
    None
}

fn inspector_tag_input_error(tag: &str) -> Option<String> {
    if tag.is_empty() {
        return Some("标签不能为空".to_owned());
    }
    if tag.len() > MAX_FILE_TAG_LEN {
        return Some(format!("标签最多 {MAX_FILE_TAG_LEN} 字节"));
    }
    None
}

unsafe fn request_inspector_metadata_from_state(state_ptr: *mut InspectorState) {
    let state = unsafe { &mut *state_ptr };
    let Some(hit) = state.hit.clone() else {
        return;
    };
    let Some(request) = inspector_note_request(
        state.generation,
        hit.object_id,
        &hit.path,
        state.metadata_request.as_ref(),
    ) else {
        return;
    };
    if state.metadata_mutation_in_flight {
        return;
    }
    let request_id = state.metadata_request_id.wrapping_add(1);
    if state
        .tx
        .try_send(WorkerJob::InspectorMetadataGet {
            object_id: request.object_id,
            path: request.path.clone(),
            request_id,
        })
        .is_ok()
    {
        state.metadata_request = Some(request);
        state.metadata_request_id = request_id;
    }
}

unsafe fn request_inspector_note_from_state(state_ptr: *mut InspectorState) {
    let state = unsafe { &mut *state_ptr };
    let Some(hit) = state.hit.clone() else {
        return;
    };
    let Some(request) = inspector_note_request(
        state.generation,
        hit.object_id,
        &hit.path,
        state.note_request.as_ref(),
    ) else {
        return;
    };
    if state
        .tx
        .try_send(WorkerJob::InspectorNoteGet {
            generation: request.generation,
            object_id: request.object_id,
            path: request.path.clone(),
        })
        .is_ok()
    {
        state.note_request = Some(request);
    }
}

fn inspector_preview_text(hit: &SearchHit, evidence: Option<&MatchEvidence>) -> String {
    let mut lines = vec![format!("名称：{}", hit.name), format!("路径：{}", hit.path)];
    if let Some(evidence) = evidence
        && !evidence.snippet.is_empty()
    {
        lines.push(format!(
            "{}：{}",
            evidence_kind_label(&evidence.kind),
            evidence.snippet
        ));
    } else {
        lines.push("预览：暂无可加载的本地预览".to_owned());
    }
    lines.join("\n")
}

fn inspector_match_rows(evidence: Option<&MatchEvidence>) -> Vec<String> {
    let Some(evidence) = evidence else {
        return vec!["暂无匹配证据".to_owned()];
    };
    let mut rows = Vec::new();
    if evidence.snippet.is_empty() {
        rows.push(evidence_kind_label(&evidence.kind).to_owned());
    } else {
        rows.push(format!(
            "{} · {}",
            evidence_kind_label(&evidence.kind),
            evidence.snippet
        ));
    }
    if evidence.extra_matches > 0 {
        rows.push(format!("另有 {} 处匹配", evidence.extra_matches));
    }
    if let Some(page) = evidence.page_no {
        rows.push(format!("第 {page} 页"));
    }
    if let Some(seconds) = evidence.best_ts_secs {
        rows.push(format!("最佳命中 {}:{}", seconds / 60, seconds % 60));
    }
    for scene in &evidence.scenes {
        rows.push(format!("{} · {}", scene.label, scene.text));
    }
    bounded_inspector_rows(rows)
}

fn inspector_info_rows(hit: &SearchHit) -> Vec<String> {
    bounded_inspector_rows(vec![
        format!("类型 · {}", type_badge_label(hit)),
        format!("名称 · {}", hit.name),
        format!("路径 · {}", hit.path),
        format!("大小 · {}", full_search_size_text(hit.indexed_size)),
        format!(
            "修改时间 · {}",
            hit.indexed_mtime_ms.map_or_else(
                || "-".to_owned(),
                |value| { full_search_modified_text(Some(value)) }
            )
        ),
        format!("已知副本 · {}", hit.duplicates),
    ])
}

fn inspector_related_rows(hit: &SearchHit, hits: &[SearchHit]) -> Vec<String> {
    let mut rows = Vec::new();
    for sample in &hit.duplicate_sample {
        rows.push(format!("副本 · {} · {}", sample.name, sample.path));
    }
    let unlisted = hit
        .duplicates
        .saturating_sub(u16::try_from(hit.duplicate_sample.len()).unwrap_or(u16::MAX));
    if unlisted > 0 {
        rows.push(format!("副本 · 另有 {unlisted} 个未列出"));
    }
    if hit.group_token.is_some() {
        rows.push("内容组 · 已建立重复关联".to_owned());
    }
    let current_folder = Path::new(&hit.path).parent();
    for item in hits {
        if item.object_id == hit.object_id || item.path == hit.path {
            continue;
        }
        let same_folder = Path::new(&item.path).parent() == current_folder;
        if same_folder {
            rows.push(format!("同目录 · {} · {}", item.name, item.path));
        }
    }
    if rows.is_empty() {
        rows.push("暂无相关内容".to_owned());
    }
    bounded_inspector_rows(rows)
}

fn context_lens_kind_label(kind: ContextLensKind) -> &'static str {
    match kind {
        ContextLensKind::Similar => "相似内容",
        ContextLensKind::TimeNeighbors => "同时间",
    }
}

fn inspector_context_rows(
    kind: ContextLensKind,
    center_path: &str,
    hits: &[SearchHit],
) -> Vec<String> {
    let label = context_lens_kind_label(kind);
    let mut rows = Vec::new();
    for item in hits {
        if item.object_id == 0 || item.path == center_path {
            continue;
        }
        rows.push(format!("{} · {} · {}", label, item.name, item.path));
    }
    if rows.is_empty() {
        rows.push(format!("{label} · 暂无结果"));
    }
    bounded_inspector_rows(rows)
}

fn merge_inspector_context_rows(existing: &[String], incoming: &[String]) -> Vec<String> {
    let mut rows = existing.to_vec();
    for row in incoming {
        if !rows.contains(row) {
            rows.push(row.clone());
        }
    }
    bounded_inspector_rows(rows)
}

fn inspector_related_tab_rows(
    hit: &SearchHit,
    related_rows: &[String],
    context_rows: &[String],
) -> Vec<String> {
    let mut rows = related_rows.to_vec();
    let has_context = context_rows.iter().any(|row| !row.ends_with("· 暂无结果"));
    if has_context {
        rows.push(format!("上下文 · {} 所在位置", hit.name));
        rows.extend(context_rows.iter().cloned());
    }
    if rows.is_empty() {
        rows.push("暂无相关内容".to_owned());
    }
    bounded_inspector_rows(rows)
}

fn full_search_similar_root_id(
    roots: &[(i64, String)],
    selected: Option<u64>,
    hit: Option<&SearchHit>,
) -> Option<u64> {
    if let Some(selected) = selected {
        return roots
            .iter()
            .any(|(root_id, _)| u64::try_from(*root_id).ok() == Some(selected))
            .then_some(selected);
    }
    let hit = hit?;
    let mut best = None;
    for (root_id, root_path) in roots {
        let Ok(root_id) = u64::try_from(*root_id) else {
            continue;
        };
        if full_search_path_starts_with_root(&hit.path, root_path) {
            let depth = Path::new(root_path).components().count();
            if best.is_none_or(|(_, best_depth)| depth > best_depth) {
                best = Some((root_id, depth));
            }
        }
    }
    best.map(|(root_id, _)| root_id)
}

fn full_search_path_starts_with_root(path: &str, root: &str) -> bool {
    if path.is_empty() || root.is_empty() {
        return false;
    }
    let mut root_components = Vec::new();
    for component in Path::new(root).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                let Some(Component::Normal(_)) = root_components.last().copied() else {
                    return false;
                };
                root_components.pop();
            }
            component => root_components.push(component),
        }
    }
    let mut path_components = Path::new(path).components();
    root_components.into_iter().all(|root_component| {
        path_components.next().is_some_and(|path_component| {
            path_component
                .as_os_str()
                .eq_ignore_ascii_case(root_component.as_os_str())
        })
    })
}

fn full_search_similar_request(root_id: u64, object_id: u64, path: &str) -> Request {
    let extension = Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase())
        .unwrap_or_default();
    let is_photo = matches!(
        extension.as_str(),
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "heic" | "heif" | "tif" | "tiff"
    );
    let is_video = matches!(
        extension.as_str(),
        "mp4" | "mkv" | "avi" | "mov" | "m4v" | "webm" | "wmv" | "flv" | "ts"
    );
    if is_photo {
        Request::PhotoSimilar {
            root_id,
            object_id,
            top_k: TOP_K,
        }
    } else if is_video {
        Request::VideoSimilar {
            root_id,
            object_id,
            top_k: TOP_K,
        }
    } else {
        Request::SimilarTo {
            root_id,
            object_id,
            top_k: TOP_K,
        }
    }
}

fn execute_action_panel_action(state_ptr: *mut ActionPanelState, action: ActionPanelAction) {
    let state = unsafe { &mut *state_ptr };
    let Some(hit) = state.hit.clone() else {
        return;
    };
    if let Some(shell_action) = action_panel_shell_action(action) {
        let shell_action = if matches!(
            shell_action,
            ShellAction::CopyTo(_) | ShellAction::MoveTo(_)
        ) {
            let Some(destination) =
                (unsafe { browse_for_folder(state.owner, "选择目标文件夹") })
            else {
                return;
            };
            if !confirm_file_transfer(state.owner, &hit.path, &destination) {
                return;
            }
            match shell_action {
                ShellAction::CopyTo(_) => ShellAction::CopyTo(destination),
                ShellAction::MoveTo(_) => ShellAction::MoveTo(destination),
                _ => shell_action,
            }
        } else {
            shell_action
        };
        if shell_action == ShellAction::MoveToTrash
            && !confirm_move_to_trash(state.owner, &hit.path)
        {
            return;
        }
        if enqueue_shell_job(WorkerJob::FullSearchShell(
            shell_action,
            PathBuf::from(&hit.path),
        ))
        .is_err()
        {
            post_action_panel_status(state.owner, "操作队列已满");
        }
        return;
    }
    if action == ActionPanelAction::FindSimilar || action == ActionPanelAction::FindVisuallySimilar
    {
        let (root_id, generation) = match (state.root_id, state.generation) {
            (Some(root_id), generation) => (root_id, generation),
            _ => {
                post_action_panel_status(state.owner, "无法确定相似搜索范围");
                return;
            }
        };
        if state
            .tx
            .try_send(WorkerJob::FullSearchSimilar {
                generation,
                root_id,
                object_id: hit.object_id,
                path: hit.path.clone(),
            })
            .is_err()
        {
            post_action_panel_status(state.owner, "相似搜索队列已满");
            return;
        }
        post_action_panel_status(state.owner, "正在查找相似…");
        unsafe {
            PostMessageW(
                state.owner,
                Win::WM_COMMAND,
                make_wparam(0, FULL_SEARCH_INSPECTOR_ID),
                0,
            );
        }
        return;
    }
    if action == ActionPanelAction::TimeNeighbors {
        let (root_id, generation) = match (state.root_id, state.generation) {
            (Some(root_id), generation) => (root_id, generation),
            _ => {
                post_action_panel_status(state.owner, "无法确定时间邻接范围");
                return;
            }
        };
        if hit.object_id == 0 {
            post_action_panel_status(state.owner, "该结果没有可用的对象 ID");
            return;
        }
        if state
            .tx
            .try_send(WorkerJob::FullSearchTimeNeighbors {
                generation,
                root_id,
                object_id: hit.object_id,
                source_path: hit.path.clone(),
                source_name: hit.name.clone(),
            })
            .is_err()
        {
            post_action_panel_status(state.owner, "时间邻接搜索队列已满");
            return;
        }
        post_action_panel_status(state.owner, "正在查找同时间附近的文件…");
        unsafe {
            PostMessageW(
                state.owner,
                Win::WM_COMMAND,
                make_wparam(0, FULL_SEARCH_INSPECTOR_ID),
                0,
            );
        }
        return;
    }
    if action == ActionPanelAction::Inspector {
        unsafe {
            PostMessageW(
                state.owner,
                Win::WM_COMMAND,
                make_wparam(0, FULL_SEARCH_INSPECTOR_ID),
                0,
            );
        }
        return;
    }
    if action_panel_requests_inspector_notes(action) {
        unsafe {
            PostMessageW(
                state.owner,
                Win::WM_COMMAND,
                make_wparam(0, FULL_SEARCH_INSPECTOR_ID),
                0,
            );
            PostMessageW(state.owner, APP_INSPECTOR_NOTES, 0, 0);
        }
        return;
    }
    if action == ActionPanelAction::QuickLook {
        unsafe {
            PostMessageW(state.owner, APP_FULL_SEARCH_QUICKLOOK, 0, 0);
        }
        return;
    }
    if let Some(navigation) = action_panel_navigation(action, &hit) {
        unsafe {
            post_boxed_message(
                state.owner,
                APP_ACTION_PANEL_NAVIGATION,
                0,
                Box::new(navigation),
            );
        }
        return;
    }
    let text = action_panel_clipboard_text(action, &hit, state.evidence.as_ref());
    let Some(text) = text else {
        return;
    };
    let result = copy_text_to_clipboard(state.owner, &text);
    let message = match result {
        Ok(()) => format!("已复制：{}", action.label()),
        Err(error) => format!("操作失败：{error}"),
    };
    post_action_panel_status(state.owner, &message);
}

fn post_action_panel_status(owner: HWND, message: &str) {
    unsafe {
        post_boxed_message(
            owner,
            APP_ACTION_PANEL_STATUS,
            0,
            Box::new(message.to_owned()),
        )
    };
}

fn populate_full_search_combo(combo: HWND, labels: &[&str]) {
    for label in labels {
        let text = wide_utf16(label);
        unsafe {
            Win::SendMessageW(combo, Win::CB_ADDSTRING, 0, text.as_ptr() as LPARAM);
        }
    }
    unsafe {
        Win::SendMessageW(combo, Win::CB_SETCURSEL, 0, 0);
    }
}

fn register_action_panel_class(module: HMODULE) -> bool {
    ACTION_PANEL_CLASS_REGISTERED.with(|registered| {
        if registered.get() {
            return true;
        }
        let class_name = wide_utf16("OmniRepereActionPanel");
        let class = WNDCLASSEXW {
            cbSize: u32::try_from(std::mem::size_of::<WNDCLASSEXW>()).unwrap_or(u32::MAX),
            style: Win::CS_HREDRAW | Win::CS_VREDRAW,
            lpfnWndProc: Some(action_panel_window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: module,
            hIcon: std::ptr::null_mut(),
            hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), Win::IDC_ARROW) },
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        let success = unsafe { RegisterClassExW(&class) } != 0;
        registered.set(success);
        success
    })
}

unsafe fn create_action_panel_window(
    module: HMODULE,
    owner: HWND,
    tx: SyncSender<WorkerJob>,
) -> HWND {
    if !register_action_panel_class(module) {
        return std::ptr::null_mut();
    }
    let probe = CreateWindowExW(
        0,
        wide_utf16("OmniRepereActionPanel").as_ptr(),
        wide_utf16("操作").as_ptr(),
        Win::WS_POPUP,
        0,
        0,
        scaled(ACTION_PANEL_WIDTH_DP, BASE_DPI),
        scaled(ACTION_PANEL_HEIGHT_DP, BASE_DPI),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    let dpi = if probe.is_null() {
        BASE_DPI
    } else {
        let value = GetDpiForWindow(probe) as i32;
        DestroyWindow(probe);
        value.max(BASE_DPI)
    };
    let class_name = wide_utf16("OmniRepereActionPanel");
    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        wide_utf16("操作").as_ptr(),
        Win::WS_OVERLAPPEDWINDOW,
        Win::CW_USEDEFAULT,
        Win::CW_USEDEFAULT,
        scaled(ACTION_PANEL_WIDTH_DP, dpi),
        scaled(ACTION_PANEL_HEIGHT_DP, dpi),
        owner,
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    if hwnd.is_null() {
        return std::ptr::null_mut();
    }
    let font = create_font(dpi, FONT_BODY_DP, false);
    let title_font = create_font(dpi, FONT_TITLE_DP, true);
    let palette = Palette::resolve(AppearanceMode::System, system_prefers_dark());
    let title_class = wide_utf16("STATIC");
    let title = CreateWindowExW(
        0,
        title_class.as_ptr(),
        wide_utf16("操作").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | SS_LEFT,
        scaled(16, dpi),
        scaled(14, dpi),
        scaled(ACTION_PANEL_WIDTH_DP - 32, dpi),
        scaled(30, dpi),
        hwnd,
        ACTION_PANEL_TITLE_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let edit_class = wide_utf16("EDIT");
    let edit = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        edit_class.as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::ES_AUTOHSCROLL as u32,
        scaled(16, dpi),
        scaled(54, dpi),
        scaled(ACTION_PANEL_WIDTH_DP - 32, dpi),
        scaled(34, dpi),
        hwnd,
        ACTION_PANEL_EDIT_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let list_class = wide_utf16("LISTBOX");
    let list = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        list_class.as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD
            | Win::WS_VISIBLE
            | Win::WS_TABSTOP
            | Win::WS_VSCROLL
            | Win::LBS_NOTIFY as u32
            | LBS_NOINTEGRALHEIGHT as u32,
        scaled(16, dpi),
        scaled(98, dpi),
        scaled(ACTION_PANEL_WIDTH_DP - 32, dpi),
        scaled(ACTION_PANEL_HEIGHT_DP - 130, dpi),
        hwnd,
        ACTION_PANEL_LIST_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if title.is_null() || edit.is_null() || list.is_null() {
        DeleteObject(font);
        DeleteObject(title_font);
        DestroyWindow(hwnd);
        return std::ptr::null_mut();
    }
    Win::SendMessageW(
        edit,
        EM_SETLIMITTEXT,
        ACTION_PANEL_FILTER_MAX_CHARS as WPARAM,
        0,
    );
    subclass_action_panel_edit(edit);
    Win::SendMessageW(title, Win::WM_SETFONT, title_font as WPARAM, 1);
    Win::SendMessageW(edit, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(list, Win::WM_SETFONT, font as WPARAM, 1);
    let state = Box::new(ActionPanelState {
        hwnd,
        owner,
        title,
        edit,
        list,
        tx,
        hit: None,
        evidence: None,
        root_id: None,
        generation: 0,
        actions: Vec::new(),
        filtered_actions: Vec::new(),
        filter: String::new(),
        selected: 0,
        font,
        title_font,
        background: CreateSolidBrush(palette.field),
    });
    let state_ptr = Box::into_raw(state);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    apply_rounded_corners(
        hwnd,
        scaled(ACTION_PANEL_WIDTH_DP, dpi),
        scaled(ACTION_PANEL_HEIGHT_DP, dpi),
        dpi,
    );
    unsafe { layout_action_panel(state_ptr) };
    hwnd
}

unsafe fn subclass_action_panel_edit(edit: HWND) {
    let original = SetWindowLongPtrW(
        edit,
        GWLP_WNDPROC,
        std::mem::transmute::<WNDPROC, isize>(Some(action_panel_edit_window_proc)),
    );
    ACTION_PANEL_EDIT_PROC.set(original);
}

unsafe extern "system" fn action_panel_edit_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let original = ACTION_PANEL_EDIT_PROC.get();
    if original != 0 && message == Win::WM_KEYDOWN {
        let parent = Win::GetParent(hwnd);
        match wparam as u16 {
            VK_RETURN => {
                PostMessageW(
                    parent,
                    Win::WM_COMMAND,
                    make_wparam(0, ACTION_PANEL_COMMAND_EXECUTE),
                    0,
                );
                return 0;
            }
            VK_ESCAPE => {
                PostMessageW(
                    parent,
                    Win::WM_COMMAND,
                    make_wparam(0, ACTION_PANEL_COMMAND_HIDE),
                    0,
                );
                return 0;
            }
            VK_DOWN | VK_UP => {
                let delta = if wparam as u16 == VK_DOWN { 1 } else { -1 };
                PostMessageW(
                    parent,
                    Win::WM_COMMAND,
                    make_wparam(0, ACTION_PANEL_COMMAND_MOVE),
                    delta as LPARAM,
                );
                return 0;
            }
            VK_K if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 => {
                PostMessageW(
                    parent,
                    Win::WM_COMMAND,
                    make_wparam(0, ACTION_PANEL_COMMAND_TOGGLE),
                    0,
                );
                return 0;
            }
            _ => {}
        }
    }
    CallWindowProcW(
        std::mem::transmute::<isize, WNDPROC>(original),
        hwnd,
        message,
        wparam,
        lparam,
    )
}

unsafe fn action_panel_apply_filter(state_ptr: *mut ActionPanelState) {
    let state = unsafe { &mut *state_ptr };
    state.filtered_actions = action_panel_filtered_actions(&state.actions, &state.filter);
    Win::SendMessageW(state.list, LB_RESETCONTENT, 0, 0);
    for action in &state.filtered_actions {
        let label = wide_utf16(action.label());
        Win::SendMessageW(state.list, LB_ADDSTRING, 0, label.as_ptr() as LPARAM);
    }
    state.selected = 0;
    if !state.filtered_actions.is_empty() {
        Win::SendMessageW(state.list, LB_SETCURSEL, 0, 0);
    }
}

unsafe fn refresh_action_panel(
    state_ptr: *mut ActionPanelState,
    hit: SearchHit,
    evidence: Option<MatchEvidence>,
    root_id: Option<u64>,
    generation: u64,
) {
    let state = unsafe { &mut *state_ptr };
    state.hit = Some(hit);
    state.evidence = evidence;
    state.root_id = root_id;
    state.generation = generation;
    state.actions =
        available_action_panel_actions(state.hit.as_ref(), state.evidence.as_ref(), state.root_id);
    let title = state
        .hit
        .as_ref()
        .map(|hit| middle_ellipsis(&hit.name, 64))
        .unwrap_or_else(|| "无选中结果".to_owned());
    let text = wide_utf16(&format!("操作 · {title}"));
    Win::SetWindowTextW(state.title, text.as_ptr());
    Win::SetWindowTextW(state.edit, wide_utf16("").as_ptr());
    state.filter.clear();
    action_panel_apply_filter(state_ptr);
}

fn action_panel_position(owner: HWND, dpi: i32) -> (i32, i32, i32, i32) {
    let mut owner_rect = RECT::default();
    unsafe { Win::GetWindowRect(owner, &mut owner_rect) };
    let width = scaled(ACTION_PANEL_WIDTH_DP, dpi);
    let height = scaled(ACTION_PANEL_HEIGHT_DP, dpi);
    let gap = scaled(8, dpi);
    let monitor = unsafe { MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: u32::try_from(std::mem::size_of::<MONITORINFO>()).unwrap_or(u32::MAX),
        rcMonitor: RECT::default(),
        rcWork: RECT::default(),
        dwFlags: 0,
    };
    if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
        let right_position = owner_rect
            .right
            .checked_add(gap)
            .unwrap_or(info.rcWork.right);
        let left = if right_position
            .checked_add(width)
            .is_some_and(|right| right <= info.rcWork.right)
        {
            right_position
        } else {
            owner_rect
                .left
                .saturating_sub(width + gap)
                .max(info.rcWork.left)
        };
        let top = owner_rect
            .top
            .clamp(info.rcWork.top, info.rcWork.bottom.saturating_sub(height));
        return (left, top, width, height);
    }
    (
        owner_rect.right.saturating_add(gap),
        owner_rect.top,
        width,
        height,
    )
}

fn register_inspector_class(module: HMODULE) -> bool {
    INSPECTOR_CLASS_REGISTERED.with(|registered| {
        if registered.get() {
            return true;
        }
        let class_name = wide_utf16("OmniRepereInspector");
        let class = WNDCLASSEXW {
            cbSize: u32::try_from(std::mem::size_of::<WNDCLASSEXW>()).unwrap_or(u32::MAX),
            style: Win::CS_HREDRAW | Win::CS_VREDRAW,
            lpfnWndProc: Some(inspector_window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: module,
            hIcon: std::ptr::null_mut(),
            hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), Win::IDC_ARROW) },
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        let success = unsafe { RegisterClassExW(&class) } != 0;
        registered.set(success);
        success
    })
}

unsafe fn create_inspector_window(module: HMODULE, owner: HWND, tx: SyncSender<WorkerJob>) -> HWND {
    if !register_inspector_class(module) {
        return std::ptr::null_mut();
    }
    let dpi = (GetDpiForWindow(owner) as i32).max(BASE_DPI);
    let class_name = wide_utf16("OmniRepereInspector");
    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        wide_utf16("详情").as_ptr(),
        Win::WS_CHILD | Win::WS_CLIPSIBLINGS,
        0,
        0,
        scaled(INSPECTOR_WIDTH_DP, dpi),
        scaled(INSPECTOR_HEIGHT_DP, dpi),
        owner,
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    if hwnd.is_null() {
        return std::ptr::null_mut();
    }
    let font = create_font(dpi, FONT_BODY_DP, false);
    let title_font = create_font(dpi, FONT_TITLE_DP, true);
    let palette = Palette::resolve(AppearanceMode::System, system_prefers_dark());
    let title = CreateWindowExW(
        0,
        wide_utf16("STATIC").as_ptr(),
        wide_utf16("详情").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | SS_LEFT,
        scaled(16, dpi),
        scaled(14, dpi),
        scaled(INSPECTOR_WIDTH_DP - 32, dpi),
        scaled(30, dpi),
        hwnd,
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    let tab = CreateWindowExW(
        0,
        WC_TABCONTROL,
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP,
        scaled(16, dpi),
        scaled(54, dpi),
        scaled(INSPECTOR_WIDTH_DP - 32, dpi),
        scaled(34, dpi),
        hwnd,
        INSPECTOR_TAB_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let preview = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        wide_utf16("EDIT").as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD
            | Win::WS_VISIBLE
            | Win::WS_TABSTOP
            | Win::WS_VSCROLL
            | Win::ES_MULTILINE as u32
            | Win::ES_READONLY as u32
            | Win::ES_AUTOVSCROLL as u32,
        scaled(16, dpi),
        scaled(96, dpi),
        scaled(INSPECTOR_WIDTH_DP - 32, dpi),
        scaled(INSPECTOR_HEIGHT_DP - 130, dpi),
        hwnd,
        INSPECTOR_PREVIEW_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let image = CreateWindowExW(
        0,
        wide_utf16("STATIC").as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | STATIC_BITMAP_STYLE | STATIC_CENTER_IMAGE_STYLE,
        scaled(16, dpi),
        scaled(96, dpi),
        scaled(INSPECTOR_PREVIEW_IMAGE_DP, dpi),
        scaled(INSPECTOR_PREVIEW_IMAGE_DP, dpi),
        hwnd,
        INSPECTOR_IMAGE_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let list = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        wide_utf16("LISTBOX").as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | Win::WS_TABSTOP | Win::WS_VSCROLL | LBS_NOINTEGRALHEIGHT as u32,
        scaled(16, dpi),
        scaled(96, dpi),
        scaled(INSPECTOR_WIDTH_DP - 32, dpi),
        scaled(INSPECTOR_HEIGHT_DP - 130, dpi),
        hwnd,
        INSPECTOR_LIST_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let note_title = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        wide_utf16("EDIT").as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | Win::WS_TABSTOP | Win::ES_AUTOHSCROLL as u32,
        scaled(16, dpi),
        scaled(96, dpi),
        scaled(INSPECTOR_WIDTH_DP - 32, dpi),
        scaled(30, dpi),
        hwnd,
        INSPECTOR_NOTE_TITLE_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let note_body = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        wide_utf16("EDIT").as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD
            | Win::WS_TABSTOP
            | Win::WS_VSCROLL
            | Win::ES_MULTILINE as u32
            | Win::ES_AUTOVSCROLL as u32,
        scaled(16, dpi),
        scaled(134, dpi),
        scaled(INSPECTOR_WIDTH_DP - 32, dpi),
        scaled(INSPECTOR_HEIGHT_DP - 204, dpi),
        hwnd,
        INSPECTOR_NOTE_BODY_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let button_style = Win::WS_CHILD | Win::WS_TABSTOP | Win::BS_PUSHBUTTON as u32;
    let note_save = CreateWindowExW(
        0,
        wide_utf16("BUTTON").as_ptr(),
        wide_utf16("保存").as_ptr(),
        button_style,
        scaled(16, dpi),
        scaled(INSPECTOR_HEIGHT_DP - 62, dpi),
        scaled(96, dpi),
        scaled(30, dpi),
        hwnd,
        INSPECTOR_NOTE_SAVE_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let note_delete = CreateWindowExW(
        0,
        wide_utf16("BUTTON").as_ptr(),
        wide_utf16("删除").as_ptr(),
        button_style,
        scaled(INSPECTOR_WIDTH_DP - 112, dpi),
        scaled(INSPECTOR_HEIGHT_DP - 62, dpi),
        scaled(96, dpi),
        scaled(30, dpi),
        hwnd,
        INSPECTOR_NOTE_DELETE_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let note_status_label = CreateWindowExW(
        0,
        wide_utf16("STATIC").as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | SS_LEFT,
        scaled(124, dpi),
        scaled(INSPECTOR_HEIGHT_DP - 62, dpi),
        scaled(INSPECTOR_WIDTH_DP - 240, dpi),
        scaled(30, dpi),
        hwnd,
        INSPECTOR_NOTE_STATUS_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let favorite_button = CreateWindowExW(
        0,
        wide_utf16("BUTTON").as_ptr(),
        wide_utf16("收藏").as_ptr(),
        button_style,
        scaled(16, dpi),
        scaled(INSPECTOR_HEIGHT_DP - 100, dpi),
        scaled(90, dpi),
        scaled(30, dpi),
        hwnd,
        INSPECTOR_FAVORITE_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let tag_edit = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        wide_utf16("EDIT").as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | Win::WS_TABSTOP | Win::ES_AUTOHSCROLL as u32,
        scaled(114, dpi),
        scaled(INSPECTOR_HEIGHT_DP - 100, dpi),
        scaled(180, dpi),
        scaled(30, dpi),
        hwnd,
        INSPECTOR_TAG_EDIT_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let tag_add = CreateWindowExW(
        0,
        wide_utf16("BUTTON").as_ptr(),
        wide_utf16("添加").as_ptr(),
        button_style,
        scaled(302, dpi),
        scaled(INSPECTOR_HEIGHT_DP - 100, dpi),
        scaled(80, dpi),
        scaled(30, dpi),
        hwnd,
        INSPECTOR_TAG_ADD_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let tag_remove = CreateWindowExW(
        0,
        wide_utf16("BUTTON").as_ptr(),
        wide_utf16("移除").as_ptr(),
        button_style,
        scaled(390, dpi),
        scaled(INSPECTOR_HEIGHT_DP - 100, dpi),
        scaled(80, dpi),
        scaled(30, dpi),
        hwnd,
        INSPECTOR_TAG_REMOVE_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let tag_list = CreateWindowExW(
        Win::WS_EX_CLIENTEDGE,
        wide_utf16("LISTBOX").as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD
            | Win::WS_TABSTOP
            | Win::WS_VSCROLL
            | Win::LBS_NOTIFY as u32
            | LBS_NOINTEGRALHEIGHT as u32,
        scaled(16, dpi),
        scaled(300, dpi),
        scaled(INSPECTOR_WIDTH_DP - 32, dpi),
        scaled(INSPECTOR_HEIGHT_DP - 380, dpi),
        hwnd,
        INSPECTOR_TAG_LIST_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if title.is_null()
        || tab.is_null()
        || preview.is_null()
        || image.is_null()
        || list.is_null()
        || note_title.is_null()
        || note_body.is_null()
        || note_save.is_null()
        || note_delete.is_null()
        || note_status_label.is_null()
        || favorite_button.is_null()
        || tag_edit.is_null()
        || tag_add.is_null()
        || tag_remove.is_null()
        || tag_list.is_null()
    {
        DeleteObject(font);
        DeleteObject(title_font);
        DestroyWindow(hwnd);
        return std::ptr::null_mut();
    }
    Win::SendMessageW(title, Win::WM_SETFONT, title_font as WPARAM, 1);
    Win::SendMessageW(tab, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(preview, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(image, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(list, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(note_title, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(note_body, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(note_save, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(note_delete, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(note_status_label, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(favorite_button, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(tag_edit, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(tag_add, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(tag_remove, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(tag_list, Win::WM_SETFONT, font as WPARAM, 1);
    Win::SendMessageW(tag_edit, EM_SETLIMITTEXT, MAX_FILE_TAG_LEN as WPARAM, 0);
    Win::SendMessageW(
        note_title,
        EM_SETLIMITTEXT,
        INSPECTOR_NOTE_TITLE_MAX_CHARS as WPARAM,
        0,
    );
    Win::SendMessageW(
        note_body,
        EM_SETLIMITTEXT,
        INSPECTOR_NOTE_BODY_MAX_CHARS as WPARAM,
        0,
    );
    for (index, tab_kind) in InspectorTab::ALL.iter().enumerate() {
        insert_full_search_tab(tab, index, tab_kind.label());
    }
    Win::SendMessageW(tab, TCM_SETCURSEL, 0, 0);
    let state = Box::new(InspectorState {
        hwnd,
        tab,
        preview,
        image,
        list,
        note_title,
        note_body,
        note_save,
        note_delete,
        note_status_label,
        favorite_button,
        tag_edit,
        tag_add,
        tag_remove,
        tag_list,
        font,
        title_font,
        background: CreateSolidBrush(palette.background),
        active_tab: InspectorTab::Preview,
        hit: None,
        evidence: None,
        related_rows: Vec::new(),
        context_rows: Vec::new(),
        generation: 0,
        preview_request: None,
        preview_bitmap: None,
        preview_failed: false,
        note_request: None,
        note: None,
        note_status: String::new(),
        metadata_request: None,
        metadata_request_id: 0,
        metadata_mutation_in_flight: false,
        metadata: InspectorMetadata::default(),
        tx,
    });
    let state_ptr = Box::into_raw(state);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    layout_inspector(state_ptr);
    show_inspector_tab(state_ptr, InspectorTab::Preview);
    hwnd
}

unsafe fn show_action_panel(state: &mut FullSearchState) {
    let Some(hit) = state.hits.get(state.selected).cloned() else {
        return;
    };
    let evidence = state.evidence.get(state.selected).cloned().flatten();
    if state.action_panel.is_null() {
        let module = GetModuleHandleW(std::ptr::null());
        state.action_panel = create_action_panel_window(module, state.hwnd, state.tx.clone());
    }
    if state.action_panel.is_null() {
        set_full_search_status(state, "无法创建操作面板");
        return;
    }
    let panel_ptr = GetWindowLongPtrW(state.action_panel, GWLP_USERDATA) as *mut ActionPanelState;
    if panel_ptr.is_null() {
        set_full_search_status(state, "操作面板状态不可用");
        return;
    }
    let root_id = full_search_similar_root_id(
        &state.source_roots,
        state.source_filter,
        state.hits.get(state.selected),
    );
    unsafe { refresh_action_panel(panel_ptr, hit, evidence, root_id, state.generation) };
    let dpi = GetDpiForWindow(state.action_panel) as i32;
    let (left, top, width, height) = action_panel_position(state.hwnd, dpi);
    SetWindowPos(
        state.action_panel,
        std::ptr::null_mut(),
        left,
        top,
        width,
        height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    ShowWindow(state.action_panel, SW_SHOW);
    SetForegroundWindow(state.action_panel);
    SetFocus((*panel_ptr).edit);
}

unsafe fn refresh_inspector(
    state_ptr: *mut InspectorState,
    hit: SearchHit,
    evidence: Option<MatchEvidence>,
    related_hits: &[SearchHit],
    generation: u64,
) {
    let state = unsafe { &mut *state_ptr };
    let preview_identity_changed = state.generation != generation
        || state
            .hit
            .as_ref()
            .map(|old| (old.object_id, old.path.as_str()))
            != Some((hit.object_id, hit.path.as_str()));
    let related_rows = inspector_related_rows(&hit, related_hits);
    if preview_identity_changed {
        unsafe { discard_inspector_preview_image(state_ptr) };
        state.preview_request = None;
        state.preview_failed = false;
        state.note_request = None;
        state.note = None;
        state.note_status.clear();
        state.metadata_request = None;
        state.metadata_mutation_in_flight = false;
        state.metadata = InspectorMetadata::default();
        state.context_rows.clear();
        Win::SendMessageW(state.tag_list, LB_RESETCONTENT, 0, 0);
        Win::SetWindowTextW(state.tag_edit, wide_utf16("").as_ptr());
        Win::SetWindowTextW(state.note_title, wide_utf16("").as_ptr());
        Win::SetWindowTextW(state.note_body, wide_utf16("").as_ptr());
    }
    state.generation = generation;
    state.hit = Some(hit);
    state.evidence = evidence;
    state.related_rows = related_rows;
    let title = state
        .hit
        .as_ref()
        .map(|hit| middle_ellipsis(&hit.name, 64))
        .unwrap_or_else(|| "无选中结果".to_owned());
    let text = wide_utf16(&format!("详情 · {title}"));
    Win::SetWindowTextW(state.hwnd, text.as_ptr());
    show_inspector_tab(state_ptr, state.active_tab);
}

fn inspector_context_is_current(
    state: &InspectorState,
    generation: u64,
    center_object_id: u64,
    center_path: &str,
) -> bool {
    context_identity_matches(
        generation,
        state.generation,
        center_object_id,
        state.hit.as_ref(),
        center_path,
    )
}

fn context_identity_matches(
    generation: u64,
    active_generation: u64,
    center_object_id: u64,
    hit: Option<&SearchHit>,
    center_path: &str,
) -> bool {
    generation == active_generation
        && center_object_id != 0
        && hit.is_some_and(|hit| hit.object_id == center_object_id && hit.path == center_path)
}

unsafe fn update_inspector_context(
    state_ptr: *mut InspectorState,
    generation: u64,
    kind: ContextLensKind,
    center_object_id: u64,
    center_path: &str,
    hits: &[SearchHit],
) -> bool {
    let state = unsafe { &mut *state_ptr };
    if !inspector_context_is_current(state, generation, center_object_id, center_path) {
        return false;
    }
    let incoming = inspector_context_rows(kind, center_path, hits);
    state.context_rows = merge_inspector_context_rows(&state.context_rows, &incoming);
    unsafe { show_inspector_tab(state_ptr, InspectorTab::Related) };
    true
}

unsafe fn discard_inspector_preview_image(state_ptr: *mut InspectorState) {
    let state = unsafe { &mut *state_ptr };
    let Some(bitmap) = state.preview_bitmap.take() else {
        return;
    };
    let previous =
        unsafe { Win::SendMessageW(state.image, STM_SETIMAGE, IMAGE_BITMAP, 0) } as HBITMAP;
    if !previous.is_null() && previous != bitmap {
        unsafe { DeleteObject(previous) };
    }
    unsafe { DeleteObject(bitmap) };
    unsafe { layout_inspector(state_ptr) };
}

unsafe fn set_inspector_preview_bitmap(state_ptr: *mut InspectorState, bitmap: HBITMAP) {
    let state = unsafe { &mut *state_ptr };
    let previous =
        unsafe { Win::SendMessageW(state.image, STM_SETIMAGE, IMAGE_BITMAP, bitmap as LPARAM) }
            as HBITMAP;
    if !previous.is_null() && previous != bitmap {
        unsafe { DeleteObject(previous) };
    }
    state.preview_bitmap = Some(bitmap);
    state.preview_failed = false;
    unsafe { layout_inspector(state_ptr) };
}

unsafe fn show_inspector_tab(state_ptr: *mut InspectorState, tab: InspectorTab) {
    let state = unsafe { &mut *state_ptr };
    state.active_tab = tab;
    Win::SendMessageW(state.tab, TCM_SETCURSEL, tab.index(), 0);
    let rows = match tab {
        InspectorTab::Preview => Vec::new(),
        InspectorTab::Notes => Vec::new(),
        InspectorTab::Matches => inspector_match_rows(state.evidence.as_ref()),
        InspectorTab::Info => state
            .hit
            .as_ref()
            .map(inspector_info_rows)
            .unwrap_or_else(|| vec!["暂无选中结果".to_owned()]),
        InspectorTab::Related => state
            .hit
            .as_ref()
            .map(|hit| inspector_related_tab_rows(hit, &state.related_rows, &state.context_rows))
            .unwrap_or_else(|| vec!["暂无选中结果".to_owned()]),
    };
    if tab == InspectorTab::Preview {
        let text = state.hit.as_ref().map_or_else(
            || "暂无选中结果".to_owned(),
            |hit| {
                let path = Path::new(&hit.path);
                if is_gallery_photo_ext(path) || is_shell_preview_ext(path) {
                    if state.preview_bitmap.is_some() {
                        bounded_inspector_text(inspector_preview_text(hit, state.evidence.as_ref()))
                    } else if state.preview_failed {
                        "预览不可用".to_owned()
                    } else {
                        "预览加载中…".to_owned()
                    }
                } else {
                    bounded_inspector_text(inspector_preview_text(hit, state.evidence.as_ref()))
                }
            },
        );
        let text = wide_utf16(&text);
        Win::SetWindowTextW(state.preview, text.as_ptr());
    } else {
        Win::SendMessageW(state.list, LB_RESETCONTENT, 0, 0);
        for row in rows {
            let text = wide_utf16(&row);
            Win::SendMessageW(state.list, LB_ADDSTRING, 0, text.as_ptr() as LPARAM);
        }
    }
    ShowWindow(
        state.preview,
        if tab == InspectorTab::Preview {
            SW_SHOW
        } else {
            SW_HIDE
        },
    );
    ShowWindow(
        state.image,
        if tab == InspectorTab::Preview {
            if state.preview_bitmap.is_some() {
                SW_SHOW
            } else {
                SW_HIDE
            }
        } else {
            SW_HIDE
        },
    );
    ShowWindow(
        state.list,
        if tab == InspectorTab::Preview || tab == InspectorTab::Notes {
            SW_HIDE
        } else {
            SW_SHOW
        },
    );
    let notes_tab = tab == InspectorTab::Notes;
    ShowWindow(state.note_title, if notes_tab { SW_SHOW } else { SW_HIDE });
    ShowWindow(state.note_body, if notes_tab { SW_SHOW } else { SW_HIDE });
    ShowWindow(state.note_save, if notes_tab { SW_SHOW } else { SW_HIDE });
    ShowWindow(state.note_delete, if notes_tab { SW_SHOW } else { SW_HIDE });
    ShowWindow(
        state.note_status_label,
        if notes_tab { SW_SHOW } else { SW_HIDE },
    );
    ShowWindow(
        state.favorite_button,
        if notes_tab { SW_SHOW } else { SW_HIDE },
    );
    ShowWindow(state.tag_edit, if notes_tab { SW_SHOW } else { SW_HIDE });
    ShowWindow(state.tag_add, if notes_tab { SW_SHOW } else { SW_HIDE });
    ShowWindow(state.tag_remove, if notes_tab { SW_SHOW } else { SW_HIDE });
    ShowWindow(state.tag_list, if notes_tab { SW_SHOW } else { SW_HIDE });
    if notes_tab {
        let favorite_text = if state.metadata.favorite {
            "取消收藏"
        } else {
            "收藏"
        };
        Win::SetWindowTextW(state.favorite_button, wide_utf16(favorite_text).as_ptr());
        Win::SendMessageW(state.tag_list, LB_RESETCONTENT, 0, 0);
        for tag in &state.metadata.tags {
            let text = wide_utf16(tag);
            Win::SendMessageW(state.tag_list, LB_ADDSTRING, 0, text.as_ptr() as LPARAM);
        }
        if let Some(note) = state.note.as_ref() {
            let title = wide_utf16(&note.title);
            let body = wide_utf16(&note.body);
            Win::SetWindowTextW(state.note_title, title.as_ptr());
            Win::SetWindowTextW(state.note_body, body.as_ptr());
        }
        request_inspector_metadata_from_state(state_ptr);
        unsafe { request_inspector_note_from_state(state_ptr) };
    }
}

unsafe fn show_inspector(state: &mut FullSearchState) {
    let Some(hit) = state.hits.get(state.selected).cloned() else {
        set_full_search_status(state, "请先选择搜索结果");
        return;
    };
    let evidence = state.evidence.get(state.selected).cloned().flatten();
    if state.inspector.is_null() {
        let module = GetModuleHandleW(std::ptr::null());
        state.inspector = create_inspector_window(module, state.hwnd, state.preview_tx.clone());
    }
    if state.inspector.is_null() {
        set_full_search_status(state, "无法创建详情窗口");
        return;
    }
    let inspector_ptr = GetWindowLongPtrW(state.inspector, GWLP_USERDATA) as *mut InspectorState;
    if inspector_ptr.is_null() {
        set_full_search_status(state, "详情窗口状态不可用");
        return;
    }
    refresh_inspector(inspector_ptr, hit, evidence, &state.hits, state.generation);
    state.inspector_visible = true;
    unsafe { layout_full_search_state(state) };
    ShowWindow(state.inspector, SW_SHOW);
    SetFocus(unsafe { (*inspector_ptr).tab });
    schedule_inspector_preview(state);
}

unsafe fn hide_inspector(state: &mut FullSearchState) {
    if state.inspector.is_null() || !state.inspector_visible {
        return;
    }
    state.inspector_visible = false;
    unsafe { ShowWindow(state.inspector, SW_HIDE) };
    unsafe { layout_full_search_state(state) };
}

fn preview_debounce_millis(duration: Duration) -> u32 {
    let millis = duration.as_millis();
    if millis == 0 {
        1
    } else {
        u32::try_from(millis).unwrap_or(u32::MAX)
    }
}

unsafe fn schedule_inspector_preview(state: &mut FullSearchState) {
    if state.inspector.is_null() || unsafe { IsWindowVisible(state.inspector) } == 0 {
        return;
    }
    unsafe {
        KillTimer(state.hwnd, INSPECTOR_PREVIEW_TIMER);
        SetTimer(
            state.hwnd,
            INSPECTOR_PREVIEW_TIMER,
            preview_debounce_millis(INSPECTOR_PREVIEW_DEBOUNCE),
            None,
        );
    }
}

unsafe fn request_inspector_preview(state: &mut FullSearchState) {
    if state.inspector.is_null() || unsafe { IsWindowVisible(state.inspector) } == 0 {
        return;
    }
    let Some(hit) = state.hits.get(state.selected).cloned() else {
        return;
    };
    let inspector_ptr =
        unsafe { GetWindowLongPtrW(state.inspector, GWLP_USERDATA) } as *mut InspectorState;
    if inspector_ptr.is_null() {
        return;
    }
    let requested = unsafe { (*inspector_ptr).preview_request.as_ref() };
    let Some(request) =
        inspector_preview_request(state.generation, hit.object_id, &hit.path, requested)
    else {
        return;
    };
    match state.preview_tx.try_send(WorkerJob::InspectorPreview {
        generation: request.generation,
        object_id: request.object_id,
        path: request.path.clone(),
    }) {
        Ok(()) => unsafe {
            (*inspector_ptr).preview_request = Some(request);
            (*inspector_ptr).preview_failed = false;
            show_inspector_tab(inspector_ptr, (*inspector_ptr).active_tab);
        },
        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
            unsafe { (*inspector_ptr).preview_failed = true };
        }
        Err(std::sync::mpsc::TrySendError::Full(_)) => {}
    }
}

#[derive(Debug)]
struct QuickLookState {
    owner: HWND,
    hwnd: HWND,
    title: HWND,
    image: HWND,
    preview: HWND,
    font: HFONT,
    title_font: HFONT,
    background: HBRUSH,
    hit: Option<SearchHit>,
    evidence: Option<MatchEvidence>,
    note: Option<FileNoteView>,
    generation: u64,
    preview_request: Option<InspectorPreviewRequest>,
    note_request: Option<InspectorPreviewRequest>,
    preview_bitmap: Option<HBITMAP>,
    preview_failed: bool,
}

fn quicklook_preview_request(
    generation: u64,
    object_id: u64,
    path: &str,
    requested: Option<&InspectorPreviewRequest>,
) -> Option<InspectorPreviewRequest> {
    if generation == 0
        || object_id == 0
        || path.is_empty()
        || path.len() > QUICKLOOK_PREVIEW_PATH_MAX_BYTES
        || !(is_gallery_photo_ext(Path::new(path)) || is_shell_preview_ext(Path::new(path)))
    {
        return None;
    }
    let request = InspectorPreviewRequest {
        generation,
        object_id,
        path: path.to_owned(),
    };
    if requested == Some(&request) {
        None
    } else {
        Some(request)
    }
}

fn quicklook_preview_is_current(
    generation: u64,
    object_id: u64,
    path: &str,
    current_generation: u64,
    current_object_id: u64,
    current_path: &str,
) -> bool {
    generation == current_generation
        && object_id == current_object_id
        && object_id != 0
        && path == current_path
        && !path.is_empty()
}

fn quicklook_note_request(
    generation: u64,
    object_id: u64,
    path: &str,
    requested: Option<&InspectorPreviewRequest>,
) -> Option<InspectorPreviewRequest> {
    if generation == 0
        || object_id == 0
        || path.is_empty()
        || path.len() > QUICKLOOK_PREVIEW_PATH_MAX_BYTES
    {
        return None;
    }
    let request = InspectorPreviewRequest {
        generation,
        object_id,
        path: path.to_owned(),
    };
    if requested == Some(&request) {
        None
    } else {
        Some(request)
    }
}

fn quicklook_note_is_current(
    generation: u64,
    object_id: u64,
    path: &str,
    current_generation: u64,
    current_object_id: u64,
    current_path: &str,
) -> bool {
    quicklook_preview_is_current(
        generation,
        object_id,
        path,
        current_generation,
        current_object_id,
        current_path,
    )
}

fn quicklook_text(
    hit: &SearchHit,
    evidence: Option<&MatchEvidence>,
    note: Option<&FileNoteView>,
) -> String {
    let mut lines = vec![
        format!("名称：{}", hit.name),
        format!("路径：{}", hit.path),
        format!("类型：{}", type_badge_label(hit)),
        format!("大小：{}", full_search_size_text(hit.indexed_size)),
        format!(
            "修改时间：{}",
            hit.indexed_mtime_ms.map_or_else(
                || "-".to_owned(),
                |value| full_search_modified_text(Some(value))
            )
        ),
        format!("已知副本：{}", hit.duplicates),
    ];
    if let Some(evidence) = evidence
        && !evidence.snippet.is_empty()
    {
        lines.push(format!(
            "{}：{}",
            evidence_kind_label(&evidence.kind),
            evidence.snippet
        ));
    }
    if let Some(note) = note {
        lines.push(format!("备注标题：{}", note.title));
        if !note.body.is_empty() {
            lines.push(format!("备注：{}", note.body));
        }
    }
    if let Some(evidence) = evidence {
        if let Some(page) = evidence.page_no {
            lines.push(format!("页码：{page}"));
        }
        if let Some(seconds) = evidence.best_ts_secs {
            lines.push(format!("时间点：{}", quicklook_time_label(seconds)));
        }
        let scene_rows = quicklook_scene_rows(&evidence.scenes);
        if !scene_rows.is_empty() {
            lines.push(format!(
                "命中场景：{}（显示 {}）",
                evidence.scenes.len(),
                scene_rows.len()
            ));
            lines.extend(scene_rows);
        }
    }
    bounded_quicklook_text(lines.join("\n"))
}

fn quicklook_time_label(seconds: u32) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn quicklook_scene_rows(scenes: &[SceneView]) -> Vec<String> {
    scenes
        .iter()
        .take(QUICKLOOK_SCENE_ROWS_MAX)
        .filter(|scene| !scene.label.is_empty() || !scene.text.is_empty())
        .map(|scene| {
            let label = if scene.label.is_empty() {
                "场景"
            } else {
                &scene.label
            };
            format!(
                "{} {}：{}",
                quicklook_time_label(scene.start_s),
                label,
                scene.text
            )
        })
        .collect()
}

fn bounded_quicklook_text(value: String) -> String {
    if value.chars().count() <= QUICKLOOK_TEXT_MAX_CHARS {
        value
    } else {
        let text: String = value.chars().take(QUICKLOOK_TEXT_MAX_CHARS).collect();
        format!("{text}…")
    }
}

fn quicklook_close_key(virtual_key: u16) -> bool {
    virtual_key == VK_ESCAPE || virtual_key == VK_SPACE
}

fn register_quicklook_class(module: HMODULE) -> bool {
    QUICKLOOK_CLASS_REGISTERED.with(|registered| {
        if registered.get() {
            return true;
        }
        let class_name = wide_utf16("OmniRepereQuickLook");
        let class = WNDCLASSEXW {
            cbSize: u32::try_from(std::mem::size_of::<WNDCLASSEXW>()).unwrap_or(u32::MAX),
            style: Win::CS_HREDRAW | Win::CS_VREDRAW,
            lpfnWndProc: Some(quicklook_window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: module,
            hIcon: std::ptr::null_mut(),
            hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), Win::IDC_ARROW) },
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        let success = unsafe { RegisterClassExW(&class) } != 0;
        registered.set(success);
        success
    })
}

unsafe fn create_quicklook_window(module: HMODULE, owner: HWND) -> HWND {
    if !register_quicklook_class(module) {
        return std::ptr::null_mut();
    }
    let probe = CreateWindowExW(
        0,
        wide_utf16("OmniRepereQuickLook").as_ptr(),
        wide_utf16("Quick Look").as_ptr(),
        Win::WS_POPUP,
        0,
        0,
        scaled(QUICKLOOK_WIDTH_DP, BASE_DPI),
        scaled(QUICKLOOK_HEIGHT_DP, BASE_DPI),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    let dpi = if probe.is_null() {
        BASE_DPI
    } else {
        let value = GetDpiForWindow(probe) as i32;
        DestroyWindow(probe);
        value.max(BASE_DPI)
    };
    let class_name = wide_utf16("OmniRepereQuickLook");
    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        wide_utf16("Quick Look").as_ptr(),
        Win::WS_OVERLAPPEDWINDOW,
        Win::CW_USEDEFAULT,
        Win::CW_USEDEFAULT,
        scaled(QUICKLOOK_WIDTH_DP, dpi),
        scaled(QUICKLOOK_HEIGHT_DP, dpi),
        owner,
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    if hwnd.is_null() {
        return std::ptr::null_mut();
    }
    let font = create_font(dpi, FONT_BODY_DP, false);
    let title_font = create_font(dpi, FONT_TITLE_DP, true);
    let palette = Palette::resolve(AppearanceMode::System, system_prefers_dark());
    let title = CreateWindowExW(
        0,
        wide_utf16("STATIC").as_ptr(),
        wide_utf16("Quick Look").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | SS_LEFT,
        scaled(16, dpi),
        scaled(14, dpi),
        scaled(QUICKLOOK_WIDTH_DP - 32, dpi),
        scaled(34, dpi),
        hwnd,
        QUICKLOOK_TITLE_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let image = CreateWindowExW(
        0,
        wide_utf16("STATIC").as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | STATIC_BITMAP_STYLE | STATIC_CENTER_IMAGE_STYLE,
        scaled(16, dpi),
        scaled(60, dpi),
        scaled(QUICKLOOK_IMAGE_DP, dpi),
        scaled(QUICKLOOK_IMAGE_DP, dpi),
        hwnd,
        QUICKLOOK_IMAGE_ID as *mut _,
        module,
        std::ptr::null(),
    );
    let preview = CreateWindowExW(
        0,
        wide_utf16("EDIT").as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD
            | Win::WS_VISIBLE
            | Win::WS_VSCROLL
            | Win::ES_MULTILINE as u32
            | Win::ES_READONLY as u32
            | Win::ES_AUTOVSCROLL as u32,
        scaled(16, dpi),
        scaled(60, dpi),
        scaled(QUICKLOOK_WIDTH_DP - 32, dpi),
        scaled(QUICKLOOK_HEIGHT_DP - 100, dpi),
        hwnd,
        QUICKLOOK_PREVIEW_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if title.is_null() || image.is_null() || preview.is_null() {
        DeleteObject(font);
        DeleteObject(title_font);
        DestroyWindow(hwnd);
        return std::ptr::null_mut();
    }
    Win::SendMessageW(title, Win::WM_SETFONT, title_font as WPARAM, 1);
    Win::SendMessageW(preview, Win::WM_SETFONT, font as WPARAM, 1);
    let state = Box::new(QuickLookState {
        owner,
        hwnd,
        title,
        image,
        preview,
        font,
        title_font,
        background: CreateSolidBrush(palette.field),
        hit: None,
        evidence: None,
        note: None,
        generation: 0,
        preview_request: None,
        note_request: None,
        preview_bitmap: None,
        preview_failed: false,
    });
    let state_ptr = Box::into_raw(state);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    apply_rounded_corners(
        hwnd,
        scaled(QUICKLOOK_WIDTH_DP, dpi),
        scaled(QUICKLOOK_HEIGHT_DP, dpi),
        dpi,
    );
    unsafe { layout_quicklook(state_ptr) };
    hwnd
}

unsafe extern "system" fn quicklook_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == Win::WM_CREATE {
        return 0;
    }
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut QuickLookState;
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    match message {
        Win::WM_ERASEBKGND => {
            let hdc = wparam as HDC;
            if !hdc.is_null() {
                let mut rect = RECT::default();
                unsafe { GetClientRect(hwnd, &mut rect) };
                unsafe { FillRect(hdc, &rect, (*state_ptr).background) };
            }
            1
        }
        Win::WM_SIZE => {
            unsafe { layout_quicklook(state_ptr) };
            0
        }
        Win::WM_KEYDOWN if quicklook_close_key(wparam as u16) => {
            unsafe { PostMessageW(hwnd, Win::WM_CLOSE, 0, 0) };
            0
        }
        WM_DPICHANGED => {
            let state = unsafe { &mut *state_ptr };
            if lparam != 0 {
                let suggested = lparam as *const RECT;
                unsafe {
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        (*suggested).left,
                        (*suggested).top,
                        (*suggested).right - (*suggested).left,
                        (*suggested).bottom - (*suggested).top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            let dpi = unsafe { GetDpiForWindow(hwnd) as i32 }.max(BASE_DPI);
            unsafe {
                Win::SendMessageW(state.title, Win::WM_SETFONT, 0, 1);
                Win::SendMessageW(state.preview, Win::WM_SETFONT, 0, 1);
                DeleteObject(state.font);
                DeleteObject(state.title_font);
                state.font = create_font(dpi, FONT_BODY_DP, false);
                state.title_font = create_font(dpi, FONT_TITLE_DP, true);
                Win::SendMessageW(state.title, Win::WM_SETFONT, state.title_font as WPARAM, 1);
                Win::SendMessageW(state.preview, Win::WM_SETFONT, state.font as WPARAM, 1);
                layout_quicklook(state_ptr);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        Win::WM_CLOSE => {
            unsafe { ShowWindow(hwnd, SW_HIDE) };
            0
        }
        Win::WM_DESTROY => {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            unsafe { discard_quicklook_preview_image(state_ptr) };
            let state = unsafe { Box::from_raw(state_ptr) };
            DeleteObject(state.font);
            DeleteObject(state.title_font);
            DeleteObject(state.background);
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

unsafe fn layout_quicklook(state_ptr: *mut QuickLookState) {
    let state = unsafe { &mut *state_ptr };
    let dpi = unsafe { GetDpiForWindow(state.hwnd) as i32 }.max(BASE_DPI);
    let margin = scaled(16, dpi);
    let mut client = RECT::default();
    unsafe { GetClientRect(state.hwnd, &mut client) };
    let content_top = scaled(60, dpi);
    let content_height = client.bottom.saturating_sub(content_top + margin);
    let image_width = if state.preview_bitmap.is_some() {
        scaled(QUICKLOOK_IMAGE_DP, dpi)
    } else {
        0
    };
    let preview_gap = if state.preview_bitmap.is_some() {
        scaled(12, dpi)
    } else {
        0
    };
    unsafe {
        SetWindowPos(
            state.title,
            std::ptr::null_mut(),
            margin,
            scaled(14, dpi),
            client.right - margin * 2,
            scaled(34, dpi),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        SetWindowPos(
            state.image,
            std::ptr::null_mut(),
            margin,
            content_top,
            image_width,
            content_height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        SetWindowPos(
            state.preview,
            std::ptr::null_mut(),
            margin + image_width + preview_gap,
            content_top,
            client.right - margin * 2 - image_width - preview_gap,
            content_height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

unsafe fn discard_quicklook_preview_image(state_ptr: *mut QuickLookState) {
    let state = unsafe { &mut *state_ptr };
    let Some(bitmap) = state.preview_bitmap.take() else {
        return;
    };
    let previous =
        unsafe { Win::SendMessageW(state.image, STM_SETIMAGE, IMAGE_BITMAP, 0) } as HBITMAP;
    if !previous.is_null() && previous != bitmap {
        unsafe { DeleteObject(previous) };
    }
    unsafe { DeleteObject(bitmap) };
    unsafe { layout_quicklook(state_ptr) };
}

unsafe fn set_quicklook_preview_bitmap(state_ptr: *mut QuickLookState, bitmap: HBITMAP) {
    let state = unsafe { &mut *state_ptr };
    let previous =
        unsafe { Win::SendMessageW(state.image, STM_SETIMAGE, IMAGE_BITMAP, bitmap as LPARAM) }
            as HBITMAP;
    if !previous.is_null() && previous != bitmap {
        unsafe { DeleteObject(previous) };
    }
    state.preview_bitmap = Some(bitmap);
    state.preview_failed = false;
    unsafe { layout_quicklook(state_ptr) };
}

unsafe fn refresh_quicklook(state_ptr: *mut QuickLookState) {
    let state = unsafe { &mut *state_ptr };
    let title = state.hit.as_ref().map_or_else(
        || "Quick Look".to_owned(),
        |hit| bounded_quicklook_text(hit.name.clone()),
    );
    let text = state.hit.as_ref().map_or_else(
        || "暂无选中结果".to_owned(),
        |hit| {
            if is_gallery_photo_ext(Path::new(&hit.path))
                || is_shell_preview_ext(Path::new(&hit.path))
            {
                if state.preview_bitmap.is_some() {
                    quicklook_text(hit, state.evidence.as_ref(), state.note.as_ref())
                } else if state.preview_failed {
                    "图片预览不可用".to_owned()
                } else {
                    "图片预览加载中…".to_owned()
                }
            } else {
                quicklook_text(hit, state.evidence.as_ref(), state.note.as_ref())
            }
        },
    );
    let title_wide = wide_utf16(&title);
    let text_wide = wide_utf16(&text);
    unsafe {
        Win::SetWindowTextW(state.title, title_wide.as_ptr());
        Win::SetWindowTextW(state.preview, text_wide.as_ptr());
        ShowWindow(
            state.image,
            if state.preview_bitmap.is_some() {
                SW_SHOW
            } else {
                SW_HIDE
            },
        );
        ShowWindow(state.preview, SW_SHOW);
        layout_quicklook(state_ptr);
    }
}

unsafe fn quicklook_position(owner: HWND, dpi: i32) -> (i32, i32, i32, i32) {
    let mut owner_rect = RECT::default();
    unsafe { Win::GetWindowRect(owner, &mut owner_rect) };
    let width = scaled(QUICKLOOK_WIDTH_DP, dpi);
    let height = scaled(QUICKLOOK_HEIGHT_DP, dpi);
    let gap = scaled(8, dpi);
    let monitor = unsafe { MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: u32::try_from(std::mem::size_of::<MONITORINFO>()).unwrap_or(u32::MAX),
        rcMonitor: RECT::default(),
        rcWork: RECT::default(),
        dwFlags: 0,
    };
    if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
        let right_position = owner_rect
            .right
            .checked_add(gap)
            .unwrap_or(info.rcWork.right);
        let left = if right_position
            .checked_add(width)
            .is_some_and(|right| right <= info.rcWork.right)
        {
            right_position
        } else {
            owner_rect
                .left
                .saturating_sub(width + gap)
                .max(info.rcWork.left)
        };
        let top = owner_rect
            .top
            .clamp(info.rcWork.top, info.rcWork.bottom.saturating_sub(height));
        return (left, top, width, height);
    }
    (
        owner_rect.right.saturating_add(gap),
        owner_rect.top,
        width,
        height,
    )
}

unsafe fn request_quicklook_preview(state: &mut AppState) {
    if state.quicklook.is_null() || unsafe { IsWindowVisible(state.quicklook) } == 0 {
        return;
    }
    let Some(hit) = state.state.hits.get(state.state.selected).cloned() else {
        return;
    };
    let state_ptr =
        unsafe { GetWindowLongPtrW(state.quicklook, GWLP_USERDATA) } as *mut QuickLookState;
    if state_ptr.is_null() {
        return;
    }
    let requested = unsafe { (*state_ptr).preview_request.as_ref() };
    let Some(request) =
        quicklook_preview_request(state.state.generation, hit.object_id, &hit.path, requested)
    else {
        return;
    };
    match state.preview_tx.try_send(WorkerJob::QuickLookPreview {
        generation: request.generation,
        object_id: request.object_id,
        path: request.path.clone(),
    }) {
        Ok(()) => unsafe {
            (*state_ptr).preview_request = Some(request);
            (*state_ptr).preview_failed = false;
            refresh_quicklook(state_ptr);
        },
        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => unsafe {
            (*state_ptr).preview_failed = true;
        },
        Err(std::sync::mpsc::TrySendError::Full(_)) => {}
    }
}

unsafe fn request_quicklook_note(state: &mut AppState) {
    if state.quicklook.is_null() || unsafe { IsWindowVisible(state.quicklook) } == 0 {
        return;
    }
    let Some(hit) = state.state.hits.get(state.state.selected).cloned() else {
        return;
    };
    let state_ptr =
        unsafe { GetWindowLongPtrW(state.quicklook, GWLP_USERDATA) } as *mut QuickLookState;
    if state_ptr.is_null() {
        return;
    }
    let requested = unsafe { (*state_ptr).note_request.as_ref() };
    let Some(request) =
        quicklook_note_request(state.state.generation, hit.object_id, &hit.path, requested)
    else {
        return;
    };
    if let Ok(()) = state.preview_tx.try_send(WorkerJob::QuickLookNote {
        generation: request.generation,
        object_id: request.object_id,
        path: request.path.clone(),
    }) {
        unsafe {
            (*state_ptr).note_request = Some(request);
        }
    }
}

unsafe fn show_quicklook(state: &mut AppState) {
    let Some(hit) = state.state.hits.get(state.state.selected).cloned() else {
        state.state.status = "请先选择搜索结果".to_owned();
        unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
        return;
    };
    if state.quicklook.is_null() {
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        state.quicklook = unsafe { create_quicklook_window(module, state.hwnd) };
    }
    if state.quicklook.is_null() {
        state.state.status = "无法创建 Quick Look 窗口".to_owned();
        unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
        return;
    }
    let state_ptr =
        unsafe { GetWindowLongPtrW(state.quicklook, GWLP_USERDATA) } as *mut QuickLookState;
    if state_ptr.is_null() {
        state.state.status = "Quick Look 状态不可用".to_owned();
        unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
        return;
    }
    unsafe {
        (*state_ptr).hit = Some(hit);
        (*state_ptr).evidence = state
            .state
            .evidence
            .get(state.state.selected)
            .cloned()
            .flatten();
        (*state_ptr).note = None;
        (*state_ptr).generation = state.state.generation;
        (*state_ptr).preview_request = None;
        (*state_ptr).note_request = None;
        (*state_ptr).preview_failed = false;
        discard_quicklook_preview_image(state_ptr);
        refresh_quicklook(state_ptr);
        let dpi = GetDpiForWindow(state.quicklook) as i32;
        let (left, top, width, height) = quicklook_position(state.hwnd, dpi);
        SetWindowPos(
            state.quicklook,
            std::ptr::null_mut(),
            left,
            top,
            width,
            height,
            SWP_NOACTIVATE,
        );
        ShowWindow(state.quicklook, Win::SW_SHOWNOACTIVATE);
    }
    unsafe { request_quicklook_note(state) };
    unsafe { request_quicklook_preview(state) };
}

fn toggle_quicklook(state: &mut AppState) {
    if state.quicklook.is_null() || unsafe { IsWindowVisible(state.quicklook) } == 0 {
        unsafe { show_quicklook(state) };
    } else {
        unsafe { ShowWindow(state.quicklook, SW_HIDE) };
    }
}

fn toggle_full_search_quicklook(state: &mut FullSearchState) {
    if state.quicklook.is_null() || unsafe { IsWindowVisible(state.quicklook) } == 0 {
        unsafe { show_full_search_quicklook(state) };
    } else {
        unsafe { ShowWindow(state.quicklook, SW_HIDE) };
    }
}

unsafe fn show_full_search_quicklook(state: &mut FullSearchState) {
    let Some(hit) = state.hits.get(state.selected).cloned() else {
        set_full_search_status(state, "请先选择搜索结果");
        return;
    };
    if state.quicklook.is_null() {
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        state.quicklook = unsafe { create_quicklook_window(module, state.hwnd) };
    }
    if state.quicklook.is_null() {
        set_full_search_status(state, "无法创建 Quick Look 窗口");
        return;
    }
    let state_ptr =
        unsafe { GetWindowLongPtrW(state.quicklook, GWLP_USERDATA) } as *mut QuickLookState;
    if state_ptr.is_null() {
        set_full_search_status(state, "Quick Look 状态不可用");
        return;
    }
    unsafe {
        (*state_ptr).hit = Some(hit);
        (*state_ptr).evidence = state.evidence.get(state.selected).cloned().flatten();
        (*state_ptr).note = None;
        (*state_ptr).generation = state.generation;
        (*state_ptr).preview_request = None;
        (*state_ptr).note_request = None;
        (*state_ptr).preview_failed = false;
        discard_quicklook_preview_image(state_ptr);
        refresh_quicklook(state_ptr);
        let dpi = GetDpiForWindow(state.quicklook) as i32;
        let (left, top, width, height) = quicklook_position(state.hwnd, dpi);
        SetWindowPos(
            state.quicklook,
            std::ptr::null_mut(),
            left,
            top,
            width,
            height,
            SWP_NOACTIVATE,
        );
        ShowWindow(state.quicklook, Win::SW_SHOWNOACTIVATE);
    }
    unsafe { request_full_search_quicklook_note(state) };
    unsafe { request_full_search_quicklook_preview(state) };
}

unsafe fn request_full_search_quicklook_preview(state: &mut FullSearchState) {
    if state.quicklook.is_null() || unsafe { IsWindowVisible(state.quicklook) } == 0 {
        return;
    }
    let state_ptr =
        unsafe { GetWindowLongPtrW(state.quicklook, GWLP_USERDATA) } as *mut QuickLookState;
    if state_ptr.is_null() {
        return;
    }
    let Some(hit) = state.hits.get(state.selected) else {
        return;
    };
    let requested = unsafe { (*state_ptr).preview_request.as_ref() };
    let Some(request) =
        quicklook_preview_request(state.generation, hit.object_id, &hit.path, requested)
    else {
        return;
    };
    match state.preview_tx.try_send(WorkerJob::QuickLookPreview {
        generation: request.generation,
        object_id: request.object_id,
        path: request.path.clone(),
    }) {
        Ok(()) => unsafe {
            (*state_ptr).preview_request = Some(request);
            (*state_ptr).preview_failed = false;
            refresh_quicklook(state_ptr);
        },
        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => unsafe {
            (*state_ptr).preview_failed = true;
        },
        Err(std::sync::mpsc::TrySendError::Full(_)) => {}
    }
}

unsafe fn request_full_search_quicklook_note(state: &mut FullSearchState) {
    if state.quicklook.is_null() || unsafe { IsWindowVisible(state.quicklook) } == 0 {
        return;
    }
    let state_ptr =
        unsafe { GetWindowLongPtrW(state.quicklook, GWLP_USERDATA) } as *mut QuickLookState;
    if state_ptr.is_null() {
        return;
    }
    let Some(hit) = state.hits.get(state.selected) else {
        return;
    };
    let requested = unsafe { (*state_ptr).note_request.as_ref() };
    let Some(request) =
        quicklook_note_request(state.generation, hit.object_id, &hit.path, requested)
    else {
        return;
    };
    if let Ok(()) = state.preview_tx.try_send(WorkerJob::QuickLookNote {
        generation: request.generation,
        object_id: request.object_id,
        path: request.path.clone(),
    }) {
        unsafe {
            (*state_ptr).note_request = Some(request);
        }
    }
}

fn handle_full_search_quicklook_preview(
    state: &mut FullSearchState,
    generation: u64,
    object_id: u64,
    path: String,
    bitmap: Option<HBITMAP>,
) {
    if unsafe { IsWindowVisible(state.quicklook) } == 0 {
        if let Some(bitmap) = bitmap {
            unsafe { DeleteObject(bitmap) };
        }
        return;
    }
    let Some(hit) = state.hits.get(state.selected) else {
        if let Some(bitmap) = bitmap {
            unsafe { DeleteObject(bitmap) };
        }
        return;
    };
    if !quicklook_preview_is_current(
        generation,
        object_id,
        &path,
        state.generation,
        hit.object_id,
        &hit.path,
    ) {
        if let Some(bitmap) = bitmap {
            unsafe { DeleteObject(bitmap) };
        }
        return;
    }
    let state_ptr =
        unsafe { GetWindowLongPtrW(state.quicklook, GWLP_USERDATA) } as *mut QuickLookState;
    if state_ptr.is_null() {
        if let Some(bitmap) = bitmap {
            unsafe { DeleteObject(bitmap) };
        }
        return;
    }
    unsafe {
        match bitmap {
            Some(bitmap) => set_quicklook_preview_bitmap(state_ptr, bitmap),
            None => {
                (*state_ptr).preview_failed = true;
                (*state_ptr).preview_request = None;
                layout_quicklook(state_ptr);
            }
        }
        refresh_quicklook(state_ptr);
    }
}

unsafe fn layout_inspector(state_ptr: *mut InspectorState) {
    let state = unsafe { &mut *state_ptr };
    let dpi = GetDpiForWindow(state.hwnd) as i32;
    let margin = scaled(16, dpi);
    let mut client = RECT::default();
    GetClientRect(state.hwnd, &mut client);
    SetWindowPos(
        state.tab,
        std::ptr::null_mut(),
        margin,
        scaled(54, dpi),
        client.right - margin * 2,
        scaled(34, dpi),
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    let content_top = scaled(96, dpi);
    let content_height = client.bottom - content_top - margin;
    let image_width = if state.preview_bitmap.is_some() {
        scaled(INSPECTOR_PREVIEW_IMAGE_DP, dpi)
    } else {
        0
    };
    let preview_gap = if state.preview_bitmap.is_some() {
        scaled(12, dpi)
    } else {
        0
    };
    SetWindowPos(
        state.image,
        std::ptr::null_mut(),
        margin,
        content_top,
        image_width,
        image_width,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.preview,
        std::ptr::null_mut(),
        margin + image_width + preview_gap,
        content_top,
        client.right - margin * 2 - image_width - preview_gap,
        content_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.list,
        std::ptr::null_mut(),
        margin,
        content_top,
        client.right - margin * 2,
        content_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    let button_height = scaled(30, dpi);
    let button_top = (client.bottom - margin - button_height).max(content_top);
    let metadata_top = (button_top - scaled(38, dpi)).max(content_top);
    let tag_list_height = (metadata_top - scaled(308, dpi)).max(scaled(80, dpi));
    let note_body_height =
        (scaled(300, dpi) - scaled(134, dpi) - scaled(8, dpi)).max(scaled(80, dpi));
    SetWindowPos(
        state.note_title,
        std::ptr::null_mut(),
        margin,
        content_top,
        client.right - margin * 2,
        scaled(30, dpi),
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.note_body,
        std::ptr::null_mut(),
        margin,
        scaled(134, dpi),
        client.right - margin * 2,
        note_body_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.note_save,
        std::ptr::null_mut(),
        margin,
        button_top,
        scaled(96, dpi),
        button_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.note_delete,
        std::ptr::null_mut(),
        client.right - margin - scaled(96, dpi),
        button_top,
        scaled(96, dpi),
        button_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.note_status_label,
        std::ptr::null_mut(),
        margin + scaled(104, dpi),
        button_top,
        client.right - margin * 2 - scaled(200, dpi),
        button_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.tag_list,
        std::ptr::null_mut(),
        margin,
        scaled(300, dpi),
        client.right - margin * 2,
        tag_list_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.favorite_button,
        std::ptr::null_mut(),
        margin,
        metadata_top,
        scaled(90, dpi),
        button_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.tag_edit,
        std::ptr::null_mut(),
        margin + scaled(98, dpi),
        metadata_top,
        scaled(180, dpi),
        button_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.tag_add,
        std::ptr::null_mut(),
        margin + scaled(286, dpi),
        metadata_top,
        scaled(80, dpi),
        button_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.tag_remove,
        std::ptr::null_mut(),
        margin + scaled(374, dpi),
        metadata_top,
        scaled(80, dpi),
        button_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
}

unsafe fn set_inspector_note_status(state_ptr: *mut InspectorState, message: &str) {
    let state = unsafe { &mut *state_ptr };
    state.note_status = message.to_owned();
    let text = wide_utf16(message);
    Win::SetWindowTextW(state.note_status_label, text.as_ptr());
}

unsafe fn save_inspector_note_from_state(state_ptr: *mut InspectorState) {
    let state = unsafe { &mut *state_ptr };
    let Some(hit) = state.hit.clone() else {
        unsafe { set_inspector_note_status(state_ptr, "请先选择搜索结果") };
        return;
    };
    let title = unsafe { read_edit_text(state.note_title) };
    let body = unsafe { read_edit_text(state.note_body) };
    if let Some(error) = inspector_note_input_error(&title, &body) {
        unsafe { set_inspector_note_status(state_ptr, &error) };
        return;
    }
    let request = InspectorPreviewRequest {
        generation: state.generation,
        object_id: hit.object_id,
        path: hit.path.clone(),
    };
    let sent = state
        .tx
        .try_send(WorkerJob::InspectorNoteSave {
            generation: request.generation,
            object_id: request.object_id,
            path: request.path.clone(),
            title,
            body,
        })
        .is_ok();
    unsafe {
        set_inspector_note_status(
            state_ptr,
            if sent {
                "保存中…"
            } else {
                "请求队列已满"
            },
        )
    };
}

unsafe fn toggle_inspector_favorite_from_state(state_ptr: *mut InspectorState) {
    let state = unsafe { &mut *state_ptr };
    let Some(hit) = state.hit.clone() else {
        unsafe { set_inspector_note_status(state_ptr, "请先选择搜索结果") };
        return;
    };
    let request = InspectorPreviewRequest {
        generation: state.generation,
        object_id: hit.object_id,
        path: hit.path.clone(),
    };
    let favorite = !state.metadata.favorite;
    let request_id = state.metadata_request_id.wrapping_add(1);
    let sent = state
        .tx
        .try_send(WorkerJob::InspectorFavoritePut {
            object_id: request.object_id,
            path: request.path.clone(),
            favorite,
            request_id,
        })
        .is_ok();
    if sent {
        state.metadata_request = Some(request);
        state.metadata_request_id = request_id;
        state.metadata_mutation_in_flight = true;
    }
    unsafe {
        set_inspector_note_status(
            state_ptr,
            if sent {
                "收藏状态更新中…"
            } else {
                "请求队列已满"
            },
        )
    };
}

unsafe fn mutate_inspector_tag_from_state(state_ptr: *mut InspectorState, remove: bool) {
    let state = unsafe { &mut *state_ptr };
    let Some(hit) = state.hit.clone() else {
        unsafe { set_inspector_note_status(state_ptr, "请先选择搜索结果") };
        return;
    };
    if remove {
        let selected = unsafe { Win::SendMessageW(state.tag_list, LB_GETCURSEL, 0, 0) };
        if selected < 0 {
            unsafe { set_inspector_note_status(state_ptr, "请先选择要移除的标签") };
            return;
        }
        let Some(tag) = state.metadata.tags.get(selected as usize).cloned() else {
            unsafe { set_inspector_note_status(state_ptr, "标签选择已失效") };
            return;
        };
        let request = InspectorPreviewRequest {
            generation: state.generation,
            object_id: hit.object_id,
            path: hit.path.clone(),
        };
        let request_id = state.metadata_request_id.wrapping_add(1);
        let sent = state
            .tx
            .try_send(WorkerJob::InspectorTagDelete {
                object_id: request.object_id,
                path: request.path.clone(),
                tag,
                request_id,
            })
            .is_ok();
        if sent {
            state.metadata_request = Some(request);
            state.metadata_request_id = request_id;
            state.metadata_mutation_in_flight = true;
        }
        unsafe {
            set_inspector_note_status(
                state_ptr,
                if sent {
                    "标签移除中…"
                } else {
                    "请求队列已满"
                },
            )
        };
        return;
    }
    let tag = unsafe { read_edit_text(state.tag_edit) };
    if let Some(error) = inspector_tag_input_error(&tag) {
        unsafe { set_inspector_note_status(state_ptr, &error) };
        return;
    }
    let request = InspectorPreviewRequest {
        generation: state.generation,
        object_id: hit.object_id,
        path: hit.path.clone(),
    };
    let request_id = state.metadata_request_id.wrapping_add(1);
    let sent = state
        .tx
        .try_send(WorkerJob::InspectorTagPut {
            object_id: request.object_id,
            path: request.path.clone(),
            tag,
            request_id,
        })
        .is_ok();
    if sent {
        state.metadata_request = Some(request);
        state.metadata_request_id = request_id;
        state.metadata_mutation_in_flight = true;
    }
    unsafe {
        set_inspector_note_status(
            state_ptr,
            if sent {
                "标签保存中…"
            } else {
                "请求队列已满"
            },
        )
    };
}

unsafe fn delete_inspector_note_from_state(state_ptr: *mut InspectorState) {
    let state = unsafe { &mut *state_ptr };
    let Some(hit) = state.hit.clone() else {
        unsafe { set_inspector_note_status(state_ptr, "请先选择搜索结果") };
        return;
    };
    let request = InspectorPreviewRequest {
        generation: state.generation,
        object_id: hit.object_id,
        path: hit.path.clone(),
    };
    let sent = state
        .tx
        .try_send(WorkerJob::InspectorNoteDelete {
            generation: request.generation,
            object_id: request.object_id,
            path: request.path.clone(),
        })
        .is_ok();
    unsafe {
        set_inspector_note_status(
            state_ptr,
            if sent {
                "删除中…"
            } else {
                "请求队列已满"
            },
        )
    };
}

unsafe extern "system" fn inspector_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut InspectorState;
    if state_ptr.is_null() {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let state = unsafe { &mut *state_ptr };
    match message {
        Win::WM_ERASEBKGND => {
            let hdc = wparam as HDC;
            if !hdc.is_null() {
                let mut rect = RECT::default();
                GetClientRect(hwnd, &mut rect);
                FillRect(hdc, &rect, state.background);
            }
            1
        }
        Win::WM_SIZE => {
            layout_inspector(state_ptr);
            0
        }
        WM_DPICHANGED => {
            if lparam != 0 {
                let suggested = lparam as *const RECT;
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    (*suggested).left,
                    (*suggested).top,
                    (*suggested).right - (*suggested).left,
                    (*suggested).bottom - (*suggested).top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let dpi = GetDpiForWindow(hwnd).max(BASE_DPI as u32) as i32;
            DeleteObject(state.font);
            DeleteObject(state.title_font);
            state.font = create_font(dpi, FONT_BODY_DP, false);
            state.title_font = create_font(dpi, FONT_TITLE_DP, true);
            for control in [
                state.tab,
                state.preview,
                state.list,
                state.note_title,
                state.note_body,
                state.note_save,
                state.note_delete,
                state.note_status_label,
                state.favorite_button,
                state.tag_edit,
                state.tag_add,
                state.tag_remove,
                state.tag_list,
            ] {
                Win::SendMessageW(control, Win::WM_SETFONT, state.font as WPARAM, 1);
            }
            Win::SendMessageW(state.tab, Win::WM_SETFONT, state.title_font as WPARAM, 1);
            layout_inspector(state_ptr);
            0
        }
        Win::WM_GETMINMAXINFO => {
            let info = lparam as *mut Win::MINMAXINFO;
            if !info.is_null() {
                let dpi = GetDpiForWindow(hwnd) as i32;
                (*info).ptMinTrackSize.x = scaled(INSPECTOR_WIDTH_DP, dpi);
                (*info).ptMinTrackSize.y = scaled(INSPECTOR_HEIGHT_DP, dpi);
            }
            0
        }
        Win::WM_NOTIFY => {
            let notify = lparam as *const windows_sys::Win32::UI::Controls::NMHDR;
            if !notify.is_null() {
                let notify_from = unsafe { (*notify).hwndFrom };
                let code = unsafe { (*notify).code };
                if notify_from == state.tab && code == TCN_SELCHANGE {
                    let selected = Win::SendMessageW(state.tab, TCM_GETCURSEL, 0, 0);
                    if selected >= 0
                        && let Some(tab) = InspectorTab::ALL.get(selected as usize).copied()
                    {
                        show_inspector_tab(state_ptr, tab);
                    }
                    return 0;
                }
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
        Win::WM_COMMAND
            if wparam as isize == INSPECTOR_NOTE_SAVE_ID
                || wparam as isize == INSPECTOR_NOTE_DELETE_ID
                || wparam as isize == INSPECTOR_FAVORITE_ID
                || wparam as isize == INSPECTOR_TAG_ADD_ID
                || wparam as isize == INSPECTOR_TAG_REMOVE_ID =>
        {
            match wparam as isize {
                INSPECTOR_NOTE_SAVE_ID => unsafe { save_inspector_note_from_state(state_ptr) },
                INSPECTOR_FAVORITE_ID => unsafe { toggle_inspector_favorite_from_state(state_ptr) },
                INSPECTOR_TAG_ADD_ID => unsafe {
                    mutate_inspector_tag_from_state(state_ptr, false)
                },
                INSPECTOR_TAG_REMOVE_ID => unsafe {
                    mutate_inspector_tag_from_state(state_ptr, true)
                },
                _ => unsafe { delete_inspector_note_from_state(state_ptr) },
            }
            0
        }
        Win::WM_CLOSE => {
            ShowWindow(hwnd, SW_HIDE);
            0
        }
        Win::WM_DESTROY => {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            unsafe { discard_inspector_preview_image(state_ptr) };
            DeleteObject(state.font);
            DeleteObject(state.title_font);
            DeleteObject(state.background);
            drop(Box::from_raw(state_ptr));
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe fn layout_action_panel(state_ptr: *mut ActionPanelState) {
    let state = unsafe { &mut *state_ptr };
    let dpi = GetDpiForWindow(state.hwnd) as i32;
    let margin = scaled(16, dpi);
    let mut client = RECT::default();
    GetClientRect(state.hwnd, &mut client);
    SetWindowPos(
        state.title,
        std::ptr::null_mut(),
        margin,
        scaled(14, dpi),
        client.right - margin * 2,
        scaled(30, dpi),
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.edit,
        std::ptr::null_mut(),
        margin,
        scaled(54, dpi),
        client.right - margin * 2,
        scaled(34, dpi),
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.list,
        std::ptr::null_mut(),
        margin,
        scaled(98, dpi),
        client.right - margin * 2,
        client.bottom - scaled(112, dpi),
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
}

unsafe extern "system" fn action_panel_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == Win::WM_CREATE {
        return 0;
    }
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ActionPanelState;
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let state = unsafe { &mut *state_ptr };
    match message {
        Win::WM_ERASEBKGND => {
            let hdc = wparam as HDC;
            if !hdc.is_null() {
                let mut rect = RECT::default();
                GetClientRect(hwnd, &mut rect);
                FillRect(hdc, &rect, state.background);
            }
            1
        }
        Win::WM_SIZE => {
            layout_action_panel(state_ptr);
            0
        }
        WM_DPICHANGED => {
            if lparam != 0 {
                let suggested = lparam as *const RECT;
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    (*suggested).left,
                    (*suggested).top,
                    (*suggested).right - (*suggested).left,
                    (*suggested).bottom - (*suggested).top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let dpi = GetDpiForWindow(hwnd) as i32;
            DeleteObject(state.font);
            DeleteObject(state.title_font);
            state.font = create_font(dpi.max(BASE_DPI), FONT_BODY_DP, false);
            state.title_font = create_font(dpi.max(BASE_DPI), FONT_TITLE_DP, true);
            for control in [state.title, state.edit, state.list] {
                Win::SendMessageW(control, Win::WM_SETFONT, state.font as WPARAM, 1);
            }
            Win::SendMessageW(state.title, Win::WM_SETFONT, state.title_font as WPARAM, 1);
            layout_action_panel(state_ptr);
            0
        }
        Win::WM_GETMINMAXINFO => {
            let info = lparam as *mut Win::MINMAXINFO;
            if !info.is_null() {
                let dpi = GetDpiForWindow(hwnd) as i32;
                (*info).ptMinTrackSize.x = scaled(ACTION_PANEL_WIDTH_DP, dpi);
                (*info).ptMinTrackSize.y = scaled(ACTION_PANEL_HEIGHT_DP, dpi);
            }
            0
        }
        Win::WM_COMMAND => {
            let command = wparam & 0xFFFF;
            let notification = (wparam >> 16) & 0xFFFF;
            if lparam == state.edit as isize && notification == EN_CHANGE as usize {
                state.filter = bounded_action_panel_filter(unsafe { read_edit_text(state.edit) });
                action_panel_apply_filter(state_ptr);
                return 0;
            }
            if lparam == state.list as isize {
                match notification {
                    value if value == LBN_SELCHANGE as WPARAM => {
                        let selected = Win::SendMessageW(state.list, LB_GETCURSEL, 0, 0);
                        if selected >= 0 {
                            state.selected = selected as usize;
                        }
                    }
                    value if value == LBN_DBLCLK as WPARAM => {
                        let selected = Win::SendMessageW(state.list, LB_GETCURSEL, 0, 0);
                        if selected >= 0 {
                            state.selected = selected as usize;
                            if let Some(action) =
                                state.filtered_actions.get(state.selected).copied()
                            {
                                execute_action_panel_action(state_ptr, action);
                            }
                        }
                    }
                    _ => {}
                }
                return 0;
            }
            match command {
                ACTION_PANEL_COMMAND_EXECUTE => {
                    if let Some(action) = state.filtered_actions.get(state.selected).copied() {
                        execute_action_panel_action(state_ptr, action);
                    }
                    0
                }
                ACTION_PANEL_COMMAND_HIDE => ShowWindow(hwnd, SW_HIDE) as LRESULT,
                ACTION_PANEL_COMMAND_MOVE => {
                    if !state.filtered_actions.is_empty() {
                        state.selected = full_search_selected_index(
                            state.selected,
                            lparam as i32,
                            state.filtered_actions.len(),
                        );
                        Win::SendMessageW(state.list, LB_SETCURSEL, state.selected, 0);
                    }
                    0
                }
                ACTION_PANEL_COMMAND_TOGGLE => ShowWindow(hwnd, SW_HIDE) as LRESULT,
                _ => 0,
            }
        }
        Win::WM_CLOSE => {
            ShowWindow(hwnd, SW_HIDE);
            0
        }
        Win::WM_DESTROY => {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            DeleteObject(state.font);
            DeleteObject(state.title_font);
            DeleteObject(state.background);
            let _ = unsafe { Box::from_raw(state_ptr) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

unsafe fn insert_full_search_tab(tab: HWND, index: usize, label: &str) {
    let text = wide_utf16(label);
    let mut item = TCITEMW {
        mask: TCIF_TEXT,
        iImage: -1,
        ..TCITEMW::default()
    };
    item.pszText = text.as_ptr() as *mut u16;
    item.cchTextMax = i32::try_from(text.len()).unwrap_or(i32::MAX);
    Win::SendMessageW(
        tab,
        TCM_INSERTITEMW,
        index,
        &item as *const TCITEMW as LPARAM,
    );
}

unsafe fn rebuild_full_search_tabs(state: &FullSearchState) {
    Win::SendMessageW(state.tab, TCM_DELETEALLITEMS, 0, 0);
    for (index, session) in state.sessions.iter().enumerate() {
        let query = if index == state.active_session {
            state.query.as_str()
        } else {
            session.query.as_str()
        };
        insert_full_search_tab(state.tab, index, &full_search_tab_label(query, index));
    }
    Win::SendMessageW(state.tab, TCM_SETCURSEL, state.active_session, 0);
}

fn full_search_session_from_state(state: &FullSearchState) -> FullSearchSession {
    FullSearchSession {
        query: state.query.clone(),
        submitted_query: state.submitted_query.clone(),
        generation: state.generation,
        active_generation: state.active_generation,
        hits: state.hits.clone(),
        evidence: state.evidence.clone(),
        created_meta: state.created_meta.clone(),
        selected: state.selected,
        selected_object_id: state.selected_object_id,
        status_text: state.status_text.clone(),
        kind_filter: state.kind_filter,
        time_filter: state.time_filter,
        size_filter: state.size_filter,
        source_filter: state.source_filter,
        extension_filter: state.extension_filter.clone(),
        path_prefix_filter: state.path_prefix_filter.clone(),
        relation_filter: state.relation_filter,
        content_source_filter: state.content_source_filter,
        custom_start_date: state.custom_start_date,
        custom_end_date: state.custom_end_date,
        sort: state.sort,
        view: state.view,
        relevance_order: state.relevance_order.clone(),
        pinned: state.pinned,
    }
}

fn empty_full_search_session() -> FullSearchSession {
    FullSearchSession {
        query: String::new(),
        submitted_query: String::new(),
        generation: 0,
        active_generation: 0,
        hits: Vec::new(),
        evidence: Vec::new(),
        created_meta: Vec::new(),
        selected: 0,
        selected_object_id: None,
        status_text: String::new(),
        kind_filter: None,
        time_filter: FullSearchTimeRange::All,
        size_filter: FullSearchSizeRange::All,
        source_filter: None,
        extension_filter: String::new(),
        path_prefix_filter: None,
        relation_filter: FullSearchRelationFilter::All,
        content_source_filter: FullSearchContentSource::All,
        custom_start_date: current_civil_date(),
        custom_end_date: current_civil_date(),
        sort: FullSearchSort::Relevance,
        view: FullSearchView::List,
        relevance_order: Vec::new(),
        pinned: false,
    }
}

unsafe fn load_full_search_session(state: &mut FullSearchState, session: &FullSearchSession) {
    state.query = session.query.clone();
    state.submitted_query = session.submitted_query.clone();
    state.generation = session.generation;
    state.active_generation = session.active_generation;
    state.hits = session.hits.clone();
    state.evidence = session.evidence.clone();
    state.created_meta = session.created_meta.clone();
    state.selected = session.selected;
    state.selected_object_id = session.selected_object_id;
    state.status_text = session.status_text.clone();
    state.kind_filter = session.kind_filter;
    state.time_filter = session.time_filter;
    state.size_filter = session.size_filter;
    state.source_filter = session.source_filter;
    state.extension_filter = session.extension_filter.clone();
    state.path_prefix_filter = session.path_prefix_filter.clone();
    state.relation_filter = session.relation_filter;
    state.content_source_filter = session.content_source_filter;
    state.custom_start_date = session.custom_start_date;
    state.custom_end_date = session.custom_end_date;
    state.sort = session.sort;
    state.view = session.view;
    state.relevance_order = session.relevance_order.clone();
    state.pinned = session.pinned;
    state.smart_filter_query.clear();
    state.smart_filter_expr = None;
    let text = wide_utf16(&state.query);
    Win::SetWindowTextW(state.edit, text.as_ptr());
    Win::KillTimer(state.hwnd, FULL_SEARCH_TIMER);
    state.selected = session.selected;
    Win::SendMessageW(
        state.kind_combo,
        Win::CB_SETCURSEL,
        full_search_kind_filter_index(state.kind_filter),
        0,
    );
    Win::SendMessageW(
        state.sort_combo,
        Win::CB_SETCURSEL,
        full_search_sort_index(state.sort),
        0,
    );
    Win::SendMessageW(
        state.view_combo,
        Win::CB_SETCURSEL,
        full_search_view_index(state.view),
        0,
    );
    unsafe { set_full_search_view(state, state.view) };
    Win::SendMessageW(
        state.time_combo,
        Win::CB_SETCURSEL,
        full_search_time_index(state.time_filter),
        0,
    );
    Win::SendMessageW(
        state.size_combo,
        Win::CB_SETCURSEL,
        full_search_size_index(state.size_filter),
        0,
    );
    Win::SendMessageW(
        state.source_combo,
        Win::CB_SETCURSEL,
        full_search_source_index(&state.source_roots, state.source_filter),
        0,
    );
    Win::SendMessageW(
        state.content_source_combo,
        Win::CB_SETCURSEL,
        full_search_content_source_index(state.content_source_filter),
        0,
    );
    let extension_text = wide_utf16(&state.extension_filter);
    Win::SetWindowTextW(state.extension_edit, extension_text.as_ptr());
    Win::SendMessageW(
        state.relation_combo,
        Win::CB_SETCURSEL,
        full_search_relation_index(state.relation_filter),
        0,
    );
    if let Some(start_time) = civil_date_to_system_time(state.custom_start_date) {
        Win::SendMessageW(
            state.custom_start,
            DTM_SETSYSTEMTIME,
            GDT_VALID as usize,
            &start_time as *const SYSTEMTIME as LPARAM,
        );
    }
    if let Some(end_time) = civil_date_to_system_time(state.custom_end_date) {
        Win::SendMessageW(
            state.custom_end,
            DTM_SETSYSTEMTIME,
            GDT_VALID as usize,
            &end_time as *const SYSTEMTIME as LPARAM,
        );
    }
    sync_full_search_custom_dates(state);
    refresh_full_search_results(state);
    restore_full_search_selection(state);
    unsafe { update_full_search_pin_button(state) };
    let status_text = state.status_text.clone();
    set_full_search_status(state, &status_text);
}

fn restore_full_search_selection(state: &mut FullSearchState) {
    state.selected = full_search_selected_object_index(&state.hits, state.selected_object_id);
}

fn full_search_selected_object_index(hits: &[SearchHit], selected_object_id: Option<u64>) -> usize {
    selected_object_id
        .and_then(|object_id| hits.iter().position(|hit| hit.object_id == object_id))
        .unwrap_or(0)
        .min(hits.len().saturating_sub(1))
}

fn select_full_search_object(state: &mut FullSearchState, selected: usize) {
    state.selected = selected.min(state.hits.len().saturating_sub(1));
    state.selected_object_id = state.hits.get(state.selected).map(|hit| hit.object_id);
    if !state.inspector.is_null() && unsafe { IsWindowVisible(state.inspector) } != 0 {
        let hit = state.hits.get(state.selected).cloned();
        let evidence = state.evidence.get(state.selected).cloned().flatten();
        let inspector_ptr =
            unsafe { GetWindowLongPtrW(state.inspector, GWLP_USERDATA) } as *mut InspectorState;
        if let (Some(hit), false) = (hit, inspector_ptr.is_null()) {
            unsafe {
                refresh_inspector(inspector_ptr, hit, evidence, &state.hits, state.generation)
            };
            unsafe { schedule_inspector_preview(state) };
        }
    }
}

unsafe fn update_full_search_pin_button(state: &FullSearchState) {
    let text = if state.pinned { "已固定" } else { "固定" };
    Win::SetWindowTextW(state.pin_button, wide_utf16(text).as_ptr());
}

unsafe fn toggle_pinned_full_search(state: &mut FullSearchState) {
    state.pinned = !state.pinned;
    let mut current = full_search_session_from_state(state);
    current.pinned = state.pinned;
    if let Some(session) = state.sessions.get_mut(state.active_session) {
        *session = current;
    }
    unsafe { update_full_search_pin_button(state) };
    match save_pinned_full_search_sessions(&state.pinned_sessions_path, &state.sessions) {
        Ok(()) => {
            let message = if state.pinned {
                "已固定当前搜索会话"
            } else {
                "已取消固定当前搜索会话"
            };
            set_full_search_status(state, message);
        }
        Err(message) => {
            state.pinned = !state.pinned;
            let mut current = full_search_session_from_state(state);
            current.pinned = state.pinned;
            if let Some(session) = state.sessions.get_mut(state.active_session) {
                *session = current;
            }
            unsafe { update_full_search_pin_button(state) };
            set_full_search_status(state, message);
        }
    }
}

unsafe fn save_full_search_pinned_sessions(state: &mut FullSearchState) {
    let current = full_search_session_from_state(state);
    if let Some(session) = state.sessions.get_mut(state.active_session) {
        *session = current;
    }
    let _ = save_pinned_full_search_sessions(&state.pinned_sessions_path, &state.sessions);
}

fn full_search_history_target(
    history_len: usize,
    current_index: usize,
    delta: i32,
) -> Option<usize> {
    if history_len == 0 {
        return None;
    }
    if delta == 0 {
        return None;
    }
    if delta >= 0 {
        let next = current_index.saturating_add(delta as usize);
        (next < history_len).then_some(next)
    } else {
        let previous = current_index
            .saturating_sub(usize::try_from(delta.unsigned_abs()).unwrap_or(usize::MAX));
        (previous < current_index).then_some(previous)
    }
}

fn bounded_full_search_history(history: &mut Vec<FullSearchSession>, index: &mut usize) {
    *index = (*index).min(history.len().saturating_sub(1));
    if history.len() > FULL_SEARCH_HISTORY_MAX {
        let overflow = history.len() - FULL_SEARCH_HISTORY_MAX;
        history.drain(0..overflow);
        *index = index.saturating_sub(overflow);
    }
}

fn commit_full_search_history(state: &mut FullSearchState) {
    let current = full_search_session_from_state(state);
    if state.history.last() == Some(&current) {
        return;
    }
    state
        .history
        .truncate(state.history_index.saturating_add(1));
    state.history.push(current);
    state.history_index = state.history.len().saturating_sub(1);
    bounded_full_search_history(&mut state.history, &mut state.history_index);
}

unsafe fn update_full_search_history_buttons(state: &FullSearchState) {
    EnableWindow(
        state.back_button,
        (full_search_history_target(state.history.len(), state.history_index, -1).is_some()) as i32,
    );
    EnableWindow(
        state.forward_button,
        (full_search_history_target(state.history.len(), state.history_index, 1).is_some()) as i32,
    );
}

unsafe fn navigate_full_search_history(state: &mut FullSearchState, delta: i32) {
    let Some(target) = full_search_history_target(state.history.len(), state.history_index, delta)
    else {
        return;
    };
    state.history_index = target;
    if let Some(session) = state.history.get(target).cloned() {
        load_full_search_session(state, &session);
    }
    unsafe { rebuild_full_search_tabs(state) };
    unsafe { update_full_search_history_buttons(state) };
}

unsafe fn switch_full_search_session(state: &mut FullSearchState, selected: usize) {
    if selected >= state.sessions.len() {
        return;
    }
    let current = full_search_session_from_state(state);
    if let Some(session) = state.sessions.get_mut(state.active_session) {
        *session = current;
    }
    state.active_session = selected;
    if let Some(session) = state.sessions.get(selected).cloned() {
        load_full_search_session(state, &session);
    }
    rebuild_full_search_tabs(state);
}

unsafe fn new_full_search_session(state: &mut FullSearchState) {
    if state.sessions.len() >= FULL_SEARCH_MAX_SESSIONS {
        set_full_search_status(
            state,
            &format!("最多保留 {FULL_SEARCH_MAX_SESSIONS} 个搜索会话"),
        );
        return;
    }
    let current = full_search_session_from_state(state);
    if let Some(session) = state.sessions.get_mut(state.active_session) {
        *session = current;
    }
    state.sessions.push(empty_full_search_session());
    state.active_session = state.sessions.len() - 1;
    if let Some(session) = state.sessions.get(state.active_session).cloned() {
        load_full_search_session(state, &session);
    }
    rebuild_full_search_tabs(state);
}

unsafe fn close_full_search_session(state: &mut FullSearchState) {
    if state.sessions.len() <= 1 {
        set_full_search_status(state, "至少保留一个搜索会话");
        return;
    }
    state.sessions.remove(state.active_session);
    state.active_session = state.active_session.min(state.sessions.len() - 1);
    if let Some(session) = state.sessions.get(state.active_session).cloned() {
        load_full_search_session(state, &session);
    }
    rebuild_full_search_tabs(state);
}

fn full_search_tab_label(query: &str, index: usize) -> String {
    let trimmed = query.trim();
    let label = if trimmed.is_empty() {
        format!("会话 {}", index + 1)
    } else {
        trimmed.to_owned()
    };
    if label.chars().count() <= FULL_SEARCH_TAB_LABEL_MAX_CHARS {
        label
    } else {
        middle_ellipsis(&label, FULL_SEARCH_TAB_LABEL_MAX_CHARS)
    }
}

fn full_search_kind_filter_index(filter: Option<&str>) -> usize {
    match filter {
        None => 0,
        Some(kind) => FULL_SEARCH_KIND_VALUES
            .iter()
            .position(|value| *value == Some(kind))
            .unwrap_or(0),
    }
}

fn full_search_sort_index(sort: FullSearchSort) -> usize {
    match sort {
        FullSearchSort::Relevance => 0,
        FullSearchSort::Modified => 1,
        FullSearchSort::Created => 2,
        FullSearchSort::Name => 3,
        FullSearchSort::Size => 4,
    }
}

fn full_search_time_range(index: usize) -> FullSearchTimeRange {
    FullSearchTimeRange::ALL
        .get(index)
        .copied()
        .unwrap_or(FullSearchTimeRange::All)
}

fn full_search_time_index(filter: FullSearchTimeRange) -> usize {
    FullSearchTimeRange::ALL
        .iter()
        .position(|item| *item == filter)
        .unwrap_or(0)
}

fn full_search_size_range(index: usize) -> FullSearchSizeRange {
    FullSearchSizeRange::ALL
        .get(index)
        .copied()
        .unwrap_or(FullSearchSizeRange::All)
}

fn full_search_size_index(filter: FullSearchSizeRange) -> usize {
    FullSearchSizeRange::ALL
        .iter()
        .position(|item| *item == filter)
        .unwrap_or(0)
}

fn full_search_relation_range(index: usize) -> FullSearchRelationFilter {
    FullSearchRelationFilter::ALL
        .get(index)
        .copied()
        .unwrap_or(FullSearchRelationFilter::All)
}

fn full_search_relation_index(filter: FullSearchRelationFilter) -> usize {
    FullSearchRelationFilter::ALL
        .iter()
        .position(|item| *item == filter)
        .unwrap_or(0)
}

fn full_search_content_source(index: usize) -> FullSearchContentSource {
    FullSearchContentSource::ALL
        .get(index)
        .copied()
        .unwrap_or(FullSearchContentSource::All)
}

fn full_search_content_source_index(filter: FullSearchContentSource) -> usize {
    FullSearchContentSource::ALL
        .iter()
        .position(|item| *item == filter)
        .unwrap_or(0)
}

fn full_search_source_label(id: i64, path: &str) -> String {
    let label = format!("#{id} · {path}");
    middle_ellipsis(&label, FULL_SEARCH_SOURCE_LABEL_MAX_CHARS)
}

fn full_search_source_index(roots: &[(i64, String)], selected: Option<u64>) -> usize {
    selected
        .and_then(|selected| {
            roots
                .iter()
                .position(|(root_id, _)| u64::try_from(*root_id).ok() == Some(selected))
        })
        .map_or(0, |index| index + 1)
}

fn full_search_source_filter(index: usize, roots: &[(i64, String)]) -> Option<u64> {
    if index == 0 {
        return None;
    }
    roots
        .get(index - 1)
        .and_then(|(root_id, _)| u64::try_from(*root_id).ok())
}

unsafe fn set_full_search_source_roots(state: &mut FullSearchState, roots: Vec<(i64, String)>) {
    unsafe { Win::SendMessageW(state.source_combo, Win::CB_RESETCONTENT, 0, 0) };
    let all_sources = wide_utf16("全部来源");
    unsafe {
        Win::SendMessageW(
            state.source_combo,
            Win::CB_ADDSTRING,
            0,
            all_sources.as_ptr() as LPARAM,
        )
    };
    state.source_filter = state.source_filter.filter(|selected| {
        roots
            .iter()
            .any(|(root_id, _)| u64::try_from(*root_id).ok() == Some(*selected))
    });
    state.source_roots = roots;
    for (root_id, path) in &state.source_roots {
        let label = wide_utf16(&full_search_source_label(*root_id, path));
        unsafe {
            Win::SendMessageW(
                state.source_combo,
                Win::CB_ADDSTRING,
                0,
                label.as_ptr() as LPARAM,
            )
        };
    }
    unsafe {
        Win::SendMessageW(
            state.source_combo,
            Win::CB_SETCURSEL,
            full_search_source_index(&state.source_roots, state.source_filter),
            0,
        )
    };
}

fn pinned_scope_label(
    root_id: Option<u64>,
    path_prefix: Option<&str>,
    roots: &[(i64, String)],
) -> String {
    if let Some(prefix) = path_prefix {
        let label = Path::new(prefix)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(prefix);
        return bounded_saved_search_text(label.to_owned(), PINNED_SCOPE_LABEL_MAX_CHARS);
    }
    root_id
        .and_then(|root_id| i64::try_from(root_id).ok())
        .and_then(|root_id| roots.iter().find(|(candidate, _)| *candidate == root_id))
        .and_then(|(_, path)| {
            Path::new(path)
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| {
                    bounded_saved_search_text(name.to_owned(), PINNED_SCOPE_LABEL_MAX_CHARS)
                })
        })
        .unwrap_or_else(|| "来源".to_owned())
}

fn full_search_scope_index(
    scopes: &[PinnedScope],
    root_id: Option<u64>,
    path_prefix: Option<&str>,
) -> usize {
    scopes
        .iter()
        .position(|scope| scope.root_id == root_id && scope.path_prefix.as_deref() == path_prefix)
        .map_or(0, |index| index + 1)
}

unsafe fn sync_full_search_scope_combo(state: &mut FullSearchState) {
    unsafe { Win::SendMessageW(state.scope_combo, Win::CB_RESETCONTENT, 0, 0) };
    let everywhere = wide_utf16("Everywhere");
    unsafe {
        Win::SendMessageW(
            state.scope_combo,
            Win::CB_ADDSTRING,
            0,
            everywhere.as_ptr() as LPARAM,
        )
    };
    for scope in &state.pinned_scopes {
        let label = wide_utf16(&scope.label);
        unsafe {
            Win::SendMessageW(
                state.scope_combo,
                Win::CB_ADDSTRING,
                0,
                label.as_ptr() as LPARAM,
            )
        };
    }
    unsafe {
        Win::SendMessageW(
            state.scope_combo,
            Win::CB_SETCURSEL,
            full_search_scope_index(
                &state.pinned_scopes,
                state.source_filter,
                state.path_prefix_filter.as_deref(),
            ),
            0,
        )
    };
}

unsafe fn apply_full_search_scope(state: &mut FullSearchState, selected: isize) {
    if selected <= 0 {
        state.source_filter = None;
        state.path_prefix_filter = None;
    } else if let Some(scope) = state.pinned_scopes.get(selected.saturating_sub(1) as usize) {
        state.source_filter = scope.root_id;
        state.path_prefix_filter = scope.path_prefix.clone();
    } else {
        unsafe { sync_full_search_scope_combo(state) };
        return;
    }
    unsafe {
        Win::SendMessageW(
            state.source_combo,
            Win::CB_SETCURSEL,
            full_search_source_index(&state.source_roots, state.source_filter),
            0,
        );
        sync_full_search_scope_combo(state);
    };
    submit_full_search(state);
}

unsafe fn pin_current_full_search_scope(state: &mut FullSearchState) {
    let mut path_prefix = state.path_prefix_filter.clone();
    if path_prefix.is_none()
        && let Some(hit) = state.hits.get(state.selected)
        && let Some(parent) = Path::new(&hit.path).parent()
    {
        path_prefix = full_search_bounded_path_prefix(&parent.to_string_lossy());
    }
    if state.source_filter.is_none() && path_prefix.is_none() {
        set_full_search_status(state, "请先选择来源或路径 Scope");
        return;
    }
    let label = pinned_scope_label(
        state.source_filter,
        path_prefix.as_deref(),
        &state.source_roots,
    );
    let scope = PinnedScope {
        label,
        root_id: state.source_filter,
        path_prefix,
    };
    state.pinned_scopes.retain(|existing| {
        existing.root_id != scope.root_id || existing.path_prefix != scope.path_prefix
    });
    if state.pinned_scopes.len() >= PINNED_SCOPE_MAX {
        set_full_search_status(state, &format!("最多保留 {PINNED_SCOPE_MAX} 个固定 Scope"));
        return;
    }
    state.pinned_scopes.push(scope);
    match save_pinned_scopes(&state.pinned_scopes_path, &state.pinned_scopes) {
        Ok(()) => unsafe { sync_full_search_scope_combo(state) },
        Err(message) => {
            state.pinned_scopes.pop();
            set_full_search_status(state, message);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CivilDate {
    year: i64,
    month: u32,
    day: u32,
}

fn civil_date_to_epoch_days(date: CivilDate) -> Option<i64> {
    let year = date.year;
    let month = date.month;
    let day = date.day;
    if !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    let leap = (year.rem_euclid(4) == 0 && year.rem_euclid(100) != 0) || year.rem_euclid(400) == 0;
    let february = if leap { 29 } else { 28 };
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => february,
        _ => 0,
    };
    if day > max_day {
        return None;
    }
    let adjusted_year = if month <= 2 { year - 1 } else { year };
    let adjusted_month = if month <= 2 { month + 12 } else { month };
    let era = adjusted_year.div_euclid(400);
    let year_of_era = adjusted_year.rem_euclid(400);
    let month_index = i64::from(adjusted_month - 3);
    let day_of_year = (153 * month_index + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era.checked_mul(146_097)
        .and_then(|value| value.checked_add(day_of_era))
        .and_then(|value| value.checked_sub(719_468))
}

fn epoch_days_to_civil_date(days: i64) -> Option<CivilDate> {
    let shifted = days.checked_add(719_468)?;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era.checked_add(era.checked_mul(400)?)?;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    Some(CivilDate {
        year,
        month: u32::try_from(month).ok()?,
        day: u32::try_from(day).ok()?,
    })
}

fn system_time_to_epoch_millis(time: &SYSTEMTIME) -> Option<i64> {
    if time.wDayOfWeek >= 7
        || time.wHour >= 24
        || time.wMinute >= 60
        || time.wSecond >= 60
        || time.wMilliseconds >= 1_000
    {
        return None;
    }
    let date = CivilDate {
        year: i64::from(time.wYear),
        month: u32::from(time.wMonth),
        day: u32::from(time.wDay),
    };
    let days = civil_date_to_epoch_days(date)?;
    let time_of_day = i64::from(time.wHour) * 3_600_000
        + i64::from(time.wMinute) * 60_000
        + i64::from(time.wSecond) * 1_000
        + i64::from(time.wMilliseconds);
    days.checked_mul(86_400_000)
        .and_then(|value| value.checked_add(time_of_day))
}

fn civil_date_at_midnight(date: CivilDate) -> Option<i64> {
    civil_date_to_epoch_days(date).and_then(|days| days.checked_mul(86_400_000))
}

fn time_range_bounds(
    filter: FullSearchTimeRange,
    today: CivilDate,
    now_ms: i64,
) -> Option<(i64, i64)> {
    let start_date = match filter {
        FullSearchTimeRange::All => return Some((0, 0)),
        FullSearchTimeRange::Custom => return None,
        FullSearchTimeRange::Today => today,
        FullSearchTimeRange::ThisWeek => {
            let days = civil_date_to_epoch_days(today)?;
            let weekday = (days + 3).rem_euclid(7);
            epoch_days_to_civil_date(days.checked_sub(weekday)?)?
        }
        FullSearchTimeRange::ThisMonth => CivilDate {
            year: today.year,
            month: today.month,
            day: 1,
        },
        FullSearchTimeRange::ThisYear => CivilDate {
            year: today.year,
            month: 1,
            day: 1,
        },
    };
    Some((civil_date_at_midnight(start_date)?, now_ms))
}

fn full_search_time_bounds(
    filter: FullSearchTimeRange,
    custom_start: CivilDate,
    custom_end: CivilDate,
) -> Option<(i64, i64)> {
    if filter == FullSearchTimeRange::All {
        return Some((0, 0));
    }
    if filter == FullSearchTimeRange::Custom {
        let start = civil_date_at_midnight(custom_start)?;
        let end = civil_date_at_midnight(custom_end)?.checked_add(86_399_999)?;
        if start <= end {
            return Some((start, end));
        }
        return None;
    }
    let mut now = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut now) };
    let end = system_time_to_epoch_millis(&now)?;
    let today = CivilDate {
        year: i64::from(now.wYear),
        month: u32::from(now.wMonth),
        day: u32::from(now.wDay),
    };
    time_range_bounds(filter, today, end)
}

fn full_search_extension_filters(raw: &str) -> Vec<SearchFilter> {
    let mut filters = Vec::new();
    for token in raw.split([',', ';', ' ', '\t', '\r', '\n']) {
        let token = token.strip_prefix('.').unwrap_or(token);
        let valid = token.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        });
        if !valid {
            continue;
        }
        let mut extension = String::new();
        for character in token.chars() {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                extension.push(character.to_ascii_lowercase());
            }
            if extension.len() >= FULL_SEARCH_EXTENSION_VALUE_MAX_CHARS {
                break;
            }
        }
        if extension.is_empty()
            || filters
                .iter()
                .any(|filter| filter == &SearchFilter::Extension(extension.clone()))
        {
            continue;
        }
        filters.push(SearchFilter::Extension(extension));
        if filters.len() >= FULL_SEARCH_EXTENSION_MAX {
            break;
        }
    }
    filters
}

fn full_search_extension_key(raw: &str) -> String {
    full_search_extension_filters(raw)
        .into_iter()
        .filter_map(|filter| match filter {
            SearchFilter::Extension(extension) => Some(extension),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(",")
}

#[allow(clippy::too_many_arguments)]
fn full_search_filters(
    kind_filter: Option<&str>,
    time_filter: FullSearchTimeRange,
    size_filter: FullSearchSizeRange,
    source_filter: Option<u64>,
    extension_filters: &[SearchFilter],
    relation_filter: FullSearchRelationFilter,
    content_source_filter: FullSearchContentSource,
    custom_start_date: CivilDate,
    custom_end_date: CivilDate,
) -> Option<Vec<SearchFilter>> {
    let mut filters = kind_filter
        .map(|kind| vec![SearchFilter::Kind(kind.to_owned())])
        .unwrap_or_default();
    let (start, end) = full_search_time_bounds(time_filter, custom_start_date, custom_end_date)?;
    if time_filter != FullSearchTimeRange::All {
        filters.push(SearchFilter::MTimeStart(start));
        filters.push(SearchFilter::MTimeEnd(end));
    }
    if let Some((size_min, size_max)) = full_search_size_bounds(size_filter) {
        if let Some(size_min) = size_min {
            filters.push(SearchFilter::SizeMin(size_min));
        }
        if let Some(size_max) = size_max {
            filters.push(SearchFilter::SizeMax(size_max));
        }
    }
    if let Some(source_filter) = source_filter {
        filters.push(SearchFilter::RootId(source_filter));
    }
    filters.extend(extension_filters.iter().cloned());
    if let Some(relation_filter) = relation_filter.filter() {
        filters.push(relation_filter);
    }
    if let Some(content_source_filter) = content_source_filter.filter() {
        filters.push(content_source_filter);
    }
    Some(filters)
}

fn full_search_size_bounds(filter: FullSearchSizeRange) -> Option<(Option<u64>, Option<u64>)> {
    const MIB: u64 = 1_048_576;
    match filter {
        FullSearchSizeRange::All => Some((None, None)),
        FullSearchSizeRange::Under1MiB => Some((None, Some(MIB.saturating_sub(1)))),
        FullSearchSizeRange::OneTo100MiB => {
            Some((Some(MIB), Some(MIB.checked_mul(100)?.saturating_sub(1))))
        }
        FullSearchSizeRange::HundredMiBToOneGiB => Some((
            Some(MIB.checked_mul(100)?),
            Some(MIB.checked_mul(1_024)?.saturating_sub(1)),
        )),
        FullSearchSizeRange::Over1GiB => Some((Some(MIB.checked_mul(1_024)?), None)),
    }
}

unsafe fn subclass_full_search_edit(edit: HWND) {
    let original = SetWindowLongPtrW(
        edit,
        GWLP_WNDPROC,
        std::mem::transmute::<WNDPROC, isize>(Some(full_search_edit_window_proc)),
    );
    FULL_SEARCH_EDIT_PROC.set(original);
}

unsafe extern "system" fn full_search_edit_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let original = FULL_SEARCH_EDIT_PROC.get();
    if original != 0 && message == Win::WM_KEYDOWN {
        let parent = Win::GetParent(hwnd);
        match wparam as u16 {
            VK_RETURN => {
                let command = if (GetKeyState(VK_MENU as i32) as u16 & 0x8000) != 0 {
                    5
                } else if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 {
                    4
                } else {
                    1
                };
                PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, command), 0);
                return 0;
            }
            VK_ESCAPE => {
                PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 2), 0);
                return 0;
            }
            VK_DOWN | VK_UP => {
                let delta = if wparam as u16 == VK_DOWN { 1 } else { -1 };
                PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 3), delta as LPARAM);
                return 0;
            }
            VK_T if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 => {
                PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 7), 0);
                return 0;
            }
            VK_W if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 => {
                PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 8), 0);
                return 0;
            }
            VK_S if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 => {
                PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 9), 0);
                return 0;
            }
            VK_L if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 => {
                PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 10), 0);
                return 0;
            }
            VK_B if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 => {
                PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 16), 0);
                return 0;
            }
            VK_K if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 => {
                PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 11), 0);
                return 0;
            }
            VK_P if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 => {
                PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 17), 0);
                return 0;
            }
            key @ 0x31..=0x34 if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 => {
                PostMessageW(parent, APP_FULL_SEARCH_VIEW_MODE, (key - 0x31) as usize, 0);
                return 0;
            }
            VK_LEFT if (GetKeyState(VK_MENU as i32) as u16 & 0x8000) != 0 => {
                PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 12), 0);
                return 0;
            }
            VK_RIGHT if (GetKeyState(VK_MENU as i32) as u16 & 0x8000) != 0 => {
                PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 13), 0);
                return 0;
            }
            _ => {}
        }
    }
    CallWindowProcW(
        std::mem::transmute::<isize, WNDPROC>(original),
        hwnd,
        message,
        wparam,
        lparam,
    )
}

unsafe extern "system" fn full_search_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == Win::WM_CREATE {
        return 0;
    }
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FullSearchState;
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let state = unsafe { &mut *state_ptr };
    match message {
        Win::WM_ERASEBKGND => {
            let hdc = wparam as HDC;
            if !hdc.is_null() {
                let mut rect = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                GetClientRect(hwnd, &mut rect);
                FillRect(hdc, &rect, state.field_brush);
            }
            1
        }
        Win::WM_SIZE => {
            layout_full_search(state_ptr);
            0
        }
        WM_DPICHANGED => {
            if lparam != 0 {
                let suggested = lparam as *const RECT;
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    (*suggested).left,
                    (*suggested).top,
                    (*suggested).right - (*suggested).left,
                    (*suggested).bottom - (*suggested).top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let dpi = GetDpiForWindow(hwnd) as i32;
            DeleteObject(state.font);
            state.font = create_font(dpi.max(BASE_DPI), FONT_BODY_DP, false);
            for control in [
                state.edit,
                state.kind_combo,
                state.sort_combo,
                state.tab,
                state.list,
                state.status,
                state.buffer_button,
                state.extension_label,
                state.extension_edit,
                state.relation_label,
                state.relation_combo,
                state.content_source_label,
                state.content_source_combo,
                state.custom_start_label,
                state.custom_start,
                state.custom_end_label,
                state.custom_end,
                state.back_button,
                state.forward_button,
                state.pin_button,
            ] {
                Win::SendMessageW(control, Win::WM_SETFONT, state.font as WPARAM, 1);
            }
            layout_full_search(state_ptr);
            0
        }
        Win::WM_GETMINMAXINFO => {
            let info = lparam as *mut Win::MINMAXINFO;
            if !info.is_null() {
                let dpi = GetDpiForWindow(hwnd) as i32;
                (*info).ptMinTrackSize.x = scaled(FULL_SEARCH_MIN_WIDTH_DP, dpi);
                (*info).ptMinTrackSize.y = scaled(FULL_SEARCH_MIN_HEIGHT_DP, dpi);
            }
            0
        }
        Win::WM_TIMER if wparam == FULL_SEARCH_TIMER => {
            KillTimer(hwnd, FULL_SEARCH_TIMER);
            submit_full_search(state);
            0
        }
        Win::WM_TIMER if wparam == INSPECTOR_PREVIEW_TIMER => {
            KillTimer(hwnd, INSPECTOR_PREVIEW_TIMER);
            let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FullSearchState;
            if !state.is_null() {
                request_inspector_preview(&mut *state);
            }
            0
        }
        Win::WM_VKEYTOITEM if wparam == VK_SPACE as usize => {
            toggle_full_search_quicklook(state);
            -2
        }
        APP_FULL_SEARCH_VIEW_MODE => {
            if wparam <= full_search_view_index(FullSearchView::Timeline) {
                unsafe { set_full_search_view(state, full_search_view(wparam)) };
            }
            0
        }
        Win::WM_COMMAND => {
            let result = handle_full_search_command(state, wparam, lparam);
            unsafe { layout_full_search(state_ptr) };
            result
        }
        Win::WM_NOTIFY => unsafe { handle_full_search_notify(state, lparam) },
        Win::WM_CLOSE => {
            ShowWindow(hwnd, SW_HIDE);
            if !state.action_panel.is_null() {
                ShowWindow(state.action_panel, SW_HIDE);
            }
            if !state.inspector.is_null() {
                hide_inspector(state);
            }
            if !state.quicklook.is_null() {
                ShowWindow(state.quicklook, SW_HIDE);
            }
            0
        }
        Win::WM_CONTEXTMENU => {
            if lparam != -1_isize {
                let mut cursor = POINT { x: 0, y: 0 };
                unsafe { Win::GetCursorPos(&mut cursor) };
                unsafe { ScreenToClient(hwnd, &mut cursor) };
                let point_parameter =
                    ((cursor.y as usize & 0xFFFF) << 16) | (cursor.x as usize & 0xFFFF);
                let item = unsafe {
                    Win::SendMessageW(state.list, LB_ITEMFROMPOINT, 0, point_parameter as LPARAM)
                };
                let item = item as usize & 0xFFFF;
                if item != usize::MAX {
                    state.selected = item.min(state.hits.len().saturating_sub(1));
                    set_full_search_list_selection(state, state.selected);
                }
            }
            show_full_search_action_menu(state);
            0
        }
        Win::WM_CTLCOLORSTATIC => {
            let hdc = wparam as HDC;
            unsafe {
                SetBkMode(hdc, TRANSPARENT as i32);
                SetTextColor(hdc, state.palette.text);
            }
            state.field_brush as LRESULT
        }
        Win::WM_SETTINGCHANGE => {
            let palette = Palette::resolve(state.appearance_mode, system_prefers_dark());
            if palette != state.palette
                && unsafe { replace_full_search_field_brush(state, palette) }
            {
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 1) };
            }
            0
        }
        APP_FULL_SEARCH_APPEARANCE_APPLIED => {
            state.appearance_mode = AppearanceMode::ALL
                .get(wparam)
                .copied()
                .unwrap_or(AppearanceMode::System);
            let palette = Palette::resolve(state.appearance_mode, system_prefers_dark());
            if palette != state.palette
                && unsafe { replace_full_search_field_brush(state, palette) }
            {
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 1) };
            }
            0
        }
        APP_FULL_SEARCH_DATA => {
            let payload = lparam as *mut SearchOutcome;
            if !payload.is_null() {
                let outcome = Box::from_raw(payload);
                handle_full_search_outcome(state, *outcome);
            }
            0
        }
        APP_FULL_SEARCH_STATUS => {
            let payload = lparam as *mut Result<(), String>;
            if !payload.is_null() {
                let result = Box::from_raw(payload);
                match *result {
                    Ok(()) => set_full_search_status(state, "文件操作完成"),
                    Err(error) => set_full_search_status(state, &format!("操作失败：{error}")),
                }
            }
            0
        }
        APP_FULL_SEARCH_SOURCES => {
            let payload = lparam as *mut Vec<(i64, String)>;
            if !payload.is_null() {
                let source_roots = unsafe { Box::from_raw(payload) };
                unsafe { set_full_search_source_roots(state, *source_roots) };
            }
            0
        }
        APP_FULL_SEARCH_TERMINAL_PREFERENCE_APPLIED => {
            state.terminal = TerminalPreference::ALL
                .get(wparam)
                .copied()
                .unwrap_or(TerminalPreference::SystemDefault);
            0
        }
        APP_FULL_SEARCH_TERMINAL_COMMAND_APPLIED => {
            let payload = lparam as *mut String;
            if !payload.is_null() {
                state.terminal_command = unsafe { *Box::from_raw(payload) };
            }
            0
        }
        APP_FULL_SEARCH_SMART_RUN => {
            let payload = lparam as *mut SmartCollectionView;
            if !payload.is_null() {
                let collection = unsafe { Box::from_raw(payload) };
                match smart_collection_search_input(&collection) {
                    Ok(input) => {
                        let query = wide_utf16(&input.query);
                        unsafe { Win::SetWindowTextW(state.edit, query.as_ptr()) };
                        state.query = input.query.clone();
                        state.smart_filter_query = input.query;
                        state.smart_filter_expr = input.filter_expr;
                        if let Some(view) = input.view {
                            state.view = view;
                            Win::SendMessageW(
                                state.view_combo,
                                Win::CB_SETCURSEL,
                                full_search_view_index(view),
                                0,
                            );
                            unsafe { set_full_search_view(state, view) };
                        }
                        submit_full_search(state);
                    }
                    Err(error) => set_full_search_status(state, error),
                }
            }
            0
        }
        APP_FULL_SEARCH_BUFFER_COLLECTIONS => {
            let payload = lparam as *mut Result<Vec<CollectionView>, String>;
            if !payload.is_null() {
                let result = unsafe { Box::from_raw(payload) };
                match *result {
                    Ok(collections) => {
                        state.collections = collections;
                        let smoke_path = std::env::var_os(SMOKE_ENV).map(PathBuf::from);
                        if let Some(path) = smoke_path.as_deref() {
                            smoke_merge(
                                path,
                                "collections_loaded",
                                serde_json::Value::from(state.collections.len()),
                            );
                        }
                        if smoke_path.is_some() {
                            if let Some(collection) = state.collections.first().cloned() {
                                unsafe {
                                    request_full_search_buffer_add_to_collection(
                                        state,
                                        collection.id,
                                    )
                                };
                                set_full_search_status(state, "正在加入收藏…");
                            } else {
                                set_full_search_status(state, "没有可用收藏");
                            }
                        } else {
                            unsafe { show_full_search_buffer_collection_menu(state) };
                        }
                    }
                    Err(error) => set_full_search_status(state, &format!("读取收藏失败：{error}")),
                }
            }
            0
        }
        APP_FULL_SEARCH_BUFFER_ADD => {
            let payload = lparam as *mut Result<String, String>;
            if !payload.is_null() {
                let result = unsafe { Box::from_raw(payload) };
                match *result {
                    Ok(message) => {
                        if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                            smoke_merge(&path, "collection_add_ok", serde_json::Value::from(true));
                        }
                        set_full_search_status(state, &message);
                    }
                    Err(error) => {
                        if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                            smoke_merge(
                                &path,
                                "collection_add_error",
                                serde_json::Value::from(error.clone()),
                            );
                        }
                        set_full_search_status(state, &format!("加入收藏失败：{error}"));
                    }
                }
                unsafe { update_full_search_buffer_button(state) };
            }
            0
        }
        APP_INSPECTOR_NOTES => {
            let inspector_ptr =
                unsafe { GetWindowLongPtrW(state.inspector, GWLP_USERDATA) } as *mut InspectorState;
            if !inspector_ptr.is_null() {
                unsafe { show_inspector_tab(inspector_ptr, InspectorTab::Notes) };
            }
            0
        }
        APP_SMOKE_BUFFER => {
            unsafe { run_full_search_buffer_smoke_step(state, wparam) };
            0
        }
        APP_SMOKE_CONTEXT => {
            unsafe { run_full_search_context_smoke_step(state, wparam) };
            0
        }
        APP_ACTION_PANEL_STATUS => {
            let payload = lparam as *mut String;
            if !payload.is_null() {
                let message = Box::from_raw(payload);
                set_full_search_status(state, &message);
            }
            0
        }
        APP_FULL_SEARCH_QUICKLOOK => {
            toggle_full_search_quicklook(state);
            0
        }
        APP_ACTION_PANEL_NAVIGATION => {
            if lparam != 0 {
                let payload = lparam as *mut FullSearchNavigation;
                let navigation = unsafe { *Box::from_raw(payload) };
                match navigation {
                    FullSearchNavigation::Folder(prefix) => {
                        if full_search_bounded_path_prefix(&prefix).is_none() {
                            set_full_search_status(state, "无法确定所在文件夹");
                        } else {
                            if state.query.is_empty()
                                && let Some(hit) = state.hits.get(state.selected)
                            {
                                state.query = hit.name.clone();
                                let query = wide_utf16(&state.query);
                                unsafe { Win::SetWindowTextW(state.edit, query.as_ptr()) };
                            }
                            state.path_prefix_filter = full_search_bounded_path_prefix(&prefix);
                            unsafe { KillTimer(state.hwnd, FULL_SEARCH_TIMER) };
                            submit_full_search(state);
                        }
                    }
                    FullSearchNavigation::Duplicates => {
                        state.relation_filter = FullSearchRelationFilter::Duplicates;
                        unsafe {
                            Win::SendMessageW(
                                state.relation_combo,
                                Win::CB_SETCURSEL,
                                full_search_relation_index(state.relation_filter),
                                0,
                            )
                        };
                        submit_full_search(state);
                    }
                }
            }
            0
        }
        Win::WM_DESTROY => {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            unsafe { save_full_search_pinned_sessions(state) };
            if !state.action_panel.is_null() {
                DestroyWindow(state.action_panel);
                state.action_panel = std::ptr::null_mut();
            }
            if !state.inspector.is_null() {
                DestroyWindow(state.inspector);
                state.inspector = std::ptr::null_mut();
                state.inspector_visible = false;
            }
            if !state.quicklook.is_null() {
                DestroyWindow(state.quicklook);
                state.quicklook = std::ptr::null_mut();
            }
            DeleteObject(state.font);
            DeleteObject(state.field_brush);
            ImageList_Destroy(state.gallery_images);
            let _ = Box::from_raw(state_ptr);
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe fn layout_full_search(state: *mut FullSearchState) {
    if state.is_null() {
        return;
    }
    unsafe { layout_full_search_state(&mut *state) };
}

unsafe fn layout_full_search_state(state: &mut FullSearchState) {
    let dpi = GetDpiForWindow(state.hwnd) as i32;
    let margin = scaled(16, dpi);
    let toolbar_height = scaled(34, dpi);
    let edit_height = scaled(34, dpi);
    let status_height = scaled(26, dpi);
    let gap = scaled(10, dpi);
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    GetClientRect(state.hwnd, &mut client);
    let filter_top = margin + edit_height + gap;
    let secondary_top = filter_top + toolbar_height + gap;
    SetWindowPos(
        state.kind_combo,
        std::ptr::null_mut(),
        margin,
        filter_top,
        scaled(180, dpi),
        toolbar_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.sort_combo,
        std::ptr::null_mut(),
        client.right - margin - scaled(160, dpi),
        filter_top,
        scaled(160, dpi),
        toolbar_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.time_combo,
        std::ptr::null_mut(),
        client.right - margin - scaled(336, dpi),
        filter_top,
        scaled(160, dpi),
        toolbar_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.source_combo,
        std::ptr::null_mut(),
        client.right - margin - scaled(686, dpi),
        filter_top,
        scaled(160, dpi),
        toolbar_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.view_combo,
        std::ptr::null_mut(),
        client.right - margin - scaled(808, dpi),
        filter_top,
        scaled(110, dpi),
        toolbar_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.tab,
        std::ptr::null_mut(),
        margin + scaled(296, dpi) + gap,
        filter_top,
        client.right - scaled(818, dpi),
        toolbar_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.pin_button,
        std::ptr::null_mut(),
        margin + scaled(232, dpi),
        filter_top,
        scaled(56, dpi),
        toolbar_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.extension_label,
        std::ptr::null_mut(),
        margin,
        secondary_top,
        scaled(58, dpi),
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.extension_edit,
        std::ptr::null_mut(),
        margin + scaled(68, dpi),
        secondary_top,
        scaled(180, dpi),
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.relation_label,
        std::ptr::null_mut(),
        margin + scaled(268, dpi),
        secondary_top,
        scaled(34, dpi),
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.relation_combo,
        std::ptr::null_mut(),
        margin + scaled(310, dpi),
        secondary_top,
        scaled(160, dpi),
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.content_source_label,
        std::ptr::null_mut(),
        margin + scaled(486, dpi),
        secondary_top,
        scaled(76, dpi),
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.content_source_combo,
        std::ptr::null_mut(),
        margin + scaled(570, dpi),
        secondary_top,
        scaled(160, dpi),
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.scope_combo,
        std::ptr::null_mut(),
        margin + scaled(750, dpi),
        secondary_top,
        scaled(160, dpi),
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.scope_pin_button,
        std::ptr::null_mut(),
        margin + scaled(920, dpi),
        secondary_top,
        scaled(64, dpi),
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    let custom_top = secondary_top + edit_height + gap;
    let custom_visible = state.time_filter == FullSearchTimeRange::Custom;
    let custom_height = if custom_visible { edit_height } else { 0 };
    SetWindowPos(
        state.custom_start_label,
        std::ptr::null_mut(),
        margin,
        custom_top,
        scaled(76, dpi),
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.custom_start,
        std::ptr::null_mut(),
        margin + scaled(100, dpi),
        custom_top,
        scaled(150, dpi),
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.custom_end_label,
        std::ptr::null_mut(),
        margin + scaled(266, dpi),
        custom_top,
        scaled(26, dpi),
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.custom_end,
        std::ptr::null_mut(),
        margin + scaled(300, dpi),
        custom_top,
        scaled(150, dpi),
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    for control in [
        state.custom_start_label,
        state.custom_start,
        state.custom_end_label,
        state.custom_end,
    ] {
        Win::ShowWindow(control, if custom_visible { SW_SHOW } else { SW_HIDE });
    }
    let inspector_visible = state.inspector_visible && !state.inspector.is_null();
    let inspector_width = if inspector_visible {
        scaled(INSPECTOR_WIDTH_DP, dpi)
    } else {
        0
    };
    let available_width = client.right - margin * 2;
    let inspector_left = available_width - inspector_width;
    let content_width = if inspector_visible {
        (inspector_left - gap).max(scaled(240, dpi))
    } else {
        available_width
    };
    SetWindowPos(
        state.edit,
        std::ptr::null_mut(),
        margin,
        margin,
        available_width,
        edit_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    let content_top = custom_top + custom_height + gap;
    let content_height = client.bottom
        - margin * 3
        - toolbar_height
        - edit_height
        - custom_height
        - gap * 2
        - status_height;
    for control in [
        state.list,
        state.details_list,
        state.gallery_list,
        state.timeline_list,
    ] {
        SetWindowPos(
            control,
            std::ptr::null_mut(),
            margin,
            content_top,
            content_width,
            content_height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    if inspector_visible {
        SetWindowPos(
            state.inspector,
            std::ptr::null_mut(),
            margin + inspector_left,
            content_top,
            inspector_width,
            content_height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        ShowWindow(state.inspector, SW_SHOW);
    }
    SetWindowPos(
        state.status,
        std::ptr::null_mut(),
        margin,
        client.bottom - margin - status_height,
        client.right - margin * 2 - scaled(110, dpi),
        status_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    SetWindowPos(
        state.buffer_button,
        std::ptr::null_mut(),
        client.right - margin - scaled(100, dpi),
        client.bottom - margin - status_height,
        scaled(100, dpi),
        status_height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
}

fn handle_full_search_command(
    state: &mut FullSearchState,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let command = wparam & 0xFFFF;
    let notification = (wparam >> 16) & 0xFFFF;
    if lparam == state.kind_combo as isize && notification == CBN_SELCHANGE as usize {
        let selected = unsafe { Win::SendMessageW(state.kind_combo, Win::CB_GETCURSEL, 0, 0) };
        state.kind_filter = full_search_kind_filter(selected as usize);
        submit_full_search(state);
        return 0;
    }
    if lparam == state.sort_combo as isize && notification == CBN_SELCHANGE as usize {
        let selected = unsafe { Win::SendMessageW(state.sort_combo, Win::CB_GETCURSEL, 0, 0) };
        state.sort = full_search_sort(selected as usize);
        refresh_full_search_results(state);
        request_full_search_created_metadata(state);
        return 0;
    }
    if lparam == state.view_combo as isize && notification == CBN_SELCHANGE as usize {
        let selected = unsafe { Win::SendMessageW(state.view_combo, Win::CB_GETCURSEL, 0, 0) };
        unsafe { set_full_search_view(state, full_search_view(selected as usize)) };
        return 0;
    }
    if lparam == state.time_combo as isize && notification == CBN_SELCHANGE as usize {
        let selected = unsafe { Win::SendMessageW(state.time_combo, Win::CB_GETCURSEL, 0, 0) };
        state.time_filter = full_search_time_range(selected as usize);
        unsafe { sync_full_search_custom_dates(state) };
        unsafe { layout_full_search(state.hwnd as *mut FullSearchState) };
        submit_full_search(state);
        return 0;
    }
    if lparam == state.size_combo as isize && notification == CBN_SELCHANGE as usize {
        let selected = unsafe { Win::SendMessageW(state.size_combo, Win::CB_GETCURSEL, 0, 0) };
        state.size_filter = full_search_size_range(selected as usize);
        submit_full_search(state);
        return 0;
    }
    if lparam == state.source_combo as isize && notification == CBN_SELCHANGE as usize {
        let selected = unsafe { Win::SendMessageW(state.source_combo, Win::CB_GETCURSEL, 0, 0) };
        state.source_filter = full_search_source_filter(selected as usize, &state.source_roots);
        unsafe { sync_full_search_scope_combo(state) };
        submit_full_search(state);
        return 0;
    }
    if lparam == state.extension_edit as isize && notification == EN_CHANGE as usize {
        state.extension_filter = bounded_saved_search_text(
            unsafe { read_edit_text(state.extension_edit) },
            FULL_SEARCH_EXTENSION_INPUT_MAX_CHARS,
        );
        submit_full_search(state);
        return 0;
    }
    if lparam == state.relation_combo as isize && notification == CBN_SELCHANGE as usize {
        let selected = unsafe { Win::SendMessageW(state.relation_combo, Win::CB_GETCURSEL, 0, 0) };
        state.relation_filter = full_search_relation_range(selected as usize);
        submit_full_search(state);
        return 0;
    }
    if lparam == state.content_source_combo as isize && notification == CBN_SELCHANGE as usize {
        let selected =
            unsafe { Win::SendMessageW(state.content_source_combo, Win::CB_GETCURSEL, 0, 0) };
        state.content_source_filter = full_search_content_source(selected as usize);
        submit_full_search(state);
        return 0;
    }
    if lparam == state.scope_combo as isize && notification == CBN_SELCHANGE as usize {
        let selected = unsafe { Win::SendMessageW(state.scope_combo, Win::CB_GETCURSEL, 0, 0) };
        unsafe { apply_full_search_scope(state, selected) };
        return 0;
    }
    if lparam == state.tab as isize && notification == TCN_SELCHANGE as usize {
        let selected = unsafe { Win::SendMessageW(state.tab, TCM_GETCURSEL, 0, 0) };
        if selected >= 0 {
            unsafe { switch_full_search_session(state, selected as usize) };
        }
        return 0;
    }
    if lparam == state.edit as isize && notification == EN_CHANGE as usize {
        state.query = bounded_full_search_query(unsafe { read_edit_text(state.edit) });
        state.selected = 0;
        state.smart_filter_query.clear();
        state.smart_filter_expr = None;
        state.path_prefix_filter = None;
        unsafe {
            KillTimer(state.hwnd, FULL_SEARCH_TIMER);
            SetTimer(
                state.hwnd,
                FULL_SEARCH_TIMER,
                u32::try_from(DEBOUNCE.as_millis()).unwrap_or(70),
                None,
            );
        }
        return 0;
    }
    if lparam == state.list as isize {
        match notification {
            value if value == LBN_SELCHANGE as WPARAM => {
                let selected = unsafe { Win::SendMessageW(state.list, LB_GETCURSEL, 0, 0) };
                if selected >= 0 {
                    select_full_search_object(state, selected as usize);
                }
            }
            value if value == LBN_DBLCLK as WPARAM => {
                let selected = unsafe { Win::SendMessageW(state.list, LB_GETCURSEL, 0, 0) };
                if selected >= 0 {
                    select_full_search_object(state, selected as usize);
                    return open_full_search_selection(state, ShellAction::Open);
                }
            }
            _ => {}
        }
        return 0;
    }
    if lparam == state.timeline_list as isize {
        let selected = unsafe { Win::SendMessageW(state.timeline_list, LB_GETCURSEL, 0, 0) };
        let rows = unsafe { full_search_timeline_rows(&full_search_timeline_dates(state)) };
        if let Some(hit_index) = full_search_timeline_selected_result(&rows, selected) {
            match notification {
                value if value == LBN_SELCHANGE as WPARAM => {
                    select_full_search_object(state, hit_index);
                }
                value if value == LBN_DBLCLK as WPARAM => {
                    select_full_search_object(state, hit_index);
                    return open_full_search_selection(state, ShellAction::Open);
                }
                _ => {}
            }
        } else if notification == LBN_SELCHANGE as WPARAM {
            unsafe { sync_full_search_timeline_selection(state) };
        }
        return 0;
    }
    match command {
        1 => open_full_search_selection(state, ShellAction::Open),
        2 => unsafe {
            if !state.action_panel.is_null() {
                ShowWindow(state.action_panel, SW_HIDE);
            }
            ShowWindow(state.hwnd, SW_HIDE) as LRESULT
        },
        3 => move_full_search_selection(state, lparam as i32),
        4 => open_full_search_selection(state, ShellAction::Reveal),
        5 => {
            unsafe { show_full_search_action_menu(state) };
            0
        }
        6 => {
            let terminal = TerminalPreference::SystemDefault;
            open_full_search_selection(state, ShellAction::Terminal(terminal))
        }
        7 => {
            unsafe { new_full_search_session(state) };
            0
        }
        8 => {
            unsafe { close_full_search_session(state) };
            0
        }
        9 => {
            save_current_full_search(state);
            0
        }
        10 => {
            unsafe { show_full_search_saved_menu(state) };
            0
        }
        11 => {
            unsafe { show_action_panel(state) };
            0
        }
        value if value == FULL_SEARCH_INSPECTOR_ID => {
            unsafe { show_inspector(state) };
            0
        }
        12 => {
            unsafe { navigate_full_search_history(state, -1) };
            0
        }
        13 => {
            unsafe { navigate_full_search_history(state, 1) };
            0
        }
        14 => {
            unsafe { toggle_pinned_full_search(state) };
            0
        }
        15 => {
            unsafe { show_full_search_buffer_menu(state) };
            0
        }
        16 => {
            match toggle_selected_file_buffer(state) {
                Ok(count) => {
                    set_full_search_status(state, &format!("已更新 File Buffer：{count} 项"))
                }
                Err(message) => set_full_search_status(state, message),
            }
            0
        }
        17 => {
            if state.path_prefix_filter.is_some() {
                state.path_prefix_filter = None;
                unsafe { sync_full_search_scope_combo(state) };
                submit_full_search(state);
            } else {
                set_full_search_status(state, "没有路径筛选");
            }
            0
        }
        18 => {
            unsafe { pin_current_full_search_scope(state) };
            0
        }
        _ => 0,
    }
}

fn move_full_search_selection(state: &mut FullSearchState, delta: i32) -> LRESULT {
    if state.hits.is_empty() {
        return 0;
    }
    let count = state.hits.len();
    let selected = full_search_selected_index(state.selected, delta, count);
    select_full_search_object(state, selected);
    unsafe {
        if state.view == FullSearchView::Details {
            if let Some(item) = full_search_details_selection_item(selected) {
                Win::SendMessageW(
                    state.details_list,
                    LVM_SETITEMSTATE,
                    1,
                    &item as *const LVITEMW as LPARAM,
                );
                Win::SendMessageW(state.details_list, LVM_ENSUREVISIBLE, selected, 0);
            }
        } else if state.view == FullSearchView::Gallery {
            if let Some(item) = full_search_details_selection_item(selected) {
                Win::SendMessageW(
                    state.gallery_list,
                    LVM_SETITEMSTATE,
                    1,
                    &item as *const LVITEMW as LPARAM,
                );
                Win::SendMessageW(state.gallery_list, LVM_ENSUREVISIBLE, selected, 0);
            }
        } else {
            set_full_search_list_selection(state, selected);
        }
        if state.view == FullSearchView::Timeline {
            sync_full_search_timeline_selection(state);
        }
    }
    0
}

fn full_search_details_selection_item(selected: usize) -> Option<LVITEMW> {
    let index = i32::try_from(selected).ok()?;
    Some(LVITEMW {
        mask: LVIF_STATE,
        iItem: index,
        state: LVIS_SELECTED | LVIS_FOCUSED,
        stateMask: LVIS_SELECTED | LVIS_FOCUSED,
        ..LVITEMW::default()
    })
}

fn full_search_timeline_timestamp_ms(
    index: usize,
    hit: &SearchHit,
    created_meta: &[Option<u64>],
    sort: FullSearchSort,
) -> Option<i64> {
    let timestamp = if sort == FullSearchSort::Created {
        created_meta.get(index).copied().flatten()
    } else {
        hit.indexed_mtime_ms
    };
    timestamp.and_then(|value| i64::try_from(value).ok())
}

unsafe fn full_search_timeline_dates(state: &FullSearchState) -> Vec<Option<CivilDate>> {
    state
        .hits
        .iter()
        .enumerate()
        .map(|(index, hit)| {
            full_search_timeline_timestamp_ms(index, hit, &state.created_meta, state.sort)
                .and_then(|timestamp| unsafe { full_search_timeline_local_date(timestamp) })
        })
        .collect()
}

unsafe fn full_search_timeline_local_date(timestamp_ms: i64) -> Option<CivilDate> {
    const FILETIME_TICKS_PER_MS: i64 = 10_000;
    const UNIX_EPOCH_FILETIME_TICKS: i64 = 11_644_473_600_000_000;
    let ticks = timestamp_ms
        .checked_mul(FILETIME_TICKS_PER_MS)?
        .checked_add(UNIX_EPOCH_FILETIME_TICKS)?;
    let file_time = FILETIME {
        dwLowDateTime: (ticks & 0xFFFF_FFFF) as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    if FileTimeToSystemTime(&file_time, &mut utc) == 0
        || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
    {
        return None;
    }
    Some(CivilDate {
        year: i64::from(local.wYear),
        month: u32::from(local.wMonth),
        day: u32::from(local.wDay),
    })
}

fn full_search_timeline_rows(dates: &[Option<CivilDate>]) -> Vec<FullSearchTimelineRow> {
    let mut rows = Vec::with_capacity(dates.len().saturating_add(1));
    let mut previous = Option::<Option<CivilDate>>::None;
    for (index, date) in dates.iter().enumerate() {
        if previous != Some(*date) {
            rows.push(FullSearchTimelineRow::Header { date: *date });
        }
        rows.push(FullSearchTimelineRow::Result(index));
        previous = Some(*date);
    }
    rows
}

fn full_search_timeline_header_label(date: Option<CivilDate>) -> String {
    date.map_or_else(|| "未知时间".to_owned(), format_civil_date)
}

fn full_search_timeline_selected_result(
    rows: &[FullSearchTimelineRow],
    selected: isize,
) -> Option<usize> {
    usize::try_from(selected)
        .ok()
        .and_then(|index| rows.get(index))
        .and_then(|row| match row {
            FullSearchTimelineRow::Result(hit_index) => Some(*hit_index),
            FullSearchTimelineRow::Header { .. } => None,
        })
}

fn full_search_timeline_result_row(
    rows: &[FullSearchTimelineRow],
    selected: usize,
) -> Option<usize> {
    rows.iter()
        .position(|row| matches!(row, FullSearchTimelineRow::Result(index) if *index == selected))
}

unsafe fn sync_full_search_timeline_selection(state: &mut FullSearchState) {
    let rows = full_search_timeline_rows(&full_search_timeline_dates(state));
    if let Some(row) = full_search_timeline_result_row(&rows, state.selected) {
        Win::SendMessageW(state.timeline_list, LB_SETCURSEL, row, 0);
        Win::SendMessageW(
            state.timeline_list,
            LB_SETTOPINDEX,
            row.saturating_sub(4),
            0,
        );
    } else {
        Win::SendMessageW(state.timeline_list, LB_SETCURSEL, usize::MAX, 0);
    }
}

unsafe fn sync_full_search_result_selection(state: &mut FullSearchState) {
    match state.view {
        FullSearchView::Details => {
            if let Some(item) = full_search_details_selection_item(state.selected) {
                Win::SendMessageW(
                    state.details_list,
                    LVM_SETITEMSTATE,
                    1,
                    &item as *const LVITEMW as LPARAM,
                );
                Win::SendMessageW(state.details_list, LVM_ENSUREVISIBLE, state.selected, 0);
            }
        }
        FullSearchView::Gallery => {
            if let Some(item) = full_search_details_selection_item(state.selected) {
                Win::SendMessageW(
                    state.gallery_list,
                    LVM_SETITEMSTATE,
                    1,
                    &item as *const LVITEMW as LPARAM,
                );
                Win::SendMessageW(state.gallery_list, LVM_ENSUREVISIBLE, state.selected, 0);
            }
        }
        FullSearchView::Timeline => sync_full_search_timeline_selection(state),
        FullSearchView::List => {}
    }
}

unsafe fn full_search_date_from_picker(control: HWND) -> Option<CivilDate> {
    let mut time = SYSTEMTIME::default();
    let result = Win::SendMessageW(
        control,
        DTM_GETSYSTEMTIME,
        0,
        &mut time as *mut SYSTEMTIME as LPARAM,
    );
    if result != GDT_VALID as LRESULT {
        return None;
    }
    Some(CivilDate {
        year: i64::from(time.wYear),
        month: u32::from(time.wMonth),
        day: u32::from(time.wDay),
    })
}

unsafe fn handle_full_search_notify(state: &mut FullSearchState, lparam: LPARAM) -> LRESULT {
    let change = lparam as *const NMDATETIMECHANGE;
    if change.is_null() {
        return 0;
    }
    let code = unsafe { (*change).nmhdr.code };
    let control = unsafe { (*change).nmhdr.hwndFrom };
    if control == state.details_list || control == state.gallery_list {
        match code {
            value if value == LVN_ITEMCHANGED => {
                let changed = lparam as *const NMLISTVIEW;
                if !changed.is_null() {
                    let item = unsafe { *changed };
                    if item.uChanged & LVIS_SELECTED != 0
                        && item.uNewState & LVIS_SELECTED != 0
                        && let Ok(selected) = usize::try_from(item.iItem)
                        && selected < state.hits.len()
                    {
                        select_full_search_object(state, selected);
                    }
                }
                return 0;
            }
            value if value == LVN_KEYDOWN => {
                let keydown = lparam as *const NMLVKEYDOWN;
                if !keydown.is_null() && unsafe { (*keydown).wVKey } == VK_SPACE {
                    toggle_full_search_quicklook(state);
                    return 1;
                }
                return 0;
            }
            value if value == NM_DBLCLK || value == NM_RETURN => {
                let activated = lparam as *const NMITEMACTIVATE;
                if !activated.is_null() {
                    let index = unsafe { (*activated).iItem };
                    if index >= 0
                        && let Some(selected) = usize::try_from(index).ok()
                        && selected < state.hits.len()
                    {
                        select_full_search_object(state, selected);
                        return open_full_search_selection(state, ShellAction::Open);
                    }
                }
                return 0;
            }
            value if value == LVN_GETDISPINFOW => {
                let info = lparam as *mut NMLVDISPINFOW;
                if !info.is_null() {
                    let item = unsafe { &mut (*info).item };
                    if item.mask & LVIF_TEXT != 0
                        && let Some(selected) = usize::try_from(item.iItem).ok()
                        && let Some(hit) = state.hits.get(selected)
                    {
                        let cell = full_search_details_cell(hit, item.iSubItem.max(0) as usize);
                        unsafe {
                            copy_utf16_to_display_buffer(item.pszText, item.cchTextMax, &cell)
                        };
                    }
                }
                return 0;
            }
            _ => return 0,
        }
    }
    if code != DTN_DATETIMECHANGE {
        return 0;
    }
    if control == state.custom_start {
        if let Some(date) = unsafe { full_search_date_from_picker(control) } {
            state.custom_start_date = date;
            if state.custom_end_date < date {
                state.custom_end_date = date;
                unsafe { sync_full_search_custom_dates(state) };
            } else if let Some(start_time) = civil_date_to_system_time(date) {
                Win::SendMessageW(
                    state.custom_end,
                    DTM_SETRANGE,
                    GDTR_MIN as usize,
                    &start_time as *const SYSTEMTIME as LPARAM,
                );
            }
            submit_full_search(state);
        }
    } else if control == state.custom_end
        && let Some(date) = unsafe { full_search_date_from_picker(control) }
    {
        if date >= state.custom_start_date {
            state.custom_end_date = date;
            submit_full_search(state);
        } else {
            unsafe { sync_full_search_custom_dates(state) };
        }
    }
    0
}

fn full_search_selected_index(current: usize, delta: i32, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    if delta >= 0 {
        current.saturating_add(delta as usize).min(count - 1)
    } else {
        current.saturating_sub(usize::try_from(delta.unsigned_abs()).unwrap_or(usize::MAX))
    }
}

fn bounded_full_search_results(
    mut hits: Vec<SearchHit>,
    mut evidence: Vec<Option<MatchEvidence>>,
) -> (Vec<SearchHit>, Vec<Option<MatchEvidence>>) {
    evidence.truncate(hits.len());
    evidence.resize_with(hits.len(), || None);
    hits.truncate(TOP_K);
    evidence.truncate(TOP_K);
    (hits, evidence)
}

fn bounded_full_search_query(value: String) -> String {
    if value.len() <= FULL_SEARCH_QUERY_MAX_CHARS {
        value
    } else {
        value.chars().take(FULL_SEARCH_QUERY_MAX_CHARS).collect()
    }
}

fn full_search_status_text(hit_count: usize, terminal: bool) -> String {
    if hit_count == 0 {
        "没有匹配结果".to_owned()
    } else if terminal {
        format!("共 {hit_count} 条结果")
    } else {
        format!("已加载前 {hit_count} 条结果，还有更多结果")
    }
}

fn full_search_kind_filter(index: usize) -> Option<&'static str> {
    FULL_SEARCH_KIND_VALUES.get(index).copied().flatten()
}

fn full_search_sort(index: usize) -> FullSearchSort {
    match index {
        1 => FullSearchSort::Modified,
        2 => FullSearchSort::Created,
        3 => FullSearchSort::Name,
        4 => FullSearchSort::Size,
        _ => FullSearchSort::Relevance,
    }
}

fn sort_full_search_results(
    hits: &mut Vec<SearchHit>,
    evidence: &mut Vec<Option<MatchEvidence>>,
    created_meta: &mut Vec<Option<u64>>,
    relevance_order: &mut Vec<usize>,
    sort: FullSearchSort,
) {
    if hits.len() != evidence.len() {
        evidence.truncate(hits.len());
        evidence.resize_with(hits.len(), || None);
    }
    if relevance_order.len() != hits.len() {
        *relevance_order = (0..hits.len()).collect();
    }
    if created_meta.len() != hits.len() {
        created_meta.truncate(hits.len());
        created_meta.resize_with(hits.len(), || None);
    }
    let mut indexes = (0..hits.len()).collect::<Vec<_>>();
    indexes.sort_by(|&left_index, &right_index| {
        let left = &hits[left_index];
        let right = &hits[right_index];
        match sort {
            FullSearchSort::Relevance => right
                .score
                .partial_cmp(&left.score)
                .unwrap_or(std::cmp::Ordering::Equal),
            FullSearchSort::Modified => right
                .indexed_mtime_ms
                .unwrap_or(0)
                .cmp(&left.indexed_mtime_ms.unwrap_or(0)),
            FullSearchSort::Created => created_meta
                .get(right_index)
                .copied()
                .flatten()
                .cmp(&created_meta.get(left_index).copied().flatten())
                .then_with(|| relevance_order[left_index].cmp(&relevance_order[right_index])),
            FullSearchSort::Name => left.name.cmp(&right.name),
            FullSearchSort::Size => right
                .indexed_size
                .unwrap_or(0)
                .cmp(&left.indexed_size.unwrap_or(0)),
        }
    });
    let ordered_hits = indexes.iter().map(|&index| hits[index].clone()).collect();
    let ordered_evidence = indexes
        .iter()
        .map(|&index| evidence[index].clone())
        .collect();
    let ordered_created_meta = indexes.iter().map(|&index| created_meta[index]).collect();
    let ordered_relevance = indexes
        .iter()
        .map(|&index| relevance_order[index])
        .collect();
    *hits = ordered_hits;
    *evidence = ordered_evidence;
    *created_meta = ordered_created_meta;
    *relevance_order = ordered_relevance;
}

fn open_full_search_selection(state: &mut FullSearchState, action: ShellAction) -> LRESULT {
    let Some(hit) = state.hits.get(state.selected) else {
        return 0;
    };
    let path = PathBuf::from(&hit.path);
    if enqueue_shell_job(WorkerJob::FullSearchShell(action, path)).is_err() {
        set_full_search_status(state, "操作队列已满");
    }
    0
}

unsafe fn show_full_search_action_menu(state: &mut FullSearchState) {
    if state.hits.get(state.selected).is_none() {
        return;
    }
    let menu = Win::CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    unsafe {
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_OPEN,
            wide_utf16("打开文件").as_ptr(),
        );
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_REVEAL,
            wide_utf16("在文件管理器中显示").as_ptr(),
        );
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_NATIVE,
            wide_utf16("系统右键菜单").as_ptr(),
        );
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_TERMINAL,
            wide_utf16("在此处打开终端").as_ptr(),
        );
        Win::AppendMenuW(menu, Win::MF_SEPARATOR, 0, std::ptr::null());
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_BUFFER_TOGGLE,
            if let Some(hit) = state.hits.get(state.selected)
                && file_buffer_shared_contains(&state.buffer, hit)
            {
                wide_utf16("从 File Buffer 移除").as_ptr()
            } else {
                wide_utf16("加入 File Buffer").as_ptr()
            },
        );
    }
    let mut cursor = POINT { x: 0, y: 0 };
    unsafe { Win::GetCursorPos(&mut cursor) };
    unsafe { Win::SetForegroundWindow(state.hwnd) };
    let command = unsafe {
        Win::TrackPopupMenuEx(
            menu,
            Win::TPM_RETURNCMD | Win::TPM_RIGHTBUTTON,
            cursor.x,
            cursor.y,
            state.hwnd,
            std::ptr::null(),
        )
    };
    unsafe { Win::DestroyMenu(menu) };
    if command as usize == MENU_BUFFER_TOGGLE {
        match toggle_selected_file_buffer(state) {
            Ok(count) => {
                set_full_search_status(state, &format!("已更新 File Buffer：{count} 项"));
            }
            Err(message) => set_full_search_status(state, message),
        }
        return;
    }
    let action = match command as usize {
        MENU_OPEN => ShellAction::Open,
        MENU_REVEAL => ShellAction::Reveal,
        MENU_NATIVE => ShellAction::NativeMenu,
        MENU_TERMINAL => terminal_shell_action(state.terminal, &state.terminal_command),
        _ => return,
    };
    if let Some(hit) = state.hits.get(state.selected) {
        let path = PathBuf::from(&hit.path);
        if enqueue_shell_job(WorkerJob::FullSearchShell(action, path)).is_err() {
            set_full_search_status(state, "操作队列已满");
        }
    }
}

fn save_current_full_search(state: &mut FullSearchState) {
    if state.query.trim().is_empty() {
        set_full_search_status(state, "没有可保存的搜索条件");
        return;
    }
    let name = saved_search_name_from_query(&state.query);
    let saved = SavedSearch {
        name: name.clone(),
        query: state.query.clone(),
        kind_filter: full_search_kind_key(state.kind_filter),
        time_filter: state.time_filter.key().to_owned(),
        size_filter: state.size_filter.key().to_owned(),
        source_filter: state.source_filter,
        extension_filter: full_search_extension_key(&state.extension_filter),
        relation_filter: state.relation_filter.key().to_owned(),
        content_source_filter: state.content_source_filter.key().to_owned(),
        custom_start_date: format_civil_date(state.custom_start_date),
        custom_end_date: format_civil_date(state.custom_end_date),
        sort: state.sort,
    };
    state.saved_searches.retain(|item| item.name != name);
    if state.saved_searches.len() >= FULL_SEARCH_SAVED_MAX {
        set_full_search_status(
            state,
            &format!("最多保留 {FULL_SEARCH_SAVED_MAX} 个保存搜索"),
        );
        return;
    }
    state.saved_searches.push(saved);
    match save_saved_searches(&state.saved_searches_path, &state.saved_searches) {
        Ok(()) => set_full_search_status(state, &format!("已保存搜索：{name}")),
        Err(message) => {
            state.saved_searches.pop();
            set_full_search_status(state, message);
        }
    }
}

unsafe fn load_saved_full_search(state: &mut FullSearchState, index: usize) {
    let Some(saved) = state.saved_searches.get(index).cloned() else {
        return;
    };
    if state.sessions.len() >= FULL_SEARCH_MAX_SESSIONS {
        set_full_search_status(
            state,
            &format!("最多保留 {FULL_SEARCH_MAX_SESSIONS} 个搜索会话"),
        );
        return;
    }
    let current = full_search_session_from_state(state);
    if let Some(session) = state.sessions.get_mut(state.active_session) {
        *session = current;
    }
    state.sessions.push(empty_full_search_session());
    state.active_session = state.sessions.len() - 1;
    state.query = saved.query.clone();
    state.submitted_query.clear();
    state.generation = 0;
    state.active_generation = 0;
    state.hits.clear();
    state.evidence.clear();
    state.relevance_order.clear();
    state.selected = 0;
    state.status_text.clear();
    state.kind_filter = full_search_kind_from_key(&saved.kind_filter);
    state.time_filter =
        FullSearchTimeRange::parse(&saved.time_filter).unwrap_or(FullSearchTimeRange::All);
    state.size_filter =
        FullSearchSizeRange::parse(&saved.size_filter).unwrap_or(FullSearchSizeRange::All);
    state.source_filter = saved.source_filter.filter(|source_filter| {
        state
            .source_roots
            .iter()
            .any(|(root_id, _)| u64::try_from(*root_id).ok() == Some(*source_filter))
    });
    state.extension_filter = saved.extension_filter.clone();
    state.relation_filter = FullSearchRelationFilter::parse(&saved.relation_filter)
        .unwrap_or(FullSearchRelationFilter::All);
    let (default_start, default_end) = default_custom_date_range();
    state.custom_start_date = parse_civil_date(&saved.custom_start_date).unwrap_or(default_start);
    state.custom_end_date = parse_civil_date(&saved.custom_end_date).unwrap_or(default_end);
    state.content_source_filter = FullSearchContentSource::parse(&saved.content_source_filter)
        .unwrap_or(FullSearchContentSource::All);
    state.sort = saved.sort;
    let text = wide_utf16(&state.query);
    Win::SetWindowTextW(state.edit, text.as_ptr());
    Win::KillTimer(state.hwnd, FULL_SEARCH_TIMER);
    state.selected = 0;
    Win::SendMessageW(
        state.kind_combo,
        Win::CB_SETCURSEL,
        full_search_kind_filter_index(state.kind_filter),
        0,
    );
    Win::SendMessageW(
        state.sort_combo,
        Win::CB_SETCURSEL,
        full_search_sort_index(state.sort),
        0,
    );
    Win::SendMessageW(
        state.time_combo,
        Win::CB_SETCURSEL,
        full_search_time_index(state.time_filter),
        0,
    );
    Win::SendMessageW(
        state.size_combo,
        Win::CB_SETCURSEL,
        full_search_size_index(state.size_filter),
        0,
    );
    Win::SendMessageW(
        state.source_combo,
        Win::CB_SETCURSEL,
        full_search_source_index(&state.source_roots, state.source_filter),
        0,
    );
    let extension_text = wide_utf16(&state.extension_filter);
    Win::SetWindowTextW(state.extension_edit, extension_text.as_ptr());
    Win::SendMessageW(
        state.relation_combo,
        Win::CB_SETCURSEL,
        full_search_relation_index(state.relation_filter),
        0,
    );
    Win::SendMessageW(
        state.content_source_combo,
        Win::CB_SETCURSEL,
        full_search_content_source_index(state.content_source_filter),
        0,
    );
    unsafe { sync_full_search_custom_dates(state) };
    layout_full_search_state(state);
    submit_full_search(state);
}

unsafe fn sync_full_search_custom_dates(state: &mut FullSearchState) {
    let visible = state.time_filter == FullSearchTimeRange::Custom;
    for control in [
        state.custom_start_label,
        state.custom_start,
        state.custom_end_label,
        state.custom_end,
    ] {
        Win::ShowWindow(control, if visible { SW_SHOW } else { SW_HIDE });
    }
    if let Some(start_time) = civil_date_to_system_time(state.custom_start_date) {
        Win::SendMessageW(
            state.custom_start,
            DTM_SETSYSTEMTIME,
            GDT_VALID as usize,
            &start_time as *const SYSTEMTIME as LPARAM,
        );
    }
    if let Some(end_time) = civil_date_to_system_time(state.custom_end_date) {
        Win::SendMessageW(
            state.custom_end,
            DTM_SETSYSTEMTIME,
            GDT_VALID as usize,
            &end_time as *const SYSTEMTIME as LPARAM,
        );
    }
    if let Some(start_time) = civil_date_to_system_time(state.custom_start_date) {
        Win::SendMessageW(
            state.custom_end,
            DTM_SETRANGE,
            GDTR_MIN as usize,
            &start_time as *const SYSTEMTIME as LPARAM,
        );
    }
}

unsafe fn show_full_search_saved_menu(state: &mut FullSearchState) {
    let menu = Win::CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    unsafe {
        Win::AppendMenuW(
            menu,
            Win::MF_STRING,
            MENU_SAVE_SEARCH,
            wide_utf16("保存当前搜索").as_ptr(),
        );
        if state.saved_searches.is_empty() {
            Win::AppendMenuW(menu, Win::MF_GRAYED, 0, wide_utf16("暂无保存搜索").as_ptr());
        } else {
            Win::AppendMenuW(menu, Win::MF_SEPARATOR, 0, std::ptr::null());
            for (index, saved) in state.saved_searches.iter().enumerate() {
                Win::AppendMenuW(
                    menu,
                    Win::MF_STRING,
                    MENU_LOAD_SEARCH_FIRST + index,
                    wide_utf16(&saved.name).as_ptr(),
                );
            }
        }
    }
    let mut cursor = POINT { x: 0, y: 0 };
    unsafe { Win::GetCursorPos(&mut cursor) };
    unsafe { Win::SetForegroundWindow(state.hwnd) };
    let command = unsafe {
        Win::TrackPopupMenuEx(
            menu,
            Win::TPM_RETURNCMD | Win::TPM_RIGHTBUTTON,
            cursor.x,
            cursor.y,
            state.hwnd,
            std::ptr::null(),
        )
    };
    unsafe { Win::DestroyMenu(menu) };
    if command as usize == MENU_SAVE_SEARCH {
        save_current_full_search(state);
    } else if command >= MENU_LOAD_SEARCH_FIRST as i32
        && command < (MENU_LOAD_SEARCH_FIRST + FULL_SEARCH_SAVED_MAX) as i32
    {
        let index = (command - MENU_LOAD_SEARCH_FIRST as i32) as usize;
        unsafe { load_saved_full_search(state, index) };
    }
}

fn request_full_search_created_metadata(state: &mut FullSearchState) {
    if state.hits.is_empty()
        || state.created_meta.len() == state.hits.len()
        || state.generation == 0
    {
        return;
    }
    let paths = state
        .hits
        .iter()
        .take(TOP_K)
        .map(|hit| PathBuf::from(hit.path.as_str()))
        .collect();
    if state
        .metadata_tx
        .try_send(WorkerJob::FullSearchCreatedMetadata {
            generation: state.generation,
            paths,
        })
        .is_err()
    {
        state.created_meta.resize_with(state.hits.len(), || None);
    }
}

unsafe fn reset_full_search_gallery_previews(state: &mut FullSearchState) {
    state.gallery_preview_cache.iter_mut().for_each(|slot| {
        *slot = None;
    });
    state.gallery_preview_requested.iter_mut().for_each(|slot| {
        *slot = None;
    });
    if state.gallery_images != 0 {
        ImageList_SetImageCount(state.gallery_images, 0);
        ImageList_SetImageCount(state.gallery_images, TOP_K as u32);
    }
}

unsafe fn sync_full_search_gallery_item_images(state: &mut FullSearchState) {
    for (index, _) in state.hits.iter().enumerate() {
        let Ok(index_i32) = i32::try_from(index) else {
            break;
        };
        let item = LVITEMW {
            mask: LVIF_IMAGE,
            iItem: index_i32,
            iImage: index_i32,
            ..LVITEMW::default()
        };
        Win::SendMessageW(
            state.gallery_list,
            LVM_SETITEM,
            0,
            &item as *const LVITEMW as LPARAM,
        );
    }
}

unsafe fn request_full_search_gallery_previews(state: &mut FullSearchState) {
    if state.hits.is_empty() || state.gallery_images == 0 {
        return;
    }
    let first = Win::SendMessageW(state.gallery_list, LVM_GETTOPINDEX, 0, 0).max(0) as usize;
    let page = Win::SendMessageW(state.gallery_list, LVM_GETCOUNTPERPAGE, 0, 0).max(1) as usize;
    let end = state
        .hits
        .len()
        .min(first.saturating_add(page.saturating_mul(3)));
    for index in first.min(state.hits.len())..end {
        let Some(hit) = state.hits.get(index) else {
            break;
        };
        let object_id = hit.object_id;
        if !is_gallery_photo_ext(Path::new(&hit.path))
            || state.gallery_preview_requested.get(index) == Some(&Some(object_id))
        {
            continue;
        }
        if let Some(slot) = state.gallery_preview_requested.get_mut(index) {
            *slot = Some(object_id);
        }
        let _ = state
            .metadata_tx
            .try_send(WorkerJob::FullSearchGalleryPreview {
                generation: state.generation,
                object_id,
                path: hit.path.clone(),
            });
    }
}

unsafe fn install_full_search_gallery_preview(
    state: &mut FullSearchState,
    object_id: u64,
    bitmap: HBITMAP,
) -> bool {
    let Some(index) = state.hits.iter().position(|hit| hit.object_id == object_id) else {
        return false;
    };
    let Ok(image_index) = i32::try_from(index) else {
        return false;
    };
    let installed = ImageList_Replace(
        state.gallery_images,
        image_index,
        bitmap,
        std::ptr::null_mut(),
    ) != 0;
    unsafe { DeleteObject(bitmap) };
    if !installed {
        return false;
    }
    if let Some(slot) = state.gallery_preview_cache.get_mut(index) {
        *slot = Some(object_id);
    }
    let item = LVITEMW {
        mask: LVIF_IMAGE,
        iItem: image_index,
        iImage: image_index,
        ..LVITEMW::default()
    };
    Win::SendMessageW(
        state.gallery_list,
        LVM_SETITEM,
        0,
        &item as *const LVITEMW as LPARAM,
    );
    true
}

fn submit_full_search(state: &mut FullSearchState) {
    if state.query.is_empty() {
        clear_full_search_results(state);
        return;
    }
    state.generation = state.generation.wrapping_add(1);
    state.submitted_query = state.query.clone();
    state.selected = 0;
    state.created_meta.clear();
    if !state.action_panel.is_null() {
        unsafe { ShowWindow(state.action_panel, SW_HIDE) };
    }
    if !state.quicklook.is_null() {
        unsafe { ShowWindow(state.quicklook, SW_HIDE) };
    }
    if !state.inspector.is_null() {
        unsafe { hide_inspector(state) };
    }
    unsafe { KillTimer(state.hwnd, INSPECTOR_PREVIEW_TIMER) };
    unsafe { rebuild_full_search_tabs(state) };
    let Some(mut filters) = full_search_filters(
        state.kind_filter,
        state.time_filter,
        state.size_filter,
        state.source_filter,
        &full_search_extension_filters(&state.extension_filter),
        state.relation_filter,
        state.content_source_filter,
        state.custom_start_date,
        state.custom_end_date,
    ) else {
        set_full_search_status(state, "无法计算筛选条件");
        return;
    };
    if let Some(prefix) = state.path_prefix_filter.as_ref() {
        filters.push(SearchFilter::PathPrefix(prefix.clone()));
    }
    set_full_search_status(state, "正在搜索…");
    let filter_expr = if state.smart_filter_query == state.query {
        state.smart_filter_expr.clone()
    } else {
        None
    };
    if state
        .tx
        .try_send(WorkerJob::FullSearchSearch {
            query: state.query.clone(),
            generation: state.generation,
            filters,
            filter_expr,
            options: SearchOptions::default(),
        })
        .is_err()
    {
        set_full_search_status(state, "搜索请求队列已满");
    }
}

fn clear_full_search_results(state: &mut FullSearchState) {
    state.hits.clear();
    state.evidence.clear();
    state.created_meta.clear();
    state.submitted_query.clear();
    state.generation = state.generation.wrapping_add(1);
    state.active_generation = 0;
    state.selected = 0;
    state.relevance_order.clear();
    if !state.action_panel.is_null() {
        unsafe { ShowWindow(state.action_panel, SW_HIDE) };
    }
    if !state.inspector.is_null() {
        unsafe { hide_inspector(state) };
    }
    unsafe { KillTimer(state.hwnd, INSPECTOR_PREVIEW_TIMER) };
    unsafe {
        Win::SendMessageW(state.list, LB_RESETCONTENT, 0, 0);
        Win::SendMessageW(state.details_list, LVM_SETITEMCOUNT, 0, 0);
        Win::SendMessageW(state.timeline_list, LB_RESETCONTENT, 0, 0);
        Win::SendMessageW(state.status, Win::WM_SETTEXT, 0, 0);
    }
    state.status_text.clear();
}

fn set_full_search_status(state: &mut FullSearchState, text: &str) {
    state.status_text = text.to_owned();
    let status = full_search_status_with_buffer(
        state.buffer.lock().map(|buffer| buffer.len()).unwrap_or(0),
        text,
        state.path_prefix_filter.as_deref(),
    );
    let text = wide_utf16(&status);
    unsafe { Win::SetWindowTextW(state.status, text.as_ptr()) };
    unsafe { update_full_search_buffer_button(state) };
}

fn refresh_full_search_results(state: &mut FullSearchState) {
    sort_full_search_results(
        &mut state.hits,
        &mut state.evidence,
        &mut state.created_meta,
        &mut state.relevance_order,
        state.sort,
    );
    state.selected = state.selected.min(state.hits.len().saturating_sub(1));
    let rows: Vec<String> = state
        .hits
        .iter()
        .enumerate()
        .map(|(index, hit)| {
            full_search_row_label(
                hit,
                state.evidence.get(index).and_then(|item| item.as_ref()),
            )
        })
        .collect();
    unsafe {
        Win::SendMessageW(state.list, Win::WM_SETREDRAW, 0, 0);
        Win::SendMessageW(state.list, LB_RESETCONTENT, 0, 0);
        for row in &rows {
            let text = wide_utf16(row);
            Win::SendMessageW(state.list, LB_ADDSTRING, 0, text.as_ptr() as LPARAM);
        }
        Win::SendMessageW(state.list, Win::WM_SETREDRAW, 1, 0);
        InvalidateRect(state.list, std::ptr::null(), 1);
        set_full_search_list_selection(state, state.selected);
        if state.view == FullSearchView::Details {
            Win::SendMessageW(
                state.details_list,
                LVM_SETITEMCOUNT,
                state.hits.len(),
                LVSICF_NOINVALIDATEALL as LPARAM,
            );
            if let Some(item) = full_search_details_selection_item(state.selected) {
                Win::SendMessageW(
                    state.details_list,
                    LVM_SETITEMSTATE,
                    1,
                    &item as *const LVITEMW as LPARAM,
                );
                Win::SendMessageW(state.details_list, LVM_ENSUREVISIBLE, state.selected, 0);
            }
        }
        if state.view == FullSearchView::Gallery {
            Win::SendMessageW(
                state.gallery_list,
                LVM_SETITEMCOUNT,
                state.hits.len(),
                LVSICF_NOINVALIDATEALL as LPARAM,
            );
            if let Some(item) = full_search_details_selection_item(state.selected) {
                Win::SendMessageW(
                    state.gallery_list,
                    LVM_SETITEMSTATE,
                    1,
                    &item as *const LVITEMW as LPARAM,
                );
                Win::SendMessageW(state.gallery_list, LVM_ENSUREVISIBLE, state.selected, 0);
            }
            sync_full_search_gallery_item_images(state);
            request_full_search_gallery_previews(state);
        }
        if state.view == FullSearchView::Timeline {
            let dates = full_search_timeline_dates(state);
            let timeline_rows = full_search_timeline_rows(&dates);
            Win::SendMessageW(state.timeline_list, Win::WM_SETREDRAW, 0, 0);
            Win::SendMessageW(state.timeline_list, LB_RESETCONTENT, 0, 0);
            for row in &timeline_rows {
                let text = match row {
                    FullSearchTimelineRow::Header { date } => {
                        wide_utf16(&full_search_timeline_header_label(*date))
                    }
                    FullSearchTimelineRow::Result(index) => wide_utf16(&full_search_row_label(
                        &state.hits[*index],
                        state.evidence.get(*index).and_then(|item| item.as_ref()),
                    )),
                };
                Win::SendMessageW(
                    state.timeline_list,
                    LB_ADDSTRING,
                    0,
                    text.as_ptr() as LPARAM,
                );
            }
            Win::SendMessageW(state.timeline_list, Win::WM_SETREDRAW, 1, 0);
            InvalidateRect(state.timeline_list, std::ptr::null(), 1);
            sync_full_search_timeline_selection(state);
        }
    }
}

fn handle_full_search_outcome(state: &mut FullSearchState, outcome: SearchOutcome) {
    match outcome {
        SearchOutcome::Batch {
            generation,
            hits,
            evidence,
            terminal,
        } => {
            if generation != state.generation {
                return;
            }
            state.active_generation = generation;
            let (hits, evidence) = bounded_full_search_results(hits, evidence);
            state.hits = hits;
            state.evidence = evidence;
            state.created_meta = vec![None; state.hits.len()];
            state.relevance_order = (0..state.hits.len()).collect();
            restore_full_search_selection(state);
            unsafe { reset_full_search_gallery_previews(state) };
            refresh_full_search_results(state);
            request_full_search_created_metadata(state);
            unsafe {
                set_full_search_list_selection(state, state.selected);
                sync_full_search_result_selection(state);
            }
            let status = full_search_status_text(state.hits.len(), terminal);
            set_full_search_status(state, &status);
            if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                smoke_merge(
                    &path,
                    "full_search_hit_count",
                    serde_json::Value::from(state.hits.len()),
                );
                smoke_merge(
                    &path,
                    "full_search_hit_name",
                    serde_json::Value::from(state.hits.first().map(|hit| hit.name.as_str())),
                );
                smoke_merge(
                    &path,
                    "full_search_hit_path",
                    serde_json::Value::from(state.hits.first().map(|hit| hit.path.as_str())),
                );
            }
            if terminal {
                commit_full_search_history(state);
                unsafe { update_full_search_history_buttons(state) };
            }
        }
        SearchOutcome::Error {
            generation,
            message,
        } => {
            if generation == state.generation {
                set_full_search_status(state, &message);
            }
        }
        SearchOutcome::Context {
            generation,
            kind,
            center_object_id,
            center_path,
            center_name,
            hits,
        } => {
            if generation != state.generation {
                return;
            }
            let inspector_ptr =
                unsafe { GetWindowLongPtrW(state.inspector, GWLP_USERDATA) as *mut InspectorState };
            if inspector_ptr.is_null() || unsafe { IsWindowVisible(state.inspector) } == 0 {
                return;
            }
            let applied = unsafe {
                update_inspector_context(
                    inspector_ptr,
                    generation,
                    kind,
                    center_object_id,
                    &center_path,
                    &hits,
                )
            };
            if applied {
                if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                    smoke_merge(
                        &path,
                        "context_kind",
                        serde_json::Value::from(context_lens_kind_label(kind)),
                    );
                    smoke_merge(
                        &path,
                        "context_result_count",
                        serde_json::Value::from(hits.len()),
                    );
                    smoke_merge(&path, "context_applied", serde_json::Value::from(true));
                    smoke_merge(
                        &path,
                        "main_hit_count_after_context",
                        serde_json::Value::from(state.hits.len()),
                    );
                    smoke_merge(
                        &path,
                        "main_hit_name_after_context",
                        serde_json::Value::from(state.hits.first().map(|hit| hit.name.as_str())),
                    );
                    smoke_merge(
                        &path,
                        "inspector_context_row_count",
                        serde_json::Value::from(unsafe { (*inspector_ptr).context_rows.len() }),
                    );
                }
                let label = context_lens_kind_label(kind);
                let center = if center_name.is_empty() {
                    Path::new(&center_path)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or(center_path.as_str())
                } else {
                    center_name.as_str()
                };
                set_full_search_status(
                    state,
                    &format!(
                        "{label} · {} · {} 项",
                        bounded_inspector_row(center.to_owned()),
                        hits.len()
                    ),
                );
            }
        }
        SearchOutcome::GalleryPreview {
            generation,
            object_id,
            bitmap,
        } => {
            if generation != state.generation {
                unsafe { DeleteObject(bitmap) };
                return;
            }
            unsafe { install_full_search_gallery_preview(state, object_id, bitmap) };
        }
        SearchOutcome::InspectorPreview {
            generation,
            object_id,
            path,
            bitmap,
        } => {
            if unsafe { IsWindowVisible(state.inspector) } == 0 {
                if let Some(bitmap) = bitmap {
                    unsafe { DeleteObject(bitmap) };
                }
                return;
            }
            if !inspector_preview_is_current(
                generation,
                object_id,
                &path,
                state.generation,
                state.selected_object_id.unwrap_or(0),
                state
                    .hits
                    .get(state.selected)
                    .map(|hit| hit.path.as_str())
                    .unwrap_or_default(),
            ) {
                if let Some(bitmap) = bitmap {
                    unsafe { DeleteObject(bitmap) };
                }
                return;
            }
            let inspector_ptr =
                unsafe { GetWindowLongPtrW(state.inspector, GWLP_USERDATA) } as *mut InspectorState;
            if inspector_ptr.is_null() {
                if let Some(bitmap) = bitmap {
                    unsafe { DeleteObject(bitmap) };
                }
                return;
            }
            match bitmap {
                Some(bitmap) => unsafe { set_inspector_preview_bitmap(inspector_ptr, bitmap) },
                None => {
                    let inspector = unsafe { &mut *inspector_ptr };
                    inspector.preview_failed = true;
                    inspector.preview_request = None;
                    unsafe { layout_inspector(inspector_ptr) };
                }
            }
            unsafe { show_inspector_tab(inspector_ptr, (*inspector_ptr).active_tab) };
        }
        SearchOutcome::CreatedMetadata {
            generation,
            created_ms,
        } => {
            if generation != state.generation {
                return;
            }
            if created_ms.len() > state.hits.len() {
                return;
            }
            state.created_meta = created_ms;
            state.created_meta.resize_with(state.hits.len(), || None);
            if state.sort == FullSearchSort::Created {
                refresh_full_search_results(state);
                unsafe {
                    set_full_search_list_selection(state, state.selected);
                    sync_full_search_result_selection(state);
                }
            }
        }
        SearchOutcome::QuickLookPreview { .. } => {}
    }
}

fn full_search_row_label(hit: &SearchHit, evidence: Option<&MatchEvidence>) -> String {
    let mut label = hit.name.clone();
    if label.chars().count() > FULL_SEARCH_ROW_TEXT_MAX_CHARS {
        label = middle_ellipsis(&label, FULL_SEARCH_ROW_TEXT_MAX_CHARS);
    }
    if let Some(evidence) = evidence
        && !evidence.snippet.is_empty()
        && evidence.snippet != hit.name
    {
        let snippet = middle_ellipsis(&evidence.snippet, 160);
        label.push_str(" — ");
        label.push_str(&snippet);
    }
    let path = middle_ellipsis(&hit.path, 220);
    label.push_str(" · ");
    label.push_str(&path);
    if label.chars().count() > FULL_SEARCH_ROW_TEXT_MAX_CHARS {
        label = middle_ellipsis(&label, FULL_SEARCH_ROW_TEXT_MAX_CHARS);
    }
    label
}

unsafe fn show_full_search(state: &mut AppState) {
    if state.full_search.is_null() {
        reload_pinned_scope_candidates(state);
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        let channels = FullSearchWindowChannels {
            tx: state.tx.clone(),
            metadata_tx: state.metadata_tx.clone(),
            preview_tx: state.preview_tx.clone(),
        };
        let terminal_config = FullSearchTerminalConfig {
            terminal: state.terminal,
            terminal_command: state.terminal_command.clone(),
            appearance_mode: state.appearance_mode,
        };
        let resources = FullSearchWindowResources {
            saved_searches_path: state.full_search_saves_path.clone(),
            pinned_scopes_path: pinned_scopes_path(
                state
                    .full_search_saves_path
                    .parent()
                    .unwrap_or_else(|| Path::new(".")),
            ),
            pinned_sessions_path: state.full_search_sessions_path.clone(),
            file_buffer: state.file_buffer.clone(),
            file_buffer_path: state.file_buffer_path.clone(),
        };
        state.full_search = unsafe {
            create_full_search_window(
                module,
                channels,
                resources,
                state.source_roots.clone(),
                terminal_config,
            )
        };
        if !state.full_search.is_null() {
            let full_state = unsafe { GetWindowLongPtrW(state.full_search, GWLP_USERDATA) }
                as *mut FullSearchState;
            if !full_state.is_null() {
                let quick = &state.state;
                let full = unsafe { &mut *full_state };
                full.query = quick.query.clone();
                full.submitted_query = quick.submitted_query.clone();
                full.generation = quick.generation;
                full.active_generation = quick.active_generation;
                full.hits = quick.hits.clone();
                full.evidence = quick.evidence.clone();
                full.created_meta = vec![None; quick.hits.len()];
                full.selected = quick.selected.min(quick.hits.len().saturating_sub(1));
                full.selected_object_id = quick.hits.get(full.selected).map(|hit| hit.object_id);
                full.status_text = quick.status.clone();
                full.relevance_order = (0..quick.hits.len()).collect();
                let query_text = wide_utf16(&full.query);
                unsafe { Win::SetWindowTextW(full.edit, query_text.as_ptr()) };
                refresh_full_search_results(full);
                if full.hits.is_empty() {
                    set_full_search_status(full, "输入查询后开始 Full Search");
                }
                if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                    smoke_merge(
                        &path,
                        "full_search_hit_path",
                        serde_json::Value::from(full.hits.first().map(|hit| hit.path.as_str())),
                    );
                }
            }
        }
    }
    if state.full_search.is_null() {
        state.state.status = "Full Search 窗口创建失败".to_owned();
        unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
        return;
    }
    unsafe {
        center_full_search_window(state.full_search);
        ShowWindow(state.full_search, SW_SHOWNORMAL);
        SetForegroundWindow(state.full_search);
    }
}

unsafe fn center_full_search_window(hwnd: HWND) {
    let cursor = unsafe { cursor_position() };
    let monitor = unsafe { monitor_from_position(hwnd, cursor) };
    let Some(info) = (unsafe { monitor_work_area(monitor) }) else {
        return;
    };
    let mut window_rect = RECT::default();
    if unsafe { Win::GetWindowRect(hwnd, &mut window_rect) } == 0 {
        return;
    }
    let current_dpi = unsafe { GetDpiForWindow(hwnd) } as i32;
    let mut dpi_x = 0_u32;
    let mut dpi_y = 0_u32;
    let monitor_dpi_ok =
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } == 0;
    let target_dpi = monitor_dpi(dpi_x, dpi_y, monitor_dpi_ok)
        .unwrap_or(current_dpi.max(BASE_DPI))
        .max(BASE_DPI);
    let width = if current_dpi > 0 {
        (window_rect.right - window_rect.left) * BASE_DPI / current_dpi
    } else {
        FULL_SEARCH_WIDTH_DP
    };
    let height = if current_dpi > 0 {
        (window_rect.bottom - window_rect.top) * BASE_DPI / current_dpi
    } else {
        FULL_SEARCH_HEIGHT_DP
    };
    if target_dpi != current_dpi {
        let scaled_width = scaled(width, target_dpi);
        let scaled_height = scaled(height, target_dpi);
        let (left, top) = centered_origin(info.rcMonitor, scaled_width, scaled_height);
        let suggested = RECT {
            left,
            top,
            right: left + scaled_width,
            bottom: top + scaled_height,
        };
        let wparam = ((dpi_y & 0xFFFF) << 16) | (dpi_x & 0xFFFF);
        unsafe {
            Win::SendMessageW(
                hwnd,
                WM_DPICHANGED,
                wparam as usize,
                std::ptr::addr_of!(suggested) as LPARAM,
            );
        }
        return;
    }
    let (left, top) = centered_origin(
        info.rcMonitor,
        window_rect.right - window_rect.left,
        window_rect.bottom - window_rect.top,
    );
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            left,
            top,
            window_rect.right - window_rect.left,
            window_rect.bottom - window_rect.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

unsafe fn show_settings(state: &mut AppState) {
    if state.settings.is_null() {
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        state.settings = unsafe {
            create_settings_window(
                module,
                state.hwnd,
                state.tx.clone(),
                GuiSettings {
                    hotkey: state.hotkey,
                    duplicate_hover_ms: state.duplicate_hover_ms,
                    terminal: state.terminal,
                    terminal_command: state.terminal_command.clone(),
                    fuzzy: state.search_options.fuzzy,
                    semantic: state.search_options.semantic,
                    startup: state.startup,
                    language: state.language,
                    query_behavior: state.query_behavior,
                    default_open: state.default_open,
                    appearance: state.appearance_mode,
                    density: state.ui_density,
                    reduced_motion: state.reduced_motion,
                    native_file_context_menu: state.native_file_context_menu,
                    onboarding_completed: state.onboarding_completed,
                    ..default_gui_settings()
                }
                .with_search_defaults(state.default_scope, state.duplicate_badge)
                .with_query_history_defaults(
                    state.query_history_enabled,
                    state.query_history_retention_days,
                ),
                state.gui_settings_path.clone(),
                state.query_history_path.clone(),
                state.query_macro_path.clone(),
                state.query_macros.clone(),
            )
        };
    }
    if state.settings.is_null() {
        state.state.status = "设置窗口创建失败".to_owned();
        unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
        return;
    }
    unsafe {
        Win::SetWindowPos(
            state.settings,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            Win::SWP_NOMOVE | Win::SWP_NOSIZE | Win::SWP_NOZORDER | Win::SWP_SHOWWINDOW,
        );
        SetForegroundWindow(state.settings);
        PostMessageW(state.settings, APP_SETTINGS_REFRESH, 0, 0);
    }
    let _ = state.tx.try_send(WorkerJob::SettingsLoad);
}

fn known_folder(folder_id: &windows_sys::core::GUID) -> Option<PathBuf> {
    let mut pointer: windows_sys::core::PWSTR = std::ptr::null_mut();
    let result = unsafe { SHGetKnownFolderPath(folder_id, 0, std::ptr::null_mut(), &mut pointer) };
    if result != 0 || pointer.is_null() {
        return None;
    }
    let mut length = 0usize;
    unsafe {
        while length < 32768 && *pointer.add(length) != 0 {
            length += 1;
        }
    }
    if length >= 32768 {
        unsafe { CoTaskMemFree(pointer.cast()) };
        return None;
    }
    let value = OsString::from_wide(unsafe { std::slice::from_raw_parts(pointer, length) });
    unsafe { CoTaskMemFree(pointer.cast()) };
    Some(PathBuf::from(value))
}

fn default_welcome_roots() -> Vec<(usize, PathBuf)> {
    let folders = [
        (&FOLDERID_Documents, 0),
        (&FOLDERID_Desktop, 1),
        (&FOLDERID_Downloads, 2),
        (&FOLDERID_Pictures, 3),
        (&FOLDERID_Videos, 4),
    ];
    let mut roots: Vec<(usize, PathBuf)> = folders
        .into_iter()
        .filter_map(|(folder_id, index)| {
            known_folder(folder_id)
                .filter(|path| path.is_dir())
                .map(|path| (index, path))
        })
        .collect();
    roots.sort_by_key(|(index, _)| *index);
    roots
}

fn welcome_error_status(error: &str) -> String {
    format!("文件名搜索已可用\r\n{error}\r\n图片和视频理解稍后逐步完善")
}

fn show_welcome(state: &mut AppState) {
    if state.welcome_shown {
        return;
    }
    if state.welcome.is_null() {
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        state.welcome = unsafe { create_welcome_window(module, state.hwnd, state.tx.clone()) };
    }
    if state.welcome.is_null() {
        state.welcome_shown = true;
        state.state.status = "欢迎窗口创建失败".to_owned();
        toggle_main_window(state);
        return;
    }
    state.welcome_shown = true;
    unsafe {
        ShowWindow(state.welcome, SW_SHOWNORMAL);
        SetForegroundWindow(state.welcome);
    }
}

unsafe fn create_welcome_window(module: HMODULE, main: HWND, tx: SyncSender<WorkerJob>) -> HWND {
    let class_name = wide(WELCOME_CLASS);
    let class = WNDCLASSEXW {
        cbSize: u32::try_from(std::mem::size_of::<WNDCLASSEXW>()).unwrap_or(u32::MAX),
        style: Win::CS_HREDRAW | Win::CS_VREDRAW,
        lpfnWndProc: Some(welcome_window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: module,
        hIcon: std::ptr::null_mut(),
        hCursor: LoadCursorW(std::ptr::null_mut(), Win::IDC_ARROW),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: std::ptr::null_mut(),
    };
    if RegisterClassExW(&class) == 0 {
        return std::ptr::null_mut();
    }
    let dpi = BASE_DPI;
    let font = create_font(dpi, FONT_BODY_DP, false);
    let title_font = create_font(dpi, FONT_TITLE_DP, true);
    let background = CreateSolidBrush(COLOR_BACKGROUND);
    if font.is_null() || title_font.is_null() || background.is_null() {
        unsafe {
            DeleteObject(font);
            DeleteObject(title_font);
            DeleteObject(background);
        }
        return std::ptr::null_mut();
    }
    let paths = default_welcome_roots();
    let state = Box::new(WelcomeState {
        hwnd: std::ptr::null_mut(),
        main,
        tx,
        title: std::ptr::null_mut(),
        info: std::ptr::null_mut(),
        roots_label: std::ptr::null_mut(),
        roots_list: std::ptr::null_mut(),
        status: std::ptr::null_mut(),
        start: std::ptr::null_mut(),
        skip: std::ptr::null_mut(),
        paths,
        pending_adds: 0,
        last_error: None,
        font,
        title_font,
        background,
    });
    let state_ptr = Box::into_raw(state);
    let title = wide_utf16("欢迎使用 OmniRepere");
    let width = scaled(660, dpi);
    let height = scaled(580, dpi);
    let hwnd = CreateWindowExW(
        Win::WS_EX_APPWINDOW,
        class_name.as_ptr(),
        title.as_ptr(),
        Win::WS_OVERLAPPEDWINDOW,
        Win::CW_USEDEFAULT,
        Win::CW_USEDEFAULT,
        width,
        height,
        main,
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    if hwnd.is_null() {
        unsafe {
            DeleteObject((*state_ptr).font);
            DeleteObject((*state_ptr).title_font);
            DeleteObject((*state_ptr).background);
        }
        drop(Box::from_raw(state_ptr));
        return std::ptr::null_mut();
    }
    let dpi = unsafe { (GetDpiForWindow(hwnd) as i32).max(BASE_DPI) };
    let width = scaled(660, dpi);
    let height = scaled(580, dpi);
    center_welcome_window(hwnd, width, height);
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            width,
            height,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        DeleteObject((*state_ptr).font);
        DeleteObject((*state_ptr).title_font);
        (*state_ptr).font = create_font(dpi, FONT_BODY_DP, false);
        (*state_ptr).title_font = create_font(dpi, FONT_TITLE_DP, true);
    }
    let static_style = Win::WS_CHILD | Win::WS_VISIBLE | SS_LEFT;
    let list_style = Win::WS_CHILD
        | Win::WS_VISIBLE
        | Win::WS_TABSTOP
        | Win::WS_VSCROLL
        | LBS_NOINTEGRALHEIGHT as u32;
    let start_style =
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::BS_DEFPUSHBUTTON as u32;
    let skip_style = Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::BS_PUSHBUTTON as u32;
    unsafe {
        (*state_ptr).hwnd = hwnd;
        (*state_ptr).title = create_settings_control(
            module,
            hwnd,
            "STATIC",
            "欢迎",
            static_style,
            0,
            (*state_ptr).title_font,
        );
        (*state_ptr).info = create_settings_control(
            module,
            hwnd,
            "STATIC",
            "所有处理都在本机完成。文件名搜索立即可用；文档内容、图片和视频理解会后台逐步完善。",
            static_style,
            0,
            (*state_ptr).font,
        );
        (*state_ptr).roots_label = create_settings_control(
            module,
            hwnd,
            "STATIC",
            "选择搜索位置",
            static_style,
            0,
            (*state_ptr).font,
        );
        (*state_ptr).roots_list = create_settings_control(
            module,
            hwnd,
            "LISTBOX",
            "",
            list_style,
            WELCOME_ROOTS_LIST,
            (*state_ptr).font,
        );
        (*state_ptr).status = create_settings_control(
            module,
            hwnd,
            "STATIC",
            WELCOME_READY_STATUS,
            static_style,
            0,
            (*state_ptr).font,
        );
        (*state_ptr).start = create_settings_control(
            module,
            hwnd,
            "BUTTON",
            "开始搜索",
            start_style,
            WELCOME_START,
            (*state_ptr).font,
        );
        (*state_ptr).skip = create_settings_control(
            module,
            hwnd,
            "BUTTON",
            "跳过",
            skip_style,
            WELCOME_SKIP,
            (*state_ptr).font,
        );
        let roots = &(*state_ptr).paths;
        for (root_index, path) in roots.iter() {
            let label = format!(
                "{}\t{}",
                WELCOME_ROOT_LABELS
                    .get(*root_index)
                    .copied()
                    .unwrap_or("位置"),
                path.display()
            );
            Win::SendMessageW(
                (*state_ptr).roots_list,
                LB_ADDSTRING,
                0,
                wide_utf16(&label).as_ptr() as LPARAM,
            );
        }
        for index in 0..roots.len().min(WELCOME_ROOTS_MAX) {
            Win::SendMessageW((*state_ptr).roots_list, LB_SETSEL, 1, index as LPARAM);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        apply_rounded_corners(hwnd, width, height, dpi);
        layout_welcome(state_ptr);
    }
    hwnd
}

unsafe fn layout_welcome(state_ptr: *mut WelcomeState) {
    let state = unsafe { &mut *state_ptr };
    let dpi = unsafe { GetDpiForWindow(state.hwnd) as i32 }.max(BASE_DPI);
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(state.hwnd, &mut client) };
    let margin = scaled(28, dpi);
    let width = client.right - client.left;
    let content_width = width - margin * 2;
    let title_height = scaled(52, dpi);
    let info_height = scaled(84, dpi);
    let label_height = scaled(30, dpi);
    let list_height = scaled(210, dpi);
    let status_height = scaled(92, dpi);
    let button_height = scaled(46, dpi);
    let button_width = scaled(140, dpi);
    let mut top = margin;
    unsafe {
        move_settings_control(state.title, margin, top, content_width, title_height);
        top += title_height + scaled(12, dpi);
        move_settings_control(state.info, margin, top, content_width, info_height);
        top += info_height + scaled(16, dpi);
        move_settings_control(state.roots_label, margin, top, content_width, label_height);
        top += label_height + scaled(8, dpi);
        move_settings_control(state.roots_list, margin, top, content_width, list_height);
        top += list_height + scaled(12, dpi);
        move_settings_control(state.status, margin, top, content_width, status_height);
        let button_top = client.bottom - client.top - margin - button_height;
        move_settings_control(
            state.start,
            width - margin - button_width * 2 - scaled(12, dpi),
            button_top,
            button_width,
            button_height,
        );
        move_settings_control(
            state.skip,
            width - margin - button_width,
            button_top,
            button_width,
            button_height,
        );
    }
}

unsafe fn finish_welcome(state: &mut WelcomeState) {
    unsafe {
        ShowWindow(state.hwnd, SW_HIDE);
        PostMessageW(state.main, APP_WELCOME_FINISHED, 0, 0);
    }
}

unsafe fn start_welcome_roots(state: &mut WelcomeState) {
    if state.pending_adds != 0 {
        return;
    }
    let count = unsafe { Win::SendMessageW(state.roots_list, LB_GETSELCOUNT, 0, 0) };
    if count <= 0 {
        let text = wide_utf16("请至少选择一个搜索位置");
        unsafe { Win::SetWindowTextW(state.status, text.as_ptr()) };
        return;
    }
    let count = usize::try_from(count).unwrap_or(0).min(WELCOME_ROOTS_MAX);
    let mut indexes = [0_i32; WELCOME_ROOTS_MAX];
    let copied = unsafe {
        Win::SendMessageW(
            state.roots_list,
            LB_GETSELITEMS,
            count as WPARAM,
            indexes.as_mut_ptr() as LPARAM,
        )
    };
    let copied = usize::try_from(copied).unwrap_or(0).min(count);
    if copied == 0 {
        let text = wide_utf16("无法读取选中的搜索位置");
        unsafe { Win::SetWindowTextW(state.status, text.as_ptr()) };
        return;
    }
    let mut queued = 0usize;
    for &index in &indexes[..copied] {
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        let Some(path) = state.paths.get(index) else {
            continue;
        };
        let path = path.1.to_string_lossy().to_string();
        if state.tx.try_send(WorkerJob::SettingsAddRoot(path)).is_ok() {
            queued += 1;
        }
    }
    state.pending_adds = queued;
    if queued == 0 {
        let text = wide_utf16("请求队列已满，请稍后重试");
        unsafe { Win::SetWindowTextW(state.status, text.as_ptr()) };
        return;
    }
    unsafe {
        EnableWindow(state.start, 0);
    }
    let text = wide_utf16(WELCOME_READY_STATUS);
    unsafe { Win::SetWindowTextW(state.status, text.as_ptr()) };
}

unsafe extern "system" fn welcome_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == Win::WM_CREATE {
        return 0;
    }
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WelcomeState;
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let state = unsafe { &mut *state_ptr };
    match message {
        Win::WM_ERASEBKGND => {
            let hdc = wparam as HDC;
            if !hdc.is_null() {
                let mut rect = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                unsafe { GetClientRect(hwnd, &mut rect) };
                unsafe { FillRect(hdc, &rect, state.background) };
            }
            1
        }
        Win::WM_SIZE => {
            unsafe { layout_welcome(state_ptr) };
            0
        }
        Win::WM_DPICHANGED => {
            if lparam != 0 {
                let suggested = lparam as *const RECT;
                unsafe {
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        (*suggested).left,
                        (*suggested).top,
                        (*suggested).right - (*suggested).left,
                        (*suggested).bottom - (*suggested).top,
                        SWP_NOZORDER,
                    );
                }
            }
            let dpi = unsafe { GetDpiForWindow(hwnd) as i32 }.max(BASE_DPI);
            unsafe { DeleteObject(state.font) };
            unsafe { DeleteObject(state.title_font) };
            state.font = create_font(dpi, FONT_BODY_DP, false);
            state.title_font = create_font(dpi, FONT_TITLE_DP, true);
            for control in [
                state.title,
                state.info,
                state.roots_label,
                state.roots_list,
                state.status,
                state.start,
                state.skip,
            ] {
                unsafe { Win::SendMessageW(control, Win::WM_SETFONT, state.font as WPARAM, 1) };
            }
            unsafe {
                Win::SendMessageW(state.title, Win::WM_SETFONT, state.title_font as WPARAM, 1)
            };
            unsafe { layout_welcome(state_ptr) };
            0
        }
        Win::WM_CTLCOLORSTATIC => {
            let hdc = wparam as HDC;
            unsafe {
                SetBkMode(hdc, TRANSPARENT as i32);
                SetTextColor(hdc, COLOR_TEXT);
            }
            state.background as LRESULT
        }
        Win::WM_COMMAND => {
            let id = (wparam & 0xFFFF) as i32;
            if id == WELCOME_START {
                unsafe { start_welcome_roots(state) };
            } else if id == WELCOME_SKIP {
                unsafe { finish_welcome(state) };
            }
            0
        }
        APP_WELCOME_DATA => {
            let payload = lparam as *mut SettingsOutcome;
            if !payload.is_null() {
                let outcome = unsafe { Box::from_raw(payload) };
                if state.pending_adds > 0 {
                    state.pending_adds -= 1;
                }
                if let Some(error) = outcome.error
                    && state.last_error.is_none()
                {
                    let text = wide_utf16(&welcome_error_status(&error));
                    unsafe { Win::SetWindowTextW(state.status, text.as_ptr()) };
                    state.last_error = Some(error);
                }
                if state.pending_adds == 0 {
                    if let Some(error) = state.last_error.take() {
                        let text = wide_utf16(&welcome_error_status(&error));
                        unsafe { Win::SetWindowTextW(state.status, text.as_ptr()) };
                        unsafe {
                            EnableWindow(state.start, 1);
                            EnableWindow(state.skip, 1);
                        }
                    } else {
                        unsafe { finish_welcome(state) };
                    }
                }
            }
            0
        }
        Win::WM_CLOSE => {
            unsafe { finish_welcome(state) };
            0
        }
        Win::WM_DESTROY => {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            unsafe {
                DeleteObject(state.font);
                DeleteObject(state.title_font);
                DeleteObject(state.background);
            }
            let _ = unsafe { Box::from_raw(state_ptr) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}
unsafe fn create_aux_window(module: HMODULE, main: HWND, kind: AuxKind) -> HWND {
    let title = wide_utf16(kind.label());
    let probe = CreateWindowExW(
        0,
        wide(AUX_CLASS).as_ptr(),
        title.as_ptr(),
        Win::WS_POPUP,
        0,
        0,
        340,
        520,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        module,
        std::ptr::null_mut(),
    );
    let dpi = if probe.is_null() {
        BASE_DPI
    } else {
        let value = unsafe { GetDpiForWindow(probe) as i32 }.max(BASE_DPI);
        unsafe { DestroyWindow(probe) };
        value
    };
    let margin = scaled(12, dpi);
    let width = scaled(AUX_WIDTH_DP, dpi);
    let height = scaled(AUX_HEIGHT_DP, dpi);
    let hwnd = CreateWindowExW(
        0,
        wide(AUX_CLASS).as_ptr(),
        title.as_ptr(),
        Win::WS_POPUP | Win::WS_CAPTION | Win::WS_SYSMENU | Win::WS_THICKFRAME,
        0,
        0,
        width,
        height,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        module,
        std::ptr::null_mut(),
    );
    if hwnd.is_null() {
        return std::ptr::null_mut();
    }
    let font = create_font(dpi, FONT_BODY_DP, false);
    let list_class = wide_utf16("LISTBOX");
    let list = CreateWindowExW(
        0,
        list_class.as_ptr(),
        wide_utf16("").as_ptr(),
        Win::WS_CHILD | Win::WS_VSCROLL | Win::LBS_NOTIFY as u32 | Win::LBS_NOINTEGRALHEIGHT as u32,
        margin,
        margin,
        width - margin * 2,
        if kind == AuxKind::Builder {
            scaled(140, dpi)
        } else if kind == AuxKind::Schedule {
            scaled(150, dpi)
        } else {
            height - margin * 2
        },
        hwnd,
        LIST_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if list.is_null() {
        DeleteObject(font);
        unsafe { DestroyWindow(hwnd) };
        return std::ptr::null_mut();
    }
    Win::SendMessageW(list, Win::WM_SETFONT, font as WPARAM, 1);
    let close = CreateWindowExW(
        0,
        wide_utf16("BUTTON").as_ptr(),
        wide_utf16("收起").as_ptr(),
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::BS_PUSHBUTTON as u32,
        width - margin - scaled(AUX_CLOSE_WIDTH_DP, dpi),
        margin,
        scaled(AUX_CLOSE_WIDTH_DP, dpi),
        scaled(AUX_CLOSE_HEIGHT_DP, dpi),
        hwnd,
        AUX_CLOSE_ID as *mut _,
        module,
        std::ptr::null(),
    );
    if close.is_null() {
        DeleteObject(font);
        unsafe { DestroyWindow(hwnd) };
        return std::ptr::null_mut();
    }
    Win::SendMessageW(close, Win::WM_SETFONT, font as WPARAM, 1);
    let (mut title_edit, mut query_edit, mut smart_save, mut smart_run, mut smart_delete) = (
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
    );
    let mut schedule_title_label = std::ptr::null_mut();
    let mut schedule_start_label = std::ptr::null_mut();
    let mut schedule_end_label = std::ptr::null_mut();
    let mut schedule_note_label = std::ptr::null_mut();
    let mut schedule_title_edit = std::ptr::null_mut();
    let mut schedule_start_edit = std::ptr::null_mut();
    let mut schedule_end_edit = std::ptr::null_mut();
    let mut schedule_note_edit = std::ptr::null_mut();
    let mut schedule_add = std::ptr::null_mut();
    let mut schedule_delete = std::ptr::null_mut();
    let mut builder_expr_edit = std::ptr::null_mut();
    let mut field_combo = std::ptr::null_mut();
    let mut operator_combo = std::ptr::null_mut();
    let mut value_edit = std::ptr::null_mut();
    let mut builder_add = std::ptr::null_mut();
    if kind == AuxKind::Builder {
        let edit_class = wide_utf16("EDIT");
        let button_class = wide_utf16("BUTTON");
        let edit_style = Win::WS_CHILD
            | Win::WS_VISIBLE
            | Win::WS_TABSTOP
            | Win::ES_AUTOHSCROLL as u32
            | Win::ES_LEFT as u32;
        let button_style =
            Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::BS_PUSHBUTTON as u32;
        let combo_style = Win::WS_CHILD
            | Win::WS_VISIBLE
            | Win::WS_TABSTOP
            | Win::WS_VSCROLL
            | Win::CBS_DROPDOWNLIST as u32;
        let combo_width = (width - margin * 2 - scaled(12, dpi)) / 2;
        field_combo = CreateWindowExW(
            0,
            wide_utf16("COMBOBOX").as_ptr(),
            wide_utf16("").as_ptr(),
            combo_style,
            margin,
            margin + scaled(184, dpi),
            combo_width,
            scaled(220, dpi),
            hwnd,
            AUX_BUILDER_FIELD_ID as *mut _,
            module,
            std::ptr::null(),
        );
        operator_combo = CreateWindowExW(
            0,
            wide_utf16("COMBOBOX").as_ptr(),
            wide_utf16("").as_ptr(),
            combo_style,
            margin + combo_width + scaled(12, dpi),
            margin + scaled(184, dpi),
            combo_width,
            scaled(220, dpi),
            hwnd,
            AUX_BUILDER_OPERATOR_ID as *mut _,
            module,
            std::ptr::null(),
        );
        value_edit = CreateWindowExW(
            0,
            edit_class.as_ptr(),
            wide_utf16("").as_ptr(),
            edit_style,
            margin,
            margin + scaled(222, dpi),
            width - margin * 2,
            scaled(34, dpi),
            hwnd,
            AUX_BUILDER_VALUE_ID as *mut _,
            module,
            std::ptr::null(),
        );
        builder_add = CreateWindowExW(
            0,
            button_class.as_ptr(),
            wide_utf16("添加条件").as_ptr(),
            button_style,
            margin,
            margin + scaled(262, dpi),
            width - margin * 2,
            scaled(34, dpi),
            hwnd,
            AUX_BUILDER_ADD_ID as *mut _,
            module,
            std::ptr::null(),
        );
        title_edit = CreateWindowExW(
            0,
            edit_class.as_ptr(),
            wide_utf16("").as_ptr(),
            edit_style,
            margin,
            margin,
            width - margin * 2,
            scaled(34, dpi),
            hwnd,
            AUX_TITLE_EDIT_ID as *mut _,
            module,
            std::ptr::null(),
        );
        query_edit = CreateWindowExW(
            0,
            edit_class.as_ptr(),
            wide_utf16("").as_ptr(),
            edit_style,
            margin,
            margin + scaled(40, dpi),
            width - margin * 2,
            scaled(34, dpi),
            hwnd,
            AUX_QUERY_EDIT_ID as *mut _,
            module,
            std::ptr::null(),
        );
        let builder_expr_style = edit_style
            | Win::ES_MULTILINE as u32
            | Win::ES_AUTOVSCROLL as u32
            | Win::ES_WANTRETURN as u32
            | Win::WS_VSCROLL;
        builder_expr_edit = CreateWindowExW(
            0,
            edit_class.as_ptr(),
            wide_utf16("").as_ptr(),
            builder_expr_style,
            margin,
            margin + scaled(304, dpi),
            width - margin * 2,
            scaled(108, dpi),
            hwnd,
            AUX_BUILDER_EXPR_EDIT_ID as *mut _,
            module,
            std::ptr::null(),
        );
        smart_save = CreateWindowExW(
            0,
            button_class.as_ptr(),
            wide_utf16("保存").as_ptr(),
            button_style,
            margin,
            height - margin - scaled(34, dpi),
            (width - margin * 2 - scaled(16, dpi)) / 3,
            scaled(34, dpi),
            hwnd,
            AUX_SMART_SAVE_ID as *mut _,
            module,
            std::ptr::null(),
        );
        smart_run = CreateWindowExW(
            0,
            button_class.as_ptr(),
            wide_utf16("执行").as_ptr(),
            button_style,
            margin + (width - margin * 2 - scaled(16, dpi)) / 3 + scaled(8, dpi),
            height - margin - scaled(34, dpi),
            (width - margin * 2 - scaled(16, dpi)) / 3,
            scaled(34, dpi),
            hwnd,
            AUX_SMART_RUN_ID as *mut _,
            module,
            std::ptr::null(),
        );
        smart_delete = CreateWindowExW(
            0,
            button_class.as_ptr(),
            wide_utf16("删除").as_ptr(),
            button_style,
            margin + ((width - margin * 2 - scaled(16, dpi)) / 3 + scaled(8, dpi)) * 2,
            height - margin - scaled(34, dpi),
            (width - margin * 2 - scaled(16, dpi)) / 3,
            scaled(34, dpi),
            hwnd,
            AUX_SMART_DELETE_ID as *mut _,
            module,
            std::ptr::null(),
        );
        if title_edit.is_null()
            || query_edit.is_null()
            || field_combo.is_null()
            || operator_combo.is_null()
            || value_edit.is_null()
            || builder_add.is_null()
            || builder_expr_edit.is_null()
            || smart_save.is_null()
            || smart_run.is_null()
            || smart_delete.is_null()
        {
            DeleteObject(font);
            unsafe { DestroyWindow(hwnd) };
            return std::ptr::null_mut();
        }
        Win::SendMessageW(title_edit, Win::WM_SETFONT, font as WPARAM, 1);
        Win::SendMessageW(query_edit, Win::WM_SETFONT, font as WPARAM, 1);
        Win::SendMessageW(field_combo, Win::WM_SETFONT, font as WPARAM, 1);
        Win::SendMessageW(operator_combo, Win::WM_SETFONT, font as WPARAM, 1);
        Win::SendMessageW(value_edit, Win::WM_SETFONT, font as WPARAM, 1);
        Win::SendMessageW(builder_add, Win::WM_SETFONT, font as WPARAM, 1);
        Win::SendMessageW(builder_expr_edit, Win::WM_SETFONT, font as WPARAM, 1);
        Win::SendMessageW(smart_save, Win::WM_SETFONT, font as WPARAM, 1);
        Win::SendMessageW(smart_run, Win::WM_SETFONT, font as WPARAM, 1);
        Win::SendMessageW(smart_delete, Win::WM_SETFONT, font as WPARAM, 1);
        Win::SendMessageW(title_edit, EM_SETLIMITTEXT, MAX_LABEL_LEN as WPARAM, 0);
        Win::SendMessageW(query_edit, EM_SETLIMITTEXT, MAX_QUERY_LEN as WPARAM, 0);
        Win::SendMessageW(value_edit, EM_SETLIMITTEXT, MAX_QUERY_LEN as WPARAM, 0);
        Win::SendMessageW(
            builder_expr_edit,
            EM_SETLIMITTEXT,
            MAX_QUERY_LEN as WPARAM,
            0,
        );
        EnableWindow(smart_save, 0);
        for (index, field) in SmartBuilderField::ALL.into_iter().enumerate() {
            let label = wide_utf16(field.label());
            Win::SendMessageW(field_combo, Win::CB_ADDSTRING, 0, label.as_ptr() as LPARAM);
            let _ = index;
        }
        Win::SendMessageW(field_combo, Win::CB_SETCURSEL, 0, 0);
        populate_smart_builder_operator_combo(operator_combo, SmartBuilderField::Extension);
        EnableWindow(smart_run, 0);
        EnableWindow(smart_delete, 0);
    }
    if kind == AuxKind::Schedule {
        let edit_class = wide_utf16("EDIT");
        let button_class = wide_utf16("BUTTON");
        let static_style = Win::WS_CHILD | Win::WS_VISIBLE;
        let edit_style = Win::WS_CHILD
            | Win::WS_VISIBLE
            | Win::WS_TABSTOP
            | Win::WS_BORDER
            | Win::ES_AUTOHSCROLL as u32
            | Win::ES_LEFT as u32;
        let button_style =
            Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::BS_PUSHBUTTON as u32;
        let button_width = (width - margin * 2 - scaled(12, dpi)) / 2;
        let label_top = margin + scaled(158, dpi);
        let row_step = scaled(58, dpi);
        let input_height = scaled(34, dpi);

        schedule_title_label = CreateWindowExW(
            0,
            wide_utf16("STATIC").as_ptr(),
            wide_utf16("标题").as_ptr(),
            static_style,
            margin,
            label_top,
            width - margin * 2,
            scaled(18, dpi),
            hwnd,
            AUX_SCHEDULE_TITLE_LABEL_ID as *mut _,
            module,
            std::ptr::null(),
        );
        schedule_title_edit = CreateWindowExW(
            0,
            edit_class.as_ptr(),
            wide_utf16("").as_ptr(),
            edit_style,
            margin,
            label_top + scaled(18, dpi),
            width - margin * 2,
            input_height,
            hwnd,
            AUX_SCHEDULE_TITLE_EDIT_ID as *mut _,
            module,
            std::ptr::null(),
        );
        schedule_start_label = CreateWindowExW(
            0,
            wide_utf16("STATIC").as_ptr(),
            wide_utf16("开始（YYYY-MM-DD HH:MM）").as_ptr(),
            static_style,
            margin,
            label_top + row_step,
            width - margin * 2,
            scaled(18, dpi),
            hwnd,
            AUX_SCHEDULE_START_LABEL_ID as *mut _,
            module,
            std::ptr::null(),
        );
        schedule_start_edit = CreateWindowExW(
            0,
            edit_class.as_ptr(),
            wide_utf16("").as_ptr(),
            edit_style,
            margin,
            label_top + row_step + scaled(18, dpi),
            width - margin * 2,
            input_height,
            hwnd,
            AUX_SCHEDULE_START_EDIT_ID as *mut _,
            module,
            std::ptr::null(),
        );
        schedule_end_label = CreateWindowExW(
            0,
            wide_utf16("STATIC").as_ptr(),
            wide_utf16("结束（留空 = 无）").as_ptr(),
            static_style,
            margin,
            label_top + row_step * 2,
            width - margin * 2,
            scaled(18, dpi),
            hwnd,
            AUX_SCHEDULE_END_LABEL_ID as *mut _,
            module,
            std::ptr::null(),
        );
        schedule_end_edit = CreateWindowExW(
            0,
            edit_class.as_ptr(),
            wide_utf16("").as_ptr(),
            edit_style,
            margin,
            label_top + row_step * 2 + scaled(18, dpi),
            width - margin * 2,
            input_height,
            hwnd,
            AUX_SCHEDULE_END_EDIT_ID as *mut _,
            module,
            std::ptr::null(),
        );
        schedule_note_label = CreateWindowExW(
            0,
            wide_utf16("STATIC").as_ptr(),
            wide_utf16("备注").as_ptr(),
            static_style,
            margin,
            label_top + row_step * 3,
            width - margin * 2,
            scaled(18, dpi),
            hwnd,
            AUX_SCHEDULE_NOTE_LABEL_ID as *mut _,
            module,
            std::ptr::null(),
        );
        let note_style = edit_style
            | Win::ES_MULTILINE as u32
            | Win::ES_AUTOVSCROLL as u32
            | Win::ES_WANTRETURN as u32
            | Win::WS_VSCROLL;
        schedule_note_edit = CreateWindowExW(
            0,
            edit_class.as_ptr(),
            wide_utf16("").as_ptr(),
            note_style,
            margin,
            label_top + row_step * 3 + scaled(18, dpi),
            width - margin * 2,
            scaled(92, dpi),
            hwnd,
            AUX_SCHEDULE_NOTE_EDIT_ID as *mut _,
            module,
            std::ptr::null(),
        );
        schedule_add = CreateWindowExW(
            0,
            button_class.as_ptr(),
            wide_utf16("添加").as_ptr(),
            button_style,
            margin,
            height - margin - scaled(34, dpi),
            button_width,
            scaled(34, dpi),
            hwnd,
            AUX_SCHEDULE_ADD_ID as *mut _,
            module,
            std::ptr::null(),
        );
        schedule_delete = CreateWindowExW(
            0,
            button_class.as_ptr(),
            wide_utf16("删除").as_ptr(),
            button_style,
            margin + button_width + scaled(12, dpi),
            height - margin - scaled(34, dpi),
            button_width,
            scaled(34, dpi),
            hwnd,
            AUX_SCHEDULE_DELETE_ID as *mut _,
            module,
            std::ptr::null(),
        );
        if schedule_title_label.is_null()
            || schedule_start_label.is_null()
            || schedule_end_label.is_null()
            || schedule_note_label.is_null()
            || schedule_title_edit.is_null()
            || schedule_start_edit.is_null()
            || schedule_end_edit.is_null()
            || schedule_note_edit.is_null()
            || schedule_add.is_null()
            || schedule_delete.is_null()
        {
            DeleteObject(font);
            unsafe { DestroyWindow(hwnd) };
            return std::ptr::null_mut();
        }
        for control in [
            schedule_title_label,
            schedule_start_label,
            schedule_end_label,
            schedule_note_label,
            schedule_title_edit,
            schedule_start_edit,
            schedule_end_edit,
            schedule_note_edit,
            schedule_add,
            schedule_delete,
        ] {
            unsafe { Win::SendMessageW(control, Win::WM_SETFONT, font as WPARAM, 1) };
        }
        for edit in [
            schedule_title_edit,
            schedule_start_edit,
            schedule_end_edit,
            schedule_note_edit,
        ] {
            unsafe { Win::SendMessageW(edit, EM_SETLIMITTEXT, MAX_QUERY_LEN as WPARAM, 0) };
        }
        EnableWindow(schedule_add, 0);
        EnableWindow(schedule_delete, 0);
    }
    let white_brush = CreateSolidBrush(0x00FFFFFF);
    if white_brush.is_null() {
        unsafe {
            DeleteObject(font);
            DestroyWindow(hwnd);
        }
        return std::ptr::null_mut();
    }
    let state = Box::new(AuxState {
        kind,
        main,
        list,
        field_combo,
        operator_combo,
        value_edit,
        builder_add,
        title_edit,
        query_edit,
        builder_expr_edit,
        smart_save,
        smart_run,
        smart_delete,
        close,
        schedule_title_label,
        schedule_start_label,
        schedule_end_label,
        schedule_note_label,
        schedule_title_edit,
        schedule_start_edit,
        schedule_end_edit,
        schedule_note_edit,
        schedule_add,
        schedule_delete,
        schedule_entries: Vec::new(),
        selected_schedule: None,
        smart_collections: Vec::new(),
        selected_smart: None,
        font,
        white_brush,
    });
    let state_ptr = Box::into_raw(state);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    apply_rounded_corners(hwnd, width, height, dpi);
    hwnd
}

#[allow(clippy::too_many_arguments)]
unsafe fn create_settings_window(
    module: HMODULE,
    main: HWND,
    tx: SyncSender<WorkerJob>,
    settings: GuiSettings,
    settings_path: PathBuf,
    query_history_path: PathBuf,
    query_macro_path: PathBuf,
    query_macros: Vec<QueryMacro>,
) -> HWND {
    let class_name = wide(SETTINGS_CLASS);
    let class = WNDCLASSEXW {
        cbSize: u32::try_from(std::mem::size_of::<WNDCLASSEXW>()).unwrap_or(u32::MAX),
        style: Win::CS_HREDRAW | Win::CS_VREDRAW,
        lpfnWndProc: Some(settings_window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: module,
        hIcon: std::ptr::null_mut(),
        hCursor: LoadCursorW(std::ptr::null_mut(), Win::IDC_ARROW),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: std::ptr::null_mut(),
    };
    if RegisterClassExW(&class) == 0 {
        return std::ptr::null_mut();
    }
    let dpi = BASE_DPI;
    let font = create_font(dpi, FONT_BODY_DP, false);
    let title_font = create_font(dpi, FONT_TITLE_DP, true);
    let palette = Palette::resolve(settings.appearance, system_prefers_dark());
    let background = CreateSolidBrush(palette.background);
    let field_brush = CreateSolidBrush(palette.field);
    if font.is_null() || title_font.is_null() || background.is_null() || field_brush.is_null() {
        DeleteObject(font);
        DeleteObject(title_font);
        DeleteObject(background);
        DeleteObject(field_brush);
        return std::ptr::null_mut();
    }
    let state = Box::new(SettingsState {
        hwnd: std::ptr::null_mut(),
        main,
        tx,
        title: std::ptr::null_mut(),
        roots_label: std::ptr::null_mut(),
        excludes_label: std::ptr::null_mut(),
        roots_list: std::ptr::null_mut(),
        excludes_list: std::ptr::null_mut(),
        root_edit: std::ptr::null_mut(),
        exclude_edit: std::ptr::null_mut(),
        hotkey_label: std::ptr::null_mut(),
        hotkey_value: std::ptr::null_mut(),
        capturing_hotkey: false,
        duplicate_label: std::ptr::null_mut(),
        duplicate_combo: std::ptr::null_mut(),
        duplicate_edit: std::ptr::null_mut(),
        general_label: std::ptr::null_mut(),
        startup_check: std::ptr::null_mut(),
        query_label: std::ptr::null_mut(),
        query_combo: std::ptr::null_mut(),
        language_label: std::ptr::null_mut(),
        language_combo: std::ptr::null_mut(),
        open_label: std::ptr::null_mut(),
        open_combo: std::ptr::null_mut(),
        appearance_label: std::ptr::null_mut(),
        appearance_combo: std::ptr::null_mut(),
        density_combo: std::ptr::null_mut(),
        reduced_motion_check: std::ptr::null_mut(),
        privacy_label: std::ptr::null_mut(),
        query_history_check: std::ptr::null_mut(),
        query_history_retention_combo: std::ptr::null_mut(),
        query_history_retention_label: std::ptr::null_mut(),
        clear_history_button: std::ptr::null_mut(),
        macro_list: std::ptr::null_mut(),
        macro_name_edit: std::ptr::null_mut(),
        macro_expansion_edit: std::ptr::null_mut(),
        macro_add: std::ptr::null_mut(),
        macro_remove: std::ptr::null_mut(),
        terminal_label: std::ptr::null_mut(),
        terminal_combo: std::ptr::null_mut(),
        terminal_edit: std::ptr::null_mut(),
        terminal_test: std::ptr::null_mut(),
        search_label: std::ptr::null_mut(),
        fuzzy_check: std::ptr::null_mut(),
        semantic_check: std::ptr::null_mut(),
        hidden_check: std::ptr::null_mut(),
        scope_label: std::ptr::null_mut(),
        scope_combo: std::ptr::null_mut(),
        duplicate_badge_check: std::ptr::null_mut(),
        native_context_menu_check: std::ptr::null_mut(),
        performance_label: std::ptr::null_mut(),
        index_mode_combo: std::ptr::null_mut(),
        performance_status: std::ptr::null_mut(),
        diagnostics_label: std::ptr::null_mut(),
        diagnostics_list: std::ptr::null_mut(),
        index_control: std::ptr::null_mut(),
        status: std::ptr::null_mut(),
        roots: Vec::new(),
        excludes: Vec::new(),
        hotkey: settings.hotkey,
        duplicate_hover_ms: settings.duplicate_hover_ms,
        terminal: settings.terminal,
        terminal_command: settings.terminal_command.clone(),
        fuzzy: settings.fuzzy,
        semantic: settings.semantic,
        default_scope: settings.default_scope,
        duplicate_badge: settings.duplicate_badge,
        native_file_context_menu: settings.native_file_context_menu,
        include_hidden: false,
        index_paused: false,
        index_mode: IndexMode::default(),
        models: ModelStatus::default(),
        capabilities: Vec::new(),
        startup: settings.startup,
        language: settings.language,
        query_behavior: settings.query_behavior,
        query_history_enabled: settings.query_history_enabled,
        query_history_retention_days: settings.query_history_retention_days,
        default_open: settings.default_open,
        onboarding_completed: settings.onboarding_completed,
        appearance_mode: settings.appearance,
        ui_density: settings.density,
        reduced_motion: settings.reduced_motion,
        palette,
        field_brush,
        settings_path,
        query_history_path,
        query_macro_path,
        query_macros,
        font,
        title_font,
        background,
    });
    let state_ptr = Box::into_raw(state);
    let title = wide_utf16("设置");
    let width = scaled(680, dpi);
    let height = scaled(1908, dpi);
    let hwnd = CreateWindowExW(
        Win::WS_EX_APPWINDOW,
        class_name.as_ptr(),
        title.as_ptr(),
        Win::WS_OVERLAPPEDWINDOW,
        Win::CW_USEDEFAULT,
        Win::CW_USEDEFAULT,
        width,
        height,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        module,
        std::ptr::null(),
    );
    if hwnd.is_null() {
        unsafe {
            DeleteObject((*state_ptr).font);
            DeleteObject((*state_ptr).title_font);
            DeleteObject((*state_ptr).background);
            DeleteObject((*state_ptr).field_brush);
        }
        drop(Box::from_raw(state_ptr));
        return std::ptr::null_mut();
    }
    let dpi = unsafe { (GetDpiForWindow(hwnd) as i32).max(BASE_DPI) };
    let width = scaled(680, dpi);
    let height = scaled(1864, dpi);
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            width,
            height,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        DeleteObject((*state_ptr).font);
        DeleteObject((*state_ptr).title_font);
        (*state_ptr).font = create_font(dpi, FONT_BODY_DP, false);
        (*state_ptr).title_font = create_font(dpi, FONT_TITLE_DP, true);
    }
    (*state_ptr).hwnd = hwnd;
    unsafe { build_settings_controls(module, state_ptr) };
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    apply_rounded_corners(hwnd, width, height, dpi);
    unsafe { layout_settings(state_ptr) };
    hwnd
}

unsafe fn build_settings_controls(module: HMODULE, state_ptr: *mut SettingsState) {
    let state = unsafe { &mut *state_ptr };
    let text = settings_text(state.language);
    let list_style = Win::WS_CHILD
        | Win::WS_VISIBLE
        | Win::WS_VSCROLL
        | Win::WS_TABSTOP
        | Win::LBS_NOTIFY as u32
        | Win::LBS_NOINTEGRALHEIGHT as u32;
    let edit_style = Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::ES_AUTOHSCROLL as u32;
    let button_style =
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::BS_PUSHBUTTON as u32;
    let static_style = Win::WS_CHILD | Win::WS_VISIBLE;
    let combo_style =
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::CBS_DROPDOWNLIST as u32;
    let check_style =
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::BS_AUTOCHECKBOX as u32;
    state.roots_list = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "LISTBOX",
            "",
            list_style,
            SETTINGS_ROOTS_LIST,
            state.font,
        )
    };
    state.excludes_list = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "LISTBOX",
            "",
            list_style,
            SETTINGS_EXCLUDES_LIST,
            state.font,
        )
    };
    state.root_edit = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "EDIT",
            "",
            edit_style,
            SETTINGS_ROOT_EDIT,
            state.font,
        )
    };
    state.exclude_edit = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "EDIT",
            "",
            edit_style,
            SETTINGS_EXCLUDE_EDIT,
            state.font,
        )
    };
    state.general_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.general,
            static_style,
            SETTINGS_GENERAL_LABEL,
            state.title_font,
        )
    };
    state.startup_check = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "BUTTON",
            text.startup,
            check_style,
            SETTINGS_STARTUP_CHECK,
            state.font,
        )
    };
    state.query_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.query,
            static_style,
            0,
            state.font,
        )
    };
    state.query_combo = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "COMBOBOX",
            "",
            combo_style,
            SETTINGS_QUERY_COMBO,
            state.font,
        )
    };
    if !state.query_combo.is_null() {
        for behavior in LauncherQueryBehavior::ALL {
            unsafe {
                Win::SendMessageW(
                    state.query_combo,
                    Win::CB_ADDSTRING,
                    0,
                    wide_utf16(launcher_query_behavior_label(behavior, state.language)).as_ptr()
                        as LPARAM,
                )
            };
        }
        unsafe {
            Win::SendMessageW(
                state.query_combo,
                Win::CB_SETCURSEL,
                state.query_behavior.index(),
                0,
            )
        };
    }
    state.open_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.open,
            static_style,
            0,
            state.font,
        )
    };
    state.language_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.language,
            static_style,
            SETTINGS_LANGUAGE_LABEL,
            state.font,
        )
    };
    state.language_combo = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "COMBOBOX",
            "",
            combo_style,
            SETTINGS_LANGUAGE_COMBO,
            state.font,
        )
    };
    if !state.language_combo.is_null() {
        for language in UiLanguage::ALL {
            unsafe {
                Win::SendMessageW(
                    state.language_combo,
                    Win::CB_ADDSTRING,
                    0,
                    wide_utf16(language.label()).as_ptr() as LPARAM,
                )
            };
        }
        unsafe {
            Win::SendMessageW(
                state.language_combo,
                Win::CB_SETCURSEL,
                state.language.index(),
                0,
            )
        };
    }
    state.open_combo = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "COMBOBOX",
            "",
            combo_style,
            SETTINGS_OPEN_COMBO,
            state.font,
        )
    };
    if !state.open_combo.is_null() {
        for action in DefaultOpenAction::ALL {
            unsafe {
                Win::SendMessageW(
                    state.open_combo,
                    Win::CB_ADDSTRING,
                    0,
                    wide_utf16(default_open_action_label(action, state.language)).as_ptr()
                        as LPARAM,
                )
            };
        }
        unsafe {
            Win::SendMessageW(
                state.open_combo,
                Win::CB_SETCURSEL,
                state.default_open.index(),
                0,
            )
        };
    }
    state.privacy_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.privacy,
            static_style,
            SETTINGS_PRIVACY_LABEL,
            state.title_font,
        )
    };
    state.query_history_check = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "BUTTON",
            text.query_history,
            check_style,
            SETTINGS_HISTORY_CHECK,
            state.font,
        )
    };
    state.query_history_retention_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.query_history_retention,
            static_style,
            0,
            state.font,
        )
    };
    state.query_history_retention_combo = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "COMBOBOX",
            "",
            combo_style,
            SETTINGS_HISTORY_RETENTION_COMBO,
            state.font,
        )
    };
    if !state.query_history_retention_combo.is_null() {
        for days in QUERY_HISTORY_RETENTION_OPTIONS_DAYS {
            let label = if text.english {
                format!("{days} days")
            } else {
                format!("{days} 天")
            };
            unsafe {
                Win::SendMessageW(
                    state.query_history_retention_combo,
                    Win::CB_ADDSTRING,
                    0,
                    wide_utf16(&label).as_ptr() as LPARAM,
                )
            };
        }
        unsafe {
            Win::SendMessageW(
                state.query_history_retention_combo,
                Win::CB_SETCURSEL,
                QUERY_HISTORY_RETENTION_OPTIONS_DAYS
                    .iter()
                    .position(|days| *days == state.query_history_retention_days)
                    .unwrap_or(1),
                0,
            )
        };
    }
    unsafe {
        Win::SendMessageW(
            state.query_history_check,
            Win::BM_SETCHECK,
            usize::from(state.query_history_enabled),
            0,
        );
    }
    state.clear_history_button = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "BUTTON",
            text.clear_query_history,
            button_style,
            SETTINGS_CLEAR_HISTORY,
            state.font,
        )
    };
    state.macro_list = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "LISTBOX",
            "",
            list_style,
            SETTINGS_MACRO_LIST,
            state.font,
        )
    };
    state.macro_name_edit = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "EDIT",
            "",
            edit_style,
            SETTINGS_MACRO_NAME_EDIT,
            state.font,
        )
    };
    state.macro_expansion_edit = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "EDIT",
            "",
            edit_style,
            SETTINGS_MACRO_EXPANSION_EDIT,
            state.font,
        )
    };
    state.macro_add = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "BUTTON",
            if text.english {
                "Add macro"
            } else {
                "添加宏"
            },
            button_style,
            SETTINGS_MACRO_ADD,
            state.font,
        )
    };
    state.macro_remove = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "BUTTON",
            if text.english {
                "Remove macro"
            } else {
                "删除宏"
            },
            button_style,
            SETTINGS_MACRO_REMOVE,
            state.font,
        )
    };
    refresh_macro_settings_list(state_ptr);
    state.appearance_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.appearance,
            static_style,
            SETTINGS_APPEARANCE_LABEL,
            state.title_font,
        )
    };
    state.appearance_combo = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "COMBOBOX",
            "",
            combo_style,
            SETTINGS_APPEARANCE_COMBO,
            state.font,
        )
    };
    state.density_combo = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "COMBOBOX",
            "",
            combo_style,
            SETTINGS_DENSITY_COMBO,
            state.font,
        )
    };
    state.reduced_motion_check = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "BUTTON",
            text.reduced_motion,
            check_style,
            SETTINGS_REDUCED_MOTION_CHECK,
            state.font,
        )
    };
    if !state.appearance_combo.is_null() {
        for mode in AppearanceMode::ALL {
            unsafe {
                Win::SendMessageW(
                    state.appearance_combo,
                    Win::CB_ADDSTRING,
                    0,
                    wide_utf16(text.appearance_mode_label(mode)).as_ptr() as LPARAM,
                )
            };
        }
        unsafe {
            Win::SendMessageW(
                state.appearance_combo,
                Win::CB_SETCURSEL,
                state.appearance_mode.index(),
                0,
            )
        };
    }
    if !state.density_combo.is_null() {
        for density in UiDensity::ALL {
            unsafe {
                Win::SendMessageW(
                    state.density_combo,
                    Win::CB_ADDSTRING,
                    0,
                    wide_utf16(text.density_label(density)).as_ptr() as LPARAM,
                )
            };
        }
        unsafe {
            Win::SendMessageW(
                state.density_combo,
                Win::CB_SETCURSEL,
                state.ui_density.index(),
                0,
            )
        };
    }
    unsafe {
        Win::SendMessageW(
            state.reduced_motion_check,
            Win::BM_SETCHECK,
            usize::from(state.reduced_motion),
            0,
        );
    }
    unsafe {
        Win::SendMessageW(
            state.startup_check,
            Win::BM_SETCHECK,
            usize::from(state.startup),
            0,
        );
    }
    state.hotkey_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.hotkey,
            static_style,
            0,
            state.font,
        )
    };
    state.hotkey_value = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            &state.hotkey.display(),
            static_style,
            0,
            state.font,
        )
    };
    state.duplicate_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.duplicate_hover,
            static_style,
            0,
            state.font,
        )
    };
    let duplicate_combo_style =
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::CBS_DROPDOWNLIST as u32;
    state.duplicate_combo = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "COMBOBOX",
            "",
            duplicate_combo_style,
            SETTINGS_DUPLICATE_COMBO,
            state.font,
        )
    };
    let duplicate_edit_style = Win::WS_CHILD | Win::WS_TABSTOP | Win::ES_AUTOHSCROLL as u32;
    state.duplicate_edit = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "EDIT",
            "",
            duplicate_edit_style,
            SETTINGS_DUPLICATE_EDIT,
            state.font,
        )
    };
    if !state.duplicate_combo.is_null() {
        for label in text.duplicate_hover_labels() {
            unsafe {
                Win::SendMessageW(
                    state.duplicate_combo,
                    Win::CB_ADDSTRING,
                    0,
                    wide_utf16(label).as_ptr() as LPARAM,
                )
            };
        }
        unsafe {
            Win::SendMessageW(
                state.duplicate_combo,
                Win::CB_SETCURSEL,
                duplicate_hover_index(state.duplicate_hover_ms),
                0,
            )
        };
        unsafe { apply_duplicate_hover_edit_visibility(state) };
    }
    state.terminal_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.terminal,
            static_style,
            0,
            state.font,
        )
    };
    state.terminal_combo = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "COMBOBOX",
            "",
            duplicate_combo_style,
            SETTINGS_TERMINAL_COMBO,
            state.font,
        )
    };
    if !state.terminal_combo.is_null() {
        for preference in TerminalPreference::ALL {
            unsafe {
                Win::SendMessageW(
                    state.terminal_combo,
                    Win::CB_ADDSTRING,
                    0,
                    wide_utf16(text.terminal_preference_label(preference)).as_ptr() as LPARAM,
                )
            };
        }
        unsafe {
            Win::SendMessageW(
                state.terminal_combo,
                Win::CB_SETCURSEL,
                state.terminal.index(),
                0,
            )
        };
    }
    state.terminal_edit = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "EDIT",
            "",
            edit_style,
            SETTINGS_TERMINAL_EDIT,
            state.font,
        )
    };
    state.terminal_test = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "BUTTON",
            text.terminal_test,
            button_style,
            SETTINGS_TERMINAL_TEST,
            state.font,
        )
    };
    unsafe {
        Win::SetWindowTextW(
            state.terminal_edit,
            wide_utf16(&state.terminal_command).as_ptr(),
        )
    };
    let check_style =
        Win::WS_CHILD | Win::WS_VISIBLE | Win::WS_TABSTOP | Win::BS_AUTOCHECKBOX as u32;
    state.search_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.search,
            static_style,
            0,
            state.title_font,
        )
    };
    state.scope_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.scope,
            static_style,
            0,
            state.font,
        )
    };
    state.scope_combo = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "COMBOBOX",
            "",
            duplicate_combo_style,
            SETTINGS_SCOPE_COMBO,
            state.font,
        )
    };
    if !state.scope_combo.is_null() {
        for scope in DefaultSearchScope::ALL {
            unsafe {
                Win::SendMessageW(
                    state.scope_combo,
                    Win::CB_ADDSTRING,
                    0,
                    wide_utf16(text.scope_label(scope)).as_ptr() as LPARAM,
                )
            };
        }
        unsafe {
            Win::SendMessageW(
                state.scope_combo,
                Win::CB_SETCURSEL,
                state.default_scope.index(),
                0,
            )
        };
    }
    state.fuzzy_check = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "BUTTON",
            text.fuzzy,
            check_style,
            SETTINGS_FUZZY_CHECK,
            state.font,
        )
    };
    state.semantic_check = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "BUTTON",
            text.semantic,
            check_style,
            SETTINGS_SEMANTIC_CHECK,
            state.font,
        )
    };
    state.hidden_check = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "BUTTON",
            text.hidden_files,
            check_style,
            SETTINGS_HIDDEN_CHECK,
            state.font,
        )
    };
    state.duplicate_badge_check = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "BUTTON",
            text.duplicate_badge,
            check_style,
            SETTINGS_DUPLICATE_BADGE_CHECK,
            state.font,
        )
    };
    state.native_context_menu_check = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "BUTTON",
            text.native_context_menu,
            check_style,
            SETTINGS_NATIVE_CONTEXT_CHECK,
            state.font,
        )
    };
    state.performance_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.performance,
            static_style,
            SETTINGS_PERFORMANCE_LABEL,
            state.title_font,
        )
    };
    state.index_mode_combo = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "COMBOBOX",
            "",
            duplicate_combo_style,
            SETTINGS_INDEX_MODE_COMBO,
            state.font,
        )
    };
    if !state.index_mode_combo.is_null() {
        for mode in INDEX_MODES {
            unsafe {
                Win::SendMessageW(
                    state.index_mode_combo,
                    Win::CB_ADDSTRING,
                    0,
                    wide_utf16(index_mode_label(mode, &text)).as_ptr() as LPARAM,
                )
            };
        }
        unsafe {
            Win::SendMessageW(
                state.index_mode_combo,
                Win::CB_SETCURSEL,
                index_mode_index(state.index_mode),
                0,
            )
        };
    }
    state.performance_status = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.performance_loading,
            static_style,
            0,
            state.font,
        )
    };
    state.diagnostics_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.diagnostics,
            static_style,
            SETTINGS_DIAGNOSTICS_LABEL,
            state.title_font,
        )
    };
    state.diagnostics_list = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "LISTBOX",
            "",
            list_style,
            SETTINGS_DIAGNOSTICS_LIST,
            state.font,
        )
    };
    unsafe {
        Win::SendMessageW(
            state.fuzzy_check,
            Win::BM_SETCHECK,
            usize::from(state.fuzzy),
            0,
        );
        Win::SendMessageW(
            state.semantic_check,
            Win::BM_SETCHECK,
            usize::from(state.semantic),
            0,
        );
        Win::SendMessageW(state.hidden_check, Win::BM_SETCHECK, 0, 0);
        Win::SendMessageW(
            state.native_context_menu_check,
            Win::BM_SETCHECK,
            usize::from(state.native_file_context_menu),
            0,
        );
    }
    state.status = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.settings_loading,
            static_style,
            0,
            state.font,
        )
    };
    state.title = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.title,
            static_style,
            0,
            state.title_font,
        )
    };
    state.roots_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.roots,
            static_style,
            0,
            state.title_font,
        )
    };
    state.excludes_label = unsafe {
        create_settings_control(
            module,
            state.hwnd,
            "STATIC",
            text.excludes,
            static_style,
            0,
            state.title_font,
        )
    };
    let buttons = [
        (SETTINGS_ROOT_TOGGLE, text.root_toggle),
        (SETTINGS_ROOT_RECONCILE, text.reconcile),
        (SETTINGS_ROOT_RESCAN, text.rescan),
        (SETTINGS_ROOT_REMOVE, text.remove),
        (SETTINGS_ROOT_BROWSE, text.browse),
        (SETTINGS_ROOT_ADD, text.add),
        (SETTINGS_EXCLUDE_ADD, text.add),
        (SETTINGS_EXCLUDE_REMOVE, text.remove_selected),
        (SETTINGS_HOTKEY_CAPTURE, text.recapture_hotkey),
        (SETTINGS_HOTKEY_RESET, text.reset_hotkey),
        (
            SETTINGS_INDEX_CONTROL,
            index_control_label(state.index_paused, text),
        ),
        (SETTINGS_DIAGNOSTICS_REBUILD, text.rebuild_index),
        (SETTINGS_DIAGNOSTICS_EXPORT, text.export_diagnostics),
        (SETTINGS_DIAGNOSTICS_OPEN_LOG, text.open_logs),
    ];
    for (id, text) in buttons {
        unsafe {
            create_settings_control(
                module,
                state.hwnd,
                "BUTTON",
                text,
                button_style,
                id,
                state.font,
            )
        };
    }
}

unsafe fn create_settings_control(
    module: HMODULE,
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    id: i32,
    font: HFONT,
) -> HWND {
    let hwnd = CreateWindowExW(
        0,
        wide_utf16(class).as_ptr(),
        wide_utf16(text).as_ptr(),
        style,
        0,
        0,
        10,
        10,
        parent,
        if id == 0 {
            std::ptr::null_mut()
        } else {
            id as isize as *mut _
        },
        module,
        std::ptr::null(),
    );
    if !hwnd.is_null() {
        Win::SendMessageW(hwnd, Win::WM_SETFONT, font as WPARAM, 1);
    }
    hwnd
}

unsafe fn move_settings_control(hwnd: HWND, x: i32, y: i32, width: i32, height: i32) {
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

unsafe fn refresh_macro_settings_list(state_ptr: *mut SettingsState) {
    let state = unsafe { &mut *state_ptr };
    if state.macro_list.is_null() {
        return;
    }
    unsafe { Win::SendMessageW(state.macro_list, Win::LB_RESETCONTENT, 0, 0) };
    for entry in &state.query_macros {
        let label = if entry.expansion.chars().count() > 80 {
            let preview = entry
                .expansion
                .chars()
                .take(80)
                .collect::<String>()
                .replace('\n', " ");
            format!("{} → {}…", entry.name, preview)
        } else {
            format!("{} → {}", entry.name, entry.expansion.replace('\n', " "))
        };
        unsafe {
            Win::SendMessageW(
                state.macro_list,
                Win::LB_ADDSTRING,
                0,
                wide_utf16(&label).as_ptr() as LPARAM,
            )
        };
    }
}

fn apply_query_macros(
    state: &mut SettingsState,
    macros: Vec<QueryMacro>,
    success: &str,
    failure: &str,
) {
    if save_query_macros(&state.query_macro_path, &macros).is_ok() {
        state.query_macros = macros;
        unsafe { refresh_macro_settings_list(std::ptr::from_mut(state)) };
        set_settings_status(state, success);
        unsafe { PostMessageW(state.main, APP_QUERY_MACROS_APPLIED, 0, 0) };
    } else {
        set_settings_status(state, failure);
    }
}

unsafe fn add_query_macro(state_ptr: *mut SettingsState) {
    let state = unsafe { &mut *state_ptr };
    let raw_name = read_edit_text(state.macro_name_edit);
    let Some(name) = query_macro_name(&raw_name) else {
        set_settings_status(state, "宏名称需为 1–32 个无空格字符");
        return;
    };
    let expansion = read_edit_text(state.macro_expansion_edit).trim().to_owned();
    if expansion.is_empty() || expansion.chars().count() > QUERY_MACRO_EXPANSION_MAX_CHARS {
        set_settings_status(
            state,
            &format!("宏内容需为 1–{QUERY_MACRO_EXPANSION_MAX_CHARS} 字符"),
        );
        return;
    }
    let mut macros = state.query_macros.clone();
    macros.retain(|entry| entry.name != name);
    if macros.len() >= QUERY_MACRO_MAX {
        set_settings_status(state, &format!("搜索宏最多 {QUERY_MACRO_MAX} 个"));
        return;
    }
    macros.push(QueryMacro {
        name: name.to_owned(),
        expansion,
    });
    unsafe {
        Win::SetWindowTextW(state.macro_name_edit, wide_utf16("").as_ptr());
        Win::SetWindowTextW(state.macro_expansion_edit, wide_utf16("").as_ptr());
    }
    apply_query_macros(state, macros, "搜索宏已保存", "搜索宏保存失败");
}

unsafe fn remove_query_macro(state_ptr: *mut SettingsState) {
    let state = unsafe { &mut *state_ptr };
    let selected = unsafe { Win::SendMessageW(state.macro_list, Win::LB_GETCURSEL, 0, 0) };
    let index = usize::try_from(selected).unwrap_or(usize::MAX);
    if index >= state.query_macros.len() {
        set_settings_status(state, "请先选择要删除的宏");
        return;
    }
    let mut macros = state.query_macros.clone();
    macros.remove(index);
    apply_query_macros(state, macros, "搜索宏已删除", "搜索宏删除失败");
}

unsafe fn layout_settings(state_ptr: *mut SettingsState) {
    let state = unsafe { &mut *state_ptr };
    let dpi = unsafe { GetDpiForWindow(state.hwnd) as i32 }.max(BASE_DPI);
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(state.hwnd, &mut client) };
    let margin = scaled(18, dpi);
    let width = client.right - client.left;
    let _height = client.bottom - client.top;
    let content_width = width - margin * 2;
    let control_height = scaled(38, dpi);
    let roots_height = scaled(168, dpi);
    let excludes_height = scaled(132, dpi);
    let root_edit_width = content_width - scaled(210, dpi);
    let exclude_edit_width = content_width - scaled(220, dpi);
    let root_button_widths = [
        scaled(118, dpi),
        scaled(108, dpi),
        scaled(100, dpi),
        scaled(86, dpi),
    ];
    let mut button_x = margin;
    unsafe {
        move_settings_control(state.title, margin, margin, content_width, control_height);
        move_settings_control(
            state.general_label,
            margin,
            margin + control_height + scaled(10, dpi),
            content_width,
            scaled(28, dpi),
        );
        move_settings_control(
            state.startup_check,
            margin,
            margin + control_height + scaled(42, dpi),
            content_width,
            control_height,
        );
        move_settings_control(
            state.query_label,
            margin,
            margin + control_height + scaled(126, dpi),
            content_width - scaled(250, dpi),
            control_height,
        );
        move_settings_control(
            state.query_combo,
            width - margin - scaled(232, dpi),
            margin + control_height + scaled(126, dpi),
            scaled(232, dpi),
            control_height,
        );
        move_settings_control(
            state.language_label,
            margin,
            margin + control_height + scaled(84, dpi),
            content_width - scaled(250, dpi),
            control_height,
        );
        move_settings_control(
            state.language_combo,
            width - margin - scaled(232, dpi),
            margin + control_height + scaled(84, dpi),
            scaled(232, dpi),
            control_height,
        );
        move_settings_control(
            state.open_label,
            margin,
            margin + control_height + scaled(168, dpi),
            content_width - scaled(250, dpi),
            control_height,
        );
        move_settings_control(
            state.open_combo,
            width - margin - scaled(232, dpi),
            margin + control_height + scaled(168, dpi),
            scaled(232, dpi),
            control_height,
        );
        let privacy_label_top = margin + control_height + scaled(210, dpi);
        move_settings_control(
            state.privacy_label,
            margin,
            privacy_label_top,
            content_width,
            scaled(28, dpi),
        );
        let privacy_button_top = privacy_label_top + scaled(32, dpi);
        let privacy_button_width = (content_width - scaled(16, dpi)) / 3;
        for (index, id) in [
            SETTINGS_CLEAR_NOTES,
            SETTINGS_CLEAR_BOOKMARKS,
            SETTINGS_CLEAR_PREVIEW_CACHE,
        ]
        .into_iter()
        .enumerate()
        {
            let x = margin + index as i32 * (privacy_button_width + scaled(8, dpi));
            move_settings_control(
                Win::GetDlgItem(state.hwnd, id),
                x,
                privacy_button_top,
                privacy_button_width,
                control_height,
            );
        }
        let history_check_top = privacy_button_top + control_height + scaled(8, dpi);
        move_settings_control(
            state.query_history_check,
            margin,
            history_check_top,
            content_width,
            control_height,
        );
        let history_retention_top = history_check_top + control_height + scaled(8, dpi);
        move_settings_control(
            state.query_history_retention_label,
            margin,
            history_retention_top,
            content_width - scaled(250, dpi),
            control_height,
        );
        move_settings_control(
            state.query_history_retention_combo,
            width - margin - scaled(232, dpi),
            history_retention_top,
            scaled(232, dpi),
            control_height,
        );
        let clear_history_top = history_retention_top + control_height + scaled(8, dpi);
        move_settings_control(
            state.clear_history_button,
            margin,
            clear_history_top,
            content_width,
            control_height,
        );
        let macro_list_top = clear_history_top + control_height + scaled(16, dpi);
        let macro_list_height = scaled(96, dpi);
        move_settings_control(
            state.macro_list,
            margin,
            macro_list_top,
            content_width,
            macro_list_height,
        );
        let macro_edit_top = macro_list_top + macro_list_height + scaled(8, dpi);
        let macro_name_width = scaled(180, dpi);
        move_settings_control(
            state.macro_name_edit,
            margin,
            macro_edit_top,
            macro_name_width,
            control_height,
        );
        move_settings_control(
            state.macro_expansion_edit,
            margin + macro_name_width + scaled(8, dpi),
            macro_edit_top,
            content_width - macro_name_width - scaled(224, dpi),
            control_height,
        );
        move_settings_control(
            state.macro_add,
            width - margin - scaled(212, dpi),
            macro_edit_top,
            scaled(104, dpi),
            control_height,
        );
        move_settings_control(
            state.macro_remove,
            width - margin - scaled(104, dpi),
            macro_edit_top,
            scaled(104, dpi),
            control_height,
        );
        let appearance_label_top = macro_edit_top + control_height + scaled(16, dpi);
        move_settings_control(
            state.appearance_label,
            margin,
            appearance_label_top,
            content_width,
            scaled(28, dpi),
        );
        let appearance_control_top = appearance_label_top + scaled(32, dpi);
        move_settings_control(
            state.appearance_combo,
            margin,
            appearance_control_top,
            scaled(232, dpi),
            control_height,
        );
        move_settings_control(
            state.density_combo,
            width - margin - scaled(232, dpi),
            appearance_control_top,
            scaled(232, dpi),
            control_height,
        );
        move_settings_control(
            state.reduced_motion_check,
            margin,
            appearance_control_top + control_height + scaled(8, dpi),
            content_width,
            control_height,
        );
        let roots_label_top = appearance_control_top + control_height * 2 + scaled(16, dpi);
        move_settings_control(
            state.roots_label,
            margin,
            roots_label_top,
            content_width,
            scaled(24, dpi),
        );
        move_settings_control(
            state.roots_list,
            margin,
            roots_label_top + scaled(28, dpi),
            content_width,
            roots_height,
        );
        let root_button_top = roots_label_top + scaled(28, dpi) + roots_height + scaled(8, dpi);
        for (width, id) in root_button_widths.into_iter().zip([
            SETTINGS_ROOT_TOGGLE,
            SETTINGS_ROOT_RECONCILE,
            SETTINGS_ROOT_RESCAN,
            SETTINGS_ROOT_REMOVE,
        ]) {
            let hwnd = Win::GetDlgItem(state.hwnd, id);
            move_settings_control(hwnd, button_x, root_button_top, width, control_height);
            button_x += width + scaled(8, dpi);
        }
        let root_edit_top = root_button_top + control_height + scaled(8, dpi);
        move_settings_control(
            state.root_edit,
            margin,
            root_edit_top,
            root_edit_width,
            control_height,
        );
        move_settings_control(
            Win::GetDlgItem(state.hwnd, SETTINGS_ROOT_BROWSE),
            margin + root_edit_width + scaled(8, dpi),
            root_edit_top,
            scaled(92, dpi),
            control_height,
        );
        move_settings_control(
            Win::GetDlgItem(state.hwnd, SETTINGS_ROOT_ADD),
            width - margin - scaled(100, dpi),
            root_edit_top,
            scaled(100, dpi),
            control_height,
        );
        let excludes_label_top = root_edit_top + control_height + scaled(16, dpi);
        move_settings_control(
            state.excludes_label,
            margin,
            excludes_label_top,
            content_width,
            scaled(24, dpi),
        );
        let excludes_top = excludes_label_top + scaled(28, dpi);
        move_settings_control(
            state.excludes_list,
            margin,
            excludes_top,
            content_width,
            excludes_height,
        );
        let exclude_edit_top = excludes_top + excludes_height + scaled(8, dpi);
        move_settings_control(
            state.exclude_edit,
            margin,
            exclude_edit_top,
            exclude_edit_width,
            control_height,
        );
        move_settings_control(
            Win::GetDlgItem(state.hwnd, SETTINGS_EXCLUDE_ADD),
            margin + exclude_edit_width + scaled(8, dpi),
            exclude_edit_top,
            scaled(102, dpi),
            control_height,
        );
        move_settings_control(
            Win::GetDlgItem(state.hwnd, SETTINGS_EXCLUDE_REMOVE),
            width - margin - scaled(102, dpi),
            exclude_edit_top,
            scaled(102, dpi),
            control_height,
        );
        let hotkey_label_top = exclude_edit_top + control_height + scaled(16, dpi);
        move_settings_control(
            state.hotkey_label,
            margin,
            hotkey_label_top,
            content_width,
            scaled(24, dpi),
        );
        let hotkey_value_top = hotkey_label_top + scaled(28, dpi);
        move_settings_control(
            state.hotkey_value,
            margin,
            hotkey_value_top,
            content_width - scaled(228, dpi),
            control_height,
        );
        move_settings_control(
            Win::GetDlgItem(state.hwnd, SETTINGS_HOTKEY_CAPTURE),
            margin + content_width - scaled(228, dpi) + scaled(8, dpi),
            hotkey_value_top,
            scaled(104, dpi),
            control_height,
        );
        move_settings_control(
            Win::GetDlgItem(state.hwnd, SETTINGS_HOTKEY_RESET),
            width - margin - scaled(104, dpi),
            hotkey_value_top,
            scaled(104, dpi),
            control_height,
        );
        let duplicate_top = hotkey_value_top + control_height + scaled(16, dpi);
        move_settings_control(
            state.duplicate_label,
            margin,
            duplicate_top,
            content_width - scaled(250, dpi),
            control_height,
        );
        move_settings_control(
            state.duplicate_combo,
            width - margin - scaled(232, dpi),
            duplicate_top,
            scaled(232, dpi),
            control_height,
        );
        move_settings_control(
            state.duplicate_edit,
            width - margin - scaled(232, dpi),
            duplicate_top + control_height + scaled(8, dpi),
            scaled(232, dpi),
            control_height,
        );
        let terminal_top =
            duplicate_top + control_height + scaled(8, dpi) + control_height + scaled(16, dpi);
        move_settings_control(
            state.terminal_label,
            margin,
            terminal_top,
            content_width - scaled(250, dpi),
            control_height,
        );
        move_settings_control(
            state.terminal_combo,
            width - margin - scaled(232, dpi),
            terminal_top,
            scaled(232, dpi),
            control_height,
        );
        let terminal_edit_top = terminal_top + control_height + scaled(8, dpi);
        move_settings_control(
            state.terminal_edit,
            margin,
            terminal_edit_top,
            content_width - scaled(190, dpi),
            control_height,
        );
        move_settings_control(
            state.terminal_test,
            width - margin - scaled(182, dpi),
            terminal_edit_top,
            scaled(182, dpi),
            control_height,
        );
        let search_label_top = terminal_edit_top + control_height + scaled(16, dpi);
        move_settings_control(
            state.search_label,
            margin,
            search_label_top,
            content_width,
            scaled(28, dpi),
        );
        move_settings_control(
            state.scope_label,
            margin,
            search_label_top + scaled(34, dpi),
            scaled(184, dpi),
            control_height,
        );
        move_settings_control(
            state.scope_combo,
            margin + scaled(184, dpi),
            search_label_top + scaled(34, dpi),
            content_width - scaled(184, dpi),
            control_height,
        );
        move_settings_control(
            state.fuzzy_check,
            margin,
            search_label_top + scaled(34, dpi) + control_height + scaled(8, dpi),
            content_width,
            control_height,
        );
        move_settings_control(
            state.semantic_check,
            margin,
            search_label_top + scaled(34, dpi) + control_height * 2 + scaled(8, dpi),
            content_width,
            control_height,
        );
        move_settings_control(
            state.hidden_check,
            margin,
            search_label_top + scaled(34, dpi) + control_height * 3 + scaled(8, dpi),
            content_width,
            control_height,
        );
        move_settings_control(
            state.duplicate_badge_check,
            margin,
            search_label_top + scaled(34, dpi) + control_height * 4 + scaled(8, dpi),
            content_width,
            control_height,
        );
        move_settings_control(
            state.native_context_menu_check,
            margin,
            search_label_top + scaled(34, dpi) + control_height * 5 + scaled(8, dpi),
            content_width,
            control_height,
        );
        let performance_label_top =
            search_label_top + scaled(34, dpi) + control_height * 6 + scaled(16, dpi);
        let performance_control_top = performance_label_top + scaled(32, dpi);
        move_settings_control(
            state.performance_label,
            margin,
            performance_label_top,
            content_width,
            scaled(28, dpi),
        );
        move_settings_control(
            state.index_mode_combo,
            width - margin - scaled(232, dpi),
            performance_control_top,
            scaled(232, dpi),
            control_height,
        );
        move_settings_control(
            state.performance_status,
            margin,
            performance_control_top,
            content_width - scaled(250, dpi),
            control_height,
        );
        let diagnostics_top = performance_control_top + control_height + scaled(16, dpi);
        move_settings_control(
            state.diagnostics_label,
            margin,
            diagnostics_top,
            content_width,
            scaled(28, dpi),
        );
        let diagnostics_list_top = diagnostics_top + scaled(32, dpi);
        move_settings_control(
            state.diagnostics_list,
            margin,
            diagnostics_list_top,
            content_width,
            scaled(148, dpi),
        );
        let index_control_top = diagnostics_list_top + scaled(148, dpi) + scaled(8, dpi);
        move_settings_control(
            Win::GetDlgItem(state.hwnd, SETTINGS_INDEX_CONTROL),
            margin,
            index_control_top,
            content_width,
            control_height,
        );
        move_settings_control(
            Win::GetDlgItem(state.hwnd, SETTINGS_DIAGNOSTICS_REBUILD),
            margin,
            index_control_top + control_height + scaled(8, dpi),
            (content_width - scaled(8, dpi)) / 2,
            control_height,
        );
        move_settings_control(
            Win::GetDlgItem(state.hwnd, SETTINGS_DIAGNOSTICS_EXPORT),
            margin + (content_width - scaled(8, dpi)) / 2 + scaled(8, dpi),
            index_control_top + control_height + scaled(8, dpi),
            (content_width - scaled(8, dpi)) / 2,
            control_height,
        );
        move_settings_control(
            state.status,
            margin,
            index_control_top + control_height * 3 + scaled(24, dpi),
            content_width,
            scaled(24, dpi),
        );
    }
}

unsafe extern "system" fn settings_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == Win::WM_CREATE {
        return 0;
    }
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let state = unsafe { &mut *state_ptr };
    match message {
        Win::WM_SIZE => {
            unsafe { layout_settings(state_ptr) };
            0
        }
        Win::WM_ERASEBKGND => {
            let hdc = wparam as HDC;
            if !hdc.is_null() {
                let mut rect = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                unsafe { GetClientRect(hwnd, &mut rect) };
                unsafe { FillRect(hdc, &rect, state.background) };
            }
            1
        }
        Win::WM_DPICHANGED => {
            if lparam != 0 {
                let suggested = lparam as *const RECT;
                unsafe {
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        (*suggested).left,
                        (*suggested).top,
                        (*suggested).right - (*suggested).left,
                        (*suggested).bottom - (*suggested).top,
                        SWP_NOZORDER,
                    );
                }
            }
            let dpi = unsafe { GetDpiForWindow(hwnd) as i32 }.max(BASE_DPI);
            unsafe { DeleteObject(state.font) };
            unsafe { DeleteObject(state.title_font) };
            state.font = create_font(dpi, FONT_BODY_DP, false);
            state.title_font = create_font(dpi, FONT_TITLE_DP, true);
            unsafe { set_settings_font(state_ptr) };
            unsafe { layout_settings(state_ptr) };
            0
        }
        Win::WM_CTLCOLORSTATIC => {
            let hdc = wparam as HDC;
            unsafe {
                SetBkMode(hdc, TRANSPARENT as i32);
                SetTextColor(hdc, state.palette.text);
            }
            state.background as LRESULT
        }
        Win::WM_CTLCOLOREDIT | Win::WM_CTLCOLORLISTBOX => {
            let hdc = wparam as HDC;
            unsafe {
                SetBkMode(hdc, TRANSPARENT as i32);
                SetTextColor(hdc, state.palette.text);
                SetBkColor(hdc, state.palette.field);
            }
            state.field_brush as LRESULT
        }
        Win::WM_SETTINGCHANGE => {
            if state.appearance_mode == AppearanceMode::System {
                let palette = Palette::resolve(AppearanceMode::System, system_prefers_dark());
                if palette != state.palette {
                    state.palette = palette;
                    unsafe { DeleteObject(state.background) };
                    state.background = unsafe { CreateSolidBrush(palette.background) };
                    unsafe { DeleteObject(state.field_brush) };
                    state.field_brush = unsafe { CreateSolidBrush(palette.field) };
                    unsafe { InvalidateRect(hwnd, std::ptr::null(), 1) };
                }
            }
            0
        }
        Win::WM_COMMAND => unsafe { handle_settings_command(state, wparam, lparam) },
        Win::WM_KEYDOWN if state.capturing_hotkey => {
            unsafe { handle_hotkey_capture(state, wparam as u16) };
            0
        }
        Win::WM_KILLFOCUS if state.capturing_hotkey => {
            state.capturing_hotkey = false;
            set_hotkey_display(state, hotkey_capture_label(false, Some(&state.hotkey)));
            set_settings_status(state, "快捷键捕获已取消");
            0
        }
        APP_SETTINGS_REFRESH => {
            let _ = state.tx.try_send(WorkerJob::SettingsLoad);
            0
        }
        APP_SETTINGS_DATA => {
            let payload = lparam as *mut SettingsOutcome;
            if !payload.is_null() {
                let outcome = unsafe { Box::from_raw(payload) };
                unsafe { set_settings_items(state, &outcome) };
            }
            0
        }
        Win::WM_SYSCOMMAND if (wparam & 0xFFF0) == Win::SC_CLOSE as usize => {
            unsafe { ShowWindow(hwnd, SW_HIDE) };
            0
        }
        Win::WM_DESTROY => {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            unsafe {
                DeleteObject(state.font);
                DeleteObject(state.title_font);
                DeleteObject(state.background);
                DeleteObject(state.field_brush);
            }
            let _ = unsafe { Box::from_raw(state_ptr) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

unsafe fn set_settings_font(state_ptr: *mut SettingsState) {
    let state = unsafe { &mut *state_ptr };
    for hwnd in [
        state.roots_list,
        state.excludes_list,
        state.root_edit,
        state.exclude_edit,
        state.hotkey_value,
        state.duplicate_combo,
        state.duplicate_edit,
        state.terminal_combo,
        state.terminal_edit,
        state.terminal_test,
        state.general_label,
        state.startup_check,
        state.query_label,
        state.query_combo,
        state.language_label,
        state.language_combo,
        state.open_label,
        state.open_combo,
        state.query_history_check,
        state.query_history_retention_label,
        state.query_history_retention_combo,
        state.clear_history_button,
        state.appearance_combo,
        state.density_combo,
        state.reduced_motion_check,
        state.fuzzy_check,
        state.semantic_check,
        state.hidden_check,
        state.scope_label,
        state.scope_combo,
        state.duplicate_badge_check,
        state.native_context_menu_check,
        state.performance_label,
        state.index_mode_combo,
        state.performance_status,
        state.index_control,
        state.status,
        state.title,
        state.roots_label,
        state.excludes_label,
        state.hotkey_label,
        state.duplicate_label,
        state.terminal_label,
    ] {
        unsafe { Win::SendMessageW(hwnd, Win::WM_SETFONT, state.font as WPARAM, 1) };
    }
    unsafe { Win::SendMessageW(state.title, Win::WM_SETFONT, state.title_font as WPARAM, 1) };
    unsafe {
        Win::SendMessageW(
            state.general_label,
            Win::WM_SETFONT,
            state.title_font as WPARAM,
            1,
        )
    };
    unsafe {
        Win::SendMessageW(
            state.appearance_label,
            Win::WM_SETFONT,
            state.title_font as WPARAM,
            1,
        )
    };
    unsafe {
        Win::SendMessageW(
            state.privacy_label,
            Win::WM_SETFONT,
            state.title_font as WPARAM,
            1,
        )
    };
    unsafe {
        Win::SendMessageW(
            state.search_label,
            Win::WM_SETFONT,
            state.title_font as WPARAM,
            1,
        )
    };
    for id in [
        SETTINGS_ROOT_TOGGLE,
        SETTINGS_ROOT_RECONCILE,
        SETTINGS_ROOT_RESCAN,
        SETTINGS_ROOT_REMOVE,
        SETTINGS_ROOT_BROWSE,
        SETTINGS_ROOT_ADD,
        SETTINGS_EXCLUDE_ADD,
        SETTINGS_EXCLUDE_REMOVE,
        SETTINGS_HOTKEY_CAPTURE,
        SETTINGS_HOTKEY_RESET,
        SETTINGS_INDEX_CONTROL,
        SETTINGS_CLEAR_NOTES,
        SETTINGS_CLEAR_BOOKMARKS,
        SETTINGS_CLEAR_PREVIEW_CACHE,
        SETTINGS_CLEAR_HISTORY,
    ] {
        let hwnd = unsafe { Win::GetDlgItem(state.hwnd, id) };
        unsafe { Win::SendMessageW(hwnd, Win::WM_SETFONT, state.font as WPARAM, 1) };
    }
}

fn selected_list_index(list: HWND) -> Option<usize> {
    let selected = unsafe { Win::SendMessageW(list, LB_GETCURSEL, 0, 0) };
    usize::try_from(selected).ok()
}

fn full_search_selected_indices(list: &HWND) -> Vec<usize> {
    let count = unsafe { Win::SendMessageW(*list, LB_GETSELCOUNT, 0, 0) };
    let count = usize::try_from(count).unwrap_or(0).min(TOP_K);
    if count == 0 {
        return Vec::new();
    }
    let mut indices = vec![0i32; count];
    let copied =
        unsafe { Win::SendMessageW(*list, LB_GETSELITEMS, count, indices.as_mut_ptr() as LPARAM) };
    let copied = usize::try_from(copied).unwrap_or(0).min(count);
    indices
        .into_iter()
        .take(copied)
        .filter_map(|index| usize::try_from(index).ok())
        .collect()
}

fn set_full_search_list_selection(state: &mut FullSearchState, index: usize) {
    unsafe {
        Win::SendMessageW(state.list, LB_SETSEL, 0, -1);
        if index < state.hits.len() {
            Win::SendMessageW(state.list, LB_SETSEL, 1, index as LPARAM);
        }
    }
    unsafe { Win::SendMessageW(state.list, LB_SETTOPINDEX, index.saturating_sub(4), 0) };
}

fn settings_root_label(root: &RootInfo, status: &IndexStatus, text: &SettingsText) -> String {
    let root_status = status.roots.iter().find(|item| item.id == root.id);
    let enabled = if root.enabled { "✓" } else { "⏸" };
    let mut label = match root_status {
        Some(item) => format!(
            "{enabled} {} · {} {} · {}",
            root.path,
            item.indexed_files,
            text.root_files,
            if item.watcher_alive {
                text.root_watching
            } else {
                text.root_watch_interrupted
            }
        ),
        None => format!("{enabled} {} · {}", root.path, text.root_status_unknown),
    };
    if root_status.is_some_and(|item| item.offline) {
        label.push_str(&format!(" · {}", text.root_offline));
    }
    if let Some(item) = root_status
        && item.permission_denied_skipped > 0
    {
        label.push_str(&format!(
            " · {} {}",
            text.root_acl_skipped, item.permission_denied_skipped
        ));
    }
    label
}

fn validate_scan_path(value: &str) -> Result<&str, &'static str> {
    let value = value.trim();
    if value.is_empty() {
        return Err("路径不能为空");
    }
    if value.chars().count() > ps_ipc::messages::MAX_PATH_LEN || value.contains('\0') {
        return Err("路径过长");
    }
    if !Path::new(value).is_absolute() {
        return Err("扫描路径必须是绝对路径");
    }
    Ok(value)
}

fn validate_exclude_rule(value: &str) -> Result<&str, &'static str> {
    let value = value.trim();
    if value.is_empty() {
        return Err("排除规则不能为空");
    }
    if value.chars().count() > ps_ipc::messages::MAX_PATH_LEN || value.contains('\0') {
        return Err("排除规则过长");
    }
    Ok(value)
}

unsafe fn set_settings_items(state: &mut SettingsState, outcome: &SettingsOutcome) {
    state.index_paused = outcome.status.paused;
    state.index_mode = outcome.status.index_mode;
    state.include_hidden = outcome.status.include_hidden;
    state.roots = outcome
        .roots
        .iter()
        .take(ps_ipc::messages::MAX_ROOTS)
        .cloned()
        .collect();
    state.excludes = outcome
        .status
        .exclude_dirs
        .iter()
        .take(ps_ipc::messages::MAX_EXCLUDE_RULES)
        .cloned()
        .collect();
    state.models = outcome.models.clone();
    state.capabilities = outcome
        .capabilities
        .iter()
        .take(DIAGNOSTICS_MAX_CAPABILITIES)
        .cloned()
        .collect();
    unsafe { Win::SendMessageW(state.roots_list, LB_RESETCONTENT, 0, 0) };
    unsafe { Win::SendMessageW(state.excludes_list, LB_RESETCONTENT, 0, 0) };
    let text = settings_text(state.language);
    for root in &state.roots {
        let row = settings_root_label(root, &outcome.status, &text);
        let wide = wide_utf16(&row);
        unsafe { Win::SendMessageW(state.roots_list, LB_ADDSTRING, 0, wide.as_ptr() as LPARAM) };
    }
    for rule in &state.excludes {
        let wide = wide_utf16(rule);
        unsafe {
            Win::SendMessageW(
                state.excludes_list,
                LB_ADDSTRING,
                0,
                wide.as_ptr() as LPARAM,
            )
        };
    }
    unsafe { Win::SendMessageW(state.diagnostics_list, LB_RESETCONTENT, 0, 0) };
    for row in &diagnostics_rows(&state.models, &state.capabilities, &text) {
        let wide = wide_utf16(row);
        unsafe {
            Win::SendMessageW(
                state.diagnostics_list,
                LB_ADDSTRING,
                0,
                wide.as_ptr() as LPARAM,
            )
        };
    }
    let message = if let Some(error) = &outcome.error {
        format!("设置载入失败：{error}")
    } else if let Some(notice) = &outcome.notice {
        notice.clone()
    } else if state.roots.is_empty() {
        "尚未添加扫描位置".to_owned()
    } else {
        "索引设置已更新".to_owned()
    };
    set_settings_status(state, &message);
    let text = wide_utf16(index_control_label(
        state.index_paused,
        settings_text(state.language),
    ));
    unsafe {
        Win::SetWindowTextW(
            Win::GetDlgItem(state.hwnd, SETTINGS_INDEX_CONTROL),
            text.as_ptr(),
        )
    };
    let performance = wide_utf16(&performance_status_text(
        &outcome.status,
        &settings_text(state.language),
    ));
    unsafe {
        Win::SetWindowTextW(state.performance_status, performance.as_ptr());
        Win::SendMessageW(
            state.index_mode_combo,
            Win::CB_SETCURSEL,
            index_mode_index(state.index_mode),
            0,
        );
    }
    unsafe {
        Win::SendMessageW(
            state.hidden_check,
            Win::BM_SETCHECK,
            usize::from(state.include_hidden),
            0,
        )
    };
}

fn set_settings_status(state: &mut SettingsState, message: &str) {
    let english = settings_text(state.language).english;
    let message = localized_settings_status(message, english);
    let wide = wide_utf16(&message);
    unsafe { Win::SetWindowTextW(state.status, wide.as_ptr()) };
}

fn localized_settings_status(message: &str, english: bool) -> Cow<'_, str> {
    if !english {
        return Cow::Borrowed(message);
    }
    let exact = match message {
        "设置保存失败" => "Settings save failed",
        "重复文件悬停展开已更新" => "Duplicate hover expansion updated",
        "快捷键捕获已取消" => "Hotkey capture cancelled",
        "搜索设置已更新" => "Search settings updated",
        "默认搜索范围已更新" => "Default search scope updated",
        "重复文件数量 badge 设置已更新" => "Duplicate badge setting updated",
        "正在更新隐藏文件索引策略…" => "Updating hidden-file indexing policy…",
        "操作队列已满" => "Operation queue is full",
        "开机启动设置已更新" => "Startup setting updated",
        "开机启动设置失败" => "Startup setting failed",
        "外观已更新" => "Appearance updated",
        "界面密度已更新" => "UI density updated",
        "动画设置已更新" => "Animation setting updated",
        "唤起行为已更新" => "Launch behavior updated",
        "默认打开方式已更新" => "Default open action updated",
        "索引策略已更新" => "Indexing policy updated",
        "正在更新扫描位置…" => "Updating scan locations…",
        "正在重新同步扫描位置…" => "Re-syncing scan locations…",
        "已请求完整重扫…" => "Full re-scan requested…",
        "正在移除扫描位置（不删除文件）…" => {
            "Removing scan location (files are not deleted)…"
        }
        "正在添加扫描位置…" => "Adding scan location…",
        "排除规则数量已达上限" => "Exclude rule limit reached",
        "排除规则已存在" => "Exclude rule already exists",
        "正在更新排除规则…" => "Updating exclude rules…",
        "正在移除排除规则…" => "Removing exclude rule…",
        "正在捕获新的快捷键…" => "Capturing a new hotkey…",
        "已请求重建索引" => "Index rebuild requested",
        "正在清理隐私数据…" => "Clearing private data…",
        "快捷键注册失败，可能已被其他程序占用" => {
            "Hotkey registration failed; it may already be in use"
        }
        "快捷键已更新" => "Hotkey updated",
        "终端偏好已更新" => "Terminal preference updated",
        "正在测试自定义终端…" => "Testing custom terminal…",
        "正在测试终端…" => "Testing terminal…",
        "终端测试已启动" => "Terminal test started",
        "终端命令已保存" => "Terminal command saved",
        "尚未添加扫描位置" => "No scan locations added yet",
        "索引设置已更新" => "Index settings updated",
        "路径不能为空" => "Path cannot be empty",
        "路径过长" => "Path is too long",
        "扫描路径必须是绝对路径" => "Scan path must be absolute",
        "排除规则不能为空" => "Exclude rule cannot be empty",
        "排除规则过长" => "Exclude rule is too long",
        "自定义悬停时长不能为空" => "Custom hover duration cannot be empty",
        "自定义悬停时长需为 100–10000 毫秒" => {
            "Custom hover duration must be 100–10000 ms"
        }
        "快捷键必须包含 Ctrl、Alt、Shift 或 Win" => {
            "Hotkey must include Ctrl, Alt, Shift, or Win"
        }
        "快捷键主键无效" => "Hotkey primary key is invalid",
        "快捷键不能为空" => "Hotkey cannot be empty",
        "快捷键过长" => "Hotkey is too long",
        "快捷键格式无效" => "Hotkey format is invalid",
        "快捷键修饰键无效" => "Hotkey modifier is invalid",
        "快捷键修饰键重复" => "Hotkey modifier is duplicated",
        "启动程序路径必须是绝对路径" => "Startup program path must be absolute",
        "启动程序路径无效或过长" => "Startup program path is invalid or too long",
        "无法更新开机启动" => "Unable to update login startup",
        "无法获取启动程序路径" => "Unable to get startup program path",
        "启动命令过长" => "Startup command is too long",
        "无法序列化设置" => "Unable to serialize settings",
        "无法写入设置" => "Unable to write settings",
        "无法提交设置" => "Unable to commit settings",
        _ => "",
    };
    if !exact.is_empty() {
        return Cow::Borrowed(exact);
    }
    for (chinese, english_prefix) in [
        ("设置载入失败：", "Settings load failed: "),
        ("诊断已导出：", "Diagnostics exported: "),
        ("诊断导出失败：", "Diagnostics export failed: "),
        ("已打开日志目录：", "Opened log directory: "),
        ("打开日志目录失败：", "Failed to open log directory: "),
        ("终端测试失败：", "Terminal test failed: "),
    ] {
        if let Some(rest) = message.strip_prefix(chinese) {
            return Cow::Owned(format!("{english_prefix}{rest}"));
        }
    }
    Cow::Borrowed(message)
}

unsafe fn browse_for_folder(owner: HWND, title: &str) -> Option<PathBuf> {
    let title = wide_utf16(title);
    let mut display_name = [0u16; 260];
    let info = BROWSEINFOW {
        hwndOwner: owner,
        pidlRoot: std::ptr::null_mut(),
        pszDisplayName: display_name.as_mut_ptr(),
        lpszTitle: title.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        lpfn: None,
        lParam: 0,
        iImage: 0,
    };
    let pidl = unsafe { SHBrowseForFolderW(&info) };
    if pidl.is_null() {
        return None;
    }
    let mut path = [0u16; ps_ipc::messages::MAX_PATH_LEN + 1];
    let copied = unsafe { SHGetPathFromIDListW(pidl, path.as_mut_ptr()) };
    unsafe { CoTaskMemFree(pidl.cast()) };
    if copied == 0 {
        return None;
    }
    let length = path
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(path.len());
    Some(PathBuf::from(String::from_utf16_lossy(&path[..length])))
}

unsafe fn handle_settings_command(
    state: &mut SettingsState,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let id = low_i32(wparam as LPARAM);
    let notification = ((wparam >> 16) & 0xFFFF) as i32;
    let sender = lparam as HWND;
    fn appearance_snapshot(
        state: &SettingsState,
        appearance: AppearanceMode,
        density: UiDensity,
        reduced_motion: bool,
    ) -> GuiSettings {
        GuiSettings {
            hotkey: state.hotkey,
            duplicate_hover_ms: state.duplicate_hover_ms,
            appearance,
            density,
            reduced_motion,
            fuzzy: state.fuzzy,
            semantic: state.semantic,
            terminal: state.terminal,
            terminal_command: state.terminal_command.clone(),
            startup: state.startup,
            query_behavior: state.query_behavior,
            default_open: state.default_open,
            native_file_context_menu: state.native_file_context_menu,
            onboarding_completed: state.onboarding_completed,
            ..default_gui_settings()
        }
        .with_search_defaults(state.default_scope, state.duplicate_badge)
        .with_query_history_defaults(
            state.query_history_enabled,
            state.query_history_retention_days,
        )
    }
    if id == SETTINGS_FUZZY_CHECK || id == SETTINGS_SEMANTIC_CHECK {
        let fuzzy = unsafe { Win::SendMessageW(state.fuzzy_check, Win::BM_GETCHECK, 0, 0) != 0 };
        let semantic =
            unsafe { Win::SendMessageW(state.semantic_check, Win::BM_GETCHECK, 0, 0) != 0 };
        let next = GuiSettings {
            hotkey: state.hotkey,
            duplicate_hover_ms: state.duplicate_hover_ms,
            terminal: state.terminal,
            terminal_command: state.terminal_command.clone(),
            fuzzy,
            semantic,
            startup: state.startup,
            query_behavior: state.query_behavior,
            default_open: state.default_open,
            appearance: state.appearance_mode,
            density: state.ui_density,
            reduced_motion: state.reduced_motion,
            native_file_context_menu: state.native_file_context_menu,
            onboarding_completed: state.onboarding_completed,
            ..default_gui_settings()
        }
        .with_search_defaults(state.default_scope, state.duplicate_badge)
        .with_query_history_defaults(
            state.query_history_enabled,
            state.query_history_retention_days,
        );
        if save_gui_settings(&state.settings_path, &next).is_ok() {
            state.fuzzy = fuzzy;
            state.semantic = semantic;
            set_settings_status(state, "搜索设置已更新");
            unsafe {
                PostMessageW(
                    state.main,
                    APP_SEARCH_OPTIONS_APPLIED,
                    usize::from(fuzzy) | (usize::from(semantic) << 1),
                    0,
                )
            };
        } else {
            unsafe {
                Win::SendMessageW(
                    state.fuzzy_check,
                    Win::BM_SETCHECK,
                    usize::from(state.fuzzy),
                    0,
                );
                Win::SendMessageW(
                    state.semantic_check,
                    Win::BM_SETCHECK,
                    usize::from(state.semantic),
                    0,
                );
            }
            set_settings_status(state, "设置保存失败");
        }
        return 0;
    }
    if id == SETTINGS_SCOPE_COMBO && notification == Win::CBN_SELCHANGE as i32 {
        let selected = unsafe { Win::SendMessageW(state.scope_combo, Win::CB_GETCURSEL, 0, 0) };
        if let Some(scope) =
            DefaultSearchScope::ALL.get(usize::try_from(selected).unwrap_or(usize::MAX))
        {
            let next = GuiSettings {
                hotkey: state.hotkey,
                duplicate_hover_ms: state.duplicate_hover_ms,
                terminal: state.terminal,
                terminal_command: state.terminal_command.clone(),
                fuzzy: state.fuzzy,
                semantic: state.semantic,
                startup: state.startup,
                query_behavior: state.query_behavior,
                default_open: state.default_open,
                appearance: state.appearance_mode,
                density: state.ui_density,
                reduced_motion: state.reduced_motion,
                native_file_context_menu: state.native_file_context_menu,
                onboarding_completed: state.onboarding_completed,
                ..default_gui_settings()
            }
            .with_search_defaults(*scope, state.duplicate_badge)
            .with_query_history_defaults(
                state.query_history_enabled,
                state.query_history_retention_days,
            );
            if save_gui_settings(&state.settings_path, &next).is_ok() {
                state.default_scope = *scope;
                set_settings_status(state, "默认搜索范围已更新");
                unsafe { PostMessageW(state.main, APP_SEARCH_SCOPE_APPLIED, scope.index(), 0) };
            } else {
                unsafe {
                    Win::SendMessageW(
                        state.scope_combo,
                        Win::CB_SETCURSEL,
                        state.default_scope.index(),
                        0,
                    )
                };
                set_settings_status(state, "设置保存失败");
            }
        }
        return 0;
    }
    if id == SETTINGS_DUPLICATE_BADGE_CHECK {
        let enabled =
            unsafe { Win::SendMessageW(state.duplicate_badge_check, Win::BM_GETCHECK, 0, 0) != 0 };
        let next = GuiSettings {
            hotkey: state.hotkey,
            duplicate_hover_ms: state.duplicate_hover_ms,
            terminal: state.terminal,
            terminal_command: state.terminal_command.clone(),
            fuzzy: state.fuzzy,
            semantic: state.semantic,
            startup: state.startup,
            query_behavior: state.query_behavior,
            default_open: state.default_open,
            appearance: state.appearance_mode,
            density: state.ui_density,
            reduced_motion: state.reduced_motion,
            native_file_context_menu: state.native_file_context_menu,
            onboarding_completed: state.onboarding_completed,
            ..default_gui_settings()
        }
        .with_search_defaults(state.default_scope, enabled)
        .with_query_history_defaults(
            state.query_history_enabled,
            state.query_history_retention_days,
        );
        if save_gui_settings(&state.settings_path, &next).is_ok() {
            state.duplicate_badge = enabled;
            set_settings_status(state, "重复文件数量 badge 设置已更新");
            unsafe {
                PostMessageW(
                    state.main,
                    APP_DUPLICATE_BADGE_APPLIED,
                    usize::from(enabled),
                    0,
                )
            };
        } else {
            unsafe {
                Win::SendMessageW(
                    state.duplicate_badge_check,
                    Win::BM_SETCHECK,
                    usize::from(state.duplicate_badge),
                    0,
                )
            };
            set_settings_status(state, "设置保存失败");
        }
        return 0;
    }
    if id == SETTINGS_NATIVE_CONTEXT_CHECK {
        let enabled = unsafe {
            Win::SendMessageW(state.native_context_menu_check, Win::BM_GETCHECK, 0, 0) != 0
        };
        let next = GuiSettings {
            hotkey: state.hotkey,
            duplicate_hover_ms: state.duplicate_hover_ms,
            terminal: state.terminal,
            terminal_command: state.terminal_command.clone(),
            fuzzy: state.fuzzy,
            semantic: state.semantic,
            startup: state.startup,
            query_behavior: state.query_behavior,
            default_open: state.default_open,
            appearance: state.appearance_mode,
            density: state.ui_density,
            reduced_motion: state.reduced_motion,
            native_file_context_menu: enabled,
            onboarding_completed: state.onboarding_completed,
            ..default_gui_settings()
        }
        .with_search_defaults(state.default_scope, state.duplicate_badge)
        .with_query_history_defaults(
            state.query_history_enabled,
            state.query_history_retention_days,
        );
        if save_gui_settings(&state.settings_path, &next).is_ok() {
            state.native_file_context_menu = enabled;
            set_settings_status(state, "系统右键菜单设置已更新");
            unsafe {
                PostMessageW(
                    state.main,
                    APP_NATIVE_CONTEXT_MENU_APPLIED,
                    usize::from(enabled),
                    0,
                )
            };
        } else {
            unsafe {
                Win::SendMessageW(
                    state.native_context_menu_check,
                    Win::BM_SETCHECK,
                    usize::from(state.native_file_context_menu),
                    0,
                )
            };
            set_settings_status(state, "设置保存失败");
        }
        return 0;
    }
    if id == SETTINGS_HIDDEN_CHECK {
        let enabled = unsafe { Win::SendMessageW(state.hidden_check, Win::BM_GETCHECK, 0, 0) != 0 };
        if state
            .tx
            .try_send(WorkerJob::SettingsControl(IndexAction::SetIncludeHidden(
                enabled,
            )))
            .is_ok()
        {
            state.include_hidden = enabled;
            set_settings_status(state, "正在更新隐藏文件索引策略…");
        } else {
            unsafe {
                Win::SendMessageW(
                    state.hidden_check,
                    Win::BM_SETCHECK,
                    usize::from(state.include_hidden),
                    0,
                )
            };
            set_settings_status(state, "操作队列已满");
        }
        return 0;
    }
    if id == SETTINGS_HISTORY_CHECK {
        let enabled =
            unsafe { Win::SendMessageW(state.query_history_check, Win::BM_GETCHECK, 0, 0) != 0 };
        let mut next = appearance_snapshot(
            state,
            state.appearance_mode,
            state.ui_density,
            state.reduced_motion,
        );
        next.language = state.language;
        next.query_history_enabled = enabled;
        next.query_history_retention_days = state.query_history_retention_days;
        if save_gui_settings(&state.settings_path, &next).is_ok() {
            state.query_history_enabled = enabled;
            set_settings_status(state, "搜索历史设置已更新");
            unsafe {
                PostMessageW(
                    state.main,
                    APP_QUERY_HISTORY_APPLIED,
                    usize::from(enabled),
                    state.query_history_retention_days as LPARAM,
                )
            };
        } else {
            unsafe {
                Win::SendMessageW(
                    state.query_history_check,
                    Win::BM_SETCHECK,
                    usize::from(state.query_history_enabled),
                    0,
                )
            };
            set_settings_status(state, "设置保存失败");
        }
        return 0;
    }
    if id == SETTINGS_HISTORY_RETENTION_COMBO
        && notification == Win::CBN_SELCHANGE as i32
        && std::ptr::eq(sender, state.query_history_retention_combo)
    {
        let selected = unsafe {
            Win::SendMessageW(state.query_history_retention_combo, Win::CB_GETCURSEL, 0, 0)
        };
        if let Some(index) = usize::try_from(selected).ok()
            && let Some(days) = QUERY_HISTORY_RETENTION_OPTIONS_DAYS.get(index)
        {
            let mut next = appearance_snapshot(
                state,
                state.appearance_mode,
                state.ui_density,
                state.reduced_motion,
            );
            next.language = state.language;
            next.query_history_retention_days = *days;
            if save_gui_settings(&state.settings_path, &next).is_ok() {
                state.query_history_retention_days = *days;
                set_settings_status(state, "搜索历史保留时间已更新");
                unsafe {
                    PostMessageW(
                        state.main,
                        APP_QUERY_HISTORY_APPLIED,
                        usize::from(state.query_history_enabled),
                        i64::from(*days) as LPARAM,
                    )
                };
                if !state.main.is_null() {
                    let main_state = GetWindowLongPtrW(state.main, GWLP_USERDATA) as *mut AppState;
                    if !main_state.is_null() {
                        let full_search = unsafe { (*main_state).full_search };
                        if !full_search.is_null() {
                            unsafe {
                                PostMessageW(
                                    full_search,
                                    APP_FULL_SEARCH_APPEARANCE_APPLIED,
                                    state.appearance_mode.index(),
                                    0,
                                )
                            };
                        }
                    }
                }
            } else {
                unsafe {
                    Win::SendMessageW(
                        state.query_history_retention_combo,
                        Win::CB_SETCURSEL,
                        QUERY_HISTORY_RETENTION_OPTIONS_DAYS
                            .iter()
                            .position(|value| *value == state.query_history_retention_days)
                            .unwrap_or(1),
                        0,
                    )
                };
                set_settings_status(state, "设置保存失败");
            }
        }
        return 0;
    }
    if id == SETTINGS_CLEAR_HISTORY {
        if save_query_history(&state.query_history_path, &[]).is_ok() {
            set_settings_status(state, "搜索历史已清空");
            unsafe { PostMessageW(state.main, APP_QUERY_HISTORY_CLEARED, 0, 0) };
        } else {
            set_settings_status(state, "搜索历史清空失败");
        }
        return 0;
    }
    if id == SETTINGS_MACRO_ADD {
        unsafe { add_query_macro(std::ptr::from_mut(state)) };
        return 0;
    }
    if id == SETTINGS_MACRO_REMOVE {
        unsafe { remove_query_macro(std::ptr::from_mut(state)) };
        return 0;
    }
    if id == SETTINGS_STARTUP_CHECK {
        let enabled =
            unsafe { Win::SendMessageW(state.startup_check, Win::BM_GETCHECK, 0, 0) != 0 };
        if set_login_startup(enabled).is_ok() {
            let next = GuiSettings {
                hotkey: state.hotkey,
                duplicate_hover_ms: state.duplicate_hover_ms,
                terminal: state.terminal,
                terminal_command: state.terminal_command.clone(),
                fuzzy: state.fuzzy,
                semantic: state.semantic,
                startup: enabled,
                query_behavior: state.query_behavior,
                default_open: state.default_open,
                appearance: state.appearance_mode,
                density: state.ui_density,
                reduced_motion: state.reduced_motion,
                native_file_context_menu: state.native_file_context_menu,
                onboarding_completed: state.onboarding_completed,
                ..default_gui_settings()
            }
            .with_search_defaults(state.default_scope, state.duplicate_badge)
            .with_query_history_defaults(
                state.query_history_enabled,
                state.query_history_retention_days,
            );
            if save_gui_settings(&state.settings_path, &next).is_ok() {
                state.startup = enabled;
                set_settings_status(state, "开机启动设置已更新");
            } else {
                let _ = set_login_startup(!enabled);
                unsafe {
                    Win::SendMessageW(
                        state.startup_check,
                        Win::BM_SETCHECK,
                        usize::from(state.startup),
                        0,
                    )
                };
                set_settings_status(state, "设置保存失败");
            }
        } else {
            unsafe {
                Win::SendMessageW(
                    state.startup_check,
                    Win::BM_SETCHECK,
                    usize::from(state.startup),
                    0,
                )
            };
            set_settings_status(state, "开机启动设置失败");
        }
        return 0;
    }
    if id == SETTINGS_APPEARANCE_COMBO
        && notification == Win::CBN_SELCHANGE as i32
        && std::ptr::eq(sender, state.appearance_combo)
    {
        let selected =
            unsafe { Win::SendMessageW(state.appearance_combo, Win::CB_GETCURSEL, 0, 0) };
        if let Some(index) = usize::try_from(selected).ok()
            && let Some(mode) = AppearanceMode::ALL.get(index)
        {
            let next = appearance_snapshot(state, *mode, state.ui_density, state.reduced_motion);
            if save_gui_settings(&state.settings_path, &next).is_ok() {
                state.appearance_mode = *mode;
                set_settings_status(state, "外观已更新");
                unsafe {
                    PostMessageW(
                        state.main,
                        APP_APPEARANCE_APPLIED,
                        mode.index()
                            | state.ui_density.index() << 4
                            | usize::from(state.reduced_motion) << 8,
                        0,
                    )
                };
            } else {
                unsafe {
                    Win::SendMessageW(
                        state.appearance_combo,
                        Win::CB_SETCURSEL,
                        state.appearance_mode.index(),
                        0,
                    )
                };
                set_settings_status(state, "设置保存失败");
            }
        }
        return 0;
    }
    if id == SETTINGS_DENSITY_COMBO
        && notification == Win::CBN_SELCHANGE as i32
        && std::ptr::eq(sender, state.density_combo)
    {
        let selected = unsafe { Win::SendMessageW(state.density_combo, Win::CB_GETCURSEL, 0, 0) };
        if let Some(index) = usize::try_from(selected).ok()
            && let Some(density) = UiDensity::ALL.get(index)
        {
            let next =
                appearance_snapshot(state, state.appearance_mode, *density, state.reduced_motion);
            if save_gui_settings(&state.settings_path, &next).is_ok() {
                state.ui_density = *density;
                set_settings_status(state, "界面密度已更新");
                unsafe {
                    PostMessageW(
                        state.main,
                        APP_APPEARANCE_APPLIED,
                        state.appearance_mode.index()
                            | density.index() << 4
                            | usize::from(state.reduced_motion) << 8,
                        0,
                    )
                };
            } else {
                unsafe {
                    Win::SendMessageW(
                        state.density_combo,
                        Win::CB_SETCURSEL,
                        state.ui_density.index(),
                        0,
                    )
                };
                set_settings_status(state, "设置保存失败");
            }
        }
        return 0;
    }
    if id == SETTINGS_REDUCED_MOTION_CHECK {
        let enabled =
            unsafe { Win::SendMessageW(state.reduced_motion_check, Win::BM_GETCHECK, 0, 0) != 0 };
        let next = appearance_snapshot(state, state.appearance_mode, state.ui_density, enabled);
        if save_gui_settings(&state.settings_path, &next).is_ok() {
            state.reduced_motion = enabled;
            set_settings_status(state, "动画设置已更新");
            unsafe {
                PostMessageW(
                    state.main,
                    APP_APPEARANCE_APPLIED,
                    state.appearance_mode.index()
                        | state.ui_density.index() << 4
                        | usize::from(enabled) << 8,
                    0,
                )
            };
        } else {
            unsafe {
                Win::SendMessageW(
                    state.reduced_motion_check,
                    Win::BM_SETCHECK,
                    usize::from(state.reduced_motion),
                    0,
                )
            };
            set_settings_status(state, "设置保存失败");
        }
        return 0;
    }
    if id == SETTINGS_LANGUAGE_COMBO
        && notification == Win::CBN_SELCHANGE as i32
        && std::ptr::eq(sender, state.language_combo)
    {
        let selected = unsafe { Win::SendMessageW(state.language_combo, Win::CB_GETCURSEL, 0, 0) };
        if let Some(index) = usize::try_from(selected).ok()
            && let Some(language) = UiLanguage::ALL.get(index)
        {
            unsafe { apply_settings_language(state, *language) };
        }
        return 0;
    }
    if id == SETTINGS_QUERY_COMBO
        && notification == Win::CBN_SELCHANGE as i32
        && std::ptr::eq(sender, state.query_combo)
    {
        let selected = unsafe { Win::SendMessageW(state.query_combo, Win::CB_GETCURSEL, 0, 0) };
        if let Some(index) = usize::try_from(selected).ok()
            && let Some(behavior) = LauncherQueryBehavior::ALL.get(index)
        {
            let next = GuiSettings {
                hotkey: state.hotkey,
                duplicate_hover_ms: state.duplicate_hover_ms,
                terminal: state.terminal,
                terminal_command: state.terminal_command.clone(),
                fuzzy: state.fuzzy,
                semantic: state.semantic,
                startup: state.startup,
                query_behavior: *behavior,
                default_open: state.default_open,
                appearance: state.appearance_mode,
                density: state.ui_density,
                reduced_motion: state.reduced_motion,
                native_file_context_menu: state.native_file_context_menu,
                onboarding_completed: state.onboarding_completed,
                ..default_gui_settings()
            }
            .with_search_defaults(state.default_scope, state.duplicate_badge)
            .with_query_history_defaults(
                state.query_history_enabled,
                state.query_history_retention_days,
            );
            if save_gui_settings(&state.settings_path, &next).is_ok() {
                state.query_behavior = *behavior;
                set_settings_status(state, "唤起行为已更新");
                unsafe {
                    PostMessageW(state.main, APP_QUERY_BEHAVIOR_APPLIED, behavior.index(), 0)
                };
            } else {
                unsafe {
                    Win::SendMessageW(
                        state.query_combo,
                        Win::CB_SETCURSEL,
                        state.query_behavior.index(),
                        0,
                    )
                };
                set_settings_status(state, "设置保存失败");
            }
        }
        return 0;
    }
    if id == SETTINGS_OPEN_COMBO
        && notification == Win::CBN_SELCHANGE as i32
        && std::ptr::eq(sender, state.open_combo)
    {
        let selected = unsafe { Win::SendMessageW(state.open_combo, Win::CB_GETCURSEL, 0, 0) };
        if let Some(index) = usize::try_from(selected).ok()
            && let Some(action) = DefaultOpenAction::ALL.get(index)
        {
            let next = GuiSettings {
                hotkey: state.hotkey,
                duplicate_hover_ms: state.duplicate_hover_ms,
                terminal: state.terminal,
                terminal_command: state.terminal_command.clone(),
                fuzzy: state.fuzzy,
                semantic: state.semantic,
                startup: state.startup,
                query_behavior: state.query_behavior,
                default_open: *action,
                appearance: state.appearance_mode,
                density: state.ui_density,
                reduced_motion: state.reduced_motion,
                native_file_context_menu: state.native_file_context_menu,
                onboarding_completed: state.onboarding_completed,
                ..default_gui_settings()
            }
            .with_search_defaults(state.default_scope, state.duplicate_badge)
            .with_query_history_defaults(
                state.query_history_enabled,
                state.query_history_retention_days,
            );
            if save_gui_settings(&state.settings_path, &next).is_ok() {
                state.default_open = *action;
                set_settings_status(state, "默认打开方式已更新");
                unsafe { PostMessageW(state.main, APP_DEFAULT_OPEN_APPLIED, action.index(), 0) };
            } else {
                unsafe {
                    Win::SendMessageW(
                        state.open_combo,
                        Win::CB_SETCURSEL,
                        state.default_open.index(),
                        0,
                    )
                };
                set_settings_status(state, "设置保存失败");
            }
        }
        return 0;
    }
    if id == SETTINGS_INDEX_MODE_COMBO
        && notification == Win::CBN_SELCHANGE as i32
        && std::ptr::eq(sender, state.index_mode_combo)
    {
        let selected =
            unsafe { Win::SendMessageW(state.index_mode_combo, Win::CB_GETCURSEL, 0, 0) };
        let next = usize::try_from(selected)
            .ok()
            .and_then(|index| INDEX_MODES.get(index))
            .copied();
        if let Some(next) = next {
            if state
                .tx
                .try_send(WorkerJob::SettingsControl(IndexAction::SetIndexMode(next)))
                .is_ok()
            {
                state.index_mode = next;
                set_settings_status(state, "索引策略已更新");
            } else {
                unsafe {
                    Win::SendMessageW(
                        state.index_mode_combo,
                        Win::CB_SETCURSEL,
                        index_mode_index(state.index_mode),
                        0,
                    )
                };
                set_settings_status(state, "操作队列已满");
            }
        }
        return 0;
    }
    if id == SETTINGS_DUPLICATE_COMBO
        && notification == Win::CBN_SELCHANGE as i32
        && std::ptr::eq(sender, state.duplicate_combo)
    {
        let selected = unsafe { Win::SendMessageW(state.duplicate_combo, Win::CB_GETCURSEL, 0, 0) };
        if let Ok(index) = usize::try_from(selected) {
            if index == CUSTOM_DUPLICATE_HOVER_INDEX {
                unsafe { apply_duplicate_hover_edit_visibility(state) };
            } else if let Some(value) = DUPLICATE_HOVER_OPTIONS_MS.get(index) {
                unsafe { apply_fixed_duplicate_hover(state, *value) };
            }
        }
        return 0;
    }
    if id == SETTINGS_DUPLICATE_EDIT
        && notification == EN_KILLFOCUS as i32
        && std::ptr::eq(sender, state.duplicate_edit)
    {
        unsafe { apply_custom_duplicate_hover(state) };
        return 0;
    }
    if id == SETTINGS_TERMINAL_COMBO
        && notification == Win::CBN_SELCHANGE as i32
        && std::ptr::eq(sender, state.terminal_combo)
    {
        let selected = unsafe { Win::SendMessageW(state.terminal_combo, Win::CB_GETCURSEL, 0, 0) };
        if let Some(index) = usize::try_from(selected).ok()
            && let Some(preference) = TerminalPreference::ALL.get(index)
        {
            unsafe { apply_terminal_preference(state, *preference) };
        }
        return 0;
    }
    if id == SETTINGS_TERMINAL_EDIT
        && notification == EN_KILLFOCUS as i32
        && std::ptr::eq(sender, state.terminal_edit)
    {
        unsafe { apply_terminal_command(state, false) };
        return 0;
    }
    if notification == Win::BN_CLICKED as i32 {
        match id {
            SETTINGS_ROOT_TOGGLE => {
                if let Some(index) = selected_list_index(state.roots_list)
                    && let Some(root) = state.roots.get(index)
                {
                    let _ = state
                        .tx
                        .try_send(WorkerJob::SettingsRoot(root.id, !root.enabled));
                    set_settings_status(state, "正在更新扫描位置…");
                }
            }
            SETTINGS_ROOT_RECONCILE => {
                if let Some(index) = selected_list_index(state.roots_list)
                    && let Some(root) = state.roots.get(index)
                {
                    let _ =
                        state
                            .tx
                            .try_send(WorkerJob::SettingsControl(IndexAction::ReconcileRoot(
                                root.id,
                            )));
                    set_settings_status(state, "正在重新同步扫描位置…");
                }
            }
            SETTINGS_ROOT_RESCAN => {
                if let Some(index) = selected_list_index(state.roots_list)
                    && let Some(root) = state.roots.get(index)
                {
                    let _ = state
                        .tx
                        .try_send(WorkerJob::SettingsControl(IndexAction::RescanRoot(root.id)));
                    set_settings_status(state, "已请求完整重扫…");
                }
            }
            SETTINGS_ROOT_REMOVE => {
                if let Some(index) = selected_list_index(state.roots_list)
                    && let Some(root) = state.roots.get(index)
                {
                    let _ = state.tx.try_send(WorkerJob::SettingsRemoveRoot(root.id));
                    set_settings_status(state, "正在移除扫描位置（不删除文件）…");
                }
            }
            SETTINGS_ROOT_BROWSE => {
                if let Some(path) = unsafe { browse_for_folder(state.hwnd, "选择扫描位置") } {
                    let text = wide_utf16(&path.to_string_lossy());
                    unsafe { Win::SetWindowTextW(state.root_edit, text.as_ptr()) };
                }
            }
            SETTINGS_ROOT_ADD => {
                let value = unsafe { read_edit_text(state.root_edit) };
                match validate_scan_path(&value) {
                    Ok(path) => {
                        let _ = state
                            .tx
                            .try_send(WorkerJob::SettingsAddRoot(path.to_owned()));
                        unsafe { Win::SetWindowTextW(state.root_edit, wide_utf16("").as_ptr()) };
                        set_settings_status(state, "正在添加扫描位置…");
                    }
                    Err(error) => set_settings_status(state, error),
                }
            }
            SETTINGS_EXCLUDE_ADD => {
                let value = unsafe { read_edit_text(state.exclude_edit) };
                match validate_exclude_rule(&value) {
                    Ok(rule) => {
                        if state.excludes.len() >= ps_ipc::messages::MAX_EXCLUDE_RULES {
                            set_settings_status(state, "排除规则数量已达上限");
                        } else if state.excludes.iter().any(|existing| existing == rule) {
                            set_settings_status(state, "排除规则已存在");
                        } else {
                            let mut next = state.excludes.clone();
                            next.push(rule.to_owned());
                            let _ = state.tx.try_send(WorkerJob::SettingsControl(
                                IndexAction::SetExcludeDirs(next),
                            ));
                            unsafe {
                                Win::SetWindowTextW(state.exclude_edit, wide_utf16("").as_ptr())
                            };
                            set_settings_status(state, "正在更新排除规则…");
                        }
                    }
                    Err(error) => set_settings_status(state, error),
                }
            }
            SETTINGS_EXCLUDE_REMOVE => {
                if let Some(index) = selected_list_index(state.excludes_list)
                    && state.excludes.get(index).is_some()
                {
                    let mut next = state.excludes.clone();
                    next.remove(index);
                    let _ =
                        state
                            .tx
                            .try_send(WorkerJob::SettingsControl(IndexAction::SetExcludeDirs(
                                next,
                            )));
                    set_settings_status(state, "正在移除排除规则…");
                }
            }
            SETTINGS_HOTKEY_CAPTURE => {
                state.capturing_hotkey = true;
                set_hotkey_display(state, hotkey_capture_label(true, None));
                set_settings_status(state, "正在捕获新的快捷键…");
                unsafe { SetFocus(state.hwnd) };
            }
            SETTINGS_HOTKEY_RESET => {
                let default = default_gui_settings().hotkey;
                let _ = apply_captured_hotkey(state, default);
            }
            SETTINGS_INDEX_CONTROL => {
                let next_paused = !state.index_paused;
                let action = desired_index_action(next_paused);
                state.index_paused = next_paused;
                if state
                    .tx
                    .try_send(WorkerJob::SettingsControl(action))
                    .is_err()
                {
                    state.index_paused = !next_paused;
                    set_settings_status(state, "操作队列已满");
                }
            }
            SETTINGS_DIAGNOSTICS_REBUILD => {
                if state
                    .tx
                    .try_send(WorkerJob::SettingsControl(IndexAction::RescanAll))
                    .is_err()
                {
                    set_settings_status(state, "操作队列已满");
                } else {
                    set_settings_status(state, "已请求重建索引");
                }
            }
            SETTINGS_DIAGNOSTICS_EXPORT => match export_diagnostics(state) {
                Ok(path) => set_settings_status(state, &format!("诊断已导出：{}", path.display())),
                Err(error) => set_settings_status(state, &format!("诊断导出失败：{error}")),
            },
            SETTINGS_DIAGNOSTICS_OPEN_LOG => match open_diagnostics_log_dir(state) {
                Ok(path) => {
                    set_settings_status(state, &format!("已打开日志目录：{}", path.display()))
                }
                Err(error) => set_settings_status(state, &format!("打开日志目录失败：{error}")),
            },
            SETTINGS_CLEAR_NOTES | SETTINGS_CLEAR_BOOKMARKS | SETTINGS_CLEAR_PREVIEW_CACHE => {
                let action = match id {
                    SETTINGS_CLEAR_NOTES => PrivacyAction::Notes,
                    SETTINGS_CLEAR_BOOKMARKS => PrivacyAction::Bookmarks,
                    _ => PrivacyAction::PreviewCache,
                };
                if state
                    .tx
                    .try_send(WorkerJob::SettingsPrivacy(action))
                    .is_err()
                {
                    set_settings_status(state, "操作队列已满");
                } else {
                    set_settings_status(state, "正在清理隐私数据…");
                }
            }
            SETTINGS_TERMINAL_TEST => {
                unsafe { apply_terminal_command(state, true) };
            }
            _ => {}
        }
    }
    0
}

fn index_control_label(paused: bool, text: SettingsText) -> &'static str {
    if paused { text.resume } else { text.pause }
}

fn index_mode_label(mode: IndexMode, text: &SettingsText) -> &'static str {
    match mode {
        IndexMode::Auto => text.index_mode_auto,
        IndexMode::Quiet => text.index_mode_quiet,
        IndexMode::Fast => text.index_mode_fast,
    }
}

fn desired_index_action(paused: bool) -> IndexAction {
    if paused {
        IndexAction::Resume
    } else {
        IndexAction::Pause
    }
}

fn model_lane_label(lane: &ModelLaneStatus, text: &SettingsText) -> String {
    let state = if lane.ready {
        text.model_ready
    } else {
        text.model_unavailable
    };
    if lane.detail.is_empty() {
        return state.to_owned();
    }
    let detail = bounded_text(&lane.detail, 64);
    format!("{}（{detail}）", state)
}

fn bounded_text(value: &str, limit: usize) -> String {
    let mut text = value.chars().take(limit).collect::<String>();
    if value.chars().count() > limit {
        text.push('…');
    }
    text
}

fn diagnostics_rows(
    models: &ModelStatus,
    capabilities: &[String],
    text: &SettingsText,
) -> Vec<String> {
    let mut rows = vec![
        text.diagnostics_log_details.to_owned(),
        format!(
            "{} BGE{}{}",
            text.model_prefix,
            text.label_separator,
            model_lane_label(&models.bge, text)
        ),
        format!(
            "{} OCR{}{}",
            text.model_prefix,
            text.label_separator,
            model_lane_label(&models.ocr, text)
        ),
        format!(
            "{} DET{}{}",
            text.model_prefix,
            text.label_separator,
            model_lane_label(&models.det, text)
        ),
        format!(
            "{} CLIP{}{}",
            text.model_prefix,
            text.label_separator,
            model_lane_label(&models.clip, text)
        ),
        format!(
            "{} VLM{}{}",
            text.model_prefix,
            text.label_separator,
            model_lane_label(&models.vlm, text)
        ),
        format!(
            "{} ASR{}{}",
            text.model_prefix,
            text.label_separator,
            model_lane_label(&models.asr, text)
        ),
    ];
    if capabilities.is_empty() {
        rows.push(text.platform_capabilities_missing.to_owned());
    } else {
        rows.push(format!(
            "{}{}{}{}{}{}",
            text.platform_capabilities_prefix,
            text.left_paren,
            capabilities.len(),
            text.right_paren,
            text.label_separator,
            bounded_text(&capabilities.join("、"), DIAGNOSTICS_MAX_TEXT)
        ));
    }
    rows
}

fn export_diagnostics(state: &SettingsState) -> Result<PathBuf, String> {
    let directory = state
        .settings_path
        .parent()
        .ok_or_else(|| "无法定位数据目录".to_owned())?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "系统时钟异常".to_owned())?
        .as_nanos();
    let path = directory.join(format!("diagnostics-{timestamp}.txt"));
    let mut content = String::from("Personal Search 诊断\n");
    content.push_str(&format!("重建/扫描状态：paused={}\n", state.index_paused));
    for row in diagnostics_rows(
        &state.models,
        &state.capabilities,
        &settings_text(state.language),
    ) {
        content.push_str(&row);
        content.push('\n');
    }
    std::fs::write(&path, content).map_err(|error| error.to_string())?;
    Ok(path)
}

fn diagnostics_log_dir(settings_path: &Path) -> PathBuf {
    settings_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("logs")
}

fn open_diagnostics_log_dir(state: &SettingsState) -> Result<PathBuf, String> {
    let directory = diagnostics_log_dir(&state.settings_path);
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    shell_open(&directory)?;
    Ok(directory)
}

fn index_mode_index(mode: IndexMode) -> usize {
    INDEX_MODES
        .iter()
        .position(|candidate| *candidate == mode)
        .unwrap_or(0)
}

fn performance_status_text(status: &IndexStatus, text: &SettingsText) -> String {
    if text.english {
        let battery = match status.on_battery {
            Some(true) => "Battery",
            Some(false) => "External power",
            None => "Unknown",
        };
        let fullscreen = match status.user_uninterruptible {
            Some(true) => "Fullscreen/presenting",
            Some(false) => "Not fullscreen",
            None => "Unknown",
        };
        format!(
            "Policy: {} · Battery: {} · Fullscreen: {} · Heavy queue: {}",
            index_mode_label(status.index_mode, text),
            battery,
            fullscreen,
            status.heavy_pending
        )
    } else {
        let battery = match status.on_battery {
            Some(true) => "电池供电",
            Some(false) => "外接电源",
            None => "未知",
        };
        let fullscreen = match status.user_uninterruptible {
            Some(true) => "全屏/演示中",
            Some(false) => "未全屏",
            None => "未知",
        };
        format!(
            "策略：{} · 电池：{} · 全屏：{} · 深处理队列：{}",
            index_mode_label(status.index_mode, text),
            battery,
            fullscreen,
            status.heavy_pending
        )
    }
}

fn request_index_control(state: &mut AppState, paused: bool) {
    let action = desired_index_action(paused);
    state.index_paused = paused;
    if state
        .tx
        .try_send(WorkerJob::SettingsControl(action))
        .is_err()
    {
        state.index_paused = !paused;
        state.state.status = "操作队列已满".to_owned();
        unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
    }
}

unsafe fn apply_settings_language(state: &mut SettingsState, language: UiLanguage) {
    let mut next = GuiSettings {
        hotkey: state.hotkey,
        duplicate_hover_ms: state.duplicate_hover_ms,
        appearance: state.appearance_mode,
        density: state.ui_density,
        reduced_motion: state.reduced_motion,
        fuzzy: state.fuzzy,
        semantic: state.semantic,
        default_scope: state.default_scope,
        duplicate_badge: state.duplicate_badge,
        terminal: state.terminal,
        terminal_command: state.terminal_command.clone(),
        startup: state.startup,
        query_history_enabled: state.query_history_enabled,
        query_history_retention_days: state.query_history_retention_days,
        native_file_context_menu: state.native_file_context_menu,
        language,
        query_behavior: state.query_behavior,
        default_open: state.default_open,
        onboarding_completed: state.onboarding_completed,
    };
    next.language = language;
    if save_gui_settings(&state.settings_path, &next).is_err() {
        unsafe {
            Win::SendMessageW(
                state.language_combo,
                Win::CB_SETCURSEL,
                state.language.index(),
                0,
            )
        };
        set_settings_status(state, "设置保存失败");
        return;
    }
    state.language = language;
    let text = settings_text(language);
    let labels = [
        (state.hwnd, text.title),
        (state.general_label, text.general),
        (state.startup_check, text.startup),
        (state.query_label, text.query),
        (state.open_label, text.open),
        (state.language_label, text.language),
        (state.privacy_label, text.privacy),
        (state.appearance_label, text.appearance),
        (state.reduced_motion_check, text.reduced_motion),
        (state.hotkey_label, text.hotkey),
        (state.duplicate_label, text.duplicate_hover),
        (state.terminal_label, text.terminal),
        (state.terminal_test, text.terminal_test),
        (state.search_label, text.search),
        (state.scope_label, text.scope),
        (state.fuzzy_check, text.fuzzy),
        (state.semantic_check, text.semantic),
        (state.hidden_check, text.hidden_files),
        (state.duplicate_badge_check, text.duplicate_badge),
        (state.native_context_menu_check, text.native_context_menu),
        (state.performance_label, text.performance),
        (state.performance_status, text.performance_loading),
        (state.diagnostics_label, text.diagnostics),
        (state.status, text.settings_loading),
        (state.roots_label, text.roots),
        (state.excludes_label, text.excludes),
    ];
    unsafe {
        for (hwnd, label) in labels {
            Win::SetWindowTextW(hwnd, wide_utf16(label).as_ptr());
        }
        for (id, label) in [
            (SETTINGS_ROOT_TOGGLE, text.root_toggle),
            (SETTINGS_ROOT_RECONCILE, text.reconcile),
            (SETTINGS_ROOT_RESCAN, text.rescan),
            (SETTINGS_ROOT_REMOVE, text.remove),
            (SETTINGS_ROOT_BROWSE, text.browse),
            (SETTINGS_ROOT_ADD, text.add),
            (SETTINGS_EXCLUDE_ADD, text.add),
            (SETTINGS_EXCLUDE_REMOVE, text.remove_selected),
            (SETTINGS_HOTKEY_CAPTURE, text.recapture_hotkey),
            (SETTINGS_HOTKEY_RESET, text.reset_hotkey),
            (
                SETTINGS_INDEX_CONTROL,
                index_control_label(state.index_paused, text),
            ),
            (SETTINGS_DIAGNOSTICS_REBUILD, text.rebuild_index),
            (SETTINGS_DIAGNOSTICS_EXPORT, text.export_diagnostics),
            (SETTINGS_DIAGNOSTICS_OPEN_LOG, text.open_logs),
        ] {
            Win::SetWindowTextW(Win::GetDlgItem(state.hwnd, id), wide_utf16(label).as_ptr());
        }
        for (combo, labels) in [
            (
                state.duplicate_combo,
                text.duplicate_hover_labels().to_vec(),
            ),
            (
                state.appearance_combo,
                AppearanceMode::ALL
                    .iter()
                    .map(|mode| text.appearance_mode_label(*mode))
                    .collect::<Vec<_>>(),
            ),
            (
                state.density_combo,
                UiDensity::ALL
                    .iter()
                    .map(|density| text.density_label(*density))
                    .collect::<Vec<_>>(),
            ),
            (
                state.scope_combo,
                DefaultSearchScope::ALL
                    .iter()
                    .map(|scope| text.scope_label(*scope))
                    .collect::<Vec<_>>(),
            ),
            (
                state.terminal_combo,
                TerminalPreference::ALL
                    .iter()
                    .map(|preference| text.terminal_preference_label(*preference))
                    .collect::<Vec<_>>(),
            ),
            (
                state.index_mode_combo,
                INDEX_MODES
                    .iter()
                    .map(|mode| index_mode_label(*mode, &text))
                    .collect::<Vec<_>>(),
            ),
        ] {
            Win::SendMessageW(combo, Win::CB_RESETCONTENT, 0, 0);
            for label in labels {
                Win::SendMessageW(
                    combo,
                    Win::CB_ADDSTRING,
                    0,
                    wide_utf16(label).as_ptr() as LPARAM,
                );
            }
        }
        Win::SendMessageW(
            state.duplicate_combo,
            Win::CB_SETCURSEL,
            duplicate_hover_index(state.duplicate_hover_ms),
            0,
        );
        apply_duplicate_hover_edit_visibility(state);
        Win::SendMessageW(
            state.appearance_combo,
            Win::CB_SETCURSEL,
            state.appearance_mode.index(),
            0,
        );
        Win::SendMessageW(
            state.density_combo,
            Win::CB_SETCURSEL,
            state.ui_density.index(),
            0,
        );
        Win::SendMessageW(
            state.scope_combo,
            Win::CB_SETCURSEL,
            state.default_scope.index(),
            0,
        );
        Win::SendMessageW(
            state.terminal_combo,
            Win::CB_SETCURSEL,
            state.terminal.index(),
            0,
        );
        Win::SendMessageW(
            state.index_mode_combo,
            Win::CB_SETCURSEL,
            index_mode_index(state.index_mode),
            0,
        );
        Win::SendMessageW(state.query_combo, Win::CB_RESETCONTENT, 0, 0);
        for behavior in LauncherQueryBehavior::ALL {
            let label = wide_utf16(launcher_query_behavior_label(behavior, language));
            Win::SendMessageW(
                state.query_combo,
                Win::CB_ADDSTRING,
                0,
                label.as_ptr() as LPARAM,
            );
        }
        Win::SendMessageW(
            state.query_combo,
            Win::CB_SETCURSEL,
            state.query_behavior.index(),
            0,
        );
        Win::SendMessageW(state.open_combo, Win::CB_RESETCONTENT, 0, 0);
        for action in DefaultOpenAction::ALL {
            let label = wide_utf16(default_open_action_label(action, language));
            Win::SendMessageW(
                state.open_combo,
                Win::CB_ADDSTRING,
                0,
                label.as_ptr() as LPARAM,
            );
        }
        Win::SendMessageW(
            state.open_combo,
            Win::CB_SETCURSEL,
            state.default_open.index(),
            0,
        );
    }
    set_settings_status(
        state,
        if text.english {
            "Language updated"
        } else {
            "语言设置已更新"
        },
    );
}

unsafe fn handle_hotkey_capture(state: &mut SettingsState, vk: u16) {
    if vk == VK_ESCAPE {
        state.capturing_hotkey = false;
        set_hotkey_display(state, hotkey_capture_label(false, Some(&state.hotkey)));
        set_settings_status(state, "快捷键捕获已取消");
        return;
    }
    let modifiers = current_hotkey_modifiers();
    match hotkey_from_captured_key(vk, modifiers) {
        Ok(next) => {
            state.capturing_hotkey = false;
            let _ = apply_captured_hotkey(state, next);
        }
        Err(error) => set_settings_status(state, error),
    }
}

unsafe fn apply_captured_hotkey(state: &mut SettingsState, next: HotkeySpec) -> Result<(), ()> {
    let current = state.hotkey;
    if !apply_hotkey(state.main, next, current) {
        state.hotkey = current;
        set_hotkey_display(state, hotkey_capture_label(false, Some(&current)));
        set_settings_status(state, "快捷键注册失败，可能已被其他程序占用");
        return Err(());
    }
    match save_gui_settings(
        &state.settings_path,
        &GuiSettings {
            hotkey: next,
            duplicate_hover_ms: state.duplicate_hover_ms,
            terminal: state.terminal,
            terminal_command: state.terminal_command.clone(),
            fuzzy: state.fuzzy,
            semantic: state.semantic,
            startup: state.startup,
            query_behavior: state.query_behavior,
            default_open: state.default_open,
            appearance: state.appearance_mode,
            density: state.ui_density,
            reduced_motion: state.reduced_motion,
            native_file_context_menu: state.native_file_context_menu,
            onboarding_completed: state.onboarding_completed,
            ..default_gui_settings()
        }
        .with_search_defaults(state.default_scope, state.duplicate_badge)
        .with_query_history_defaults(
            state.query_history_enabled,
            state.query_history_retention_days,
        ),
    ) {
        Ok(()) => {
            state.hotkey = next;
            set_hotkey_display(state, hotkey_capture_label(false, Some(&next)));
            set_settings_status(state, "快捷键已更新");
            unsafe {
                PostMessageW(
                    state.main,
                    APP_HOTKEY_APPLIED,
                    usize::from(next.vk),
                    next.modifiers as LPARAM,
                )
            };
            Ok(())
        }
        Err(error) => {
            apply_hotkey(state.main, current, next);
            state.hotkey = current;
            set_hotkey_display(state, hotkey_capture_label(false, Some(&current)));
            set_settings_status(state, error);
            Err(())
        }
    }
}

unsafe fn apply_terminal_preference(state: &mut SettingsState, preference: TerminalPreference) {
    let next = GuiSettings {
        hotkey: state.hotkey,
        duplicate_hover_ms: state.duplicate_hover_ms,
        terminal: preference,
        terminal_command: state.terminal_command.clone(),
        fuzzy: state.fuzzy,
        semantic: state.semantic,
        startup: state.startup,
        query_behavior: state.query_behavior,
        default_open: state.default_open,
        appearance: state.appearance_mode,
        density: state.ui_density,
        reduced_motion: state.reduced_motion,
        native_file_context_menu: state.native_file_context_menu,
        onboarding_completed: state.onboarding_completed,
        ..default_gui_settings()
    }
    .with_search_defaults(state.default_scope, state.duplicate_badge)
    .with_query_history_defaults(
        state.query_history_enabled,
        state.query_history_retention_days,
    );
    if save_gui_settings(&state.settings_path, &next).is_ok() {
        state.terminal = preference;
        set_settings_status(state, "终端偏好已更新");
        unsafe {
            PostMessageW(
                state.main,
                APP_TERMINAL_PREFERENCE_APPLIED,
                preference.index(),
                0,
            )
        };
    } else {
        unsafe {
            Win::SendMessageW(
                state.terminal_combo,
                Win::CB_SETCURSEL,
                state.terminal.index(),
                0,
            )
        };
        set_settings_status(state, "设置保存失败");
    }
}

unsafe fn apply_terminal_command(state: &mut SettingsState, launch_test: bool) {
    let raw = unsafe { read_edit_text(state.terminal_edit) };
    let launch_action = if launch_test {
        match settings_terminal_test_action(state.terminal, &raw) {
            Ok(action) => Some(action),
            Err(error) => {
                set_settings_status(state, error);
                return;
            }
        }
    } else {
        None
    };
    let mut saved_command = None;
    if state.terminal == TerminalPreference::Custom {
        let command = match normalize_terminal_command(&raw) {
            Ok(command) => command,
            Err(error) => {
                set_settings_status(state, error);
                return;
            }
        };
        let next = GuiSettings {
            hotkey: state.hotkey,
            duplicate_hover_ms: state.duplicate_hover_ms,
            terminal: state.terminal,
            terminal_command: command.clone(),
            fuzzy: state.fuzzy,
            semantic: state.semantic,
            startup: state.startup,
            query_behavior: state.query_behavior,
            default_open: state.default_open,
            appearance: state.appearance_mode,
            density: state.ui_density,
            reduced_motion: state.reduced_motion,
            native_file_context_menu: state.native_file_context_menu,
            onboarding_completed: state.onboarding_completed,
            ..default_gui_settings()
        }
        .with_search_defaults(state.default_scope, state.duplicate_badge);
        if save_gui_settings(&state.settings_path, &next).is_err() {
            set_settings_status(state, "设置保存失败");
            return;
        }
        state.terminal_command = command.clone();
        unsafe {
            post_boxed_message(
                state.main,
                APP_TERMINAL_COMMAND_APPLIED,
                0,
                Box::new(command.clone()),
            )
        };
        saved_command = Some(command);
    }
    if let Some(action) = launch_action {
        let directory = state
            .settings_path
            .parent()
            .unwrap_or(Path::new("."))
            .to_path_buf();
        if enqueue_shell_job(WorkerJob::SettingsShell(action, directory)).is_err() {
            set_settings_status(state, "文件操作队列已满");
            return;
        }
        set_settings_status(state, "正在测试终端…");
    } else if saved_command.is_some() {
        set_settings_status(state, "终端命令已保存");
    }
}

fn settings_terminal_test_action(
    preference: TerminalPreference,
    command: &str,
) -> Result<ShellAction, &'static str> {
    match preference {
        TerminalPreference::Custom => Ok(ShellAction::CustomTerminal(normalize_terminal_command(
            command,
        )?)),
        TerminalPreference::SystemDefault | TerminalPreference::WindowsTerminal => {
            Ok(ShellAction::Terminal(preference))
        }
    }
}

unsafe fn set_hotkey_display(state: &SettingsState, value: String) {
    let text = wide_utf16(&value);
    unsafe { Win::SetWindowTextW(state.hotkey_value, text.as_ptr()) };
}

unsafe fn subclass_edit(edit: HWND) {
    let original = GetWindowLongPtrW(edit, GWLP_WNDPROC);
    EDIT_PROC.set(original);
    let subclass: WNDPROC = Some(edit_window_proc);
    SetWindowLongPtrW(
        edit,
        GWLP_WNDPROC,
        std::mem::transmute::<WNDPROC, isize>(subclass),
    );
}

unsafe extern "system" fn edit_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let original = EDIT_PROC.get();
    if original != 0 && message == Win::WM_KEYDOWN {
        match wparam as u16 {
            VK_RETURN => {
                let parent = Win::GetParent(hwnd);
                if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 {
                    PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 4), 0);
                } else if (GetKeyState(VK_MENU as i32) as u16 & 0x8000) != 0 {
                    PostMessageW(parent, Win::WM_CONTEXTMENU, 0, 0);
                } else {
                    PostMessageW(parent, Win::WM_COMMAND, make_wparam(0, 1), 0);
                }
                return 0;
            }
            VK_ESCAPE => {
                PostMessageW(Win::GetParent(hwnd), Win::WM_COMMAND, make_wparam(0, 21), 0);
                return 0;
            }
            VK_TAB => {
                PostMessageW(Win::GetParent(hwnd), Win::WM_COMMAND, make_wparam(0, 20), 0);
                return 0;
            }
            VK_F2 => {
                PostMessageW(Win::GetParent(hwnd), Win::WM_COMMAND, make_wparam(0, 7), 0);
                return 0;
            }
            VK_DOWN | VK_UP => {
                let delta = if wparam as u16 == VK_DOWN { 1 } else { -1 };
                PostMessageW(
                    Win::GetParent(hwnd),
                    Win::WM_COMMAND,
                    make_wparam(0, 3),
                    delta as LPARAM,
                );
                return 0;
            }
            VK_RIGHT | VK_LEFT => {
                let expand = wparam as u16 == VK_RIGHT;
                let mut selection_start: u32 = 0;
                let mut selection_end: u32 = 0;
                unsafe {
                    Win::SendMessageW(
                        hwnd,
                        EM_GETSEL,
                        std::ptr::from_mut(&mut selection_start) as WPARAM,
                        std::ptr::from_mut(&mut selection_end) as LPARAM,
                    );
                }
                let text_length = unsafe { GetWindowTextLengthW(hwnd) };
                let caret_at_end = selection_start == selection_end
                    && u32::try_from(text_length).is_ok_and(|length| selection_start >= length);
                let caret_at_start = selection_start == selection_end && selection_start == 0;
                if (expand && caret_at_end) || (!expand && caret_at_start) {
                    let parent = Win::GetParent(hwnd);
                    let allowed = unsafe {
                        Win::SendMessageW(
                            parent,
                            APP_DUPLICATE_CAN_TOGGLE,
                            if expand { 1 } else { 0 },
                            0,
                        )
                    };
                    if allowed != 0 {
                        unsafe {
                            PostMessageW(
                                parent,
                                Win::WM_COMMAND,
                                make_wparam(0, if expand { 5 } else { 6 }),
                                0,
                            );
                        }
                    }
                    return 0;
                }
            }
            0x31..=0x35 if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 => {
                PostMessageW(Win::GetParent(hwnd), APP_FILTER_TAB, wparam - 0x31, 0);
                return 0;
            }
            0x4C if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 => {
                let parent = Win::GetParent(hwnd);
                SetFocus(hwnd);
                Win::SendMessageW(hwnd, EM_SETSEL, 0, -1);
                let _ = parent;
                return 0;
            }
            _ => {}
        }
    }
    CallWindowProcW(
        std::mem::transmute::<isize, WNDPROC>(original),
        hwnd,
        message,
        wparam,
        lparam,
    )
}

const fn make_wparam(low: usize, high: usize) -> WPARAM {
    ((low & 0xFFFF) | ((high & 0xFFFF) << 16)) as WPARAM
}

unsafe extern "system" fn main_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == Win::WM_CREATE {
        let create = lparam as *mut Win::CREATESTRUCTW;
        let state = (*create).lpCreateParams as *mut AppState;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
        return 0;
    }
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let state = unsafe { &mut *state_ptr };
    match message {
        Win::WM_ERASEBKGND => 1,
        Win::WM_PAINT => {
            unsafe { paint_main(hwnd, state) };
            0
        }
        Win::WM_SIZE => {
            unsafe { resize_child_controls(state) };
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            0
        }
        WM_DPICHANGED => {
            let dpi = (wparam & 0xFFFF) as i32;
            if lparam != 0 {
                let suggested = lparam as *const RECT;
                let suggested_rect = unsafe { *suggested };
                let width = suggested_rect.right - suggested_rect.left;
                let height = suggested_rect.bottom - suggested_rect.top;
                let monitor = unsafe { MonitorFromRect(&suggested_rect, MONITOR_DEFAULTTONEAREST) };
                let (left, top) = unsafe { monitor_work_area(monitor) }
                    .map(|info| centered_origin(info.rcMonitor, width, height))
                    .unwrap_or((suggested_rect.left, suggested_rect.top));
                unsafe {
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        left,
                        top,
                        width,
                        height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            unsafe { apply_window_metrics(hwnd, state_ptr, dpi, false) };
            unsafe { center_window_on_current_monitor(hwnd) };
            0
        }
        Win::WM_TIMER if wparam == SEARCH_TIMER => {
            unsafe { KillTimer(hwnd, SEARCH_TIMER) };
            submit_search(state);
            0
        }
        Win::WM_TIMER if wparam == ANIMATION_TIMER => {
            update_height_animation(state);
            0
        }
        Win::WM_TIMER if wparam == DUPLICATE_TIMER => {
            unsafe { KillTimer(hwnd, DUPLICATE_TIMER) };
            apply_duplicate_hover_timeout(state);
            0
        }
        Win::WM_COMMAND => handle_command(state, wparam, lparam),
        APP_TRAY_ICON if lparam as u32 == Win::WM_LBUTTONUP => {
            toggle_main_window(state);
            0
        }
        APP_TRAY_ICON if lparam as u32 == Win::WM_RBUTTONUP => {
            unsafe { show_tray_menu(state) };
            0
        }
        Win::WM_CONTEXTMENU => {
            let mut point = POINT { x: 0, y: 0 };
            if lparam != -1_isize {
                unsafe { Win::GetCursorPos(&mut point) };
                unsafe { ScreenToClient(hwnd, &mut point) };
                update_hover(state, point);
                if let Some(item) = state.state.hover_item {
                    state.state.selected = match item {
                        VisibleItem::Row(row) | VisibleItem::Duplicate(row, _) => row,
                    };
                }
            }
            show_action_menu(hwnd, state);
            cancel_duplicate_hover(state);
            0
        }
        Win::WM_MOUSEMOVE => {
            update_hover(
                state,
                POINT {
                    x: low_i32(lparam),
                    y: high_i32(lparam),
                },
            );
            0
        }
        WM_MOUSELEAVE => {
            cancel_duplicate_hover(state);
            state.state.hover_item = None;
            state.state.hover_button = None;
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            0
        }
        Win::WM_MOUSEWHEEL => {
            scroll_by(
                state,
                if high_i32(wparam as LPARAM) > 0 {
                    -1
                } else {
                    1
                },
            );
            0
        }
        Win::WM_LBUTTONDOWN => {
            handle_click(
                state,
                POINT {
                    x: low_i32(lparam),
                    y: high_i32(lparam),
                },
            );
            if let Some(requested) = state.smoke_aux_click.take()
                && let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from)
            {
                let accepted = state
                    .active_aux
                    .is_none_or(|kind| aux_index(kind) == requested);
                for (key, value) in smoke_aux_statuses(state) {
                    smoke_merge(&path, key, serde_json::Value::from(value));
                }
                smoke_merge(
                    &path,
                    &format!("click_aux_{requested}_accepted"),
                    serde_json::Value::from(accepted),
                );
            }
            0
        }
        Win::WM_LBUTTONUP => {
            unsafe { ReleaseCapture() };
            0
        }
        Win::WM_HOTKEY if wparam == HOTKEY_ID as usize => {
            let smoke_path = std::env::var_os(SMOKE_ENV).map(PathBuf::from);
            let mut hotkey_events = 0_u64;
            if let Some(path) = smoke_path.as_deref() {
                let was_visible = IsWindowVisible(hwnd) != 0;
                hotkey_events = std::fs::read_to_string(path)
                    .ok()
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                    .and_then(|value| {
                        value
                            .get("hotkey_event_count")
                            .and_then(serde_json::Value::as_u64)
                    })
                    .unwrap_or_default();
                smoke_merge(
                    path,
                    "hotkey_event_count",
                    serde_json::Value::from(hotkey_events + 1),
                );
                hotkey_events += 1;
                smoke_write(path, 4, [("hotkey_event", true), ("visible", was_visible)]);
            }
            toggle_main_window(state);
            if let Some(path) = smoke_path.as_deref() {
                let is_visible = IsWindowVisible(hwnd) != 0;
                if is_visible {
                    let diagnostics =
                        smoke_window_diagnostics(hwnd, virtual_cursor_position(state).point);
                    smoke_merge(path, "hotkey_window_diagnostics", diagnostics.clone());
                    if let Some(monitor) = diagnostics.get("monitor_rect") {
                        let key = format!("hotkey_diagnostics_{hotkey_events}_{monitor}");
                        smoke_merge(path, &key, diagnostics);
                    }
                }
                if is_visible {
                    smoke_write(
                        path,
                        5,
                        [("visible", true), ("hotkey_visible_after_aux", true)],
                    );
                } else {
                    smoke_write(path, 6, [("hidden", true), ("hidden_before_quit", true)]);
                }
            }
            0
        }
        Win::WM_SETTINGCHANGE => {
            if state.appearance_mode == AppearanceMode::System {
                let palette = Palette::resolve(AppearanceMode::System, system_prefers_dark());
                if palette != state.palette {
                    state.palette = palette;
                    unsafe { DeleteObject(state.field_brush) };
                    state.field_brush = unsafe { CreateSolidBrush(palette.field) };
                    unsafe { InvalidateRect(hwnd, std::ptr::null(), 1) };
                }
            }
            0
        }
        Win::WM_CTLCOLOREDIT => {
            let hdc = wparam as HDC;
            unsafe {
                SetBkMode(hdc, TRANSPARENT as i32);
                SetTextColor(hdc, state.palette.text);
                SetBkColor(hdc, state.palette.field);
            }
            state.field_brush as LRESULT
        }
        APP_HOTKEY_APPLIED => {
            state.hotkey = HotkeySpec {
                vk: wparam as u16,
                modifiers: lparam as u32,
            };
            0
        }
        APP_DUPLICATE_HOVER_APPLIED => {
            state.duplicate_hover_ms = wparam as u32;
            cancel_duplicate_hover(state);
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            0
        }
        APP_TERMINAL_PREFERENCE_APPLIED => {
            state.terminal = TerminalPreference::ALL
                .get(wparam)
                .copied()
                .unwrap_or(TerminalPreference::SystemDefault);
            unsafe {
                PostMessageW(
                    state.full_search,
                    APP_FULL_SEARCH_TERMINAL_PREFERENCE_APPLIED,
                    wparam,
                    0,
                )
            };
            0
        }
        APP_TERMINAL_COMMAND_APPLIED => {
            let payload = lparam as *mut String;
            if !payload.is_null() {
                state.terminal_command = unsafe { *Box::from_raw(payload) };
            }
            unsafe {
                post_boxed_message(
                    state.full_search,
                    APP_FULL_SEARCH_TERMINAL_COMMAND_APPLIED,
                    0,
                    Box::new(state.terminal_command.clone()),
                )
            };
            0
        }
        APP_SEARCH_OPTIONS_APPLIED => {
            state.search_options = SearchOptions {
                fuzzy: wparam & 1 != 0,
                semantic: wparam & 2 != 0,
            };
            submit_search(state);
            0
        }
        APP_SEARCH_SCOPE_APPLIED => {
            state.default_scope = DefaultSearchScope::ALL
                .get(wparam)
                .copied()
                .unwrap_or(DefaultSearchScope::default());
            state.state.filter = search_scope_filter(state.default_scope);
            submit_search(state);
            0
        }
        APP_DUPLICATE_BADGE_APPLIED => {
            state.duplicate_badge = wparam & 1 != 0;
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            0
        }
        APP_NATIVE_CONTEXT_MENU_APPLIED => {
            state.native_file_context_menu = wparam & 1 != 0;
            0
        }
        APP_QUERY_BEHAVIOR_APPLIED => {
            state.query_behavior = LauncherQueryBehavior::ALL
                .get(wparam)
                .copied()
                .unwrap_or(LauncherQueryBehavior::default());
            0
        }
        APP_QUERY_HISTORY_APPLIED => {
            state.query_history_enabled = wparam & 1 != 0;
            if let Ok(days) = u32::try_from(lparam)
                && QUERY_HISTORY_RETENTION_OPTIONS_DAYS.contains(&days)
            {
                state.query_history_retention_days = days;
            }
            state.query_history_entries = load_query_history(
                &state.query_history_path,
                state.query_history_retention_days,
            );
            state.open_history_entries =
                load_open_history(&state.open_history_path, state.query_history_retention_days);
            state.query_history = state
                .query_history_entries
                .iter()
                .map(|entry| entry.query.clone())
                .collect();
            if !state.query_history_enabled {
                state.query_history.clear();
            }
            refresh_query_suggestions(state);
            0
        }
        APP_QUERY_HISTORY_CLEARED => {
            state.query_history_entries.clear();
            state.query_history.clear();
            refresh_query_suggestions(state);
            0
        }
        APP_QUERY_MACROS_APPLIED => {
            state.query_macros = load_query_macros(&state.query_macro_path);
            refresh_query_suggestions(state);
            0
        }
        APP_SMOKE_SEARCH => {
            let query = wide_utf16(SMOKE_BACKEND_QUERY);
            position_main(state);
            unsafe { ShowWindow(state.hwnd, SW_SHOW) };
            unsafe { Win::SetWindowTextW(state.edit, query.as_ptr()) };
            state.state.query = SMOKE_BACKEND_QUERY.to_owned();
            submit_search(state);
            if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                smoke_merge(
                    path.as_path(),
                    "search_requested",
                    serde_json::Value::from(true),
                );
                smoke_merge(
                    path.as_path(),
                    "search_window_diagnostics",
                    smoke_window_diagnostics(state.hwnd, virtual_cursor_position(state).point),
                );
            }
            0
        }
        APP_SMOKE_QUIT => {
            unsafe { PostMessageW(hwnd, Win::WM_CLOSE, 0, 0) };
            0
        }
        APP_SMOKE_BUFFER => {
            if wparam == 0 {
                unsafe { show_full_search(state) };
                if !state.full_search.is_null() {
                    unsafe { PostMessageW(state.full_search, APP_SMOKE_BUFFER, 1, 0) };
                }
            } else if !state.full_search.is_null() {
                unsafe { PostMessageW(state.full_search, APP_SMOKE_BUFFER, wparam, 0) };
            }
            0
        }
        APP_SMOKE_INSPECTOR => {
            if wparam == 0 {
                unsafe { show_full_search(state) };
                if !state.full_search.is_null() {
                    let full_state = unsafe { GetWindowLongPtrW(state.full_search, GWLP_USERDATA) }
                        as *mut FullSearchState;
                    if !full_state.is_null() {
                        unsafe { show_inspector(&mut *full_state) };
                    }
                    if !full_state.is_null() && !unsafe { (*full_state).inspector.is_null() } {
                        let inspector_ptr =
                            unsafe { GetWindowLongPtrW((*full_state).inspector, GWLP_USERDATA) }
                                as *mut InspectorState;
                        if !inspector_ptr.is_null() {
                            unsafe {
                                show_inspector_tab(inspector_ptr, InspectorTab::Notes);
                            }
                        }
                    }
                }
                if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                    let (inspector_open, selected, hit_count) = if state.full_search.is_null() {
                        (false, None, 0)
                    } else {
                        let full_state =
                            unsafe { GetWindowLongPtrW(state.full_search, GWLP_USERDATA) }
                                as *mut FullSearchState;
                        if full_state.is_null() {
                            (false, None, 0)
                        } else {
                            let inspector = unsafe { (*full_state).inspector };
                            let inspector_open =
                                !inspector.is_null() && unsafe { IsWindowVisible(inspector) } != 0;
                            smoke_merge(
                                &path,
                                "inspector_parent_matches",
                                serde_json::Value::from(
                                    !inspector.is_null()
                                        && unsafe { Win::GetParent(inspector) }
                                            == (*full_state).hwnd,
                                ),
                            );
                            (
                                inspector_open,
                                Some(unsafe { (*full_state).selected }),
                                unsafe { (*full_state).hits.len() },
                            )
                        }
                    };
                    smoke_merge(
                        &path,
                        "inspector_open",
                        serde_json::Value::from(inspector_open),
                    );
                    smoke_merge(
                        &path,
                        "inspector_selected",
                        serde_json::Value::from(selected),
                    );
                    smoke_merge(
                        &path,
                        "inspector_hit_count",
                        serde_json::Value::from(hit_count),
                    );
                }
            } else if !state.full_search.is_null() {
                let full_state = unsafe { GetWindowLongPtrW(state.full_search, GWLP_USERDATA) }
                    as *mut FullSearchState;
                if !full_state.is_null() && !unsafe { (*full_state).inspector.is_null() } {
                    let inspector_ptr =
                        unsafe { GetWindowLongPtrW((*full_state).inspector, GWLP_USERDATA) }
                            as *mut InspectorState;
                    if !inspector_ptr.is_null() {
                        match wparam {
                            1 | 4 => unsafe {
                                toggle_inspector_favorite_from_state(inspector_ptr);
                            },
                            2 => {
                                let tag = wide_utf16("smoke-tag-7f31c9");
                                unsafe {
                                    Win::SetWindowTextW((*inspector_ptr).tag_edit, tag.as_ptr());
                                    mutate_inspector_tag_from_state(inspector_ptr, false);
                                }
                            }
                            3 => unsafe {
                                show_inspector_tab(inspector_ptr, InspectorTab::Notes);
                                Win::SendMessageW((*inspector_ptr).tag_list, LB_SETCURSEL, 0, 0);
                                mutate_inspector_tag_from_state(inspector_ptr, true);
                            },
                            _ => {}
                        }
                    }
                }
            }
            0
        }
        APP_SMOKE_CONTEXT => {
            if !state.full_search.is_null() {
                unsafe { PostMessageW(state.full_search, APP_SMOKE_CONTEXT, wparam, 0) };
            }
            0
        }
        APP_SMOKE_HOTKEY => {
            unsafe { Win::SendMessageW(hwnd, Win::WM_HOTKEY, HOTKEY_ID as usize, 0) };
            0
        }
        APP_SMOKE_CURSOR => {
            if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                let accepted = set_virtual_cursor_monitor(state, wparam);
                smoke_merge(
                    &path,
                    &format!("virtual_cursor_{wparam}_accepted"),
                    serde_json::Value::from(accepted),
                );
            }
            0
        }
        APP_SMOKE_SETTINGS => {
            unsafe { show_settings(state) };
            if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                let settings_hwnd = state.settings;
                let visible =
                    !settings_hwnd.is_null() && unsafe { Win::IsWindowVisible(settings_hwnd) } != 0;
                smoke_merge(&path, "settings_visible", serde_json::Value::from(visible));
                if !settings_hwnd.is_null() {
                    smoke_merge(
                        &path,
                        "settings_window_diagnostics",
                        smoke_window_diagnostics(
                            settings_hwnd,
                            virtual_cursor_position(state).point,
                        ),
                    );
                }
            }
            0
        }
        APP_SMOKE_HOTKEY_TRANSACTION => {
            unsafe { run_hotkey_transaction_smoke(state) };
            0
        }
        APP_SMOKE_AUX_OPEN => {
            let kind = aux_kind(wparam);
            let index = aux_index(kind);
            if lparam == 1 {
                let hwnd = state.aux[index];
                if unsafe { Win::IsWindow(hwnd) } != 0 {
                    let state_ptr =
                        unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AuxState;
                    if !state_ptr.is_null() {
                        unsafe { close_aux_window(hwnd, &*state_ptr) };
                    }
                }
                if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                    smoke_merge(
                        &path,
                        &format!("aux_{index}_closed"),
                        serde_json::Value::from(true),
                    );
                }
            } else {
                open_aux(state, kind);
                if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                    let visible = !state.aux[index].is_null()
                        && unsafe { Win::IsWindowVisible(state.aux[index]) } != 0;
                    smoke_merge(
                        &path,
                        &format!("aux_{index}_visible"),
                        serde_json::Value::from(visible),
                    );
                }
            }
            if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                smoke_merge(
                    path.as_path(),
                    "main_visible_after_aux",
                    serde_json::Value::from(unsafe { IsWindowVisible(state.hwnd) != 0 }),
                );
                let mut statuses = smoke_aux_statuses(state).to_vec();
                statuses.push(("aux_closed", false));
                statuses.push(("aux_lifecycle_done", false));
                smoke_write::<8>(&path, 10, statuses.try_into().expect("smoke status count"));
            }
            0
        }
        APP_SMOKE_AUX_CLICK => {
            let requested = wparam.min(4);
            state.smoke_aux_click = Some(requested);
            let mut client = RECT::default();
            unsafe { Win::GetClientRect(hwnd, &mut client) };
            let point = center_of_rect(aux_button_rects(state, client)[requested]);
            let point_lparam = client_point_lparam(point);
            let down_sent = unsafe {
                PostMessageW(
                    hwnd,
                    Win::WM_LBUTTONDOWN,
                    MK_LBUTTON as WPARAM,
                    point_lparam,
                )
            };
            let up_sent = unsafe { PostMessageW(hwnd, Win::WM_LBUTTONUP, 0, point_lparam) };
            if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                smoke_merge(
                    &path,
                    &format!("click_aux_{requested}_point"),
                    smoke_window_diagnostics(hwnd, point),
                );
                smoke_merge(
                    &path,
                    &format!("click_aux_{requested}_sent"),
                    serde_json::Value::from(down_sent != 0 && up_sent != 0),
                );
            }
            0
        }
        APP_SMOKE_SHELL => {
            let smoke_path = std::env::var_os(SMOKE_ENV).map(PathBuf::from);
            let action = match wparam {
                1 => ShellAction::Open,
                2 => ShellAction::Reveal,
                3 => ShellAction::NativeMenu,
                5 => ShellAction::CustomTerminal("cmd.exe /C exit".to_owned()),
                _ => terminal_shell_action(state.terminal, &state.terminal_command),
            };
            if let Some(path) = smoke_path.as_deref() {
                let action_name = shell_action_smoke_name(&action);
                smoke_merge(
                    path,
                    "shell_requested_action",
                    serde_json::Value::from(shell_action_smoke_name(&action)),
                );
                smoke_merge(
                    path,
                    &format!("shell_{action_name}_requested"),
                    serde_json::Value::from(true),
                );
            }
            if matches!(
                action,
                ShellAction::Terminal(_) | ShellAction::CustomTerminal(_)
            ) {
                if let Some(hit) = state.state.hits.get(state.state.selected) {
                    let path = PathBuf::from(&hit.path);
                    let directory = path
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
                    start_shell_action(state, action, directory);
                } else {
                    let directory = smoke_path
                        .as_ref()
                        .and_then(|path| path.parent())
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
                    start_shell_action(state, action, directory);
                }
            } else {
                let missing = smoke_path
                    .as_ref()
                    .and_then(|path| path.parent())
                    .map(|root| root.join("missing-shell-target.bin"))
                    .unwrap_or_else(|| {
                        std::env::current_dir()
                            .unwrap_or_default()
                            .join("missing-shell-target.bin")
                    });
                start_shell_action(state, action, missing);
            }
            0
        }
        APP_DEFAULT_OPEN_APPLIED => {
            state.default_open = DefaultOpenAction::ALL
                .get(wparam)
                .copied()
                .unwrap_or(DefaultOpenAction::default());
            0
        }
        APP_APPEARANCE_APPLIED => {
            state.appearance_mode = AppearanceMode::ALL
                .get(wparam & 0xF)
                .copied()
                .unwrap_or(AppearanceMode::System);
            state.ui_density = UiDensity::ALL
                .get((wparam >> 4) & 0xF)
                .copied()
                .unwrap_or(UiDensity::Standard);
            state.reduced_motion = wparam & (1 << 8) != 0;
            state.palette = Palette::resolve(state.appearance_mode, system_prefers_dark());
            unsafe { DeleteObject(state.field_brush) };
            state.field_brush = unsafe { CreateSolidBrush(state.palette.field) };
            if state.reduced_motion {
                state.height_animation = None;
                unsafe { KillTimer(hwnd, ANIMATION_TIMER) };
            }
            let next_dpi = unsafe { GetDpiForWindow(hwnd) as i32 };
            unsafe { apply_window_metrics(hwnd, state_ptr, next_dpi, false) };
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 1) };
            0
        }
        APP_WELCOME_FINISHED => {
            state.welcome_shown = true;
            state.onboarding_completed = true;
            let next = GuiSettings {
                hotkey: state.hotkey,
                duplicate_hover_ms: state.duplicate_hover_ms,
                terminal: state.terminal,
                terminal_command: state.terminal_command.clone(),
                fuzzy: state.search_options.fuzzy,
                semantic: state.search_options.semantic,
                startup: state.startup,
                query_behavior: state.query_behavior,
                default_open: state.default_open,
                appearance: state.appearance_mode,
                density: state.ui_density,
                reduced_motion: state.reduced_motion,
                native_file_context_menu: state.native_file_context_menu,
                onboarding_completed: true,
                ..default_gui_settings()
            }
            .with_search_defaults(state.default_scope, state.duplicate_badge);
            if save_gui_settings(&state.gui_settings_path, &next).is_err() {
                state.state.status = "欢迎状态保存失败".to_owned();
            }
            toggle_main_window(state);
            0
        }
        APP_EVENT => {
            let event = lparam as *mut UiEvent;
            if !event.is_null() {
                let event = unsafe { Box::from_raw(event) };
                handle_ui_event(state, *event);
            }
            0
        }
        APP_AUX_TOGGLE => {
            toggle_aux_filter(state, wparam, lparam as usize);
            if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                let mut statuses = smoke_aux_statuses(state).to_vec();
                statuses.push(("aux_closed", false));
                statuses.push(("aux_lifecycle_done", false));
                smoke_write::<8>(&path, 10, statuses.try_into().expect("smoke status count"));
            }
            0
        }
        APP_AUX_CLOSED => {
            if state.active_aux == Some(aux_kind(wparam)) {
                state.active_aux = None;
            }
            if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                let mut statuses = smoke_aux_statuses(state).to_vec();
                statuses.push(("aux_closed", true));
                statuses.push(("aux_lifecycle_done", wparam == aux_index(AuxKind::Filters)));
                smoke_write::<8>(&path, 9, statuses.try_into().expect("smoke status count"));
            }
            0
        }
        APP_AUX_SMART_COMMAND => match wparam {
            AUX_SMART_SAVE_ID => {
                let payload = lparam as *mut (String, String, Option<String>);
                if !payload.is_null() {
                    let (title, query, builder_expr) = *unsafe { Box::from_raw(payload) };
                    let _ = state.tx.try_send(WorkerJob::AuxSmartCreate {
                        title,
                        query,
                        builder_expr,
                    });
                }
                0
            }
            AUX_SMART_RUN_ID => {
                let _ = state
                    .tx
                    .try_send(WorkerJob::AuxSmartRun { id: lparam as i64 });
                0
            }
            AUX_SMART_DELETE_ID => {
                let _ = state
                    .tx
                    .try_send(WorkerJob::AuxSmartDelete { id: lparam as i64 });
                0
            }
            _ => 0,
        },
        APP_AUX_SCHEDULE_COMMAND => match wparam {
            AUX_SCHEDULE_ADD_ID => {
                let payload = lparam as *mut (String, i64, Option<i64>, String);
                if !payload.is_null() {
                    let (title, starts_at_ms, ends_at_ms, note) =
                        *unsafe { Box::from_raw(payload) };
                    let _ = state.tx.try_send(WorkerJob::AuxScheduleCreate {
                        title,
                        starts_at_ms,
                        ends_at_ms,
                        note,
                    });
                }
                0
            }
            AUX_SCHEDULE_DELETE_ID => {
                let _ = state
                    .tx
                    .try_send(WorkerJob::AuxScheduleDelete { id: lparam as i64 });
                0
            }
            _ => 0,
        },
        APP_FILTER_TAB => {
            state.state.filter = FilterKind::from_index(wparam);
            submit_search(state);
            0
        }
        APP_DUPLICATE_CAN_TOGGLE => {
            let Some(hit) = state.state.hits.get(state.state.selected) else {
                return 0;
            };
            if hit.duplicates == 0 {
                return 0;
            }
            let expanded = state.state.expanded_duplicate == Some(hit.object_id);
            if wparam != 0 {
                usize::from(!expanded) as LRESULT
            } else {
                usize::from(expanded) as LRESULT
            }
        }
        Win::WM_DESTROY => {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            let _ = state.tx.try_send(WorkerJob::Exit);
            if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                smoke_write(path.as_path(), 8, [("exit_requested", true)]);
            }
            unsafe {
                remove_tray_icon(hwnd);
                UnregisterHotKey(hwnd, HOTKEY_ID);
                if !state.quicklook.is_null() {
                    DestroyWindow(state.quicklook);
                }
                for aux_window in state.aux {
                    if !aux_window.is_null() {
                        DestroyWindow(aux_window);
                    }
                }
                if !state.settings.is_null() {
                    DestroyWindow(state.settings);
                }
                if !state.welcome.is_null() {
                    DestroyWindow(state.welcome);
                }
                if !state.full_search.is_null() {
                    DestroyWindow(state.full_search);
                }
                state.fonts.delete_mut();
                DeleteObject(state.field_brush);
                PostQuitMessage(0);
            }
            let _ = unsafe { Box::from_raw(state_ptr) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}
unsafe extern "system" fn aux_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == Win::WM_CREATE {
        return 0;
    }
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AuxState;
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let state = unsafe { &mut *state_ptr };
    match message {
        Win::WM_DPICHANGED => {
            let suggested = lparam as *const RECT;
            if !suggested.is_null() {
                unsafe {
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        (*suggested).left,
                        (*suggested).top,
                        (*suggested).right - (*suggested).left,
                        (*suggested).bottom - (*suggested).top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            let dpi = unsafe { GetDpiForWindow(hwnd) as i32 }.max(BASE_DPI);
            let new_font = create_font(dpi, FONT_BODY_DP, false);
            if !new_font.is_null() {
                unsafe {
                    for control in aux_font_controls(state) {
                        if control.is_null() {
                            continue;
                        }
                        Win::SendMessageW(control, Win::WM_SETFONT, new_font as WPARAM, 1);
                    }
                    DeleteObject(state.font);
                    state.font = new_font;
                    Win::SendMessageW(hwnd, Win::WM_SIZE, 0, 0);
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
            }
            0
        }
        Win::WM_ERASEBKGND => {
            let hdc = wparam as HDC;
            if !hdc.is_null() {
                let mut rect = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                unsafe { GetClientRect(hwnd, &mut rect) };
                unsafe { FillRect(hdc, &rect, state.white_brush) };
            }
            1
        }
        Win::WM_SIZE => {
            let dpi = unsafe { GetDpiForWindow(hwnd) as i32 }.max(BASE_DPI);
            let margin = scaled(12, dpi);
            let header_height = scaled(AUX_HEADER_DP, dpi);
            let content_top = margin + header_height;
            let mut client = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            unsafe { GetClientRect(hwnd, &mut client) };
            let list_top;
            let list_height;
            if state.kind == AuxKind::Builder {
                let input_height = scaled(34, dpi);
                let combo_height = scaled(32, dpi);
                let button_height = scaled(34, dpi);
                let gap = scaled(8, dpi);
                let builder_list_height = scaled(140, dpi);
                let content_width = client.right - client.left - margin * 2;
                let combo_width = (content_width - gap) / 2;
                unsafe {
                    SetWindowPos(
                        state.title_edit,
                        std::ptr::null_mut(),
                        margin,
                        content_top,
                        client.right - client.left - margin * 2,
                        input_height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    SetWindowPos(
                        state.query_edit,
                        std::ptr::null_mut(),
                        margin,
                        content_top + input_height + gap,
                        client.right - client.left - margin * 2,
                        input_height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                list_top = content_top + (input_height + gap) * 2;
                list_height = builder_list_height;
                let condition_top = list_top + builder_list_height + gap;
                let value_top = condition_top + combo_height + gap;
                let add_top = value_top + input_height + gap;
                let expression_top = add_top + button_height + gap;
                let button_width = (content_width - gap * 2) / 3;
                let buttons_top = client.bottom - client.top - button_height - margin;
                unsafe {
                    SetWindowPos(
                        state.field_combo,
                        std::ptr::null_mut(),
                        margin,
                        condition_top,
                        combo_width,
                        combo_height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    SetWindowPos(
                        state.operator_combo,
                        std::ptr::null_mut(),
                        margin + combo_width + gap,
                        condition_top,
                        combo_width,
                        combo_height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    SetWindowPos(
                        state.value_edit,
                        std::ptr::null_mut(),
                        margin,
                        value_top,
                        content_width,
                        input_height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    SetWindowPos(
                        state.builder_add,
                        std::ptr::null_mut(),
                        margin,
                        add_top,
                        content_width,
                        button_height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    SetWindowPos(
                        state.builder_expr_edit,
                        std::ptr::null_mut(),
                        margin,
                        expression_top,
                        content_width,
                        (buttons_top - expression_top - gap).max(scaled(72, dpi)),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                let buttons = [
                    (state.smart_save, 0),
                    (state.smart_run, 1),
                    (state.smart_delete, 2),
                ];
                for (button, column) in buttons {
                    unsafe {
                        SetWindowPos(
                            button,
                            std::ptr::null_mut(),
                            margin + (button_width + gap) * column,
                            buttons_top,
                            button_width,
                            button_height,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
            } else {
                if state.kind == AuxKind::Schedule {
                    let label_height = scaled(18, dpi);
                    let input_height = scaled(34, dpi);
                    let gap = scaled(8, dpi);
                    let schedule_list_height = scaled(150, dpi);
                    let content_width = client.right - client.left - margin * 2;
                    let controls_top = content_top + schedule_list_height + gap;
                    let row_step = input_height + label_height + gap;
                    let button_height = scaled(34, dpi);
                    let button_width = (content_width - gap) / 2;
                    let buttons_top = client.bottom - client.top - button_height - margin;
                    let note_height =
                        (buttons_top - (controls_top + row_step * 3 + label_height) - gap)
                            .max(scaled(64, dpi));
                    let schedule_controls = [
                        state.schedule_title_label,
                        state.schedule_title_edit,
                        state.schedule_start_label,
                        state.schedule_start_edit,
                        state.schedule_end_label,
                        state.schedule_end_edit,
                        state.schedule_note_label,
                        state.schedule_note_edit,
                    ];
                    for (index, control) in schedule_controls.into_iter().enumerate() {
                        let row = index / 2;
                        let is_label = index % 2 == 0;
                        let control_height = if index == 7 {
                            note_height
                        } else if is_label {
                            label_height
                        } else {
                            input_height
                        };
                        unsafe {
                            SetWindowPos(
                                control,
                                std::ptr::null_mut(),
                                margin,
                                controls_top + row_step * i32::try_from(row).unwrap_or(i32::MAX),
                                content_width,
                                control_height,
                                SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                        }
                    }
                    unsafe {
                        SetWindowPos(
                            state.schedule_add,
                            std::ptr::null_mut(),
                            margin,
                            buttons_top,
                            button_width,
                            button_height,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                        SetWindowPos(
                            state.schedule_delete,
                            std::ptr::null_mut(),
                            margin + button_width + gap,
                            buttons_top,
                            button_width,
                            button_height,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    list_top = content_top;
                    list_height = schedule_list_height;
                } else {
                    list_top = content_top;
                    list_height =
                        (client.bottom - client.top - content_top - margin).max(scaled(40, dpi));
                }
            }
            unsafe {
                SetWindowPos(
                    state.close,
                    std::ptr::null_mut(),
                    client.right - client.left - margin - scaled(AUX_CLOSE_WIDTH_DP, dpi),
                    margin,
                    scaled(AUX_CLOSE_WIDTH_DP, dpi),
                    scaled(AUX_CLOSE_HEIGHT_DP, dpi),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            unsafe {
                SetWindowPos(
                    state.list,
                    std::ptr::null_mut(),
                    margin,
                    list_top,
                    client.right - client.left - margin * 2,
                    list_height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            0
        }
        Win::WM_COMMAND
            if lparam == state.field_combo as isize
                && (wparam >> 16) & 0xFFFF == CBN_SELCHANGE as WPARAM =>
        {
            let selected = unsafe { Win::SendMessageW(state.field_combo, Win::CB_GETCURSEL, 0, 0) };
            if let Some(field) = SmartBuilderField::from_index(selected) {
                populate_smart_builder_operator_combo(state.operator_combo, field);
                if matches!(
                    field,
                    SmartBuilderField::Duplicates
                        | SmartBuilderField::Notes
                        | SmartBuilderField::Collections
                        | SmartBuilderField::Ocr
                        | SmartBuilderField::Asr
                        | SmartBuilderField::ImageSemantic
                ) {
                    let value = wide_utf16("是");
                    unsafe { Win::SetWindowTextW(state.value_edit, value.as_ptr()) };
                }
            }
            0
        }
        Win::WM_COMMAND
            if (lparam == state.schedule_title_edit as isize
                || lparam == state.schedule_start_edit as isize
                || lparam == state.schedule_end_edit as isize
                || lparam == state.schedule_note_edit as isize)
                && (wparam >> 16) & 0xFFFF == EN_CHANGE as WPARAM =>
        {
            let title = unsafe { read_edit_text(state.schedule_title_edit) };
            let start = unsafe { read_edit_text(state.schedule_start_edit) };
            let end = unsafe { read_edit_text(state.schedule_end_edit) };
            let note = unsafe { read_edit_text(state.schedule_note_edit) };
            unsafe {
                EnableWindow(
                    state.schedule_add,
                    i32::from(schedule_add_enabled(&title, &start, &end, &note)),
                );
            }
            0
        }
        Win::WM_COMMAND if wparam & 0xFFFF == AUX_BUILDER_ADD_ID => {
            let field_index =
                unsafe { Win::SendMessageW(state.field_combo, Win::CB_GETCURSEL, 0, 0) };
            let operator_index =
                unsafe { Win::SendMessageW(state.operator_combo, Win::CB_GETCURSEL, 0, 0) };
            let Some(field) = SmartBuilderField::from_index(field_index) else {
                return 0;
            };
            let Some(operator) = SmartBuilderOperator::from_index(field, operator_index) else {
                return 0;
            };
            let value = unsafe { read_edit_text(state.value_edit) };
            match parse_smart_builder_condition(field, operator, &value).and_then(|condition| {
                let current = unsafe { read_edit_text(state.builder_expr_edit) };
                append_structured_smart_condition(
                    if current.trim().is_empty() {
                        None
                    } else {
                        Some(current.as_str())
                    },
                    condition,
                )
            }) {
                Ok(Some(expression)) => {
                    let text = wide_utf16(&expression);
                    unsafe { Win::SetWindowTextW(state.builder_expr_edit, text.as_ptr()) };
                    let title = unsafe { read_edit_text(state.title_edit) };
                    let query = unsafe { read_edit_text(state.query_edit) };
                    EnableWindow(
                        state.smart_save,
                        i32::from(smart_save_enabled(&title, &query, &expression)),
                    );
                }
                Ok(None) => {}
                Err(error) => {
                    let text = wide_utf16(error);
                    let caption = wide_utf16("条件无效");
                    unsafe {
                        Win::MessageBoxW(
                            hwnd,
                            text.as_ptr(),
                            caption.as_ptr(),
                            Win::MB_OK | Win::MB_ICONWARNING,
                        );
                    }
                }
            }
            0
        }
        Win::WM_COMMAND if (wparam >> 16) & 0xFFFF == LBN_SELCHANGE as WPARAM => {
            let selected = unsafe { Win::SendMessageW(state.list, LB_GETCURSEL, 0, 0) };
            if selected >= 0 {
                if state.kind == AuxKind::Builder {
                    let index = selected as usize;
                    if let Some(collection) = state.smart_collections.get(index) {
                        state.selected_smart = Some(index);
                        let title = wide_utf16(&collection.title);
                        let query = wide_utf16(&collection.query);
                        let builder_expr =
                            wide_utf16(collection.builder_expr.as_deref().unwrap_or(""));
                        unsafe { Win::SetWindowTextW(state.title_edit, title.as_ptr()) };
                        unsafe { Win::SetWindowTextW(state.query_edit, query.as_ptr()) };
                        unsafe {
                            Win::SetWindowTextW(state.builder_expr_edit, builder_expr.as_ptr())
                        };
                        EnableWindow(state.smart_run, 1);
                        EnableWindow(state.smart_delete, 1);
                    }
                    return 0;
                }
                if state.kind == AuxKind::Schedule {
                    let index = selected as usize;
                    if let Some(entry) = state.schedule_entries.get(index) {
                        state.selected_schedule = Some(index);
                        let title = wide_utf16(&entry.title);
                        let start = wide_utf16(
                            &format_schedule_timestamp(entry.starts_at_ms).unwrap_or_default(),
                        );
                        let end = wide_utf16(
                            &entry
                                .ends_at_ms
                                .and_then(format_schedule_timestamp)
                                .unwrap_or_default(),
                        );
                        let note = wide_utf16(&entry.note);
                        unsafe { Win::SetWindowTextW(state.schedule_title_edit, title.as_ptr()) };
                        unsafe { Win::SetWindowTextW(state.schedule_start_edit, start.as_ptr()) };
                        unsafe { Win::SetWindowTextW(state.schedule_end_edit, end.as_ptr()) };
                        unsafe { Win::SetWindowTextW(state.schedule_note_edit, note.as_ptr()) };
                        EnableWindow(state.schedule_delete, 1);
                    }
                    return 0;
                }
                unsafe {
                    PostMessageW(
                        state.main,
                        APP_AUX_TOGGLE,
                        state.kind as usize,
                        selected as LPARAM,
                    )
                };
            }
            0
        }
        Win::WM_COMMAND if wparam & 0xFFFF == AUX_SCHEDULE_ADD_ID => {
            let title = unsafe { read_edit_text(state.schedule_title_edit) };
            let start = unsafe { read_edit_text(state.schedule_start_edit) };
            let end = unsafe { read_edit_text(state.schedule_end_edit) };
            let note = unsafe { read_edit_text(state.schedule_note_edit) };
            if let Some(error) = schedule_input_error(&title, &start, &end, &note) {
                let text = wide_utf16(&error);
                let caption = wide_utf16("日程无效");
                unsafe {
                    Win::MessageBoxW(
                        hwnd,
                        text.as_ptr(),
                        caption.as_ptr(),
                        Win::MB_OK | Win::MB_ICONWARNING,
                    );
                }
                return 0;
            }
            let starts_at_ms = parse_schedule_datetime(&start).unwrap_or_default();
            let ends_at_ms = if end.trim().is_empty() {
                None
            } else {
                parse_schedule_datetime(&end)
            };
            unsafe {
                post_boxed_message(
                    state.main,
                    APP_AUX_SCHEDULE_COMMAND,
                    AUX_SCHEDULE_ADD_ID,
                    Box::new((title, starts_at_ms, ends_at_ms, note)),
                );
            }
            0
        }
        Win::WM_COMMAND if wparam & 0xFFFF == AUX_SCHEDULE_DELETE_ID => {
            if let Some(id) =
                selected_schedule_entry_id(&state.schedule_entries, state.selected_schedule)
            {
                unsafe {
                    PostMessageW(
                        state.main,
                        APP_AUX_SCHEDULE_COMMAND,
                        AUX_SCHEDULE_DELETE_ID,
                        id as LPARAM,
                    );
                }
            }
            0
        }
        Win::WM_COMMAND
            if (lparam == state.title_edit as isize || lparam == state.query_edit as isize)
                || lparam == state.builder_expr_edit as isize
                    && (wparam >> 16) & 0xFFFF == EN_CHANGE as WPARAM =>
        {
            let title = unsafe { read_edit_text(state.title_edit) };
            let query = unsafe { read_edit_text(state.query_edit) };
            let builder_expr = unsafe { read_edit_text(state.builder_expr_edit) };
            EnableWindow(
                state.smart_save,
                i32::from(smart_save_enabled(&title, &query, &builder_expr)),
            );
            0
        }
        Win::WM_COMMAND if wparam & 0xFFFF == AUX_SMART_SAVE_ID => {
            let title = read_edit_text(state.title_edit);
            let query = read_edit_text(state.query_edit);
            let builder_expr = read_edit_text(state.builder_expr_edit);
            let Ok(builder_expr) = normalized_smart_builder_expr(&builder_expr) else {
                return 0;
            };
            if smart_collection_input_error(&title, &query).is_some() {
                return 0;
            }
            unsafe {
                post_boxed_message(
                    state.main,
                    APP_AUX_SMART_COMMAND,
                    AUX_SMART_SAVE_ID,
                    Box::new((title, query, builder_expr)),
                );
            }
            0
        }
        Win::WM_COMMAND if wparam & 0xFFFF == AUX_SMART_RUN_ID => {
            if let Some(id) =
                selected_smart_collection_id(&state.smart_collections, state.selected_smart)
            {
                PostMessageW(
                    state.main,
                    APP_AUX_SMART_COMMAND,
                    AUX_SMART_RUN_ID,
                    id as LPARAM,
                );
            }
            0
        }
        Win::WM_COMMAND if wparam & 0xFFFF == AUX_SMART_DELETE_ID => {
            if let Some(id) =
                selected_smart_collection_id(&state.smart_collections, state.selected_smart)
            {
                PostMessageW(
                    state.main,
                    APP_AUX_SMART_COMMAND,
                    AUX_SMART_DELETE_ID,
                    id as LPARAM,
                );
            }
            0
        }
        Win::WM_COMMAND if wparam & 0xFFFF == AUX_CLOSE_ID => {
            unsafe { close_aux_window(hwnd, state) };
            0
        }
        APP_AUX_DATA => {
            let outcome = lparam as *mut AuxOutcome;
            if !outcome.is_null() {
                let outcome = unsafe { Box::from_raw(outcome) };
                set_aux_items(state, &outcome);
            }
            0
        }
        Win::WM_SYSCOMMAND if (wparam & 0xFFF0) == Win::SC_CLOSE as usize => {
            unsafe { close_aux_window(hwnd, state) };
            0
        }
        Win::WM_DESTROY => {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            unsafe {
                DeleteObject(state.font);
                DeleteObject(state.white_brush);
            }
            let _ = unsafe { Box::from_raw(state_ptr) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

unsafe fn close_aux_window(hwnd: HWND, state: &AuxState) {
    unsafe {
        PostMessageW(state.main, APP_AUX_CLOSED, state.kind as usize, 0);
        ShowWindow(hwnd, SW_HIDE);
    }
}

fn aux_font_controls(state: &AuxState) -> Vec<HWND> {
    [
        state.list,
        state.field_combo,
        state.operator_combo,
        state.value_edit,
        state.builder_add,
        state.title_edit,
        state.query_edit,
        state.builder_expr_edit,
        state.smart_save,
        state.smart_run,
        state.smart_delete,
        state.close,
        state.schedule_title_label,
        state.schedule_start_label,
        state.schedule_end_label,
        state.schedule_note_label,
        state.schedule_title_edit,
        state.schedule_start_edit,
        state.schedule_end_edit,
        state.schedule_note_edit,
        state.schedule_add,
        state.schedule_delete,
    ]
    .into_iter()
    .collect()
}

fn handle_command(state: &mut AppState, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let notification = (wparam >> 16) & 0xFFFF;
    if lparam == state.edit as isize && notification == EN_CHANGE as usize {
        state.state.query = unsafe { read_edit_text(state.edit) };
        state.state.selected = 0;
        state.state.scroll = 0;
        refresh_query_suggestions(state);
        unsafe {
            KillTimer(state.hwnd, SEARCH_TIMER);
            SetTimer(
                state.hwnd,
                SEARCH_TIMER,
                u32::try_from(DEBOUNCE.as_millis()).unwrap_or(70),
                None,
            );
            InvalidateRect(state.hwnd, std::ptr::null(), 0);
        }
        return 0;
    }
    if lparam == state.edit as isize {
        return 0;
    }
    match notification {
        TRAY_SHOW_HIDE => {
            toggle_main_window(state);
            0
        }
        TRAY_SEARCH => {
            if unsafe { IsWindowVisible(state.hwnd) } == 0 {
                toggle_main_window(state);
            }
            0
        }
        TRAY_QUIT => {
            unsafe { DestroyWindow(state.hwnd) };
            0
        }
        TRAY_SETTINGS => {
            unsafe { show_settings(state) };
            0
        }
        TRAY_FULL_SEARCH => {
            unsafe { show_full_search(state) };
            0
        }
        TRAY_INDEX_CONTROL => {
            request_index_control(state, !state.index_paused);
            0
        }
        1 => activate_selection(state),
        2 => hide_launcher(state) as LRESULT,
        3 => move_selection(state, lparam as i32),
        4 => reveal_selection(state),
        5 => toggle_duplicate_expansion(state, 1),
        6 => toggle_duplicate_expansion(state, -1),
        7 => {
            toggle_quicklook(state);
            0
        }
        20 => {
            adopt_query_suggestion(state, state.suggestion_index);
            0
        }
        21 => {
            if state.query_suggestions.is_empty() {
                hide_launcher(state);
            } else {
                clear_query_suggestions(state);
            }
            0
        }
        _ => 0,
    }
}

fn refresh_query_suggestions(state: &mut AppState) {
    let saved = state
        .saved_search_candidates
        .iter()
        .map(|(label, replacement)| TextCandidate { label, replacement })
        .collect::<Vec<_>>();
    let macros = state
        .query_macros
        .iter()
        .map(|entry| TextCandidate {
            label: entry.name.as_str(),
            replacement: entry.expansion.as_str(),
        })
        .collect::<Vec<_>>();
    let scopes = state
        .pinned_scope_candidates
        .iter()
        .map(|(label, replacement)| TextCandidate { label, replacement })
        .collect::<Vec<_>>();
    let next = if state.state.query.is_empty() {
        let recent: Vec<_> = state
            .open_history_entries
            .iter()
            .rev()
            .take(4)
            .map(|entry| TextCandidate {
                label: entry.path.as_str(),
                replacement: entry.path.as_str(),
            })
            .collect();
        let mut frequent_entries = state.open_history_entries.iter().collect::<Vec<_>>();
        frequent_entries.sort_by(|left, right| {
            right
                .open_count
                .cmp(&left.open_count)
                .then_with(|| right.opened_at_ms.cmp(&left.opened_at_ms))
        });
        let frequent: Vec<_> = frequent_entries
            .iter()
            .take(4)
            .map(|entry| TextCandidate {
                label: entry.path.as_str(),
                replacement: entry.path.as_str(),
            })
            .collect();
        revisit_suggestions(
            Some(&state.full_search_continue_query),
            &recent,
            &frequent,
            &saved,
        )
    } else {
        query_suggestions(
            &state.state.query,
            &state.query_history,
            &saved,
            &scopes,
            &[],
            &macros,
        )
    };
    if next != state.query_suggestions {
        state.query_suggestions = next;
        state.suggestion_index = 0;
        unsafe {
            apply_window_metrics(
                state.hwnd,
                std::ptr::from_mut(state).cast(),
                state.dpi,
                false,
            )
        };
    }
    state.suggestion_index = state
        .suggestion_index
        .min(state.query_suggestions.len().saturating_sub(1));
}

fn clear_query_suggestions(state: &mut AppState) {
    if state.query_suggestions.is_empty() {
        return;
    }
    state.query_suggestions.clear();
    state.suggestion_index = 0;
    unsafe {
        apply_window_metrics(
            state.hwnd,
            std::ptr::from_mut(state).cast(),
            state.dpi,
            false,
        )
    };
}

fn reload_pinned_scope_candidates(state: &mut AppState) {
    let path = pinned_scopes_path(
        state
            .full_search_saves_path
            .parent()
            .unwrap_or_else(|| Path::new(".")),
    );
    state.pinned_scope_candidates =
        pinned_scope_candidates(&load_pinned_scopes(&path), &state.source_roots);
}

fn adopt_query_suggestion(state: &mut AppState, index: usize) {
    let Some(suggestion) = state.query_suggestions.get(index) else {
        return;
    };
    let replacement = suggestion.replacement.clone();
    if matches!(
        suggestion.kind,
        QuerySuggestionKind::RecentFile | QuerySuggestionKind::FrequentFile
    ) {
        clear_query_suggestions(state);
        start_shell_action(state, ShellAction::Open, PathBuf::from(replacement));
        return;
    }
    let query = wide_utf16(&replacement);
    unsafe { Win::SetWindowTextW(state.edit, query.as_ptr()) };
    state.state.query = replacement;
    clear_query_suggestions(state);
    unsafe { KillTimer(state.hwnd, SEARCH_TIMER) };
    submit_search(state);
}

fn handle_ui_event(state: &mut AppState, event: UiEvent) {
    if let UiEvent::Search(SearchOutcome::QuickLookPreview {
        generation,
        object_id,
        path,
        bitmap,
    }) = &event
        && !state.full_search.is_null()
    {
        let full_ptr =
            unsafe { GetWindowLongPtrW(state.full_search, GWLP_USERDATA) } as *mut FullSearchState;
        if !full_ptr.is_null() {
            let full = unsafe { &mut *full_ptr };
            if !full.quicklook.is_null() && unsafe { IsWindowVisible(full.quicklook) } != 0 {
                handle_full_search_quicklook_preview(
                    full,
                    *generation,
                    *object_id,
                    path.clone(),
                    *bitmap,
                );
                return;
            }
        }
    }
    if let UiEvent::Search(SearchOutcome::QuickLookPreview { bitmap, .. }) = &event
        && unsafe { IsWindowVisible(state.quicklook) } == 0
    {
        if let Some(bitmap) = bitmap {
            unsafe { DeleteObject(*bitmap) };
        }
        return;
    }
    if let UiEvent::QuickLookNote(outcome) = &event
        && !state.full_search.is_null()
    {
        let full_ptr =
            unsafe { GetWindowLongPtrW(state.full_search, GWLP_USERDATA) } as *mut FullSearchState;
        if !full_ptr.is_null() {
            let full = unsafe { &mut *full_ptr };
            if !full.quicklook.is_null() {
                let quick_ptr = unsafe { GetWindowLongPtrW(full.quicklook, GWLP_USERDATA) }
                    as *mut QuickLookState;
                if !quick_ptr.is_null()
                    && unsafe { IsWindowVisible(full.quicklook) } != 0
                    && unsafe { (*quick_ptr).owner } == full.hwnd
                {
                    let quick = unsafe { &mut *quick_ptr };
                    if let Some(hit) = quick.hit.as_ref()
                        && quicklook_note_is_current(
                            outcome.generation,
                            outcome.object_id,
                            &outcome.path,
                            quick.generation,
                            hit.object_id,
                            &hit.path,
                        )
                    {
                        quick.note = outcome.note.clone();
                        unsafe { refresh_quicklook(quick_ptr) };
                    }
                    return;
                }
            }
        }
    }
    match event {
        UiEvent::Search(_) if unsafe { IsWindowVisible(state.hwnd) } == 0 => {}
        UiEvent::Search(outcome) => match outcome {
            SearchOutcome::Batch {
                generation,
                hits,
                evidence,
                terminal,
            } => {
                if generation == state.state.generation {
                    state.state.active_generation = generation;
                    let hit_count = hits.len();
                    let first_hit_name =
                        hits.first().map(|hit| hit.name.clone()).unwrap_or_default();
                    if !state.state.visible_order_locked {
                        let (selected, scroll) = preserve_selection(
                            &state.state.hits,
                            state.state.selected,
                            state.state.scroll,
                            &hits,
                        );
                        state.state.hits = hits;
                        state.state.evidence = evidence;
                        state.state.selected = selected;
                        state.state.scroll = scroll;
                    }
                    cancel_duplicate_hover(state);
                    let expanded_valid = state
                        .state
                        .hits
                        .iter()
                        .any(|hit| state.state.expanded_duplicate == Some(hit.object_id));
                    if !expanded_valid {
                        state.state.expanded_duplicate = None;
                    }
                    state.state.status = if terminal {
                        String::new()
                    } else {
                        "正在精排…".to_owned()
                    };
                    if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                        smoke_merge(
                            path.as_path(),
                            "backend_search_ok",
                            serde_json::Value::from(true),
                        );
                        smoke_merge(
                            path.as_path(),
                            "search_hit_count",
                            serde_json::Value::from(hit_count),
                        );
                        smoke_merge(
                            path.as_path(),
                            "search_hit_name",
                            serde_json::Value::from(first_hit_name),
                        );
                    }
                    unsafe {
                        apply_window_metrics(
                            state.hwnd,
                            std::ptr::from_mut(state).cast(),
                            state.dpi,
                            false,
                        );
                        InvalidateRect(state.hwnd, std::ptr::null(), 0);
                    }
                }
            }
            SearchOutcome::Error {
                generation,
                message,
            } => {
                if generation == state.state.generation {
                    state.state.status = message.clone();
                    unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
                }
            }
            SearchOutcome::Context { .. } => {}
            SearchOutcome::CreatedMetadata { .. } => {}
            SearchOutcome::GalleryPreview { .. } => {}
            SearchOutcome::InspectorPreview { .. } => {}
            SearchOutcome::QuickLookPreview {
                generation,
                object_id,
                path,
                bitmap,
            } => {
                if unsafe { IsWindowVisible(state.quicklook) } == 0 {
                    if let Some(bitmap) = bitmap {
                        unsafe { DeleteObject(bitmap) };
                    }
                    return;
                }
                if !quicklook_preview_is_current(
                    generation,
                    object_id,
                    &path,
                    state.state.generation,
                    state
                        .state
                        .hits
                        .get(state.state.selected)
                        .map(|hit| hit.object_id)
                        .unwrap_or_default(),
                    state
                        .state
                        .hits
                        .get(state.state.selected)
                        .map(|hit| hit.path.as_str())
                        .unwrap_or_default(),
                ) {
                    if let Some(bitmap) = bitmap {
                        unsafe { DeleteObject(bitmap) };
                    }
                    return;
                }
                let quicklook_ptr = unsafe { GetWindowLongPtrW(state.quicklook, GWLP_USERDATA) }
                    as *mut QuickLookState;
                if quicklook_ptr.is_null() {
                    if let Some(bitmap) = bitmap {
                        unsafe { DeleteObject(bitmap) };
                    }
                    return;
                }
                match bitmap {
                    Some(bitmap) => unsafe { set_quicklook_preview_bitmap(quicklook_ptr, bitmap) },
                    None => unsafe {
                        (*quicklook_ptr).preview_failed = true;
                        (*quicklook_ptr).preview_request = None;
                        layout_quicklook(quicklook_ptr);
                    },
                }
                unsafe { refresh_quicklook(quicklook_ptr) };
            }
        },
        UiEvent::QuickLookNote(outcome) => {
            if state.quicklook.is_null() {
                return;
            }
            let quicklook_ptr =
                unsafe { GetWindowLongPtrW(state.quicklook, GWLP_USERDATA) } as *mut QuickLookState;
            if quicklook_ptr.is_null() {
                return;
            }
            let Some(hit) = (unsafe { (*quicklook_ptr).hit.as_ref() }) else {
                return;
            };
            if !quicklook_note_is_current(
                outcome.generation,
                outcome.object_id,
                &outcome.path,
                unsafe { (*quicklook_ptr).generation },
                hit.object_id,
                &hit.path,
            ) {
                return;
            }
            unsafe {
                (*quicklook_ptr).note = outcome.note;
                refresh_quicklook(quicklook_ptr);
            }
        }
        UiEvent::InspectorNote(outcome) => {
            if state.full_search.is_null() {
                return;
            }
            let full_state = unsafe { GetWindowLongPtrW(state.full_search, GWLP_USERDATA) }
                as *mut FullSearchState;
            if full_state.is_null() || unsafe { (*full_state).inspector.is_null() } {
                return;
            }
            let inspector_ptr = unsafe { GetWindowLongPtrW((*full_state).inspector, GWLP_USERDATA) }
                as *mut InspectorState;
            if inspector_ptr.is_null() {
                return;
            }
            let Some(hit) = (unsafe { (*inspector_ptr).hit.as_ref() }) else {
                return;
            };
            if !inspector_note_is_current(
                outcome.generation,
                outcome.object_id,
                &outcome.path,
                unsafe { (*inspector_ptr).generation },
                hit.object_id,
                &hit.path,
            ) {
                return;
            }
            unsafe {
                match &outcome.result {
                    Ok(note) => {
                        (*inspector_ptr).note = note.clone();
                        if outcome.operation == InspectorNoteOperation::Delete {
                            (*inspector_ptr).note_request = None;
                            Win::SetWindowTextW(
                                (*inspector_ptr).note_title,
                                wide_utf16("").as_ptr(),
                            );
                            Win::SetWindowTextW(
                                (*inspector_ptr).note_body,
                                wide_utf16("").as_ptr(),
                            );
                            set_inspector_note_status(inspector_ptr, "备注已删除");
                        } else if outcome.operation == InspectorNoteOperation::Save {
                            (*inspector_ptr).note_request = None;
                            set_inspector_note_status(inspector_ptr, "备注已保存");
                            request_inspector_note_from_state(inspector_ptr);
                        } else {
                            set_inspector_note_status(inspector_ptr, "");
                        }
                        show_inspector_tab(inspector_ptr, (*inspector_ptr).active_tab);
                    }
                    Err(error) => {
                        (*inspector_ptr).metadata_request = None;
                        set_inspector_note_status(inspector_ptr, error);
                    }
                }
            }
        }
        UiEvent::InspectorMetadata(outcome) => {
            if state.full_search.is_null() {
                return;
            }
            let full_state = unsafe { GetWindowLongPtrW(state.full_search, GWLP_USERDATA) }
                as *mut FullSearchState;
            if full_state.is_null() || unsafe { (*full_state).inspector.is_null() } {
                return;
            }
            let inspector_ptr = unsafe { GetWindowLongPtrW((*full_state).inspector, GWLP_USERDATA) }
                as *mut InspectorState;
            if inspector_ptr.is_null() {
                return;
            }
            let Some(hit) = (unsafe { (*inspector_ptr).hit.as_ref() }) else {
                return;
            };
            let outcome_ok = outcome.result.is_ok();
            if !inspector_metadata_request_is_current(
                outcome.request_id,
                outcome.object_id,
                &outcome.path,
                unsafe { (*inspector_ptr).metadata_request_id },
                hit.object_id,
                &hit.path,
            ) {
                return;
            }
            unsafe {
                match &outcome.result {
                    Ok(metadata) => {
                        (*inspector_ptr).metadata = metadata.clone();
                        (*inspector_ptr).metadata_request = None;
                        (*inspector_ptr).metadata_mutation_in_flight = false;
                        match outcome.operation {
                            InspectorMetadataOperation::Load => {
                                set_inspector_note_status(inspector_ptr, "")
                            }
                            InspectorMetadataOperation::Favorite => {
                                set_inspector_note_status(inspector_ptr, "收藏状态已更新")
                            }
                            InspectorMetadataOperation::TagAdd => {
                                set_inspector_note_status(inspector_ptr, "标签已添加");
                                Win::SetWindowTextW(
                                    (*inspector_ptr).tag_edit,
                                    wide_utf16("").as_ptr(),
                                );
                            }
                            InspectorMetadataOperation::TagRemove => {
                                set_inspector_note_status(inspector_ptr, "标签已移除")
                            }
                        }
                        if let Some(path) = std::env::var_os(SMOKE_ENV)
                            .filter(|_| outcome_ok)
                            .map(PathBuf::from)
                        {
                            let key = match outcome.operation {
                                InspectorMetadataOperation::Load => "inspector_metadata_loaded",
                                InspectorMetadataOperation::Favorite => {
                                    "inspector_favorite_updated"
                                }
                                InspectorMetadataOperation::TagAdd => "inspector_tag_added",
                                InspectorMetadataOperation::TagRemove => "inspector_tag_removed",
                            };
                            smoke_merge(&path, key, serde_json::Value::from(true));
                            smoke_merge(
                                &path,
                                "inspector_metadata_favorite",
                                serde_json::Value::from((*inspector_ptr).metadata.favorite),
                            );
                            smoke_merge(
                                &path,
                                "inspector_metadata_tag_count",
                                serde_json::Value::from((*inspector_ptr).metadata.tags.len()),
                            );
                        }
                        show_inspector_tab(inspector_ptr, (*inspector_ptr).active_tab);
                    }
                    Err(error) => {
                        (*inspector_ptr).metadata_request = None;
                        (*inspector_ptr).metadata_mutation_in_flight = false;
                        set_inspector_note_status(inspector_ptr, error);
                    }
                }
            }
        }
        UiEvent::Aux(outcome) => {
            let outcome = if matches!(outcome, AuxOutcome::Filters(_)) {
                AuxOutcome::Filters(filter_panel_rows(&state.extra_filters, state.time_preset))
            } else {
                outcome
            };
            if let AuxOutcome::Sources(items) = &outcome {
                state.source_root_ids = items.iter().map(|(id, _, _)| *id).collect();
                let source_roots = items
                    .iter()
                    .filter(|(_, _, enabled)| *enabled)
                    .map(|(id, path, _)| (*id, path.clone()))
                    .collect::<Vec<_>>();
                state.source_roots = source_roots.clone();
                reload_pinned_scope_candidates(state);
                if !state.full_search.is_null() {
                    unsafe {
                        post_boxed_message(
                            state.full_search,
                            APP_FULL_SEARCH_SOURCES,
                            0,
                            Box::new(source_roots),
                        );
                    }
                }
            }
            if let Some(kind) = state.active_aux {
                let index = aux_index(kind);
                if !state.aux[index].is_null() {
                    unsafe {
                        post_boxed_message(state.aux[index], APP_AUX_DATA, 0, Box::new(outcome));
                    }
                }
            }
        }
        UiEvent::Settings(outcome) => {
            state.index_paused = outcome.status.paused;
            let welcome_active =
                !state.welcome.is_null() && unsafe { IsWindowVisible(state.welcome) } != 0;
            if welcome_active {
                unsafe { post_boxed_message(state.welcome, APP_WELCOME_DATA, 0, outcome) };
            } else if !state.onboarding_completed
                || (outcome.roots.is_empty() && !state.welcome_shown)
            {
                show_welcome(state);
            } else if !state.settings.is_null() {
                unsafe { post_boxed_message(state.settings, APP_SETTINGS_DATA, 0, outcome) };
            }
        }
        UiEvent::Shell(action, path, result) => {
            if let Some(path) = std::env::var_os(SMOKE_ENV).map(PathBuf::from) {
                let success = result.is_ok();
                let action_name = shell_action_smoke_name(&action);
                let result_key = format!("shell_{action_name}_ok");
                smoke_merge(
                    path.as_path(),
                    &result_key,
                    serde_json::Value::from(success),
                );
                if let Err(error) = &result {
                    smoke_merge(
                        path.as_path(),
                        &format!("shell_{action_name}_error"),
                        serde_json::Value::from(error.clone()),
                    );
                }
            }
            state.state.status = match &result {
                Ok(()) => String::new(),
                Err(error) => format!("操作失败：{error}"),
            };
            if result.is_ok() && action == ShellAction::Open {
                record_open_history(state, &path);
            }
            if result.is_ok() && shell_success_hides_launcher(&action) {
                hide_launcher(state);
            }
            unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
        }
        UiEvent::SettingsShell(_action, result) => {
            if !state.settings.is_null() {
                let settings_ptr = unsafe { GetWindowLongPtrW(state.settings, GWLP_USERDATA) }
                    as *mut SettingsState;
                if !settings_ptr.is_null() {
                    let settings = unsafe { &mut *settings_ptr };
                    let message = match &result {
                        Ok(()) => "终端测试已启动",
                        Err(error) => &format!("终端测试失败：{error}"),
                    };
                    set_settings_status(settings, message);
                }
            }
        }
        UiEvent::FullSearch(outcome) => {
            let window = state.full_search;
            if !window.is_null() {
                unsafe { post_boxed_message(window, APP_FULL_SEARCH_DATA, 0, Box::new(outcome)) };
            }
        }
        UiEvent::SmartRun(collection) => {
            unsafe { show_full_search(state) };
            if !state.full_search.is_null() {
                unsafe {
                    post_boxed_message(state.full_search, APP_FULL_SEARCH_SMART_RUN, 0, collection)
                };
            }
        }
        UiEvent::FullSearchShell(action, path, result) => {
            let window = state.full_search;
            let succeeded = result.is_ok();
            if !window.is_null() {
                unsafe { post_boxed_message(window, APP_FULL_SEARCH_STATUS, 0, Box::new(result)) };
            }
            if succeeded && action == ShellAction::Open {
                record_open_history(state, &path);
            }
        }
        UiEvent::FullSearchBufferCollections(result) => {
            if !state.full_search.is_null() {
                unsafe {
                    post_boxed_message(
                        state.full_search,
                        APP_FULL_SEARCH_BUFFER_COLLECTIONS,
                        0,
                        result,
                    )
                };
            }
        }
        UiEvent::FullSearchBufferAdd(result) => {
            if !state.full_search.is_null() {
                unsafe {
                    post_boxed_message(state.full_search, APP_FULL_SEARCH_BUFFER_ADD, 0, result)
                };
            }
        }
    }
}

fn submit_search(state: &mut AppState) {
    if state.state.query.is_empty() {
        cancel_duplicate_hover(state);
        state.state.hits.clear();
        state.state.evidence.clear();
        state.state.status.clear();
        state.state.selected = 0;
        state.state.scroll = 0;
        state.state.expanded_duplicate = None;
        state.state.submitted_query.clear();
        state.state.generation = state.state.generation.wrapping_add(1);
        state.state.visible_order_locked = false;
        unsafe {
            apply_window_metrics(
                state.hwnd,
                std::ptr::from_mut(state).cast(),
                state.dpi,
                false,
            )
        };
        return;
    }
    state.state.generation = state.state.generation.wrapping_add(1);
    state.state.submitted_query = state.state.query.clone();
    state.state.selected = 0;
    state.state.scroll = 0;
    state.state.visible_order_locked = false;
    state.state.expanded_duplicate = None;
    cancel_duplicate_hover(state);
    let mut filters = state.state.filter.filters();
    if let Some(root) = state.selected_root {
        filters.push(SearchFilter::RootId(root as u64));
    }
    filters.extend(state.extra_filters.iter().cloned());
    if let Some(preset) = state.time_preset
        && let Some((start, end)) = full_search_time_bounds(
            preset,
            CivilDate {
                year: 1970,
                month: 1,
                day: 1,
            },
            CivilDate {
                year: 1970,
                month: 1,
                day: 1,
            },
        )
    {
        filters.push(SearchFilter::MTimeStart(start));
        filters.push(SearchFilter::MTimeEnd(end));
    }
    let chip_filters = filter_chip_filters(&state.state.query);
    if filters.len() + chip_filters.len() > MAX_SEARCH_FILTERS {
        state.state.status = "筛选条件过多，请减少后重试".to_owned();
        unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
        return;
    }
    filters.extend(chip_filters);
    if state
        .tx
        .try_send(WorkerJob::Search {
            query: state.state.query.clone(),
            generation: state.state.generation,
            filters,
            options: state.search_options,
        })
        .is_err()
    {
        state.state.status = "搜索请求队列已满".to_owned();
    } else {
        record_query_history(state, &state.state.query.clone());
    }
    unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
}

fn activate_selection(state: &mut AppState) -> LRESULT {
    let Some(hit) = state.state.hits.get(state.state.selected).cloned() else {
        return 0;
    };
    let path = PathBuf::from(&hit.path);
    let action = match state.default_open {
        DefaultOpenAction::Open => ShellAction::Open,
        DefaultOpenAction::Reveal => ShellAction::Reveal,
    };
    start_shell_action(state, action, path);
    0
}

fn activate_duplicate_selection(state: &mut AppState, sample_index: usize) -> LRESULT {
    let Some(hit) = state.state.hits.get(state.state.selected) else {
        return 0;
    };
    let Some(sample) = hit.duplicate_sample.get(sample_index) else {
        return 0;
    };
    let path = PathBuf::from(&sample.path);
    let action = match state.default_open {
        DefaultOpenAction::Open => ShellAction::Open,
        DefaultOpenAction::Reveal => ShellAction::Reveal,
    };
    start_shell_action(state, action, path);
    0
}

fn toggle_duplicate_expansion(state: &mut AppState, direction: i32) -> LRESULT {
    let Some(hit) = state.state.hits.get(state.state.selected) else {
        return 0;
    };
    if hit.duplicates == 0 {
        return 0;
    }
    let selected_id = hit.object_id;
    let expanded = state.state.expanded_duplicate == Some(selected_id);
    state.state.expanded_duplicate = if direction > 0 && !expanded {
        Some(selected_id)
    } else if direction < 0 && expanded {
        None
    } else {
        state.state.expanded_duplicate
    };
    unsafe {
        apply_window_metrics(
            state.hwnd,
            std::ptr::from_mut(state).cast(),
            state.dpi,
            false,
        );
        InvalidateRect(state.hwnd, std::ptr::null(), 0);
    }
    0
}

fn reveal_selection(state: &mut AppState) -> LRESULT {
    let Some(hit) = state.state.hits.get(state.state.selected).cloned() else {
        return 0;
    };
    let path = PathBuf::from(&hit.path);
    start_shell_action(state, ShellAction::Reveal, path);
    0
}

fn move_selection(state: &mut AppState, delta: i32) -> LRESULT {
    if state.state.hits.is_empty() {
        return 0;
    }
    state.state.visible_order_locked = true;
    let next = state.state.selected as i64 + i64::from(delta);
    state.state.selected =
        usize::try_from(next.clamp(0, state.state.hits.len() as i64 - 1)).unwrap_or(0);
    ensure_selected_visible(state);
    unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
    0
}

fn ensure_selected_visible(state: &mut AppState) {
    if state.state.selected < state.state.scroll {
        state.state.scroll = state.state.selected;
    } else if state.state.selected >= state.state.scroll + MAX_VISIBLE_ROWS {
        state.state.scroll = state.state.selected + 1 - MAX_VISIBLE_ROWS;
    }
}

fn scroll_by(state: &mut AppState, delta: i32) {
    if delta == 0 || state.state.hits.len() <= MAX_VISIBLE_ROWS {
        return;
    }
    state.state.visible_order_locked = true;
    let next = state.state.scroll as i64 + i64::from(delta);
    let max = state.state.hits.len() - MAX_VISIBLE_ROWS;
    state.state.scroll = usize::try_from(next.clamp(0, max as i64)).unwrap_or(0);
    unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
}
fn update_hover(state: &mut AppState, point: POINT) {
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(state.hwnd, &mut client) };
    if suggestion_at(state, client, point).is_some() {
        if state.state.hover_item.is_some() || state.state.hover_button.is_some() {
            state.state.hover_item = None;
            state.state.hover_button = None;
            unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
        }
        return;
    }
    let item = visible_item_at(state, client, point);
    let button = footer_button_at(state, client, point);
    if item.is_some() {
        state.state.visible_order_locked = true;
    }
    if item != state.state.hover_item || button != state.state.hover_button {
        state.state.hover_item = item;
        state.state.hover_button = button;
        start_duplicate_hover_timer(state);
        unsafe {
            InvalidateRect(state.hwnd, std::ptr::null(), 0);
            let mut event = TRACKMOUSEEVENT {
                cbSize: u32::try_from(std::mem::size_of::<TRACKMOUSEEVENT>()).unwrap_or(u32::MAX),
                dwFlags: TME_LEAVE,
                hwndTrack: state.hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut event);
        }
    }
}

fn handle_click(state: &mut AppState, point: POINT) {
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(state.hwnd, &mut client) };
    if let Some(index) = suggestion_at(state, client, point) {
        state.suggestion_index = index;
        adopt_query_suggestion(state, index);
        return;
    }
    if let Some((index, close)) = filter_chip_at(state, point) {
        if close {
            let Some(next_query) = remove_filter_chip_token(&state.state.query, index) else {
                return;
            };
            let query = wide_utf16(&next_query);
            unsafe { Win::SetWindowTextW(state.edit, query.as_ptr()) };
            state.state.query = next_query;
            unsafe { KillTimer(state.hwnd, SEARCH_TIMER) };
            submit_search(state);
        } else {
            let Some((start, end)) = filter_chip_utf16_span(&state.state.query, index) else {
                return;
            };
            unsafe {
                SetFocus(state.edit);
                Win::SendMessageW(state.edit, EM_SETSEL, start as WPARAM, end as LPARAM);
            }
        }
        return;
    }
    if let Some(index) = footer_button_at(state, client, point) {
        open_aux(state, aux_kind(index));
        return;
    }
    if let Some(index) = tab_at(state, client, point) {
        state.state.filter = FilterKind::from_index(index);
        submit_search(state);
        return;
    }
    if let Some(item) = visible_item_at(state, client, point) {
        state.state.visible_order_locked = true;
        match item {
            VisibleItem::Row(row) => {
                state.state.selected = row;
                activate_selection(state);
            }
            VisibleItem::Duplicate(row, sample_index) => {
                state.state.selected = row;
                activate_duplicate_selection(state, sample_index);
            }
        }
        return;
    }
    unsafe {
        SetFocus(state.edit);
        Win::SendMessageW(state.edit, EM_SETSEL, 0, -1)
    };
}

fn start_duplicate_hover_timer(state: &mut AppState) {
    cancel_duplicate_hover(state);
    let Some(VisibleItem::Row(row)) = state.state.hover_item else {
        return;
    };
    let Some(hit) = state.state.hits.get(row) else {
        return;
    };
    if state.duplicate_hover_ms == 0 || hit.duplicates == 0 {
        return;
    }
    state.hover_started = Some(Instant::now());
    unsafe { SetTimer(state.hwnd, DUPLICATE_TIMER, state.duplicate_hover_ms, None) };
}

fn cancel_duplicate_hover(state: &mut AppState) {
    state.hover_started = None;
    unsafe { KillTimer(state.hwnd, DUPLICATE_TIMER) };
}

fn apply_duplicate_hover_timeout(state: &mut AppState) {
    state.hover_started = None;
    let Some(VisibleItem::Row(row)) = state.state.hover_item else {
        return;
    };
    let Some(hit) = state.state.hits.get(row) else {
        return;
    };
    if hit.duplicates == 0 {
        return;
    }
    state.state.expanded_duplicate = Some(hit.object_id);
    unsafe {
        apply_window_metrics(
            state.hwnd,
            std::ptr::from_mut(state).cast(),
            state.dpi,
            false,
        );
        InvalidateRect(state.hwnd, std::ptr::null(), 0);
    }
}

fn open_aux(state: &mut AppState, kind: AuxKind) {
    let next = next_aux_kind(state.active_aux, kind);
    if unsafe { Win::IsWindowVisible(state.hwnd) } == 0 {
        position_main(state);
    }
    if let Some(previous) = state.active_aux {
        let previous_hwnd = state.aux[aux_index(previous)];
        if unsafe { Win::IsWindow(previous_hwnd) } != 0 {
            unsafe { ShowWindow(previous_hwnd, SW_HIDE) };
        }
    }
    state.active_aux = next;
    if let Some(kind) = next {
        let index = aux_index(kind);
        let mut hwnd = state.aux[index];
        if hwnd.is_null() || unsafe { Win::IsWindow(hwnd) } == 0 {
            let module = unsafe { GetModuleHandleW(std::ptr::null()) };
            hwnd = unsafe { create_aux_window(module, state.hwnd, kind) };
            state.aux[index] = hwnd;
        }
        if hwnd.is_null() {
            state.active_aux = None;
            state.state.status = "无法创建辅助面板".to_owned();
            unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
            return;
        }
        position_aux(state, index);
        unsafe {
            ShowWindow(state.hwnd, SW_SHOW);
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd)
        };
        if state.tx.try_send(WorkerJob::Aux(kind)).is_err() {
            state.state.status = "辅助面板请求队列已满".to_owned();
            unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
        }
    }
}

fn next_aux_kind(active: Option<AuxKind>, requested: AuxKind) -> Option<AuxKind> {
    if active == Some(requested) {
        None
    } else {
        Some(requested)
    }
}

const FILTER_PANEL_RELATION_LABELS: [&str; 6] = [
    "重复文件",
    "有笔记",
    "在任意收藏中",
    "有 OCR",
    "有 ASR",
    "有图像语义",
];
const FILTER_PANEL_TIME_LABELS: [&str; 4] = ["今天", "本周", "本月", "今年"];
const FILTER_PANEL_RELATION_MAX: usize = 8;

fn filter_panel_relation(item: usize) -> Option<SearchFilter> {
    match item {
        0 => Some(SearchFilter::HasDuplicates),
        1 => Some(SearchFilter::HasNotes),
        2 => Some(SearchFilter::InAnyCollection),
        3 => Some(SearchFilter::HasOcr),
        4 => Some(SearchFilter::HasAsr),
        5 => Some(SearchFilter::HasImageSemantic),
        _ => None,
    }
}

fn filter_panel_time_preset(item: usize) -> Option<FullSearchTimeRange> {
    match item {
        6 => Some(FullSearchTimeRange::Today),
        7 => Some(FullSearchTimeRange::ThisWeek),
        8 => Some(FullSearchTimeRange::ThisMonth),
        9 => Some(FullSearchTimeRange::ThisYear),
        _ => None,
    }
}

fn next_filter_time_preset(
    current: Option<FullSearchTimeRange>,
    selected: FullSearchTimeRange,
) -> Option<FullSearchTimeRange> {
    if current == Some(selected) {
        None
    } else {
        Some(selected)
    }
}

fn filter_panel_rows(
    extra_filters: &[SearchFilter],
    time_preset: Option<FullSearchTimeRange>,
) -> Vec<String> {
    let mut rows =
        Vec::with_capacity(FILTER_PANEL_RELATION_LABELS.len() + FILTER_PANEL_TIME_LABELS.len());
    for (item, label) in FILTER_PANEL_RELATION_LABELS.iter().enumerate() {
        let active =
            filter_panel_relation(item).is_some_and(|filter| extra_filters.contains(&filter));
        rows.push(if active {
            format!("✓ {label}")
        } else {
            (*label).to_owned()
        });
    }
    for (item, label) in FILTER_PANEL_TIME_LABELS.iter().enumerate() {
        let active =
            filter_panel_time_preset(item + FILTER_PANEL_RELATION_LABELS.len()) == time_preset;
        rows.push(if active {
            format!("✓ {label}")
        } else {
            (*label).to_owned()
        });
    }
    rows
}

fn refresh_filters_aux(state: &AppState) {
    if state.active_aux != Some(AuxKind::Filters) {
        return;
    }
    let index = aux_index(AuxKind::Filters);
    if !state.aux[index].is_null() {
        unsafe {
            post_boxed_message(
                state.aux[index],
                APP_AUX_DATA,
                0,
                Box::new(AuxOutcome::Filters(filter_panel_rows(
                    &state.extra_filters,
                    state.time_preset,
                ))),
            );
        }
    }
}

fn toggle_aux_filter(state: &mut AppState, kind: usize, item: usize) {
    match aux_kind(kind) {
        AuxKind::Filters => {
            const RELATION_FILTERS: [SearchFilter; 6] = [
                SearchFilter::HasDuplicates,
                SearchFilter::HasNotes,
                SearchFilter::InAnyCollection,
                SearchFilter::HasOcr,
                SearchFilter::HasAsr,
                SearchFilter::HasImageSemantic,
            ];
            if let Some(filter) = RELATION_FILTERS.get(item) {
                if state.extra_filters.contains(filter) {
                    state.extra_filters.retain(|existing| existing != filter);
                } else if state.extra_filters.len() < FILTER_PANEL_RELATION_MAX {
                    state.extra_filters.push(filter.clone());
                }
                submit_search(state);
            } else if let Some(preset) = filter_panel_time_preset(item) {
                state.time_preset = next_filter_time_preset(state.time_preset, preset);
                submit_search(state);
            }
            refresh_filters_aux(state);
        }
        AuxKind::Sources => {
            state.selected_root = if item == 0 {
                None
            } else {
                state.source_root_ids.get(item - 1).copied()
            };
            submit_search(state);
        }
        _ => {}
    }
}

fn position_aux(state: &mut AppState, index: usize) {
    let hwnd = state.aux[index];
    if hwnd.is_null() {
        return;
    }
    let mut main_rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { Win::GetWindowRect(state.hwnd, &mut main_rect) };
    let dpi = unsafe { GetDpiForWindow(hwnd) as i32 }.max(BASE_DPI);
    let width = scaled(AUX_WIDTH_DP, dpi);
    let height = scaled(AUX_HEIGHT_DP, dpi);
    let monitor = unsafe { MonitorFromWindow(state.hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: u32::try_from(std::mem::size_of::<MONITORINFO>()).unwrap_or(u32::MAX),
        rcMonitor: RECT::default(),
        rcWork: RECT::default(),
        dwFlags: 0,
    };
    if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
        let (left, top) = aux_anchor(main_rect, info.rcWork, width, height, scaled(8, state.dpi));
        unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                left,
                top,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        return;
    }
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            main_rect.right + scaled(8, state.dpi),
            main_rect.top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

fn aux_anchor(main_rect: RECT, work_rect: RECT, width: i32, height: i32, gap: i32) -> (i32, i32) {
    let left = main_rect
        .right
        .saturating_add(gap)
        .min(work_rect.right.saturating_sub(width))
        .max(work_rect.left);
    let maximum_top = work_rect.bottom.saturating_sub(height).max(work_rect.top);
    let top = main_rect.top.clamp(work_rect.top, maximum_top);
    (left, top)
}

fn centered_origin(work_rect: RECT, width: i32, height: i32) -> (i32, i32) {
    let work_width = i64::from(work_rect.right) - i64::from(work_rect.left);
    let work_height = i64::from(work_rect.bottom) - i64::from(work_rect.top);
    let left = i64::from(work_rect.left) + ((work_width - i64::from(width)) / 2).max(0);
    let top = i64::from(work_rect.top) + ((work_height - i64::from(height)) / 2).max(0);
    let left = left
        .clamp(i64::from(work_rect.left), i64::from(work_rect.right))
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let top = top
        .clamp(i64::from(work_rect.top), i64::from(work_rect.bottom))
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    (left, top)
}

fn launcher_origin(monitor_rect: RECT, width: i32, height: i32) -> (i32, i32) {
    centered_origin(monitor_rect, width, height)
}

struct CursorPosition {
    found: bool,
    point: POINT,
}

unsafe fn monitor_from_position(hwnd: HWND, cursor: CursorPosition) -> HMONITOR {
    if cursor.found {
        unsafe { MonitorFromPoint(cursor.point, MONITOR_DEFAULTTONEAREST) }
    } else {
        let foreground = unsafe { Win::GetForegroundWindow() };
        if !foreground.is_null() {
            unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) }
        } else {
            unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }
        }
    }
}

unsafe fn monitor_work_area(monitor: HMONITOR) -> Option<MONITORINFO> {
    let mut info = MONITORINFO {
        cbSize: u32::try_from(std::mem::size_of::<MONITORINFO>()).unwrap_or(u32::MAX),
        rcMonitor: RECT::default(),
        rcWork: RECT::default(),
        dwFlags: 0,
    };
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info)
}

unsafe fn cursor_position() -> CursorPosition {
    let mut point = POINT { x: 0, y: 0 };
    let found = unsafe { GetPhysicalCursorPos(&mut point) } != 0
        || unsafe { Win::GetCursorPos(&mut point) } != 0;
    CursorPosition { found, point }
}

fn monitor_centers() -> Vec<POINT> {
    let mut centers: Vec<POINT> = Vec::new();
    unsafe extern "system" fn collect_monitor(
        monitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: isize,
    ) -> i32 {
        let centers = data as *mut Vec<POINT>;
        let mut info = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(u32::MAX),
            ..MONITORINFO::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 && !centers.is_null() {
            let rect = info.rcMonitor;
            unsafe {
                (*centers).push(POINT {
                    x: rect.left + (rect.right - rect.left) / 2,
                    y: rect.top + (rect.bottom - rect.top) / 2,
                });
            }
        }
        1
    }
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(collect_monitor),
            (&mut centers) as *mut Vec<POINT> as isize,
        );
    }
    centers
}

fn virtual_cursor_position(state: &AppState) -> CursorPosition {
    state.virtual_cursor.map_or_else(
        || unsafe { cursor_position() },
        |point| CursorPosition { found: true, point },
    )
}

fn set_virtual_cursor_monitor(state: &mut AppState, monitor_index: usize) -> bool {
    let centers = monitor_centers();
    let Some(&center) = centers.get(monitor_index) else {
        return false;
    };
    state.virtual_cursor = Some(center);
    true
}

fn set_virtual_cursor_from_env(state: &mut AppState) {
    if std::env::var_os(SMOKE_ENV).is_some()
        && let Some(index) = std::env::var("PS_GUI_NATIVE_SMOKE_CURSOR_INDEX")
            .ok()
            .and_then(|index| index.parse::<usize>().ok())
    {
        set_virtual_cursor_monitor(state, index);
    }
}

fn center_welcome_window(hwnd: HWND, width: i32, height: i32) {
    let cursor = unsafe { cursor_position() };
    let monitor = unsafe { monitor_from_position(hwnd, cursor) };
    let Some(info) = (unsafe { monitor_work_area(monitor) }) else {
        return;
    };
    let (left, top) = centered_origin(info.rcMonitor, width, height);
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            left,
            top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

unsafe fn center_window_on_current_monitor(hwnd: HWND) {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let Some(info) = (unsafe { monitor_work_area(monitor) }) else {
        return;
    };
    let mut rect = RECT::default();
    if unsafe { Win::GetWindowRect(hwnd, &mut rect) } == 0 {
        return;
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let (left, top) = centered_origin(info.rcMonitor, width, height);
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            left,
            top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

fn toggle_main_window(state: &mut AppState) {
    if unsafe { IsWindowVisible(state.hwnd) } != 0 {
        hide_launcher(state);
    } else {
        position_main(state);
        unsafe {
            ShowWindow(state.hwnd, SW_SHOW);
            SetForegroundWindow(state.hwnd);
            SetFocus(state.edit);
            if state.query_behavior == LauncherQueryBehavior::Clear {
                let empty = wide_utf16("");
                Win::SetWindowTextW(state.edit, empty.as_ptr());
                state.state.query.clear();
            } else {
                Win::SendMessageW(state.edit, EM_SETSEL, 0, -1);
            }
        };
        if state.query_behavior == LauncherQueryBehavior::Clear {
            submit_search(state);
        }
        if let Some(kind) = state.active_aux {
            let index = aux_index(kind);
            position_aux(state, index);
            unsafe { ShowWindow(state.aux[index], SW_SHOW) };
        }
    }
}

fn hide_launcher(state: &mut AppState) -> i32 {
    cancel_duplicate_hover(state);
    unsafe {
        KillTimer(state.hwnd, SEARCH_TIMER);
        KillTimer(state.hwnd, ANIMATION_TIMER);
    }
    state.height_animation = None;
    hide_active_aux(state);
    if !state.quicklook.is_null() {
        unsafe { ShowWindow(state.quicklook, SW_HIDE) };
    }
    unsafe { ShowWindow(state.hwnd, SW_HIDE) as i32 }
}

fn hide_active_aux(state: &mut AppState) {
    if let Some(kind) = state.active_aux {
        unsafe { ShowWindow(state.aux[aux_index(kind)], SW_HIDE) };
    }
}

fn position_main(state: &mut AppState) {
    let cursor = virtual_cursor_position(state);
    let monitor = unsafe { monitor_from_position(state.hwnd, cursor) };
    let Some(info) = (unsafe { monitor_work_area(monitor) }) else {
        return;
    };
    let mut dpi_x = 0_u32;
    let mut dpi_y = 0_u32;
    let monitor_dpi_ok =
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } == 0;
    let target_dpi = monitor_dpi(dpi_x, dpi_y, monitor_dpi_ok)
        .unwrap_or_else(|| unsafe { GetDpiForWindow(state.hwnd) as i32 }.max(BASE_DPI));
    unsafe {
        apply_window_metrics(
            state.hwnd,
            std::ptr::from_mut(state).cast(),
            target_dpi,
            false,
        )
    };
    let width = state.metrics.window_width;
    let height = desired_height(state);
    let (left, _) = launcher_origin(info.rcMonitor, width, height);
    let centered_top =
        info.rcMonitor.top + (info.rcMonitor.bottom - info.rcMonitor.top - height) / 2;
    state.height_animation = None;
    unsafe {
        KillTimer(state.hwnd, ANIMATION_TIMER);
        SetWindowPos(
            state.hwnd,
            std::ptr::null_mut(),
            left,
            centered_top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        apply_rounded_corners(state.hwnd, width, height, state.dpi);
        resize_child_controls(state);
        InvalidateRect(state.hwnd, std::ptr::null(), 0);
    }
}

fn monitor_dpi(dpi_x: u32, dpi_y: u32, succeeded: bool) -> Option<i32> {
    if !succeeded || dpi_x == 0 || dpi_y == 0 {
        return None;
    }
    let dpi_x = i32::try_from(dpi_x).ok()?;
    let dpi_y = i32::try_from(dpi_y).ok()?;
    Some(dpi_x.max(dpi_y))
}

unsafe fn apply_window_metrics(hwnd: HWND, state_ptr: *mut AppState, dpi: i32, _reposition: bool) {
    if state_ptr.is_null() {
        return;
    }
    let state = unsafe { &mut *state_ptr };
    let new_dpi = dpi.max(BASE_DPI);
    if new_dpi != state.dpi {
        unsafe { state.fonts.delete() };
        state.dpi = new_dpi;
        state.fonts = Fonts::new(new_dpi);
        unsafe { Win::SendMessageW(state.edit, Win::WM_SETFONT, state.fonts.input as WPARAM, 1) };
    }
    state.metrics = Metrics::for_dpi_density(new_dpi, state.ui_density);
    let target = desired_height(state);
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { Win::GetWindowRect(hwnd, &mut rect) };
    let current = rect.bottom - rect.top;
    if current == target {
        state.height_animation = None;
        unsafe { KillTimer(hwnd, ANIMATION_TIMER) };
    } else if !state.reduced_motion {
        state.height_animation = Some(HeightAnimation {
            from: current,
            to: target,
            started: Instant::now(),
        });
        unsafe { SetTimer(hwnd, ANIMATION_TIMER, 16, None) };
    }
    let height = state
        .height_animation
        .map(|animation| animated_height(&animation, Instant::now()))
        .unwrap_or(target);
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            rect.left,
            rect.top,
            state.metrics.window_width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        apply_rounded_corners(hwnd, state.metrics.window_width, height, new_dpi);
        resize_child_controls(state);
    }
}

fn desired_height(state: &AppState) -> i32 {
    let metrics = state.metrics;
    let suggestion_band = suggestions_band_height(state, state.dpi);
    let chip_band = filter_chip_band_height(&state.state.query, state.dpi) + suggestion_band;
    if state.state.hits.is_empty() {
        if state.state.query.is_empty() && state.state.status.is_empty() {
            return metrics.box_height + metrics.edge * 2;
        }
        return metrics.box_height + metrics.edge * 2 + chip_band.max(metrics.status_height);
    }
    let tabs_bottom = tabs_rect(metrics, state.dpi, chip_band).bottom;
    let rows = state
        .state
        .hits
        .len()
        .min(MAX_VISIBLE_ROWS)
        .saturating_sub(state.state.scroll);
    let result_height = (0..rows)
        .map(|index| visible_row_extent(state, index))
        .sum::<i32>();
    tabs_bottom + result_height + metrics.footer_height + metrics.edge
}

fn animated_height(animation: &HeightAnimation, now: Instant) -> i32 {
    let progress = if HEIGHT_ANIMATION.is_zero() {
        1.0
    } else {
        (now.saturating_duration_since(animation.started)
            .as_secs_f64()
            / HEIGHT_ANIMATION.as_secs_f64())
        .clamp(0.0, 1.0)
    };
    interpolate_height(animation.from, animation.to, ease_out_cubic(progress))
}

fn ease_out_cubic(progress: f64) -> f64 {
    let progress = progress.clamp(0.0, 1.0);
    1.0 - (1.0 - progress).powi(3)
}

fn interpolate_height(from: i32, to: i32, progress: f64) -> i32 {
    let offset = ((i64::from(to) - i64::from(from)) as f64 * progress).round() as i64;
    let next = i64::from(from) + offset;
    if to >= from {
        next.clamp(i64::from(from), i64::from(to))
    } else {
        next.clamp(i64::from(to), i64::from(from))
    }
    .try_into()
    .unwrap_or(to)
}

fn update_height_animation(state: &mut AppState) {
    let Some(animation) = state.height_animation else {
        return;
    };
    let now = Instant::now();
    let height = animated_height(&animation, now);
    let finished = now.saturating_duration_since(animation.started) >= HEIGHT_ANIMATION;
    if finished {
        state.height_animation = None;
        unsafe { KillTimer(state.hwnd, ANIMATION_TIMER) };
    }
    unsafe {
        SetWindowPos(
            state.hwnd,
            std::ptr::null_mut(),
            0,
            0,
            state.metrics.window_width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE,
        );
        apply_rounded_corners(state.hwnd, state.metrics.window_width, height, state.dpi);
        InvalidateRect(state.hwnd, std::ptr::null(), 0);
    };
}

fn current_metrics(state: &AppState) -> Metrics {
    state.metrics
}

unsafe fn resize_child_controls(state: &mut AppState) {
    if !state.edit.is_null() {
        SetWindowPos(
            state.edit,
            std::ptr::null_mut(),
            state.metrics.edit_left,
            state.metrics.edit_top,
            state.metrics.window_width - state.metrics.edit_left - state.metrics.edit_right,
            state.metrics.edit_height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}
unsafe fn paint_main(hwnd: HWND, state: &mut AppState) {
    let mut paint = std::mem::zeroed::<windows_sys::Win32::Graphics::Gdi::PAINTSTRUCT>();
    let hdc = unsafe { BeginPaint(hwnd, &mut paint) };
    if hdc.is_null() {
        return;
    }
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(hwnd, &mut client) };
    let width = (client.right - client.left).max(1);
    let height = (client.bottom - client.top).max(1);
    let memory = unsafe { CreateCompatibleDC(hdc) };
    let bitmap = unsafe { CreateCompatibleBitmap(hdc, width, height) };
    let old_bitmap = unsafe { SelectObject(memory, bitmap) };
    let background = unsafe { CreateSolidBrush(state.palette.background) };
    unsafe {
        FillRect(memory, &client, background);
        DeleteObject(background)
    };
    unsafe { draw_quick_search(memory, state, client) };
    unsafe { BitBlt(hdc, 0, 0, width, height, memory, 0, 0, SRCCOPY) };
    unsafe {
        SelectObject(memory, old_bitmap);
        DeleteObject(bitmap);
        DeleteDC(memory)
    };
    unsafe { EndPaint(hwnd, &paint) };
}

unsafe fn draw_quick_search(hdc: HDC, state: &mut AppState, client: RECT) {
    let metrics = current_metrics(state);
    let field = field_rect(metrics);
    unsafe {
        draw_round_rect(
            hdc,
            field,
            state.palette.field,
            state.palette.field_border,
            scaled(16, state.dpi),
        )
    };
    unsafe { draw_magnifier(hdc, state, field) };
    if state.state.query.is_empty() {
        let mut text_rect = field;
        text_rect.left = metrics.edit_left;
        text_rect.right -= metrics.edit_right;
        unsafe {
            draw_text_centered(
                hdc,
                "搜索电脑上的任何内容…",
                text_rect,
                state.palette.muted,
                state.fonts.input,
            )
        };
    }
    let suggestion_band = suggestions_band_height(state, state.dpi);
    if suggestion_band > 0 {
        let band = suggestions_rect(state, client);
        unsafe { fill_round_rect(hdc, band, state.palette.soft_fill, scaled(8, state.dpi)) };
        for (index, (rect, suggestion)) in suggestion_rects(state, client)
            .into_iter()
            .zip(state.query_suggestions.iter())
            .enumerate()
        {
            if state.suggestion_index == index {
                unsafe {
                    fill_round_rect(hdc, rect, state.palette.tab_active, scaled(6, state.dpi))
                };
            }
            let label = if suggestion.label.is_empty() {
                suggestion.replacement.as_str()
            } else {
                suggestion.label.as_str()
            };
            let text_rect = RECT {
                left: rect.left + scaled(10, state.dpi),
                right: rect.right - scaled(10, state.dpi),
                ..rect
            };
            unsafe { draw_text(hdc, label, text_rect, state.palette.text, state.fonts.body) };
        }
    }
    let chip_band = filter_chip_band_height(&state.state.query, state.dpi) + suggestion_band;
    let chips = parse_filter_chips(&state.state.query);
    let chip_rects = filter_chip_rects_for_chips(&chips, metrics, state.dpi, suggestion_band);
    let close_width = scaled(18, state.dpi);
    for (index, rect) in chip_rects.into_iter().enumerate() {
        let Some(rect) = rect else {
            continue;
        };
        let Some(chip) = chips.get(index) else {
            continue;
        };
        unsafe {
            draw_round_rect(
                hdc,
                rect,
                state.palette.soft_fill,
                state.palette.separator,
                scaled(13, state.dpi),
            )
        };
        let text_rect = RECT {
            left: rect.left + scaled(10, state.dpi),
            right: rect.right - close_width,
            ..rect
        };
        unsafe {
            draw_text(
                hdc,
                &chip.label,
                text_rect,
                state.palette.text,
                state.fonts.small,
            )
        };
        let close_rect = RECT {
            left: rect.right - close_width,
            right: rect.right,
            ..rect
        };
        unsafe {
            draw_text_centered(hdc, "×", close_rect, state.palette.muted, state.fonts.small)
        };
    }
    if state.state.hits.is_empty() {
        if !state.state.status.is_empty() {
            let status_rect = RECT {
                left: metrics.edit_left,
                top: field.bottom + chip_band + scaled(4, state.dpi),
                right: field.right,
                bottom: field.bottom + chip_band + metrics.status_height,
            };
            unsafe {
                draw_text(
                    hdc,
                    &state.state.status,
                    status_rect,
                    state.palette.accent,
                    state.fonts.small,
                )
            };
        }
        return;
    }
    let chip_band = filter_chip_band_height(&state.state.query, state.dpi);
    let tabs = tab_rects(metrics, state.dpi, chip_band);
    for (index, kind) in FilterKind::ALL.iter().enumerate() {
        let selected = state.state.filter == *kind;
        if selected {
            unsafe {
                fill_round_rect(
                    hdc,
                    tabs[index],
                    state.palette.tab_active,
                    scaled(8, state.dpi),
                )
            };
        }
        unsafe {
            draw_text_centered(
                hdc,
                kind.label(),
                tabs[index],
                if selected {
                    state.palette.text
                } else {
                    state.palette.muted
                },
                state.fonts.body,
            )
        };
    }
    for index in 0..MAX_VISIBLE_ROWS {
        let absolute = state.state.scroll + index;
        if absolute >= state.state.hits.len() {
            break;
        }
        unsafe { draw_result_row(hdc, state, absolute, row_rect(state, client, index)) };
    }
    let footer = footer_rect(metrics, client.bottom);
    let separator = RECT {
        left: 0,
        top: footer.top,
        right: client.right,
        bottom: footer.top + 1,
    };
    let separator_brush = unsafe { CreateSolidBrush(state.palette.separator) };
    unsafe {
        FillRect(hdc, &separator, separator_brush);
        DeleteObject(separator_brush)
    };
    let buttons = aux_button_rects(state, client);
    if !state.state.status.is_empty() {
        let status_rect = RECT {
            left: metrics.edge,
            top: footer.top,
            right: buttons[0].left - scaled(4, state.dpi),
            bottom: footer.bottom,
        };
        unsafe {
            draw_text(
                hdc,
                &state.state.status,
                status_rect,
                state.palette.muted,
                state.fonts.small,
            )
        };
    }
    for (index, rect) in buttons.iter().enumerate() {
        let active = state.active_aux == Some(aux_kind(index));
        let hovered = state.state.hover_button == Some(index);
        if active || hovered {
            unsafe { fill_round_rect(hdc, *rect, state.palette.soft_fill, scaled(8, state.dpi)) };
        }
        unsafe {
            draw_text_centered(
                hdc,
                AUX_LABELS[index],
                *rect,
                if active {
                    state.palette.accent
                } else {
                    state.palette.muted
                },
                state.fonts.small,
            )
        };
    }
}

unsafe fn draw_result_row(hdc: HDC, state: &mut AppState, index: usize, rect: RECT) {
    let selected = state.state.selected == index;
    let hovered = state.state.hover_item == Some(VisibleItem::Row(index));
    if selected || hovered {
        let inset = scaled(6, state.dpi);
        let hover = RECT {
            left: rect.left + inset,
            top: rect.top + 1,
            right: rect.right - inset,
            bottom: rect.bottom - 1,
        };
        let fill = if selected {
            state.palette.tab_active
        } else {
            state.palette.row_hover
        };
        unsafe { fill_round_rect(hdc, hover, fill, scaled(9, state.dpi)) };
    }
    let hit = &state.state.hits[index];
    let badge_size = scaled(34, state.dpi);
    let badge_left = rect.left + scaled(10, state.dpi);
    let badge_top = rect.top + (rect.bottom - rect.top - badge_size) / 2;
    let badge = RECT {
        left: badge_left,
        top: badge_top,
        right: badge_left + badge_size,
        bottom: badge_top + badge_size,
    };
    unsafe { fill_round_rect(hdc, badge, state.palette.soft_fill, scaled(8, state.dpi)) };
    unsafe {
        draw_text_centered(
            hdc,
            type_badge_label(hit),
            badge,
            state.palette.muted,
            state.fonts.small,
        )
    };
    let text_left = badge.right + scaled(12, state.dpi);
    let evidence = state.state.evidence.get(index).cloned().flatten();
    let title_rect = RECT {
        left: text_left,
        top: rect.top + scaled(3, state.dpi),
        right: rect.right - scaled(52, state.dpi),
        bottom: rect.top + scaled(27, state.dpi),
    };
    unsafe {
        draw_text(
            hdc,
            &hit.name,
            title_rect,
            state.palette.text,
            state.fonts.title,
        )
    };
    if let Some(evidence) = evidence {
        let text = if evidence.snippet.is_empty() {
            evidence_kind_label(&evidence.kind).to_owned()
        } else {
            format!(
                "{} · {}",
                evidence_kind_label(&evidence.kind),
                evidence.snippet
            )
        };
        let evidence_rect = RECT {
            left: text_left,
            top: rect.top + scaled(28, state.dpi),
            right: rect.right - scaled(16, state.dpi),
            bottom: rect.top + scaled(47, state.dpi),
        };
        unsafe {
            draw_text(
                hdc,
                &text,
                evidence_rect,
                state.palette.muted,
                state.fonts.body,
            )
        };
    }
    let path = middle_ellipsis(&hit.path, 78);
    let meta_rect = RECT {
        left: text_left,
        top: rect.top + scaled(48, state.dpi),
        right: rect.right - scaled(16, state.dpi),
        bottom: rect.top + scaled(60, state.dpi),
    };
    unsafe {
        draw_text(
            hdc,
            &path,
            meta_rect,
            state.palette.muted,
            state.fonts.small,
        )
    };
    if duplicate_badge_visible(state.duplicate_badge, usize::from(hit.duplicates)) {
        let badge = RECT {
            left: rect.right - scaled(48, state.dpi),
            top: rect.top + scaled(8, state.dpi),
            right: rect.right - scaled(8, state.dpi),
            bottom: rect.top + scaled(32, state.dpi),
        };
        unsafe {
            draw_text(
                hdc,
                &format!("×{}", hit.duplicates + 1),
                badge,
                state.palette.accent,
                state.fonts.body,
            )
        };
    }
    let expanded = state.state.expanded_duplicate == Some(state.state.hits[index].object_id);
    if expanded {
        let sample_count = expanded_duplicate_rows(&state.state.hits[index], true);
        let duplicate_row_height = scaled(36, state.dpi);
        let mut top = rect.bottom;
        for sample_index in 0..sample_count {
            if let Some(sample) = state.state.hits[index].duplicate_sample.get(sample_index) {
                unsafe { draw_duplicate_subrow(hdc, state, index, sample, sample_index, top) };
            }
            top += duplicate_row_height;
        }
    }
}

unsafe fn draw_duplicate_subrow(
    hdc: HDC,
    state: &AppState,
    row_index: usize,
    sample: &ps_ipc::GroupSample,
    sample_index: usize,
    top: i32,
) {
    let inset = scaled(10, state.dpi);
    let rect = RECT {
        left: state.metrics.edge + inset,
        top,
        right: state.metrics.window_width - state.metrics.edge - inset,
        bottom: top + scaled(36, state.dpi),
    };
    let hovered = state.state.hover_item == Some(VisibleItem::Duplicate(row_index, sample_index));
    if hovered {
        unsafe { fill_round_rect(hdc, rect, state.palette.row_hover, scaled(7, state.dpi)) };
    }
    let badge_size = scaled(24, state.dpi);
    let badge_top = top + (scaled(36, state.dpi) - badge_size) / 2;
    let badge = RECT {
        left: rect.left + scaled(6, state.dpi),
        top: badge_top,
        right: rect.left + scaled(6, state.dpi) + badge_size,
        bottom: badge_top + badge_size,
    };
    unsafe { fill_round_rect(hdc, badge, state.palette.soft_fill, scaled(6, state.dpi)) };
    unsafe {
        draw_text_centered(hdc, "DUP", badge, state.palette.muted, state.fonts.small);
    }
    let text_rect = RECT {
        left: badge.right + scaled(10, state.dpi),
        top,
        right: rect.right - scaled(12, state.dpi),
        bottom: top + scaled(36, state.dpi),
    };
    unsafe {
        draw_text(
            hdc,
            &sample.name,
            text_rect,
            state.palette.muted,
            state.fonts.body,
        )
    };
}

fn evidence_kind_label(kind: &str) -> &str {
    match kind {
        "name" => "文件名",
        "path" => "路径",
        "extension" => "扩展名",
        "body" => "正文",
        "section" => "章节",
        "ocr" => "图片文字",
        "semantic" => "语义",
        _ => "匹配",
    }
}

fn type_badge_label(hit: &SearchHit) -> &'static str {
    let extension = Path::new(&hit.name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase());
    match extension.as_deref() {
        Some("pdf") => "PDF",
        Some("doc" | "docx" | "odt" | "rtf") => "DOC",
        Some("xls" | "xlsx" | "ods" | "csv") => "XLS",
        Some("ppt" | "pptx" | "odp") => "PPT",
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "heic") => "IMG",
        Some("mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm") => "VID",
        Some("mp3" | "wav" | "flac" | "m4a" | "ogg" | "aac") => "AUD",
        Some("txt" | "md" | "log") => "TXT",
        Some("zip" | "rar" | "7z" | "tar" | "gz") => "ZIP",
        _ => match hit.kind.as_str() {
            "image" => "IMG",
            "video" => "VID",
            "audio" => "AUD",
            "note" => "NOTE",
            "bookmark" => "URL",
            "collection" => "COL",
            "schedule" => "CAL",
            "folder" | "directory" => "DIR",
            _ => "FILE",
        },
    }
}

fn preserve_selection(
    old_hits: &[SearchHit],
    old_selected: usize,
    old_scroll: usize,
    new_hits: &[SearchHit],
) -> (usize, usize) {
    let selected = old_hits
        .get(old_selected)
        .and_then(|hit| {
            new_hits
                .iter()
                .position(|next| next.object_id == hit.object_id)
        })
        .unwrap_or(0);
    let scroll = old_scroll.min(new_hits.len().saturating_sub(1));
    let minimum_scroll = selected.saturating_sub(MAX_VISIBLE_ROWS.saturating_sub(1));
    (selected, scroll.max(minimum_scroll))
}

fn middle_ellipsis(path: &str, max_chars: usize) -> String {
    if path.chars().count() <= max_chars {
        return path.to_owned();
    }
    let head = 12;
    let tail = max_chars.saturating_sub(head + 1);
    let tail_text: String = path
        .chars()
        .rev()
        .take(tail)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let head_text: String = path.chars().take(head).collect();
    format!("{head_text}…{tail_text}")
}
unsafe fn fill_round_rect(hdc: HDC, rect: RECT, fill: COLORREF, radius: i32) {
    let brush = unsafe { CreateSolidBrush(fill) };
    let pen = unsafe { CreatePen(PS_NULL, 0, 0) };
    let old_brush = unsafe { SelectObject(hdc, brush) };
    let old_pen = unsafe { SelectObject(hdc, pen) };
    let radius = radius.max(1);
    unsafe {
        RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius,
            radius,
        )
    };
    unsafe {
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen)
    };
    unsafe {
        DeleteObject(brush);
        DeleteObject(pen)
    };
}

unsafe fn draw_round_rect(hdc: HDC, rect: RECT, fill: COLORREF, border: COLORREF, radius: i32) {
    let brush = unsafe { CreateSolidBrush(fill) };
    let pen = unsafe { CreatePen(PS_SOLID, 1, border) };
    let old_brush = unsafe { SelectObject(hdc, brush) };
    let old_pen = unsafe { SelectObject(hdc, pen) };
    let radius = radius.max(1);
    unsafe {
        RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius,
            radius,
        )
    };
    unsafe {
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen)
    };
    unsafe {
        DeleteObject(brush);
        DeleteObject(pen)
    };
}

unsafe fn draw_magnifier(hdc: HDC, state: &AppState, field: RECT) {
    let dpi = state.dpi;
    let radius = scaled(8, dpi);
    let center_x = field.left + scaled(23, dpi);
    let center_y = field.top + (field.bottom - field.top) / 2;
    let pen = unsafe { CreatePen(PS_SOLID, scaled(2, dpi).max(1), state.palette.muted) };
    let old_pen = unsafe { SelectObject(hdc, pen) };
    let old_brush = unsafe { SelectObject(hdc, GetStockObject(NULL_BRUSH)) };
    unsafe {
        Ellipse(
            hdc,
            center_x - radius,
            center_y - radius,
            center_x + radius,
            center_y + radius,
        );
        MoveToEx(
            hdc,
            center_x + radius * 7 / 10,
            center_y + radius * 7 / 10,
            std::ptr::null_mut(),
        );
        LineTo(
            hdc,
            center_x + radius + scaled(5, dpi),
            center_y + radius + scaled(5, dpi),
        );
    };
    unsafe {
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        DeleteObject(pen)
    };
}

unsafe fn draw_text(hdc: HDC, text: &str, rect: RECT, color: COLORREF, font: HFONT) {
    let mut rect = rect;
    unsafe {
        SetTextColor(hdc, color);
        SetBkMode(hdc, TRANSPARENT as i32)
    };
    let old_font = unsafe { SelectObject(hdc, font) };
    let wide = wide_utf16(text);
    unsafe {
        DrawTextW(
            hdc,
            wide.as_ptr(),
            wide.len() as i32,
            &mut rect,
            DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        )
    };
    unsafe { SelectObject(hdc, old_font) };
}

unsafe fn draw_text_centered(hdc: HDC, text: &str, rect: RECT, color: COLORREF, font: HFONT) {
    let mut rect = rect;
    unsafe {
        SetTextColor(hdc, color);
        SetBkMode(hdc, TRANSPARENT as i32)
    };
    let old_font = unsafe { SelectObject(hdc, font) };
    let wide = wide_utf16(text);
    unsafe {
        DrawTextW(
            hdc,
            wide.as_ptr(),
            wide.len() as i32,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        )
    };
    unsafe { SelectObject(hdc, old_font) };
}

fn create_font(dpi: i32, size: i32, bold: bool) -> HFONT {
    let face = wide_utf16("Segoe UI");
    unsafe {
        CreateFontW(
            -scaled(size, dpi),
            0,
            0,
            0,
            if bold { 600 } else { 400 },
            0,
            0,
            0,
            windows_sys::Win32::Graphics::Gdi::DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            windows_sys::Win32::Graphics::Gdi::FF_DONTCARE as u32,
            face.as_ptr(),
        )
    }
}

fn wide(bytes: &[u16]) -> Vec<u16> {
    bytes.to_vec()
}
fn wide_utf16(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}
fn low_i32(value: LPARAM) -> i32 {
    (value as u16) as i16 as i32
}
fn high_i32(value: LPARAM) -> i32 {
    ((value >> 16) as u16) as i16 as i32
}
fn aux_index(kind: AuxKind) -> usize {
    match kind {
        AuxKind::Schedule => 0,
        AuxKind::Collections => 1,
        AuxKind::Sources => 2,
        AuxKind::Builder => 3,
        AuxKind::Filters => 4,
    }
}
fn aux_kind(index: usize) -> AuxKind {
    match index {
        0 => AuxKind::Schedule,
        1 => AuxKind::Collections,
        2 => AuxKind::Sources,
        3 => AuxKind::Builder,
        _ => AuxKind::Filters,
    }
}

fn parse_schedule_datetime(value: &str) -> Option<i64> {
    let value = value.trim();
    let (date_text, time_text) = value.split_once(' ')?;
    let date = parse_civil_date(date_text)?;
    let time = time_text.as_bytes();
    if time.len() != 5 || time[2] != b':' {
        return None;
    }
    let hour = time_text.get(0..2)?.parse::<i64>().ok()?;
    let minute = time_text.get(3..5)?.parse::<i64>().ok()?;
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
        return None;
    }
    civil_date_at_midnight(date)?.checked_add(hour * 3_600_000 + minute * 60_000)
}

fn format_schedule_timestamp(timestamp: i64) -> Option<String> {
    if timestamp < 0 {
        return None;
    }
    let days = timestamp.div_euclid(86_400_000);
    let time_of_day = timestamp.rem_euclid(86_400_000);
    let date = epoch_days_to_civil_date(days)?;
    if !(1..=9999).contains(&date.year) {
        return None;
    }
    let hour = time_of_day / 3_600_000;
    let minute = (time_of_day % 3_600_000) / 60_000;
    Some(format!(
        "{} {:02}:{:02}",
        format_civil_date(date),
        hour,
        minute
    ))
}

fn format_schedule_entry(entry: &ScheduleEntryView) -> String {
    let mut row = format!("#{} {} · {}", entry.id, entry.title, entry.note);
    if let Some(start) = format_schedule_timestamp(entry.starts_at_ms) {
        row = format!("#{} {} · {}", entry.id, entry.title, start);
        if let Some(end) = entry.ends_at_ms.and_then(format_schedule_timestamp) {
            row.push_str(&format!(" – {end}"));
        }
        if !entry.note.is_empty() {
            row.push_str(&format!(" · {}", entry.note));
        }
    }
    row.chars().take(SCHEDULE_ROW_MAX_CHARS).collect()
}

fn clear_schedule_inputs(state: &mut AuxState) {
    unsafe {
        for edit in [
            state.schedule_title_edit,
            state.schedule_start_edit,
            state.schedule_end_edit,
            state.schedule_note_edit,
        ] {
            Win::SetWindowTextW(edit, wide_utf16("").as_ptr());
        }
    }
    state.selected_schedule = None;
    unsafe { EnableWindow(state.schedule_delete, 0) };
}

fn schedule_input_error(title: &str, start: &str, end: &str, note: &str) -> Option<String> {
    if title.trim().is_empty() {
        return Some("日程标题不能为空".to_owned());
    }
    if title.len() > MAX_LABEL_LEN {
        return Some(format!("日程标题最多 {MAX_LABEL_LEN} 字节"));
    }
    if parse_schedule_datetime(start).is_none() {
        return Some("开始时间必须是 YYYY-MM-DD HH:MM".to_owned());
    }
    let ends_at_ms = if end.trim().is_empty() {
        None
    } else {
        match parse_schedule_datetime(end) {
            Some(value) => Some(value),
            None => return Some("结束时间必须是 YYYY-MM-DD HH:MM".to_owned()),
        }
    };
    if note.len() > MAX_QUERY_LEN {
        return Some(format!("备注最多 {MAX_QUERY_LEN} 字节"));
    }
    let starts_at_ms = parse_schedule_datetime(start)?;
    if ends_at_ms.is_some_and(|end| end < starts_at_ms) {
        return Some("结束时间不能早于开始时间".to_owned());
    }
    None
}

fn schedule_add_enabled(title: &str, start: &str, end: &str, note: &str) -> bool {
    schedule_input_error(title, start, end, note).is_none()
}

fn selected_schedule_entry_id(
    entries: &[ScheduleEntryView],
    selected: Option<usize>,
) -> Option<i64> {
    entries.get(selected?).map(|entry| entry.id)
}

fn set_aux_items(state: &mut AuxState, outcome: &AuxOutcome) {
    unsafe { Win::SendMessageW(state.list, LB_RESETCONTENT, 0, 0) };
    if state.kind == AuxKind::Builder {
        state.smart_collections.clear();
        state.selected_smart = None;
        unsafe { Win::SetWindowTextW(state.title_edit, wide_utf16("").as_ptr()) };
        unsafe { Win::SetWindowTextW(state.query_edit, wide_utf16("").as_ptr()) };
        unsafe {
            EnableWindow(state.smart_save, 0);
            EnableWindow(state.smart_run, 0);
            EnableWindow(state.smart_delete, 0);
        }
    }
    if state.kind == AuxKind::Schedule
        && let AuxOutcome::Schedule(entries) = outcome
    {
        state.schedule_entries = entries.clone();
        clear_schedule_inputs(state);
    }
    let items = match outcome {
        AuxOutcome::Schedule(items) => {
            if items.is_empty() {
                vec!["暂无日程".to_owned()]
            } else {
                items.iter().map(format_schedule_entry).collect::<Vec<_>>()
            }
        }
        AuxOutcome::Collections(items) => items.clone(),
        AuxOutcome::Sources(items) => {
            let mut rows = vec!["全部来源".to_owned()];
            rows.extend(items.iter().map(|(id, path, enabled)| {
                format!("#{id} {} · {path}", if *enabled { "启用" } else { "停用" })
            }));
            rows
        }
        AuxOutcome::Builder(items) => {
            let rows = items
                .iter()
                .map(|collection| format!("{} · {}", collection.title, collection.query))
                .collect::<Vec<_>>();
            state.smart_collections = items.clone();
            rows
        }
        AuxOutcome::Filters(items) => items.clone(),
        AuxOutcome::Error(message) => vec![message.clone()],
    };
    let items = if state.kind == AuxKind::Builder && items.is_empty() {
        vec!["暂无 Smart Collection".to_owned()]
    } else {
        items
    };
    for item in items.iter().take(1000) {
        let wide = wide_utf16(item);
        unsafe { Win::SendMessageW(state.list, LB_ADDSTRING, 0, wide.as_ptr() as LPARAM) };
    }
}

fn system_time_epoch_ms(time: SystemTime) -> Option<u64> {
    u64::try_from(time.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()
}

fn is_gallery_photo_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "png"
            )
        })
}

fn is_shell_preview_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "avi"
                    | "bmp"
                    | "doc"
                    | "docx"
                    | "flac"
                    | "gif"
                    | "heic"
                    | "m4a"
                    | "m4v"
                    | "mkv"
                    | "mov"
                    | "mp3"
                    | "mp4"
                    | "one"
                    | "pdf"
                    | "ppt"
                    | "pptx"
                    | "tif"
                    | "tiff"
                    | "wav"
                    | "webm"
                    | "webp"
                    | "wmv"
                    | "xls"
                    | "xlsx"
            )
        })
}

fn full_search_metadata_worker(receiver: Receiver<WorkerJob>, target: UiTarget, endpoint: String) {
    let mut connection = None;
    let gdiplus_input = GdiplusStartupInput {
        GdiplusVersion: 1,
        ..GdiplusStartupInput::default()
    };
    let mut gdiplus_token = 0usize;
    if unsafe { GdiplusStartup(&mut gdiplus_token, &gdiplus_input, std::ptr::null_mut()) } != 0 {
        return;
    }
    for job in receiver {
        match job {
            WorkerJob::Exit => break,
            WorkerJob::FullSearchCreatedMetadata {
                generation,
                mut paths,
            } => {
                paths.truncate(TOP_K);
                let created_ms = paths
                    .into_iter()
                    .map(|path| {
                        std::fs::metadata(path)
                            .ok()
                            .and_then(|metadata| metadata.created().ok())
                            .and_then(system_time_epoch_ms)
                    })
                    .collect();
                post_full_search_created_metadata(target, generation, created_ms);
            }
            WorkerJob::FullSearchGalleryPreview {
                generation,
                object_id,
                path,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let Some(conn) = connection.as_mut() else {
                    continue;
                };
                match conn.request(Request::PhotoPreview { path }) {
                    Ok(Response::PreviewPath { path }) => {
                        if let Some(bitmap) =
                            unsafe { gallery_thumbnail_from_path(Path::new(&path)) }
                        {
                            post_full_search_gallery_preview(target, generation, object_id, bitmap);
                        }
                    }
                    Ok(Response::Error { message }) => {
                        tracing::debug!(object_id, message, "gallery preview rejected");
                    }
                    Ok(_) => {}
                    Err(error) => {
                        connection = None;
                        tracing::debug!(object_id, error = %error, "gallery preview unavailable");
                    }
                }
            }
            _ => {}
        }
    }
    unsafe { GdiplusShutdown(gdiplus_token) };
}

fn inspector_preview_worker(receiver: Receiver<WorkerJob>, target: UiTarget, endpoint: String) {
    let mut connection = None;
    let com_ready = matches!(
        unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) },
        0 | 1
    );
    let gdiplus_input = GdiplusStartupInput {
        GdiplusVersion: 1,
        ..GdiplusStartupInput::default()
    };
    let mut gdiplus_token = 0usize;
    let gdiplus_ready =
        unsafe { GdiplusStartup(&mut gdiplus_token, &gdiplus_input, std::ptr::null_mut()) } == 0;
    for job in receiver {
        match job {
            WorkerJob::Exit => break,
            WorkerJob::InspectorPreview {
                generation,
                object_id,
                path,
            } => {
                let shell_preview = is_shell_preview_ext(Path::new(&path));
                if !gdiplus_ready && !shell_preview {
                    post_full_search_inspector_preview(target, generation, object_id, path, None);
                    continue;
                }
                if shell_preview {
                    let outcome = if com_ready {
                        unsafe { shell_thumbnail_from_path(Path::new(&path)) }
                    } else {
                        None
                    };
                    post_full_search_inspector_preview(
                        target, generation, object_id, path, outcome,
                    );
                    continue;
                }
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let Some(conn) = connection.as_mut() else {
                    post_full_search_inspector_preview(target, generation, object_id, path, None);
                    continue;
                };
                let outcome = match conn.request(Request::PhotoPreview { path: path.clone() }) {
                    Ok(Response::PreviewPath { path }) => unsafe {
                        gallery_thumbnail_from_path(Path::new(&path))
                    },
                    Ok(Response::Error { message }) => {
                        tracing::debug!(object_id, message, "inspector preview rejected");
                        None
                    }
                    Ok(_) => None,
                    Err(error) => {
                        connection = None;
                        tracing::debug!(object_id, error = %error, "inspector preview unavailable");
                        None
                    }
                };
                post_full_search_inspector_preview(target, generation, object_id, path, outcome);
            }
            WorkerJob::InspectorNoteGet {
                generation,
                object_id,
                path,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let mut reconnect = false;
                let mut result = Err("后台连接不可用".to_owned());
                if let Some(conn) = connection.as_mut() {
                    match conn.request(Request::GetFileNote { path: path.clone() }) {
                        Ok(Response::FileNote { note }) => result = Ok(note),
                        Ok(_) => result = Err("后台返回了意外的备注响应".to_owned()),
                        Err(error) => {
                            reconnect = true;
                            result = Err(error.to_string());
                        }
                    }
                }
                if reconnect {
                    connection = None;
                }
                post_inspector_note(
                    target,
                    InspectorNoteOutcome {
                        operation: InspectorNoteOperation::Load,
                        generation,
                        object_id,
                        path,
                        result,
                    },
                );
            }
            WorkerJob::InspectorNoteSave {
                generation,
                object_id,
                path,
                title,
                body,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let mut reconnect = false;
                let mut result = Err("后台连接不可用".to_owned());
                if let Some(conn) = connection.as_mut() {
                    match conn.request(Request::PutFileNote {
                        path: path.clone(),
                        title,
                        body,
                    }) {
                        Ok(Response::NoteStored { .. }) => {
                            result = match conn.request(Request::GetFileNote { path: path.clone() })
                            {
                                Ok(Response::FileNote { note }) => Ok(note),
                                Ok(_) => Err("备注已保存，但读取失败".to_owned()),
                                Err(error) => {
                                    reconnect = true;
                                    Err(error.to_string())
                                }
                            };
                        }
                        Ok(_) => result = Err("后台返回了意外的保存响应".to_owned()),
                        Err(error) => {
                            reconnect = true;
                            result = Err(error.to_string());
                        }
                    }
                }
                if reconnect {
                    connection = None;
                }
                post_inspector_note(
                    target,
                    InspectorNoteOutcome {
                        operation: InspectorNoteOperation::Save,
                        generation,
                        object_id,
                        path,
                        result,
                    },
                );
            }
            WorkerJob::InspectorNoteDelete {
                generation,
                object_id,
                path,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let mut reconnect = false;
                let mut result = Err("后台连接不可用".to_owned());
                if let Some(conn) = connection.as_mut() {
                    match conn.request(Request::DeleteFileNote { path: path.clone() }) {
                        Ok(Response::Ack { .. }) => result = Ok(None),
                        Ok(_) => result = Err("后台返回了意外的删除响应".to_owned()),
                        Err(error) => {
                            reconnect = true;
                            result = Err(error.to_string());
                        }
                    }
                }
                if reconnect {
                    connection = None;
                }
                post_inspector_note(
                    target,
                    InspectorNoteOutcome {
                        operation: InspectorNoteOperation::Delete,
                        generation,
                        object_id,
                        path,
                        result,
                    },
                );
            }
            WorkerJob::QuickLookPreview {
                generation,
                object_id,
                path,
            } => {
                let shell_preview = is_shell_preview_ext(Path::new(&path));
                if !gdiplus_ready && !shell_preview {
                    post_quicklook_preview(target, generation, object_id, path, None);
                    continue;
                }
                if shell_preview {
                    let outcome = if com_ready {
                        unsafe { shell_thumbnail_from_path(Path::new(&path)) }
                    } else {
                        None
                    };
                    post_quicklook_preview(target, generation, object_id, path, outcome);
                    continue;
                }
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let Some(conn) = connection.as_mut() else {
                    post_quicklook_preview(target, generation, object_id, path, None);
                    continue;
                };
                let outcome = match conn.request(Request::PhotoPreview { path: path.clone() }) {
                    Ok(Response::PreviewPath { path }) => unsafe {
                        gallery_thumbnail_from_path(Path::new(&path))
                    },
                    Ok(Response::Error { message }) => {
                        tracing::debug!(object_id, message, "quick look preview rejected");
                        None
                    }
                    Ok(_) => None,
                    Err(error) => {
                        connection = None;
                        tracing::debug!(object_id, error = %error, "quick look preview unavailable");
                        None
                    }
                };
                post_quicklook_preview(target, generation, object_id, path, outcome);
            }
            WorkerJob::InspectorMetadataGet {
                object_id,
                path,
                request_id,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let mut reconnect = false;
                let mut result = Err("后台连接不可用".to_owned());
                if let Some(conn) = connection.as_mut() {
                    result = fetch_inspector_metadata(conn, &path);
                    if result.is_err() && conn.request(Request::Capabilities).is_err() {
                        reconnect = true;
                    }
                }
                if reconnect {
                    connection = None;
                }
                post_inspector_metadata(
                    target,
                    InspectorMetadataOutcome {
                        operation: InspectorMetadataOperation::Load,
                        request_id,
                        object_id,
                        path,
                        result,
                    },
                );
            }
            WorkerJob::InspectorFavoritePut {
                object_id,
                path,
                favorite,
                request_id,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let mut reconnect = false;
                let mut result = Err("后台连接不可用".to_owned());
                if let Some(conn) = connection.as_mut() {
                    result = match conn.request(Request::PutFileFavorite {
                        path: path.clone(),
                        favorite,
                    }) {
                        Ok(Response::Ack { .. }) => fetch_inspector_metadata(conn, &path),
                        Ok(_) => Err("后台返回了不支持的收藏响应".to_owned()),
                        Err(error) => {
                            reconnect = true;
                            Err(error.to_string())
                        }
                    };
                }
                if reconnect {
                    connection = None;
                }
                post_inspector_metadata(
                    target,
                    InspectorMetadataOutcome {
                        operation: InspectorMetadataOperation::Favorite,
                        request_id,
                        object_id,
                        path,
                        result,
                    },
                );
            }
            WorkerJob::InspectorTagPut {
                object_id,
                path,
                tag,
                request_id,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let mut reconnect = false;
                let mut result = Err("后台连接不可用".to_owned());
                if let Some(conn) = connection.as_mut() {
                    result = match conn.request(Request::PutFileTag {
                        path: path.clone(),
                        tag,
                    }) {
                        Ok(Response::Ack { .. }) => fetch_inspector_metadata(conn, &path),
                        Ok(_) => Err("后台返回了不支持的标签响应".to_owned()),
                        Err(error) => {
                            reconnect = true;
                            Err(error.to_string())
                        }
                    };
                }
                if reconnect {
                    connection = None;
                }
                post_inspector_metadata(
                    target,
                    InspectorMetadataOutcome {
                        operation: InspectorMetadataOperation::TagAdd,
                        request_id,
                        object_id,
                        path,
                        result,
                    },
                );
            }
            WorkerJob::InspectorTagDelete {
                object_id,
                path,
                tag,
                request_id,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let mut reconnect = false;
                let mut result = Err("后台连接不可用".to_owned());
                if let Some(conn) = connection.as_mut() {
                    result = match conn.request(Request::DeleteFileTag {
                        path: path.clone(),
                        tag,
                    }) {
                        Ok(Response::Ack { .. }) => fetch_inspector_metadata(conn, &path),
                        Ok(_) => Err("后台返回了不支持的标签响应".to_owned()),
                        Err(error) => {
                            reconnect = true;
                            Err(error.to_string())
                        }
                    };
                }
                if reconnect {
                    connection = None;
                }
                post_inspector_metadata(
                    target,
                    InspectorMetadataOutcome {
                        operation: InspectorMetadataOperation::TagRemove,
                        request_id,
                        object_id,
                        path,
                        result,
                    },
                );
            }
            WorkerJob::QuickLookNote {
                generation,
                object_id,
                path,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let mut reconnect = false;
                let note = connection.as_mut().and_then(|conn| {
                    match conn.request(Request::GetFileNote { path: path.clone() }) {
                        Ok(Response::FileNote { note }) => note,
                        Ok(_) => None,
                        Err(error) => {
                            reconnect = true;
                            tracing::debug!(object_id, error = %error, "quick look note unavailable");
                            None
                        }
                    }
                });
                if reconnect {
                    connection = None;
                }
                post_quicklook_note(
                    target,
                    QuickLookNote {
                        generation,
                        object_id,
                        path,
                        note,
                    },
                );
            }
            _ => {}
        }
    }
    if gdiplus_ready {
        unsafe { GdiplusShutdown(gdiplus_token) };
    }
    if com_ready {
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod gallery_tests {
    use super::{gallery_aspect_fit, is_gallery_photo_ext};
    use std::path::Path;

    #[test]
    fn gallery_photo_extension_is_case_insensitive() {
        assert!(is_gallery_photo_ext(Path::new("a.JPG")));
        assert!(is_gallery_photo_ext(Path::new("a.Jpeg")));
        assert!(is_gallery_photo_ext(Path::new("中文.PNG")));
        assert!(!is_gallery_photo_ext(Path::new("a.webp")));
        assert!(!is_gallery_photo_ext(Path::new("a")));
        assert!(!is_gallery_photo_ext(Path::new("")));
    }

    #[test]
    fn gallery_aspect_fit_centers_and_preserves_ratio() {
        let rect = gallery_aspect_fit(400, 200).expect("valid source");
        assert_eq!((rect.left, rect.top), (0, 32));
        assert_eq!((rect.right, rect.bottom), (128, 96));
        let rect = gallery_aspect_fit(1, 2).expect("valid source");
        assert_eq!((rect.left, rect.top), (32, 0));
        assert_eq!((rect.right, rect.bottom), (96, 128));
    }

    #[test]
    fn gallery_aspect_fit_clamps_very_small_images() {
        let rect = gallery_aspect_fit(1, 1).expect("valid source");
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (0, 0, 128, 128)
        );
    }

    #[test]
    fn gallery_aspect_fit_rejects_zero_dimensions() {
        assert!(gallery_aspect_fit(0, 1).is_none());
        assert!(gallery_aspect_fit(1, 0).is_none());
    }
}

#[cfg(test)]
mod full_search_quicklook_tests {
    use super::{
        APP_FULL_SEARCH_QUICKLOOK, FullSearchView, Win, full_search_view, full_search_view_index,
    };

    #[test]
    fn full_search_quicklook_uses_dedicated_message_not_new_session() {
        assert_eq!(APP_FULL_SEARCH_QUICKLOOK, Win::WM_APP + 34);
        assert_ne!(APP_FULL_SEARCH_QUICKLOOK & 0xFFFF, 7);
    }

    #[test]
    fn full_search_ctrl_view_modes_round_trip() {
        for index in 0..=full_search_view_index(FullSearchView::Timeline) {
            let view = full_search_view(index);
            assert_eq!(full_search_view_index(view), index);
        }
        assert_eq!(full_search_view(0), FullSearchView::List);
        assert_eq!(full_search_view(1), FullSearchView::Details);
        assert_eq!(full_search_view(2), FullSearchView::Gallery);
        assert_eq!(full_search_view(3), FullSearchView::Timeline);
    }
}

#[cfg(test)]
mod full_search_palette_tests {
    use super::{
        APP_FULL_SEARCH_APPEARANCE_APPLIED, APP_INSPECTOR_NOTES, APP_QUERY_HISTORY_APPLIED,
        APP_SMOKE_BUFFER, APP_SMOKE_CONTEXT, APP_SMOKE_CURSOR, AppearanceMode, DARK_PALETTE,
        LIGHT_PALETTE, Palette, Win,
    };

    #[test]
    fn full_search_appearance_message_is_unique() {
        assert_eq!(APP_FULL_SEARCH_APPEARANCE_APPLIED, Win::WM_APP + 47);
        assert_ne!(APP_FULL_SEARCH_APPEARANCE_APPLIED & 0xFFFF, 7);
        assert_ne!(APP_FULL_SEARCH_APPEARANCE_APPLIED, APP_SMOKE_BUFFER);
        assert_ne!(
            APP_FULL_SEARCH_APPEARANCE_APPLIED,
            APP_QUERY_HISTORY_APPLIED
        );
    }

    #[test]
    fn inspector_notes_message_is_unique() {
        assert_eq!(APP_INSPECTOR_NOTES, Win::WM_APP + 50);
        assert_ne!(APP_INSPECTOR_NOTES & 0xFFFF, 7);
        assert_ne!(APP_INSPECTOR_NOTES, APP_SMOKE_BUFFER);
        assert_ne!(APP_INSPECTOR_NOTES, APP_QUERY_HISTORY_APPLIED);
    }

    #[test]
    fn context_smoke_message_is_unique() {
        assert_eq!(APP_SMOKE_CONTEXT, Win::WM_APP + 53);
        assert_ne!(APP_SMOKE_CONTEXT, APP_SMOKE_CURSOR);
        assert_ne!(APP_SMOKE_CONTEXT, APP_QUERY_HISTORY_APPLIED);
    }

    #[test]
    fn palette_resolution_follows_mode_and_system_theme() {
        assert_eq!(Palette::resolve(AppearanceMode::System, true), DARK_PALETTE);
        assert_eq!(
            Palette::resolve(AppearanceMode::System, false),
            LIGHT_PALETTE
        );
        assert_eq!(Palette::resolve(AppearanceMode::Dark, false), DARK_PALETTE);
        assert_eq!(Palette::resolve(AppearanceMode::Light, true), LIGHT_PALETTE);
    }
}

#[cfg(test)]
mod inspector_preview_tests {
    use super::{
        InspectorPreviewRequest, inspector_preview_is_current, inspector_preview_request,
        is_gallery_photo_ext, is_shell_preview_ext,
    };
    use std::path::Path;

    #[test]
    fn inspector_preview_request_rejects_empty_oversized_and_unsupported_types() {
        assert!(inspector_preview_request(1, 1, "", None).is_none());
        assert!(inspector_preview_request(0, 1, "a.jpg", None).is_none());
        assert!(inspector_preview_request(1, 0, "a.jpg", None).is_none());
        let oversized = format!("{}.jpg", "a".repeat(4_100));
        assert!(inspector_preview_request(1, 1, &oversized, None).is_none());
        assert!(inspector_preview_request(1, 1, "a.unsupported", None).is_none());
    }

    #[test]
    fn inspector_preview_request_accepts_photos_shell_previews_and_blocks_duplicates() {
        let request =
            inspector_preview_request(7, 42, "图片.JPG", None).expect("valid image request");
        assert_eq!(request.generation, 7);
        assert_eq!(request.object_id, 42);
        assert_eq!(request.path, "图片.JPG");
        assert!(inspector_preview_request(7, 42, "图片.JPG", Some(&request)).is_none());
        assert!(is_gallery_photo_ext(Path::new("图片.JPG")));
        assert!(is_shell_preview_ext(Path::new("report.pdf")));
        assert!(is_shell_preview_ext(Path::new("video.MKV")));
        assert!(
            inspector_preview_request(8, 43, "report.pdf", None)
                .is_some_and(|request| request.path == "report.pdf")
        );
    }

    #[test]
    fn inspector_preview_result_requires_exact_identity() {
        let request = InspectorPreviewRequest {
            generation: 7,
            object_id: 42,
            path: "图片.jpg".to_owned(),
        };
        assert!(inspector_preview_is_current(
            request.generation,
            request.object_id,
            &request.path,
            request.generation,
            request.object_id,
            &request.path
        ));
        assert!(!inspector_preview_is_current(
            request.generation + 1,
            request.object_id,
            &request.path,
            request.generation,
            request.object_id,
            &request.path
        ));
        assert!(!inspector_preview_is_current(
            request.generation,
            request.object_id + 1,
            &request.path,
            request.generation,
            request.object_id,
            &request.path
        ));
        assert!(!inspector_preview_is_current(
            request.generation,
            request.object_id,
            &request.path,
            request.generation,
            request.object_id,
            "其他.jpg"
        ));
    }
}

#[cfg(test)]
mod inspector_note_tests {
    use super::{
        InspectorNoteOperation, InspectorPreviewRequest, MAX_LABEL_LEN, MAX_NOTE_BODY,
        MAX_PATH_LEN, inspector_metadata_request_is_current, inspector_note_input_error,
        inspector_note_is_current, inspector_note_request,
    };

    #[test]
    fn inspector_note_request_rejects_invalid_identity_and_duplicates() {
        assert!(inspector_note_request(0, 1, "报告.pdf", None).is_none());
        assert!(inspector_note_request(1, 0, "报告.pdf", None).is_none());
        assert!(inspector_note_request(1, 1, "", None).is_none());
        let oversized = format!("{}.pdf", "a".repeat(MAX_PATH_LEN));
        assert!(inspector_note_request(1, 1, &oversized, None).is_none());
        let request = inspector_note_request(7, 42, "报告.pdf", None).expect("valid note request");
        assert!(inspector_note_request(7, 42, "报告.pdf", Some(&request)).is_none());
        assert!(
            inspector_note_request(8, 42, "报告.pdf", Some(&request))
                .is_some_and(|next| next.generation == 8)
        );
    }

    #[test]
    fn inspector_note_result_requires_exact_identity() {
        let request = InspectorPreviewRequest {
            generation: 7,
            object_id: 42,
            path: "报告.pdf".to_owned(),
        };
        assert!(inspector_note_is_current(
            request.generation,
            request.object_id,
            &request.path,
            request.generation,
            request.object_id,
            &request.path
        ));
        assert!(!inspector_note_is_current(
            request.generation + 1,
            request.object_id,
            &request.path,
            request.generation,
            request.object_id,
            &request.path
        ));
        assert!(!inspector_note_is_current(
            request.generation,
            request.object_id + 1,
            &request.path,
            request.generation,
            request.object_id,
            &request.path
        ));
        assert!(!inspector_note_is_current(
            request.generation,
            request.object_id,
            &request.path,
            request.generation,
            request.object_id,
            "其他.pdf"
        ));
    }

    #[test]
    fn inspector_metadata_request_identity_overrides_generation() {
        assert!(inspector_metadata_request_is_current(
            9,
            42,
            "报告.pdf",
            9,
            42,
            "报告.pdf"
        ));
        assert!(!inspector_metadata_request_is_current(
            8,
            42,
            "报告.pdf",
            9,
            42,
            "报告.pdf"
        ));
        assert!(!inspector_metadata_request_is_current(
            9,
            43,
            "报告.pdf",
            9,
            42,
            "报告.pdf"
        ));
        assert!(!inspector_metadata_request_is_current(
            9,
            42,
            "其他.pdf",
            9,
            42,
            "报告.pdf"
        ));
        assert!(!inspector_metadata_request_is_current(9, 0, "", 9, 0, ""));
    }

    #[test]
    fn inspector_note_input_accepts_empty_and_rejects_bounds() {
        assert_eq!(inspector_note_input_error("", ""), None);
        assert_eq!(inspector_note_input_error("", "正文"), None);
        let oversized_title = "标".repeat(MAX_LABEL_LEN + 1);
        assert!(inspector_note_input_error(&oversized_title, "").is_some());
        let oversized_body = "文".repeat(MAX_NOTE_BODY + 1);
        assert!(inspector_note_input_error("标题", &oversized_body).is_some());
    }

    #[test]
    fn inspector_note_operations_are_distinguishable() {
        assert_ne!(InspectorNoteOperation::Load, InspectorNoteOperation::Save);
        assert_ne!(InspectorNoteOperation::Save, InspectorNoteOperation::Delete);
        assert_ne!(InspectorNoteOperation::Delete, InspectorNoteOperation::Load);
    }
}

#[cfg(test)]
mod quicklook_tests {
    use super::{
        FileNoteView, InspectorPreviewRequest, MatchEvidence, QUICKLOOK_SCENE_ROWS_MAX,
        QUICKLOOK_TEXT_MAX_CHARS, SceneView, SearchHit, VK_ESCAPE, VK_RETURN, VK_SPACE,
        bounded_quicklook_text, quicklook_close_key, quicklook_note_is_current,
        quicklook_note_request, quicklook_preview_is_current, quicklook_preview_request,
        quicklook_scene_rows, quicklook_text,
    };

    #[test]
    fn quicklook_preview_request_rejects_empty_oversized_and_unsupported_types() {
        assert!(quicklook_preview_request(1, 1, "", None).is_none());
        assert!(quicklook_preview_request(0, 1, "a.jpg", None).is_none());
        assert!(quicklook_preview_request(1, 0, "a.jpg", None).is_none());
        let oversized = format!("{}.jpg", "a".repeat(4_100));
        assert!(quicklook_preview_request(1, 1, &oversized, None).is_none());
        assert!(quicklook_preview_request(1, 1, "a.unknown", None).is_none());
    }

    #[test]
    fn quicklook_preview_request_accepts_photos_shell_previews_and_blocks_duplicates() {
        let request =
            quicklook_preview_request(7, 42, "图片.JPG", None).expect("valid image request");
        assert_eq!(
            request,
            InspectorPreviewRequest {
                generation: 7,
                object_id: 42,
                path: "图片.JPG".to_owned(),
            }
        );
        assert!(quicklook_preview_request(7, 42, "图片.JPG", Some(&request)).is_none());
        let pdf = quicklook_preview_request(7, 43, "资料.PDF", None)
            .expect("valid shell preview request");
        assert_eq!(pdf.path, "资料.PDF");
        let video = quicklook_preview_request(7, 44, "影片.MKV", None)
            .expect("valid video preview request");
        assert_eq!(video.path, "影片.MKV");
    }

    #[test]
    fn quicklook_preview_result_requires_exact_identity() {
        assert!(quicklook_preview_is_current(
            7, 42, "same.jpg", 7, 42, "same.jpg"
        ));
        assert!(!quicklook_preview_is_current(
            8, 42, "same.jpg", 7, 42, "same.jpg"
        ));
        assert!(!quicklook_preview_is_current(
            7, 43, "same.jpg", 7, 42, "same.jpg"
        ));
        assert!(!quicklook_preview_is_current(
            7,
            42,
            "other.jpg",
            7,
            42,
            "same.jpg"
        ));
    }

    #[test]
    fn quicklook_note_request_rejects_empty_oversized_and_duplicate_requests() {
        assert!(quicklook_note_request(1, 1, "", None).is_none());
        assert!(quicklook_note_request(0, 1, "note.md", None).is_none());
        assert!(quicklook_note_request(1, 0, "note.md", None).is_none());
        let oversized = format!("{}.md", "a".repeat(4_100));
        assert!(quicklook_note_request(1, 1, &oversized, None).is_none());

        let request = quicklook_note_request(7, 42, "note.md", None).expect("valid note request");
        assert_eq!(
            request,
            InspectorPreviewRequest {
                generation: 7,
                object_id: 42,
                path: "note.md".to_owned(),
            }
        );
        assert!(quicklook_note_request(7, 42, "note.md", Some(&request)).is_none());
    }

    #[test]
    fn quicklook_note_result_requires_exact_identity() {
        assert!(quicklook_note_is_current(
            7, 42, "same.md", 7, 42, "same.md"
        ));
        assert!(!quicklook_note_is_current(
            8, 42, "same.md", 7, 42, "same.md"
        ));
        assert!(!quicklook_note_is_current(
            7, 43, "same.md", 7, 42, "same.md"
        ));
        assert!(!quicklook_note_is_current(
            7, 42, "other.md", 7, 42, "same.md"
        ));
    }

    #[test]
    fn quicklook_text_is_bounded_and_includes_evidence() {
        let hit = SearchHit {
            object_id: 1,
            name: "short.jpg".to_owned(),
            path: r"W:\short.jpg".to_owned(),
            ..Default::default()
        };
        let evidence = MatchEvidence {
            snippet: "命中内容".to_owned(),
            page_no: Some(3),
            best_ts_secs: Some(83),
            ..MatchEvidence::default()
        };
        let text = quicklook_text(&hit, Some(&evidence), None);
        assert!(text.contains("short.jpg"));
        assert!(text.contains("命中内容"));
        assert!(text.contains("大小：-"));
        assert!(text.contains("修改时间：-"));
        assert!(text.contains("已知副本：0"));
        assert!(text.contains("页码：3"));
        assert!(text.contains("时间点：01:23"));
        let long = "长".repeat(QUICKLOOK_TEXT_MAX_CHARS + 8);
        assert!(bounded_quicklook_text(long).chars().count() == QUICKLOOK_TEXT_MAX_CHARS + 1);

        let note = FileNoteView {
            id: 1,
            path: hit.path.clone(),
            title: "备注标题".to_owned(),
            body: "备注内容".to_owned(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let text = quicklook_text(&hit, Some(&evidence), Some(&note));
        assert!(text.contains("备注标题：备注标题"));
        assert!(text.contains("备注：备注内容"));
    }

    #[test]
    fn quicklook_scene_rows_are_bounded_and_hide_empty_scenes() {
        assert!(quicklook_scene_rows(&[]).is_empty());

        let scene = SceneView {
            start_s: 83,
            label: String::new(),
            text: "命中台词".to_owned(),
        };
        let rows = quicklook_scene_rows(std::slice::from_ref(&scene));
        assert_eq!(rows, vec!["01:23 场景：命中台词".to_owned()]);

        let empty = SceneView::default();
        assert!(quicklook_scene_rows(std::slice::from_ref(&empty)).is_empty());

        let overflow: Vec<SceneView> = (0..QUICKLOOK_SCENE_ROWS_MAX + 2)
            .map(|index| SceneView {
                start_s: u32::try_from(index).unwrap_or(u32::MAX),
                label: format!("scene-{index}"),
                text: format!("text-{index}"),
            })
            .collect();
        let rows = quicklook_scene_rows(&overflow);
        assert_eq!(rows.len(), QUICKLOOK_SCENE_ROWS_MAX);
        assert!(rows[0].contains("00:00"));
        assert!(rows.last().is_some_and(|row| row.contains("text-5")));
    }

    #[test]
    fn quicklook_text_shows_document_page_and_video_scene_evidence() {
        let hit = SearchHit {
            object_id: 2,
            name: "movie.mp4".to_owned(),
            path: r"W:\movie.mp4".to_owned(),
            ..Default::default()
        };
        let evidence = MatchEvidence {
            snippet: "命中字幕".to_owned(),
            best_ts_secs: Some(83),
            scenes: vec![
                SceneView {
                    start_s: 83,
                    label: "scene-3".to_owned(),
                    text: "命中台词".to_owned(),
                },
                SceneView::default(),
            ],
            page_no: Some(12),
            ..MatchEvidence::default()
        };
        let text = quicklook_text(&hit, Some(&evidence), None);
        assert!(text.contains("页码：12"));
        assert!(text.contains("时间点：01:23"));
        assert!(text.contains("命中场景：2（显示 1）"));
        assert!(text.contains("01:23 scene-3：命中台词"));
    }

    #[test]
    fn quicklook_close_keys_match_specification() {
        assert!(quicklook_close_key(VK_ESCAPE));
        assert!(quicklook_close_key(VK_SPACE));
        assert!(!quicklook_close_key(VK_RETURN));
        assert!(!quicklook_close_key(0));
    }
}

fn gallery_aspect_fit(source_width: u32, source_height: u32) -> Option<RECT> {
    let source_width = i32::try_from(source_width).ok()?;
    let source_height = i32::try_from(source_height).ok()?;
    if source_width <= 0 || source_height <= 0 {
        return None;
    }
    let larger = source_width.max(source_height);
    let width = (i64::from(source_width) * i64::from(GALLERY_THUMBNAIL_SIDE) / i64::from(larger))
        .clamp(1, i64::from(GALLERY_THUMBNAIL_SIDE));
    let height = (i64::from(source_height) * i64::from(GALLERY_THUMBNAIL_SIDE) / i64::from(larger))
        .clamp(1, i64::from(GALLERY_THUMBNAIL_SIDE));
    let x = (i64::from(GALLERY_THUMBNAIL_SIDE) - width) / 2;
    let y = (i64::from(GALLERY_THUMBNAIL_SIDE) - height) / 2;
    Some(RECT {
        left: i32::try_from(x).ok()?,
        top: i32::try_from(y).ok()?,
        right: i32::try_from(x + width).ok()?,
        bottom: i32::try_from(y + height).ok()?,
    })
}

const GALLERY_PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;

#[repr(C)]
struct ShellItemImageFactoryVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const windows_sys::core::GUID,
        *mut *mut core::ffi::c_void,
    ) -> i32,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    get_image: unsafe extern "system" fn(*mut core::ffi::c_void, SIZE, i32, *mut HBITMAP) -> i32,
}

#[repr(C)]
struct ShellItemImageFactory {
    vtbl: *const ShellItemImageFactoryVtbl,
}

const SHELL_PREVIEW_SIDE: i32 = 256;

unsafe fn shell_thumbnail_from_path(path: &Path) -> Option<HBITMAP> {
    const IID_ISHELL_ITEM_IMAGE_FACTORY: windows_sys::core::GUID =
        windows_sys::core::GUID::from_u128(0xbcc18b79_ba16_442f_a4af_8996d336c721);
    let wide_path = wide_path(path);
    let mut factory: *mut ShellItemImageFactory = std::ptr::null_mut();
    // SAFETY: `path` is valid for the duration of this call, the GUID is
    // initialized, and `factory` is only used after a successful HRESULT.
    if unsafe {
        SHCreateItemFromParsingName(
            wide_path.as_ptr(),
            std::ptr::null_mut(),
            &IID_ISHELL_ITEM_IMAGE_FACTORY,
            (&mut factory as *mut *mut ShellItemImageFactory).cast(),
        )
    } != 0
        || factory.is_null()
    {
        return None;
    }

    let vtbl = (unsafe { (*factory).vtbl.as_ref() })?;
    let mut bitmap: HBITMAP = std::ptr::null_mut();
    // SAFETY: `factory` is a live COM object, `vtbl` was copied from it, and
    // `bitmap` is an out parameter owned by the caller on success.
    let result = unsafe {
        (vtbl.get_image)(
            factory.cast(),
            SIZE {
                cx: SHELL_PREVIEW_SIDE,
                cy: SHELL_PREVIEW_SIDE,
            },
            SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK,
            &mut bitmap,
        )
    };
    unsafe { (vtbl.release)(factory.cast()) };
    if result != 0 || bitmap.is_null() {
        None
    } else {
        Some(bitmap)
    }
}

unsafe fn gallery_thumbnail_from_path(path: &Path) -> Option<HBITMAP> {
    let wide_path = wide_path(path);
    let mut source: *mut GpBitmap = std::ptr::null_mut();
    if unsafe { GdipCreateBitmapFromFile(wide_path.as_ptr(), &mut source) } != 0 || source.is_null()
    {
        return None;
    }
    let mut source_width = 0u32;
    let mut source_height = 0u32;
    unsafe {
        GdipGetImageWidth(source.cast(), &mut source_width);
        GdipGetImageHeight(source.cast(), &mut source_height);
    }
    if gallery_aspect_fit(source_width, source_height).is_none() {
        unsafe { GdipDisposeImage(source.cast()) };
        return None;
    }
    let mut tile: *mut GpBitmap = std::ptr::null_mut();
    if unsafe {
        GdipCreateBitmapFromScan0(
            GALLERY_THUMBNAIL_SIDE,
            GALLERY_THUMBNAIL_SIDE,
            0,
            GALLERY_PIXEL_FORMAT_32BPP_ARGB,
            std::ptr::null(),
            &mut tile,
        )
    } != 0
        || tile.is_null()
    {
        unsafe { GdipDisposeImage(source.cast()) };
        return None;
    }
    let mut graphics: *mut GpGraphics = std::ptr::null_mut();
    if unsafe { GdipGetImageGraphicsContext(tile.cast(), &mut graphics) } != 0 || graphics.is_null()
    {
        unsafe {
            GdipDisposeImage(tile.cast());
            GdipDisposeImage(source.cast());
        }
        return None;
    }
    let rect = gallery_aspect_fit(source_width, source_height)?;
    let mut bitmap: HBITMAP = std::ptr::null_mut();
    if unsafe {
        GdipDrawImageRectI(
            graphics,
            source.cast(),
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        )
    } != 0
        || unsafe { GdipCreateHBITMAPFromBitmap(tile, &mut bitmap, 0) } != 0
        || bitmap.is_null()
    {
        unsafe {
            GdipDeleteGraphics(graphics);
            GdipDisposeImage(tile.cast());
            GdipDisposeImage(source.cast());
        }
        return None;
    }
    unsafe {
        GdipDeleteGraphics(graphics);
        GdipDisposeImage(tile.cast());
        GdipDisposeImage(source.cast());
    }
    Some(bitmap)
}

fn enqueue_shell_job(job: WorkerJob) -> Result<(), &'static str> {
    let sender = SHELL_TX.get().ok_or("文件操作队列不可用")?;
    sender.try_send(job).map_err(|_| "文件操作队列已满")
}

fn shell_worker(receiver: Receiver<WorkerJob>, target: UiTarget) {
    while let Ok(job) = receiver.recv() {
        match job {
            WorkerJob::Exit => break,
            WorkerJob::Shell(action, path) => {
                let result = run_shell_action(&action, &path)
                    .map_err(|error| format!("{}失败：{error}", display_shell_action(&action)));
                post_event(target, UiEvent::Shell(action, path, result));
            }
            WorkerJob::SettingsShell(action, path) => {
                let result = run_shell_action(&action, &path);
                post_event(target, UiEvent::SettingsShell(action, result));
            }
            WorkerJob::FullSearchShell(action, path) => {
                let result = run_shell_action(&action, &path);
                post_full_search_shell(target, action, PathBuf::new(), result);
            }
            WorkerJob::FullSearchShellBatch(action, paths) => {
                let outcome =
                    shell_batch_outcome(paths.iter().map(|path| run_shell_action(&action, path)));
                let result = if outcome.failed == 0 {
                    Ok(())
                } else {
                    Err(shell_batch_status(&action, &outcome))
                };
                post_full_search_shell(target, action, PathBuf::new(), result);
            }
            _ => {}
        }
    }
}

fn ipc_worker(receiver: Receiver<WorkerJob>, target: UiTarget, endpoint: String) {
    let mut connection = None;
    while let Ok(job) = receiver.recv() {
        match job {
            WorkerJob::Exit => break,
            WorkerJob::Search {
                query,
                generation,
                filters,
                options,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let Some(conn) = connection.as_mut() else {
                    post_search_error(target, generation, "后台搜索连接不可用");
                    continue;
                };
                let request = Request::SearchFilteredOptions {
                    query,
                    top_k: TOP_K,
                    filters,
                    options,
                };
                match conn.request(request) {
                    Ok(Response::SearchFound { hits, evidence, .. }) => {
                        post_search_batch(target, generation, hits, evidence, true);
                    }
                    Ok(Response::Error { message }) => {
                        post_search_error(target, generation, format!("后台错误：{message}"));
                    }
                    Ok(_) => {
                        post_search_error(target, generation, "后台返回了不支持的搜索响应");
                    }
                    Err(error) => {
                        connection = None;
                        post_search_error(
                            target,
                            generation,
                            format!("后台搜索连接不可用（{error}）"),
                        );
                    }
                }
            }
            WorkerJob::Aux(kind) => {
                let outcome = if kind == AuxKind::Filters {
                    AuxOutcome::Filters(
                        FILTER_PANEL_RELATION_LABELS
                            .iter()
                            .map(|label| (*label).to_owned())
                            .collect(),
                    )
                } else {
                    if connection.is_none() {
                        connection = ps_ipc::Connection::connect(&endpoint).ok();
                    }
                    match connection.as_mut() {
                        None => AuxOutcome::Error("后台连接不可用".to_owned()),
                        Some(connection) => {
                            let request = match kind {
                                AuxKind::Schedule => Request::ListSchedule,
                                AuxKind::Collections => Request::ListCollections,
                                AuxKind::Sources => Request::ListRoots,
                                AuxKind::Builder => Request::ListSmartCollections,
                                _ => unreachable!("non-filter aux kinds are handled above"),
                            };
                            match connection.request(request) {
                                Ok(Response::ScheduleList { entries }) => {
                                    AuxOutcome::Schedule(entries)
                                }
                                Ok(Response::CollectionList { collections }) => {
                                    AuxOutcome::Collections(
                                        collections
                                            .into_iter()
                                            .map(|collection| {
                                                format!(
                                                    "{}（{}）",
                                                    collection.title, collection.member_count
                                                )
                                            })
                                            .collect(),
                                    )
                                }
                                Ok(Response::RootList { roots }) => AuxOutcome::Sources(
                                    roots
                                        .into_iter()
                                        .map(|root| (root.id, root.path, root.enabled))
                                        .collect(),
                                ),
                                Ok(Response::SmartCollectionList { collections }) => {
                                    AuxOutcome::Builder(collections)
                                }
                                Ok(_) | Err(_) => AuxOutcome::Error("暂无数据".to_owned()),
                            }
                        }
                    }
                };
                post_aux(target, outcome);
            }
            WorkerJob::AuxSmartCreate {
                title,
                query,
                builder_expr,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let outcome = match connection.as_mut() {
                    None => AuxOutcome::Error("后台连接不可用".to_owned()),
                    Some(connection) => {
                        match connection.request(Request::PutSmartCollection {
                            title,
                            query,
                            filter: None,
                            view: None,
                            type_filter: None,
                            builder: None,
                            builder_expr,
                        }) {
                            Ok(Response::Ack { .. }) => {
                                match connection.request(Request::ListSmartCollections) {
                                    Ok(Response::SmartCollectionList { collections }) => {
                                        AuxOutcome::Builder(collections)
                                    }
                                    Ok(_) | Err(_) => {
                                        AuxOutcome::Error("保存成功，但列表刷新失败".to_owned())
                                    }
                                }
                            }
                            Ok(Response::Error { message }) => {
                                AuxOutcome::Error(format!("保存 Smart Collection 失败：{message}"))
                            }
                            Err(_) => {
                                AuxOutcome::Error("保存 Smart Collection 失败：连接错误".to_owned())
                            }
                            Ok(_) => AuxOutcome::Error("保存 Smart Collection 失败".to_owned()),
                        }
                    }
                };
                post_aux(target, outcome);
            }
            WorkerJob::AuxSmartDelete { id } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let outcome = match connection.as_mut() {
                    None => AuxOutcome::Error("后台连接不可用".to_owned()),
                    Some(connection) => {
                        match connection.request(Request::DeleteSmartCollection { id }) {
                            Ok(Response::Ack { .. }) => {
                                match connection.request(Request::ListSmartCollections) {
                                    Ok(Response::SmartCollectionList { collections }) => {
                                        AuxOutcome::Builder(collections)
                                    }
                                    Ok(_) | Err(_) => {
                                        AuxOutcome::Error("删除成功，但列表刷新失败".to_owned())
                                    }
                                }
                            }
                            Ok(Response::Error { message }) => {
                                AuxOutcome::Error(format!("删除 Smart Collection 失败：{message}"))
                            }
                            Ok(_) | Err(_) => {
                                AuxOutcome::Error("删除 Smart Collection 失败".to_owned())
                            }
                        }
                    }
                };
                post_aux(target, outcome);
            }
            WorkerJob::AuxSmartRun { id } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                match connection.as_mut() {
                    None => post_aux(target, AuxOutcome::Error("后台连接不可用".to_owned())),
                    Some(connection) => match connection.request(Request::ListSmartCollections) {
                        Ok(Response::SmartCollectionList { collections }) => {
                            match collections
                                .into_iter()
                                .find(|collection| collection.id == id)
                            {
                                Some(collection) => {
                                    post_event(target, UiEvent::SmartRun(Box::new(collection)));
                                }
                                None => post_aux(
                                    target,
                                    AuxOutcome::Error("Smart Collection 不存在".to_owned()),
                                ),
                            }
                        }
                        Ok(Response::Error { message }) => post_aux(
                            target,
                            AuxOutcome::Error(format!("读取 Smart Collection 失败：{message}")),
                        ),
                        Err(_) => post_aux(
                            target,
                            AuxOutcome::Error("读取 Smart Collection 失败：连接错误".to_owned()),
                        ),
                        Ok(_) => {
                            post_aux(target, AuxOutcome::Error("后台返回不支持的响应".to_owned()))
                        }
                    },
                }
            }
            WorkerJob::FullSearchBufferCollections => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let result = match connection.as_mut() {
                    None => Err("后台连接不可用".to_owned()),
                    Some(connection) => match connection.request(Request::ListCollections) {
                        Ok(Response::CollectionList { collections }) => Ok(collections
                            .into_iter()
                            .take(MENU_BUFFER_COLLECTION_MAX)
                            .collect()),
                        Ok(Response::Error { message }) => Err(message),
                        Ok(_) => Err("后台返回不支持的响应".to_owned()),
                        Err(_) => Err("连接错误".to_owned()),
                    },
                };
                post_event(
                    target,
                    UiEvent::FullSearchBufferCollections(Box::new(result)),
                );
            }
            WorkerJob::FullSearchBufferAddToCollection {
                collection_id,
                paths,
            } => {
                let result = match full_search_buffer_add_collection_requests(collection_id, paths)
                {
                    Err(message) => Err(message.to_owned()),
                    Ok(requests) => {
                        if connection.is_none() {
                            connection = ps_ipc::Connection::connect(&endpoint).ok();
                        }
                        match connection.as_mut() {
                            None => Err("后台连接不可用".to_owned()),
                            Some(connection) => {
                                let mut added = 0usize;
                                let mut error = None;
                                for request in requests {
                                    match connection.request(request) {
                                        Ok(Response::Ack { .. }) => added += 1,
                                        Ok(Response::Error { message }) => {
                                            error = Some(message);
                                            break;
                                        }
                                        Ok(_) => {
                                            error = Some("后台返回不支持的响应".to_owned());
                                            break;
                                        }
                                        Err(_) => {
                                            error = Some("连接错误".to_owned());
                                            break;
                                        }
                                    }
                                }
                                match error {
                                    Some(error) => Err(format!("已加入 {added} 项：{error}")),
                                    None => Ok(format!("已加入收藏：{added} 项")),
                                }
                            }
                        }
                    }
                };
                post_event(target, UiEvent::FullSearchBufferAdd(Box::new(result)));
            }
            WorkerJob::AuxScheduleCreate {
                title,
                starts_at_ms,
                ends_at_ms,
                note,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let outcome = match connection.as_mut() {
                    None => AuxOutcome::Error("后台连接不可用".to_owned()),
                    Some(connection) => {
                        match connection.request(Request::PutSchedule {
                            title,
                            starts_at_ms,
                            ends_at_ms,
                            note,
                        }) {
                            Ok(Response::Ack { .. }) => {
                                match connection.request(Request::ListSchedule) {
                                    Ok(Response::ScheduleList { entries }) => {
                                        AuxOutcome::Schedule(entries)
                                    }
                                    Ok(_) | Err(_) => {
                                        AuxOutcome::Error("添加成功，但列表刷新失败".to_owned())
                                    }
                                }
                            }
                            Ok(Response::Error { message }) => {
                                AuxOutcome::Error(format!("添加日程失败：{message}"))
                            }
                            Ok(_) | Err(_) => AuxOutcome::Error("添加日程失败".to_owned()),
                        }
                    }
                };
                post_aux(target, outcome);
            }
            WorkerJob::AuxScheduleDelete { id } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let outcome = match connection.as_mut() {
                    None => AuxOutcome::Error("后台连接不可用".to_owned()),
                    Some(connection) => match connection.request(Request::DeleteSchedule { id }) {
                        Ok(Response::Ack { .. }) => {
                            match connection.request(Request::ListSchedule) {
                                Ok(Response::ScheduleList { entries }) => {
                                    AuxOutcome::Schedule(entries)
                                }
                                Ok(_) | Err(_) => {
                                    AuxOutcome::Error("删除成功，但列表刷新失败".to_owned())
                                }
                            }
                        }
                        Ok(Response::Error { message }) => {
                            AuxOutcome::Error(format!("删除日程失败：{message}"))
                        }
                        Ok(_) | Err(_) => AuxOutcome::Error("删除日程失败".to_owned()),
                    },
                };
                post_aux(target, outcome);
            }
            WorkerJob::SettingsLoad => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let outcome = match connection.as_mut() {
                    Some(conn) => load_settings(conn),
                    None => SettingsOutcome {
                        error: Some("后台连接不可用".to_owned()),
                        ..SettingsOutcome::default()
                    },
                };
                post_settings(target, outcome);
            }
            WorkerJob::SettingsAddRoot(path) => {
                let outcome = run_settings_mutation(
                    &mut connection,
                    endpoint.clone(),
                    Request::AddRoot {
                        root: path,
                        label: String::new(),
                    },
                );
                post_settings(target, outcome);
            }
            WorkerJob::SettingsRoot(id, enabled) => {
                let outcome = run_settings_mutation(
                    &mut connection,
                    endpoint.clone(),
                    Request::SetRoot { id, enabled },
                );
                post_settings(target, outcome);
            }
            WorkerJob::SettingsRemoveRoot(id) => {
                let outcome = run_settings_mutation(
                    &mut connection,
                    endpoint.clone(),
                    Request::RemoveRoot { id },
                );
                post_settings(target, outcome);
            }
            WorkerJob::SettingsControl(action) => {
                let outcome = run_settings_mutation(
                    &mut connection,
                    endpoint.clone(),
                    Request::IndexControl { action },
                );
                post_settings(target, outcome);
            }
            WorkerJob::SettingsPrivacy(action) => {
                let mut outcome =
                    run_settings_mutation(&mut connection, endpoint.clone(), action.request());
                if outcome.error.is_none() {
                    outcome.notice = Some(action.success_message().to_owned());
                }
                post_settings(target, outcome);
            }
            WorkerJob::FullSearchSearch {
                query,
                generation,
                filters,
                filter_expr,
                options,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let Some(conn) = connection.as_mut() else {
                    post_full_search_error(target, generation, "后台搜索连接不可用");
                    continue;
                };
                let request = Request::SearchFilteredExpr {
                    query,
                    top_k: TOP_K,
                    filters,
                    filter_expr,
                    options,
                };
                match conn.request(request) {
                    Ok(Response::SearchFound { hits, evidence, .. }) => {
                        post_full_search_batch(target, generation, hits, evidence, true)
                    }
                    Ok(Response::Error { message }) => {
                        post_full_search_error(target, generation, format!("后台错误：{message}"))
                    }
                    Ok(_) => {
                        post_full_search_error(target, generation, "后台返回了不支持的搜索响应")
                    }
                    Err(error) => {
                        connection = None;
                        post_full_search_error(
                            target,
                            generation,
                            format!("后台搜索连接不可用（{error}）"),
                        );
                    }
                }
            }
            WorkerJob::FullSearchSimilar {
                generation,
                root_id,
                object_id,
                path,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let Some(conn) = connection.as_mut() else {
                    post_full_search_error(target, generation, "后台相似搜索连接不可用");
                    continue;
                };
                let request = full_search_similar_request(root_id, object_id, &path);
                match conn.request(request) {
                    Ok(
                        Response::SimilarList { hits, .. }
                        | Response::PhotoSimilarList { hits, .. }
                        | Response::VideoSimilarList { hits, .. },
                    ) => post_full_search_context(
                        target,
                        generation,
                        ContextLensKind::Similar,
                        object_id,
                        path,
                        String::new(),
                        hits,
                    ),
                    Ok(Response::Error { message }) => {
                        post_full_search_error(target, generation, format!("后台错误：{message}"))
                    }
                    Ok(_) => {
                        post_full_search_error(target, generation, "后台返回了不支持的相似搜索响应")
                    }
                    Err(error) => {
                        connection = None;
                        post_full_search_error(
                            target,
                            generation,
                            format!("后台相似搜索连接不可用（{error}）"),
                        );
                    }
                }
            }
            WorkerJob::FullSearchTimeNeighbors {
                generation,
                root_id,
                object_id,
                source_path,
                source_name,
            } => {
                if connection.is_none() {
                    connection = ps_ipc::Connection::connect(&endpoint).ok();
                }
                let Some(conn) = connection.as_mut() else {
                    post_full_search_error(target, generation, "后台时间邻接连接不可用");
                    continue;
                };
                let request = Request::TimeNeighbors {
                    root_id,
                    object_id,
                    window_ms: FULL_SEARCH_TIME_NEIGHBOR_WINDOW_MS,
                    top_k: TOP_K,
                };
                match conn.request(request) {
                    Ok(Response::SimilarList { hits, .. }) => post_full_search_context(
                        target,
                        generation,
                        ContextLensKind::TimeNeighbors,
                        object_id,
                        source_path,
                        source_name,
                        hits,
                    ),
                    Ok(Response::Error { message }) => {
                        post_full_search_error(target, generation, format!("后台错误：{message}"))
                    }
                    Ok(_) => {
                        post_full_search_error(target, generation, "后台返回了不支持的时间邻接响应")
                    }
                    Err(error) => {
                        connection = None;
                        post_full_search_error(
                            target,
                            generation,
                            format!("后台时间邻接连接不可用（{error}）"),
                        );
                    }
                }
            }
            WorkerJob::FullSearchCreatedMetadata { .. } => {}
            WorkerJob::FullSearchGalleryPreview { .. } => {}
            WorkerJob::InspectorPreview { .. } => {}
            WorkerJob::InspectorNoteGet { .. } => {}
            WorkerJob::InspectorNoteSave { .. } => {}
            WorkerJob::InspectorNoteDelete { .. } => {}
            WorkerJob::InspectorMetadataGet { .. } => {}
            WorkerJob::InspectorFavoritePut { .. } => {}
            WorkerJob::InspectorTagPut { .. } => {}
            WorkerJob::InspectorTagDelete { .. } => {}
            WorkerJob::QuickLookPreview { .. } => {}
            WorkerJob::QuickLookNote { .. } => {}
            _ => {}
        }
    }
}

fn load_settings(connection: &mut ps_ipc::Connection) -> SettingsOutcome {
    let mut outcome = SettingsOutcome::default();
    match connection.request(Request::ListRoots) {
        Ok(Response::RootList { roots }) => outcome.roots = roots,
        Ok(Response::Error { message }) => {
            outcome.error = Some(format!("扫描位置：{message}"));
            return outcome;
        }
        Ok(_) => {
            outcome.error = Some("后台返回了不支持的扫描位置响应".to_owned());
            return outcome;
        }
        Err(error) => {
            outcome.error = Some(error.to_string());
            return outcome;
        }
    }
    match connection.request(Request::IndexStatus) {
        Ok(Response::IndexInfo { status }) => outcome.status = status,
        Ok(Response::Error { message }) => {
            outcome.error = Some(format!("索引状态：{message}"));
        }
        Ok(_) => outcome.error = Some("后台返回了不支持的索引状态响应".to_owned()),
        Err(error) => outcome.error = Some(error.to_string()),
    }
    match connection.request(Request::ModelStatus) {
        Ok(Response::ModelStatus { status }) => outcome.models = status,
        Ok(Response::Error { message }) => {
            outcome.error = Some(format!("模型状态：{message}"));
        }
        Ok(_) => outcome.error = Some("后台返回了不支持的模型状态响应".to_owned()),
        Err(error) => outcome.error = Some(error.to_string()),
    }
    match connection.request(Request::Capabilities) {
        Ok(Response::CapabilitiesList { capabilities }) => {
            outcome.capabilities = capabilities
                .into_iter()
                .take(DIAGNOSTICS_MAX_CAPABILITIES)
                .collect();
        }
        Ok(Response::Error { message }) => {
            outcome.error = Some(format!("平台能力：{message}"));
        }
        Ok(_) => outcome.error = Some("后台返回了不支持的平台能力响应".to_owned()),
        Err(error) => outcome.error = Some(error.to_string()),
    }
    outcome
}

fn run_settings_mutation(
    connection: &mut Option<ps_ipc::Connection>,
    endpoint: String,
    request: Request,
) -> SettingsOutcome {
    if connection.is_none() {
        *connection = ps_ipc::Connection::connect(&endpoint).ok();
    }
    let Some(conn) = connection.as_mut() else {
        return SettingsOutcome {
            error: Some("后台连接不可用".to_owned()),
            ..SettingsOutcome::default()
        };
    };
    let mutation = match conn.request(request) {
        Ok(Response::Ack { .. }) => Ok(()),
        Ok(Response::Error { message }) => Err(format!("后台错误：{message}")),
        Ok(_) => Err("后台返回了不支持的设置响应".to_owned()),
        Err(error) => Err(error.to_string()),
    };
    if let Err(error) = mutation {
        if error.starts_with("后台错误：") {
            return SettingsOutcome {
                error: Some(error),
                ..SettingsOutcome::default()
            };
        }
        *connection = None;
        return SettingsOutcome {
            error: Some(format!("设置更新失败（{error}）")),
            ..SettingsOutcome::default()
        };
    }
    load_settings(conn)
}

fn post_settings(target: UiTarget, outcome: SettingsOutcome) {
    post_event(target, UiEvent::Settings(Box::new(outcome)));
}
fn post_search_batch(
    target: UiTarget,
    generation: u64,
    hits: Vec<SearchHit>,
    evidence: Vec<Option<MatchEvidence>>,
    terminal: bool,
) {
    post_event(
        target,
        UiEvent::Search(SearchOutcome::Batch {
            generation,
            hits,
            evidence,
            terminal,
        }),
    );
}
fn post_search_error<S: Into<String>>(target: UiTarget, generation: u64, message: S) {
    post_event(
        target,
        UiEvent::Search(SearchOutcome::Error {
            generation,
            message: message.into(),
        }),
    );
}
fn post_aux(target: UiTarget, outcome: AuxOutcome) {
    post_event(target, UiEvent::Aux(outcome));
}
fn post_full_search_batch(
    target: UiTarget,
    generation: u64,
    hits: Vec<SearchHit>,
    evidence: Vec<Option<MatchEvidence>>,
    terminal: bool,
) {
    post_event(
        target,
        UiEvent::FullSearch(SearchOutcome::Batch {
            generation,
            hits,
            evidence,
            terminal,
        }),
    );
}
fn post_full_search_error<S: Into<String>>(target: UiTarget, generation: u64, message: S) {
    post_event(
        target,
        UiEvent::FullSearch(SearchOutcome::Error {
            generation,
            message: message.into(),
        }),
    );
}
fn post_full_search_context(
    target: UiTarget,
    generation: u64,
    kind: ContextLensKind,
    center_object_id: u64,
    center_path: String,
    center_name: String,
    hits: Vec<SearchHit>,
) {
    post_event(
        target,
        UiEvent::FullSearch(SearchOutcome::Context {
            generation,
            kind,
            center_object_id,
            center_path,
            center_name,
            hits,
        }),
    );
}
fn post_full_search_shell(
    target: UiTarget,
    action: ShellAction,
    path: PathBuf,
    result: Result<(), String>,
) {
    post_event(target, UiEvent::FullSearchShell(action, path, result));
}
fn post_full_search_created_metadata(
    target: UiTarget,
    generation: u64,
    created_ms: Vec<Option<u64>>,
) {
    post_event(
        target,
        UiEvent::FullSearch(SearchOutcome::CreatedMetadata {
            generation,
            created_ms,
        }),
    );
}
fn post_full_search_gallery_preview(
    target: UiTarget,
    generation: u64,
    object_id: u64,
    bitmap: HBITMAP,
) {
    post_event(
        target,
        UiEvent::FullSearch(SearchOutcome::GalleryPreview {
            generation,
            object_id,
            bitmap,
        }),
    );
}

fn post_full_search_inspector_preview(
    target: UiTarget,
    generation: u64,
    object_id: u64,
    path: String,
    bitmap: Option<HBITMAP>,
) {
    post_event(
        target,
        UiEvent::FullSearch(SearchOutcome::InspectorPreview {
            generation,
            object_id,
            path,
            bitmap,
        }),
    );
}

fn post_quicklook_preview(
    target: UiTarget,
    generation: u64,
    object_id: u64,
    path: String,
    bitmap: Option<HBITMAP>,
) {
    post_event(
        target,
        UiEvent::Search(SearchOutcome::QuickLookPreview {
            generation,
            object_id,
            path,
            bitmap,
        }),
    );
}

fn post_quicklook_note(target: UiTarget, note: QuickLookNote) {
    post_event(target, UiEvent::QuickLookNote(Box::new(note)));
}

fn post_inspector_note(target: UiTarget, outcome: InspectorNoteOutcome) {
    post_event(target, UiEvent::InspectorNote(Box::new(outcome)));
}

fn fetch_inspector_metadata(
    connection: &mut ps_ipc::Connection,
    path: &str,
) -> Result<InspectorMetadata, String> {
    let favorite = match connection.request(Request::GetFileFavorite {
        path: path.to_owned(),
    }) {
        Ok(Response::FileFavorite { favorite }) => favorite,
        Ok(Response::Error { message }) => return Err(message),
        Ok(_) => return Err("后台返回了不支持的收藏响应".to_owned()),
        Err(error) => return Err(error.to_string()),
    };
    let tags = match connection.request(Request::GetFileTags {
        path: path.to_owned(),
    }) {
        Ok(Response::FileTags { tags }) => tags.tags,
        Ok(Response::Error { message }) => return Err(message),
        Ok(_) => return Err("后台返回了不支持的标签响应".to_owned()),
        Err(error) => return Err(error.to_string()),
    };
    Ok(InspectorMetadata { favorite, tags })
}

fn post_inspector_metadata(target: UiTarget, outcome: InspectorMetadataOutcome) {
    post_event(target, UiEvent::InspectorMetadata(Box::new(outcome)));
}

fn post_event(target: UiTarget, event: UiEvent) {
    let payload = Box::into_raw(Box::new(event));
    unsafe {
        if PostMessageW(target.0, APP_EVENT, 0, payload as LPARAM) == 0 {
            drop(Box::from_raw(payload));
        }
    };
}

unsafe fn post_boxed_message<T>(window: HWND, message: u32, wparam: WPARAM, payload: Box<T>) {
    let payload = Box::into_raw(payload);
    unsafe {
        if PostMessageW(window, message, wparam, payload as LPARAM) == 0 {
            drop(Box::from_raw(payload));
        }
    }
}

unsafe fn read_edit_text(edit: HWND) -> String {
    let length = GetWindowTextLengthW(edit);
    if length <= 0 {
        return String::new();
    }
    let mut buffer = vec![0u16; usize::try_from(length + 1).unwrap_or(4096)];
    let copied = GetWindowTextW(edit, buffer.as_mut_ptr(), buffer.len() as i32);
    buffer.truncate(usize::try_from(copied.max(0)).unwrap_or(0));
    String::from_utf16_lossy(&buffer)
}

fn smart_collection_input_error(title: &str, query: &str) -> Option<String> {
    if title.trim().is_empty() {
        return Some("标题不能为空".to_owned());
    }
    if title.len() > MAX_LABEL_LEN {
        return Some(format!("标题最多 {MAX_LABEL_LEN} 字节"));
    }
    if query.trim().is_empty() {
        return Some("查询不能为空".to_owned());
    }
    if query.len() > MAX_QUERY_LEN {
        return Some(format!("查询最多 {MAX_QUERY_LEN} 字节"));
    }
    None
}

fn normalized_smart_builder_expr(raw: &str) -> Result<Option<String>, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.len() > MAX_QUERY_LEN {
        return Err("筛选快照为空或过大");
    }
    let value =
        serde_json::from_str::<serde_json::Value>(raw).map_err(|_| "筛选快照不是有效 JSON")?;
    smart_filter_expr_from_snapshot(Some(raw))?;
    serde_json::to_string(&value)
        .map(Some)
        .map_err(|_| "筛选快照无法序列化")
}

fn smart_save_enabled(title: &str, query: &str, builder_expr: &str) -> bool {
    smart_collection_input_error(title, query).is_none()
        && normalized_smart_builder_expr(builder_expr).is_ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SmartBuilderField {
    Extension,
    Kind,
    Path,
    Modified,
    Size,
    Duplicates,
    Notes,
    Collections,
    Ocr,
    Asr,
    ImageSemantic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SmartBuilderOperator {
    Is,
    Under,
    NotUnder,
    After,
    Before,
    Greater,
    Less,
}

impl SmartBuilderField {
    const ALL: [Self; 11] = [
        Self::Extension,
        Self::Kind,
        Self::Path,
        Self::Modified,
        Self::Size,
        Self::Duplicates,
        Self::Notes,
        Self::Collections,
        Self::Ocr,
        Self::Asr,
        Self::ImageSemantic,
    ];

    fn from_index(index: isize) -> Option<Self> {
        usize::try_from(index)
            .ok()?
            .checked_sub(1)
            .and_then(|index| Self::ALL.get(index))
            .copied()
    }

    fn label(self) -> &'static str {
        match self {
            Self::Extension => "扩展名",
            Self::Kind => "对象类型",
            Self::Path => "路径",
            Self::Modified => "修改时间",
            Self::Size => "大小",
            Self::Duplicates => "重复文件",
            Self::Notes => "笔记",
            Self::Collections => "收藏",
            Self::Ocr => "OCR",
            Self::Asr => "语音文本",
            Self::ImageSemantic => "图像语义",
        }
    }

    fn operators(self) -> &'static [SmartBuilderOperator] {
        match self {
            Self::Extension | Self::Kind => &[SmartBuilderOperator::Is],
            Self::Path => &[SmartBuilderOperator::Under, SmartBuilderOperator::NotUnder],
            Self::Modified => &[SmartBuilderOperator::After, SmartBuilderOperator::Before],
            Self::Size => &[SmartBuilderOperator::Greater, SmartBuilderOperator::Less],
            Self::Duplicates
            | Self::Notes
            | Self::Collections
            | Self::Ocr
            | Self::Asr
            | Self::ImageSemantic => &[SmartBuilderOperator::Is],
        }
    }
}

impl SmartBuilderOperator {
    fn from_index(field: SmartBuilderField, index: isize) -> Option<Self> {
        let index = usize::try_from(index).ok()?.checked_sub(1)?;
        field.operators().get(index).copied()
    }

    fn label(self) -> &'static str {
        match self {
            Self::Is => "是",
            Self::Under => "位于",
            Self::NotUnder => "不位于",
            Self::After => "不早于",
            Self::Before => "早于",
            Self::Greater => "大于",
            Self::Less => "小于",
        }
    }
}

fn parse_smart_builder_size(raw: &str) -> Result<u64, &'static str> {
    let text = raw.trim();
    let (number, unit) = text.split_once(char::is_whitespace).unwrap_or((text, "B"));
    let multiplier: u128 = match unit.trim().to_ascii_uppercase().as_str() {
        "" | "B" => 1,
        "KB" => 1_024,
        "MB" => 1_048_576,
        "GB" => 1_073_741_824,
        "TB" => 1_099_511_627_776,
        _ => return Err("大小单位无效"),
    };
    let number = number.trim().parse::<f64>().map_err(|_| "大小无效")?;
    if !number.is_finite() || number < 0.0 || number > 1.0e15 {
        return Err("大小无效");
    }
    let bytes = number * multiplier as f64;
    if !bytes.is_finite() || bytes < 0.0 || bytes > u64::MAX as f64 {
        return Err("大小超出限制");
    }
    Ok(bytes as u64)
}

fn parse_smart_builder_condition(
    field: SmartBuilderField,
    operator: SmartBuilderOperator,
    raw_value: &str,
) -> Result<SearchFilterExpr, &'static str> {
    let supported = field.operators().contains(&operator);
    let value = raw_value.trim();
    let filter = match (field, operator) {
        (SmartBuilderField::Extension, SmartBuilderOperator::Is) if supported => {
            let extension = value.trim_start_matches('.').to_ascii_lowercase();
            if extension.is_empty()
                || extension.chars().any(|ch| {
                    ch.is_whitespace() || ch.is_control() || matches!(ch, '.' | '/' | '\\')
                })
            {
                return Err("扩展名无效");
            }
            SearchFilter::Extension(extension)
        }
        (SmartBuilderField::Kind, SmartBuilderOperator::Is) if supported => {
            let kind = value.to_ascii_lowercase();
            if !matches!(
                kind.as_str(),
                "file" | "note" | "bookmark" | "collection" | "schedule" | "setting"
            ) {
                return Err("对象类型无效");
            }
            SearchFilter::Kind(kind)
        }
        (SmartBuilderField::Path, SmartBuilderOperator::Under) if supported => {
            if value.is_empty() || value.contains('\0') {
                return Err("路径前缀无效");
            }
            SearchFilter::PathPrefix(value.to_owned())
        }
        (SmartBuilderField::Path, SmartBuilderOperator::NotUnder) if supported => {
            if value.is_empty() || value.contains('\0') {
                return Err("路径前缀无效");
            }
            SearchFilter::NotPathPrefix(value.to_owned())
        }
        (SmartBuilderField::Modified, SmartBuilderOperator::After) if supported => {
            let date = parse_civil_date(value).ok_or("日期必须是 YYYY-MM-DD")?;
            SearchFilter::MTimeStart(civil_date_at_midnight(date).ok_or("日期超出限制")?)
        }
        (SmartBuilderField::Modified, SmartBuilderOperator::Before) if supported => {
            let date = parse_civil_date(value).ok_or("日期必须是 YYYY-MM-DD")?;
            SearchFilter::MTimeEnd(civil_date_at_midnight(date).ok_or("日期超出限制")?)
        }
        (SmartBuilderField::Size, SmartBuilderOperator::Greater) if supported => {
            SearchFilter::SizeMin(parse_smart_builder_size(value)?)
        }
        (SmartBuilderField::Size, SmartBuilderOperator::Less) if supported => {
            SearchFilter::SizeMax(parse_smart_builder_size(value)?)
        }
        (
            SmartBuilderField::Duplicates
            | SmartBuilderField::Notes
            | SmartBuilderField::Collections
            | SmartBuilderField::Ocr
            | SmartBuilderField::Asr
            | SmartBuilderField::ImageSemantic,
            SmartBuilderOperator::Is,
        ) if supported => {
            if !matches!(value, "是" | "true" | "1") {
                return Err("布尔条件值必须是“是”");
            }
            match field {
                SmartBuilderField::Duplicates => SearchFilter::HasDuplicates,
                SmartBuilderField::Notes => SearchFilter::HasNotes,
                SmartBuilderField::Collections => SearchFilter::InAnyCollection,
                SmartBuilderField::Ocr => SearchFilter::HasOcr,
                SmartBuilderField::Asr => SearchFilter::HasAsr,
                SmartBuilderField::ImageSemantic => SearchFilter::HasImageSemantic,
                _ => return Err("条件字段无效"),
            }
        }
        _ => return Err("字段与操作符不匹配"),
    };
    Ok(SearchFilterExpr::Leaf(filter))
}

fn smart_filter_snapshot_value(filter: &SearchFilter) -> serde_json::Value {
    match filter {
        SearchFilter::Extension(value) => serde_json::json!({ "extension": value }),
        SearchFilter::RootId(value) => serde_json::json!({ "root_id": value }),
        SearchFilter::Kind(value) => serde_json::json!({ "kind": value }),
        SearchFilter::MTimeStart(value) => serde_json::json!({ "mtime_start": value }),
        SearchFilter::MTimeEnd(value) => serde_json::json!({ "mtime_end": value }),
        SearchFilter::SizeMin(value) => serde_json::json!({ "size_min": value }),
        SearchFilter::SizeMax(value) => serde_json::json!({ "size_max": value }),
        SearchFilter::PathPrefix(value) => serde_json::json!({ "path_prefix": value }),
        SearchFilter::NotPathPrefix(value) => serde_json::json!({ "not_path_prefix": value }),
        SearchFilter::HasDuplicates => serde_json::json!({ "has_duplicates": true }),
        SearchFilter::HasNotes => serde_json::json!({ "has_notes": true }),
        SearchFilter::InAnyCollection => serde_json::json!({ "in_any_collection": true }),
        SearchFilter::HasOcr => serde_json::json!({ "has_ocr": true }),
        SearchFilter::HasAsr => serde_json::json!({ "has_asr": true }),
        SearchFilter::HasImageSemantic => serde_json::json!({ "has_image_semantic": true }),
    }
}

fn smart_filter_expr_snapshot(expression: &SearchFilterExpr) -> Result<String, &'static str> {
    let value = match expression {
        SearchFilterExpr::Leaf(filter) => smart_filter_snapshot_value(filter),
        SearchFilterExpr::All(children) => serde_json::json!({
            "all": children.iter().map(smart_filter_expr_snapshot_value).collect::<Vec<_>>()
        }),
        SearchFilterExpr::Any(children) => serde_json::json!({
            "any": children.iter().map(smart_filter_expr_snapshot_value).collect::<Vec<_>>()
        }),
        SearchFilterExpr::Not(child) => {
            serde_json::json!({ "not": smart_filter_expr_snapshot_value(child) })
        }
    };
    let raw = serde_json::to_string(&value).map_err(|_| "筛选快照无法序列化")?;
    if raw.len() > MAX_QUERY_LEN {
        return Err("筛选快照过大");
    }
    Ok(raw)
}

fn smart_filter_expr_snapshot_value(expression: &SearchFilterExpr) -> serde_json::Value {
    match expression {
        SearchFilterExpr::Leaf(filter) => smart_filter_snapshot_value(filter),
        SearchFilterExpr::All(children) => serde_json::json!({
            "all": children.iter().map(smart_filter_expr_snapshot_value).collect::<Vec<_>>()
        }),
        SearchFilterExpr::Any(children) => serde_json::json!({
            "any": children.iter().map(smart_filter_expr_snapshot_value).collect::<Vec<_>>()
        }),
        SearchFilterExpr::Not(child) => {
            serde_json::json!({ "not": smart_filter_expr_snapshot_value(child) })
        }
    }
}

fn append_structured_smart_condition(
    raw: Option<&str>,
    condition: SearchFilterExpr,
) -> Result<Option<String>, &'static str> {
    let current = smart_filter_expr_from_snapshot(raw)?;
    let combined = match current {
        None => condition,
        Some(SearchFilterExpr::All(mut children)) => {
            children.push(condition);
            SearchFilterExpr::All(children)
        }
        Some(existing) => SearchFilterExpr::All(vec![existing, condition]),
    };
    combined.validate().map_err(|_| "筛选快照无效")?;
    smart_filter_expr_snapshot(&combined).map(Some)
}

fn smart_filter_from_value(value: &serde_json::Value) -> Result<SearchFilterExpr, &'static str> {
    let object = value.as_object().ok_or("筛选快照必须是 JSON 对象")?;
    if object.is_empty() || object.len() > SMART_FILTER_MAX_CONDITIONS {
        return Err("筛选快照条件数量超出限制");
    }
    let mut filters = Vec::with_capacity(object.len());
    for (key, value) in object {
        let filter = match key.as_str() {
            "extension" => {
                let extension = value.as_str().ok_or("extension 必须是字符串")?;
                let extension = extension
                    .trim()
                    .trim_start_matches('.')
                    .to_ascii_lowercase();
                SearchFilter::Extension(extension)
            }
            "kind" => {
                let kind = value.as_str().ok_or("kind 必须是字符串")?;
                SearchFilter::Kind(kind.trim().to_ascii_lowercase())
            }
            "root_id" => SearchFilter::RootId(value.as_u64().ok_or("root_id 必须是无符号整数")?),
            "mtime_start" => {
                SearchFilter::MTimeStart(value.as_i64().ok_or("mtime_start 必须是整数")?)
            }
            "mtime_end" => SearchFilter::MTimeEnd(value.as_i64().ok_or("mtime_end 必须是整数")?),
            "size_min" => SearchFilter::SizeMin(value.as_u64().ok_or("size_min 必须是无符号整数")?),
            "size_max" => SearchFilter::SizeMax(value.as_u64().ok_or("size_max 必须是无符号整数")?),
            "path_prefix" => SearchFilter::PathPrefix(
                value.as_str().ok_or("path_prefix 必须是字符串")?.to_owned(),
            ),
            "not_path_prefix" => SearchFilter::NotPathPrefix(
                value
                    .as_str()
                    .ok_or("not_path_prefix 必须是字符串")?
                    .to_owned(),
            ),
            "has_duplicates" => {
                if value.as_bool() != Some(true) {
                    return Err("布尔筛选必须为 true");
                }
                SearchFilter::HasDuplicates
            }
            "has_notes" => {
                if value.as_bool() != Some(true) {
                    return Err("布尔筛选必须为 true");
                }
                SearchFilter::HasNotes
            }
            "in_any_collection" => {
                if value.as_bool() != Some(true) {
                    return Err("布尔筛选必须为 true");
                }
                SearchFilter::InAnyCollection
            }
            "has_ocr" => {
                if value.as_bool() != Some(true) {
                    return Err("布尔筛选必须为 true");
                }
                SearchFilter::HasOcr
            }
            "has_asr" => {
                if value.as_bool() != Some(true) {
                    return Err("布尔筛选必须为 true");
                }
                SearchFilter::HasAsr
            }
            "has_image_semantic" => {
                if value.as_bool() != Some(true) {
                    return Err("布尔筛选必须为 true");
                }
                SearchFilter::HasImageSemantic
            }
            _ => return Err("筛选快照包含未知字段"),
        };
        filters.push(SearchFilterExpr::Leaf(filter));
    }
    if filters.len() == 1 {
        Ok(filters.remove(0))
    } else {
        Ok(SearchFilterExpr::All(filters))
    }
}

fn smart_filter_expr_from_value(
    value: &serde_json::Value,
    depth: usize,
) -> Result<SearchFilterExpr, &'static str> {
    if depth > SMART_FILTER_MAX_DEPTH {
        return Err("筛选表达式嵌套过深");
    }
    let object = value.as_object().ok_or("筛选表达式必须是 JSON 对象")?;
    if object.len() == 1 {
        let Some((key, child)) = object.iter().next() else {
            return Err("筛选快照条件数量超出限制");
        };
        match key.as_str() {
            "all" | "any" => {
                let values = child.as_array().ok_or("筛选组必须是数组")?;
                if values.is_empty() {
                    return Err("筛选组不能为空");
                }
                let mut children = Vec::with_capacity(values.len());
                for child in values {
                    children.push(smart_filter_expr_from_value(
                        child,
                        depth.checked_add(1).ok_or("筛选表达式嵌套过深")?,
                    )?);
                }
                if key == "all" {
                    Ok(SearchFilterExpr::All(children))
                } else {
                    Ok(SearchFilterExpr::Any(children))
                }
            }
            "not" => Ok(SearchFilterExpr::Not(Box::new(
                smart_filter_expr_from_value(
                    child,
                    depth.checked_add(1).ok_or("筛选表达式嵌套过深")?,
                )?,
            ))),
            _ => smart_filter_from_value(value),
        }
    } else {
        smart_filter_from_value(value)
    }
}

fn smart_filter_expr_range_is_reversed(expression: &SearchFilterExpr) -> bool {
    let mut mtime_start: Option<i64> = None;
    let mut mtime_end: Option<i64> = None;
    let mut size_min: Option<u64> = None;
    let mut size_max: Option<u64> = None;
    let mut nodes = 0usize;
    let mut pending = vec![expression];

    while let Some(expression) = pending.pop() {
        nodes += 1;
        if nodes > SMART_FILTER_MAX_DEPTH {
            return true;
        }
        match expression {
            SearchFilterExpr::Leaf(filter) => match filter {
                SearchFilter::MTimeStart(value) => {
                    mtime_start = Some(mtime_start.map_or(*value, |acc| acc.max(*value)));
                }
                SearchFilter::MTimeEnd(value) => {
                    mtime_end = Some(mtime_end.map_or(*value, |acc| acc.min(*value)));
                }
                SearchFilter::SizeMin(value) => {
                    size_min = Some(size_min.map_or(*value, |acc| acc.max(*value)));
                }
                SearchFilter::SizeMax(value) => {
                    size_max = Some(size_max.map_or(*value, |acc| acc.min(*value)));
                }
                _ => {}
            },
            SearchFilterExpr::Not(child) => pending.push(child),
            SearchFilterExpr::All(children) | SearchFilterExpr::Any(children) => {
                pending.extend(children);
            }
        }
    }
    mtime_start.is_some_and(|start| mtime_end.is_some_and(|end| start > end))
        || size_min.is_some_and(|min| size_max.is_some_and(|max| min > max))
}

fn smart_filter_expr_from_snapshot(
    raw: Option<&str>,
) -> Result<Option<SearchFilterExpr>, &'static str> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_QUERY_LEN {
        return Err("筛选快照为空或过大");
    }
    let value =
        serde_json::from_str::<serde_json::Value>(raw).map_err(|_| "筛选快照不是有效 JSON")?;
    let expression = smart_filter_expr_from_value(&value, 0)?;
    expression.validate().map_err(|_| "筛选快照无效")?;
    if smart_filter_expr_range_is_reversed(&expression) {
        return Err("筛选快照无效");
    }
    Ok(Some(expression))
}

fn smart_collection_search_input(
    collection: &SmartCollectionView,
) -> Result<SmartCollectionSearchInput, &'static str> {
    let query = collection.query.trim();
    if query.is_empty() || query.len() > MAX_QUERY_LEN {
        return Err("Smart Collection 查询为空或过大");
    }
    let mut parts = Vec::new();
    for raw in [
        collection.filter.as_deref(),
        collection.type_filter.as_deref(),
        collection.builder_expr.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(expression) = smart_filter_expr_from_snapshot(Some(raw))? {
            parts.push(expression);
        }
    }
    let filter_expr = match parts.len() {
        0 => None,
        1 => Some(parts.remove(0)),
        _ => Some(SearchFilterExpr::All(parts)),
    };
    if let Some(expression) = &filter_expr {
        expression.validate().map_err(|_| "筛选快照无效")?;
    }
    let view = match collection.view.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) => Some(FullSearchView::parse(value).ok_or("Smart Collection 视图无效")?),
    };
    Ok(SmartCollectionSearchInput {
        query: query.to_owned(),
        filter_expr,
        view,
    })
}

fn selected_smart_collection_id(
    collections: &[SmartCollectionView],
    selected: Option<usize>,
) -> Option<i64> {
    collections.get(selected?).map(|collection| collection.id)
}

fn show_action_menu(hwnd: HWND, state: &mut AppState) {
    let Some(hit) = state.state.hits.get(state.state.selected).cloned() else {
        return;
    };
    let menu = unsafe { Win::CreatePopupMenu() };
    if menu.is_null() {
        return;
    }
    let items = quick_search_action_menu_items(state.native_file_context_menu);
    for (id, text) in items {
        let wide = wide_utf16(text);
        unsafe { Win::AppendMenuW(menu, Win::MF_STRING, id, wide.as_ptr()) };
    }
    let mut cursor = POINT { x: 0, y: 0 };
    unsafe { Win::GetCursorPos(&mut cursor) };
    unsafe { Win::SetForegroundWindow(hwnd) };
    let command = unsafe {
        TrackPopupMenuEx(
            menu,
            Win::TPM_RETURNCMD | Win::TPM_RIGHTBUTTON,
            cursor.x,
            cursor.y,
            hwnd,
            std::ptr::null(),
        )
    };
    unsafe { Win::DestroyMenu(menu) };
    let path = PathBuf::from(&hit.path);
    let action = match command as usize {
        MENU_OPEN => ShellAction::Open,
        MENU_REVEAL => ShellAction::Reveal,
        MENU_NATIVE => ShellAction::NativeMenu,
        MENU_TERMINAL => terminal_shell_action(state.terminal, &state.terminal_command),
        _ => return,
    };
    start_shell_action(state, action, path);
}

fn terminal_shell_action(preference: TerminalPreference, command: &str) -> ShellAction {
    if preference == TerminalPreference::Custom {
        ShellAction::CustomTerminal(command.to_owned())
    } else {
        ShellAction::Terminal(preference)
    }
}

fn quick_search_action_menu_items(native_context_menu: bool) -> Vec<(usize, &'static str)> {
    let mut items = vec![(MENU_OPEN, "打开文件"), (MENU_REVEAL, "在文件管理器中显示")];
    if native_context_menu {
        items.push((MENU_NATIVE, "系统右键菜单"));
    }
    items.push((MENU_TERMINAL, "在此处打开终端"));
    items
}

fn start_shell_action(state: &mut AppState, action: ShellAction, path: PathBuf) {
    state.state.status = "正在执行文件操作…".to_owned();
    if enqueue_shell_job(WorkerJob::Shell(action, path)).is_err() {
        state.state.status = "操作队列已满".to_owned();
    }
    unsafe { InvalidateRect(state.hwnd, std::ptr::null(), 0) };
}

fn shell_success_hides_launcher(action: &ShellAction) -> bool {
    matches!(action, ShellAction::Open | ShellAction::Reveal)
}

fn shell_action_smoke_name(action: &ShellAction) -> &'static str {
    match action {
        ShellAction::Open => "open",
        ShellAction::OpenWith => "open_with",
        ShellAction::Properties => "properties",
        ShellAction::Reveal => "reveal",
        ShellAction::NativeMenu => "native_menu",
        ShellAction::Terminal(_) | ShellAction::CustomTerminal(_) => "terminal",
        ShellAction::CopyTo(_) => "copy_to",
        ShellAction::MoveTo(_) => "move_to",
        ShellAction::MoveToTrash => "move_to_trash",
    }
}

fn run_shell_action(action: &ShellAction, path: &Path) -> Result<(), String> {
    match action {
        ShellAction::Open => shell_open(path),
        ShellAction::OpenWith => shell_open_with(path),
        ShellAction::Properties => shell_properties(path),
        ShellAction::Reveal => reveal_in_explorer(path),
        ShellAction::NativeMenu => native_context_menu(path),
        ShellAction::Terminal(preference) => open_terminal_here(path, *preference),
        ShellAction::CustomTerminal(command) => custom_terminal_launch(command, path),
        ShellAction::CopyTo(destination) => copy_to_folder(path, destination),
        ShellAction::MoveTo(destination) => move_to_folder(path, destination),
        ShellAction::MoveToTrash => move_to_trash(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell::{ShellBatchOutcome, explorer_shell_path};

    fn native_test_path(test_name: &str, file_name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-gui-native")
            .join(test_name)
            .join(file_name)
    }

    #[test]
    fn filter_chips_parse_supported_tokens_and_filters() {
        let query = "风险 ext:pdf tag:工作 path:W:\\downloads after:2026-01-01 before:2026-06-30 kind:file kind:mp4";
        let chips = parse_filter_chips(query);
        assert_eq!(chips.len(), 7);
        assert_eq!(chips[0].label, "扩展 pdf");
        assert_eq!(
            chips[0].filter,
            Some(SearchFilter::Extension("pdf".to_owned()))
        );
        assert_eq!(chips[1].label, "标签 工作");
        assert_eq!(chips[1].filter, None);
        assert_eq!(
            chips[2].filter,
            Some(SearchFilter::PathPrefix("W:\\downloads".to_owned()))
        );
        assert_eq!(
            chips[3].filter,
            Some(SearchFilter::MTimeStart(1_767_225_600_000))
        );
        assert_eq!(
            chips[4].filter,
            Some(SearchFilter::MTimeEnd(1_782_863_999_999))
        );
        assert_eq!(chips[5].filter, Some(SearchFilter::Kind("file".to_owned())));
        assert_eq!(
            chips[6].filter,
            Some(SearchFilter::Extension("mp4".to_owned()))
        );
        assert_eq!(filter_chip_filters(query).len(), 6);
    }

    #[test]
    fn pinned_scopes_parse_valid_entries_and_reject_invalid_targets() {
        let raw = r#"
[[scopes]]
label = " Downloads "
root_id = 7

[[scopes]]
label = "路径"
path_prefix = "W:\\downloads\\complete"

[[scopes]]
label = "negative"
root_id = -1

[[scopes]]
label = "empty"

[[scopes]]
label = ""
root_id = 8
"#;
        let scopes = parse_pinned_scopes(raw);
        assert_eq!(
            scopes,
            vec![
                PinnedScope {
                    label: "Downloads".to_owned(),
                    root_id: Some(7),
                    path_prefix: None,
                },
                PinnedScope {
                    label: "路径".to_owned(),
                    root_id: None,
                    path_prefix: Some(r"W:\downloads\complete".to_owned()),
                },
            ]
        );
    }

    #[test]
    fn pinned_scopes_deduplicate_and_keep_newest_entries_within_cap() {
        let mut raw = String::from("[[scopes]]\nlabel = \"stale\"\nroot_id = 99\n");
        for index in 0..PINNED_SCOPE_MAX + 3 {
            raw.push_str(&format!(
                "\n[[scopes]]\nlabel = \"s{index}\"\nroot_id = {index}\n"
            ));
        }
        let scopes = parse_pinned_scopes(&raw);
        assert_eq!(scopes.len(), PINNED_SCOPE_MAX);
        assert_eq!(scopes[0].label, "s3");
        assert_eq!(scopes[PINNED_SCOPE_MAX - 1].label, "s18");
        assert!(!scopes.iter().any(|scope| scope.label == "stale"));
    }

    #[test]
    fn pinned_scopes_round_trip_and_enforce_save_bounds() {
        let run_id = std::process::id();
        let directory = native_test_path(&format!("pinned-scope-{run_id}"), "scopes.toml");
        let path = directory.clone();
        let scopes = vec![
            PinnedScope {
                label: "电影".to_owned(),
                root_id: Some(3),
                path_prefix: None,
            },
            PinnedScope {
                label: "下载".to_owned(),
                root_id: None,
                path_prefix: Some(r"W:\downloads\complete\other".to_owned()),
            },
        ];
        assert_eq!(save_pinned_scopes(&path, &scopes), Ok(()));
        assert_eq!(load_pinned_scopes(&path), scopes);
        let oversized_label = PinnedScope {
            label: "x".repeat(PINNED_SCOPE_LABEL_MAX_CHARS + 1),
            root_id: Some(1),
            path_prefix: None,
        };
        assert_eq!(save_pinned_scopes(&path, &[oversized_label]), Ok(()));
        assert!(load_pinned_scopes(&path).is_empty());
        let too_many: Vec<PinnedScope> = (0..=PINNED_SCOPE_MAX)
            .map(|index| PinnedScope {
                label: format!("s{index}"),
                root_id: Some(u64::try_from(index).unwrap_or(u64::MAX)),
                path_prefix: None,
            })
            .collect();
        assert!(save_pinned_scopes(&path, &too_many).is_err());
        drop(std::fs::remove_dir_all(
            directory.parent().unwrap_or(Path::new(".")),
        ));
    }

    #[test]
    fn pinned_scope_loader_rejects_oversized_file() {
        let run_id = std::process::id();
        let directory = native_test_path(&format!("pinned-scope-oversize-{run_id}"), "scopes.toml");
        let path = directory.clone();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![0_u8; PINNED_SCOPE_FILE_MAX_BYTES + 1]).unwrap();
        assert!(load_pinned_scopes(&path).is_empty());
        drop(std::fs::remove_dir_all(
            directory.parent().unwrap_or(Path::new(".")),
        ));
    }

    #[test]
    fn pinned_scope_candidates_map_roots_and_reject_unusable_paths() {
        let source_roots = vec![
            (7, r"W:\downloads\complete".to_owned()),
            (-1, r"Z:\Library\invalid".to_owned()),
            (3, r"Z:\Library\电影\Other\zhcn".to_owned()),
        ];
        let scopes = vec![
            PinnedScope {
                label: "下载".to_owned(),
                root_id: Some(7),
                path_prefix: None,
            },
            PinnedScope {
                label: "电影".to_owned(),
                root_id: Some(3),
                path_prefix: None,
            },
            PinnedScope {
                label: "空白".to_owned(),
                root_id: Some(99),
                path_prefix: None,
            },
            PinnedScope {
                label: "路径".to_owned(),
                root_id: None,
                path_prefix: Some(r"W:\a b".to_owned()),
            },
            PinnedScope {
                label: "控制".to_owned(),
                root_id: None,
                path_prefix: Some("W:\\a\u{0}b".to_owned()),
            },
        ];
        assert_eq!(
            pinned_scope_candidates(&scopes, &source_roots),
            vec![
                ("下载".to_owned(), r"path:W:\downloads\complete".to_owned()),
                (
                    "电影".to_owned(),
                    r"path:Z:\Library\电影\Other\zhcn".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn filter_chips_reject_invalid_tokens_and_values() {
        assert!(parse_filter_chips("").is_empty());
        assert!(parse_filter_chips("keyword ext: tag:").is_empty());
        assert!(parse_filter_chips("keyword unknown:pdf").is_empty());
        assert!(parse_filter_chips("keyword ext:pdf/x").is_empty());
        assert!(parse_filter_chips("keyword after:2026-02-30").is_empty());
        assert!(filter_chip_filters("ext:pdf ext:.txt").len() == 1);
    }

    #[test]
    fn filter_chip_utf16_span_and_removal_preserve_cjk_text() {
        let query = "中文 ext:pdf 尾部";
        let chips = parse_filter_chips(query);
        assert_eq!(chips.len(), 1);
        assert_eq!(filter_chip_utf16_span(query, 0), Some((3, 10)));
        assert_eq!(
            remove_filter_chip_token(query, 0).as_deref(),
            Some("中文 尾部")
        );
    }

    #[test]
    fn filter_chips_are_bounded_to_two_rows() {
        let query: String = (0..9).map(|index| format!(" ext:file{index}")).collect();
        assert_eq!(parse_filter_chips(&query).len(), FILTER_CHIP_MAX);
        assert_eq!(filter_chip_filters(&query).len(), FILTER_CHIP_MAX);
        assert_eq!(
            remove_filter_chip_token(&query, FILTER_CHIP_MAX - 1).as_deref(),
            Some(
                " ext:file0 ext:file1 ext:file2 ext:file3 ext:file4 ext:file5 ext:file6 ext:file8"
            )
        );
    }

    #[test]
    fn filter_chip_layout_matches_chip_count_boundaries() {
        let metrics = Metrics::for_dpi_density(96, UiDensity::Standard);
        assert_eq!(filter_chip_band_height("", 96), 0);
        let one = filter_chip_band_height("ext:pdf", 96);
        let four = filter_chip_band_height(" ext:a ext:b ext:c ext:d", 96);
        let eight = filter_chip_band_height(" ext:a ext:b ext:c ext:d ext:e ext:f ext:g ext:h", 96);
        assert!(one > 0);
        assert_eq!(four, one);
        assert_eq!(
            eight,
            four + scaled(FILTER_CHIP_HEIGHT_DP, 96) + scaled(6, 96)
        );
        let chips = parse_filter_chips("ext:pdf");
        let direct = filter_chip_rects(metrics, 96, "ext:pdf", 0)[0].unwrap_or_default();
        let reused = filter_chip_rects_for_chips(&chips, metrics, 96, 0)[0].unwrap_or_default();
        assert_eq!(direct.left, reused.left);
        assert_eq!(direct.top, reused.top);
        assert_eq!(direct.right, reused.right);
        assert_eq!(direct.bottom, reused.bottom);
    }

    #[test]
    fn filter_chip_ascii_value_property_round_trips_removal() {
        for seed in 0..64_u32 {
            let token = format!("ext:e{seed}");
            let query = format!("中文{seed} {token} 尾部");
            let chips = parse_filter_chips(&query);
            assert_eq!(chips.len(), 1);
            assert_eq!(chips[0].byte_start, query.find(&token).unwrap_or_default());
            assert_eq!(chips[0].byte_end, chips[0].byte_start + token.len());
            assert_eq!(
                filter_chip_utf16_span(&query, 0).map(|(start, end)| end - start),
                Some(i32::try_from(token.chars().map(char::len_utf16).sum::<usize>()).unwrap_or(0))
            );
            let removed = remove_filter_chip_token(&query, 0).unwrap_or_default();
            assert_eq!(parse_filter_chips(&removed).len(), 0);
            assert!(removed.contains(&format!("中文{seed}")));
            assert!(removed.contains("尾部"));
        }
    }

    #[test]
    fn inspector_preview_debounce_is_bounded() {
        assert_eq!(preview_debounce_millis(INSPECTOR_PREVIEW_DEBOUNCE), 100);
        assert_eq!(preview_debounce_millis(Duration::from_millis(0)), 1);
        assert_eq!(
            preview_debounce_millis(Duration::from_secs(u64::from(u32::MAX))),
            u32::MAX
        );
        assert!((80..=120).contains(&preview_debounce_millis(INSPECTOR_PREVIEW_DEBOUNCE)));
    }

    #[test]
    fn shell_success_closes_launcher_only_for_open_and_reveal() {
        assert!(shell_success_hides_launcher(&ShellAction::Open));
        assert!(shell_success_hides_launcher(&ShellAction::Reveal));
        assert!(!shell_success_hides_launcher(&ShellAction::NativeMenu));
        assert!(!shell_success_hides_launcher(&ShellAction::Terminal(
            TerminalPreference::SystemDefault
        )));
        assert!(!shell_success_hides_launcher(&ShellAction::CustomTerminal(
            "pwsh.exe".to_owned()
        )));
    }

    #[test]
    fn shell_action_smoke_names_cover_all_native_actions() {
        assert_eq!(shell_action_smoke_name(&ShellAction::Open), "open");
        assert_eq!(shell_action_smoke_name(&ShellAction::OpenWith), "open_with");
        assert_eq!(
            shell_action_smoke_name(&ShellAction::Properties),
            "properties"
        );
        assert_eq!(shell_action_smoke_name(&ShellAction::Reveal), "reveal");
        assert_eq!(
            shell_action_smoke_name(&ShellAction::NativeMenu),
            "native_menu"
        );
        assert_eq!(
            shell_action_smoke_name(&ShellAction::Terminal(TerminalPreference::SystemDefault)),
            "terminal"
        );
        assert_eq!(
            shell_action_smoke_name(&ShellAction::CustomTerminal("cmd.exe".to_owned())),
            "terminal"
        );
        assert_eq!(
            shell_action_smoke_name(&ShellAction::CopyTo(PathBuf::from(r"D:\archive"))),
            "copy_to"
        );
        assert_eq!(
            shell_action_smoke_name(&ShellAction::MoveTo(PathBuf::from(r"D:\archive"))),
            "move_to"
        );
        assert_eq!(
            shell_action_smoke_name(&ShellAction::MoveToTrash),
            "move_to_trash"
        );
    }

    #[test]
    fn duplicate_badge_requires_duplicates_and_setting() {
        assert!(!duplicate_badge_visible(true, 0));
        assert!(!duplicate_badge_visible(false, 2));
        assert!(duplicate_badge_visible(true, 1));
    }

    #[test]
    fn aux_anchor_magnets_right_and_clamps_to_monitor_work_area() {
        let work = RECT {
            left: 100,
            top: 50,
            right: 2_000,
            bottom: 1_200,
        };
        let main = RECT {
            left: 500,
            top: 100,
            right: 1_200,
            bottom: 400,
        };
        assert_eq!(aux_anchor(main, work, 300, 400, 8), (1_208, 100));
        assert_eq!(
            aux_anchor(
                RECT {
                    left: 1_800,
                    top: 2_000,
                    right: 2_200,
                    bottom: 2_400,
                },
                work,
                300,
                400,
                8,
            ),
            (1_700, 800),
        );
        assert_eq!(
            aux_anchor(
                RECT {
                    left: 0,
                    top: 0,
                    right: 10,
                    bottom: 10,
                },
                work,
                3_000,
                2_000,
                8,
            ),
            (100, 50),
        );
    }

    #[test]
    fn centered_origin_centers_inside_negative_coordinate_work_area() {
        let work = RECT {
            left: -2_000,
            top: -1_000,
            right: -1_000,
            bottom: 0,
        };
        assert_eq!(centered_origin(work, 500, 100), (-1_750, -550));
    }

    #[test]
    fn centered_origin_clamps_when_window_exceeds_work_area() {
        let work = RECT {
            left: 100,
            top: 50,
            right: 500,
            bottom: 300,
        };
        assert_eq!(centered_origin(work, 800, 500), (100, 50));
    }

    #[test]
    fn welcome_error_status_wraps_error_between_onboarding_lines() {
        assert_eq!(
            welcome_error_status("扫描位置无效"),
            "文件名搜索已可用\r\n扫描位置无效\r\n图片和视频理解稍后逐步完善"
        );
    }

    #[test]
    fn monitor_dpi_rejects_invalid_and_uncertain_values() {
        assert_eq!(monitor_dpi(0, 96, false), None);
        assert_eq!(monitor_dpi(0, 96, true), None);
        assert_eq!(monitor_dpi(96, 0, true), None);
        assert_eq!(monitor_dpi(96, 96, false), None);
        assert_eq!(monitor_dpi(96, 120, true), Some(120));
        assert_eq!(monitor_dpi(u32::MAX, 1, true), None);
    }

    #[test]
    fn aux_selection_toggles_one_active_panel() {
        assert_eq!(
            next_aux_kind(None, AuxKind::Filters),
            Some(AuxKind::Filters)
        );
        assert_eq!(
            next_aux_kind(Some(AuxKind::Filters), AuxKind::Filters),
            None
        );
        assert_eq!(
            next_aux_kind(Some(AuxKind::Filters), AuxKind::Sources),
            Some(AuxKind::Sources)
        );
    }

    #[test]
    fn inspector_preview_timer_id_is_distinct() {
        let ids = [
            SEARCH_TIMER,
            ANIMATION_TIMER,
            DUPLICATE_TIMER,
            FULL_SEARCH_TIMER,
            INSPECTOR_PREVIEW_TIMER,
        ];
        for (index, id) in ids.iter().enumerate() {
            assert!(!ids[..index].contains(id));
        }
    }

    #[test]
    fn compact_density_reduces_vertical_metrics() {
        let standard = Metrics::for_dpi_density(96, UiDensity::Standard);
        let compact = Metrics::for_dpi_density(96, UiDensity::Compact);
        assert!(compact.box_height < standard.box_height);
        assert!(compact.row_height < standard.row_height);
        assert!(compact.footer_height < standard.footer_height);
        assert!(compact.status_height < standard.status_height);
    }

    #[test]
    fn duplicate_hover_options_are_indexed_and_bounded() {
        assert_eq!(duplicate_hover_index(0), 0);
        assert_eq!(duplicate_hover_index(500), 1);
        assert_eq!(duplicate_hover_index(1000), 2);
        assert_eq!(duplicate_hover_index(1500), 3);
        assert_eq!(duplicate_hover_index(2000), 4);
        assert_eq!(duplicate_hover_index(1200), 5);
        assert_eq!(duplicate_hover_index(10000), 5);
        assert_eq!(duplicate_hover_index(99999), 2);
    }

    #[test]
    fn index_control_actions_follow_pause_state() {
        assert_eq!(desired_index_action(false), IndexAction::Pause);
        assert_eq!(desired_index_action(true), IndexAction::Resume);
        let text = settings_text(UiLanguage::SimplifiedChinese);
        assert_eq!(index_control_label(false, text), "暂停");
        assert_eq!(index_control_label(true, text), "恢复");
    }

    #[test]
    fn index_mode_controls_cover_all_modes_and_fall_back_to_auto() {
        let english = settings_text(UiLanguage::English);
        let chinese = settings_text(UiLanguage::SimplifiedChinese);
        for (index, mode) in INDEX_MODES.iter().enumerate() {
            assert_eq!(index_mode_index(*mode), index);
            assert_eq!(IndexMode::from_tag(mode.tag()), *mode);
            assert_eq!(
                index_mode_label(*mode, &english),
                ["Adaptive (default)", "Quiet", "Fast indexing"][index]
            );
        }
        assert_eq!(IndexMode::from_tag("unknown"), IndexMode::Auto);
        assert_eq!(index_mode_index(IndexMode::from_tag("unknown")), 0);
        assert_eq!(index_mode_label(IndexMode::Fast, &chinese), "快速索引");
    }

    #[test]
    fn performance_status_exposes_governor_signals_and_queue_bound() {
        let status = IndexStatus {
            index_mode: IndexMode::Fast,
            on_battery: Some(false),
            user_uninterruptible: Some(true),
            heavy_pending: 7,
            ..Default::default()
        };
        let english = settings_text(UiLanguage::English);
        let chinese = settings_text(UiLanguage::SimplifiedChinese);
        assert_eq!(
            performance_status_text(&status, &english),
            "Policy: Fast indexing · Battery: External power · Fullscreen: Fullscreen/presenting · Heavy queue: 7"
        );
        assert_eq!(
            performance_status_text(&status, &chinese),
            "策略：快速索引 · 电池：外接电源 · 全屏：全屏/演示中 · 深处理队列：7"
        );
        let status = IndexStatus {
            index_mode: IndexMode::Auto,
            on_battery: None,
            user_uninterruptible: None,
            heavy_pending: 0,
            ..Default::default()
        };
        assert_eq!(
            performance_status_text(&status, &chinese),
            "策略：自适应（默认） · 电池：未知 · 全屏：未知 · 深处理队列：0"
        );
    }

    #[test]
    fn localized_settings_status_covers_exact_and_dynamic_messages() {
        assert_eq!(
            localized_settings_status("设置保存失败", true),
            "Settings save failed"
        );
        assert_eq!(
            localized_settings_status("设置载入失败：disk", true),
            "Settings load failed: disk"
        );
        assert_eq!(
            localized_settings_status("诊断已导出：C:\\diag", true),
            "Diagnostics exported: C:\\diag"
        );
        assert_eq!(
            localized_settings_status("正在测试终端…", true),
            "Testing terminal…"
        );
        assert_eq!(
            localized_settings_status("终端测试失败：not found", true),
            "Terminal test failed: not found"
        );
        assert_eq!(localized_settings_status("unknown", true), "unknown");
        assert_eq!(
            localized_settings_status("设置保存失败", false),
            "设置保存失败"
        );
    }

    #[test]
    fn privacy_actions_map_to_requests_and_messages() {
        let actions = [
            (PrivacyAction::Notes, Request::ClearNotes),
            (PrivacyAction::Bookmarks, Request::ClearBookmarks),
            (PrivacyAction::PreviewCache, Request::ClearPreviewCache),
        ];
        for (action, request) in actions {
            assert_eq!(action.request(), request);
            assert!(!action.success_message().is_empty());
        }
    }

    #[test]
    fn diagnostics_log_directory_is_beneath_settings_parent() {
        assert_eq!(
            diagnostics_log_dir(Path::new(r"D:\idx\gui-settings.toml")),
            PathBuf::from(r"D:\idx\logs")
        );
        assert_eq!(
            diagnostics_log_dir(Path::new("gui-settings.toml")),
            PathBuf::from("logs")
        );
    }

    #[test]
    fn diagnostics_rows_report_all_model_lanes_and_empty_capabilities() {
        let models = ModelStatus {
            bge: ModelLaneStatus {
                ready: true,
                detail: String::new(),
            },
            ocr: ModelLaneStatus {
                ready: false,
                detail: "未配置".to_owned(),
            },
            ..Default::default()
        };
        let rows = diagnostics_rows(&models, &[], &settings_text(UiLanguage::SimplifiedChinese));
        assert_eq!(rows.len(), 8);
        assert_eq!(
            rows[0],
            "日志：data/logs（daemon/indexd/queryd，各滚动约 2 MiB 上限）"
        );
        assert_eq!(rows[1], "模型 BGE：就绪");
        assert_eq!(rows[2], "模型 OCR：不可用（未配置）");
        assert!(rows[7].contains("后台未报告"));
    }

    #[test]
    fn diagnostics_rows_localize_english_capabilities() {
        let models = ModelStatus {
            bge: ModelLaneStatus {
                ready: true,
                detail: String::new(),
            },
            ..Default::default()
        };
        let rows = diagnostics_rows(
            &models,
            &["search".to_owned()],
            &settings_text(UiLanguage::English),
        );
        assert_eq!(
            rows[0],
            "Logs: data/logs (daemon/indexd/queryd, ~2 MiB rolling cap each)"
        );
        assert_eq!(rows[1], "Model BGE: ready");
        assert!(rows[7].contains("Platform capabilities (1): "));
    }

    #[test]
    fn diagnostics_rows_bound_displayed_capabilities() {
        let mut capabilities = vec!["search".to_owned(); DIAGNOSTICS_MAX_CAPABILITIES + 1];
        capabilities.truncate(DIAGNOSTICS_MAX_CAPABILITIES);
        capabilities[0] = "very-long-capability".repeat(32);
        let rows = diagnostics_rows(
            &ModelStatus::default(),
            &capabilities,
            &settings_text(UiLanguage::SimplifiedChinese),
        );
        assert!(rows[7].contains(&DIAGNOSTICS_MAX_CAPABILITIES.to_string()));
        assert!(rows[7].chars().count() <= DIAGNOSTICS_MAX_TEXT + 32);
        assert!(rows[7].ends_with('…'));
    }

    #[test]
    fn diagnostics_text_is_bounded_and_marked_when_truncated() {
        assert_eq!(bounded_text("abc", 4), "abc");
        let truncated = bounded_text(&"x".repeat(257), 256);
        assert_eq!(truncated.chars().count(), 257);
        assert!(truncated.ends_with('…'));
    }

    #[test]
    fn shell_actions_map_all_logical_slots_and_reject_missing_paths() {
        let missing = native_test_path("missing-shell-actions", "no-such-target");
        for action in [
            ShellAction::Open,
            ShellAction::Reveal,
            ShellAction::NativeMenu,
            ShellAction::Terminal(TerminalPreference::SystemDefault),
        ] {
            assert!(run_shell_action(&action, &missing).is_err());
        }
    }

    #[test]
    fn quick_search_context_menu_has_exactly_authoritative_shell_actions() {
        let items = quick_search_action_menu_items(true);
        assert_eq!(
            items.iter().map(|(_, label)| *label).collect::<Vec<_>>(),
            [
                "打开文件",
                "在文件管理器中显示",
                "系统右键菜单",
                "在此处打开终端"
            ]
        );
    }

    #[test]
    fn quick_search_context_menu_setting_controls_native_action() {
        assert_eq!(
            quick_search_action_menu_items(false)
                .iter()
                .map(|(_, label)| *label)
                .collect::<Vec<_>>(),
            ["打开文件", "在文件管理器中显示", "在此处打开终端"]
        );
    }

    #[test]
    fn terminal_action_uses_selected_preference_and_custom_command() {
        assert_eq!(
            terminal_shell_action(TerminalPreference::WindowsTerminal, "ignored"),
            ShellAction::Terminal(TerminalPreference::WindowsTerminal)
        );
        assert_eq!(
            terminal_shell_action(TerminalPreference::Custom, "wt.exe -p Rust"),
            ShellAction::CustomTerminal("wt.exe -p Rust".to_owned())
        );
    }

    #[test]
    fn settings_terminal_test_follows_selected_preference() {
        assert_eq!(
            settings_terminal_test_action(TerminalPreference::SystemDefault, ""),
            Ok(ShellAction::Terminal(TerminalPreference::SystemDefault))
        );
        assert_eq!(
            settings_terminal_test_action(TerminalPreference::WindowsTerminal, ""),
            Ok(ShellAction::Terminal(TerminalPreference::WindowsTerminal))
        );
        assert_eq!(
            settings_terminal_test_action(TerminalPreference::Custom, "wt.exe -p Rust"),
            Ok(ShellAction::CustomTerminal("wt.exe -p Rust".to_owned()))
        );
        assert!(settings_terminal_test_action(TerminalPreference::Custom, "").is_err());
    }

    #[test]
    fn shell_batch_outcome_counts_success_and_preserves_last_error() {
        let outcome = shell_batch_outcome([
            Ok(()),
            Err("first".to_owned()),
            Ok(()),
            Err("last".to_owned()),
        ]);
        assert_eq!(
            outcome,
            ShellBatchOutcome {
                succeeded: 2,
                failed: 2,
                last_error: Some("last".to_owned())
            }
        );
    }

    #[test]
    fn shell_batch_status_covers_success_partial_and_total_failure() {
        let success = ShellBatchOutcome {
            succeeded: 3,
            failed: 0,
            last_error: None,
        };
        assert_eq!(
            shell_batch_status(&ShellAction::Open, &success),
            "已打开 3 项"
        );
        assert_eq!(
            shell_batch_status(&ShellAction::Reveal, &success),
            "已在文件管理器中定位 3 项"
        );

        let partial = ShellBatchOutcome {
            succeeded: 2,
            failed: 1,
            last_error: Some("路径不存在".to_owned()),
        };
        assert_eq!(
            shell_batch_status(&ShellAction::Open, &partial),
            "2/3 项处理成功：路径不存在"
        );

        let failed = ShellBatchOutcome {
            succeeded: 0,
            failed: 2,
            last_error: Some("路径不存在".to_owned()),
        };
        assert_eq!(
            shell_batch_status(&ShellAction::Terminal(TerminalPreference::Custom), &failed),
            "0/2 项处理成功：路径不存在"
        );
    }

    #[test]
    fn display_shell_action_covers_all_logical_slots() {
        assert_eq!(display_shell_action(&ShellAction::Open), "打开文件");
        assert_eq!(display_shell_action(&ShellAction::OpenWith), "打开方式…");
        assert_eq!(display_shell_action(&ShellAction::Properties), "属性");
        assert_eq!(
            display_shell_action(&ShellAction::Reveal),
            "在文件管理器中显示"
        );
        assert_eq!(
            display_shell_action(&ShellAction::NativeMenu),
            "系统右键菜单"
        );
        assert_eq!(
            display_shell_action(&ShellAction::Terminal(TerminalPreference::SystemDefault)),
            "在此处打开终端"
        );
        assert_eq!(
            display_shell_action(&ShellAction::CustomTerminal("pwsh.exe".to_owned())),
            "打开自定义终端"
        );
        assert_eq!(
            display_shell_action(&ShellAction::CopyTo(PathBuf::from(r"D:\archive"))),
            "复制到…"
        );
        assert_eq!(
            display_shell_action(&ShellAction::MoveTo(PathBuf::from(r"D:\archive"))),
            "移动到…"
        );
        assert_eq!(
            display_shell_action(&ShellAction::MoveToTrash),
            "移到回收站…"
        );
    }

    #[test]
    fn explorer_shell_path_removes_extended_path_prefixes() {
        assert_eq!(
            explorer_shell_path(Path::new(r"\\?\C:\temp\a.txt")),
            Path::new(r"C:\temp\a.txt")
        );
        assert_eq!(
            explorer_shell_path(Path::new(r"\\?\UNC\server\share\a.txt")),
            Path::new(r"\\server\share\a.txt")
        );
        assert_eq!(
            explorer_shell_path(Path::new(r"C:\temp\a.txt")),
            Path::new(r"C:\temp\a.txt")
        );
    }

    #[test]
    fn dpi_scaling_is_rounded_and_bounded() {
        assert_eq!(scaled(100, 96), 100);
        assert_eq!(scaled(100, 144), 150);
        assert_eq!(
            Metrics::for_dpi_density(0, UiDensity::Standard).window_width,
            Metrics::for_dpi_density(96, UiDensity::Standard).window_width
        );
        assert!(
            Metrics::for_dpi_density(192, UiDensity::Standard).window_width
                > Metrics::for_dpi_density(96, UiDensity::Standard).window_width
        );
    }

    #[test]
    fn quick_search_hit_regions_match_layout_at_all_densities() {
        for dpi in [96, 144, 192] {
            let (tx, _rx) = std::sync::mpsc::sync_channel::<WorkerJob>(1);
            let (metadata_tx, _rx) = std::sync::mpsc::sync_channel::<WorkerJob>(1);
            let (preview_tx, _rx) = std::sync::mpsc::sync_channel::<WorkerJob>(1);
            let fonts = Fonts::new(dpi);
            let metrics = Metrics::for_dpi_density(dpi, UiDensity::Standard);
            let mut state = AppState {
                hwnd: std::ptr::null_mut(),
                edit: std::ptr::null_mut(),
                quicklook: std::ptr::null_mut(),
                aux: [std::ptr::null_mut(); 5],
                settings: std::ptr::null_mut(),
                welcome: std::ptr::null_mut(),
                full_search: std::ptr::null_mut(),
                welcome_shown: false,
                onboarding_completed: true,
                active_aux: None,
                metrics,
                dpi,
                fonts,
                palette: LIGHT_PALETTE,
                appearance_mode: AppearanceMode::System,
                ui_density: UiDensity::Standard,
                reduced_motion: false,
                field_brush: std::ptr::null_mut(),
                tx,
                metadata_tx,
                preview_tx,
                state: SearchState::default(),
                extra_filters: Vec::new(),
                time_preset: None,
                selected_root: None,
                source_root_ids: Vec::new(),
                source_roots: Vec::new(),
                index_paused: false,
                search_options: SearchOptions::default(),
                hotkey: HotkeySpec {
                    vk: 49,
                    modifiers: windows_sys::Win32::UI::Input::KeyboardAndMouse::MOD_ALT,
                },
                duplicate_hover_ms: 600,
                duplicate_badge: true,
                native_file_context_menu: true,
                terminal: TerminalPreference::SystemDefault,
                terminal_command: String::new(),
                startup: false,
                language: UiLanguage::System,
                query_behavior: LauncherQueryBehavior::SelectAll,
                default_open: DefaultOpenAction::Open,
                default_scope: DefaultSearchScope::All,
                hover_started: None,
                gui_settings_path: PathBuf::new(),
                full_search_saves_path: PathBuf::new(),
                full_search_sessions_path: PathBuf::new(),
                query_history_path: PathBuf::new(),
                open_history_path: PathBuf::new(),
                query_history_entries: Vec::new(),
                open_history_entries: Vec::new(),
                query_history_enabled: true,
                query_history_retention_days: 30,
                query_history: Vec::new(),
                query_macro_path: PathBuf::new(),
                query_macros: Vec::new(),
                full_search_continue_query: String::new(),
                saved_search_candidates: Vec::new(),
                pinned_scope_candidates: Vec::new(),
                file_buffer: Arc::new(Mutex::new(Vec::new())),
                file_buffer_path: PathBuf::new(),
                height_animation: None,
                smoke_aux_click: None,
                virtual_cursor: None,
                query_suggestions: Vec::new(),
                suggestion_index: 0,
            };
            state.state.hits.push(search_test_hit(1, "layout"));

            let client = RECT {
                left: 0,
                top: 0,
                right: metrics.window_width,
                bottom: desired_height(&state),
            };
            for (index, tab) in tab_rects(metrics, dpi, 0).iter().enumerate() {
                assert!(tab.right > tab.left && tab.bottom > tab.top);
                let point = POINT {
                    x: tab.left + (tab.right - tab.left) / 2,
                    y: tab.top + (tab.bottom - tab.top) / 2,
                };
                assert_eq!(tab_at(&state, client, point), Some(index));
            }

            let tabs = tabs_rect(metrics, dpi, 0);
            let row_point = POINT {
                x: metrics.window_width / 2,
                y: tabs.bottom + metrics.row_height / 2,
            };
            assert_eq!(
                visible_item_at(&state, client, row_point),
                Some(VisibleItem::Row(0))
            );

            for (index, button) in aux_button_rects(&state, client).iter().enumerate() {
                assert!(button.right > button.left && button.bottom > button.top);
                let point = POINT {
                    x: button.left + (button.right - button.left) / 2,
                    y: button.top + (button.bottom - button.top) / 2,
                };
                assert_eq!(footer_button_at(&state, client, point), Some(index));
            }
            unsafe {
                state.fonts.delete();
            }
        }
    }

    #[test]
    fn quick_search_metrics_match_authority_document() {
        let metrics = Metrics::for_dpi_density(96, UiDensity::Standard);
        assert!((720..=760).contains(&metrics.window_width));
        assert!((54..=58).contains(&metrics.box_height));
        assert!((58..=62).contains(&metrics.row_height));
    }

    #[test]
    fn quick_search_fonts_have_consistent_readable_hierarchy() {
        assert!((20..=26).contains(&FONT_TITLE_DP));
        assert!((18..=24).contains(&FONT_INPUT_DP));
        assert!((16..=22).contains(&FONT_BODY_DP));
        assert!((14..=20).contains(&FONT_SMALL_DP));
    }

    #[test]
    fn filters_are_bounded_and_labeled() {
        for filter in FilterKind::ALL {
            assert!(filter.filters().len() <= 16);
        }
        assert_eq!(FilterKind::from_index(5), FilterKind::All);
        assert_eq!(FilterKind::ALL[3], FilterKind::Videos);
    }

    #[test]
    fn long_paths_are_safely_truncated() {
        assert_eq!(middle_ellipsis("abc", 5), "abc");
        let long = "a".repeat(64);
        assert_eq!(middle_ellipsis(&long, 16).chars().count(), 16);
    }

    #[test]
    fn wide_strings_are_nul_terminated() {
        assert!(wide_utf16("ab").ends_with(&[0]));
        assert!(wide(WINDOW_CLASS).ends_with(&[0]));
    }

    #[test]
    fn quick_search_class_name_is_not_truncated() {
        assert!(
            matches!(String::from_utf16(WINDOW_CLASS), Ok(class_name) if class_name.trim_end_matches('\0') == "OmniRepereQuickSearch")
        );
    }

    #[test]
    fn height_animation_is_bounded_and_eased() {
        let now = Instant::now();
        let animation = HeightAnimation {
            from: 100,
            to: 300,
            started: now - Duration::from_millis(60),
        };
        let animated = animated_height(&animation, now);
        assert!(animated > 100 && animated < 300);
        assert_eq!(interpolate_height(100, 300, 0.0), 100);
        assert_eq!(interpolate_height(100, 300, 1.0), 300);
        assert_eq!(ease_out_cubic(0.25), 0.578125);
        assert_eq!(interpolate_height(300, 100, ease_out_cubic(0.25)), 184);
    }

    #[test]
    fn duplicate_expansion_is_bounded_and_safe() {
        let mut hit = search_test_hit(1, "video.mkv");
        assert_eq!(expanded_duplicate_rows(&hit, true), 0);
        assert_eq!(expanded_duplicate_rows(&hit, false), 0);

        hit.duplicates = 9;
        hit.duplicate_sample = vec![
            ps_ipc::GroupSample {
                object_id: 2,
                name: "one.mkv".to_owned(),
                path: r"C:\one.mkv".to_owned(),
            },
            ps_ipc::GroupSample {
                object_id: 3,
                name: "two.mkv".to_owned(),
                path: r"C:\two.mkv".to_owned(),
            },
            ps_ipc::GroupSample {
                object_id: 4,
                name: "three.mkv".to_owned(),
                path: r"C:\three.mkv".to_owned(),
            },
        ];
        assert_eq!(expanded_duplicate_rows(&hit, false), 0);
        assert_eq!(expanded_duplicate_rows(&hit, true), EXPANDED_DUPLICATE_ROWS);
    }

    #[test]
    fn tray_tip_is_nul_terminated_and_bounded() {
        let mut data = NOTIFYICONDATAW::default();
        let long_tip = "长".repeat(200);
        set_tray_tip(&mut data, &long_tip);
        assert_eq!(data.szTip[127], 0);
        let decoded_len = data
            .szTip
            .iter()
            .position(|&value| value == 0)
            .unwrap_or(data.szTip.len());
        assert!(decoded_len <= data.szTip.len());

        set_tray_tip(&mut data, "OmniRepere");
        assert_eq!(
            data.szTip
                .iter()
                .position(|&value| value == 0)
                .unwrap_or_default(),
            "OmniRepere".encode_utf16().count()
        );
    }

    #[test]
    fn tray_menu_matches_authority_order_and_state() {
        let items = tray_menu_items(false, UiLanguage::English);
        let action = |index: usize| match &items[index] {
            TrayMenuItem::Action(id, label) => Some((*id, label.as_str())),
            TrayMenuItem::Separator => None,
        };
        assert_eq!(
            items,
            [
                TrayMenuItem::Action(TRAY_SEARCH, "Search".to_owned()),
                TrayMenuItem::Action(TRAY_FULL_SEARCH, "Open full search".to_owned()),
                TrayMenuItem::Action(TRAY_SETTINGS, "Settings".to_owned()),
                TrayMenuItem::Separator,
                TrayMenuItem::Action(TRAY_INDEX_CONTROL, "Pause".to_owned()),
                TrayMenuItem::Separator,
                TrayMenuItem::Action(TRAY_QUIT, "Quit OmniRepere GUI".to_owned()),
            ]
        );
        assert_eq!(action(3), None);

        let paused_items = tray_menu_items(true, UiLanguage::SimplifiedChinese);
        let labels: Vec<_> = paused_items
            .iter()
            .filter_map(|item| match item {
                TrayMenuItem::Action(_, label) => Some(label.as_str()),
                TrayMenuItem::Separator => None,
            })
            .collect();
        assert_eq!(
            labels,
            [
                "搜索",
                "打开完整搜索",
                "设置",
                "恢复",
                "退出 OmniRepere GUI"
            ]
        );
        assert!(matches!(paused_items[3], TrayMenuItem::Separator));
        assert!(matches!(paused_items[5], TrayMenuItem::Separator));
    }

    #[test]
    fn full_search_query_is_bounded_by_char_count() {
        assert_eq!(bounded_full_search_query(String::new()), "");
        assert_eq!(bounded_full_search_query("查询".to_owned()), "查询");
        let maximum = "a".repeat(FULL_SEARCH_QUERY_MAX_CHARS);
        assert_eq!(
            bounded_full_search_query(maximum.clone()).chars().count(),
            FULL_SEARCH_QUERY_MAX_CHARS
        );
        let over_limit = format!("{maximum}中文");
        assert_eq!(bounded_full_search_query(over_limit), maximum);
    }

    #[test]
    fn saved_searches_round_trip_to_repo_tmp() {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = native_test_path(&format!("saved-search-{run_id}"), "full-search-saves.toml");
        let saved = vec![
            SavedSearch {
                name: "报告".to_owned(),
                query: "name contains report".to_owned(),
                kind_filter: "file".to_owned(),
                time_filter: "week".to_owned(),
                size_filter: "all".to_owned(),
                source_filter: None,
                extension_filter: "pdf,docx".to_owned(),
                relation_filter: "duplicates".to_owned(),
                content_source_filter: FullSearchContentSource::Notes.key().to_owned(),
                custom_start_date: "2026-01-01".to_owned(),
                custom_end_date: "2026-01-31".to_owned(),
                sort: FullSearchSort::Modified,
            },
            SavedSearch {
                name: "全部".to_owned(),
                query: "机器人".to_owned(),
                kind_filter: "all".to_owned(),
                time_filter: "all".to_owned(),
                size_filter: "all".to_owned(),
                source_filter: Some(42),
                extension_filter: String::new(),
                relation_filter: "all".to_owned(),
                content_source_filter: FullSearchContentSource::Asr.key().to_owned(),
                custom_start_date: "2026-02-01".to_owned(),
                custom_end_date: "2026-02-28".to_owned(),
                sort: FullSearchSort::Size,
            },
        ];
        save_saved_searches(&path, &saved).unwrap();
        assert_eq!(load_saved_searches(&path), saved);
    }

    #[test]
    fn saved_searches_parse_rejects_invalid_and_enforces_bounds() {
        assert!(parse_saved_searches("").is_empty());
        assert!(parse_saved_searches("saved_searches = 2").is_empty());
        let maximum = "长".repeat(FULL_SEARCH_SAVED_NAME_MAX_CHARS + 1);
        let raw = format!(
            "[[saved_searches]]\nname = \"{maximum}\"\nquery = \"report\"\n\n[[saved_searches]]\nname = \"空\"\nquery = \"\"\n\n[[saved_searches]]\nname = \"全部\"\nquery = \"查询\"\nkind_filter = \"bad\"\ntime_filter = \"bad\"\nsort = \"bad\"\n"
        );
        let saved = parse_saved_searches(&raw);
        assert_eq!(saved.len(), 2);
        assert_eq!(
            saved[0].name.chars().count(),
            FULL_SEARCH_SAVED_NAME_MAX_CHARS
        );
        assert_eq!(saved[1].kind_filter, "all");
        assert_eq!(saved[1].time_filter, "all");
        assert_eq!(saved[1].size_filter, "all");
        assert_eq!(saved[1].sort, FullSearchSort::Relevance);
    }

    #[test]
    fn saved_searches_are_capped_at_sixteen() {
        let raw = (0..FULL_SEARCH_SAVED_MAX + 1)
            .map(|index| {
                format!("[[saved_searches]]\nname = \"搜索{index}\"\nquery = \"查询{index}\"\n")
            })
            .collect::<String>();
        let saved = parse_saved_searches(&raw);
        assert_eq!(saved.len(), FULL_SEARCH_SAVED_MAX);
        assert_eq!(saved[0].name, "搜索0");
        assert_eq!(saved[FULL_SEARCH_SAVED_MAX - 1].name, "搜索15");
    }

    #[test]
    fn oversized_saved_search_files_are_rejected() {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = native_test_path(
            &format!("saved-search-oversized-{run_id}"),
            "full-search-saves.toml",
        );
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(
            &path,
            "saved_searches = []\n".repeat(FULL_SEARCH_SAVED_FILE_MAX_BYTES as usize + 1),
        )
        .unwrap();
        assert!(load_saved_searches(&path).is_empty());
    }

    #[test]
    fn saving_over_sixteen_saved_searches_is_rejected() {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = native_test_path(
            &format!("saved-search-over-{run_id}"),
            "full-search-saves.toml",
        );
        let saved = (0..FULL_SEARCH_SAVED_MAX + 1)
            .map(|index| SavedSearch {
                name: format!("搜索{index}"),
                query: format!("查询{index}"),
                kind_filter: "all".to_owned(),
                time_filter: "all".to_owned(),
                size_filter: "all".to_owned(),
                source_filter: None,
                extension_filter: String::new(),
                relation_filter: "all".to_owned(),
                content_source_filter: "all".to_owned(),
                custom_start_date: "2026-01-01".to_owned(),
                custom_end_date: "2026-01-31".to_owned(),
                sort: FullSearchSort::Relevance,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            save_saved_searches(&path, &saved),
            Err("保存搜索数量超过上限")
        );
    }

    #[test]
    fn query_history_round_trip_to_repo_tmp() {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = native_test_path(&format!("query-history-{run_id}"), "query-history.toml");
        let now = current_time_ms();
        let entries = vec![
            QueryHistoryEntry {
                query: "中文 查询".to_owned(),
                created_at_ms: now,
            },
            QueryHistoryEntry {
                query: "ext:pdf".to_owned(),
                created_at_ms: now,
            },
        ];
        save_query_history(&path, &entries).unwrap();
        assert_eq!(load_query_history(&path, 30), entries);
    }

    #[test]
    fn open_history_round_trip_to_repo_tmp() {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = native_test_path(&format!("open-history-{run_id}"), "open-history.toml");
        let now = current_time_ms();
        let entries = vec![
            OpenHistoryEntry {
                path: "D:\\资料\\中文.mp4".to_owned(),
                opened_at_ms: now,
                open_count: 3,
            },
            OpenHistoryEntry {
                path: "D:\\资料\\report.pdf".to_owned(),
                opened_at_ms: now,
                open_count: 1,
            },
        ];
        save_open_history(&path, &entries).unwrap();
        assert_eq!(load_open_history(&path, 30), entries);
    }

    #[test]
    fn open_history_parse_rejects_invalid_and_enforces_bounds() {
        assert!(parse_open_history("").is_empty());
        assert!(parse_open_history("entries = 2").is_empty());
        let raw = "[[entries]]\npath = \"\"\nopened_at_ms = 1\n\n[[entries]]\npath = \"D:/a.mp4\"\nopened_at_ms = 0\n\n[[entries]]\npath = \"D:/b.mp4\"\nopened_at_ms = 2\nopen_count = 0\n\n[[entries]]\npath = \"D:/b.mp4\"\nopened_at_ms = 3\nopen_count = 2\n";
        let entries = parse_open_history(raw);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].path, "D:/b.mp4");
        assert_eq!(entries[1].opened_at_ms, 3);
        assert_eq!(entries[1].open_count, 3);
    }

    #[test]
    fn open_history_record_deduplicates_counts_and_caps() {
        let mut entries = Vec::new();
        assert!(record_open_history_entry(&mut entries, "D:\\a.mp4"));
        assert!(record_open_history_entry(&mut entries, "D:\\b.mp4"));
        assert!(record_open_history_entry(&mut entries, "D:\\a.mp4"));
        assert!(!record_open_history_entry(&mut entries, ""));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries.last().unwrap().path, "D:\\a.mp4");
        assert_eq!(entries.last().unwrap().open_count, 2);
        for index in 0..OPEN_HISTORY_MAX + 2 {
            record_open_history_entry(&mut entries, &format!("D:\\{index}.mp4"));
        }
        assert_eq!(entries.len(), OPEN_HISTORY_MAX);
        assert_eq!(
            entries.last().unwrap().path,
            format!("D:\\{}.mp4", OPEN_HISTORY_MAX + 1)
        );
    }

    #[test]
    fn open_history_prunes_expired_entries() {
        let entries = vec![
            OpenHistoryEntry {
                path: "D:\\old.mp4".to_owned(),
                opened_at_ms: 100,
                open_count: 1,
            },
            OpenHistoryEntry {
                path: "D:\\new.mp4".to_owned(),
                opened_at_ms: 1000,
                open_count: 1,
            },
        ];
        let pruned = prune_open_history(entries, 1000, 899);
        assert_eq!(pruned.len(), 1);
        assert_eq!(pruned[0].path, "D:\\new.mp4");
    }

    #[test]
    fn query_history_parse_rejects_invalid_and_enforces_bounds() {
        assert!(parse_query_history("").is_empty());
        assert!(parse_query_history("queries = 2").is_empty());
        let long = "长".repeat(QUERY_HISTORY_ENTRY_MAX_CHARS + 1);
        let raw = format!(
            "queries = [\n{{ query = \"{long}\", created_at_ms = 1 }},\n{{ query = \"\", created_at_ms = 2 }},\n{{ query = \"有效\", created_at_ms = 3 }},\n{{ query = \"有效\", created_at_ms = 4 }},\n{{ query = \"保留\", created_at_ms = 5 }},\n]\n"
        );
        let entries = parse_query_history(&raw);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].query, "有效");
        assert_eq!(entries[0].created_at_ms, 3);
        assert_eq!(entries[1].query, "保留");
    }

    #[test]
    fn query_history_prunes_expired_entries() {
        let retention_ms = query_history_retention_ms(30);
        let now: u64 = retention_ms + 1_000_000;
        let entries = vec![
            QueryHistoryEntry {
                query: "expired".to_owned(),
                created_at_ms: 0,
            },
            QueryHistoryEntry {
                query: "old".to_owned(),
                created_at_ms: now.saturating_sub(retention_ms + 1),
            },
            QueryHistoryEntry {
                query: "current".to_owned(),
                created_at_ms: now.saturating_sub(retention_ms),
            },
        ];
        let pruned = prune_query_history(entries, now, retention_ms);
        assert_eq!(pruned.len(), 1);
        assert_eq!(pruned[0].query, "current");
    }

    #[test]
    fn query_history_entry_is_deduplicated_blank_rejected_and_bounded() {
        let mut entries = Vec::new();
        assert!(!record_query_history_entry(&mut entries, "  "));
        assert!(entries.is_empty());
        let long = "长".repeat(QUERY_HISTORY_ENTRY_MAX_CHARS + 1);
        assert!(!record_query_history_entry(&mut entries, &long));

        assert!(record_query_history_entry(&mut entries, "查询"));
        assert!(record_query_history_entry(&mut entries, "查询"));
        assert_eq!(
            entries,
            vec![QueryHistoryEntry {
                query: "查询".to_owned(),
                created_at_ms: entries[0].created_at_ms,
            }]
        );

        for index in 0..QUERY_HISTORY_MAX + 2 {
            assert!(record_query_history_entry(
                &mut entries,
                &format!("query-{index}")
            ));
        }
        assert_eq!(entries.len(), QUERY_HISTORY_MAX);
        assert_eq!(entries[0].query, "query-2");
        assert_eq!(entries[QUERY_HISTORY_MAX - 1].query, "query-129");
    }

    #[test]
    fn saving_over_query_history_limit_is_rejected() {
        let entries = (0..QUERY_HISTORY_MAX + 1)
            .map(|index| QueryHistoryEntry {
                query: format!("query-{index}"),
                created_at_ms: 1,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            save_query_history(
                &native_test_path("query-history-never", "query-history.toml"),
                &entries
            ),
            Err("搜索历史数量超过上限")
        );
    }

    #[test]
    fn full_search_selection_stays_within_result_bounds() {
        assert_eq!(full_search_selected_index(0, 0, 0), 0);
        assert_eq!(full_search_selected_index(0, 1, 1), 0);
        assert_eq!(full_search_selected_index(0, -1, 1), 0);
        assert_eq!(full_search_selected_index(0, 5, 3), 2);
        assert_eq!(full_search_selected_index(2, -5, 3), 0);
        assert_eq!(full_search_selected_index(0, -1, 3), 0);
        assert_eq!(full_search_selected_index(2, 1, 3), 2);
    }

    #[test]
    fn full_search_kind_filter_accepts_only_supported_values() {
        assert_eq!(full_search_kind_filter(0), None);
        assert_eq!(full_search_kind_filter(1), Some("file"));
        assert_eq!(full_search_kind_filter(5), Some("schedule"));
        assert_eq!(full_search_kind_filter(6), None);
        assert_eq!(full_search_kind_filter(usize::MAX), None);
    }

    #[test]
    fn full_search_session_tab_labels_are_bounded_and_fallback() {
        assert_eq!(full_search_tab_label("  ", 0), "会话 1");
        assert_eq!(full_search_tab_label("报告", 7), "报告");
        let long = "长".repeat(FULL_SEARCH_TAB_LABEL_MAX_CHARS + 1);
        assert_eq!(
            full_search_tab_label(&long, 0).chars().count(),
            FULL_SEARCH_TAB_LABEL_MAX_CHARS
        );
    }

    #[test]
    fn full_search_session_indices_round_trip() {
        for (index, filter) in FULL_SEARCH_KIND_VALUES.iter().enumerate() {
            assert_eq!(full_search_kind_filter_index(*filter), index);
        }
        assert_eq!(full_search_kind_filter_index(Some("unsupported")), 0);
        for (index, sort) in [
            FullSearchSort::Relevance,
            FullSearchSort::Modified,
            FullSearchSort::Created,
            FullSearchSort::Name,
            FullSearchSort::Size,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(full_search_sort_index(sort), index);
        }
    }

    #[test]
    fn empty_full_search_session_has_bounded_state() {
        let session = empty_full_search_session();
        assert!(session.query.is_empty());
        assert!(session.hits.is_empty());
        assert!(session.evidence.is_empty());
        assert!(session.created_meta.is_empty());
        assert_eq!(session.selected, 0);
        assert_eq!(session.selected_object_id, None);
        assert_eq!(session.kind_filter, None);
        assert_eq!(session.time_filter, FullSearchTimeRange::All);
        assert_eq!(session.size_filter, FullSearchSizeRange::All);
        assert_eq!(session.sort, FullSearchSort::Relevance);
        assert!(!session.pinned);
    }

    #[test]
    fn pinned_full_search_sessions_round_trip_and_drop_unpinned() {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = native_test_path(
            &format!("pinned-sessions-{run_id}"),
            "full-search-sessions.toml",
        );
        let mut first = empty_full_search_session();
        first.query = "第一个".to_owned();
        first.pinned = true;
        first.selected_object_id = Some(u64::MAX);
        first.path_prefix_filter = Some("D:/文档".to_owned());
        let second = empty_full_search_session();
        assert_eq!(
            save_pinned_full_search_sessions(&path, &[first.clone(), second]),
            Ok(())
        );
        assert_eq!(load_pinned_full_search_sessions(&path), vec![first]);
    }

    #[test]
    fn pinned_full_search_sessions_parse_is_bounded_and_safe() {
        let raw = (0..FULL_SEARCH_MAX_SESSIONS + 1)
            .map(|index| {
                format!(
                    "[[sessions]]\nquery = \"查询{index}\"\nselected_object_id = \"{}\"\n",
                    u64::MAX
                )
            })
            .collect::<String>();
        let sessions = parse_pinned_full_search_sessions(&raw);
        assert_eq!(sessions.len(), FULL_SEARCH_MAX_SESSIONS);
        assert!(sessions.iter().all(|session| session.pinned));
        assert_eq!(sessions[0].selected_object_id, Some(u64::MAX));
        assert!(parse_pinned_full_search_sessions("[[sessions]]\nquery = \" \"\n").is_empty());
        assert!(parse_pinned_full_search_sessions("sessions = 8").is_empty());
    }

    #[test]
    fn full_search_path_prefix_is_bounded_and_rejects_invalid_values() {
        assert_eq!(
            full_search_bounded_path_prefix("D:/文档"),
            Some("D:/文档".to_owned())
        );
        assert_eq!(full_search_bounded_path_prefix(""), None);
        assert_eq!(full_search_bounded_path_prefix("   "), None);
        assert_eq!(full_search_bounded_path_prefix("bad\0path"), None);
        assert_eq!(
            full_search_bounded_path_prefix(&"D".repeat(MAX_PATH_LEN + 1)),
            None
        );
        assert_eq!(
            full_search_bounded_path_prefix(&"D".repeat(MAX_PATH_LEN)),
            Some("D".repeat(MAX_PATH_LEN))
        );
    }

    #[test]
    fn action_panel_navigation_maps_scope_and_duplicates() {
        let hit = search_test_hit(1, "alpha.txt");
        assert_eq!(
            action_panel_navigation(ActionPanelAction::SearchFolder, &hit),
            Some(FullSearchNavigation::Folder("C:\\".to_owned()))
        );
        assert_eq!(
            action_panel_navigation(ActionPanelAction::Duplicates, &hit),
            Some(FullSearchNavigation::Duplicates)
        );
        assert!(action_panel_navigation(ActionPanelAction::Open, &hit).is_none());
        let non_file = SearchHit {
            kind: "note".to_owned(),
            ..hit
        };
        assert!(action_panel_navigation(ActionPanelAction::SearchFolder, &non_file).is_none());
    }

    #[test]
    fn full_search_selected_object_index_restores_or_falls_back() {
        let hits = vec![
            SearchHit {
                object_id: 10,
                score: 0.0,
                kind: "file".to_owned(),
                name: "first".to_owned(),
                path: String::new(),
                duplicates: 0,
                group_token: None,
                duplicate_sample: Vec::new(),
                evidence: None,
                indexed_size: None,
                indexed_mtime_ms: None,
            },
            SearchHit {
                object_id: u64::MAX,
                score: 0.0,
                kind: "file".to_owned(),
                name: "last".to_owned(),
                path: String::new(),
                duplicates: 0,
                group_token: None,
                duplicate_sample: Vec::new(),
                evidence: None,
                indexed_size: None,
                indexed_mtime_ms: None,
            },
        ];
        assert_eq!(full_search_selected_object_index(&hits, None), 0);
        assert_eq!(full_search_selected_object_index(&hits, Some(10)), 0);
        assert_eq!(full_search_selected_object_index(&hits, Some(u64::MAX)), 1);
        assert_eq!(full_search_selected_object_index(&hits, Some(99)), 0);
        assert_eq!(full_search_selected_object_index(&[], Some(99)), 0);
    }

    #[test]
    fn full_search_size_ranges_round_trip_and_fall_back() {
        for (index, filter) in FullSearchSizeRange::ALL.into_iter().enumerate() {
            assert_eq!(full_search_size_range(index), filter);
            assert_eq!(full_search_size_index(filter), index);
            assert_eq!(FullSearchSizeRange::parse(filter.key()), Some(filter));
        }
        assert_eq!(full_search_size_range(5), FullSearchSizeRange::All);
        assert_eq!(full_search_size_range(usize::MAX), FullSearchSizeRange::All);
        assert_eq!(FullSearchSizeRange::parse("bad"), None);
        assert_eq!(full_search_size_index(FullSearchSizeRange::All), 0);
    }

    #[test]
    fn full_search_time_ranges_round_trip_and_fall_back() {
        for (index, filter) in FullSearchTimeRange::ALL.into_iter().enumerate() {
            assert_eq!(full_search_time_range(index), filter);
            assert_eq!(full_search_time_index(filter), index);
            assert_eq!(FullSearchTimeRange::parse(filter.key()), Some(filter));
        }
        assert_eq!(full_search_time_range(5), FullSearchTimeRange::Custom);
        assert_eq!(full_search_time_range(6), FullSearchTimeRange::All);
        assert_eq!(full_search_time_range(usize::MAX), FullSearchTimeRange::All);
        assert_eq!(FullSearchTimeRange::parse("bad"), None);
        assert_eq!(full_search_time_index(FullSearchTimeRange::All), 0);
    }

    #[test]
    fn civil_dates_convert_to_epoch_days_across_boundaries() {
        let epoch = CivilDate {
            year: 1970,
            month: 1,
            day: 1,
        };
        assert_eq!(civil_date_to_epoch_days(epoch), Some(0));
        assert_eq!(epoch_days_to_civil_date(0), Some(epoch));
        let leap_day = CivilDate {
            year: 2024,
            month: 2,
            day: 29,
        };
        assert!(civil_date_to_epoch_days(leap_day).is_some());
        let invalid_leap_day = CivilDate {
            year: 2023,
            month: 2,
            day: 29,
        };
        assert_eq!(civil_date_to_epoch_days(invalid_leap_day), None);
        let monday = CivilDate {
            year: 2026,
            month: 10,
            day: 5,
        };
        assert_eq!(epoch_days_to_civil_date(20_731), Some(monday));
        assert_eq!(civil_date_to_epoch_days(monday), Some(20_731));
    }

    #[test]
    fn system_time_conversion_rejects_invalid_fields() {
        let mut time = SYSTEMTIME {
            wYear: 1_970,
            wMonth: 1,
            wDayOfWeek: 4,
            wDay: 1,
            wHour: 0,
            wMinute: 0,
            wSecond: 0,
            wMilliseconds: 123,
        };
        assert_eq!(system_time_to_epoch_millis(&time), Some(123));
        time.wDayOfWeek = 7;
        assert_eq!(system_time_to_epoch_millis(&time), None);
        time.wDayOfWeek = 4;
        time.wDay = 0;
        assert_eq!(system_time_to_epoch_millis(&time), None);
        time.wDay = 1;
        time.wHour = 24;
        assert_eq!(system_time_to_epoch_millis(&time), None);
        time.wHour = 0;
        time.wMinute = 60;
        assert_eq!(system_time_to_epoch_millis(&time), None);
        time.wMinute = 0;
        time.wSecond = 60;
        assert_eq!(system_time_to_epoch_millis(&time), None);
        time.wSecond = 0;
        time.wMilliseconds = 1_000;
        assert_eq!(system_time_to_epoch_millis(&time), None);
    }

    fn test_date() -> CivilDate {
        CivilDate {
            year: 2026,
            month: 10,
            day: 5,
        }
    }

    #[test]
    fn full_search_time_bounds_are_ordered() {
        assert_eq!(
            full_search_time_bounds(FullSearchTimeRange::All, test_date(), test_date()),
            Some((0, 0))
        );
        for filter in [
            FullSearchTimeRange::Today,
            FullSearchTimeRange::ThisWeek,
            FullSearchTimeRange::ThisMonth,
            FullSearchTimeRange::ThisYear,
        ] {
            let (start, end) = full_search_time_bounds(filter, test_date(), test_date()).unwrap();
            assert!(start <= end);
        }
    }

    #[test]
    fn filter_panel_time_items_map_to_exclusive_presets() {
        for item in 0..5 {
            assert_eq!(filter_panel_time_preset(item), None);
        }
        assert_eq!(
            filter_panel_time_preset(6),
            Some(FullSearchTimeRange::Today)
        );
        assert_eq!(
            filter_panel_time_preset(7),
            Some(FullSearchTimeRange::ThisWeek)
        );
        assert_eq!(
            filter_panel_time_preset(8),
            Some(FullSearchTimeRange::ThisMonth)
        );
        assert_eq!(
            filter_panel_time_preset(9),
            Some(FullSearchTimeRange::ThisYear)
        );
        assert_eq!(filter_panel_time_preset(10), None);
        assert_eq!(
            next_filter_time_preset(None, FullSearchTimeRange::Today),
            Some(FullSearchTimeRange::Today)
        );
        assert_eq!(
            next_filter_time_preset(Some(FullSearchTimeRange::Today), FullSearchTimeRange::Today),
            None
        );
        assert_eq!(
            next_filter_time_preset(
                Some(FullSearchTimeRange::Today),
                FullSearchTimeRange::ThisWeek
            ),
            Some(FullSearchTimeRange::ThisWeek)
        );
    }

    #[test]
    fn time_range_bounds_uses_monday_month_and_year_starts() {
        let today = CivilDate {
            year: 2026,
            month: 10,
            day: 7,
        };
        let now_ms = 1_791_417_600_000;
        assert_eq!(
            time_range_bounds(FullSearchTimeRange::Custom, today, now_ms),
            None
        );
        assert_eq!(
            time_range_bounds(FullSearchTimeRange::Today, today, now_ms),
            Some((civil_date_at_midnight(today).expect("today epoch"), now_ms))
        );
        assert_eq!(
            time_range_bounds(FullSearchTimeRange::ThisWeek, today, now_ms),
            Some((
                civil_date_at_midnight(CivilDate {
                    year: 2026,
                    month: 10,
                    day: 5,
                })
                .expect("week epoch"),
                now_ms
            ))
        );
        assert_eq!(
            time_range_bounds(FullSearchTimeRange::ThisMonth, today, now_ms),
            Some((
                civil_date_at_midnight(CivilDate {
                    year: 2026,
                    month: 10,
                    day: 1,
                })
                .expect("month epoch"),
                now_ms
            ))
        );
        assert_eq!(
            time_range_bounds(FullSearchTimeRange::ThisYear, today, now_ms),
            Some((
                civil_date_at_midnight(CivilDate {
                    year: 2026,
                    month: 1,
                    day: 1,
                })
                .expect("year epoch"),
                now_ms
            ))
        );
    }

    #[test]
    fn filter_panel_rows_mark_active_relations_and_time() {
        let rows = filter_panel_rows(
            &[SearchFilter::HasNotes, SearchFilter::HasOcr],
            Some(FullSearchTimeRange::ThisWeek),
        );
        assert_eq!(rows.len(), 10);
        assert_eq!(rows[0], "重复文件");
        assert_eq!(rows[1], "✓ 有笔记");
        assert_eq!(rows[3], "✓ 有 OCR");
        assert_eq!(rows[6], "今天");
        assert_eq!(rows[7], "✓ 本周");
        assert_eq!(rows[8], "本月");
        assert_eq!(rows[9], "今年");
    }

    #[test]
    fn full_search_filters_use_backend_metadata_bounds() {
        assert_eq!(
            full_search_filters(
                None,
                FullSearchTimeRange::All,
                FullSearchSizeRange::All,
                None,
                &[],
                FullSearchRelationFilter::All,
                FullSearchContentSource::All,
                test_date(),
                test_date(),
            ),
            Some(Vec::new())
        );
        assert_eq!(
            full_search_filters(
                Some("file"),
                FullSearchTimeRange::All,
                FullSearchSizeRange::All,
                None,
                &[],
                FullSearchRelationFilter::All,
                FullSearchContentSource::All,
                test_date(),
                test_date(),
            ),
            Some(vec![SearchFilter::Kind("file".to_owned())])
        );
        let filters = full_search_filters(
            Some("file"),
            FullSearchTimeRange::Today,
            FullSearchSizeRange::All,
            None,
            &[],
            FullSearchRelationFilter::All,
            FullSearchContentSource::All,
            test_date(),
            test_date(),
        )
        .unwrap();
        assert_eq!(filters.len(), 3);
        assert_eq!(filters[0], SearchFilter::Kind("file".to_owned()));
        assert!(matches!(filters[1], SearchFilter::MTimeStart(_)));
        assert!(matches!(filters[2], SearchFilter::MTimeEnd(_)));
    }

    #[test]
    fn custom_time_range_parses_dates_and_emits_bounded_filters() {
        let (start, end) = full_search_time_bounds(
            FullSearchTimeRange::Custom,
            test_date(),
            CivilDate {
                year: 2026,
                month: 10,
                day: 6,
            },
        )
        .unwrap();
        assert_eq!(start, 1_791_158_400_000);
        assert_eq!(end, 1_791_331_199_999);
        let filters = full_search_filters(
            None,
            FullSearchTimeRange::Custom,
            FullSearchSizeRange::All,
            None,
            &[],
            FullSearchRelationFilter::All,
            FullSearchContentSource::All,
            test_date(),
            CivilDate {
                year: 2026,
                month: 10,
                day: 6,
            },
        )
        .unwrap();
        assert_eq!(
            filters,
            vec![SearchFilter::MTimeStart(start), SearchFilter::MTimeEnd(end),]
        );
        assert_eq!(
            full_search_time_bounds(
                FullSearchTimeRange::Custom,
                CivilDate {
                    year: 2026,
                    month: 10,
                    day: 6,
                },
                test_date(),
            ),
            None
        );
    }

    #[test]
    fn civil_date_text_parsing_covers_format_and_invalid_inputs() {
        assert_eq!(parse_civil_date("2026-10-05"), Some(test_date()));
        assert_eq!(
            parse_civil_date("2026-01-01"),
            Some(CivilDate {
                year: 2026,
                month: 1,
                day: 1,
            })
        );
        assert_eq!(parse_civil_date("2026-2-1"), None);
        assert_eq!(parse_civil_date("2026-02-30"), None);
        assert_eq!(parse_civil_date("10000-01-01"), None);
        assert_eq!(format_civil_date(test_date()), "2026-10-05");
    }

    #[test]
    fn full_search_size_bounds_are_bounded_and_generate_filters() {
        const MIB: u64 = 1_048_576;
        assert_eq!(
            full_search_size_bounds(FullSearchSizeRange::All),
            Some((None, None))
        );
        assert_eq!(
            full_search_size_bounds(FullSearchSizeRange::Under1MiB),
            Some((None, Some(MIB - 1)))
        );
        assert_eq!(
            full_search_size_bounds(FullSearchSizeRange::OneTo100MiB),
            Some((Some(MIB), Some(MIB * 100 - 1)))
        );
        assert_eq!(
            full_search_size_bounds(FullSearchSizeRange::HundredMiBToOneGiB),
            Some((Some(MIB * 100), Some(MIB * 1_024 - 1)))
        );
        assert_eq!(
            full_search_size_bounds(FullSearchSizeRange::Over1GiB),
            Some((Some(MIB * 1_024), None))
        );
        let filters = full_search_filters(
            None,
            FullSearchTimeRange::All,
            FullSearchSizeRange::OneTo100MiB,
            None,
            &[],
            FullSearchRelationFilter::All,
            FullSearchContentSource::All,
            test_date(),
            test_date(),
        )
        .unwrap();
        assert_eq!(
            filters,
            vec![
                SearchFilter::SizeMin(MIB),
                SearchFilter::SizeMax(MIB * 100 - 1)
            ]
        );
    }

    #[test]
    fn full_search_source_selection_round_trips_with_fallback() {
        let roots = vec![
            (i64::MIN, "negative".to_owned()),
            (42, "library".to_owned()),
        ];
        assert_eq!(full_search_source_label(42, "library"), "#42 · library");
        assert_eq!(
            full_search_source_label(42, &"路径".repeat(FULL_SEARCH_SOURCE_LABEL_MAX_CHARS))
                .chars()
                .count(),
            FULL_SEARCH_SOURCE_LABEL_MAX_CHARS
        );
        assert_eq!(full_search_source_index(&roots, None), 0);
        assert_eq!(full_search_source_index(&roots, Some(42)), 2);
        assert_eq!(full_search_source_index(&roots, Some(43)), 0);
        assert_eq!(full_search_source_filter(0, &roots), None);
        assert_eq!(full_search_source_filter(2, &roots), Some(42));
        assert_eq!(full_search_source_filter(3, &roots), None);
        assert_eq!(full_search_source_filter(usize::MAX, &roots), None);
    }

    #[test]
    fn full_search_extension_filters_are_bounded_and_normalized() {
        assert!(full_search_extension_filters("").is_empty());
        assert!(full_search_extension_filters(",, ;\r\n").is_empty());
        assert_eq!(
            full_search_extension_filters(".PDF, docx;;md md"),
            vec![
                SearchFilter::Extension("pdf".to_owned()),
                SearchFilter::Extension("docx".to_owned()),
                SearchFilter::Extension("md".to_owned())
            ]
        );
        let many = (0..FULL_SEARCH_EXTENSION_MAX + 4)
            .map(|index| format!("ext{index}"))
            .collect::<Vec<_>>()
            .join(",");
        let filters = full_search_extension_filters(&many);
        assert_eq!(filters.len(), FULL_SEARCH_EXTENSION_MAX);
        assert_eq!(filters[0], SearchFilter::Extension("ext0".to_owned()));
        assert_eq!(filters[7], SearchFilter::Extension("ext7".to_owned()));
        let long = "a".repeat(FULL_SEARCH_EXTENSION_VALUE_MAX_CHARS + 4);
        assert_eq!(
            full_search_extension_filters(&long),
            vec![SearchFilter::Extension(
                "a".repeat(FULL_SEARCH_EXTENSION_VALUE_MAX_CHARS)
            )]
        );
        assert_eq!(full_search_extension_key(".PDF, bad!!,docx"), "pdf,docx");
    }

    #[test]
    fn full_search_filters_emit_extensions() {
        let filters = full_search_filters(
            None,
            FullSearchTimeRange::All,
            FullSearchSizeRange::All,
            None,
            &full_search_extension_filters("pdf, docx"),
            FullSearchRelationFilter::All,
            FullSearchContentSource::All,
            test_date(),
            test_date(),
        )
        .unwrap();
        assert_eq!(
            filters,
            vec![
                SearchFilter::Extension("pdf".to_owned()),
                SearchFilter::Extension("docx".to_owned())
            ]
        );
    }

    #[test]
    fn full_search_filters_emit_root_id() {
        let filters = full_search_filters(
            Some("video"),
            FullSearchTimeRange::All,
            FullSearchSizeRange::All,
            Some(42),
            &[],
            FullSearchRelationFilter::All,
            FullSearchContentSource::All,
            test_date(),
            test_date(),
        )
        .unwrap();
        assert_eq!(
            filters,
            vec![
                SearchFilter::Kind("video".to_owned()),
                SearchFilter::RootId(42)
            ]
        );
    }

    #[test]
    fn full_search_relation_selection_round_trips_and_is_bounded() {
        assert_eq!(full_search_relation_range(0), FullSearchRelationFilter::All);
        assert_eq!(
            full_search_relation_range(1),
            FullSearchRelationFilter::Duplicates
        );
        assert_eq!(
            full_search_relation_range(2),
            FullSearchRelationFilter::Notes
        );
        assert_eq!(
            full_search_relation_range(3),
            FullSearchRelationFilter::Collections
        );
        assert_eq!(full_search_relation_range(4), FullSearchRelationFilter::All);
        assert_eq!(
            full_search_relation_range(usize::MAX),
            FullSearchRelationFilter::All
        );
        for (index, filter) in FullSearchRelationFilter::ALL.into_iter().enumerate() {
            assert_eq!(full_search_relation_index(filter), index);
            if index > 0 {
                assert_eq!(FullSearchRelationFilter::parse(filter.key()), Some(filter));
            }
        }
        assert_eq!(FullSearchRelationFilter::parse("invalid"), None);
    }

    #[test]
    fn full_search_filters_emit_relations() {
        let cases = [
            (
                FullSearchRelationFilter::Duplicates,
                SearchFilter::HasDuplicates,
            ),
            (FullSearchRelationFilter::Notes, SearchFilter::HasNotes),
            (
                FullSearchRelationFilter::Collections,
                SearchFilter::InAnyCollection,
            ),
        ];
        for (relation, expected) in cases {
            let filters = full_search_filters(
                Some("file"),
                FullSearchTimeRange::All,
                FullSearchSizeRange::All,
                None,
                &[],
                relation,
                FullSearchContentSource::All,
                test_date(),
                test_date(),
            )
            .unwrap();
            assert_eq!(
                filters,
                vec![SearchFilter::Kind("file".to_owned()), expected]
            );
        }
    }

    #[test]
    fn full_search_content_source_selection_round_trips_and_is_bounded() {
        assert_eq!(full_search_content_source(0), FullSearchContentSource::All);
        assert_eq!(full_search_content_source(1), FullSearchContentSource::Ocr);
        assert_eq!(full_search_content_source(2), FullSearchContentSource::Asr);
        assert_eq!(
            full_search_content_source(3),
            FullSearchContentSource::ImageSemantic
        );
        assert_eq!(
            full_search_content_source(4),
            FullSearchContentSource::Notes
        );
        assert_eq!(full_search_content_source(5), FullSearchContentSource::All);
        assert_eq!(
            full_search_content_source(usize::MAX),
            FullSearchContentSource::All
        );
        for (index, source) in FullSearchContentSource::ALL.into_iter().enumerate() {
            assert_eq!(full_search_content_source_index(source), index);
            if index > 0 {
                assert_eq!(FullSearchContentSource::parse(source.key()), Some(source));
            }
        }
        assert_eq!(FullSearchContentSource::parse("invalid"), None);
    }

    #[test]
    fn full_search_filters_emit_content_sources() {
        let cases = [
            (FullSearchContentSource::Ocr, SearchFilter::HasOcr),
            (FullSearchContentSource::Asr, SearchFilter::HasAsr),
            (
                FullSearchContentSource::ImageSemantic,
                SearchFilter::HasImageSemantic,
            ),
            (FullSearchContentSource::Notes, SearchFilter::HasNotes),
        ];
        for (source, expected) in cases {
            let filters = full_search_filters(
                Some("file"),
                FullSearchTimeRange::All,
                FullSearchSizeRange::All,
                None,
                &[],
                FullSearchRelationFilter::All,
                source,
                test_date(),
                test_date(),
            )
            .unwrap();
            assert_eq!(
                filters,
                vec![SearchFilter::Kind("file".to_owned()), expected]
            );
        }
    }

    #[test]
    fn full_search_sort_index_falls_back_to_relevance() {
        assert_eq!(full_search_sort(0), FullSearchSort::Relevance);
        assert_eq!(full_search_sort(1), FullSearchSort::Modified);
        assert_eq!(full_search_sort(2), FullSearchSort::Created);
        assert_eq!(full_search_sort(3), FullSearchSort::Name);
        assert_eq!(full_search_sort(4), FullSearchSort::Size);
        assert_eq!(full_search_sort(5), FullSearchSort::Relevance);
        assert_eq!(full_search_sort(usize::MAX), FullSearchSort::Relevance);
        for (index, sort) in FullSearchSort::ALL.into_iter().enumerate() {
            assert_eq!(FullSearchSort::parse(sort.key()), Some(sort));
            assert_eq!(full_search_sort_index(sort), index);
        }
        assert_eq!(FullSearchSort::parse("invalid"), None);
    }

    #[test]
    fn full_search_view_parses_and_persists() {
        for (index, view) in FullSearchView::ALL.into_iter().enumerate() {
            assert_eq!(FullSearchView::parse(view.key()), Some(view));
            assert_eq!(full_search_view_index(view), index);
            assert_eq!(full_search_view(index), view);
        }
        assert_eq!(full_search_view(usize::MAX), FullSearchView::List);
        let mut session = empty_full_search_session();
        session.view = FullSearchView::Details;
        session.pinned = true;
        let persisted = persisted_full_search_session_from_session(&session)
            .expect("pinned session should persist");
        assert_eq!(persisted.view, FullSearchView::Details);
        session.view = FullSearchView::Gallery;
        let persisted = persisted_full_search_session_from_session(&session)
            .expect("pinned gallery session should persist");
        assert_eq!(persisted.view, FullSearchView::Gallery);
        assert_eq!(FullSearchView::parse("invalid"), None);
        assert_eq!(empty_full_search_session().view, FullSearchView::List);
    }

    #[test]
    fn full_search_timeline_rows_group_empty_one_and_many_results() {
        assert!(full_search_timeline_rows(&[]).is_empty());
        let day = CivilDate {
            year: 2026,
            month: 10,
            day: 8,
        };
        assert_eq!(
            full_search_timeline_rows(&[Some(day)]),
            vec![
                FullSearchTimelineRow::Header { date: Some(day) },
                FullSearchTimelineRow::Result(0),
            ]
        );
        let dates = [
            Some(day),
            Some(day),
            None,
            None,
            Some(CivilDate {
                year: 2026,
                month: 10,
                day: 9,
            }),
        ];
        let rows = full_search_timeline_rows(&dates);
        assert_eq!(rows.len(), 8);
        assert_eq!(rows[0], FullSearchTimelineRow::Header { date: Some(day) });
        assert_eq!(rows[1], FullSearchTimelineRow::Result(0));
        assert_eq!(rows[2], FullSearchTimelineRow::Result(1));
        assert_eq!(rows[3], FullSearchTimelineRow::Header { date: None });
        assert_eq!(rows[5], FullSearchTimelineRow::Result(3));
        assert_eq!(rows[7], FullSearchTimelineRow::Result(4));
    }

    #[test]
    fn full_search_timeline_selection_maps_headers_and_results() {
        let day = CivilDate {
            year: 2026,
            month: 10,
            day: 8,
        };
        let rows = [
            FullSearchTimelineRow::Header { date: Some(day) },
            FullSearchTimelineRow::Result(0),
            FullSearchTimelineRow::Header { date: None },
            FullSearchTimelineRow::Result(1),
        ];
        assert_eq!(full_search_timeline_selected_result(&rows, -1), None);
        assert_eq!(full_search_timeline_selected_result(&rows, 0), None);
        assert_eq!(full_search_timeline_selected_result(&rows, 1), Some(0));
        assert_eq!(full_search_timeline_selected_result(&rows, 3), Some(1));
        assert_eq!(full_search_timeline_selected_result(&rows, 4), None);
        assert_eq!(full_search_timeline_result_row(&rows, 0), Some(1));
        assert_eq!(full_search_timeline_result_row(&rows, 1), Some(3));
        assert_eq!(full_search_timeline_result_row(&rows, 2), None);
        assert_eq!(full_search_timeline_header_label(Some(day)), "2026-10-08");
        assert_eq!(full_search_timeline_header_label(None), "未知时间");
    }

    #[test]
    fn full_search_timeline_timestamp_uses_sort_basis_and_bounds() {
        let mut hit = search_test_hit(1, "a.txt");
        hit.indexed_mtime_ms = Some(1_999);
        assert_eq!(
            full_search_timeline_timestamp_ms(0, &hit, &[Some(999)], FullSearchSort::Created),
            Some(999)
        );
        assert_eq!(
            full_search_timeline_timestamp_ms(0, &hit, &[None], FullSearchSort::Created),
            None
        );
        assert_eq!(
            full_search_timeline_timestamp_ms(0, &hit, &[Some(999)], FullSearchSort::Modified),
            Some(1_999)
        );
        assert_eq!(
            full_search_timeline_timestamp_ms(0, &hit, &[Some(u64::MAX)], FullSearchSort::Created),
            None
        );
        assert_eq!(
            full_search_timeline_timestamp_ms(1, &hit, &[Some(999)], FullSearchSort::Created),
            None
        );
    }

    #[test]
    fn full_search_details_cells_are_bounded_and_typed() {
        let hit = SearchHit {
            name: "a".repeat(FULL_SEARCH_DETAIL_TEXT_MAX_CHARS + 1),
            kind: "video".to_owned(),
            path: "w:/downloads/movie.mkv".to_owned(),
            indexed_size: Some(0),
            duplicates: 3,
            ..Default::default()
        };
        assert_eq!(
            full_search_details_cell(&hit, 0).chars().count(),
            FULL_SEARCH_DETAIL_TEXT_MAX_CHARS
        );
        assert_eq!(full_search_details_cell(&hit, 1), "VID");
        assert_eq!(full_search_details_cell(&hit, 2), hit.path);
        assert_eq!(full_search_details_cell(&hit, 3), "-");
        assert_eq!(full_search_details_cell(&hit, 4), "0 B");
        assert_eq!(full_search_details_cell(&hit, 5), "3");
        assert_eq!(full_search_details_cell(&hit, 6), String::new());
    }

    #[test]
    fn full_search_size_text_has_boundaries() {
        assert_eq!(full_search_size_text(None), "-");
        assert_eq!(full_search_size_text(Some(0)), "0 B");
        assert_eq!(full_search_size_text(Some(1)), "1 B");
        assert_eq!(full_search_size_text(Some(999)), "999 B");
        assert_eq!(full_search_size_text(Some(1000)), "1000 B");
        assert_eq!(full_search_size_text(Some(1024)), "1.00 KB");
        assert_eq!(full_search_size_text(Some(1024 * 1024)), "1.00 MB");
        assert_eq!(
            full_search_size_text(Some(u64::MAX)),
            format!("{:.2} PB", u64::MAX as f64 / 1024f64.powi(5))
        );
    }

    #[test]
    fn full_search_modified_text_handles_missing_and_overflow() {
        assert_eq!(full_search_modified_text(None), "-");
        assert!(full_search_modified_text(Some(0)).starts_with("1970-01-01"));
        assert_eq!(full_search_modified_text(Some(u64::MAX)), "-");
    }

    #[test]
    fn copy_utf16_to_display_buffer_is_null_terminated_and_safe() {
        let mut buffer = vec![0x1234_u16; 4];
        unsafe { copy_utf16_to_display_buffer(buffer.as_mut_ptr(), 0, "abc") };
        assert_eq!(buffer, vec![0x1234_u16; 4]);
        unsafe { copy_utf16_to_display_buffer(buffer.as_mut_ptr(), 3, "abcd") };
        assert_eq!(buffer[..3], [0x61, 0x62, 0]);
        unsafe { copy_utf16_to_display_buffer(buffer.as_mut_ptr(), 4, "abc") };
        assert_eq!(buffer, [0x61, 0x62, 0x63, 0]);
        unsafe { copy_utf16_to_display_buffer(std::ptr::null_mut(), 4, "abc") };
    }

    #[test]
    fn full_search_sort_keeps_evidence_and_relevance_order_aligned() {
        let mut hits = vec![
            SearchHit {
                name: "b".to_owned(),
                score: 2.0,
                indexed_mtime_ms: Some(100),
                indexed_size: Some(20),
                ..SearchHit::default()
            },
            SearchHit {
                name: "a".to_owned(),
                score: 1.0,
                indexed_mtime_ms: Some(300),
                indexed_size: Some(30),
                ..SearchHit::default()
            },
            SearchHit {
                name: "c".to_owned(),
                score: 3.0,
                indexed_mtime_ms: None,
                indexed_size: None,
                ..SearchHit::default()
            },
        ];
        let mut evidence: Vec<Option<MatchEvidence>> = vec![None, None, None];
        let mut created_meta: Vec<Option<u64>> = vec![Some(100), Some(300), None];
        let mut relevance_order = vec![0, 1, 2];
        sort_full_search_results(
            &mut hits,
            &mut evidence,
            &mut created_meta,
            &mut relevance_order,
            FullSearchSort::Modified,
        );
        assert_eq!(
            [
                hits[0].name.as_str(),
                hits[1].name.as_str(),
                hits[2].name.as_str()
            ],
            ["a", "b", "c"]
        );
        assert_eq!(created_meta, [Some(300), Some(100), None]);
        sort_full_search_results(
            &mut hits,
            &mut evidence,
            &mut created_meta,
            &mut relevance_order,
            FullSearchSort::Size,
        );
        assert_eq!(
            [
                hits[0].name.as_str(),
                hits[1].name.as_str(),
                hits[2].name.as_str()
            ],
            ["a", "b", "c"]
        );
        sort_full_search_results(
            &mut hits,
            &mut evidence,
            &mut created_meta,
            &mut relevance_order,
            FullSearchSort::Name,
        );
        assert_eq!(
            [
                hits[0].name.as_str(),
                hits[1].name.as_str(),
                hits[2].name.as_str()
            ],
            ["a", "b", "c"]
        );
        sort_full_search_results(
            &mut hits,
            &mut evidence,
            &mut created_meta,
            &mut relevance_order,
            FullSearchSort::Relevance,
        );
        assert_eq!(
            [
                hits[0].name.as_str(),
                hits[1].name.as_str(),
                hits[2].name.as_str()
            ],
            ["c", "b", "a"]
        );
        assert_eq!(relevance_order, [2, 0, 1]);
    }

    #[test]
    fn full_search_created_sort_handles_missing_and_out_of_bounds_metadata() {
        let mut hits = vec![
            SearchHit {
                name: "old".to_owned(),
                score: 2.0,
                ..SearchHit::default()
            },
            SearchHit {
                name: "new".to_owned(),
                score: 1.0,
                ..SearchHit::default()
            },
            SearchHit {
                name: "missing".to_owned(),
                score: 3.0,
                ..SearchHit::default()
            },
        ];
        let mut evidence: Vec<Option<MatchEvidence>> = vec![None, None, None];
        let mut created_meta: Vec<Option<u64>> = vec![Some(100)];
        let mut relevance_order = vec![0, 1, 2];
        sort_full_search_results(
            &mut hits,
            &mut evidence,
            &mut created_meta,
            &mut relevance_order,
            FullSearchSort::Created,
        );
        assert_eq!(
            [
                hits[0].name.as_str(),
                hits[1].name.as_str(),
                hits[2].name.as_str()
            ],
            ["old", "new", "missing"]
        );
        assert_eq!(created_meta, [Some(100), None, None]);
        assert_eq!(relevance_order, [0, 1, 2]);
    }

    #[test]
    fn system_time_epoch_ms_is_bounded_and_safe() {
        assert_eq!(system_time_epoch_ms(UNIX_EPOCH), Some(0));
        assert_eq!(
            system_time_epoch_ms(UNIX_EPOCH + Duration::from_millis(1_234)),
            Some(1_234)
        );
        assert_eq!(
            UNIX_EPOCH
                .checked_sub(Duration::from_millis(1))
                .and_then(system_time_epoch_ms),
            None
        );
    }

    #[test]
    fn full_search_status_reports_empty_paged_and_terminal_results() {
        assert_eq!(full_search_status_text(0, true), "没有匹配结果");
        assert_eq!(
            full_search_status_text(TOP_K, false),
            format!("已加载前 {TOP_K} 条结果，还有更多结果")
        );
        assert_eq!(full_search_status_text(1, true), "共 1 条结果");
    }

    #[test]
    fn full_search_results_align_evidence_and_enforce_top_k() {
        let hits = (0..TOP_K + 1)
            .map(|index| search_test_hit(index as u64, &format!("hit-{index}")))
            .collect::<Vec<_>>();
        let mut evidence: Vec<_> = hits
            .iter()
            .map(|_| Some(MatchEvidence::default()))
            .collect();
        evidence.push(Some(MatchEvidence::default()));
        evidence[1] = None;
        let (hits, evidence) = bounded_full_search_results(hits, evidence);
        assert_eq!(hits.len(), TOP_K);
        assert_eq!(evidence.len(), TOP_K);
        assert!(evidence[1].is_none());
    }

    #[test]
    fn full_search_result_label_is_bounded_and_includes_evidence_path() {
        let hit = search_test_hit(1, "video.mkv");
        let evidence = MatchEvidence {
            kind: "body".to_owned(),
            snippet: "机器人动画片".to_owned(),
            ..MatchEvidence::default()
        };
        let label = full_search_row_label(&hit, Some(&evidence));
        assert!(label.contains("video.mkv"));
        assert!(label.contains("机器人动画片"));
        assert!(label.contains(r"C:\video.mkv"));

        let long_hit = SearchHit {
            name: "长".repeat(FULL_SEARCH_ROW_TEXT_MAX_CHARS + 1),
            ..search_test_hit(2, "unused")
        };
        assert_eq!(
            full_search_row_label(&long_hit, None).chars().count(),
            FULL_SEARCH_ROW_TEXT_MAX_CHARS
        );
    }

    #[test]
    fn streaming_batches_preserve_selected_result_identity() {
        let old_hits = vec![
            search_test_hit(1, "alpha"),
            search_test_hit(2, "beta"),
            search_test_hit(3, "gamma"),
        ];
        let new_hits = vec![
            search_test_hit(9, "zeta"),
            search_test_hit(2, "beta"),
            search_test_hit(1, "alpha"),
        ];
        assert_eq!(preserve_selection(&old_hits, 2, 0, &new_hits), (0, 0));
        assert_eq!(preserve_selection(&old_hits, 1, 0, &new_hits), (1, 0));
    }

    #[test]
    fn selection_scroll_stays_bounded_when_results_shrink() {
        let old_hits = vec![
            search_test_hit(1, "alpha"),
            search_test_hit(2, "beta"),
            search_test_hit(3, "gamma"),
        ];
        let new_hits = vec![search_test_hit(3, "gamma")];
        assert_eq!(preserve_selection(&old_hits, 2, 2, &new_hits), (0, 0));
    }

    #[test]
    fn scan_paths_are_validated_with_bounded_absolute_values() {
        assert!(validate_scan_path(" C:\\library\\media ").is_ok());
        assert!(validate_scan_path("").is_err());
        assert!(validate_scan_path("library/media").is_err());
        assert!(validate_scan_path("C:\\bad\0path").is_err());
        assert!(validate_scan_path(&format!("C:\\{}", "a".repeat(40_000))).is_err());
    }

    #[test]
    fn exclude_rules_are_validated_and_deduplicated() {
        assert!(validate_exclude_rule(" .git ").is_ok());
        assert!(validate_exclude_rule("").is_err());
        assert!(validate_exclude_rule("bad\0rule").is_err());
        assert!(validate_exclude_rule(&"a".repeat(40_000)).is_err());
    }

    #[test]
    fn settings_root_labels_include_status_and_offline_state() {
        let root = RootInfo {
            id: 7,
            path: r"W:\media".to_owned(),
            label: "media".to_owned(),
            enabled: true,
        };
        let mut status = IndexStatus::default();
        status.roots.push(ps_ipc::RootStatus {
            id: 7,
            path: root.path.clone(),
            enabled: true,
            needs_reconcile: false,
            indexed_files: 12,
            watcher_alive: false,
            permission_denied_skipped: 0,
            hash_reuses: 0,
            hash_computes: 0,
            offline: true,
            offline_since_ms: 42,
        });
        let label = settings_root_label(
            &root,
            &status,
            &settings_text(UiLanguage::SimplifiedChinese),
        );
        assert!(label.contains(r"W:\media"));
        assert!(label.contains("12 个文件"));
        assert!(label.contains("监视中断"));
        assert!(label.contains("离线"));
    }

    #[test]
    fn settings_root_labels_localize_english_and_acl_state() {
        let root = RootInfo {
            id: 9,
            path: r"W:\media".to_owned(),
            label: "media".to_owned(),
            enabled: false,
        };
        let mut status = IndexStatus::default();
        status.roots.push(ps_ipc::RootStatus {
            id: 9,
            path: root.path.clone(),
            enabled: false,
            needs_reconcile: false,
            indexed_files: 3,
            watcher_alive: true,
            permission_denied_skipped: 2,
            hash_reuses: 0,
            hash_computes: 0,
            offline: false,
            offline_since_ms: 0,
        });
        let label = settings_root_label(&root, &status, &settings_text(UiLanguage::English));
        assert!(label.contains(r"W:\media"));
        assert!(label.contains("3 files"));
        assert!(label.contains("watching"));
        assert!(label.contains("ACL skipped 2"));
    }

    fn search_test_hit(object_id: u64, name: &str) -> SearchHit {
        SearchHit {
            object_id,
            score: 0.0,
            kind: "file".to_owned(),
            name: name.to_owned(),
            path: format!(r"C:\{name}"),
            duplicates: 0,
            group_token: None,
            duplicate_sample: Vec::new(),
            evidence: None,
            indexed_size: None,
            indexed_mtime_ms: None,
        }
    }

    #[test]
    fn context_lens_rows_exclude_center_and_label_kinds() {
        let center = search_test_hit(7, "center.txt");
        let neighbor = search_test_hit(8, "neighbor.txt");
        let duplicate = search_test_hit(9, "copy.txt");
        let similar = inspector_context_rows(
            ContextLensKind::Similar,
            &center.path,
            &[center.clone(), neighbor.clone(), duplicate],
        );
        assert_eq!(
            similar,
            vec![
                format!("相似内容 · {} · {}", neighbor.name, neighbor.path),
                "相似内容 · copy.txt · C:\\copy.txt".to_owned(),
            ]
        );

        let neighbor = search_test_hit(8, "neighbor.txt");
        let time = inspector_context_rows(
            ContextLensKind::TimeNeighbors,
            &center.path,
            std::slice::from_ref(&neighbor),
        );
        assert_eq!(
            time,
            vec![format!("同时间 · {} · {}", neighbor.name, neighbor.path)]
        );

        assert_eq!(
            inspector_context_rows(ContextLensKind::Similar, &center.path, &[]),
            vec!["相似内容 · 暂无结果".to_owned()]
        );
    }

    #[test]
    fn context_lens_rows_merge_deduplicate_and_stay_bounded() {
        let existing = (0..INSPECTOR_ROW_MAX - 2)
            .map(|index| format!("existing-{index}"))
            .collect::<Vec<_>>();
        let incoming = (INSPECTOR_ROW_MAX - 2..INSPECTOR_ROW_MAX + 3)
            .map(|index| format!("incoming-{index}"))
            .collect::<Vec<_>>();
        let merged = merge_inspector_context_rows(&existing, &incoming);
        assert_eq!(merged.len(), INSPECTOR_ROW_MAX);
        assert_eq!(
            merged[INSPECTOR_ROW_MAX - 3],
            format!("existing-{}", INSPECTOR_ROW_MAX - 3)
        );
        assert_eq!(merged[INSPECTOR_ROW_MAX - 2], "incoming-126".to_owned());
        assert_eq!(merged[INSPECTOR_ROW_MAX - 1], "incoming-127".to_owned());

        assert_eq!(
            merge_inspector_context_rows(&["same".to_owned()], &["same".to_owned()]),
            vec!["same".to_owned()]
        );
    }

    #[test]
    fn context_lens_identity_requires_generation_object_and_path() {
        let hit = search_test_hit(7, "center.txt");
        assert!(context_identity_matches(3, 3, 7, Some(&hit), &hit.path));
        assert!(!context_identity_matches(3, 4, 7, Some(&hit), &hit.path));
        assert!(!context_identity_matches(3, 3, 0, Some(&hit), &hit.path));
        assert!(!context_identity_matches(3, 3, 8, Some(&hit), &hit.path));
        assert!(!context_identity_matches(
            3,
            3,
            7,
            Some(&hit),
            "C:\\other.txt"
        ));
        assert!(!context_identity_matches(3, 3, 7, None, &hit.path));
    }

    #[test]
    fn context_lens_related_tab_keeps_base_rows_and_bounds_output() {
        let hit = search_test_hit(7, "center.txt");
        let base = vec!["副本 · old.txt · C:\\old.txt".to_owned()];
        let context = vec!["同时间 · near.txt · C:\\near.txt".to_owned()];
        let rows = inspector_related_tab_rows(&hit, &base, &context);
        assert_eq!(
            rows,
            vec![
                "副本 · old.txt · C:\\old.txt".to_owned(),
                "上下文 · center.txt 所在位置".to_owned(),
                "同时间 · near.txt · C:\\near.txt".to_owned(),
            ]
        );

        let oversized = (0..INSPECTOR_ROW_MAX + 4)
            .map(|index| format!("row-{index}"))
            .collect::<Vec<_>>();
        assert_eq!(
            inspector_related_tab_rows(&hit, &oversized, &context).len(),
            INSPECTOR_ROW_MAX
        );
        assert_eq!(
            inspector_related_tab_rows(&hit, &[], &[]),
            vec!["暂无相关内容".to_owned()]
        );
    }
    #[test]
    fn action_panel_actions_are_bounded_and_require_evidence_for_copy_match() {
        let mut hit = search_test_hit(1, "alpha.txt");
        assert_eq!(
            available_action_panel_actions(Some(&hit), None, Some(2)),
            vec![
                ActionPanelAction::QuickLook,
                ActionPanelAction::Open,
                ActionPanelAction::OpenWith,
                ActionPanelAction::Reveal,
                ActionPanelAction::NativeMenu,
                ActionPanelAction::Terminal,
                ActionPanelAction::CopyPath,
                ActionPanelAction::CopyName,
                ActionPanelAction::CopyToFolder,
                ActionPanelAction::MoveToFolder,
                ActionPanelAction::Favorite,
                ActionPanelAction::AddToCollection,
                ActionPanelAction::AddTag,
                ActionPanelAction::SearchFolder,
                ActionPanelAction::MoveToTrash,
                ActionPanelAction::FindSimilar,
                ActionPanelAction::TimeNeighbors,
                ActionPanelAction::Inspector,
                ActionPanelAction::Properties,
            ]
        );
        assert!(available_action_panel_actions(None, None, Some(2)).is_empty());
        let evidence = MatchEvidence {
            snippet: "alpha".to_owned(),
            ..MatchEvidence::default()
        };
        hit.duplicates = 1;
        let all_actions = available_action_panel_actions(Some(&hit), Some(&evidence), Some(2));
        assert_eq!(all_actions.len(), 21);
        assert!(all_actions.len() < ACTION_PANEL_MAX_ACTIONS);
    }

    #[test]
    fn file_transfer_confirmation_includes_physical_paths() {
        let message =
            file_transfer_confirmation_message(r"C:\media\clip.mkv", Path::new(r"D:\archive"))
                .expect("valid confirmation message");
        assert!(message.contains(r"C:\media\clip.mkv"));
        assert!(message.contains(r"D:\archive"));
        assert!(file_transfer_confirmation_message("", Path::new(r"D:\archive")).is_none());
        assert!(file_transfer_confirmation_message(r"C:\media\clip.mkv", Path::new(""),).is_none());
    }

    #[test]
    fn action_panel_metadata_actions_request_inspector_notes() {
        assert!(action_panel_requests_inspector_notes(
            ActionPanelAction::Favorite
        ));
        assert!(action_panel_requests_inspector_notes(
            ActionPanelAction::AddToCollection
        ));
        assert!(action_panel_requests_inspector_notes(
            ActionPanelAction::AddTag
        ));
        assert!(!action_panel_requests_inspector_notes(
            ActionPanelAction::Inspector
        ));
        assert!(!action_panel_requests_inspector_notes(
            ActionPanelAction::Properties
        ));
    }

    #[test]
    fn action_panel_type_actions_follow_authority_contract() {
        let mut image = search_test_hit(1, "poster.jpg");
        image.kind = "image".to_owned();
        let actions = available_action_panel_actions(Some(&image), None, Some(2));
        assert!(actions.contains(&ActionPanelAction::FindVisuallySimilar));
        assert!(!actions.contains(&ActionPanelAction::FindSimilar));

        let mut video = search_test_hit(2, "movie.mkv");
        video.kind = "video".to_owned();
        let actions = available_action_panel_actions(Some(&video), None, Some(2));
        assert!(actions.contains(&ActionPanelAction::FindSimilar));
        assert!(actions.contains(&ActionPanelAction::PlayFromHit));
        assert_eq!(
            action_panel_shell_action(ActionPanelAction::PlayFromHit),
            Some(ShellAction::Open)
        );

        let mut audio = search_test_hit(3, "song.mp3");
        audio.kind = "audio".to_owned();
        assert!(
            available_action_panel_actions(Some(&audio), None, Some(2))
                .contains(&ActionPanelAction::PlayFromHit)
        );

        let mut bookmark = search_test_hit(4, "reference");
        bookmark.kind = "bookmark".to_owned();
        let actions = available_action_panel_actions(Some(&bookmark), None, Some(2));
        assert!(actions.contains(&ActionPanelAction::OpenUrl));
        assert!(actions.contains(&ActionPanelAction::CopyUrl));
        assert_eq!(
            action_panel_shell_action(ActionPanelAction::OpenUrl),
            Some(ShellAction::Open)
        );
        assert_eq!(
            action_panel_clipboard_text(ActionPanelAction::CopyUrl, &bookmark, None),
            Some(bookmark.path.clone())
        );
    }

    #[test]
    fn move_to_trash_requires_physical_path_confirmation() {
        assert_eq!(move_to_trash_confirmation_message(""), None);
        assert_eq!(
            move_to_trash_confirmation_message(r"W:\videos\movie.mkv"),
            Some("确定要将以下物理路径移到回收站？\n\nW:\\videos\\movie.mkv".to_owned())
        );
        let mut file = search_test_hit(5, "movie.mkv");
        let actions = available_action_panel_actions(Some(&file), None, None);
        assert!(actions.contains(&ActionPanelAction::MoveToTrash));
        assert_eq!(
            action_panel_shell_action(ActionPanelAction::MoveToTrash),
            Some(ShellAction::MoveToTrash)
        );

        file.kind = "bookmark".to_owned();
        assert!(
            !available_action_panel_actions(Some(&file), None, None)
                .contains(&ActionPanelAction::MoveToTrash)
        );
    }

    #[test]
    fn full_search_similar_root_respects_filter_then_path_prefix() {
        let hit = search_test_hit(7, "alpha.txt");
        assert_eq!(hit.path, r"C:\alpha.txt");
        assert_eq!(
            full_search_similar_root_id(
                &[(3, r"C:\docs".to_owned()), (8, r"C:\alpha".to_owned())],
                Some(8),
                Some(&hit),
            ),
            Some(8),
        );
        assert_eq!(
            full_search_similar_root_id(
                &[(3, r"C:\docs".to_owned()), (8, r"C:\alpha".to_owned())],
                Some(9),
                Some(&hit),
            ),
            None,
        );
        assert_eq!(
            full_search_similar_root_id(
                &[(3, r"c:\docs".to_owned()), (8, r"C:\alpha".to_owned())],
                None,
                Some(&hit),
            ),
            None,
        );
        assert_eq!(
            full_search_similar_root_id(&[(8, r"C:\".to_owned())], None, Some(&hit),),
            Some(8),
        );
        assert_eq!(
            full_search_similar_root_id(
                &[
                    (3, r"C:\alpha".to_owned()),
                    (9, r"C:\alpha\beta".to_owned()),
                ],
                None,
                Some(&SearchHit {
                    path: r"C:\alpha\beta\file.txt".to_owned(),
                    ..search_test_hit(7, "file.txt")
                }),
            ),
            Some(9),
        );
        assert!(full_search_path_starts_with_root(
            r"C:\alpha\beta.txt",
            r"c:\alpha\"
        ));
        assert!(!full_search_path_starts_with_root(
            r"C:\alpha.txt",
            r"C:\alpha\"
        ));
        assert!(!full_search_path_starts_with_root(r"", r"C:\"));
        assert!(!full_search_path_starts_with_root(r"C:\", ""));
        assert!(full_search_path_starts_with_root(
            r"C:\alpha\beta\file.txt",
            r"C:\alpha\..\alpha"
        ));
        assert!(full_search_path_starts_with_root(
            r"C:\alpha/beta/file.txt",
            r"C:\alpha\beta"
        ));
        assert!(full_search_path_starts_with_root(
            r"C:\alpha\beta.txt",
            r"C:\alpha\."
        ));
        assert!(!full_search_path_starts_with_root(
            r"C:\alpha\beta\file.txt",
            r"C:\alpha\beta2"
        ));
        assert!(full_search_path_starts_with_root(
            r"C:\alpha",
            r"C:\alpha\.."
        ));
        assert!(!full_search_path_starts_with_root(
            r"C:\alpha",
            r"C:\..\alpha"
        ));
    }

    #[test]
    fn full_search_similar_request_uses_media_aware_backend() {
        assert_eq!(
            full_search_similar_request(3, 7, r"C:\photo.JPG"),
            Request::PhotoSimilar {
                root_id: 3,
                object_id: 7,
                top_k: TOP_K,
            },
        );
        assert_eq!(
            full_search_similar_request(3, 7, r"C:\movie.MKV"),
            Request::VideoSimilar {
                root_id: 3,
                object_id: 7,
                top_k: TOP_K,
            },
        );
        assert_eq!(
            full_search_similar_request(3, 7, r"C:\report.txt"),
            Request::SimilarTo {
                root_id: 3,
                object_id: 7,
                top_k: TOP_K,
            },
        );
    }

    #[test]
    fn action_panel_filter_supports_chinese_and_case_insensitive_text() {
        assert!(action_panel_filter_matches("打开", ""));
        assert!(action_panel_filter_matches("打开", "打"));
        assert!(action_panel_filter_matches("Copy Path", "copy"));
        assert!(!action_panel_filter_matches("打开", "关闭"));
    }

    #[test]
    fn action_panel_inputs_and_clipboard_are_bounded() {
        let max_filter = "f".repeat(ACTION_PANEL_FILTER_MAX_CHARS);
        let oversized_filter = format!("{max_filter}x");
        assert_eq!(bounded_action_panel_filter(oversized_filter), max_filter);
        let max_clipboard = "c".repeat(ACTION_PANEL_CLIPBOARD_MAX_CHARS);
        assert_eq!(
            bounded_action_panel_clipboard(format!("{max_clipboard}x")),
            max_clipboard
        );
        assert_eq!(
            action_panel_clipboard_bytes(&max_clipboard),
            Some(ACTION_PANEL_CLIPBOARD_MAX_CHARS.checked_mul(2).unwrap() + 2)
        );
    }

    #[test]
    fn file_buffer_toggles_unique_items_and_enforces_bound() {
        let mut buffer = Vec::new();
        let first = search_test_hit(1, "alpha.txt");
        let duplicate_identity = search_test_hit(1, "alpha.txt");
        assert!(!file_buffer_contains(&buffer, &first));
        assert_eq!(
            file_buffer_toggle_batch(&mut buffer, vec![first.clone(), duplicate_identity]),
            Ok(1)
        );
        assert!(file_buffer_contains(&buffer, &first));
        for index in 0..FILE_BUFFER_MAX_ITEMS - 1 {
            let hit = search_test_hit(index as u64, &format!("item-{index}.txt"));
            assert_eq!(file_buffer_toggle_batch(&mut buffer, vec![hit]), Ok(1));
        }
        let overflow = search_test_hit(FILE_BUFFER_MAX_ITEMS as u64, "overflow.txt");
        assert_eq!(
            file_buffer_toggle_batch(&mut buffer, vec![overflow]),
            Err("File Buffer 已满，最多保留 8 项")
        );
        assert_eq!(buffer.len(), FILE_BUFFER_MAX_ITEMS);
        assert_eq!(
            file_buffer_toggle_batch(&mut buffer, vec![search_test_hit(0, "item-0.txt")]),
            Ok(1)
        );
        assert_eq!(buffer.len(), FILE_BUFFER_MAX_ITEMS - 1);
    }

    #[test]
    fn file_buffer_clipboard_paths_are_bounded() {
        let path = "C:\\".to_owned() + &"f".repeat(FILE_BUFFER_CLIPBOARD_MAX_CHARS);
        let hit = search_test_hit(1, "long.txt");
        let mut hit = hit;
        hit.path = path;
        let buffer = vec![hit.clone(), hit];
        let text = file_buffer_clipboard_text(&buffer);
        assert_eq!(text.chars().count(), FILE_BUFFER_CLIPBOARD_MAX_CHARS);
    }

    #[test]
    fn file_buffer_names_and_export_are_bounded() {
        let max_name = "名".repeat(FILE_BUFFER_CLIPBOARD_MAX_CHARS);
        let mut hit = search_test_hit(1, "file.txt");
        hit.name = max_name;
        hit.path = r"C:\file.txt".to_owned();
        let names = file_buffer_names_text(&[hit.clone(), hit.clone()]);
        assert_eq!(names.chars().count(), FILE_BUFFER_CLIPBOARD_MAX_CHARS);

        let export = file_buffer_export_text(&[hit.clone(), hit]);
        assert_eq!(export.chars().count(), FILE_BUFFER_CLIPBOARD_MAX_CHARS * 2);
        assert!(export.starts_with("C:\\file.txt\t"));
    }

    #[test]
    fn file_buffer_persists_bounded_valid_items() {
        let run_id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let directory = native_test_path(&format!("file-buffer-{run_id}"), "");
        let path = directory.join("file-buffer.toml");
        let mut buffer = Vec::new();
        for index in 0..FILE_BUFFER_MAX_ITEMS {
            buffer.push(search_test_hit(
                index as u64 + 1,
                &format!("文件-{index}.txt"),
            ));
        }
        assert_eq!(save_file_buffer(&path, &buffer), Ok(()));
        assert_eq!(load_file_buffer(&path), buffer);
        let overflow = search_test_hit(u64::MAX, "overflow.txt");
        assert_eq!(
            save_file_buffer(&path, &buffer[..FILE_BUFFER_MAX_ITEMS]),
            Ok(())
        );
        assert_eq!(
            save_file_buffer(&path, &{
                let mut items = buffer.clone();
                items.push(overflow);
                items
            }),
            Err("File Buffer 已满，最多保留 8 项")
        );
    }

    #[test]
    fn file_buffer_persists_backend_identity_fields() {
        let run_id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let directory = native_test_path(&format!("file-buffer-real-{run_id}"), "");
        std::fs::create_dir_all(&directory).unwrap_or(());
        let path = directory.join("file-buffer.toml");
        let mut hit = search_test_hit(u64::MAX, "real.txt");
        hit.group_token = Some([7; 32]);
        hit.indexed_size = Some(128);
        hit.indexed_mtime_ms = Some(1_700_000_000_000);
        assert_eq!(save_file_buffer(&path, &[hit.clone()]), Ok(()));
        assert_eq!(load_file_buffer(&path), vec![hit]);
    }

    #[test]
    fn file_buffer_persistence_rejects_invalid_data_and_load_is_safe() {
        let run_id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let directory = native_test_path(&format!("file-buffer-invalid-{run_id}"), "");
        std::fs::create_dir_all(&directory).unwrap_or(());
        let path = directory.join("file-buffer.toml");
        let mut invalid_path = search_test_hit(1, "bad.txt");
        invalid_path.path = "bad\0path".to_owned();
        assert_eq!(
            save_file_buffer(&path, &[invalid_path]),
            Err("File Buffer 包含无效文件标识、评分或路径")
        );
        let mut invalid_id = search_test_hit(1, "bad-id.txt");
        invalid_id.object_id = 0;
        assert_eq!(
            save_file_buffer(&path, &[invalid_id]),
            Err("File Buffer 包含无效文件标识、评分或路径")
        );
        let mut invalid_score = search_test_hit(1, "bad-score.txt");
        invalid_score.score = f64::NAN;
        assert_eq!(
            save_file_buffer(&path, &[invalid_score]),
            Err("File Buffer 包含无效文件标识、评分或路径")
        );
        std::fs::write(&path, "buffer = 'invalid'").unwrap_or(());
        assert!(load_file_buffer(&path).is_empty());
        let mut invalid_hit = search_test_hit(1, "nan.txt");
        invalid_hit.score = f64::NAN;
        let mut document = toml::map::Map::new();
        if let Ok(item) = toml::Value::try_from(invalid_hit) {
            document.insert("buffer".to_owned(), toml::Value::Array(vec![item]));
        }
        let raw = toml::Value::Table(document).to_string();
        std::fs::write(&path, raw).unwrap_or(());
        assert!(load_file_buffer(&path).is_empty());
    }

    #[test]
    fn poisoned_file_buffer_lock_is_reported_not_panicked() {
        let buffer: FileBuffer = Arc::new(Mutex::new(Vec::new()));
        let poison = buffer.clone();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = poison
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            panic!("test poisoning");
        }));
        assert!(result.is_err());
        assert!(file_buffer_copy_text(&buffer).is_err());
    }

    #[test]
    fn file_buffer_batch_toggle_is_atomic_and_bounded() {
        let mut buffer = Vec::new();
        let first = search_test_hit(1, "alpha.txt");
        let second = search_test_hit(2, "beta.txt");
        let third = search_test_hit(3, "gamma.txt");
        assert_eq!(
            file_buffer_toggle_batch(&mut buffer, vec![first.clone(), second.clone()]),
            Ok(2)
        );
        assert_eq!(
            file_buffer_toggle_batch(
                &mut buffer,
                vec![third.clone(), second.clone(), third.clone()]
            ),
            Ok(1)
        );
        assert_eq!(buffer.len(), 3);
        for index in 4..=FILE_BUFFER_MAX_ITEMS {
            let hit = search_test_hit(index as u64, &format!("item-{index}.txt"));
            assert_eq!(file_buffer_toggle_batch(&mut buffer, vec![hit]), Ok(1));
        }
        assert_eq!(buffer.len(), FILE_BUFFER_MAX_ITEMS);
        let overflow = search_test_hit(FILE_BUFFER_MAX_ITEMS as u64, "overflow.txt");
        assert_eq!(
            file_buffer_toggle_batch(&mut buffer, vec![overflow]),
            Err("File Buffer 已满，最多保留 8 项")
        );
        assert_eq!(buffer.len(), FILE_BUFFER_MAX_ITEMS);
        let selected = buffer.clone();
        assert_eq!(
            file_buffer_toggle_batch(&mut buffer, selected),
            Ok(FILE_BUFFER_MAX_ITEMS)
        );
        assert!(buffer.is_empty());
    }

    #[test]
    fn full_search_buffer_status_and_label_are_correct() {
        assert_eq!(full_search_buffer_label(0), "Buffer · 0");
        assert_eq!(
            full_search_status_with_buffer(0, "没有匹配结果", None),
            "没有匹配结果"
        );
        assert_eq!(
            full_search_status_with_buffer(3, "共 20 条结果", None),
            "Buffer · 3 · 共 20 条结果"
        );
        assert_eq!(
            full_search_status_with_buffer(0, "共 4 条结果", Some("W:/downloads")),
            "共 4 条结果 · 路径筛选: W:/downloads（Ctrl+P 清除）"
        );
    }

    #[test]
    fn full_search_buffer_collection_requests_are_bounded_and_validated() {
        assert_eq!(
            full_search_buffer_add_collection_requests(0, vec![r"C:\a.txt".to_owned()]),
            Err("收藏 ID 无效")
        );
        assert_eq!(
            full_search_buffer_add_collection_requests(3, Vec::new()),
            Err("File Buffer 没有可添加的文件")
        );
        assert_eq!(
            full_search_buffer_add_collection_requests(
                3,
                (0..=FILE_BUFFER_MAX_ITEMS)
                    .map(|index| format!(r"C:\{index}.txt"))
                    .collect(),
            ),
            Err("File Buffer 没有可添加的文件")
        );
        assert_eq!(
            full_search_buffer_add_collection_requests(3, vec![String::new()]),
            Err("File Buffer 包含无效文件路径")
        );
        assert_eq!(
            full_search_buffer_add_collection_requests(3, vec!["bad\0path".to_owned()]),
            Err("File Buffer 包含无效文件路径")
        );
        let paths = vec![r"C:\a.txt".to_owned(), r"C:\b.txt".to_owned()];
        let requests =
            full_search_buffer_add_collection_requests(7, paths.clone()).unwrap_or_default();
        assert_eq!(
            requests,
            paths
                .into_iter()
                .map(|path| Request::AddFileToCollection {
                    collection_id: 7,
                    path
                })
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn full_search_collection_labels_are_display_ready() {
        let collection = CollectionView {
            id: 2,
            title: "电影".to_owned(),
            description: "待看".to_owned(),
            member_count: 3,
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        assert_eq!(full_search_collection_label(&collection), "电影（3 项）");
    }

    #[test]
    fn full_search_history_navigation_has_hard_bounds() {
        assert_eq!(full_search_history_target(0, 0, -1), None);
        assert_eq!(full_search_history_target(0, 0, 1), None);
        assert_eq!(full_search_history_target(2, 0, -1), None);
        assert_eq!(full_search_history_target(2, 0, 1), Some(1));
        assert_eq!(full_search_history_target(2, 1, -1), Some(0));
        assert_eq!(full_search_history_target(2, 1, 1), None);
        assert_eq!(full_search_history_target(3, 1, 0), None);
        assert_eq!(
            full_search_history_target(usize::MAX, usize::MAX - 1, 1),
            None
        );
    }

    #[test]
    fn full_search_history_is_bounded_and_preserves_current_index() {
        let mut history = (0..FULL_SEARCH_HISTORY_MAX + 2)
            .map(|_| empty_full_search_session())
            .collect::<Vec<_>>();
        let mut index = history.len() - 1;
        bounded_full_search_history(&mut history, &mut index);
        assert_eq!(history.len(), FULL_SEARCH_HISTORY_MAX);
        assert_eq!(index, FULL_SEARCH_HISTORY_MAX - 1);
        history.clear();
        index = 8;
        bounded_full_search_history(&mut history, &mut index);
        assert!(history.is_empty());
        assert_eq!(index, 0);
    }

    fn smart_test_collection(id: i64) -> SmartCollectionView {
        SmartCollectionView {
            id,
            title: "标题".to_owned(),
            query: "query".to_owned(),
            filter: None,
            view: None,
            type_filter: None,
            builder: None,
            builder_expr: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn smart_collection_input_covers_empty_and_byte_boundaries() {
        assert!(smart_collection_input_error("", "query").is_some());
        assert!(smart_collection_input_error("   ", "query").is_some());
        assert!(smart_collection_input_error("标题", "").is_some());
        assert!(smart_collection_input_error("标题", "   ").is_some());
        assert!(smart_collection_input_error(&"t".repeat(MAX_LABEL_LEN + 1), "query").is_some());
        assert!(smart_collection_input_error("标题", &"q".repeat(MAX_QUERY_LEN + 1)).is_some());
        assert!(smart_collection_input_error(&"t".repeat(MAX_LABEL_LEN), "query").is_none());
        assert!(smart_collection_input_error("标题", &"q".repeat(MAX_QUERY_LEN)).is_none());
    }

    #[test]
    fn normalized_smart_builder_expr_covers_empty_valid_and_invalid() {
        assert_eq!(normalized_smart_builder_expr("  "), Ok(None));
        assert_eq!(
            normalized_smart_builder_expr(r#"  {"extension":"PDF"}  "#),
            Ok(Some(r#"{"extension":"PDF"}"#.to_owned()))
        );
        assert_eq!(
            normalized_smart_builder_expr(r#"{"any":[{"has_ocr":true},{"has_asr":true}]}"#),
            Ok(Some(
                r#"{"any":[{"has_ocr":true},{"has_asr":true}]}"#.to_owned()
            ))
        );
        assert_eq!(
            normalized_smart_builder_expr("{bad"),
            Err("筛选快照不是有效 JSON")
        );
        assert_eq!(
            normalized_smart_builder_expr(r#"{"unknown":true}"#),
            Err("筛选快照包含未知字段")
        );
        assert_eq!(
            normalized_smart_builder_expr(r#"{"size_min":2,"size_max":1}"#),
            Err("筛选快照无效")
        );
        assert_eq!(
            normalized_smart_builder_expr(&" ".repeat(MAX_QUERY_LEN + 1)),
            Ok(None)
        );
        assert_eq!(
            normalized_smart_builder_expr(&format!(
                r#"{{"extension":"{}"}}"#,
                "a".repeat(MAX_QUERY_LEN)
            )),
            Err("筛选快照为空或过大")
        );
    }

    #[test]
    fn smart_save_enabled_requires_valid_inputs_and_expression() {
        assert!(smart_save_enabled("标题", "query", ""));
        assert!(smart_save_enabled(
            "标题",
            "query",
            r#"{"extension":"pdf"}"#
        ));
        assert!(!smart_save_enabled("", "query", ""));
        assert!(!smart_save_enabled("标题", "", ""));
        assert!(!smart_save_enabled("标题", "query", "{bad"));
    }

    #[test]
    fn smart_filter_snapshot_parses_filters_and_boolean_groups() {
        assert_eq!(
            smart_filter_expr_from_snapshot(Some(r#"{"extension":".PDF"}"#)),
            Ok(Some(SearchFilterExpr::Leaf(SearchFilter::Extension(
                "pdf".to_owned()
            ))))
        );
        assert_eq!(
            smart_filter_expr_from_snapshot(Some(
                r#"{"all":[{"any":[{"extension":"pdf"},{"extension":"docx"}]},{"not":{"path_prefix":"D:/Archive"}}]}"#
            )),
            Ok(Some(SearchFilterExpr::All(vec![
                SearchFilterExpr::Any(vec![
                    SearchFilterExpr::Leaf(SearchFilter::Extension("pdf".to_owned())),
                    SearchFilterExpr::Leaf(SearchFilter::Extension("docx".to_owned())),
                ]),
                SearchFilterExpr::Not(Box::new(SearchFilterExpr::Leaf(SearchFilter::PathPrefix(
                    "D:/Archive".to_owned()
                ),))),
            ])))
        );
        assert_eq!(
            smart_filter_expr_from_snapshot(Some(r#"{"size_min":1024,"size_max":1}"#)).unwrap_err(),
            "筛选快照无效"
        );
    }

    #[test]
    fn smart_builder_indices_cover_all_fields_and_field_operators() {
        assert_eq!(SmartBuilderField::from_index(0), None);
        assert_eq!(SmartBuilderField::from_index(-1), None);
        for (index, expected) in SmartBuilderField::ALL.into_iter().enumerate() {
            assert_eq!(
                SmartBuilderField::from_index(index as isize + 1),
                Some(expected)
            );
        }
        assert_eq!(
            SmartBuilderField::from_index(SmartBuilderField::ALL.len() as isize + 1),
            None
        );

        let expected_operators = [
            &[SmartBuilderOperator::Is][..],
            &[SmartBuilderOperator::Is][..],
            &[SmartBuilderOperator::Under, SmartBuilderOperator::NotUnder],
            &[SmartBuilderOperator::After, SmartBuilderOperator::Before],
            &[SmartBuilderOperator::Greater, SmartBuilderOperator::Less],
            &[SmartBuilderOperator::Is][..],
            &[SmartBuilderOperator::Is][..],
            &[SmartBuilderOperator::Is][..],
            &[SmartBuilderOperator::Is][..],
            &[SmartBuilderOperator::Is][..],
            &[SmartBuilderOperator::Is][..],
        ];
        for (field, expected) in SmartBuilderField::ALL.into_iter().zip(expected_operators) {
            assert_eq!(field.operators(), expected);
            for (operator_index, operator) in expected.iter().enumerate() {
                assert_eq!(
                    SmartBuilderOperator::from_index(field, operator_index as isize + 1),
                    Some(*operator)
                );
            }
            assert_eq!(
                SmartBuilderOperator::from_index(field, expected.len() as isize + 1),
                None
            );
            assert_eq!(SmartBuilderOperator::from_index(field, -1), None);
        }
    }

    #[test]
    fn smart_builder_size_parser_accepts_bounds_and_rejects_invalid_input() {
        assert_eq!(parse_smart_builder_size("0"), Ok(0));
        assert_eq!(parse_smart_builder_size(" 1.5 MB "), Ok(1_572_864));
        assert_eq!(parse_smart_builder_size("2 tb"), Ok(2_199_023_255_552));
        assert!(parse_smart_builder_size("").is_err());
        assert!(parse_smart_builder_size("1 XB").is_err());
        assert!(parse_smart_builder_size("abc B").is_err());
        assert!(parse_smart_builder_size("NaN MB").is_err());
        assert!(parse_smart_builder_size("-1 B").is_err());
        assert!(parse_smart_builder_size("1e15 TB").is_err());
    }

    #[test]
    fn smart_builder_condition_parser_maps_fields_and_validates_boundaries() {
        assert_eq!(
            parse_smart_builder_condition(
                SmartBuilderField::Extension,
                SmartBuilderOperator::Is,
                " .PDF "
            ),
            Ok(SearchFilterExpr::Leaf(SearchFilter::Extension(
                "pdf".to_owned()
            )))
        );
        assert_eq!(
            parse_smart_builder_condition(
                SmartBuilderField::Kind,
                SmartBuilderOperator::Is,
                " File "
            ),
            Ok(SearchFilterExpr::Leaf(SearchFilter::Kind(
                "file".to_owned()
            )))
        );
        assert_eq!(
            parse_smart_builder_condition(
                SmartBuilderField::Path,
                SmartBuilderOperator::Under,
                "D:/Archive"
            ),
            Ok(SearchFilterExpr::Leaf(SearchFilter::PathPrefix(
                "D:/Archive".to_owned()
            )))
        );
        assert_eq!(
            parse_smart_builder_condition(
                SmartBuilderField::Path,
                SmartBuilderOperator::NotUnder,
                "D:/Private"
            ),
            Ok(SearchFilterExpr::Leaf(SearchFilter::NotPathPrefix(
                "D:/Private".to_owned()
            )))
        );
        assert_eq!(
            parse_smart_builder_condition(
                SmartBuilderField::Modified,
                SmartBuilderOperator::After,
                "1970-01-01"
            ),
            Ok(SearchFilterExpr::Leaf(SearchFilter::MTimeStart(0)))
        );
        assert_eq!(
            parse_smart_builder_condition(
                SmartBuilderField::Modified,
                SmartBuilderOperator::Before,
                "1969-12-31"
            ),
            Ok(SearchFilterExpr::Leaf(SearchFilter::MTimeEnd(-86_400_000)))
        );
        assert_eq!(
            parse_smart_builder_condition(
                SmartBuilderField::Size,
                SmartBuilderOperator::Greater,
                "1.5 MB"
            ),
            Ok(SearchFilterExpr::Leaf(SearchFilter::SizeMin(1_572_864)))
        );
        assert_eq!(
            parse_smart_builder_condition(
                SmartBuilderField::Size,
                SmartBuilderOperator::Less,
                "0 B"
            ),
            Ok(SearchFilterExpr::Leaf(SearchFilter::SizeMax(0)))
        );
        assert_eq!(
            parse_smart_builder_condition(
                SmartBuilderField::Duplicates,
                SmartBuilderOperator::Is,
                "true"
            ),
            Ok(SearchFilterExpr::Leaf(SearchFilter::HasDuplicates))
        );
        assert_eq!(
            parse_smart_builder_condition(SmartBuilderField::Notes, SmartBuilderOperator::Is, "是"),
            Ok(SearchFilterExpr::Leaf(SearchFilter::HasNotes))
        );
        assert_eq!(
            parse_smart_builder_condition(
                SmartBuilderField::Collections,
                SmartBuilderOperator::Is,
                "1"
            ),
            Ok(SearchFilterExpr::Leaf(SearchFilter::InAnyCollection))
        );
        assert_eq!(
            parse_smart_builder_condition(SmartBuilderField::Ocr, SmartBuilderOperator::Is, "true"),
            Ok(SearchFilterExpr::Leaf(SearchFilter::HasOcr))
        );
        assert_eq!(
            parse_smart_builder_condition(SmartBuilderField::Asr, SmartBuilderOperator::Is, "是"),
            Ok(SearchFilterExpr::Leaf(SearchFilter::HasAsr))
        );
        assert_eq!(
            parse_smart_builder_condition(
                SmartBuilderField::ImageSemantic,
                SmartBuilderOperator::Is,
                "1"
            ),
            Ok(SearchFilterExpr::Leaf(SearchFilter::HasImageSemantic))
        );

        for (field, operator, value) in [
            (SmartBuilderField::Extension, SmartBuilderOperator::Is, ""),
            (
                SmartBuilderField::Extension,
                SmartBuilderOperator::Is,
                ".pdf.png",
            ),
            (SmartBuilderField::Kind, SmartBuilderOperator::Is, "movie"),
            (SmartBuilderField::Path, SmartBuilderOperator::Under, ""),
            (SmartBuilderField::Path, SmartBuilderOperator::NotUnder, ""),
            (
                SmartBuilderField::Modified,
                SmartBuilderOperator::After,
                "2026-02-30",
            ),
            (SmartBuilderField::Size, SmartBuilderOperator::Less, "1 XB"),
            (SmartBuilderField::Duplicates, SmartBuilderOperator::Is, "0"),
            (
                SmartBuilderField::Extension,
                SmartBuilderOperator::Under,
                "pdf",
            ),
            (SmartBuilderField::Size, SmartBuilderOperator::Is, "1 MB"),
        ] {
            assert!(parse_smart_builder_condition(field, operator, value).is_err());
        }
    }

    #[test]
    fn append_structured_smart_condition_combines_existing_expressions() {
        let extension = SearchFilterExpr::Leaf(SearchFilter::Extension("pdf".to_owned()));
        let ocr = SearchFilterExpr::Leaf(SearchFilter::HasOcr);
        let any = SearchFilterExpr::Any(vec![
            SearchFilterExpr::Leaf(SearchFilter::HasNotes),
            SearchFilterExpr::Leaf(SearchFilter::HasAsr),
        ]);
        let not = SearchFilterExpr::Not(Box::new(SearchFilterExpr::Leaf(
            SearchFilter::PathPrefix("D:/Private".to_owned()),
        )));
        let all = SearchFilterExpr::All(vec![
            SearchFilterExpr::Leaf(SearchFilter::Extension("docx".to_owned())),
            SearchFilterExpr::Leaf(SearchFilter::Kind("file".to_owned())),
        ]);

        let appended = append_structured_smart_condition(None, extension.clone()).unwrap();
        let raw = appended.unwrap();
        let parsed = smart_filter_expr_from_snapshot(Some(&raw))
            .unwrap()
            .unwrap();
        assert_eq!(parsed, extension.clone());

        let raw = smart_filter_expr_snapshot(&all).unwrap();
        let appended = append_structured_smart_condition(Some(&raw), extension.clone()).unwrap();
        let raw = appended.unwrap();
        let parsed = smart_filter_expr_from_snapshot(Some(&raw))
            .unwrap()
            .unwrap();
        assert_eq!(
            parsed,
            SearchFilterExpr::All(vec![
                SearchFilterExpr::Leaf(SearchFilter::Extension("docx".to_owned())),
                SearchFilterExpr::Leaf(SearchFilter::Kind("file".to_owned())),
                extension.clone(),
            ])
        );

        for existing in [ocr.clone(), any.clone(), not.clone()] {
            let raw = smart_filter_expr_snapshot(&existing).unwrap();
            let appended =
                append_structured_smart_condition(Some(&raw), extension.clone()).unwrap();
            let raw = appended.unwrap();
            let parsed = smart_filter_expr_from_snapshot(Some(&raw))
                .unwrap()
                .unwrap();
            assert_eq!(
                parsed,
                SearchFilterExpr::All(vec![existing, extension.clone()])
            );
        }

        assert!(append_structured_smart_condition(Some("{bad"), extension).is_err());
    }

    #[test]
    fn append_structured_smart_condition_enforces_ast_and_snapshot_bounds() {
        let condition = SearchFilterExpr::Leaf(SearchFilter::Extension("pdf".to_owned()));
        let valid_existing = SearchFilterExpr::All(
            (0..MAX_SEARCH_FILTER_EXPR_NODES - 1)
                .map(|index| SearchFilterExpr::Leaf(SearchFilter::Extension(format!("ext{index}"))))
                .collect::<Vec<_>>(),
        );
        assert_eq!(valid_existing.node_count(), MAX_SEARCH_FILTER_EXPR_NODES);
        let raw = smart_filter_expr_snapshot(&valid_existing).unwrap();
        assert_eq!(
            append_structured_smart_condition(Some(&raw), condition.clone()),
            Err("筛选快照无效")
        );

        let oversized =
            SearchFilterExpr::Leaf(SearchFilter::Extension("a".repeat(MAX_QUERY_LEN + 1)));
        assert_eq!(smart_filter_expr_snapshot(&oversized), Err("筛选快照过大"));
    }

    #[test]
    fn smart_collection_search_input_combines_snapshots_and_view() {
        let mut collection = smart_test_collection(7);
        collection.query = " query ".to_owned();
        collection.filter = Some(r#"{"extension":"PDF"}"#.to_owned());
        collection.type_filter = Some(r#"{"kind":"file"}"#.to_owned());
        collection.builder_expr = Some(r#"{"any":[{"has_ocr":true},{"has_asr":true}]}"#.to_owned());
        collection.view = Some("gallery".to_owned());
        assert_eq!(
            smart_collection_search_input(&collection),
            Ok(SmartCollectionSearchInput {
                query: "query".to_owned(),
                filter_expr: Some(SearchFilterExpr::All(vec![
                    SearchFilterExpr::Leaf(SearchFilter::Extension("pdf".to_owned())),
                    SearchFilterExpr::Leaf(SearchFilter::Kind("file".to_owned())),
                    SearchFilterExpr::Any(vec![
                        SearchFilterExpr::Leaf(SearchFilter::HasOcr),
                        SearchFilterExpr::Leaf(SearchFilter::HasAsr),
                    ]),
                ])),
                view: Some(FullSearchView::Gallery),
            })
        );
    }

    #[test]
    fn smart_collection_search_input_rejects_invalid_and_oversized_snapshots() {
        let mut collection = smart_test_collection(7);
        collection.query = "  ".to_owned();
        assert!(smart_collection_search_input(&collection).is_err());
        collection.query = "q".repeat(MAX_QUERY_LEN + 1);
        assert!(smart_collection_search_input(&collection).is_err());
        collection.query = "query".to_owned();
        collection.builder_expr = Some("{bad".to_owned());
        assert!(smart_collection_search_input(&collection).is_err());
        collection.builder_expr = Some(r#"{"all":[]}"#.to_owned());
        assert!(smart_collection_search_input(&collection).is_err());
        collection.builder_expr = Some(r#"{"body":"secret"}"#.to_owned());
        assert!(smart_collection_search_input(&collection).is_err());
        collection.view = Some("timeline2".to_owned());
        collection.builder_expr = None;
        assert!(smart_collection_search_input(&collection).is_err());
    }

    #[test]
    fn smart_filter_snapshot_rejects_depth_boundary_plus_one() {
        let mut value = serde_json::json!({"extension": "pdf"});
        for _ in 0..SMART_FILTER_MAX_DEPTH - 1 {
            value = serde_json::json!({"not": value});
        }
        assert!(smart_filter_expr_from_snapshot(Some(&value.to_string())).is_ok());
        value = serde_json::json!({"not": value});
        assert!(smart_filter_expr_from_snapshot(Some(&value.to_string())).is_err());
    }

    #[test]
    fn selected_smart_collection_maps_index_to_id_and_ignores_out_of_bounds() {
        let collections = [smart_test_collection(10), smart_test_collection(20)];
        assert_eq!(selected_smart_collection_id(&collections, None), None);
        assert_eq!(
            selected_smart_collection_id(&collections, Some(0)),
            Some(10)
        );
        assert_eq!(
            selected_smart_collection_id(&collections, Some(1)),
            Some(20)
        );
        assert_eq!(selected_smart_collection_id(&collections, Some(2)), None);
        assert_eq!(
            selected_smart_collection_id(&collections, Some(usize::MAX)),
            None
        );
    }

    #[test]
    fn inspector_tabs_cover_five_required_sections_in_order() {
        assert_eq!(InspectorTab::ALL.len(), 5);
        assert_eq!(
            InspectorTab::ALL
                .iter()
                .map(|tab| tab.label())
                .collect::<Vec<_>>(),
            vec!["预览", "匹配", "信息", "相关", "笔记"]
        );
        assert_eq!(InspectorTab::Related.index(), 3);
        assert_eq!(InspectorTab::Notes.index(), 4);
    }

    #[test]
    fn inspector_preview_and_match_rows_are_bounded_and_localized() {
        let mut hit = SearchHit {
            name: "报告.pdf".to_owned(),
            path: "W:\\docs\\报告.pdf".to_owned(),
            score: 7.25,
            ..SearchHit::default()
        };
        let evidence = MatchEvidence {
            kind: "body".to_owned(),
            snippet: "季度目标".to_owned(),
            extra_matches: 2,
            page_no: Some(4),
            ..MatchEvidence::default()
        };
        let preview = inspector_preview_text(&hit, Some(&evidence));
        assert!(preview.contains("名称：报告.pdf"));
        assert!(preview.contains("正文：季度目标"));
        let rows = inspector_match_rows(Some(&evidence));
        assert_eq!(rows[0], "正文 · 季度目标");
        assert!(rows.contains(&"另有 2 处匹配".to_owned()));
        assert!(rows.contains(&"第 4 页".to_owned()));
        assert_eq!(inspector_match_rows(None), vec!["暂无匹配证据".to_owned()]);
        hit.name = "x".repeat(INSPECTOR_TEXT_MAX_CHARS);
        assert_eq!(
            bounded_inspector_text(inspector_preview_text(&hit, None))
                .chars()
                .count(),
            INSPECTOR_TEXT_MAX_CHARS
        );
    }

    #[test]
    fn inspector_info_rows_do_not_expose_ranking_score() {
        let hit = SearchHit {
            kind: "file".to_owned(),
            name: "secret.txt".to_owned(),
            path: "W:\\secret.txt".to_owned(),
            score: 123.456,
            indexed_size: Some(1024),
            indexed_mtime_ms: Some(1_700_000_000_000),
            ..SearchHit::default()
        };
        let text = inspector_info_rows(&hit).join("\n");
        assert!(text.contains("secret.txt"));
        assert!(text.contains("1.00 KB"));
        assert!(!text.contains("123.456"));
    }

    #[test]
    fn inspector_related_rows_cover_duplicates_group_and_overflow() {
        let hit = SearchHit {
            object_id: 1,
            duplicates: 3,
            group_token: Some([7; 32]),
            duplicate_sample: vec![ps_ipc::GroupSample {
                object_id: 2,
                name: "copy.jpg".to_owned(),
                path: "W:\\a\\copy.jpg".to_owned(),
            }],
            ..SearchHit::default()
        };
        let rows = inspector_related_rows(&hit, &[]);
        assert!(rows.contains(&"副本 · copy.jpg · W:\\a\\copy.jpg".to_owned()));
        assert!(rows.contains(&"副本 · 另有 2 个未列出".to_owned()));
        assert!(rows.contains(&"内容组 · 已建立重复关联".to_owned()));
    }

    #[test]
    fn inspector_related_rows_are_bounded() {
        let mut hit = SearchHit::default();
        for index in 0..INSPECTOR_ROW_MAX + 4 {
            hit.duplicate_sample.push(ps_ipc::GroupSample {
                object_id: u64::try_from(index).unwrap_or(u64::MAX),
                name: format!("file-{index}.jpg"),
                path: format!("W:\\media\\file-{index}.jpg"),
            });
        }
        assert_eq!(inspector_related_rows(&hit, &[]).len(), INSPECTOR_ROW_MAX);
        assert_eq!(
            bounded_inspector_rows(vec!["x".repeat(1024); INSPECTOR_ROW_MAX + 1]).len(),
            INSPECTOR_ROW_MAX
        );
    }

    #[test]
    fn inspector_related_rows_filter_same_folder_and_bound() {
        let hit = SearchHit {
            object_id: 1,
            name: "hit.jpg".to_owned(),
            path: r"W:\a\hit.jpg".to_owned(),
            ..SearchHit::default()
        };
        let mut hits = vec![
            SearchHit {
                object_id: 2,
                name: "same.jpg".to_owned(),
                path: r"W:\a\same.jpg".to_owned(),
                ..SearchHit::default()
            },
            SearchHit {
                object_id: 3,
                name: "other.jpg".to_owned(),
                path: r"W:\b\other.jpg".to_owned(),
                ..SearchHit::default()
            },
            SearchHit {
                object_id: 4,
                name: "duplicate-path.jpg".to_owned(),
                path: r"W:\a\hit.jpg".to_owned(),
                ..SearchHit::default()
            },
            SearchHit {
                object_id: 1,
                name: "self-id.jpg".to_owned(),
                path: r"W:\b\self-id.jpg".to_owned(),
                ..SearchHit::default()
            },
        ];
        for index in 0..INSPECTOR_ROW_MAX + 4 {
            hits.push(SearchHit {
                object_id: u64::try_from(index + 10).unwrap_or(u64::MAX),
                name: format!("same-{index}.jpg"),
                path: format!(r"W:\a\same-{index}.jpg"),
                ..SearchHit::default()
            });
        }
        let related = inspector_related_rows(&hit, &hits);
        assert_eq!(related.len(), INSPECTOR_ROW_MAX);
        assert!(related.contains(&"同目录 · same.jpg · W:\\a\\same.jpg".to_owned()));
        assert!(
            !related
                .iter()
                .any(|row| row.contains("other.jpg") || row.contains("self-id.jpg"))
        );
    }

    #[test]
    fn action_panel_includes_inspector_and_metadata_actions_for_selected_result() {
        let hit = SearchHit::default();
        let actions = available_action_panel_actions(Some(&hit), None, None);
        assert_eq!(actions.len(), 15);
        assert!(actions.contains(&ActionPanelAction::Inspector));
        assert!(actions.contains(&ActionPanelAction::Favorite));
        assert!(actions.contains(&ActionPanelAction::AddToCollection));
        assert!(actions.contains(&ActionPanelAction::AddTag));
        assert!(available_action_panel_actions(None, None, None).is_empty());
    }

    #[test]
    fn launcher_origin_centers_on_monitor() {
        let monitor = RECT {
            left: -2_000,
            top: -1_000,
            right: -1_000,
            bottom: 0,
        };
        assert_eq!(launcher_origin(monitor, 500, 100), (-1_750, -550));
    }

    #[test]
    fn launcher_origin_clamps_when_window_exceeds_monitor() {
        let monitor = RECT {
            left: 100,
            top: 50,
            right: 500,
            bottom: 300,
        };
        assert_eq!(launcher_origin(monitor, 800, 500), (100, 50));
    }

    #[test]
    fn query_macros_parse_names_and_bounds() {
        let raw = r#"
macros = [
  { name = "work", expansion = "source:Work" },
  { name = " bad name ", expansion = "source:Bad" },
  { name = "empty", expansion = " " },
  { name = "work", expansion = "source:Latest" },
]
"#;
        let macros = parse_query_macros(raw);
        assert_eq!(macros.len(), 1);
        assert_eq!(macros[0].name, "work");
        assert_eq!(macros[0].expansion, "source:Latest");
    }

    #[test]
    fn query_macro_file_roundtrip_and_size_guard() {
        let root = std::env::current_dir()
            .unwrap()
            .join("_tmp/tests/ps-gui-native/query-macro-file");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("roundtrip.toml");
        let macros = vec![QueryMacro {
            name: "work".to_owned(),
            expansion: "source:Work kind:file".to_owned(),
        }];
        save_query_macros(&path, &macros).unwrap();
        assert_eq!(load_query_macros(&path), macros);

        let oversized = root.join("oversized.toml");
        std::fs::write(&oversized, vec![b' '; QUERY_MACRO_FILE_MAX_BYTES + 1]).unwrap();
        assert!(load_query_macros(&oversized).is_empty());
        assert!(load_query_macros(&root.join("missing.toml")).is_empty());

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&oversized);
    }

    #[test]
    fn action_panel_time_neighbors_requires_file_and_root() {
        let mut file = search_test_hit(7, "alpha.mp4");
        let actions = available_action_panel_actions(Some(&file), None, Some(3));
        assert!(actions.contains(&ActionPanelAction::TimeNeighbors));

        file.kind = "note".to_owned();
        assert!(
            !available_action_panel_actions(Some(&file), None, Some(3))
                .contains(&ActionPanelAction::TimeNeighbors)
        );
        assert!(
            !available_action_panel_actions(Some(&file), None, None)
                .contains(&ActionPanelAction::FindSimilar)
        );
        assert!(
            !available_action_panel_actions(Some(&file), None, None)
                .contains(&ActionPanelAction::TimeNeighbors)
        );
    }

    #[test]
    fn time_neighbor_window_is_within_ipc_contract() {
        const {
            assert!(FULL_SEARCH_TIME_NEIGHBOR_WINDOW_MS > 0);
            assert!(FULL_SEARCH_TIME_NEIGHBOR_WINDOW_MS <= ps_ipc::MAX_TIME_NEIGHBOR_WINDOW_MS);
        }
    }

    fn schedule_entry(id: i64) -> ScheduleEntryView {
        ScheduleEntryView {
            id,
            title: "评审".to_owned(),
            starts_at_ms: 1_760_272_800_000,
            ends_at_ms: Some(1_760_273_160_000),
            note: "下午".to_owned(),
        }
    }

    #[test]
    fn schedule_datetime_parsing_covers_format_and_bounds() {
        assert_eq!(
            parse_schedule_datetime("2026-10-09 10:00"),
            Some(1_791_540_000_000)
        );
        assert_eq!(parse_schedule_datetime("2026-10-09T10:00"), None);
        assert_eq!(parse_schedule_datetime("2026-10-09  10:00"), None);
        assert_eq!(parse_schedule_datetime("2026-02-30 10:00"), None);
        assert_eq!(parse_schedule_datetime("2026-10-09 24:00"), None);
        assert_eq!(parse_schedule_datetime("2026-10-09 10:60"), None);
        assert_eq!(parse_schedule_datetime("2026-10-09 10"), None);
        assert_eq!(parse_schedule_datetime("  "), None);
    }

    #[test]
    fn schedule_timestamp_formatting_is_bounded_and_inverse() {
        let timestamp = parse_schedule_datetime("2026-10-09 10:00").expect("valid timestamp");
        assert_eq!(
            format_schedule_timestamp(timestamp).as_deref(),
            Some("2026-10-09 10:00")
        );
        assert_eq!(format_schedule_timestamp(-1), None);
        assert_eq!(format_schedule_timestamp(i64::MAX), None);
    }

    #[test]
    fn schedule_input_error_covers_required_fields_and_range() {
        assert_eq!(
            schedule_input_error("", "2026-10-09 10:00", "", ""),
            Some("日程标题不能为空".to_owned())
        );
        assert!(schedule_input_error("", "2026-10-09 10:00", "", "").is_some());
        assert!(schedule_input_error("标题", "2026-10-09", "", "").is_some());
        assert!(schedule_input_error("标题", "2026-10-09 10:00", "2026-10-09 09:00", "").is_some());
        assert!(schedule_input_error("标题", "2026-10-09 10:00", "", "备注").is_none());
        assert!(
            schedule_input_error("标题", "2026-10-09 10:00", "2026-10-09 11:00", "备注").is_none()
        );
    }

    #[test]
    fn schedule_entry_rows_are_bounded_and_selection_maps_ids() {
        let long_note = "字".repeat(SCHEDULE_ROW_MAX_CHARS + 10);
        let mut entry = schedule_entry(7);
        entry.note = long_note;
        let row = format_schedule_entry(&entry);
        assert!(row.starts_with("#7 评审 · "));
        assert!(row.chars().count() <= SCHEDULE_ROW_MAX_CHARS);
        let entries = vec![schedule_entry(11)];
        assert_eq!(selected_schedule_entry_id(&entries, Some(0)), Some(11));
        assert_eq!(selected_schedule_entry_id(&entries, Some(1)), None);
        assert_eq!(selected_schedule_entry_id(&[], Some(0)), None);
    }
}
