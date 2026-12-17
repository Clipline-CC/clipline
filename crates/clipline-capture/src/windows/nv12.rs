//! GPU BGRA→NV12 conversion + scaling via the D3D11 video processor —
//! WGC delivers BGRA, H.264 encoder MFTs consume NV12; ddoc §3/§7 require
//! the path to stay on the GPU.

use std::collections::VecDeque;

use windows::core::{Error as WinError, Interface, Result as WinResult};
use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
    D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0, D3D11_VIDEO_COLOR_RGBA,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device, ID3D11DeviceContext, ID3D11Resource,
    ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor,
    ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL,
};

use crate::cpu_video::{CpuCropRect, CpuVideoConverter};
use crate::traits::EncodeError;
use crate::video_layout::{VideoFit, destination_rect};
use crate::windows::d3d11;

pub mod thumbnail;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl CropRect {
    pub fn in_frame(self, frame_width: u32, frame_height: u32) -> Option<Self> {
        let right = self.x.checked_add(self.width)?;
        let bottom = self.y.checked_add(self.height)?;
        if self.width < 2 || self.height < 2 || right > frame_width || bottom > frame_height {
            return None;
        }
        Some(self)
    }

    pub fn from_i32_in_frame(
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        frame_width: i32,
        frame_height: i32,
    ) -> Option<Self> {
        if x < 0 || y < 0 {
            return None;
        }
        let frame_width = u32::try_from(frame_width).ok()?;
        let frame_height = u32::try_from(frame_height).ok()?;
        Self {
            x: u32::try_from(x).ok()?,
            y: u32::try_from(y).ok()?,
            width: u32::try_from(width).ok()?,
            height: u32::try_from(height).ok()?,
        }
        .in_frame(frame_width, frame_height)
    }

    pub fn is_full_frame(self, frame_width: u32, frame_height: u32) -> bool {
        self.x == 0 && self.y == 0 && self.width == frame_width && self.height == frame_height
    }

    fn to_rect(self) -> RECT {
        RECT {
            left: self.x as i32,
            top: self.y as i32,
            right: (self.x + self.width) as i32,
            bottom: (self.y + self.height) as i32,
        }
    }
}

/// One converter per recording. The MP4 output size stays fixed, but window
/// captures can resize, so the video processor is rebuilt when input changes.
pub struct VideoConverter {
    device: ID3D11Device,
    video_context: ID3D11VideoContext,
    video_device: ID3D11VideoDevice,
    processor: ID3D11VideoProcessor,
    enumerator: ID3D11VideoProcessorEnumerator,
    in_width: u32,
    in_height: u32,
    out_width: u32,
    out_height: u32,
    crop: Option<CropRect>,
    fit: VideoFit,
    rects: Option<(RECT, RECT)>,
    input_view_refs: Option<u32>,
    output_slots: Vec<Nv12Slot>,
}

struct Nv12Slot {
    texture: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
    idle_refs: u32,
}

impl VideoConverter {
    pub fn new(
        device: &ID3D11Device,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
    ) -> WinResult<Self> {
        Self::new_with_crop(device, in_w, in_h, out_w, out_h, None)
    }

    pub fn new_with_crop(
        device: &ID3D11Device,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        crop: Option<CropRect>,
    ) -> WinResult<Self> {
        conversion_rects(in_w, in_h, out_w, out_h, crop, VideoFit::Stretch)?;
        d3d11::ensure_multithread_protected(device)?;
        let video_device: ID3D11VideoDevice = device.cast()?;
        // SAFETY: trivial getter on a valid device.
        let video_context: ID3D11VideoContext = unsafe { device.GetImmediateContext()? }.cast()?;
        let (enumerator, processor) =
            create_video_processor(&video_device, in_w, in_h, out_w, out_h)?;
        configure_video_processor_color_spaces(&video_context, &processor);
        Ok(Self {
            device: device.clone(),
            video_context,
            video_device,
            processor,
            enumerator,
            in_width: in_w,
            in_height: in_h,
            out_width: out_w,
            out_height: out_h,
            crop,
            fit: VideoFit::Stretch,
            rects: None,
            input_view_refs: None,
            output_slots: Vec::new(),
        })
    }

    /// Placement for later frames. The output is already filled with black
    /// before each blit, so a contained source gets black bars.
    pub fn set_fit(&mut self, fit: VideoFit) {
        self.fit = fit;
    }

    /// Convert into an idle output slot, or allocate overflow while all are leased.
    pub fn convert(&mut self, bgra: &ID3D11Texture2D) -> WinResult<ID3D11Texture2D> {
        self.convert_inner(bgra, true)
    }

    pub(super) fn convert_unpooled(
        &mut self,
        bgra: &ID3D11Texture2D,
    ) -> WinResult<ID3D11Texture2D> {
        self.convert_inner(bgra, false)
    }

