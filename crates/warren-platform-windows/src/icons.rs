//! Program icons, as Explorer and the Start menu show them.

use std::env;
use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::core::HSTRING;

/// An icon as premultiplied RGBA pixels, row by row from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The icon of `program`: a full path, or a name found on PATH like `wt`
/// or `code`. `size` is in pixels.
pub fn program_icon(program: &str, size: u32) -> Option<Icon> {
    if crate::parse::store_app_id(program).is_some() {
        return file_icon(Path::new(program.trim()), size);
    }
    let path = locate(program)?;
    file_icon(&path, size)
}

/// The icon of any file or folder.
pub fn file_icon(path: &Path, size: u32) -> Option<Icon> {
    // COM may already be set up on this thread, in this or another mode;
    // either way the shell calls below work.
    // SAFETY: plain call, no pointers.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let side = i32::try_from(size).ok()?;
    // SAFETY: the path is a valid wide string for the call's duration.
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None) }.ok()?;
    // SAFETY: plain call on a live COM object.
    let bitmap = unsafe {
        factory.GetImage(
            SIZE { cx: side, cy: side },
            SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
        )
    }
    .ok()?;
    let icon = pixels(bitmap);
    // SAFETY: the bitmap is ours and freed once.
    unsafe {
        let _ = DeleteObject(bitmap);
    }
    icon
}

fn pixels(bitmap: HBITMAP) -> Option<Icon> {
    let mut info = BITMAP::default();
    // SAFETY: `info` is a BITMAP and the size passed is its size.
    let read = unsafe {
        GetObjectW(
            bitmap,
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut info as *mut BITMAP).cast::<c_void>()),
        )
    };
    if read == 0 || info.bmWidth <= 0 || info.bmHeight <= 0 {
        return None;
    }
    let (width, height) = (info.bmWidth, info.bmHeight);
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative: rows from the top.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bgra = vec![0u8; width as usize * height as usize * 4];
    // SAFETY: a memory DC made and freed here; `bgra` holds exactly
    // width * height 32-bit pixels, as the header asks for.
    let lines = unsafe {
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(bgra.as_mut_ptr().cast::<c_void>()),
            &mut header,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(dc);
        lines
    };
    if lines != height {
        return None;
    }
    let has_alpha = bgra.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
    let mut rgba = bgra;
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        if !has_alpha {
            // An old-style icon without an alpha channel: fully opaque.
            pixel[3] = 255;
        }
    }
    Some(Icon {
        width: width as u32,
        height: height as u32,
        rgba,
    })
}

/// A program's file: the path itself, or the first match on PATH.
fn locate(program: &str) -> Option<PathBuf> {
    let program = crate::run::expand_home(program.trim());
    let given = Path::new(&program);
    if given.is_absolute() {
        return given.exists().then(|| given.to_owned());
    }
    let name = if given.extension().is_some() {
        program.clone()
    } else {
        format!("{program}.exe")
    };
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(&name))
        .find(|path| path.exists())
}
