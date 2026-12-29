//! Интеграция с Windows: глобальный хоткей (по умолчанию Alt+F), иконка в трее, уведомления
//! и чтение выделенных файлов из Проводника через Shell COM.
//!
//! Всё живёт в одном потоке с собственным циклом сообщений (STA), который
//! в простое заблокирован в `GetMessageW` и не потребляет CPU.

use crate::format::Format;
use crate::UserEvent;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use crate::hotkey::{Hotkey, MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, IServiceProvider,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MOD_NOREPEAT,
    RegisterHotKey, SendInput, UnregisterHotKey, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IFolderView2, IShellBrowser, IShellItem, SHCreateItemFromParsingName, IShellItemArray, IShellView, IShellWindows, NIF_ICON, NIF_INFO, NIF_MESSAGE,
    NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIIF_INFO, NOTIFYICONDATAW, SIGDN_FILESYSPATH, SVGIO_SELECTION,
    SWC_DESKTOP, SWFO_NEEDDISPATCH, Shell_NotifyIconW, ShellWindows, SID_STopLevelBrowser,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    GetClassNameW, GetCursorPos, GetForegroundWindow, GetMessageW, HICON, HWND_MESSAGE, IsWindowVisible,
    KillTimer, MF_STRING, MSG, RegisterClassW, SendMessageW, SetForegroundWindow, SetTimer, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_HOTKEY,
    WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
};
use windows::core::{Interface, PCWSTR, w};
use winit::event_loop::EventLoopProxy;

const WM_TRAY: u32 = WM_APP + 1;
const HOTKEY_ID: i32 = 1;
const WM_SET_HOTKEY: u32 = WM_APP + 2;
const WM_SUSPEND_HOTKEY: u32 = WM_APP + 3;
const TIMER_REREGISTER: usize = 1;
const CMD_SETTINGS: usize = 1001;
const CMD_QUIT: usize = 1002;
const TRAY_UID: u32 = 1;

static PROXY: OnceLock<EventLoopProxy<UserEvent>> = OnceLock::new();
static SHELL_HWND: AtomicIsize = AtomicIsize::new(0);
/// Текущее сочетание (упаковано `Hotkey::pack`) и признак «приостановлено» (идёт запись нового).
static HOTKEY: AtomicU64 = AtomicU64::new(0);
static SUSPENDED: AtomicBool = AtomicBool::new(false);

fn current_hotkey() -> Hotkey {
    Hotkey::unpack(HOTKEY.load(Ordering::Acquire))
}

/// Регистрирует текущее сочетание (если оно не приостановлено).
unsafe fn register(hwnd: HWND) -> bool {
    if SUSPENDED.load(Ordering::Acquire) {
        return true;
    }
    let hk = current_hotkey();
    unsafe { RegisterHotKey(Some(hwnd), HOTKEY_ID, HOT_KEY_MODIFIERS(hk.mods) | MOD_NOREPEAT, hk.vk).is_ok() }
}

/// Меняет сочетание на лету. `Err` — сочетание занято другой программой (старое остаётся).
pub fn set_hotkey(hotkey: Hotkey) -> Result<(), String> {
    let hwnd = shell_hwnd();
    let ok = unsafe { SendMessageW(hwnd, WM_SET_HOTKEY, Some(WPARAM(hotkey.mods as usize)), Some(LPARAM(hotkey.vk as isize))) };
    if ok.0 == 1 { Ok(()) } else { Err(format!("{} уже занято другой программой", hotkey.pretty())) }
}

/// На время записи нового сочетания старое снимается, иначе оно перехватит нажатие.
pub fn suspend_hotkey(suspend: bool) {
    unsafe {
        SendMessageW(shell_hwnd(), WM_SUSPEND_HOTKEY, Some(WPARAM(usize::from(suspend))), None);
    }
}

/// Запускает поток оболочки.
pub fn start(proxy: EventLoopProxy<UserEvent>, hotkey: Hotkey) {
    let _ = PROXY.set(proxy);
    HOTKEY.store(hotkey.pack(), Ordering::Release);
    std::thread::spawn(|| unsafe { shell_thread() });
}

/// Всплывающее уведомление Windows (можно вызывать из любого потока).
pub fn balloon(title: &str, text: &str) {
    let hwnd = shell_hwnd();
    if hwnd.0.is_null() {
        return;
    }
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    copy_wide(&mut nid.szInfoTitle, title);
    copy_wide(&mut nid.szInfo, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// Убирает иконку из трея (иначе она «зависает» до наведения мыши).
pub fn remove_tray() {
    let hwnd = shell_hwnd();
    if !hwnd.0.is_null() {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &base_nid(hwnd));
        }
    }
}

