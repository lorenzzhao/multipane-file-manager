//! Native Windows drag and drop (OLE), for the two things GTK's own drag and drop cannot do:
//!
//! * Drag out: GDK offers dragged files only as its private `text/uri-list` clipboard format, so
//!   web browsers and Explorer see nothing to drop. `start_file_drag` starts the drag through the
//!   shell instead, with a data object that carries the usual file formats (`CF_HDROP`, Shell
//!   IDList, file names). Like GDK's own drag it runs on a separate thread: `DoDragDrop` has its
//!   own message loop and would otherwise block GTK's main loop. GDK's drop target in this window
//!   still receives such a drag (it understands the Shell IDList), so drags between the panes work
//!   as before.
//! * Drag in: files that Explorer shows inside a ZIP archive are "virtual": the drop carries names
//!   (`FileGroupDescriptorW`) and one `FileContents` stream per index, no paths, and GDK cannot
//!   read them. `install_hook` puts an `IDropTarget` in front of GDK's on the window: drops that
//!   carry only virtual files are extracted here into a temporary folder and handed to the host;
//!   everything else is passed on to GDK unchanged.
//!
//! Nothing in this file can be exercised without Windows; see `README`/release notes for what was
//! verified.

use crate::vdrop;
use std::cell::Cell;
use std::ffi::c_void;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{implement, w, Interface, Ref, Result, PCWSTR};
use windows::Win32::Foundation::{E_FAIL, HWND, POINT, POINTL};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    CoTaskMemFree, IBindCtx, IDataObject, IStream, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    OleInitialize, OleUninitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, IDropSource, IDropTarget, IDropTarget_Impl, CF_HDROP,
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{SHCreateDataObject, SHDoDragDrop, SHParseDisplayName, CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORW, FILEDESCRIPTORW};
use windows::Win32::UI::WindowsAndMessaging::GetPropW;

// ---------------------------------------------------------------------------------------------
// Drag out
// ---------------------------------------------------------------------------------------------

static DRAG_RUNNING: AtomicBool = AtomicBool::new(false);

/// Starts a native drag of `paths` (the mouse button must still be down). Returns false if it
/// could not be started (nothing was done then: the caller falls back to GTK's own drag).
/// `done` runs on the drag thread after the drag has ended, whatever the outcome.
pub fn start_file_drag(paths: Vec<PathBuf>, done: impl FnOnce() + Send + 'static) -> bool {
    if paths.is_empty() || !paths.iter().all(|p| p.is_absolute() && p.symlink_metadata().is_ok()) {
        return false;
    }
    if DRAG_RUNNING.swap(true, Ordering::SeqCst) {
        return false;
    }
    // GTK still holds the mouse capture from the button press: let go, the drag takes over.
    unsafe {
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
    }
    let spawned = std::thread::Builder::new().name("mpfm-drag".into()).spawn(move || {
        unsafe {
            if OleInitialize(None).is_ok() {
                let _ = drag(&paths);
                OleUninitialize();
            }
        }
        DRAG_RUNNING.store(false, Ordering::SeqCst);
        done();
    });
    if spawned.is_err() {
        DRAG_RUNNING.store(false, Ordering::SeqCst);
        return false;
    }
    true
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

unsafe fn drag(paths: &[PathBuf]) -> Result<()> {
    let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
    let outcome = (|| {
        for path in paths {
            let name = wide(path);
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            SHParseDisplayName(PCWSTR(name.as_ptr()), None::<&IBindCtx>, &mut pidl, 0, None)?;
            pidls.push(pidl);
        }
        let items: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const ITEMIDLIST).collect();
        // Absolute item ID lists, no common parent folder.
        let data: IDataObject = SHCreateDataObject(None, Some(&items), None::<&IDataObject>)?;
        // No drop source of our own: the shell's default one shows the cursors and ends the drag
        // when the button that started it is released.
        SHDoDragDrop(None, &data, None::<&IDropSource>, DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0))?;
        Ok(())
    })();
    for pidl in pidls {
        CoTaskMemFree(Some(pidl as *const c_void));
    }
    outcome
}

// ---------------------------------------------------------------------------------------------
// Drag in: virtual files
// ---------------------------------------------------------------------------------------------

/// What the window does with a drop of virtual files. All calls come on the GTK main thread.
pub trait DropHost {
    /// The pointer (window client coordinates, device pixels) is over a place that takes files;
    /// show that. False: not a drop target.
    fn accepts(&self, x: i32, y: i32) -> bool;
    /// The drag left the window or ended: remove what `accepts` showed.
    fn left(&self);
    /// Extraction starts (true) or ends (false): block input meanwhile.
    fn busy(&self, on: bool);
    /// Let the main loop run a little (called between chunks while extracting).
    fn pump(&self);
    /// The extracted top-level files and folders, dropped at (x, y).
    fn dropped(&self, x: i32, y: i32, files: Vec<PathBuf>);
    /// Something could not be extracted.
    fn failed(&self, message: String);
}

fn clipboard_format(name: PCWSTR) -> u16 {
    unsafe { RegisterClipboardFormatW(name) as u16 }
}

