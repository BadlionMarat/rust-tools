use anyhow::{Result, bail};
use std::env;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RegCloseKey, RegCreateKeyW, RegDeleteTreeW,
    RegOpenKeyW, RegSetValueExW,
};
use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

const PACK_TARGETS: &[&str] = &[
    r"Software\Classes\*\shell",
    r"Software\Classes\Directory\shell",
];
const ARCHIVE_EXTS: &[&str] = &[".zip", ".7z", ".zst", ".tzst"];
const ECF_SEPARATORBEFORE: u32 = 0x20;

fn notify_shell_assoc_changed() {
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            std::ptr::null(),
            std::ptr::null(),
        );
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn set_named_sz(subkey: &str, name: Option<&str>, value: &str) -> Result<()> {
    let wide_sub = to_wide(subkey);
    let wide_name = name.map(to_wide);
    let wide_val = to_wide(value);
    let mut hkey: HKEY = std::ptr::null_mut();
    unsafe {
        let rc = RegCreateKeyW(HKEY_CURRENT_USER, wide_sub.as_ptr(), &mut hkey);
        if rc != ERROR_SUCCESS {
            bail!("RegCreateKeyW failed for HKCU\\{subkey} (error {rc})");
        }
        let name_ptr = wide_name
            .as_ref()
            .map_or(std::ptr::null(), |v| v.as_ptr());
        let rc2 = RegSetValueExW(
            hkey,
            name_ptr,
            0,
            REG_SZ,
            wide_val.as_ptr() as *const u8,
            (wide_val.len() * 2) as u32,
        );
        RegCloseKey(hkey);
        if rc2 != ERROR_SUCCESS {
            bail!("RegSetValueExW failed for HKCU\\{subkey} (error {rc2})");
        }
    }
    Ok(())
}

fn set_named_dword(subkey: &str, name: &str, value: u32) -> Result<()> {
    let wide_sub = to_wide(subkey);
    let wide_name = to_wide(name);
    let bytes = value.to_le_bytes();
    let mut hkey: HKEY = std::ptr::null_mut();
    unsafe {
        let rc = RegCreateKeyW(HKEY_CURRENT_USER, wide_sub.as_ptr(), &mut hkey);
        if rc != ERROR_SUCCESS {
            bail!("RegCreateKeyW failed for HKCU\\{subkey} (error {rc})");
        }
        let rc2 = RegSetValueExW(
            hkey,
            wide_name.as_ptr(),
            0,
            REG_DWORD,
            bytes.as_ptr(),
            bytes.len() as u32,
        );
        RegCloseKey(hkey);
        if rc2 != ERROR_SUCCESS {
            bail!("RegSetValueExW(DWORD) failed for HKCU\\{subkey} (error {rc2})");
        }
    }
    Ok(())
}

fn set_default_value(subkey: &str, value: &str) -> Result<()> {
    set_named_sz(subkey, None, value)
}

fn add_submenu_item(
    parent_shell: &str,
    id: &str,
    label: &str,
    command: &str,
    separator_before: bool,
) -> Result<()> {
    let key = format!(r"{parent_shell}\{id}");
    set_named_sz(&key, Some("MUIVerb"), label)?;
    if separator_before {
        set_named_dword(&key, "CommandFlags", ECF_SEPARATORBEFORE)?;
    }
    set_default_value(&format!(r"{key}\command"), command)?;
    Ok(())
}

fn delete_tree(subkey: &str) -> Result<()> {
    let wide_sub = to_wide(subkey);
    unsafe {
        let rc = RegDeleteTreeW(HKEY_CURRENT_USER, wide_sub.as_ptr());
        if rc != ERROR_SUCCESS && rc != ERROR_FILE_NOT_FOUND {
            bail!("RegDeleteTreeW failed for HKCU\\{subkey} (error {rc})");
        }
    }
    Ok(())
}

pub fn is_installed() -> bool {
    let wide = to_wide(r"Software\Classes\Directory\shell\UltraPack");
    let mut hkey: HKEY = std::ptr::null_mut();
    unsafe {
        let rc = RegOpenKeyW(HKEY_CURRENT_USER, wide.as_ptr(), &mut hkey);
        if rc == ERROR_SUCCESS {
            RegCloseKey(hkey);
            true
        } else {
            false
        }
    }
}

