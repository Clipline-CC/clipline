//! One-frame window previews for the custom-game picker. A preview session
//! starts only when the yellow capture border can be hidden; otherwise the
//! caller shows the app icon instead. Previews never restore or activate the
//! window.

use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureAccess, GraphicsCaptureAccessKind,
    GraphicsCaptureSession,
};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_FORMAT_SUPPORT_MIP_AUTOGEN, D3D11_RESOURCE_MISC_GENERATE_MIPS, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6};
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::UI::WindowsAndMessaging::IsIconic;

use super::nv12::{read_bgra, BgraReadback};
use super::wgc::{create_item, init_winrt, winrt_device};
use super::{d3d11, is_windows_11_or_later, window_process_id};
use crate::traits::CaptureError;
use crate::window_picker::{
    downscale_bgra_to_rgba, fit_within, preview_region, start_without_border, BorderlessCapture,
    Thumbnail,
};

/// Grab one frame of the window `raw_hwnd`, scaled to fit the box, while it
/// still belongs to `process_id`. `Ok(None)` means "show the icon": the
/// window is minimized, on an HDR display, changed owner, produced no frame
/// within `timeout`, or the border could not be hidden. Call with one
/// preview at a time per device.
pub fn capture_window_preview(
    device: &ID3D11Device,
    raw_hwnd: isize,
    process_id: u32,
    max_width: u32,
    max_height: u32,
    timeout: Duration,
) -> Result<Option<Thumbnail>, CaptureError> {
    // Handles are recycled: confirm the owner around every step that could
    // otherwise show another process's window under this card.
    let still_listed = || window_process_id(raw_hwnd) == Some(process_id);
    if !still_listed() {
        return Ok(None);
    }
    let hwnd = HWND(raw_hwnd as *mut core::ffi::c_void);
    // SAFETY: read-only query on a handle validated just above.
    if unsafe { IsIconic(hwnd) }.as_bool() || window_on_hdr_display(hwnd) {
        return Ok(None);
    }

    let _apartment = init_winrt()?;
    let init = |e: windows::core::Error| CaptureError::Init(e.to_string());
    // SAFETY: CreateForWindow only reads the handle validated above.
    let item = create_item(|interop| unsafe { interop.CreateForWindow(hwnd) })?;
    if !still_listed() {
        return Ok(None);
    }
    d3d11::ensure_multithread_protected(device).map_err(init)?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt_device(device).map_err(init)?,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        item.Size().map_err(init)?,
    )
    .map_err(init)?;
    let session = pool.CreateCaptureSession(&item).map_err(init)?;

    let preview = (|| {
        let _ = session.SetIsCursorCaptureEnabled(false);
        if !start_without_border(&mut PreviewSession(&session)).map_err(CaptureError::Init)? {
            return Ok(None);
        }
        let deadline = Instant::now() + timeout;
        let frame = loop {
            if let Ok(frame) = pool.TryGetNextFrame() {
                break frame;
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let content = frame.ContentSize().map_err(init)?;
        let access: IDirect3DDxgiInterfaceAccess =
            frame.Surface().map_err(init)?.cast().map_err(init)?;
        // SAFETY: the surface is a live IDirect3D surface backed by an
        // ID3D11Texture2D; GetInterface AddRefs it.
        let texture: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(init)?;
        let (surface_width, surface_height) = d3d11::texture_size(&texture);
        let Some((width, height)) =
            preview_region(content.Width, content.Height, surface_width, surface_height)
        else {
            return Ok(None);
        };
        let (readback, width, height) =
            read_preview_bgra(device, &texture, (width, height), (max_width, max_height))
                .map_err(init)?;
        let _ = frame.Close();
        Ok(downscale_bgra_to_rgba(
            &readback.bytes,
            width,
            height,
            readback.stride,
            max_width,
            max_height,
        ))
    })();
    let _ = session.Close();
    let _ = pool.Close();
    if !still_listed() {
        return Ok(None);
    }
    preview
}

fn read_preview_bgra(
    device: &ID3D11Device,
    texture: &ID3D11Texture2D,
    (width, height): (u32, u32),
    target: (u32, u32),
) -> windows::core::Result<(BgraReadback, u32, u32)> {
    if let Some(mip) = preview_mip_texture(device, texture, (width, height), target) {
        if let Ok(readback) = read_bgra(device, &mip) {
            let (width, height) = (readback.width, readback.height);
            return Ok((readback, width, height));
        }
    }
    Ok((read_bgra(device, texture)?, width, height))
}

fn preview_mip_texture(
    device: &ID3D11Device,
    source: &ID3D11Texture2D,
    (width, height): (u32, u32),
    (max_width, max_height): (u32, u32),
) -> Option<ID3D11Texture2D> {
    let mut level = 0;
    let (mut mip_width, mut mip_height) = (width, height);
    while mip_width / 2 >= max_width.max(1) && mip_height / 2 >= max_height.max(1) {
        level += 1;
        mip_width /= 2;
        mip_height /= 2;
    }
    if level == 0 {
        return None;
    }

    let format = DXGI_FORMAT_B8G8R8A8_UNORM;
    let source_desc = d3d11::texture_desc(source);
    if source_desc.Format != format
        || source_desc.SampleDesc.Count != 1
        || width > source_desc.Width
        || height > source_desc.Height
    {
        return None;
    }
    // SAFETY: capability query on the preview's live device.
    if unsafe { device.CheckFormatSupport(format) }.ok()?
        & D3D11_FORMAT_SUPPORT_MIP_AUTOGEN.0 as u32
        == 0
    {
        return None;
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: level + 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
        ..Default::default()
    };
    let create_texture = |desc: &D3D11_TEXTURE2D_DESC| {
        let mut texture = None;
        // SAFETY: desc describes a valid single-sample BGRA texture; no initial data.
        unsafe { device.CreateTexture2D(desc, None, Some(&mut texture)) }.ok()?;
        texture
    };
    let mips = create_texture(&desc)?;
    let output = create_texture(&D3D11_TEXTURE2D_DESC {
        Width: mip_width,
        Height: mip_height,
        MipLevels: 1,
        BindFlags: 0,
        MiscFlags: 0,
        ..desc
    })?;

    let mut view = None;
    // SAFETY: mips has shader-resource binding and a color format supporting
    // automatic mips; the default view spans its whole mip chain.
    unsafe { device.CreateShaderResourceView(&mips, None, Some(&mut view)) }.ok()?;
    let view = view?;
    // SAFETY: getter on the preview's live device.
    let context = unsafe { device.GetImmediateContext() }.ok()?;
    d3d11::copy_texture_region(&context, &mips, source, 0, 0, width, height);
    // SAFETY: mip zero contains only the validated WGC content region. The
    // last mip matches output in size, format and sample count.
    unsafe {
        context.GenerateMips(&view);
        context.CopySubresourceRegion(&output, 0, 0, 0, 0, &mips, level, None);
    }
    Some(output)
}

/// Decode and scale an oversized image with the installed Windows codecs.
/// Small images and images that WIC cannot decode have no replacement.
pub fn downscale_image_thumbnail(
    bytes: &[u8],
    resize_threshold: u32,
    max_side: u32,
) -> Option<Thumbnail> {
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
        WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
        WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::SHCreateMemStream;

    const MAX_SOURCE_DIMENSION: u32 = 16_384;

    u32::try_from(bytes.len()).ok()?;
    let _apartment = init_winrt().ok()?;
    // SAFETY: COM is initialized on this thread and the stream, decoder and
    // scaler stay alive through CopyPixels. Its checked, tightly packed RGBA
    // buffer covers the full scaled image.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = SHCreateMemStream(Some(bytes))?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height).ok()?;
        let source_side = width.max(height);
        if width == 0
            || height == 0
            || source_side <= resize_threshold
            || source_side > MAX_SOURCE_DIMENSION
        {
            return None;
        }
        let (width, height) = fit_within(width, height, max_side, max_side);
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&converter, width, height, WICBitmapInterpolationModeFant)
            .ok()?;
        let stride = width.checked_mul(4)?;
        let mut rgba = vec![0; stride.checked_mul(height)? as usize];
        scaler
            .CopyPixels(std::ptr::null(), stride, &mut rgba)
            .ok()?;
        Some(Thumbnail {
            width,
            height,
            rgba,
        })
    }
}

