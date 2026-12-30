//! Where is WoW? The usual folder and the registry know, everything else the player has to show.
//! Every version of the game has its own folder in there, such as `_forever_`.

use std::path::{Path, PathBuf};

const USUAL: &str = r"C:\Program Files (x86)\World of Warcraft";

/// All installed versions of the game
pub fn find() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    for folder in std::iter::once(PathBuf::from(USUAL)).chain(registry_places()).flat_map(|place| inside(&place)) {
        if !found.iter().any(|known| key(known) == key(&folder)) {
            found.push(folder);
        }
    }
    found
}

/// The folder of the game for what someone has chosen: the folder itself, one inside, or the WoW folder with `version` in it
pub fn game(chosen: &Path, version: &str) -> Option<PathBuf> {
    let below = chosen.join(version);
    if is_game(&below) {
        return Some(below);
    }
    chosen.ancestors().take(4).find(|folder| is_game(folder)).map(Into::into)
}

/// All versions of the game around a folder that someone has chosen: the WoW folder, one version, or a folder in it
pub fn versions(chosen: &Path) -> Vec<PathBuf> {
    chosen.ancestors().take(5).map(inside).find(|found| !found.is_empty()).unwrap_or_else(|| game(chosen, "").into_iter().collect())
}

fn is_game(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|files| {
        files.flatten().any(|file| {
            let name = file.file_name().to_string_lossy().to_lowercase();
            name.starts_with("wow") && name.ends_with(".exe")
        })
    })
}

/// All versions of the game in a WoW folder
fn inside(place: &Path) -> Vec<PathBuf> {
    let own = |folder: &PathBuf| folder.file_name().is_some_and(|name| {
        let name = name.to_string_lossy();
        name.len() > 2 && name.starts_with('_') && name.ends_with('_')
    });
    let folders = std::fs::read_dir(place).into_iter().flatten().flatten().map(|found| found.path());
    folders.filter(|folder| own(folder) && is_game(folder)).collect()
}

/// The same for the same folder, also through a link or with other capital letters
pub fn key(folder: &Path) -> String {
    let real = folder.canonicalize().unwrap_or_else(|_| folder.into());
    let text = real.to_string_lossy().to_lowercase();
    text.trim_start_matches(r"\\?\").trim_end_matches('\\').into()
}

pub fn addons(game: &Path) -> PathBuf {
    game.join("Interface").join("AddOns")
}

/// WoW folders in the registry. Some entries name the WoW folder, others one version in it.
fn registry_places() -> Vec<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    const PLACES: [(HKEY, &str, &str); 6] = [
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Blizzard Entertainment\World of Warcraft", "InstallPath"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Blizzard Entertainment\World of Warcraft", "InstallPath"),
        (HKEY_CURRENT_USER, r"SOFTWARE\Blizzard Entertainment\World of Warcraft", "InstallPath"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\World of Warcraft Forever", "InstallLocation"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\World of Warcraft Classic", "InstallLocation"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\World of Warcraft", "InstallLocation"),
    ];
    let found = PLACES.iter().filter_map(|(root, key, name)| registry(*root, key, name));
    found.flat_map(|path| [Some(path.clone()), path.parent().map(Into::into)]).flatten().collect()
}

fn registry(root: windows_sys::Win32::System::Registry::HKEY, key: &str, name: &str) -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (mut buffer, mut size) = ([0u16; 1024], 2048u32);
    let result = unsafe {
        RegGetValueW(root, wide(key).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size)
    };
    let text = String::from_utf16_lossy(&buffer[..buffer.iter().position(|c| *c == 0)?]);
    (result == 0 && !text.is_empty()).then(|| text.into())
}

/// The number of the installed game as in a .toc: 1.60.1 is 16001
pub fn interface(game: &Path) -> Option<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};
    let program = |name: String| ["wow.exe", "wowt.exe", "wowb.exe", "wowclassic.exe", "wowclassict.exe", "wowclassicb.exe"].contains(&name.as_str());
    let file = std::fs::read_dir(game).ok()?.flatten().find(|file| program(file.file_name().to_string_lossy().to_lowercase()))?.path();
    let file: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    let packed = unsafe {
        let size = GetFileVersionInfoSizeW(file.as_ptr(), std::ptr::null_mut());
        let mut data = vec![0u32; (size as usize).div_ceil(4)];
        if size == 0 || GetFileVersionInfoW(file.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let (mut info, mut length) = (std::ptr::null_mut(), 0);
        if VerQueryValueW(data.as_ptr().cast(), [b'\\' as u16, 0].as_ptr(), &mut info, &mut length) == 0 || (length as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>() {
            return None;
        }
        (*info.cast::<VS_FIXEDFILEINFO>()).dwFileVersionMS
    };
    (packed >> 16 >= 100).then_some((packed >> 16) * 100 + (packed & 0xFFFF)) // Blizzard packs 12.1.5 as 1201.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_every_version() {
        let home = tempfile::tempdir().unwrap();
        let wow = home.path().join("WoW");
        for name in ["_forever_", "_retail_", "_empty_", "Data"] {
            fs::create_dir_all(wow.join(name).join("Interface/AddOns")).unwrap();
        }
        fs::write(wow.join("_forever_/WowT.exe"), "").unwrap();
        fs::write(wow.join("_retail_/Wow.exe"), "").unwrap();
        assert_eq!(inside(&wow), [wow.join("_forever_"), wow.join("_retail_")]);
        assert!(inside(&home.path().join("missing")).is_empty());
        assert_eq!(key(&wow.join("_forever_")), key(&wow.join("_FOREVER_").join(".")));
        for chosen in [wow.clone(), wow.join("_forever_"), addons(&wow.join("_forever_"))] {
            assert_eq!(game(&chosen, "_forever_"), Some(wow.join("_forever_")), "{chosen:?}");
        }
        assert_eq!(game(&wow.join("_retail_"), "_forever_"), Some(wow.join("_retail_")), "another version only when someone chooses it");
        assert_eq!(game(home.path(), "_forever_"), None);
        for chosen in [wow.clone(), wow.join("_retail_"), addons(&wow.join("_forever_"))] {
            assert_eq!(versions(&chosen), [wow.join("_forever_"), wow.join("_retail_")], "{chosen:?}");
        }
        assert!(versions(home.path()).is_empty());
        assert_eq!(interface(&wow.join("_retail_")), None);
    }

    #[test]
    fn reads_the_registry() {
        use windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE;
        let windows = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        assert!(registry(HKEY_LOCAL_MACHINE, windows, "SystemRoot").unwrap().is_dir());
        assert_eq!(registry(HKEY_LOCAL_MACHINE, windows, "DoesNotExist"), None);
    }
}
