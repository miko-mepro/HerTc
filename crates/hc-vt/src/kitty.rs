//! Kitty graphics: owned placement snapshots and image bytes, taken from
//! the active screen's VT image storage.
//!
//! ABI source: `vendor/ghostty/include/ghostty/vt/kitty_graphics.h`. The
//! storage handle comes from `ghostty_terminal_get` with
//! `GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS`; placements are walked with
//! `ghostty_kitty_graphics_placement_iterator_new`,
//! `ghostty_kitty_graphics_placement_next` and
//! `ghostty_kitty_graphics_placement_get`, and images are read with
//! `ghostty_kitty_graphics_image` + `ghostty_kitty_graphics_image_get`.
//!
//! Handle lifetime: the storage and image handles are borrowed from the
//! terminal and are invalidated by any mutating terminal call (feed,
//! resize, set, reset, scroll). Every accessor here copies what it needs
//! into owned values inside one immutable access, so no handle or pointer
//! escapes. The placement iterator is independently owned and is released
//! on every path, including errors.
//!
//! PNG payloads (`f=100`) are decoded through a process-global callback
//! installed with `ghostty_sys_set(GHOSTTY_SYS_OPT_DECODE_PNG, ...)`. The
//! callback must allocate its RGBA8 buffer with the allocator the library
//! passes in (its vtable's `alloc`, `u8` alignment 0); the library frees
//! that buffer with the same allocator after taking ownership.

use std::ffi::c_void;
use std::fmt;
use std::io::Cursor;
use std::ptr;
use std::sync::Once;

use crate::ffi;
use crate::vt::Vt;

/// A resolved source rectangle in image pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SourceRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// One placement of an image on the active screen.
///
/// `columns`/`rows` are the grid cells the placement occupies (resolved,
/// including the aspect-ratio case where the program specifies only one
/// axis). `source` is already resolved against the image bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub image_id: u32,
    pub placement_id: u32,
    pub is_virtual: bool,
    pub columns: u32,
    pub rows: u32,
    pub x_offset: u32,
    pub y_offset: u32,
    pub source: SourceRect,
    /// Viewport-relative grid position; `None` when the placement is fully
    /// outside the viewport or is a virtual placement.
    pub viewport_pos: Option<(i32, i32)>,
    pub pixel_size: (u32, u32),
    pub z_index: i32,
}

/// A snapshot of every placement on the active screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placements {
    /// Storage-wide stamp; changes on every transmit, placement or delete.
    pub generation: u64,
    pub placements: Vec<Placement>,
}

/// Pixel format of a stored image. PNG is decoded before storage, so it is
/// not a format the storage reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Rgb,
    Rgba,
    GrayAlpha,
    Gray,
    Png,
}

/// Decoded image bytes, owned by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageData {
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    /// Per-image stamp; changes on every add/replace of this image ID.
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KittyError {
    Disabled,
    Invalid,
    OutOfMemory,
    OutOfSpace,
    LimitExceeded,
    Io,
    Rejected,
    Other(i32),
}

pub type KittyResult<T> = Result<T, KittyError>;

impl fmt::Display for KittyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KittyError::Disabled => write!(f, "kitty graphics are not enabled"),
            KittyError::Invalid => write!(f, "kitty graphics returned invalid data"),
            KittyError::OutOfMemory => write!(f, "kitty graphics ran out of memory"),
            KittyError::OutOfSpace => write!(f, "kitty graphics ran out of space"),
            KittyError::LimitExceeded => write!(f, "kitty graphics exceeded the storage limit"),
            KittyError::Io => write!(f, "kitty graphics io error"),
            KittyError::Rejected => write!(f, "kitty graphics request was rejected"),
            KittyError::Other(rc) => write!(f, "kitty graphics error {rc}"),
        }
    }
}

impl std::error::Error for KittyError {}

fn from_code(rc: i32) -> KittyError {
    match rc {
        ffi::NO_VALUE => KittyError::Disabled,
        ffi::INVALID_VALUE => KittyError::Invalid,
        ffi::OUT_OF_MEMORY => KittyError::OutOfMemory,
        ffi::OUT_OF_SPACE => KittyError::OutOfSpace,
        ffi::LIMIT_EXCEEDED => KittyError::LimitExceeded,
        ffi::IO_ERROR => KittyError::Io,
        ffi::REJECTED => KittyError::Rejected,
        other => KittyError::Other(other),
    }
}

