//! Thin safe wrappers over D3D11 device/texture creation, shared by WGC
//! capture now and the Media Foundation encoder milestone later.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};

use windows::core::{Error as WinError, Interface, Result as WinResult};
use windows::Win32::Foundation::{E_FAIL, HMODULE};
#[cfg(test)]
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC,
};

/// Create a hardware D3D11 device with BGRA support (required by WGC).
pub fn create_device() -> WinResult<(ID3D11Device, ID3D11DeviceContext)> {
    create_device_with(D3D_DRIVER_TYPE_HARDWARE)
}

/// Report the driver's removal code, if any, when diagnosing an encoder stall.
pub fn device_removed_reason(device: &ID3D11Device) -> Option<i32> {
    // SAFETY: the borrowed device is live for the duration of this query.
    unsafe { device.GetDeviceRemovedReason() }.err().map(|e| e.code().0)
}

/// WARP (software) device — headless-safe, used by tests.
#[cfg(test)]
pub(crate) fn create_device_for_tests() -> WinResult<(ID3D11Device, ID3D11DeviceContext)> {
    create_device_with(D3D_DRIVER_TYPE_WARP)
}

#[cfg(test)]
pub(super) fn create_unprotected_device_for_tests() -> WinResult<(ID3D11Device, ID3D11DeviceContext)>
{
    create_device_unprotected_with(D3D_DRIVER_TYPE_WARP)
}

fn create_device_with(driver: D3D_DRIVER_TYPE) -> WinResult<(ID3D11Device, ID3D11DeviceContext)> {
    let (device, context) = create_device_unprotected_with(driver)?;
    ensure_multithread_protected(&device)?;
    Ok((device, context))
}

fn create_device_unprotected_with(
    driver: D3D_DRIVER_TYPE,
) -> WinResult<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    // SAFETY: out-params receive valid COM pointers on success; we pass no
    // adapter (driver type selects it) and no software rasterizer module.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    let device = device.expect("device out-param set on Ok");
    Ok((device, context.expect("context out-param set on Ok")))
}

/// Establish the immediate-context serialization required whenever capture,
/// conversion, readback, and encoding share a caller-provided device.
pub(crate) fn ensure_multithread_protected(device: &ID3D11Device) -> WinResult<()> {
    let mt: ID3D10Multithread = device.cast()?;
    // SAFETY: these are trivial accessors on a live COM interface. The setter
    // returns the previous value, so query again to verify the invariant.
    if !unsafe { mt.GetMultithreadProtected() }.as_bool() {
        let _ = unsafe { mt.SetMultithreadProtected(true) };
    }
    if !unsafe { mt.GetMultithreadProtected() }.as_bool() {
        return Err(WinError::new(
            E_FAIL,
            "D3D11 device did not enable multithread protection",
        ));
    }
    Ok(())
}

/// Observes the external count without taking ownership of the interface.
pub(super) fn texture_ref_count(texture: &ID3D11Texture2D) -> u32 {
    let vtable = &texture.vtable().base__.base__.base__;
    let ptr = texture.as_raw();
    // SAFETY: the caller holds a live ref. The temporary AddRef is balanced
    // on the same IUnknown; no Rust wrapper owns the temporary ref.
    unsafe {
        (vtable.AddRef)(ptr);
        (vtable.Release)(ptr)
    }
}

/// Record an idle baseline only on an unpublished texture. Reuse depends on
/// the runtime reporting distinct counts for idle and leased textures.
pub(super) fn unpublished_idle_ref_count(texture: &ID3D11Texture2D) -> Option<u32> {
    let idle = texture_ref_count(texture);
    let lease = texture.clone();
    let busy = texture_ref_count(&lease);
    (idle > 0 && idle.checked_add(1) == Some(busy)).then_some(idle)
}

#[derive(Default)]
pub(super) struct BgraTexturePool {
    size: (u32, u32),
    slots: Vec<BgraSlot>,
}

struct BgraSlot {
    texture: ID3D11Texture2D,
    idle_refs: u32,
    input: Arc<InputViewSlot>,
}