fn formatetc(format: u16, index: i32, tymed: u32) -> FORMATETC {
    FORMATETC { cfFormat: format, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0 as u32, lindex: index, tymed }
}

/// True if the drop offers named virtual files but no real file paths (`CF_HDROP`): then GDK
/// would see nothing to take.
fn is_virtual(data: &IDataObject) -> bool {
    unsafe {
        let descriptor = formatetc(clipboard_format(CFSTR_FILEDESCRIPTORW), -1, TYMED_HGLOBAL.0 as u32);
        let real = formatetc(CF_HDROP.0, -1, TYMED_HGLOBAL.0 as u32);
        data.QueryGetData(&descriptor).is_ok() && data.QueryGetData(&real).is_err()
    }
}

struct Entry {
    name: String,
    directory: bool,
    size: Option<u64>,
}

unsafe fn read_descriptors(data: &IDataObject) -> Result<Vec<Entry>> {
    let mut medium: STGMEDIUM = data.GetData(&formatetc(clipboard_format(CFSTR_FILEDESCRIPTORW), -1, TYMED_HGLOBAL.0 as u32))?;
    let handle = medium.u.hGlobal;
    let base = GlobalLock(handle) as *const u8;
    let mut entries = Vec::new();
    if !base.is_null() {
        let room = GlobalSize(handle).saturating_sub(4) / std::mem::size_of::<FILEDESCRIPTORW>();
        let count = (std::ptr::read_unaligned(base as *const u32) as usize).min(room);
        let first = base.add(4) as *const FILEDESCRIPTORW;
        for i in 0..count {
            // The structure is packed: copy fields out instead of referencing them.
            let item = std::ptr::read_unaligned(first.add(i));
            let (flags, attributes, name_buffer, high, low) = (item.dwFlags, item.dwFileAttributes, item.cFileName, item.nFileSizeHigh, item.nFileSizeLow);
            let length = name_buffer.iter().position(|&c| c == 0).unwrap_or(name_buffer.len());
            let name = String::from_utf16_lossy(&name_buffer[..length]);
            const FD_ATTRIBUTES: u32 = 0x4;
            const FD_FILESIZE: u32 = 0x40;
            const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
            let directory = (flags & FD_ATTRIBUTES != 0 && attributes & FILE_ATTRIBUTE_DIRECTORY != 0) || name.ends_with(['\\', '/']);
            let size = (flags & FD_FILESIZE != 0).then(|| (u64::from(high) << 32) | u64::from(low));
            entries.push(Entry { name, directory, size });
        }
        let _ = GlobalUnlock(handle);
    }
    ReleaseStgMedium(&mut medium);
    Ok(entries)
}

/// Writes the contents of entry `index` to `target`.
unsafe fn extract_contents(data: &IDataObject, index: i32, size: Option<u64>, target: &Path, host: &dyn DropHost) -> Result<()> {
    let format = formatetc(clipboard_format(CFSTR_FILECONTENTS), index, (TYMED_ISTREAM.0 | TYMED_HGLOBAL.0) as u32);
    let mut medium: STGMEDIUM = data.GetData(&format)?;
    let outcome = (|| -> Result<()> {
        let mut file = std::fs::File::create(target).map_err(|_| windows::core::Error::from(E_FAIL))?;
        let io_failed = |_| windows::core::Error::from(E_FAIL);
        if medium.tymed == TYMED_ISTREAM.0 as u32 {
            let stream: &IStream = (*medium.u.pstm).as_ref().ok_or_else(|| windows::core::Error::from(E_FAIL))?;
            let _ = stream.Seek(0, STREAM_SEEK_SET, None);
            let mut buffer = vec![0u8; 256 * 1024];
            let mut chunks = 0u32;
            loop {
                let mut read = 0u32;
                stream.Read(buffer.as_mut_ptr() as *mut c_void, buffer.len() as u32, Some(&mut read)).ok()?;
                if read == 0 {
                    break;
                }
                file.write_all(&buffer[..read as usize]).map_err(io_failed)?;
                chunks += 1;
                if chunks % 4 == 0 {
                    host.pump();
                }
            }
        } else if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            let handle = medium.u.hGlobal;
            let bytes = GlobalLock(handle) as *const u8;
            if bytes.is_null() {
                return Err(E_FAIL.into());
            }
            let length = size.map_or(GlobalSize(handle), |s| (s as usize).min(GlobalSize(handle)));
            let written = file.write_all(std::slice::from_raw_parts(bytes, length));
            let _ = GlobalUnlock(handle);
            written.map_err(io_failed)?;
        } else {
            return Err(E_FAIL.into());
        }
        Ok(())
    })();
    ReleaseStgMedium(&mut medium);
    outcome
}

