//! GPU premultiplied-alpha "over" of a cursor-effects overlay onto a game
//! frame (#326). One fullscreen triangle, scissored to the destination
//! rect; the pixel shader fetches the overlay texel 1:1 with `Load`, so no
//! sampler or filtering is involved. `overlay_policy::blend_premultiplied`
//! is the CPU reference the tests compare against.

use windows::core::{s, Interface, Result as WinResult, PCSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, ID3DInclude, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_PRIMITIVE_TOPOLOGY_UNDEFINED,
};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11BlendState, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader,
    ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D,
    ID3D11VertexShader, D3D11_BIND_CONSTANT_BUFFER, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA,
    D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, D3D11_BLEND_ZERO, D3D11_BUFFER_DESC,
    D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CULL_NONE, D3D11_FILL_SOLID, D3D11_RASTERIZER_DESC,
    D3D11_RENDER_TARGET_BLEND_DESC, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
};

use super::d3d11;
use crate::overlay_policy::OverlayRegion;

const SHADER: &str = r#"
cbuffer Placement : register(b0) { int2 offset; int2 pad; };
Texture2D<float4> overlay : register(t0);

float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}

float4 ps(float4 pos : SV_Position) : SV_Target {
    return overlay.Load(int3(int2(pos.xy) + offset, 0));
}
"#;

/// Compiled pipeline objects for one device. Views are created per draw and
/// dropped before it returns: a retained view would hold a public reference
/// and keep `BgraTexturePool` from reusing the texture.
pub(crate) struct OverlayBlender {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    blend: ID3D11BlendState,
    rasterizer: ID3D11RasterizerState,
    placement: ID3D11Buffer,
}

impl OverlayBlender {
    /// Also turns on the device's multithread protection: `draw` serializes
    /// its call sequence with `ID3D10Multithread::Enter`, which only excludes
    /// other users of the immediate context when protection is on.
    pub(crate) fn new(device: &ID3D11Device) -> WinResult<Self> {
        d3d11::ensure_multithread_protected(device)?;
        let vs = compile(s!("vs"), s!("vs_4_0"))?;
        let ps = compile(s!("ps"), s!("ps_4_0"))?;
        let mut vertex = None;
        let mut pixel = None;
        let mut blend = None;
        let mut rasterizer = None;
        let mut placement = None;
        let target = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            // Keep the game's alpha; the encoder ignores it anyway.
            SrcBlendAlpha: D3D11_BLEND_ZERO,
            DestBlendAlpha: D3D11_BLEND_ONE,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let blend_desc = D3D11_BLEND_DESC {
            RenderTarget: [target; 8],
            ..Default::default()
        };
        let rasterizer_desc = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            DepthClipEnable: true.into(),
            ScissorEnable: true.into(),
            ..Default::default()
        };
        let placement_desc = D3D11_BUFFER_DESC {
            ByteWidth: 16,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        // SAFETY: bytecode slices come from successful compiles and outlive
        // the calls; descriptors are fully initialized; out-params receive
        // valid interfaces on success.
        unsafe {
            device.CreateVertexShader(blob_bytes(&vs), None, Some(&mut vertex))?;
            device.CreatePixelShader(blob_bytes(&ps), None, Some(&mut pixel))?;
            device.CreateBlendState(&blend_desc, Some(&mut blend))?;
            device.CreateRasterizerState(&rasterizer_desc, Some(&mut rasterizer))?;
            device.CreateBuffer(&placement_desc, None, Some(&mut placement))?;
        }
        Ok(Self {
            vertex: vertex.expect("vertex shader set on Ok"),
            pixel: pixel.expect("pixel shader set on Ok"),
            blend: blend.expect("blend state set on Ok"),
            rasterizer: rasterizer.expect("rasterizer state set on Ok"),
            placement: placement.expect("constant buffer set on Ok"),
        })
    }

