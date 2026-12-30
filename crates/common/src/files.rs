//! Our own window for opening and saving files, instead of the one Windows has.
//!
//! ```ignore
//! let asked = comun::files::open(Ask { title: t("Deschide o poză"), kinds: &[("Poze", PICTURES)], ..Ask::default() }, window, cx);
//! cx.spawn_in(window, async move |this, cx| {
//!     if let Some(paths) = asked.await { … }
//! })
//! ```

mod folder;
mod view;

pub use folder::{Disk, can_be_named, date, ending, letters, plain, size as size_words};
pub use view::Picks;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arke_core::file_look::Look;
use arke_core::filetype::kind_for_extension;
use arke_ui::assets::Icon;
use arke_ui::{file_art, theme};
use gpui::{AnyElement, App, Bounds, Image, ImageFormat, SharedString, Task, Window, WindowBounds, WindowKind, div, img, prelude::*, px, size, svg};

use crate::t;

/// The name of a kind of file, in Romanian as in the code (it is shown through [`t`]), and its
/// endings in small letters, without the dot. A file that is saved gets the first ending.
pub type Kind = (&'static str, &'static [&'static str]);

/// The endings Windows can make small pictures of.
pub const PICTURES: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "heic", "heif", "avif", "jxl", "ico", "jfif"];

/// What is asked for. Everything has a sensible value: name only what matters.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    /// At the top of the window; empty: `Deschide` or `Salvează`.
    pub title: SharedString,
    /// On the button; empty: `Deschide`, `Alege folderul` or `Salvează`.
    pub button: SharedString,
    /// The kinds to choose from, the first one on. When opening, `Toate fișierele` is added; when
    /// saving with none, the name stays as it is written.
    pub kinds: &'static [Kind],
    /// More than one can be chosen.
    pub many: bool,
    /// Folders are asked for, not files.
    pub folders: bool,
    /// Where to start; `None`: where this program was last.
    pub dir: Option<PathBuf>,
    /// The name to start from, when saving.
    pub name: String,
}

/// The small picture of a file or a folder, as in Arke.
pub fn art(name: &str, folder: bool, large: bool) -> AnyElement {
    type Known = HashMap<(Look, bool), Arc<Image>>;
    thread_local!(static ART: RefCell<Known> = RefCell::default());
    let side = if large { px(56.) } else { theme::icon() };
    if folder {
        let (behind, front) = theme::folder_colors();
        let part = |i: Icon, c| svg().absolute().inset_0().size(side).path(i.path()).text_color(c);
        return div().relative().flex_none().size(side).child(part(Icon::FolderBack, behind)).child(part(Icon::FolderFront, front)).into_any_element();
    }
    let ending = folder::ending(name);
    let look = Look::of(kind_for_extension(&ending), &ending);
    let picture = ART.with_borrow_mut(|all| Arc::clone(all.entry((look, !large)).or_insert_with(|| Arc::new(Image::from_bytes(ImageFormat::Svg, file_art::svg(&look, !large).into_bytes())))));
    img(picture).flex_none().size(side).into_any_element()
}

/// Asks for files or folders. `None`: the user gave up.
pub fn open(ask: Ask, window: &mut Window, cx: &mut App) -> Task<Option<Vec<PathBuf>>> {
    show(ask, false, window, cx)
}

/// Asks where to save. A file already there was agreed to be replaced. `None`: the user gave up.
pub fn save(ask: Ask, window: &mut Window, cx: &mut App) -> Task<Option<PathBuf>> {
    let asked = show(ask, true, window, cx);
    cx.spawn(async move |_| asked.await.and_then(|p| p.into_iter().next()))
}

fn show(ask: Ask, saving: bool, window: &mut Window, cx: &mut App) -> Task<Option<Vec<PathBuf>>> {
    let (answer, asked) = flume::bounded(1);
    let title = match (&ask.title, saving) {
        (t, _) if !t.is_empty() => t.clone(),
        (_, true) => t("Salvează").into(),
        _ => t("Deschide").into(),
    };
    view::keys(cx);
    // Over the middle of the window that asks, on the same screen.
    let of = window.bounds();
    let wanted = size(px(920.), px(600.));
    let wanted = match window.display(cx) {
        Some(d) => size(wanted.width.min(d.bounds().size.width - px(40.)), wanted.height.min(d.bounds().size.height - px(80.))),
        None => wanted,
    };
    let mut options = crate::options(&title, "", wanted, size(px(560.), px(380.)), cx);
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered_at(of.center(), wanted)));
    options.display_id = window.display(cx).map(|d| d.id());
    options.kind = WindowKind::Dialog;
    options.is_minimizable = false;
    options.app_id = None;
    let opened = cx.open_window(options, |window, cx| {
        crate::apply_look(window);
        cx.new(|cx| view::Files::new(ask, title, saving, answer, window, cx))
    });
    match opened {
        #[cfg(feature = "proba")]
        Ok(w) => crate::proba::on_top(w.into(), cx),
        #[cfg(not(feature = "proba"))]
        Ok(_) => {}
        Err(e) => {
            log::warn!("files: {e:#}");
            view::wake(window);
        }
    }
    cx.spawn(async move |_| asked.recv_async().await.ok())
}

/// How the phone was held when the picture was taken, as the picture itself says.
fn held(path: &Path) -> Option<u16> {
    use windows::Win32::Foundation::GENERIC_READ;
    use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory, WICDecodeMetadataCacheOnDemand};
    use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantToUInt16};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::core::{HSTRING, w};
    let mut value = PROPVARIANT::default();
    // SAFETY: COM is up on this thread; the value is Windows' to fill and frees itself.
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let picture = wic.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        picture.GetFrame(0).ok()?.GetMetadataQueryReader().ok()?.GetMetadataByName(w!("System.Photo.Orientation"), &mut value).ok()?;
        PropVariantToUInt16(&value).ok()
    }
}

/// A small picture of a file, read away from the window.
fn small(path: &Path) -> Option<Arc<gpui::RenderImage>> {
    use image::imageops::{flip_horizontal, rotate90, rotate180, rotate270};
    let p = smooth_platform::image::load(&path.to_string_lossy(), 160).ok()?;
    let flat = image::RgbaImage::from_raw(p.w, p.h, p.bgra)?;
    let buffer = match held(path).unwrap_or(1) {
        2 => flip_horizontal(&flat),
        3 => rotate180(&flat),
        4 => rotate180(&flip_horizontal(&flat)),
        5 => rotate270(&flip_horizontal(&flat)),
        6 => rotate90(&flat),
        7 => rotate90(&flip_horizontal(&flat)),
        8 => rotate270(&flat),
        _ => flat,
    };
    Some(Arc::new(gpui::RenderImage::new(vec![image::Frame::new(buffer)])))
}