    fn convert_inner(&mut self, bgra: &ID3D11Texture2D, pool: bool) -> WinResult<ID3D11Texture2D> {
        let (in_width, in_height) = d3d11::texture_size(bgra);
        let (source_rect, dest_rect) = conversion_rects(
            in_width,
            in_height,
            self.out_width,
            self.out_height,
            self.crop,
            self.fit,
        )?;
        if (in_width, in_height) != (self.in_width, self.in_height) {
            let (enumerator, processor) = create_video_processor(
                &self.video_device,
                in_width,
                in_height,
                self.out_width,
                self.out_height,
            )?;
            configure_video_processor_color_spaces(&self.video_context, &processor);
            d3d11::clear_video_input_views(&self.enumerator);
            self.output_slots.clear();
            self.input_view_refs = None;
            self.rects = None;
            self.enumerator = enumerator;
            self.processor = processor;
            self.in_width = in_width;
            self.in_height = in_height;
        }
        let in_view = d3d11::video_input_view(
            &self.device,
            bgra,
            &self.enumerator,
            &mut self.input_view_refs,
            |texture| create_input_view(&self.video_device, &self.enumerator, texture),
        )?;
        let (texture, out_view) = self.output_slot(pool)?;

        if self.rects != Some((source_rect, dest_rect)) {
            self.configure_rects(source_rect, dest_rect);
            self.rects = Some((source_rect, dest_rect));
        }
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: std::mem::ManuallyDrop::new(Some(in_view)),
            ..Default::default()
        };
        // SAFETY: processor/views are live; one enabled stream, no past or
        // future frames. ManuallyDrop field: we drop the view after the call.
        let result = unsafe {
            self.video_context.VideoProcessorBlt(
                &self.processor,
                &out_view,
                0,
                std::slice::from_ref(&stream),
            )
        };
        drop(std::mem::ManuallyDrop::into_inner(stream.pInputSurface));
        result?;
        Ok(texture)
    }

    fn output_slot(
        &mut self,
        pool: bool,
    ) -> WinResult<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)> {
        if pool {
            for slot in &self.output_slots {
                if d3d11::texture_ref_count(&slot.texture) == slot.idle_refs {
                    return Ok((slot.texture.clone(), slot.view.clone()));
                }
            }
        }
        let texture = d3d11::create_nv12_texture(&self.device, self.out_width, self.out_height)?;
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut view = None;
        // SAFETY: texture is a render-target NV12 texture on self.device.
        unsafe {
            self.video_device.CreateVideoProcessorOutputView(
                &texture,
                &self.enumerator,
                &desc,
                Some(&mut view),
            )?;
        }
        let view = view.expect("output view set on success");
        if let Some(idle_refs) = (pool && self.output_slots.len() < 6)
            .then(|| d3d11::unpublished_idle_ref_count(&texture))
            .flatten()
        {
            self.output_slots.push(Nv12Slot {
                texture: texture.clone(),
                view: view.clone(),
                idle_refs,
            });
        }
        Ok((texture, view))
    }

    fn configure_rects(&self, source_rect: RECT, dest_rect: RECT) {
        let target_rect = RECT {
            left: 0,
            top: 0,
            right: self.out_width as i32,
            bottom: self.out_height as i32,
        };
        let background = D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 {
                RGBA: D3D11_VIDEO_COLOR_RGBA {
                    R: 0.0,
                    G: 0.0,
                    B: 0.0,
                    A: 1.0,
                },
            },
        };
        // SAFETY: live processor; validated source/destination rectangles. Fill
        // the output first so unused pixels stay defined if a blit is clipped.
        unsafe {
            self.video_context.VideoProcessorSetStreamSourceRect(
                &self.processor,
                0,
                true,
                Some(&source_rect),
            );
            self.video_context.VideoProcessorSetStreamDestRect(
                &self.processor,
                0,
                true,
                Some(&dest_rect),
            );
            self.video_context.VideoProcessorSetOutputTargetRect(
                &self.processor,
                true,
                Some(&target_rect),
            );
            self.video_context.VideoProcessorSetOutputBackgroundColor(
                &self.processor,
                false,
                &background,
            );
        }
    }
}

impl Drop for VideoConverter {
    fn drop(&mut self) {
        d3d11::clear_video_input_views(&self.enumerator);
    }
}

fn create_input_view(
    video_device: &ID3D11VideoDevice,
    enumerator: &ID3D11VideoProcessorEnumerator,
    texture: &ID3D11Texture2D,
) -> WinResult<ID3D11VideoProcessorInputView> {
    let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
        FourCC: 0,
        ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_VPIV {
                MipSlice: 0,
                ArraySlice: 0,
            },
        },
    };
    let mut view = None;
    // SAFETY: texture and enumerator are live on the same device.
    unsafe {
        video_device.CreateVideoProcessorInputView(texture, enumerator, &desc, Some(&mut view))?;
    }
    Ok(view.expect("input view set on success"))
}

