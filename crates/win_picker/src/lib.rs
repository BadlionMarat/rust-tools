#![allow(non_snake_case)]

use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{HWND, S_FALSE, S_OK};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows_sys::Win32::UI::Shell::{
    FDAP, FILEOPENDIALOGOPTIONS, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
    FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, SIGDN, SIGDN_FILESYSPATH,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows_sys::core::{GUID, HRESULT, PCWSTR, PWSTR};

const HRESULT_CANCELLED: HRESULT = 0x8007_04C7u32 as i32; // HRESULT_FROM_WIN32(ERROR_CANCELLED)

const IID_ICLASS_FACTORY: GUID = GUID {
    data1: 0x0000_0001,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

const CLSID_FILE_OPEN_DIALOG: GUID = GUID {
    data1: 0xDC1C_5A9C,
    data2: 0xE88A,
    data3: 0x4dde,
    data4: [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7],
};

const CLSID_FILE_SAVE_DIALOG: GUID = GUID {
    data1: 0xC0B4_E2F3,
    data2: 0xBA21,
    data3: 0x4773,
    data4: [0x8D, 0xBA, 0x33, 0x5E, 0xC9, 0x46, 0xEB, 0x8B],
};

const IID_IFILE_OPEN_DIALOG: GUID = GUID {
    data1: 0xd57c_7288,
    data2: 0xd4ad,
    data3: 0x4768,
    data4: [0xbe, 0x02, 0x9d, 0x96, 0x95, 0x32, 0xd9, 0x60],
};

const IID_IFILE_SAVE_DIALOG: GUID = GUID {
    data1: 0x84bc_cd23,
    data2: 0x5fde,
    data3: 0x4cdb,
    data4: [0xae, 0xa4, 0xaf, 0x64, 0xb8, 0x3d, 0x78, 0xab],
};

type DllGetClassObjectFn =
    unsafe extern "system" fn(rclsid: *const GUID, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT;

#[repr(C)]
struct Interface<T> {
    vtable: *mut T,
}

impl<T> Interface<T> {
    #[inline]
    fn vtbl(&self) -> &T {
        unsafe { &*self.vtable }
    }
}

#[repr(C)]
struct IUnknownV {
    QueryInterface: usize,
    AddRef: usize,
    Release: unsafe extern "system" fn(this: *mut c_void) -> u32,
}

#[repr(C)]
struct IClassFactoryV {
    base: IUnknownV,
    CreateInstance: unsafe extern "system" fn(
        this: *mut c_void,
        pUnkOuter: *mut c_void,
        riid: *const GUID,
        ppvObject: *mut *mut c_void,
    ) -> HRESULT,
    LockServer: usize,
}

#[repr(C)]
struct IShellItemV {
    base: IUnknownV,
    BindToHandler: usize,
    GetParent: usize,
    GetDisplayName: unsafe extern "system" fn(
        this: *mut c_void,
        sigdnname: SIGDN,
        ppszname: *mut PWSTR,
    ) -> HRESULT,
    GetAttributes: usize,
    Compare: usize,
}

#[repr(C)]
struct IShellItemArrayV {
    base: IUnknownV,
    BindToHandler: usize,
    GetPropertyStore: usize,
    GetPropertyDescriptionList: usize,
    GetAttributes: usize,
    GetCount: unsafe extern "system" fn(this: *mut c_void, pdwnumitems: *mut u32) -> HRESULT,
    GetItemAt: unsafe extern "system" fn(
        this: *mut c_void,
        dwindex: u32,
        ppsi: *mut *mut Interface<IShellItemV>,
    ) -> HRESULT,
    EnumItems: usize,
}

#[repr(C)]
struct IModalWindowV {
    base: IUnknownV,
    Show: unsafe extern "system" fn(this: *mut c_void, owner: HWND) -> HRESULT,
}

#[repr(C)]
struct IFileDialogV {
    base: IModalWindowV,
    SetFileTypes: unsafe extern "system" fn(
        this: *mut c_void,
        cfiletypes: u32,
        rgfilterspec: *const COMDLG_FILTERSPEC,
    ) -> HRESULT,
    SetFileTypeIndex: usize,
    GetFileTypeIndex: usize,
    Advise: usize,
    Unadvise: usize,
    SetOptions:
        unsafe extern "system" fn(this: *mut c_void, fos: FILEOPENDIALOGOPTIONS) -> HRESULT,
    GetOptions:
        unsafe extern "system" fn(this: *mut c_void, pfos: *mut FILEOPENDIALOGOPTIONS) -> HRESULT,
    SetDefaultFolder: usize,
    SetFolder: usize,
    GetFolder: usize,
    GetCurrentSelection: usize,
    SetFileName: unsafe extern "system" fn(this: *mut c_void, pszname: PCWSTR) -> HRESULT,
    GetFileName: usize,
    SetTitle: unsafe extern "system" fn(this: *mut c_void, psztitle: PCWSTR) -> HRESULT,
    SetOkButtonLabel: usize,
    SetFileNameLabel: usize,
    GetResult: unsafe extern "system" fn(
        this: *mut c_void,
        ppsi: *mut *mut Interface<IShellItemV>,
    ) -> HRESULT,
    AddPlace: unsafe extern "system" fn(
        this: *mut c_void,
        psi: *mut c_void,
        fdap: FDAP,
    ) -> HRESULT,
    SetDefaultExtension:
        unsafe extern "system" fn(this: *mut c_void, pszdefaultextension: PCWSTR) -> HRESULT,
    Close: usize,
    SetClientGuid: usize,
    ClearClientData: usize,
    SetFilter: usize,
}

#[repr(C)]
struct IFileOpenDialogV {
    base: IFileDialogV,
    GetResults: unsafe extern "system" fn(
        this: *mut c_void,
        ppenum: *mut *mut Interface<IShellItemArrayV>,
    ) -> HRESULT,
    GetSelectedItems: usize,
}

#[inline]
unsafe fn com_release(ptr: *mut c_void) {
    if !ptr.is_null() {
        let unk = ptr as *mut Interface<IUnknownV>;
        unsafe {
            ((*unk).vtbl().Release)(ptr);
        }
    }
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init_sta() -> Self {
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        Self {
            should_uninit: hr == S_OK || hr == S_FALSE,
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

struct ComPtr {
    raw: *mut c_void,
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        unsafe { com_release(self.raw) };
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn to_wide_path(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

unsafe fn read_pwstr(ptr: PWSTR) -> String {
    let mut len = 0usize;
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        String::from_utf16_lossy(slice)
    }
}

unsafe fn shell_item_path(item: *mut Interface<IShellItemV>) -> Result<PathBuf, HRESULT> {
    let mut p_name: PWSTR = std::ptr::null_mut();
    let hr = unsafe { ((*item).vtbl().GetDisplayName)(item.cast(), SIGDN_FILESYSPATH, &mut p_name) };
    if hr < 0 || p_name.is_null() {
        return Err(if hr < 0 { hr } else { -1 });
    }
    let s = unsafe { read_pwstr(p_name) };
    unsafe { CoTaskMemFree(p_name.cast()) };
    Ok(PathBuf::from(s))
}

pub fn find_rustyfiles_dialog_dll() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let p = PathBuf::from(local)
        .join("rustyfiles")
        .join("current")
        .join("rustyfiles_dialog.dll");
    p.is_file().then_some(p)
}

pub fn find_rustyfiles_exe() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let base = PathBuf::from(local).join("rustyfiles");
    for rel in [Path::new("current").join("rustyfiles.exe"), PathBuf::from("rustyfiles.exe")] {
        let candidate = base.join(rel);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn load_dll_get_class_object() -> Option<DllGetClassObjectFn> {
    static FN_PTR: OnceLock<Option<usize>> = OnceLock::new();
    let raw = (*FN_PTR.get_or_init(|| {
        let dll_path = find_rustyfiles_dialog_dll()?;
        let wide = to_wide_path(&dll_path);
        unsafe {
            let hmod = LoadLibraryW(wide.as_ptr());
            if hmod.is_null() {
                return None;
            }
            let proc = GetProcAddress(hmod, b"DllGetClassObject\0".as_ptr())?;
            Some(proc as usize)
        }
    }))?;
    Some(unsafe { std::mem::transmute::<usize, DllGetClassObjectFn>(raw) })
}

fn create_rustyfiles_dialog(clsid: &GUID, iid: &GUID) -> Result<ComPtr, HRESULT> {
    let get_class_obj = load_dll_get_class_object().ok_or(-1)?;
    let mut factory_raw: *mut c_void = std::ptr::null_mut();
    let hr = unsafe { get_class_obj(clsid, &IID_ICLASS_FACTORY, &mut factory_raw) };
    if hr < 0 || factory_raw.is_null() {
        return Err(if hr < 0 { hr } else { -1 });
    }
    let factory = ComPtr { raw: factory_raw };
    let factory_itf = factory.raw as *mut Interface<IClassFactoryV>;

    let mut dlg_raw: *mut c_void = std::ptr::null_mut();
    let hr2 = unsafe {
        ((*factory_itf).vtbl().CreateInstance)(factory.raw, std::ptr::null_mut(), iid, &mut dlg_raw)
    };
    if hr2 < 0 || dlg_raw.is_null() {
        return Err(if hr2 < 0 { hr2 } else { -1 });
    }
    Ok(ComPtr { raw: dlg_raw })
}

fn apply_filter(dlg: *mut Interface<IFileDialogV>, filter_name: Option<&str>, exts: &[&str]) {
    if exts.is_empty() {
        return;
    }
    let pattern = exts
        .iter()
        .map(|e| format!("*.{}", e.trim_start_matches('.')))
        .collect::<Vec<_>>()
        .join(";");
    let name_w = to_wide(filter_name.unwrap_or("Файлы"));
    let pat_w = to_wide(&pattern);
    let spec = COMDLG_FILTERSPEC {
        pszName: name_w.as_ptr(),
        pszSpec: pat_w.as_ptr(),
    };
    unsafe {
        let _ = ((*dlg).vtbl().SetFileTypes)(dlg.cast(), 1, &spec);
    }
}

/// Returns `Ok(Some(paths))` on selection, `Ok(None)` if user pressed Cancel,
/// or `Err(_)` only if `rustyfiles_dialog.dll` could not be loaded/invoked.
fn rustyfiles_open_dialog(
    options_mask: FILEOPENDIALOGOPTIONS,
    multi: bool,
    filter_name: Option<&str>,
    exts: &[&str],
) -> Result<Option<Vec<PathBuf>>, ()> {
    let _com = ComGuard::init_sta();
    let dlg_guard = create_rustyfiles_dialog(&CLSID_FILE_OPEN_DIALOG, &IID_IFILE_OPEN_DIALOG)
        .map_err(|_| ())?;
    let dlg = dlg_guard.raw as *mut Interface<IFileDialogV>;

    unsafe {
        let mut cur_opts: FILEOPENDIALOGOPTIONS = 0;
        let _ = ((*dlg).vtbl().GetOptions)(dlg.cast(), &mut cur_opts);
        let hr = ((*dlg).vtbl().SetOptions)(dlg.cast(), cur_opts | options_mask);
        if hr < 0 {
            return Err(());
        }
        apply_filter(dlg, filter_name, exts);

        let owner = GetForegroundWindow();
        let show_hr = ((*dlg).vtbl().base.Show)(dlg.cast(), owner);
        if show_hr == HRESULT_CANCELLED {
            return Ok(None);
        }
        if show_hr < 0 {
            return Err(());
        }

        if multi {
            let open_dlg = dlg_guard.raw as *mut Interface<IFileOpenDialogV>;
            let mut arr_raw: *mut Interface<IShellItemArrayV> = std::ptr::null_mut();
            let hr_arr = ((*open_dlg).vtbl().GetResults)(open_dlg.cast(), &mut arr_raw);
            if hr_arr < 0 || arr_raw.is_null() {
                return Err(());
            }
            let _arr_guard = ComPtr { raw: arr_raw.cast() };
            let mut count = 0u32;
            let hr_cnt = ((*arr_raw).vtbl().GetCount)(arr_raw.cast(), &mut count);
            if hr_cnt < 0 {
                return Err(());
            }
            let mut out = Vec::with_capacity(count as usize);
            for idx in 0..count {
                let mut item: *mut Interface<IShellItemV> = std::ptr::null_mut();
                if ((*arr_raw).vtbl().GetItemAt)(arr_raw.cast(), idx, &mut item) >= 0
                    && !item.is_null()
                {
                    let _item_guard = ComPtr { raw: item.cast() };
                    if let Ok(p) = shell_item_path(item) {
                        out.push(p);
                    }
                }
            }
            Ok(if out.is_empty() { None } else { Some(out) })
        } else {
            let mut item: *mut Interface<IShellItemV> = std::ptr::null_mut();
            let hr_res = ((*dlg).vtbl().GetResult)(dlg.cast(), &mut item);
            if hr_res < 0 || item.is_null() {
                return Err(());
            }
            let _item_guard = ComPtr { raw: item.cast() };
            let p = shell_item_path(item).map_err(|_| ())?;
            Ok(Some(vec![p]))
        }
    }
}

fn rustyfiles_save_dialog(
    default_name: Option<&str>,
    filter_name: Option<&str>,
    exts: &[&str],
) -> Result<Option<PathBuf>, ()> {
    let _com = ComGuard::init_sta();
    let dlg_guard = create_rustyfiles_dialog(&CLSID_FILE_SAVE_DIALOG, &IID_IFILE_SAVE_DIALOG)
        .map_err(|_| ())?;
    let dlg = dlg_guard.raw as *mut Interface<IFileDialogV>;

    unsafe {
        let mut cur_opts: FILEOPENDIALOGOPTIONS = 0;
        let _ = ((*dlg).vtbl().GetOptions)(dlg.cast(), &mut cur_opts);
        let hr = ((*dlg).vtbl().SetOptions)(
            dlg.cast(),
            cur_opts | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM,
        );
        if hr < 0 {
            return Err(());
        }
        apply_filter(dlg, filter_name, exts);
        if let Some(first_ext) = exts.first() {
            let ext_w = to_wide(first_ext.trim_start_matches('.'));
            let _ = ((*dlg).vtbl().SetDefaultExtension)(dlg.cast(), ext_w.as_ptr());
        }
        if let Some(name) = default_name {
            let name_w = to_wide(name);
            let _ = ((*dlg).vtbl().SetFileName)(dlg.cast(), name_w.as_ptr());
        }

        let owner = GetForegroundWindow();
        let show_hr = ((*dlg).vtbl().base.Show)(dlg.cast(), owner);
        if show_hr == HRESULT_CANCELLED {
            return Ok(None);
        }
        if show_hr < 0 {
            return Err(());
        }

        let mut item: *mut Interface<IShellItemV> = std::ptr::null_mut();
        let hr_res = ((*dlg).vtbl().GetResult)(dlg.cast(), &mut item);
        if hr_res < 0 || item.is_null() {
            return Err(());
        }
        let _item_guard = ComPtr { raw: item.cast() };
        let p = shell_item_path(item).map_err(|_| ())?;
        Ok(Some(p))
    }
}

pub fn pick_folder() -> Option<PathBuf> {
    match rustyfiles_open_dialog(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM, false, None, &[]) {
        Ok(opt) => opt.and_then(|mut v| v.pop()),
        Err(()) => rfd::FileDialog::new().pick_folder(),
    }
}

pub fn pick_file(filter_name: Option<&str>, exts: &[&str]) -> Option<PathBuf> {
    match rustyfiles_open_dialog(FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST, false, filter_name, exts) {
        Ok(opt) => opt.and_then(|mut v| v.pop()),
        Err(()) => {
            let mut dlg = rfd::FileDialog::new();
            if !exts.is_empty() {
                dlg = dlg.add_filter(filter_name.unwrap_or("Файлы"), exts);
            }
            dlg.pick_file()
        }
    }
}

pub fn pick_files(filter_name: Option<&str>, exts: &[&str]) -> Option<Vec<PathBuf>> {
    match rustyfiles_open_dialog(
        FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST,
        true,
        filter_name,
        exts,
    ) {
        Ok(opt) => opt,
        Err(()) => {
            let mut dlg = rfd::FileDialog::new();
            if !exts.is_empty() {
                dlg = dlg.add_filter(filter_name.unwrap_or("Файлы"), exts);
            }
            dlg.pick_files()
        }
    }
}

pub fn save_file(
    default_name: Option<&str>,
    filter_name: Option<&str>,
    exts: &[&str],
) -> Option<PathBuf> {
    match rustyfiles_save_dialog(default_name, filter_name, exts) {
        Ok(opt) => opt,
        Err(()) => {
            let mut dlg = rfd::FileDialog::new();
            if let Some(n) = default_name {
                dlg = dlg.set_file_name(n);
            }
            if !exts.is_empty() {
                dlg = dlg.add_filter(filter_name.unwrap_or("Файлы"), exts);
            }
            dlg.save_file()
        }
    }
}

pub fn strip_verbatim(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix("\\\\?\\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

pub fn reveal_in_file_manager(path: &Path) {
    let clean = strip_verbatim(&std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
    if let Some(rf) = find_rustyfiles_exe() {
        let mut cmd = Command::new(rf);
        if clean.is_dir() {
            cmd.arg(&clean);
        } else {
            cmd.args(["--select"]).arg(&clean);
        }
        if cmd.spawn().is_ok() {
            return;
        }
    }
    if clean.is_dir() {
        let _ = Command::new("explorer.exe").arg(&clean).spawn();
    } else {
        let _ = Command::new("explorer.exe")
            .arg(format!("/select,{}", clean.display()))
            .spawn();
    }
}

pub fn open_file_default(path: &Path) {
    let clean = strip_verbatim(&std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
    let _ = Command::new("explorer.exe").arg(&clean).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rustyfiles_dialog_com_instantiation() {
        if find_rustyfiles_dialog_dll().is_none() {
            return;
        }
        let _com = ComGuard::init_sta();

        let open = create_rustyfiles_dialog(&CLSID_FILE_OPEN_DIALOG, &IID_IFILE_OPEN_DIALOG)
            .expect("CLSID_FileOpenDialog should instantiate from rustyfiles_dialog.dll");
        let open_dlg = open.raw as *mut Interface<IFileDialogV>;
        unsafe {
            let mut opts: FILEOPENDIALOGOPTIONS = 0;
            let hr_get = ((*open_dlg).vtbl().GetOptions)(open_dlg.cast(), &mut opts);
            assert!(hr_get >= 0, "GetOptions failed: {hr_get:#x}");
            let hr_set = ((*open_dlg).vtbl().SetOptions)(
                open_dlg.cast(),
                opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM,
            );
            assert!(hr_set >= 0, "SetOptions(FOS_PICKFOLDERS) failed: {hr_set:#x}");
        }

        let save = create_rustyfiles_dialog(&CLSID_FILE_SAVE_DIALOG, &IID_IFILE_SAVE_DIALOG)
            .expect("CLSID_FileSaveDialog should instantiate from rustyfiles_dialog.dll");
        let save_dlg = save.raw as *mut Interface<IFileDialogV>;
        unsafe {
            let mut opts: FILEOPENDIALOGOPTIONS = 0;
            let hr_get = ((*save_dlg).vtbl().GetOptions)(save_dlg.cast(), &mut opts);
            assert!(hr_get >= 0, "Save GetOptions failed: {hr_get:#x}");
            let hr_set = ((*save_dlg).vtbl().SetOptions)(
                save_dlg.cast(),
                opts | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM,
            );
            assert!(hr_set >= 0, "Save SetOptions failed: {hr_set:#x}");
        }
    }
}