    /// Blend `region` of `overlay` (premultiplied BGRA) onto `target` in
    /// place. Both textures must live on `device`; `target` needs
    /// RENDER_TARGET binding and `overlay` SHADER_RESOURCE binding.
    pub(crate) fn draw(
        &self,
        device: &ID3D11Device,
        target: &ID3D11Texture2D,
        overlay: &ID3D11Texture2D,
        region: OverlayRegion,
    ) -> WinResult<()> {
        let (target_width, target_height) = d3d11::texture_size(target);
        let offset = [
            region.src_x as i32 - region.dst_x as i32,
            region.src_y as i32 - region.dst_y as i32,
            0,
            0,
        ];
        let scissor = RECT {
            left: region.dst_x as i32,
            top: region.dst_y as i32,
            right: (region.dst_x + region.width) as i32,
            bottom: (region.dst_y + region.height) as i32,
        };
        let viewport = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: target_width as f32,
            Height: target_height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let mut rtv: Option<ID3D11RenderTargetView> = None;
        let mut srv: Option<ID3D11ShaderResourceView> = None;
        // SAFETY: both resources are live textures on `device`; default view
        // descriptions match their single-mip BGRA format.
        unsafe {
            device.CreateRenderTargetView(target, None, Some(&mut rtv))?;
            device.CreateShaderResourceView(overlay, None, Some(&mut srv))?;
        }
        // SAFETY: getter on a live device.
        let context = unsafe { device.GetImmediateContext() }?;
        let multithread: ID3D10Multithread = device.cast()?;
        let _lock = MultithreadLock::enter(&multithread);
        // SAFETY: every bound object is live for the call sequence, which runs
        // under the device lock so WGC's frame thread cannot interleave.
        // Bindings are cleared before returning, so no view outlives the draw.
        unsafe {
            context.UpdateSubresource(&self.placement, 0, None, offset.as_ptr().cast(), 0, 0);
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.IASetInputLayout(None);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.placement.clone())]));
            context.PSSetShaderResources(0, Some(&[srv]));
            context.RSSetState(&self.rasterizer);
            context.RSSetViewports(Some(&[viewport]));
            context.RSSetScissorRects(Some(&[scissor]));
            context.OMSetBlendState(&self.blend, None, u32::MAX);
            context.OMSetRenderTargets(Some(&[rtv]), None);
            context.Draw(3, 0);
            clear_bindings(&context);
        }
        Ok(())
    }
}

/// Return everything `draw` set to the context's default (unset) state.
/// Context bindings hold internal references (invisible to
/// `BgraTexturePool`'s public refcount check), so without this a WGC frame
/// surface would stay alive and bound until the next draw; resetting the
/// fixed-function state too means no later pass inherits our viewport,
/// scissor or topology.
unsafe fn clear_bindings(context: &ID3D11DeviceContext) {
    // SAFETY: binding nulls and empty arrays is always valid on a live context.
    unsafe {
        context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_UNDEFINED);
        context.RSSetViewports(Some(&[]));
        context.RSSetScissorRects(Some(&[]));
        context.OMSetRenderTargets(Some(&[None]), None);
        context.PSSetShaderResources(0, Some(&[None]));
        context.PSSetConstantBuffers(0, Some(&[None]));
        context.OMSetBlendState(None, None, u32::MAX);
        context.RSSetState(None);
        context.VSSetShader(None, None);
        context.PSSetShader(None, None);
    }
}

struct MultithreadLock<'a>(&'a ID3D10Multithread);

impl<'a> MultithreadLock<'a> {
    fn enter(multithread: &'a ID3D10Multithread) -> Self {
        // SAFETY: paired with Leave in Drop on the same live interface.
        unsafe { multithread.Enter() };
        Self(multithread)
    }
}

impl Drop for MultithreadLock<'_> {
    fn drop(&mut self) {
        // SAFETY: balances the Enter in `enter`.
        unsafe { self.0.Leave() };
    }
}

