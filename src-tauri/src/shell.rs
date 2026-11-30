//! Intégration avec le Shell Windows : fichiers dans le presse-papiers (copier/couper), boîte
//! « Propriétés » et menu contextuel de l'Explorateur.
//!
//! Ces fonctions s'exécutent sur le thread principal (celui de la fenêtre), qui fait tourner la
//! boucle de messages dont les boîtes et menus du Shell ont besoin.

/// Met des fichiers dans le presse-papiers, comme Ctrl+C (ou Ctrl+X avec `cut`) dans l'Explorateur.
#[cfg(windows)]
pub fn copy_files(paths: &[String], cut: bool) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HANDLE, POINT};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::UI::Shell::DROPFILES;

    const CF_HDROP: u32 = 15;
    if paths.is_empty() {
        return Ok(());
    }
    // DROPFILES suivi des chemins UTF-16, chacun terminé par 0, la liste par un 0 de plus.
    let mut list: Vec<u16> = Vec::new();
    for p in paths {
        list.extend(p.encode_utf16());
        list.push(0);
    }
    list.push(0);
    let head = std::mem::size_of::<DROPFILES>();
    let size = head + list.len() * 2;
    let err = |e: windows::core::Error| e.to_string();
    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, size).map_err(err)?;
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            return Err("mémoire indisponible".into());
        }
        let df = DROPFILES { pFiles: head as u32, pt: POINT::default(), fNC: false.into(), fWide: true.into() };
        std::ptr::copy_nonoverlapping(&df as *const DROPFILES as *const u8, ptr, head);
        std::ptr::copy_nonoverlapping(list.as_ptr() as *const u8, ptr.add(head), list.len() * 2);
        let _ = GlobalUnlock(hmem);

        // « Preferred DropEffect » : 1 = copier, 2 = déplacer (couper).
        let effect_hmem = GlobalAlloc(GMEM_MOVEABLE, 4).map_err(err)?;
        let ep = GlobalLock(effect_hmem) as *mut u32;
        if !ep.is_null() {
            *ep = if cut { 2 } else { 1 };
            let _ = GlobalUnlock(effect_hmem);
        }
        let name: Vec<u16> = "Preferred DropEffect".encode_utf16().chain(Some(0)).collect();
        let effect_fmt = RegisterClipboardFormatW(PCWSTR(name.as_ptr()));

        OpenClipboard(None).map_err(err)?;
        let res = (|| {
            EmptyClipboard()?;
            SetClipboardData(CF_HDROP, Some(HANDLE(hmem.0)))?;
            if effect_fmt != 0 {
                SetClipboardData(effect_fmt, Some(HANDLE(effect_hmem.0)))?;
            }
            Ok::<(), windows::core::Error>(())
        })();
        let _ = CloseClipboard();
        res.map_err(err)
    }
}

/// Hors Windows : les chemins, en texte.
#[cfg(not(windows))]
pub fn copy_files(paths: &[String], _cut: bool) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(paths.join("\n"))).map_err(|e| e.to_string())
}

/// Ouvre la boîte « Propriétés » de Windows.
#[cfg(windows)]
pub fn properties(hwnd: isize, path: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::{SHObjectProperties, SHOP_FILEPATH};
    let w: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let ok =
        unsafe { SHObjectProperties(Some(HWND(hwnd as *mut _)), SHOP_FILEPATH, PCWSTR(w.as_ptr()), PCWSTR::null()) };
    if ok.as_bool() {
        Ok(())
    } else {
        Err("Propriétés indisponibles pour cet élément".into())
    }
}

#[cfg(not(windows))]
pub fn properties(_hwnd: isize, _path: &str) -> Result<(), String> {
    Err("Disponible sous Windows uniquement".into())
}

#[cfg(windows)]
mod menu {
    use std::cell::RefCell;