fn conversion_rects(
    in_w: u32,
    in_h: u32,
    out_w: u32,
    out_h: u32,
    crop: Option<CropRect>,
    fit: VideoFit,
) -> WinResult<(RECT, RECT)> {
    if in_w > i32::MAX as u32 || in_h > i32::MAX as u32 {
        return Err(WinError::new(
            E_FAIL,
            "input dimensions exceed RECT coordinates",
        ));
    }
    let source = crop
        .unwrap_or(CropRect {
            x: 0,
            y: 0,
            width: in_w,
            height: in_h,
        })
        .in_frame(in_w, in_h)
        .ok_or_else(|| WinError::new(E_FAIL, "source crop is outside the current frame"))?;
    let dest = destination_rect(fit, source.width, source.height, out_w, out_h)
        .map_err(|message| WinError::new(E_FAIL, message))?;
    Ok((
        source.to_rect(),
        RECT {
            left: dest.x as i32,
            top: dest.y as i32,
            right: (dest.x + dest.width) as i32,
            bottom: (dest.y + dest.height) as i32,
        },
    ))
}

fn create_video_processor(
    video_device: &ID3D11VideoDevice,
    in_w: u32,
    in_h: u32,
    out_w: u32,
    out_h: u32,
) -> WinResult<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor)> {
    let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        InputFrameRate: DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        },
        InputWidth: in_w,
        InputHeight: in_h,
        OutputFrameRate: DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        },
        OutputWidth: out_w,
        OutputHeight: out_h,
        Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    };
    // SAFETY: desc is fully initialized; out-params are valid.
    let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&desc)? };
    // SAFETY: enumerator is valid; rate-conversion caps index 0 always exists.
    let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0)? };
    Ok((enumerator, processor))
}

fn configure_video_processor_color_spaces(
    video_context: &ID3D11VideoContext,
    processor: &ID3D11VideoProcessor,
) {
    // WGC gives us SDR BGRA in full-range RGB. Encoders receive NV12, which
    // standard players expect as limited-range Rec.709 for screen recordings.
    // Letting drivers infer this caused dark/saturated clips on some systems.
    if let Ok(ctx1) = video_context.cast::<ID3D11VideoContext1>() {
        unsafe {
            ctx1.VideoProcessorSetStreamColorSpace1(
                processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            ctx1.VideoProcessorSetOutputColorSpace1(
                processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
        }
        return;
    }

    // Older D3D11.0 fallback: Usage=playback, RGB input full-range, YCbCr
    // output with BT.709 matrix and 16-235 nominal range.
    let rgb_full_709 = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
        _bitfield: (2 << 4),
    };
    let ycbcr_limited_709 = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
        _bitfield: (1 << 2) | (1 << 4),
    };
    unsafe {
        video_context.VideoProcessorSetStreamColorSpace(processor, 0, &rgb_full_709);
        video_context.VideoProcessorSetOutputColorSpace(processor, &ycbcr_limited_709);
    }
}

/// Synchronous readback for one-off callers. Encoders keep a ReadbackRing
/// and submit the next GPU copy before taking the older result.
pub fn read_nv12(device: &ID3D11Device, src: &ID3D11Texture2D) -> WinResult<Vec<u8>> {
    let mut ring = ReadbackRing::default();
    ring.submit_format(device, src, (), Some(DXGI_FORMAT_NV12))?;
    ring.take()?;
    Ok(ring.bytes)
}

pub(crate) struct CpuReadbackConverter {
    converter: CpuVideoConverter,
    crop: Option<CpuCropRect>,
    input_width: u32,
    input_height: u32,
    output_width: u32,
    output_height: u32,
    fit: VideoFit,
    configured_fit: VideoFit,
    bytes: Vec<u8>,
}

impl CpuReadbackConverter {
    pub(crate) fn new(
        input_width: u32,
        input_height: u32,
        crop: Option<CropRect>,
        output_width: u32,
        output_height: u32,
    ) -> Result<Self, EncodeError> {
        let crop = crop.map(|rect| CpuCropRect {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        });
        let converter =
            CpuVideoConverter::new(input_width, input_height, crop, output_width, output_height)
                .map_err(|e| EncodeError::Backend(format!("CPU NV12 converter: {e}")))?;
        Ok(Self {
            converter,
            crop,
            input_width,
            input_height,
            output_width,
            output_height,
            fit: VideoFit::Stretch,
            configured_fit: VideoFit::Stretch,
            bytes: Vec::new(),
        })
    }

    pub(crate) fn fit(&self) -> VideoFit {
        self.fit
    }