fn shell_hwnd() -> HWND {
    HWND(SHELL_HWND.load(Ordering::Acquire) as *mut _)
}

fn base_nid(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    }
}

fn copy_wide<const N: usize>(dst: &mut [u16; N], src: &str) {
    for (slot, unit) in dst.iter_mut().zip(src.encode_utf16().take(N - 1)) {
        *slot = unit;
    }
}

unsafe fn shell_thread() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let hinstance = GetModuleHandleW(None).unwrap_or_default().into();
        let class = w!("FormaterShell");
        let wc = WNDCLASSW { lpfnWndProc: Some(wnd_proc), hInstance: hinstance, lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Formater"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinstance),
            None,
        ) else {
            return;
        };
        SHELL_HWND.store(hwnd.0 as isize, Ordering::Release);

        add_tray_icon(hwnd);
        if !register(hwnd) {
            balloon("Formater", &format!("Не удалось занять {}: сочетание уже используется другой программой.", current_hotkey().pretty()));
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe fn add_tray_icon(hwnd: HWND) {
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = unsafe { make_icon() };
    copy_wide(&mut nid.szTip, &format!("Formater — {}", current_hotkey().pretty()));
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

/// Иконка трея рисуется той же графикой, что и меню.
unsafe fn make_icon() -> HICON {
    const SIZE: u32 = 32;
    let bgra = crate::render::logo_bgra(SIZE);
    let and_mask = vec![0u8; (SIZE * SIZE / 8) as usize];
    unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default().into();
        CreateIcon(Some(hinstance), SIZE as i32, SIZE as i32, 1, 32, and_mask.as_ptr(), bgra.as_ptr())
            .unwrap_or_default()
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_HOTKEY => on_hotkey(hwnd),
            WM_TIMER if wparam.0 == TIMER_REREGISTER => {
                let _ = KillTimer(Some(hwnd), TIMER_REREGISTER);
                register(hwnd);
            }
            WM_SET_HOTKEY => {
                let (old, new) = (current_hotkey(), Hotkey { mods: wparam.0 as u32, vk: lparam.0 as u32 });
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                HOTKEY.store(new.pack(), Ordering::Release);
                if register(hwnd) {
                    update_tip(hwnd);
                    return LRESULT(1);
                }
                HOTKEY.store(old.pack(), Ordering::Release);
                register(hwnd);
                return LRESULT(0);
            }
            WM_SUSPEND_HOTKEY => {
                let suspend = wparam.0 != 0;
                SUSPENDED.store(suspend, Ordering::Release);
                if suspend {
                    let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                } else {
                    register(hwnd);
                }
            }
            WM_TRAY if lparam.0 as u32 == WM_RBUTTONUP => show_tray_menu(hwnd),
            WM_TRAY if lparam.0 as u32 == WM_LBUTTONUP => send(UserEvent::OpenSettings),
            _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
        }
        LRESULT(0)
    }
}

unsafe fn on_hotkey(hwnd: HWND) {
    let proxy = PROXY.get();
    let foreground = unsafe { GetForegroundWindow() };
    let Some(selection) = (unsafe { selected_paths(foreground) }) else {
        // Не Проводник и не рабочий стол: отдаём сочетание приложению как обычно.
        unsafe { pass_through(hwnd) };
        return;
    };

    let files: Vec<(PathBuf, Format)> = selection
        .into_iter()
        .filter_map(|path| Format::from_path(&path).map(|f| (path, f)))
        .collect();
    if files.is_empty() {
        balloon("Formater", &format!("Выделите файлы mp3, wav или pcm и нажмите {}.", current_hotkey().pretty()));
        return;
    }

    let mut cursor = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut cursor);
    }
    if let Some(proxy) = proxy {
        let _ = proxy.send_event(UserEvent::Show { files, cursor: (cursor.x, cursor.y) });
    }
}

/// Повторяет сочетание для активного окна: снимаем хоткей, шлём клавиши, возвращаем хоткей по таймеру.
unsafe fn pass_through(hwnd: HWND) {
    let hk = current_hotkey();
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
        // Модификаторы, которые пользователь сейчас не держит, нажимаем сами.
        let missing: Vec<VIRTUAL_KEY> = [(MOD_CTRL, VK_CONTROL), (MOD_ALT, VK_MENU), (MOD_SHIFT, VK_SHIFT), (MOD_WIN, VK_LWIN)]
            .into_iter()
            .filter(|&(bit, vk)| hk.mods & bit != 0 && GetAsyncKeyState(i32::from(vk.0)) >= 0)
            .map(|(_, vk)| vk)
            .collect();
        let key = VIRTUAL_KEY(hk.vk as u16);
        let mut inputs: Vec<INPUT> = missing.iter().map(|&m| key_input(m, false)).collect();
        inputs.push(key_input(key, false));
        inputs.push(key_input(key, true));
        inputs.extend(missing.iter().rev().map(|&m| key_input(m, true)));
        SendInput(&inputs, size_of::<INPUT>() as i32);
        SetTimer(Some(hwnd), TIMER_REREGISTER, 200, None);
    }
}