/// Extracts all virtual files of `data` into a new folder under the temp folder. Returns the
/// top-level entries and the number of entries that could not be extracted.
unsafe fn extract_all(data: &IDataObject, host: &dyn DropHost) -> Result<(Vec<PathBuf>, usize)> {
    let entries = read_descriptors(data)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let root = std::env::temp_dir().join(format!("{}{}-{stamp}", vdrop::TEMP_PREFIX, std::process::id()));
    std::fs::create_dir_all(&root).map_err(|_| windows::core::Error::from(E_FAIL))?;
    let (mut made, mut failed) = (Vec::new(), 0usize);
    for (index, entry) in entries.iter().enumerate() {
        let Some(relative) = vdrop::sanitize_entry(&entry.name) else {
            failed += 1;
            continue;
        };
        let target = root.join(&relative);
        let ok = if entry.directory {
            std::fs::create_dir_all(&target).is_ok()
        } else {
            target.parent().is_none_or(|parent| std::fs::create_dir_all(parent).is_ok()) && extract_contents(data, index as i32, entry.size, &target, host).is_ok()
        };
        if ok {
            made.push(relative);
        } else {
            failed += 1;
            let _ = std::fs::remove_file(&target);
        }
        host.pump();
    }
    Ok((vdrop::top_level(&made).into_iter().map(|top| root.join(top)).collect(), failed))
}

#[implement(IDropTarget)]
struct Hook {
    hwnd: HWND,
    /// GDK's own drop target, which gets every drop that is not virtual files.
    inner: IDropTarget,
    host: Rc<dyn DropHost>,
    virtual_drag: Cell<bool>,
}

impl Hook {
    fn client(&self, pt: &POINTL) -> (i32, i32) {
        let mut point = POINT { x: pt.x, y: pt.y };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut point);
        }
        (point.x, point.y)
    }

    unsafe fn answer(&self, pt: &POINTL, effect: *mut DROPEFFECT) {
        let (x, y) = self.client(pt);
        if !effect.is_null() {
            *effect = if self.host.accepts(x, y) { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
        }
    }
}

impl IDropTarget_Impl for Hook_Impl {
    fn DragEnter(&self, pdataobj: Ref<'_, IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let virtual_files = pdataobj.as_ref().is_some_and(is_virtual);
        self.virtual_drag.set(virtual_files);
        unsafe {
            if virtual_files {
                self.answer(pt, effect);
                Ok(())
            } else {
                self.inner.DragEnter(pdataobj.as_ref(), keys, *pt, effect)
            }
        }
    }

    fn DragOver(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        unsafe {
            if self.virtual_drag.get() {
                self.answer(pt, effect);
                Ok(())
            } else {
                self.inner.DragOver(keys, *pt, effect)
            }
        }
    }

    fn DragLeave(&self) -> Result<()> {
        if self.virtual_drag.replace(false) {
            self.host.left();
            Ok(())
        } else {
            unsafe { self.inner.DragLeave() }
        }
    }

    fn Drop(&self, pdataobj: Ref<'_, IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        if !self.virtual_drag.replace(false) {
            return unsafe { self.inner.Drop(pdataobj.as_ref(), keys, *pt, effect) };
        }
        let (x, y) = self.client(pt);
        let none = |effect: *mut DROPEFFECT| unsafe {
            if !effect.is_null() {
                *effect = DROPEFFECT_NONE;
            }
        };
        let Some(data) = pdataobj.as_ref() else { return Ok(none(effect)) };
        let accepted = self.host.accepts(x, y);
        self.host.left();
        if !accepted {
            return Ok(none(effect));
        }
        self.host.busy(true);
        let result = unsafe { extract_all(data, &*self.host) };
        self.host.busy(false);
        match result {
            Ok((files, failed)) => {
                if failed > 0 {
                    self.host.failed(format!("{failed} item(s) of the dropped files could not be extracted."));
                }
                if !files.is_empty() {
                    self.host.dropped(x, y, files);
                }
                // A copy was made: the source must not remove anything.
                unsafe {
                    if !effect.is_null() {
                        *effect = DROPEFFECT_COPY;
                    }
                }
            }
            Err(error) => {
                self.host.failed(format!("The dropped files could not be read: {error}"));
                none(effect);
            }
        }
        Ok(())
    }
}

/// Puts the virtual-file drop target in front of GDK's on the window `hwnd`. Returns false if
/// GDK's target is not registered (yet) or the registration failed; nothing has changed then.
pub fn install_hook(hwnd: isize, host: Rc<dyn DropHost>) -> bool {
    let hwnd = HWND(hwnd as *mut c_void);
    unsafe {
        // OLE keeps the registered drop target in this window property.
        let raw = GetPropW(hwnd, w!("OleDropTargetInterface"));
        if raw.0.is_null() {
            return false;
        }
        let Some(inner) = IDropTarget::from_raw_borrowed(&raw.0).cloned() else { return false };
        if RevokeDragDrop(hwnd).is_err() {
            return false;
        }
        let hook: IDropTarget = Hook { hwnd, inner: inner.clone(), host, virtual_drag: Cell::new(false) }.into();
        if RegisterDragDrop(hwnd, &hook).is_err() {
            let _ = RegisterDragDrop(hwnd, &inner);
            return false;
        }
        vdrop::sweep_old(&std::env::temp_dir(), std::time::Duration::from_secs(24 * 3600));
        true
    }
}