    pub(crate) fn set_fit(&mut self, fit: VideoFit) -> Result<(), EncodeError> {
        self.configure(self.input_width, self.input_height, fit)?;
        self.fit = fit;
        Ok(())
    }

    pub(crate) fn convert(
        &mut self,
        frame: &ReadbackFrame<'_, (f64, VideoFit)>,
    ) -> Result<&[u8], EncodeError> {
        self.configure(frame.width, frame.height, frame.metadata.1)?;
        self.converter
            .convert_into(frame.bytes, frame.stride, &mut self.bytes)
            .map_err(|e| EncodeError::Backend(format!("CPU NV12 convert: {e}")))
    }

    fn configure(&mut self, width: u32, height: u32, fit: VideoFit) -> Result<(), EncodeError> {
        if (self.input_width, self.input_height, self.configured_fit) != (width, height, fit) {
            self.converter = CpuVideoConverter::new_fitted(
                width,
                height,
                self.crop,
                self.output_width,
                self.output_height,
                fit,
            )
            .map_err(|e| EncodeError::Backend(format!("CPU NV12 converter layout: {e}")))?;
            (self.input_width, self.input_height, self.configured_fit) = (width, height, fit);
        }
        Ok(())
    }
}

pub(crate) struct ReadbackRing<T> {
    context: Option<ID3D11DeviceContext>,
    slots: [Option<StagingSlot>; 2],
    pending: VecDeque<(usize, T)>,
    next: usize,
    bytes: Vec<u8>,
}

struct StagingSlot {
    resource: ID3D11Resource,
    format: DXGI_FORMAT,
    width: u32,
    height: u32,
}

pub(crate) struct ReadbackFrame<'a, T> {
    pub(crate) metadata: T,
    pub(crate) bytes: &'a [u8],
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) stride: usize,
}

impl<T> Default for ReadbackRing<T> {
    fn default() -> Self {
        Self {
            context: None,
            slots: [None, None],
            pending: VecDeque::new(),
            next: 0,
            bytes: Vec::new(),
        }
    }
}

impl<T> ReadbackRing<T> {
    pub(crate) fn len(&self) -> usize {
        self.pending.len()
    }

    pub(crate) fn submit(
        &mut self,
        device: &ID3D11Device,
        src: &ID3D11Texture2D,
        metadata: T,
    ) -> WinResult<()> {
        self.submit_format(device, src, metadata, None)
    }

    fn submit_format(
        &mut self,
        device: &ID3D11Device,
        src: &ID3D11Texture2D,
        metadata: T,
        expected_format: Option<DXGI_FORMAT>,
    ) -> WinResult<()> {
        if self.len() == self.slots.len() {
            return Err(WinError::new(E_FAIL, "GPU readback ring is full"));
        }
        let desc = d3d11::texture_desc(src);
        let (width, height, format) = (desc.Width, desc.Height, desc.Format);
        if expected_format.is_some_and(|expected| expected != format)
            || desc.ArraySize != 1
            || desc.MipLevels != 1
            || desc.SampleDesc.Count != 1
        {
            return Err(WinError::new(
                E_FAIL,
                "unsupported GPU readback texture layout",
            ));
        }
        if self.context.is_none() {
            d3d11::ensure_multithread_protected(device)?;
            // SAFETY: trivial getter on a live device.
            self.context = Some(unsafe { device.GetImmediateContext()? });
        }
        let slot = &mut self.slots[self.next];
        if slot
            .as_ref()
            .is_none_or(|slot| (slot.width, slot.height, slot.format) != (width, height, format))
        {
            let staging = match format {
                DXGI_FORMAT_NV12 => d3d11::create_nv12_staging(device, width, height)?,
                DXGI_FORMAT_B8G8R8A8_UNORM => d3d11::create_bgra_staging(device, width, height)?,
                _ => {
                    return Err(WinError::new(
                        E_FAIL,
                        "unsupported GPU readback texture format",
                    ));
                }
            };
            *slot = Some(StagingSlot {
                resource: staging.cast()?,
                format,
                width,
                height,
            });
        }
        let slot = slot.as_ref().expect("staging slot allocated");
        let context = self.context.as_ref().expect("readback context initialized");
        // SAFETY: both resources are live on the encoder's device with
        // matching dimensions, format and subresource layout.
        unsafe { context.CopyResource(&slot.resource, src) };
        self.pending.push_back((self.next, metadata));
        self.next = (self.next + 1) % self.slots.len();
        Ok(())
    }