pub fn install() -> Result<()> {
    // Clean up any legacy flat entries or prior submenu definitions first
    let _ = uninstall();

    let exe = env::current_exe()?;
    let exe_str = exe.to_string_lossy();
    let exe_icon = format!("\"{exe_str}\",0");

    for base in PACK_TARGETS {
        let root = format!(r"{base}\UltraPack");
        set_named_sz(&root, Some("MUIVerb"), "Сжать с UltraPack")?;
        // Empty SubCommands tells Windows Explorer to populate flyout from `\shell\*` subkeys
        set_named_sz(&root, Some("SubCommands"), "")?;
        set_named_sz(&root, Some("Icon"), &exe_icon)?;

        let sub = format!(r"{root}\shell");
        add_submenu_item(
            &sub,
            "01_best",
            "Сжать в лучший вариант (.7z)",
            &format!("\"{exe_str}\" pack \"%1\" --format 7z --level balanced"),
            false,
        )?;
        add_submenu_item(
            &sub,
            "02_zip",
            "Сжать в .zip (откроется везде)",
            &format!("\"{exe_str}\" pack \"%1\" --format zip --level balanced"),
            false,
        )?;
        add_submenu_item(
            &sub,
            "03_zip_fast",
            "Сжать в .zip (быстро)",
            &format!("\"{exe_str}\" pack \"%1\" --format zip --level fast"),
            false,
        )?;
        add_submenu_item(
            &sub,
            "04_7z_max",
            "Сжать в .7z (максимум)",
            &format!("\"{exe_str}\" pack \"%1\" --format 7z --level max"),
            false,
        )?;
        add_submenu_item(
            &sub,
            "05_tarzst",
            "Сжать в .tar.zst (быстрый solid)",
            &format!("\"{exe_str}\" pack \"%1\" --format tar.zst --level balanced"),
            false,
        )?;
        add_submenu_item(
            &sub,
            "06_gui",
            "Открыть в UltraPack…",
            &format!("\"{exe_str}\" gui \"%1\""),
            true,
        )?;
    }

    for ext in ARCHIVE_EXTS {
        let root = format!(r"Software\Classes\SystemFileAssociations\{ext}\shell\UltraPackArchive");
        set_named_sz(&root, Some("MUIVerb"), "UltraPack (архив)")?;
        set_named_sz(&root, Some("SubCommands"), "")?;
        set_named_sz(&root, Some("Icon"), &exe_icon)?;

        let sub = format!(r"{root}\shell");
        add_submenu_item(
            &sub,
            "01_unpack",
            "Распаковать здесь",
            &format!("\"{exe_str}\" unpack \"%1\""),
            false,
        )?;
        add_submenu_item(
            &sub,
            "02_gui",
            "Открыть в UltraPack (просмотр)…",
            &format!("\"{exe_str}\" gui \"%1\""),
            false,
        )?;
        add_submenu_item(
            &sub,
            "03_test",
            "Проверить целостность",
            &format!("\"{exe_str}\" test \"%1\""),
            false,
        )?;
    }

    notify_shell_assoc_changed();
    println!("Cascading context menu installed in HKCU for {exe_str}.");
    Ok(())
}

pub fn uninstall() -> Result<()> {
    for base in PACK_TARGETS {
        delete_tree(&format!(r"{base}\UltraPack"))?;
        delete_tree(&format!(r"{base}\UltraPackZip"))?;
        delete_tree(&format!(r"{base}\UltraPack7z"))?;
    }
    for ext in ARCHIVE_EXTS {
        delete_tree(&format!(
            r"Software\Classes\SystemFileAssociations\{ext}\shell\UltraPackArchive"
        ))?;
        delete_tree(&format!(
            r"Software\Classes\SystemFileAssociations\{ext}\shell\UltraPackUnpack"
        ))?;
    }
    notify_shell_assoc_changed();
    println!("Context menu entries removed from HKCU.");
    Ok(())
}
