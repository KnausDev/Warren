//! The programs installed on this PC, as the Start menu lists them, so the
//! user picks one instead of guessing its command.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::{env, fs};

use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
    STGM_READ,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, IShellLinkW, SHCreateItemFromParsingName, SIGDN,
    SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, ShellLink,
};
use windows::core::{HSTRING, Interface};

/// A program from a Start menu shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledApp {
    /// The shortcut's name, e.g. "Zed".
    pub name: String,
    /// Full path of the program.
    pub program: String,
    /// The shortcut's arguments, as one string.
    pub arguments: String,
}

/// Every program the Start menu lists, sorted by name. Uninstallers and
/// shortcuts to documents or websites are left out. Takes a moment, so call
/// it off the UI thread.
pub fn installed_apps() -> Vec<InstalledApp> {
    let mut shortcuts = Vec::new();
    for root in start_menus() {
        collect_shortcuts(&root, &mut shortcuts, 0);
    }
    // SAFETY: plain COM calls with owned arguments. A thread that already
    // joined COM in another mode gets an error, and COM still works on it.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let mut seen = BTreeSet::new();
    let mut apps: Vec<InstalledApp> = shortcuts
        .iter()
        .filter_map(|path| read_shortcut(path))
        .filter(|app| {
            let key = (app.program.to_lowercase(), app.arguments.to_lowercase());
            seen.insert(key)
        })
        .collect();
    apps.extend(store_apps(&apps));
    apps.extend(packaged_apps(&apps));
    apps.sort_by_key(|app| app.name.to_lowercase());
    apps
}

fn start_menus() -> Vec<PathBuf> {
    let programs = Path::new("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs");
    ["ProgramData", "APPDATA"]
        .iter()
        .filter_map(env::var_os)
        .map(|dir| PathBuf::from(dir).join(&programs))
        .collect()
}

fn collect_shortcuts(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() && depth < 4 {
            collect_shortcuts(&path, out, depth + 1);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            out.push(path);
        }
    }
}

fn read_shortcut(path: &Path) -> Option<InstalledApp> {
    let name = path.file_stem()?.to_string_lossy().into_owned();
    let lower = name.to_lowercase();
    if ["uninstall", "readme", "help", "documentation", "website"]
        .iter()
        .any(|word| lower.contains(word))
    {
        return None;
    }
    let mut target = [0u16; 1024];
    let mut arguments = [0u16; 2048];
    // SAFETY: the buffers outlive the calls, and the find data may be null.
    let (target, arguments) = unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&HSTRING::from(path.as_os_str()), STGM_READ)
            .ok()?;
        link.GetPath(&mut target, std::ptr::null_mut::<WIN32_FIND_DATAW>(), 0)
            .ok()?;
        let _ = link.GetArguments(&mut arguments);
        (from_wide(&target), from_wide(&arguments))
    };
    let is_program = Path::new(&target)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    if !is_program || !Path::new(&target).is_file() {
        return None;
    }
    Some(InstalledApp {
        name,
        program: target,
        arguments,
    })
}

fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// Store apps have no shortcut with a program path, but some put a command
/// on PATH (an "app execution alias"). These are the common ones.
fn store_apps(found: &[InstalledApp]) -> Vec<InstalledApp> {
    let Some(local) = env::var_os("LOCALAPPDATA") else {
        return Vec::new();
    };
    let aliases = PathBuf::from(local).join("Microsoft").join("WindowsApps");
    [("Windows Terminal", "wt"), ("Notepad", "notepad")]
        .iter()
        .filter(|(name, _)| !found.iter().any(|app| app.name == *name))
        .filter(|(_, alias)| aliases.join(format!("{alias}.exe")).is_file())
        .map(|(name, alias)| InstalledApp {
            name: (*name).to_owned(),
            program: (*alias).to_owned(),
            arguments: String::new(),
        })
        .collect()
}

/// Store apps, started by their app ID. Ones already listed through an
/// alias on PATH, or under a name already taken, are left out.
fn packaged_apps(found: &[InstalledApp]) -> Vec<InstalledApp> {
    let aliased = |id: &str| {
        let id = id.to_ascii_lowercase();
        found.iter().any(|app| app.program == "wt") && id.starts_with("microsoft.windowsterminal")
            || found.iter().any(|app| app.program == "notepad")
                && id.starts_with("microsoft.windowsnotepad")
    };
    let mut apps = Vec::new();
    // SAFETY: COM calls on live objects; each string the shell hands back
    // is copied, then freed once.
    unsafe {
        let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(
            &HSTRING::from("shell:AppsFolder"),
            None,
        ) else {
            return apps;
        };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else {
            return apps;
        };
        loop {
            let mut item = [None];
            let mut fetched = 0;
            if items.Next(&mut item, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = item[0].take() else {
                break;
            };
            let (Some(id), Some(name)) = (
                display_name(&item, SIGDN_PARENTRELATIVEPARSING),
                display_name(&item, SIGDN_NORMALDISPLAY),
            ) else {
                continue;
            };
            // Store apps have IDs like `Publisher.App_hash!App`; anything
            // else is a desktop program, listed through its shortcut.
            if !id.contains('!') || id.contains('\\') || aliased(&id) {
                continue;
            }
            if found.iter().any(|app| app.name.eq_ignore_ascii_case(&name)) {
                continue;
            }
            apps.push(InstalledApp {
                name,
                program: format!("{}{id}", crate::parse::STORE_APP_PREFIX),
                arguments: String::new(),
            });
        }
    }
    apps
}

/// SAFETY: `item` must be a live shell item.
unsafe fn display_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    // SAFETY: the shell allocates the string; it is copied, then freed.
    unsafe {
        let text = item.GetDisplayName(kind).ok()?;
        let copy = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const _));
        copy
    }
}