    pub(crate) fn take(&mut self) -> WinResult<Option<ReadbackFrame<'_, T>>> {
        self.map_next(false)
    }

    fn map_next(&mut self, nonblocking: bool) -> WinResult<Option<ReadbackFrame<'_, T>>> {
        use windows::Win32::Graphics::{Direct3D11::D3D11_MAP_FLAG_DO_NOT_WAIT, Dxgi::DXGI_ERROR_WAS_STILL_DRAWING};
        let Some((index, metadata)) = self.pending.pop_front() else {
            return Ok(None);
        };
        let slot = self.slots[index].as_ref().expect("pending staging slot");
        let context = self.context.as_ref().expect("pending readback context");
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let flags = if nonblocking { D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32 } else { 0 };
        // SAFETY: this is a CPU-readable staging resource. The guard unmaps
        // it on all paths after Map succeeds.
        if let Err(e) = unsafe { context.Map(&slot.resource, 0, D3D11_MAP_READ, flags, Some(&mut mapped)) } {
            if nonblocking && e.code() == DXGI_ERROR_WAS_STILL_DRAWING {
                self.pending.push_front((index, metadata));
                return Ok(None);
            }
            return Err(e);
        }
        let _map = D3d11ReadMap::new(context, &slot.resource);
        let pitch = mapped.RowPitch as usize;
        let (row_bytes, rows, packed_len) = if slot.format == DXGI_FORMAT_NV12 {
            let layout = nv12_readback_layout(slot.width, slot.height, mapped.RowPitch)?;
            (
                layout.row_bytes,
                layout.rows + layout.uv_rows,
                layout.packed_len,
            )
        } else {
            let row_bytes = (slot.width as usize)
                .checked_mul(4)
                .ok_or_else(|| WinError::new(E_FAIL, "BGRA row size overflow"))?;
            let rows = slot.height as usize;
            if pitch < row_bytes
                || rows == 0
                || pitch
                    .checked_mul(rows - 1)
                    .and_then(|offset| offset.checked_add(row_bytes))
                    .is_none_or(|span| span > isize::MAX as usize)
            {
                return Err(WinError::new(E_FAIL, "invalid mapped BGRA size or pitch"));
            }
            (row_bytes, rows, row_bytes * rows)
        };
        if mapped.pData.is_null() {
            return Err(WinError::new(E_FAIL, "invalid mapped texture pointer"));
        }
        self.bytes.clear();
        self.bytes.reserve(packed_len);
        let base = mapped.pData.cast::<u8>();
        for row in 0..rows {
            // SAFETY: the validated span covers every visible row. Skip
            // row padding so the slice contains only initialized pixels.
            let source = unsafe { std::slice::from_raw_parts(base.add(row * pitch), row_bytes) };
            self.bytes.extend_from_slice(source);
        }
        Ok(Some(ReadbackFrame {
            metadata,
            bytes: &self.bytes,
            width: slot.width,
            height: slot.height,
            stride: row_bytes,
        }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Nv12ReadbackLayout {
    row_bytes: usize,
    rows: usize,
    uv_rows: usize,
    pitch: usize,
    y_len: usize,
    uv_offset: usize,
    packed_len: usize,
    mapped_span: usize,
}

fn nv12_readback_layout(width: u32, height: u32, row_pitch: u32) -> WinResult<Nv12ReadbackLayout> {
    if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err(WinError::new(
            E_FAIL,
            "invalid mapped NV12 texture dimensions",
        ));
    }
    let row_bytes =
        usize::try_from(width).map_err(|_| WinError::new(E_FAIL, "NV12 row size overflow"))?;
    let rows =
        usize::try_from(height).map_err(|_| WinError::new(E_FAIL, "NV12 row count overflow"))?;
    let uv_rows = rows / 2;
    let pitch =
        usize::try_from(row_pitch).map_err(|_| WinError::new(E_FAIL, "NV12 row pitch overflow"))?;
    if pitch < row_bytes {
        return Err(WinError::new(E_FAIL, "invalid mapped NV12 row pitch"));
    }
    let y_len = row_bytes
        .checked_mul(rows)
        .ok_or_else(|| WinError::new(E_FAIL, "NV12 Y-plane size overflow"))?;
    let uv_len = row_bytes
        .checked_mul(uv_rows)
        .ok_or_else(|| WinError::new(E_FAIL, "NV12 UV-plane size overflow"))?;
    let packed_len = y_len
        .checked_add(uv_len)
        .ok_or_else(|| WinError::new(E_FAIL, "NV12 readback size overflow"))?;
    let uv_offset = pitch
        .checked_mul(rows)
        .ok_or_else(|| WinError::new(E_FAIL, "NV12 UV offset overflow"))?;
    let final_uv_offset = pitch
        .checked_mul(uv_rows - 1)
        .and_then(|offset| offset.checked_add(row_bytes))
        .ok_or_else(|| WinError::new(E_FAIL, "NV12 mapped span overflow"))?;
    let mapped_span = uv_offset
        .checked_add(final_uv_offset)
        .filter(|span| *span <= isize::MAX as usize)
        .ok_or_else(|| WinError::new(E_FAIL, "NV12 mapped span overflow"))?;
    Ok(Nv12ReadbackLayout {
        row_bytes,
        rows,
        uv_rows,
        pitch,
        y_len,
        uv_offset,
        packed_len,
        mapped_span,
    })
}

struct D3d11ReadMap<'a> {
    context: &'a ID3D11DeviceContext,
    resource: &'a ID3D11Resource,
}