fn check(rc: i32) -> KittyResult<()> {
    if rc == ffi::SUCCESS {
        Ok(())
    } else {
        Err(from_code(rc))
    }
}

/// Frees the placement iterator on every exit path.
struct IteratorGuard(ffi::KittyGraphicsPlacementIterator);

impl Drop for IteratorGuard {
    fn drop(&mut self) {
        unsafe { ffi::ghostty_kitty_graphics_placement_iterator_free(self.0) };
    }
}

impl Vt {
    /// The active screen's image storage. `Disabled` when Kitty graphics
    /// are not enabled on the terminal.
    fn graphics(&self) -> KittyResult<ffi::KittyGraphics> {
        let mut graphics: ffi::KittyGraphics = ptr::null_mut();
        let rc = unsafe {
            ffi::ghostty_terminal_get(
                self.raw,
                ffi::DATA_KITTY_GRAPHICS,
                (&raw mut graphics).cast(),
            )
        };
        check(rc)?;
        if graphics.is_null() {
            return Err(KittyError::Disabled);
        }
        Ok(graphics)
    }

    /// Storage generation only: no iterator is created. A renderer uses it
    /// to decide whether placements have to be walked again.
    pub fn placement_generation(&self) -> KittyResult<u64> {
        let graphics = self.graphics()?;
        let mut generation = 0u64;
        check(unsafe {
            ffi::ghostty_kitty_graphics_get(
                graphics,
                ffi::KITTY_DATA_GENERATION,
                (&raw mut generation).cast(),
            )
        })?;
        Ok(generation)
    }

    /// One image's generation stamp only: no pixel bytes are copied. A
    /// renderer compares it with a cached value to detect a same-sized
    /// retransmission of the same image ID.
    pub fn image_generation(&self, id: u32) -> KittyResult<u64> {
        let graphics = self.graphics()?;
        let image = unsafe { ffi::ghostty_kitty_graphics_image(graphics, id) };
        if image.is_null() {
            return Err(KittyError::Invalid);
        }
        let mut generation = 0u64;
        check(unsafe {
            ffi::ghostty_kitty_graphics_image_get(
                image,
                ffi::KITTY_IMAGE_DATA_GENERATION,
                (&raw mut generation).cast(),
            )
        })?;
        Ok(generation)
    }

    /// Every placement on the active screen, copied out of the VT.
    pub fn placements(&self) -> KittyResult<Placements> {
        let graphics = self.graphics()?;

        let mut generation = 0u64;
        check(unsafe {
            ffi::ghostty_kitty_graphics_get(
                graphics,
                ffi::KITTY_DATA_GENERATION,
                (&raw mut generation).cast(),
            )
        })?;

        let mut handle: ffi::KittyGraphicsPlacementIterator = ptr::null_mut();
        check(unsafe {
            ffi::ghostty_kitty_graphics_placement_iterator_new(ptr::null(), &mut handle)
        })?;
        let mut iterator = IteratorGuard(handle);
        check(unsafe {
            ffi::ghostty_kitty_graphics_get(
                graphics,
                ffi::KITTY_DATA_PLACEMENT_ITERATOR,
                (&raw mut iterator.0).cast(),
            )
        })?;

        let mut placements = Vec::new();
        loop {
            let has_next = unsafe { ffi::ghostty_kitty_graphics_placement_next(iterator.0) };
            if !has_next {
                break;
            }
            placements.push(read_placement(iterator.0, graphics, self.raw)?);
        }
        Ok(Placements {
            generation,
            placements,
        })
    }