    use windows::core::{Interface, PCSTR, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        DefSubclassProc, IContextMenu, IContextMenu3, ILFindLastID, IShellFolder, RemoveWindowSubclass, SHBindToParent,
        SHParseDisplayName, SetWindowSubclass, CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO,
        CMINVOKECOMMANDINFOEX,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreatePopupMenu, DestroyMenu, GetCursorPos, TrackPopupMenuEx, SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON,
        WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR,
    };

    const CMIC_MASK_UNICODE: u32 = 0x0000_4000;
    const SUBCLASS_ID: usize = 0xF1D;

    thread_local! {
        /// Menu affiché : reçoit les messages de ses sous-menus (« Envoyer vers », « Ouvrir avec »…).
        static ACTIVE: RefCell<Option<IContextMenu3>> = const { RefCell::new(None) };
    }

    unsafe extern "system" fn subclass(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        if matches!(msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
            let handled = ACTIVE.with(|a| {
                a.borrow().as_ref().map(|cm| {
                    let mut res = LRESULT(0);
                    let ok = unsafe { cm.HandleMenuMsg2(msg, wparam, lparam, Some(&mut res as *mut LRESULT)) }.is_ok();
                    (ok, res)
                })
            });
            if let Some((true, res)) = handled {
                return res;
            }
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    struct Pidls(Vec<*mut ITEMIDLIST>);

    impl Drop for Pidls {
        fn drop(&mut self) {
            for p in &self.0 {
                unsafe { CoTaskMemFree(Some(*p as *const _)) };
            }
        }
    }

    /// Affiche le menu contextuel de l'Explorateur pour des éléments d'un même dossier, au curseur.
    pub fn show(hwnd: isize, paths: &[String]) -> Result<(), String> {
        let hwnd = HWND(hwnd as *mut _);
        let err = |e: windows::core::Error| e.to_string();
        unsafe {
            let mut pidls = Pidls(Vec::new());
            for p in paths {
                let w: Vec<u16> = p.encode_utf16().chain(Some(0)).collect();
                let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
                SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).map_err(err)?;
                pidls.0.push(pidl);
            }
            let first = *pidls.0.first().ok_or("aucun élément")?;
            let folder: IShellFolder = SHBindToParent(first, None).map_err(err)?;
            let children: Vec<*const ITEMIDLIST> = pidls.0.iter().map(|p| ILFindLastID(*p) as *const _).collect();
            let cm: IContextMenu = folder.GetUIObjectOf(hwnd, &children, None).map_err(err)?;
            let menu = CreatePopupMenu().map_err(err)?;
            cm.QueryContextMenu(menu, 0, 1, 0x7FFF, CMF_NORMAL).ok().map_err(err)?;
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            ACTIVE.with(|a| *a.borrow_mut() = cm.cast::<IContextMenu3>().ok());
            let _ = SetWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID, 0);
            let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, pt.x, pt.y, hwnd, None);
            let _ = RemoveWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID);
            ACTIVE.with(|a| *a.borrow_mut() = None);
            let res = if cmd.0 > 0 {
                let id = (cmd.0 - 1) as usize;
                let mut info: CMINVOKECOMMANDINFOEX = std::mem::zeroed();
                info.cbSize = std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32;
                info.fMask = CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE;
                info.hwnd = hwnd;
                // Identifiant de commande passé à la place du verbe (MAKEINTRESOURCE).
                info.lpVerb = PCSTR(id as *const u8);
                info.lpVerbW = PCWSTR(id as *const u16);
                info.nShow = SW_SHOWNORMAL.0;
                info.ptInvoke = pt;
                cm.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO).map_err(err)
            } else {
                Ok(())
            };
            let _ = DestroyMenu(menu);
            res
        }
    }
}

/// Menu contextuel de l'Explorateur (« Plus d'options »).
#[cfg(windows)]
pub fn context_menu(hwnd: isize, paths: &[String]) -> Result<(), String> {
    menu::show(hwnd, paths)
}

#[cfg(not(windows))]
pub fn context_menu(_hwnd: isize, _paths: &[String]) -> Result<(), String> {
    Err("Disponible sous Windows uniquement".into())
}