struct CachedInputView {
    enumerator: ID3D11VideoProcessorEnumerator,
    view: ID3D11VideoProcessorInputView,
    texture_refs: u32,
}

type InputViewSlot = Mutex<Option<CachedInputView>>;
static INPUT_VIEW_SLOTS: LazyLock<Mutex<HashMap<usize, Weak<InputViewSlot>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

impl BgraTexturePool {
    pub(super) fn acquire(
        &mut self,
        device: &ID3D11Device,
        width: u32,
        height: u32,
    ) -> WinResult<ID3D11Texture2D> {
        if self.size != (width, height) {
            self.slots.clear();
            self.size = (width, height);
        }
        for slot in &self.slots {
            let input = slot.input.lock().unwrap_or_else(|e| e.into_inner());
            let own_refs = slot.idle_refs + input.as_ref().map_or(0, |view| view.texture_refs);
            if texture_ref_count(&slot.texture) == own_refs {
                return Ok(slot.texture.clone());
            }
        }
        let texture = create_bgra_texture(device, width, height)?;
        if let Some(idle_refs) = (self.slots.len() < 4)
            .then(|| unpublished_idle_ref_count(&texture))
            .flatten()
        {
            let input = Arc::new(Mutex::new(None));
            INPUT_VIEW_SLOTS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(texture.as_raw() as usize, Arc::downgrade(&input));
            self.slots.push(BgraSlot {
                texture: texture.clone(),
                idle_refs,
                input,
            });
        }
        Ok(texture)
    }
}

impl Drop for BgraSlot {
    fn drop(&mut self) {
        INPUT_VIEW_SLOTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(self.texture.as_raw() as usize));
    }
}

pub(super) fn video_input_view(
    device: &ID3D11Device,
    texture: &ID3D11Texture2D,
    enumerator: &ID3D11VideoProcessorEnumerator,
    view_refs: &mut Option<u32>,
    create: impl Fn(&ID3D11Texture2D) -> WinResult<ID3D11VideoProcessorInputView>,
) -> WinResult<ID3D11VideoProcessorInputView> {
    let slot = INPUT_VIEW_SLOTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(texture.as_raw() as usize))
        .and_then(Weak::upgrade);
    let Some(slot) = slot else {
        return create(texture);
    };
    let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(view) = slot.as_ref().filter(|view| view.enumerator == *enumerator) {
        return Ok(view.view.clone());
    }
    // Measure the view's contribution on an unpublished texture. A live
    // capture texture may gain or lose consumer refs while a view is created.
    let texture_refs = match *view_refs {
        Some(refs) => refs,
        None => {
            let (width, height) = texture_size(texture);
            let probe = create_bgra_texture(device, width, height)?;
            let before = texture_ref_count(&probe);
            let view = create(&probe)?;
            let refs = texture_ref_count(&probe).saturating_sub(before);
            drop(view);
            *view_refs = Some(refs);
            refs
        }
    };
    let view = create(texture)?;
    *slot = Some(CachedInputView {
        enumerator: enumerator.clone(),
        view: view.clone(),
        texture_refs,
    });
    Ok(view)
}

pub(super) fn clear_video_input_views(enumerator: &ID3D11VideoProcessorEnumerator) {
    let registry = INPUT_VIEW_SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    for slot in registry.values().filter_map(Weak::upgrade) {
        let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot
            .as_ref()
            .is_some_and(|view| view.enumerator == *enumerator)
        {
            *slot = None;
        }
    }
}

/// Default-usage BGRA texture, e.g. the destination for a capture-frame
/// copy. RENDER_TARGET is included so the texture can feed video-processor
/// views (drivers reject input views on SHADER_RESOURCE-only textures).
pub(crate) fn create_bgra_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> WinResult<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: desc is fully initialized; out-param receives a valid pointer
    // on success.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    Ok(texture.expect("texture out-param set on Ok"))
}