fn compile(entry: PCSTR, target: PCSTR) -> WinResult<ID3DBlob> {
    let mut code = None;
    let mut errors = None;
    // SAFETY: the source pointer and length describe SHADER; the entry and
    // target are static NUL-terminated strings; out-params receive blobs.
    let compiled = unsafe {
        D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
            s!("overlay_blend.hlsl"),
            None,
            None::<&ID3DInclude>,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(error) = compiled {
        let detail = errors
            .as_ref()
            .map(|blob| String::from_utf8_lossy(blob_bytes(blob)).into_owned())
            .unwrap_or_default();
        return Err(windows::core::Error::new(error.code(), detail));
    }
    Ok(code.expect("shader blob set on Ok"))
}

fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: the blob owns `GetBufferSize` bytes at `GetBufferPointer` for
    // as long as the borrowed blob lives.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay_policy::blend_premultiplied;
    use crate::windows::nv12::read_bgra;

    fn texture_with(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        pixels: &[[u8; 4]],
    ) -> ID3D11Texture2D {
        let texture = d3d11::create_bgra_texture(device, width, height).unwrap();
        let bytes: Vec<u8> = pixels.iter().flatten().copied().collect();
        // SAFETY: get the live immediate context; `bytes` holds every pixel.
        unsafe {
            let context = device.GetImmediateContext().unwrap();
            context.UpdateSubresource(&texture, 0, None, bytes.as_ptr().cast(), width * 4, 0);
        }
        texture
    }

    fn pixels(texture: &ID3D11Texture2D, device: &ID3D11Device) -> Vec<Vec<[u8; 4]>> {
        let readback = read_bgra(device, texture).unwrap();
        (0..readback.height as usize)
            .map(|y| {
                (0..readback.width as usize)
                    .map(|x| {
                        let i = y * readback.stride + x * 4;
                        readback.bytes[i..i + 4].try_into().unwrap()
                    })
                    .collect()
            })
            .collect()
    }

    fn game_pixel(x: usize, y: usize) -> [u8; 4] {
        // Translucent game alpha, so plain source-over (which would change
        // it) is distinguishable from keeping it.
        let alpha = (40 + x * 3 + y * 20) as u8;
        [(x * 30) as u8, (y * 30) as u8, (255 - x * 20) as u8, alpha]
    }

    fn overlay_pixel(x: usize, y: usize) -> [u8; 4] {
        // Premultiplied: every channel ≤ alpha, spanning 0..=255.
        let alpha = ((x + 6 * y) * 7) as u8;
        let scale = |v: usize| ((v * alpha as usize) / 255) as u8;
        [scale(200), scale(x * 40), scale(255), alpha]
    }

    #[test]
    fn draw_matches_the_cpu_reference_inside_the_region_only() {
        let (device, _context) = d3d11::create_device_for_tests().expect("WARP device");
        let game: Vec<_> = (0..8)
            .flat_map(|y| (0..8).map(move |x| game_pixel(x, y)))
            .collect();
        let overlay: Vec<_> = (0..6)
            .flat_map(|y| (0..6).map(move |x| overlay_pixel(x, y)))
            .collect();
        let target = texture_with(&device, 8, 8, &game);
        let source = texture_with(&device, 6, 6, &overlay);
        let region = OverlayRegion {
            src_x: 1,
            src_y: 0,
            dst_x: 3,
            dst_y: 2,
            width: 5,
            height: 6,
        };

        OverlayBlender::new(&device)
            .expect("compile blender")
            .draw(&device, &target, &source, region)
            .expect("draw");

        let result = pixels(&target, &device);
        for (y, row) in result.iter().enumerate() {
            for (x, &actual) in row.iter().enumerate() {
                let inside = (3..8).contains(&x) && (2..8).contains(&y);
                let expected = if inside {
                    blend_premultiplied(game_pixel(x, y), overlay_pixel(x - 3 + 1, y - 2))
                } else {
                    game_pixel(x, y)
                };
                for channel in 0..4 {
                    let diff = (actual[channel] as i16 - expected[channel] as i16).abs();
                    assert!(
                        diff <= 1,
                        "pixel ({x},{y}) channel {channel}: got {actual:?}, want {expected:?}"
                    );
                }
                assert_eq!(
                    actual[3],
                    game_pixel(x, y)[3],
                    "game alpha kept at ({x},{y})"
                );
            }
        }
    }

    #[test]
    fn new_turns_on_multithread_protection() {
        let (device, _context) =
            d3d11::create_unprotected_device_for_tests().expect("unprotected WARP device");
        OverlayBlender::new(&device).expect("compile blender");
        let multithread: ID3D10Multithread = device.cast().unwrap();
        // SAFETY: trivial getter on a live interface.
        assert!(unsafe { multithread.GetMultithreadProtected() }.as_bool());
    }

    #[test]
    fn draw_releases_its_bindings_and_leaves_pooled_textures_reusable() {
        let (device, _context) = d3d11::create_device_for_tests().expect("WARP device");
        let blender = OverlayBlender::new(&device).expect("compile blender");
        let mut pool = d3d11::BgraTexturePool::default();
        let overlay = texture_with(&device, 4, 4, &[[0, 0, 0, 0]; 16]);
        let overlay_refs = d3d11::texture_ref_count(&overlay);

        let target = pool.acquire(&device, 4, 4).unwrap();
        let id = target.as_raw() as usize;
        let region = OverlayRegion {
            src_x: 0,
            src_y: 0,
            dst_x: 0,
            dst_y: 0,
            width: 4,
            height: 4,
        };
        blender
            .draw(&device, &target, &overlay, region)
            .expect("draw");
        let mut targets = [None];
        let mut resources = [None];
        let mut viewports = 1;
        let mut scissors = 1;
        // SAFETY: getters on the live immediate context with sized out-arrays;
        // a null array with a count pointer only reports the bound count.
        let topology = unsafe {
            let context = device.GetImmediateContext().unwrap();
            context.OMGetRenderTargets(Some(&mut targets), None);
            context.PSGetShaderResources(0, Some(&mut resources));
            context.RSGetViewports(&mut viewports, None);
            context.RSGetScissorRects(&mut scissors, None);
            context.IAGetPrimitiveTopology()
        };
        assert!(targets[0].is_none(), "render target left bound");
        assert!(resources[0].is_none(), "overlay left bound");
        assert_eq!((viewports, scissors), (0, 0), "viewport/scissor left set");
        assert_eq!(
            topology, D3D_PRIMITIVE_TOPOLOGY_UNDEFINED,
            "topology left set"
        );
        drop(target);

        assert_eq!(pool.acquire(&device, 4, 4).unwrap().as_raw() as usize, id);
        assert_eq!(d3d11::texture_ref_count(&overlay), overlay_refs);
    }
}