    /// One image's decoded bytes, copied out of the VT. `Disabled` means the
    /// metadata exists but the pixel payload has not completed.
    pub fn image(&self, id: u32) -> KittyResult<ImageData> {
        let graphics = self.graphics()?;
        let image = unsafe { ffi::ghostty_kitty_graphics_image(graphics, id) };
        if image.is_null() {
            return Err(KittyError::Invalid);
        }

        let (mut image_id, mut width, mut height) = (0u32, 0u32, 0u32);
        let (mut format, mut _compression) = (0i32, 0i32);
        let mut generation = 0u64;
        let mut data_ptr: *const u8 = ptr::null();
        let mut data_len = 0usize;
        unsafe {
            check(ffi::ghostty_kitty_graphics_image_get(
                image,
                ffi::KITTY_IMAGE_DATA_ID,
                (&raw mut image_id).cast(),
            ))?;
            check(ffi::ghostty_kitty_graphics_image_get(
                image,
                ffi::KITTY_IMAGE_DATA_WIDTH,
                (&raw mut width).cast(),
            ))?;
            check(ffi::ghostty_kitty_graphics_image_get(
                image,
                ffi::KITTY_IMAGE_DATA_HEIGHT,
                (&raw mut height).cast(),
            ))?;
            check(ffi::ghostty_kitty_graphics_image_get(
                image,
                ffi::KITTY_IMAGE_DATA_FORMAT,
                (&raw mut format).cast(),
            ))?;
            check(ffi::ghostty_kitty_graphics_image_get(
                image,
                ffi::KITTY_IMAGE_DATA_COMPRESSION,
                (&raw mut _compression).cast(),
            ))?;
            check(ffi::ghostty_kitty_graphics_image_get(
                image,
                ffi::KITTY_IMAGE_DATA_DATA_LEN,
                (&raw mut data_len).cast(),
            ))?;
            check(ffi::ghostty_kitty_graphics_image_get(
                image,
                ffi::KITTY_IMAGE_DATA_GENERATION,
                (&raw mut generation).cast(),
            ))?;
            let rc = ffi::ghostty_kitty_graphics_image_get(
                image,
                ffi::KITTY_IMAGE_DATA_DATA_PTR,
                (&raw mut data_ptr).cast(),
            );
            if rc == ffi::NO_VALUE {
                return Err(KittyError::Disabled);
            }
            check(rc)?;
        }
        if image_id != id {
            return Err(KittyError::Invalid);
        }
        let format = match format {
            ffi::KITTY_IMAGE_FORMAT_RGB => ImageFormat::Rgb,
            ffi::KITTY_IMAGE_FORMAT_RGBA => ImageFormat::Rgba,
            ffi::KITTY_IMAGE_FORMAT_GRAY_ALPHA => ImageFormat::GrayAlpha,
            ffi::KITTY_IMAGE_FORMAT_GRAY => ImageFormat::Gray,
            // PNG payloads are decoded to RGBA before storage.
            ffi::KITTY_IMAGE_FORMAT_PNG => return Err(KittyError::Invalid),
            _ => return Err(KittyError::Invalid),
        };
        if data_ptr.is_null() && data_len > 0 {
            return Err(KittyError::Invalid);
        }
        let bytes = if data_len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(data_ptr, data_len).to_vec() }
        };
        Ok(ImageData {
            format,
            width,
            height,
            bytes,
            generation,
        })
    }
}

