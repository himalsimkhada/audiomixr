//! Finds an app's friendly name and icon. Anything that fails, such as a
//! protected game refusing access, falls back to the exe name and no icon.

use crate::model::{AppInfo, Icon, name_from_exe};
use crate::windows_audio::take_string;
use std::{ffi::c_void, mem::size_of, sync::Arc};
use windows::{
    Win32::{
        Foundation::{CloseHandle, SIZE},
        Graphics::Gdi::*,
        Storage::{
            EnhancedStorage::{PKEY_FileDescription, PKEY_ItemNameDisplay},
            FileSystem::FILE_FLAGS_AND_ATTRIBUTES,
            Packaging::Appx::GetApplicationUserModelId,
        },
        System::Threading::*,
        UI::{
            Shell::{
                FOLDERID_AppsFolder, IShellItem2, IShellItemImageFactory, KF_FLAG_DONT_VERIFY,
                PropertiesSystem::*, SHCreateItemInKnownFolder, SHFILEINFOW, SHGFI_ICON,
                SHGFI_LARGEICON, SHGetFileInfoW, SIIGBF_ICONONLY,
            },
            WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO},
        },
    },
    core::{HSTRING, Interface, PWSTR, Result},
};

pub fn look_up(pid: u32, exe: &str) -> AppInfo {
    let path = unsafe { exe_path(pid) }.ok();
    let store_app = unsafe { store_app(pid) };
    let name = store_app
        .as_ref()
        .and_then(|app| unsafe { app.GetString(&PKEY_ItemNameDisplay) }.ok())
        .map(|name| unsafe { take_string(name) })
        .or_else(|| unsafe { description(path.as_ref()?) }.ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| name_from_exe(exe));
    let icon = store_app
        .and_then(|app| unsafe { store_icon(&app) })
        .or_else(|| unsafe { icon(path.as_ref()?) })
        .map(Arc::new);
    AppInfo { name, icon }
}

/// Lower-case exe name of a running process.
pub fn exe_name(pid: u32) -> Option<String> {
    let path = unsafe { exe_path(pid) }.ok()?.to_string_lossy();
    Some(path.rsplit('\\').next()?.to_lowercase())
}

unsafe fn exe_path(pid: u32) -> Result<HSTRING> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
        let mut buffer = vec![0u16; 32768];
        let mut len = buffer.len() as u32;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        result?;
        Ok(HSTRING::from_wide(&buffer[..len as usize]))
    }
}

/// Store apps, such as the new Media Player, have their name and icon in their
/// package. Their exe has no icon and is called something like
/// "Microsoft.Media.Player.exe". `None` for ordinary apps.
unsafe fn store_app(pid: u32) -> Option<IShellItem2> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 512];
        let mut len = buffer.len() as u32;
        let id = PWSTR(buffer.as_mut_ptr());
        let found = GetApplicationUserModelId(process, &mut len, Some(id));
        let _ = CloseHandle(process);
        found.ok().ok()?;
        SHCreateItemInKnownFolder(&FOLDERID_AppsFolder, KF_FLAG_DONT_VERIFY, id).ok()
    }
}

unsafe fn store_icon(app: &IShellItem2) -> Option<Icon> {
    unsafe {
        let images: IShellItemImageFactory = app.cast().ok()?;
        let size = SIZE { cx: 48, cy: 48 };
        let bitmap = images.GetImage(size, SIIGBF_ICONONLY).ok()?;
        let icon = bitmap_pixels(bitmap);
        let _ = DeleteObject(bitmap.into());
        let mut icon = icon?;
        // These colours are already multiplied by alpha, unlike an exe's.
        for pixel in icon.rgba.as_chunks_mut::<4>().0 {
            let alpha = u32::from(pixel[3]);
            for color in &mut pixel[..3] {
                *color = (u32::from(*color) * 255)
                    .checked_div(alpha)
                    .map_or(0, |c| c.min(255) as u8);
            }
        }
        Some(icon)
    }
}

unsafe fn description(path: &HSTRING) -> Result<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreFromParsingName(path, None, GPS_DEFAULT)?;
        Ok(store.GetValue(&PKEY_FileDescription)?.to_string())
    }
}

unsafe fn icon(path: &HSTRING) -> Option<Icon> {
    unsafe {
        let mut info = SHFILEINFOW::default();
        let found = SHGetFileInfoW(
            path,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if found == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let pixels = icon_pixels(info.hIcon);
        let _ = DestroyIcon(info.hIcon);
        pixels
    }
}

unsafe fn icon_pixels(icon: HICON) -> Option<Icon> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(icon, &mut info).ok()?;
        let pixels = bitmap_pixels(info.hbmColor);
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
        pixels
    }
}

unsafe fn bitmap_pixels(bitmap: HBITMAP) -> Option<Icon> {
    unsafe {
        let mut size = BITMAP::default();
        let bytes = size_of::<BITMAP>() as i32;
        let out = &mut size as *mut BITMAP as *mut c_void;
        if GetObjectW(bitmap.into(), bytes, Some(out)) == 0 {
            return None;
        }
        let (w, h) = (size.bmWidth, size.bmHeight);
        if !(1..=256).contains(&w) || !(1..=256).contains(&h) {
            return None;
        }
        let mut format = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top row first
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        let screen = GetDC(None);
        let data = Some(rgba.as_mut_ptr() as *mut c_void);
        let lines = GetDIBits(
            screen,
            bitmap,
            0,
            h as u32,
            data,
            &mut format,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        if lines != h {
            return None;
        }
        // Very old icons carry no transparency at all; show those as solid.
        let solid = rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2); // Windows gives blue first
            if solid {
                pixel[3] = 255;
            }
        }
        Some(Icon {
            size: [w as usize, h as usize],
            rgba,
        })
    }
}