impl<'a> D3d11ReadMap<'a> {
    fn new(context: &'a ID3D11DeviceContext, resource: &'a ID3D11Resource) -> Self {
        Self { context, resource }
    }
}

impl Drop for D3d11ReadMap<'_> {
    fn drop(&mut self) {
        // SAFETY: the guard is created exactly once after a successful Map
        // and owns the corresponding single Unmap on every exit path.
        unsafe { self.context.Unmap(self.resource, 0) };
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct BgraReadback {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub stride: usize,
}

/// One-off BGRA readback for previews, including on WARP.
pub fn read_bgra(device: &ID3D11Device, src: &ID3D11Texture2D) -> WinResult<BgraReadback> {
    let mut ring = ReadbackRing::default();
    ring.submit_format(device, src, (), Some(DXGI_FORMAT_B8G8R8A8_UNORM))?;
    let Some(frame) = ring.take()? else {
        unreachable!("one readback was submitted")
    };
    let (width, height, stride) = (frame.width, frame.height, frame.stride);
    Ok(BgraReadback {
        bytes: ring.bytes,
        width,
        height,
        stride,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_layout_uses_crop_shape_and_rejects_shrunk_input() {
        let crop = Some(CropRect {
            x: 16,
            y: 8,
            width: 32,
            height: 24,
        });
        let (_, dest) = conversion_rects(96, 64, 64, 64, crop, VideoFit::Stretch).unwrap();
        assert_eq!(
            (dest.left, dest.top, dest.right, dest.bottom),
            (0, 0, 64, 64)
        );
        assert!(conversion_rects(40, 24, 64, 64, crop, VideoFit::Stretch).is_err());
        assert!(conversion_rects(0, 64, 64, 64, None, VideoFit::Stretch).is_err());
    }

    #[test]
    fn contain_layout_centers_the_source_shape() {
        let (_, dest) = conversion_rects(1280, 720, 1920, 1080, None, VideoFit::Contain).unwrap();
        assert_eq!(
            (dest.left, dest.top, dest.right, dest.bottom),
            (0, 0, 1920, 1080)
        );
        let (_, dest) = conversion_rects(1440, 1080, 1920, 1080, None, VideoFit::Contain).unwrap();
        assert_eq!(
            (dest.left, dest.top, dest.right, dest.bottom),
            (240, 0, 1680, 1080)
        );
    }

    #[test]
    fn hardware_conversion_fills_the_output_after_resize_and_crop() {
        if std::env::var_os("CI").is_some() {
            return;
        }
        let (device, context) = match d3d11::create_device() {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("SKIP: no hardware D3D11 device: {e}");
                return;
            }
        };
        let mut conv = match VideoConverter::new(&device, 128, 64, 64, 64) {
            Ok(converter) => converter,
            Err(e) => {
                eprintln!("SKIP: video processor unavailable: {e}");
                return;
            }
        };
        for (width, height, crop) in [
            (128, 64, None),
            (64, 128, None),
            (64, 64, None),
            (
                128,
                64,
                Some(CropRect {
                    x: 16,
                    y: 8,
                    width: 32,
                    height: 48,
                }),
            ),
        ] {
            conv.crop = crop;
            let src = d3d11::create_bgra_texture(&device, width, height).unwrap();
            let pixels = vec![255u8; (width * height * 4) as usize];
            let resource: ID3D11Resource = src.cast().unwrap();
            // SAFETY: initialized BGRA bytes cover every row of the live texture.
            unsafe {
                context.UpdateSubresource(&resource, 0, None, pixels.as_ptr().cast(), width * 4, 0);
            }
            let output = conv.convert(&src).unwrap();
            let bytes = read_nv12(&device, &output).unwrap();
            for y in 0..64 {
                for x in 0..64 {
                    assert!(
                        (i16::from(bytes[y * 64 + x]) - 235).abs() <= 3,
                        "source {width}x{height}, pixel ({x},{y}): {} expected filled content",
                        bytes[y * 64 + x]
                    );
                }
            }
            assert!(bytes[64 * 64..]
                .iter()
                .all(|&v| (i16::from(v) - 128).abs() <= 3));
        }
        conv.crop = Some(CropRect {
            x: 16,
            y: 8,
            width: 32,
            height: 48,
        });
        let shrunk = d3d11::create_bgra_texture(&device, 32, 32).unwrap();
        assert!(conv.convert(&shrunk).is_err());
    }

    #[test]
    fn hardware_contain_pillarboxes_with_limited_range_black() {
        if std::env::var_os("CI").is_some() {
            return;
        }
        let (device, context) = match d3d11::create_device() {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("SKIP: no hardware D3D11 device: {e}");
                return;
            }
        };
        let mut conv = match VideoConverter::new(&device, 32, 64, 64, 64) {
            Ok(converter) => converter,
            Err(e) => {
                eprintln!("SKIP: video processor unavailable: {e}");
                return;
            }
        };
        conv.set_fit(VideoFit::Contain);
        let src = d3d11::create_bgra_texture(&device, 32, 64).unwrap();
        let pixels = vec![255u8; 32 * 64 * 4];
        let resource: ID3D11Resource = src.cast().unwrap();
        // SAFETY: initialized BGRA bytes cover every row of the live texture.
        unsafe {
            context.UpdateSubresource(&resource, 0, None, pixels.as_ptr().cast(), 32 * 4, 0);
        }
        let bytes = read_nv12(&device, &conv.convert(&src).unwrap()).unwrap();
        // Rows away from the scaler's edge filter: bars 0..16 and 48..64,
        // white content 16..48.
        for y in 0..64 {
            for x in [0usize, 8, 24, 40, 55, 63] {
                let expected = if (16..48).contains(&x) { 235 } else { 16 };
                assert!(
                    (i16::from(bytes[y * 64 + x]) - expected).abs() <= 3,
                    "pixel ({x},{y}): {} expected {expected}",
                    bytes[y * 64 + x]
                );
            }
        }
    }

    #[test]
    fn nv12_pool_honors_cached_views_and_external_holders() {
        if std::env::var_os("CI").is_some() {
            return;
        }
        let Ok((device, _)) = d3d11::create_device() else {
            return;
        };
        let mut converter = VideoConverter::new(&device, 64, 64, 64, 64).unwrap();
        let mut input_pool = d3d11::BgraTexturePool::default();
        let input = input_pool.acquire(&device, 64, 64).unwrap();
        use windows::Win32::Media::MediaFoundation::{MFCreateDXGISurfaceBuffer, MFCreateSample};
        crate::windows::mft_probe::ensure_mf_started().unwrap();
        let held: Vec<_> = (0..6)
            .map(|_| {
                let texture = converter.convert(&input).unwrap();
                let identity = texture.as_raw();
                // SAFETY: this is an NV12 surface on the live shared D3D device.
                let sample = unsafe {
                    let buffer =
                        MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &texture, 0, false)
                            .unwrap();
                    let sample = MFCreateSample().unwrap();
                    sample.AddBuffer(&buffer).unwrap();
                    sample
                };
                (identity, sample)
            })
            .collect();
        let ids: Vec<_> = held.iter().map(|(identity, _)| *identity).collect();
        for (i, identity) in ids.iter().enumerate() {
            assert!(!ids[..i].contains(identity));
        }
        let overflow = converter.convert(&input).unwrap();
        assert!(!ids.contains(&overflow.as_raw()));
        let input_ptr = input.as_raw();
        drop(held);
        drop(input);
        for _ in 0..30 {
            let input = input_pool.acquire(&device, 64, 64).unwrap();
            assert_eq!(input.as_raw(), input_ptr);
            assert!(ids.contains(&converter.convert(&input).unwrap().as_raw()));
        }
    }

    #[test]
    fn staging_ring_preserves_order_and_metadata_across_resize() {
        let (device, _) = d3d11::create_device_for_tests().expect("WARP device");
        let mut ring = ReadbackRing::default();
        let small = d3d11::create_bgra_texture(&device, 16, 16).unwrap();
        let large = d3d11::create_bgra_texture(&device, 32, 16).unwrap();
        ring.submit(&device, &small, 10).unwrap();
        assert_eq!(ring.len(), 1);
        ring.submit(&device, &large, 20).unwrap();
        let first = ring.take().unwrap().unwrap();
        assert_eq!((first.metadata, first.width, first.height), (10, 16, 16));
        assert_eq!(first.bytes.len(), 16 * 16 * 4);
        let second = ring.take().unwrap().unwrap();
        assert_eq!((second.metadata, second.width, second.height), (20, 32, 16));
        assert_eq!(second.bytes.len(), 32 * 16 * 4);
        assert!(ring.take().unwrap().is_none());
        let ptr = ring.bytes.as_ptr();
        ring.submit(&device, &small, 30).unwrap();
        let third = ring.take().unwrap().unwrap();
        assert_eq!(third.bytes.as_ptr(), ptr);
    }

    #[test]
    fn nv12_layout_checks_pitch_dimensions_offsets_and_overflow() {
        let layout = nv12_readback_layout(4, 4, 8).expect("valid padded NV12 layout");
        assert_eq!(layout.row_bytes, 4);
        assert_eq!(layout.rows, 4);
        assert_eq!(layout.uv_rows, 2);
        assert_eq!(layout.y_len, 16);
        assert_eq!(layout.uv_offset, 32);
        assert_eq!(layout.packed_len, 24);
        assert_eq!(layout.mapped_span, 44);

        for invalid in [
            nv12_readback_layout(4, 4, 3),
            nv12_readback_layout(0, 4, 4),
            nv12_readback_layout(4, 0, 4),
            nv12_readback_layout(3, 4, 4),
            nv12_readback_layout(4, 3, 4),
            nv12_readback_layout(u32::MAX - 1, u32::MAX - 1, u32::MAX - 1),
            nv12_readback_layout(2, u32::MAX - 1, u32::MAX),
        ] {
            assert!(invalid.is_err());
        }
    }

    #[test]
    fn reads_bgra_texture_on_warp_without_video_processor() {
        let (device, context) =
            crate::windows::d3d11::create_unprotected_device_for_tests().unwrap();
        let multithread: windows::Win32::Graphics::Direct3D10::ID3D10Multithread =
            device.cast().unwrap();
        assert!(!unsafe { multithread.GetMultithreadProtected() }.as_bool());
        let texture = crate::windows::d3d11::create_bgra_texture(&device, 2, 2).unwrap();
        let resource: ID3D11Resource = texture.cast().unwrap();
        let pixels = [
            1u8, 2, 3, 255, 4, 5, 6, 255, // row 0
            7, 8, 9, 255, 10, 11, 12, 255, // row 1
        ];
        unsafe {
            context.UpdateSubresource(&resource, 0, None, pixels.as_ptr().cast(), 8, 0);
        }

        let readback = read_bgra(&device, &texture).unwrap();

        assert!(unsafe { multithread.GetMultithreadProtected() }.as_bool());
        assert_eq!((readback.width, readback.height), (2, 2));
        assert_eq!(readback.stride, 8);
        assert_eq!(readback.bytes, pixels);
    }

    #[test]
    fn reads_back_converted_nv12_as_contiguous_bytes() {
        // WARP has no ID3D11VideoDevice — needs real hardware; skips on CI.
        let device = match crate::windows::d3d11::create_device() {
            Ok((device, _ctx)) => device,
            Err(e) => {
                eprintln!("SKIP: no hardware D3D11 device: {e}");
                return;
            }
        };
        let mut conv = match VideoConverter::new(&device, 64, 64, 64, 64) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("SKIP: video processor unavailable: {e}");
                return;
            }
        };
        let src = crate::windows::d3d11::create_bgra_texture(&device, 64, 64).expect("src");
        let nv12 = conv.convert(&src).expect("convert");
        let bytes = read_nv12(&device, &nv12).expect("readback");
        assert_eq!(bytes.len(), 64 * 64 * 3 / 2, "tightly packed NV12");
    }

    #[test]
    fn converts_bgra_texture_to_nv12_with_scaling() {
        // WARP has no ID3D11VideoDevice — needs real hardware; skips on CI.
        let device = match crate::windows::d3d11::create_device() {
            Ok((device, _ctx)) => device,
            Err(e) => {
                eprintln!("SKIP: no hardware D3D11 device: {e}");
                return;
            }
        };
        let mut conv = match VideoConverter::new(&device, 64, 64, 32, 32) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("SKIP: video processor unavailable: {e}");
                return;
            }
        };
        let src = crate::windows::d3d11::create_bgra_texture(&device, 64, 64).expect("src");
        let nv12 = conv.convert(&src).expect("convert");
        let desc = crate::windows::d3d11::texture_desc(&nv12);
        assert_eq!((desc.Width, desc.Height), (32, 32));
        assert_eq!(
            desc.Format,
            windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12
        );
    }

    #[test]
    fn converts_bgra_texture_with_source_crop() {
        // WARP has no ID3D11VideoDevice — needs real hardware; skips on CI.
        let device = match crate::windows::d3d11::create_device() {
            Ok((device, _ctx)) => device,
            Err(e) => {
                eprintln!("SKIP: no hardware D3D11 device: {e}");
                return;
            }
        };
        let crop = CropRect {
            x: 16,
            y: 8,
            width: 32,
            height: 24,
        };
        let mut conv = match VideoConverter::new_with_crop(&device, 96, 64, 48, 36, Some(crop)) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("SKIP: video processor unavailable: {e}");
                return;
            }
        };
        let src = crate::windows::d3d11::create_bgra_texture(&device, 96, 64).expect("src");
        let nv12 = conv.convert(&src).expect("convert");
        let desc = crate::windows::d3d11::texture_desc(&nv12);
        assert_eq!((desc.Width, desc.Height), (48, 36));
        assert_eq!(
            desc.Format,
            windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12
        );
    }
}