/// Reads one positioned placement into owned fields. The iterator must be
/// positioned by `placement_next`; the caller still owns the handle.
fn read_placement(
    iterator: ffi::KittyGraphicsPlacementIterator,
    graphics: ffi::KittyGraphics,
    terminal: ffi::Terminal,
) -> KittyResult<Placement> {
    let (mut image_id, mut placement_id, mut z) = (0u32, 0u32, 0i32);
    let (mut x_offset, mut y_offset) = (0u32, 0u32);
    let (mut is_virtual, mut _source_x, mut _source_y) = (false, 0u32, 0u32);
    let (mut _source_width, mut _source_height) = (0u32, 0u32);
    let (mut _declared_columns, mut _declared_rows) = (0u32, 0u32);
    let mut info = ffi::KittyGraphicsPlacementRenderInfo {
        size: std::mem::size_of::<ffi::KittyGraphicsPlacementRenderInfo>(),
        ..Default::default()
    };

    unsafe {
        let get = |data: i32, out: *mut c_void| {
            check(ffi::ghostty_kitty_graphics_placement_get(
                iterator, data, out,
            ))
        };
        get(ffi::KITTY_PLACEMENT_IMAGE_ID, (&raw mut image_id).cast())?;
        get(
            ffi::KITTY_PLACEMENT_PLACEMENT_ID,
            (&raw mut placement_id).cast(),
        )?;
        get(
            ffi::KITTY_PLACEMENT_IS_VIRTUAL,
            (&raw mut is_virtual).cast(),
        )?;
        get(ffi::KITTY_PLACEMENT_X_OFFSET, (&raw mut x_offset).cast())?;
        get(ffi::KITTY_PLACEMENT_Y_OFFSET, (&raw mut y_offset).cast())?;
        get(ffi::KITTY_PLACEMENT_SOURCE_X, (&raw mut _source_x).cast())?;
        get(ffi::KITTY_PLACEMENT_SOURCE_Y, (&raw mut _source_y).cast())?;
        get(
            ffi::KITTY_PLACEMENT_SOURCE_WIDTH,
            (&raw mut _source_width).cast(),
        )?;
        get(
            ffi::KITTY_PLACEMENT_SOURCE_HEIGHT,
            (&raw mut _source_height).cast(),
        )?;
        get(
            ffi::KITTY_PLACEMENT_COLUMNS,
            (&raw mut _declared_columns).cast(),
        )?;
        get(ffi::KITTY_PLACEMENT_ROWS, (&raw mut _declared_rows).cast())?;
        get(ffi::KITTY_PLACEMENT_Z, (&raw mut z).cast())?;

        let image = ffi::ghostty_kitty_graphics_image(graphics, image_id);
        if image.is_null() {
            return Err(KittyError::Invalid);
        }
        check(ffi::ghostty_kitty_graphics_placement_render_info(
            iterator, image, terminal, &mut info,
        ))?;
    }

    Ok(Placement {
        image_id,
        placement_id,
        is_virtual,
        columns: info.grid_cols,
        rows: info.grid_rows,
        x_offset,
        y_offset,
        source: SourceRect {
            x: info.source_x,
            y: info.source_y,
            width: info.source_width,
            height: info.source_height,
        },
        viewport_pos: info
            .viewport_visible
            .then_some((info.viewport_col, info.viewport_row)),
        pixel_size: (info.pixel_width, info.pixel_height),
        z_index: z,
    })
}

/// Installed once for the whole process: the PNG decoder is global state in
/// libghostty-vt, not per terminal.
static PNG_DECODER: Once = Once::new();

pub(crate) fn install_png_decoder() {
    PNG_DECODER.call_once(|| {
        let rc = unsafe {
            ffi::ghostty_sys_set(
                ffi::SYS_OPT_DECODE_PNG,
                png_decode as ffi::DecodePngFn as *const c_void,
            )
        };
        assert_eq!(
            rc,
            ffi::SUCCESS,
            "ghostty_sys_set(decode_png) failed ({rc})"
        );
    });
}

/// Decodes PNG payloads to 8-bit RGBA8 for the VT's image storage.
unsafe extern "C" fn png_decode(
    _userdata: *mut c_void,
    allocator: *const ffi::Allocator,
    data: *const u8,
    data_len: usize,
    out: *mut ffi::SysImage,
) -> bool {
    if allocator.is_null() || out.is_null() || data.is_null() {
        return false;
    }
    let png_bytes = unsafe { std::slice::from_raw_parts(data, data_len) };
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::ALPHA | png::Transformations::STRIP_16,
    );
    let mut reader = match decoder.read_info() {
        Ok(reader) => reader,
        Err(_) => return false,
    };
    let mut pixels = vec![0; reader.output_buffer_size()];
    let info = match reader.next_frame(&mut pixels) {
        Ok(info) => info,
        Err(_) => return false,
    };
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return false;
    }
    let len = info.width as usize * info.height as usize * 4;
    if len == 0 || pixels.len() < len {
        return false;
    }

    unsafe {
        let vtable = (*allocator).vtable;
        if vtable.is_null() {
            return false;
        }
        let Some(alloc) = (*vtable).alloc else {
            return false;
        };
        let buffer = alloc((*allocator).ctx, len, 0, 0) as *mut u8;
        if buffer.is_null() {
            return false;
        }
        ptr::copy_nonoverlapping(pixels.as_ptr(), buffer, len);
        *out = ffi::SysImage {
            width: info.width,
            height: info.height,
            data: buffer,
            data_len: len,
        };
    }
    true
}