/// NV12 render-target texture (video processor output / encoder input).
pub(super) fn create_nv12_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> WinResult<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: desc is fully initialized; out-param receives a valid pointer
    // on success.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    Ok(texture.expect("texture out-param set on Ok"))
}

/// CPU-readable NV12 staging texture: the FFmpeg encoder copies a
/// GPU-converted NV12 frame here and maps it to pipe contiguous bytes.
pub(super) fn create_nv12_staging(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> WinResult<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: desc is fully initialized; out-param receives a valid pointer
    // on success (checked by `?`).
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    Ok(texture.expect("CreateTexture2D succeeded but returned null"))
}

/// CPU-readable BGRA staging texture for the software encoder fallback.
pub(super) fn create_bgra_staging(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> WinResult<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    Ok(texture.expect("CreateTexture2D succeeded but returned null"))
}

pub(super) fn texture_desc(texture: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: GetDesc writes to a valid out-pointer.
    unsafe { texture.GetDesc(&mut desc) };
    desc
}

pub fn texture_size(texture: &ID3D11Texture2D) -> (u32, u32) {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: GetDesc writes to a valid out-pointer.
    unsafe { texture.GetDesc(&mut desc) };
    (desc.Width, desc.Height)
}

pub(super) fn copy_texture_region(
    context: &ID3D11DeviceContext,
    dst: &ID3D11Texture2D,
    src: &ID3D11Texture2D,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) {
    let src_box = D3D11_BOX {
        left: x,
        top: y,
        front: 0,
        right: x + width,
        bottom: y + height,
        back: 1,
    };
    unsafe {
        context.CopySubresourceRegion(dst, 0, 0, 0, 0, src, 0, Some(&src_box));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_pool_overflows_without_reusing_held_textures_then_reuses_without_allocating() {
        let (device, context) = create_device_for_tests().expect("WARP device");
        let mut pool = BgraTexturePool::default();
        let held: Vec<_> = (0..4)
            .map(|_| pool.acquire(&device, 16, 16).unwrap())
            .collect();

        let first_pixels = [0x28_u8; 16 * 16 * 4];
        let overflow_pixels = [0xC6_u8; 16 * 16 * 4];
        let upload = |texture: &ID3D11Texture2D, pixels: &[u8; 16 * 16 * 4]| {
            // SAFETY: the source contains every pixel of the live 16x16 texture.
            unsafe { context.UpdateSubresource(texture, 0, None, pixels.as_ptr().cast(), 16 * 4, 0) };
        };
        upload(&held[0], &first_pixels);
        let overflow = pool.acquire(&device, 16, 16).unwrap();
        upload(&overflow, &overflow_pixels);
        let first = super::super::nv12::read_bgra(&device, &held[0]).unwrap();
        assert_eq!(first.bytes, first_pixels);
        assert!(held.iter().all(|texture| texture != &overflow));
        for (i, texture) in held.iter().enumerate() {
            assert!(!held[..i].contains(texture));
        }
        let ids: Vec<_> = held
            .iter()
            .map(|texture| texture.as_raw() as usize)
            .collect();
        let previous_generation = held[0].clone();
        drop(held);
        for _ in 0..40 {
            assert!(ids.contains(&(pool.acquire(&device, 16, 16).unwrap().as_raw() as usize)));
        }
        assert_ne!(pool.acquire(&device, 32, 16).unwrap(), previous_generation);
    }

    #[test]
    fn multithread_guard_enables_an_unprotected_caller_device_idempotently() {
        let (device, _context) =
            create_unprotected_device_for_tests().expect("unprotected WARP device");
        let multithread: ID3D10Multithread = device.cast().expect("ID3D10Multithread");
        assert!(!unsafe { multithread.GetMultithreadProtected() }.as_bool());

        ensure_multithread_protected(&device).expect("enable multithread protection");
        assert!(unsafe { multithread.GetMultithreadProtected() }.as_bool());

        ensure_multithread_protected(&device).expect("idempotent protection check");
        assert!(unsafe { multithread.GetMultithreadProtected() }.as_bool());
    }
}