struct PreviewSession<'a>(&'a GraphicsCaptureSession);

impl BorderlessCapture for PreviewSession<'_> {
    fn borderless_supported(&mut self) -> bool {
        is_windows_11_or_later()
    }

    /// `IsBorderRequired = false` is silently ignored until borderless access
    /// is granted, so it must be requested and come back `Allowed`.
    fn request_borderless_access(&mut self) -> bool {
        GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
            .and_then(|request| request.join())
            .is_ok_and(|status| status == AppCapabilityAccessStatus::Allowed)
    }

    fn hide_border(&mut self) -> bool {
        self.0.SetIsBorderRequired(false).is_ok()
    }

    fn start(&mut self) -> Result<(), String> {
        self.0.StartCapture().map_err(|error| error.to_string())
    }
}

/// BGRA8 captures of HDR content look washed out, so those windows get an
/// icon. Unknown displays count as SDR.
fn window_on_hdr_display(hwnd: HWND) -> bool {
    // SAFETY: MonitorFromWindow only reads the handle; the DXGI calls below
    // are COM queries on objects owned by this function.
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return false;
        };
        for adapter_index in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(adapter_index) else {
                return false;
            };
            for output_index in 0.. {
                let Ok(output) = adapter.EnumOutputs(output_index) else {
                    break;
                };
                if output.GetDesc().is_ok_and(|desc| desc.Monitor == monitor) {
                    return output.cast::<IDXGIOutput6>().is_ok_and(|output| {
                        output.GetDesc1().is_ok_and(|desc| {
                            desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
                        })
                    });
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

    #[test]
    fn slice3_preview_reads_a_cropped_mip_without_full_resolution_cpu_buffer() {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
        };
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
        };

        let (device, _) = d3d11::create_device_for_tests().expect("WARP D3D11 device");
        let mut pixels = vec![0u32; 650 * 370];
        for row in pixels.as_chunks_mut::<650>().0.iter_mut().take(360) {
            row[..640].fill(0xFF806040);
        }
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: 650 * 4,
            SysMemSlicePitch: 0,
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 650,
            Height: 370,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            ..Default::default()
        };
        let mut source = None;
        // SAFETY: data contains the complete texture described above.
        unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut source)) }.unwrap();
        let (readback, width, height) =
            read_preview_bgra(&device, &source.unwrap(), (640, 360), (320, 180)).unwrap();
        assert_eq!((width, height), (320, 180));
        assert_eq!((readback.width, readback.height), (320, 180));
        assert_eq!(readback.bytes.len(), 320 * 180 * 4);
        assert!(readback
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [0x40, 0x60, 0x80, 0xFF]));
    }

    #[test]
    fn previews_the_taskbar_and_refuses_a_stale_owner() {
        if std::env::var_os("CI").is_some() {
            eprintln!("skipping device test on CI");
            return;
        }
        // SAFETY: FindWindowW only reads the class name.
        let Ok(taskbar) = (unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }) else {
            eprintln!("skipping: no taskbar window");
            return;
        };
        let raw = taskbar.0 as isize;
        let owner = window_process_id(raw).expect("taskbar has an owner");
        let (device, _) = d3d11::create_device().expect("D3D11 device");
        let timeout = Duration::from_millis(750);

        let stale = capture_window_preview(&device, raw, owner.wrapping_add(1), 320, 180, timeout);
        assert_eq!(stale.unwrap(), None, "a different owner must never be captured");

        let preview = capture_window_preview(&device, raw, owner, 320, 180, timeout).unwrap();
        if !is_windows_11_or_later() {
            assert_eq!(preview, None, "no border-free preview before Windows 11");
            return;
        }
        let Some(thumbnail) = preview else {
            eprintln!("no taskbar preview (HDR display or borderless access denied)");
            return;
        };
        assert!(thumbnail.width <= 320 && thumbnail.height <= 180);
        assert_eq!(
            thumbnail.rgba.len(),
            thumbnail.width as usize * thumbnail.height as usize * 4
        );
        assert!(thumbnail.rgba.chunks(4).all(|pixel| pixel[3] == u8::MAX));
    }
}