unsafe fn update_tip(hwnd: HWND) {
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_TIP;
    copy_wide(&mut nid.szTip, &format!("Formater — {}", current_hotkey().pretty()));
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn key_input(key: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                ..Default::default()
            },
        },
    }
}

unsafe fn show_tray_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS, w!("Настройки"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Выход"));
        let mut pos = POINT::default();
        let _ = GetCursorPos(&mut pos);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pos.x, pos.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        match cmd.0 as usize {
            CMD_SETTINGS => send(UserEvent::OpenSettings),
            CMD_QUIT => send(UserEvent::Quit),
            _ => {}
        }
    }
}

fn send(event: UserEvent) {
    if let Some(proxy) = PROXY.get() {
        let _ = proxy.send_event(event);
    }
}

/// Системный диалог выбора папки. `owner` — HWND окна-владельца (0 — без владельца).
/// Вызывается из потока интерфейса (там уже инициализирован COM).
pub fn pick_folder(owner: isize, initial: &std::path::Path) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        let options = dialog.GetOptions().ok()?;
        dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        dialog.SetTitle(w!("Выберите папку")).ok()?;
        if !initial.as_os_str().is_empty() {
            let wide: Vec<u16> = initial.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None) {
                let _ = dialog.SetFolder(&item);
            }
        }
        dialog.Show(Some(HWND(owner as *mut _))).ok()?;
        let name = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = PathBuf::from(name.to_string().ok()?);
        CoTaskMemFree(Some(name.0 as *const _));
        Some(path)
    }
}

// ───────────────────────── Выделение в Проводнике ─────────────────────────

/// `None` — активное окно не Проводник и не рабочий стол.
/// `Some(vec)` — пути выделенных элементов (возможно, пустой список).
unsafe fn selected_paths(foreground: HWND) -> Option<Vec<PathBuf>> {
    let view = unsafe { find_shell_view(foreground) }.ok()??;
    Some(unsafe { read_selection(&view) }.unwrap_or_default())
}

unsafe fn is_desktop(hwnd: HWND) -> bool {
    let mut buf = [0u16; 32];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    matches!(String::from_utf16_lossy(&buf[..len]).as_str(), "Progman" | "WorkerW")
}

unsafe fn find_shell_view(foreground: HWND) -> windows::core::Result<Option<IShellView>> {
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;

        if is_desktop(foreground) {
            let mut found = 0i32;
            let desktop = VARIANT::from(0i32); // CSIDL_DESKTOP
            let dispatch = windows.FindWindowSW(&desktop, &VARIANT::default(), SWC_DESKTOP, &mut found, SWFO_NEEDDISPATCH)?;
            return view_from_dispatch(&dispatch).map(Some);
        }

        // В Windows 11 у окна может быть несколько вкладок с одним HWND:
        // берём ту, чей вид виден; если определить не удалось — первую подходящую.
        let mut fallback = None;
        for i in 0..windows.Count()? {
            let Ok(dispatch) = windows.Item(&VARIANT::from(i)) else { continue };
            let Ok(app) = dispatch.cast::<windows::Win32::UI::Shell::IWebBrowserApp>() else { continue };
            if app.HWND().map(|h| h.0) != Ok(foreground.0 as isize) {
                continue;
            }
            let Ok(view) = view_from_dispatch(&dispatch) else { continue };
            if view.GetWindow().is_ok_and(|w| IsWindowVisible(w).as_bool()) {
                return Ok(Some(view));
            }
            fallback.get_or_insert(view);
        }
        Ok(fallback)
    }
}

unsafe fn view_from_dispatch(dispatch: &windows::Win32::System::Com::IDispatch) -> windows::core::Result<IShellView> {
    unsafe {
        let provider: IServiceProvider = dispatch.cast()?;
        let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser)?;
        browser.QueryActiveShellView()
    }
}

unsafe fn read_selection(view: &IShellView) -> windows::core::Result<Vec<PathBuf>> {
    unsafe {
        let folder_view: IFolderView2 = view.cast()?;
        let items: IShellItemArray = folder_view.Items(SVGIO_SELECTION)?;
        let mut paths = Vec::new();
        for i in 0..items.GetCount()? {
            let name = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
            paths.push(PathBuf::from(name.to_string().unwrap_or_default()));
            CoTaskMemFree(Some(name.0 as *const _));
        }
        Ok(paths)
    }
}
