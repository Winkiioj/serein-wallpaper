use super::texture::Pixels;
use crate::Result;
use std::{cell::Cell, sync::OnceLock};
use windows::{
    Win32::{
        Foundation::{HMODULE, HWND},
        Graphics::{
            Direct3D::{Fxc::D3DCompile, *},
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
    core::{Interface, PCSTR, s},
};

pub type View = ID3D11ShaderResourceView;
pub const FX_LIMIT: usize = 8;
pub type Resources = [Option<View>; FX_LIMIT + 1];
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Effect {
    pub data: [f32; 4],
    pub extra: [f32; 4],
    pub mask: [f32; 4],
    pub geometry: [f32; 4],
}
impl Effect {
    pub fn new(code: u8, strength: f32, rate: f32, extra: [f32; 4]) -> Self {
        Self {
            data: [f32::from(code), strength, rate, 0.],
            extra,
            ..Default::default()
        }
    }
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Params {
    pub pose: [f32; 4],
    pub orient: [f32; 4],
    pub tint: [f32; 4],
    pub uv: [f32; 4],
    pub basis: [f32; 4],
    pub motion: [f32; 4],
    pub filter: [f32; 4],
    pub emitter: [f32; 4],
    pub drift: [f32; 4],
    pub life: [f32; 4],
    pub force: [f32; 4],
    pub low: [f32; 4],
    pub high: [f32; 4],
    pub spin: [f32; 4],
    pub tumble: [f32; 4],
    pub gust: [f32; 4],
    pub particle: [f32; 4],
    pub field: [f32; 4],
    pub pull: [f32; 4],
    pub resize: [[f32; 4]; 2],
    pub osc: [[f32; 4]; 3],
    pub start_rgb: [f32; 4],
    pub end_rgb: [f32; 4],
    pub fx_count: [f32; 4],
    pub effects: [Effect; FX_LIMIT],
}
pub struct Gpu {
    pub(super) device: ID3D11Device,
    pub(super) ctx: ID3D11DeviceContext,
    swap: IDXGISwapChain,
    rtv: ID3D11RenderTargetView,
    params: ID3D11Buffer,
    blend: [ID3D11BlendState; 2],
    effects: ID3D11PixelShader,
    plain: ID3D11PixelShader,
    complex: Cell<bool>,
    pub width: u32,
    pub height: u32,
}
struct Shaders {
    vertex: Vec<u8>,
    plain: Vec<u8>,
    effects: Vec<u8>,
}
fn shaders() -> Result<&'static Shaders> {
    static SHADERS: OnceLock<std::result::Result<Shaders, String>> = OnceLock::new();
    SHADERS
        .get_or_init(|| {
            let build = || -> Result<Shaders> {
                Ok(Shaders {
                    vertex: compile(s!("vertex"), s!("vs_4_0"))?,
                    plain: compile(s!("plain"), s!("ps_4_0"))?,
                    effects: compile(s!("pixel"), s!("ps_4_0"))?,
                })
            };
            build().map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| e.clone().into())
}
fn compile(entry: PCSTR, profile: PCSTR) -> Result<Vec<u8>> {
    let code = include_bytes!("layers.hlsl");
    let (mut blob, mut log) = (None, None);
    unsafe {
        if let Err(e) = D3DCompile(
            code.as_ptr().cast(),
            code.len(),
            None,
            None,
            None,
            entry,
            profile,
            0,
            0,
            &mut blob,
            Some(&mut log),
        ) {
            if let Some(log) = log {
                let bytes = std::slice::from_raw_parts(
                    log.GetBufferPointer().cast::<u8>(),
                    log.GetBufferSize(),
                );
                return Err(String::from_utf8_lossy(bytes).into_owned().into());
            }
            return Err(e.into());
        }
        let shader = blob.ok_or("着色器编译失败")?;
        Ok(std::slice::from_raw_parts(
            shader.GetBufferPointer().cast::<u8>(),
            shader.GetBufferSize(),
        )
        .to_vec())
    }
}
impl Gpu {
    pub fn new(hwnd: HWND, w: i32, h: i32, max: u32, video: bool) -> Result<Self> {
        let factor = (max as f32 / w.max(h) as f32).min(1.);
        let width = (w as f32 * factor).round() as u32;
        let height = (h as f32 * factor).round() as u32;
        let mut desc = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                ..Default::default()
            },
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            OutputWindow: hwnd,
            Windowed: true.into(),
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            ..Default::default()
        };
        let (mut swap, mut device, mut ctx) = (None, None, None);
        unsafe {
            let mut init = |desc: &DXGI_SWAP_CHAIN_DESC| {
                D3D11CreateDeviceAndSwapChain(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    HMODULE::default(),
                    (if video {
                        D3D11_CREATE_DEVICE_VIDEO_SUPPORT
                    } else {
                        D3D11_CREATE_DEVICE_SINGLETHREADED
                    }) | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(desc),
                    Some(&mut swap),
                    Some(&mut device),
                    None,
                    Some(&mut ctx),
                )
            };
            if init(&desc).is_err() {
                desc.SwapEffect = DXGI_SWAP_EFFECT_DISCARD;
                desc.BufferCount = 1;
                init(&desc)?;
            }
            let (device, ctx, swap) = (device.unwrap(), ctx.unwrap(), swap.unwrap());
            if let Ok(dxgi) = device.cast::<IDXGIDevice1>() {
                let _ = dxgi.SetMaximumFrameLatency(1);
            }
            let back: ID3D11Texture2D = swap.GetBuffer(0)?;
            let mut rtv = None;
            device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
            let code = shaders()?;
            let (mut vs, mut ps) = (None, None);
            device.CreateVertexShader(&code.vertex, None, Some(&mut vs))?;
            device.CreatePixelShader(&code.effects, None, Some(&mut ps))?;
            ctx.VSSetShader(vs.as_ref(), None);
            let mut plain = None;
            device.CreatePixelShader(&code.plain, None, Some(&mut plain))?;
            ctx.PSSetShader(plain.as_ref(), None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            let mut rs = None;
            device.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut rs),
            )?;
            ctx.RSSetState(rs.as_ref());
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: width as f32,
                Height: height as f32,
                MaxDepth: 1.,
                ..Default::default()
            }]));
            let mut buf = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: size_of::<Params>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut buf),
            )?;
            ctx.VSSetConstantBuffers(0, Some(std::slice::from_ref(&buf)));
            ctx.PSSetConstantBuffers(0, Some(std::slice::from_ref(&buf)));
            let mut sampler = None;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    MaxAnisotropy: 1,
                    MaxLOD: 0.,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            ctx.PSSetSamplers(0, Some(&[sampler]));
            let blend = |dest| -> Result<ID3D11BlendState> {
                let mut b = D3D11_BLEND_DESC::default();
                b.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                    BlendEnable: true.into(),
                    SrcBlend: D3D11_BLEND_SRC_ALPHA,
                    DestBlend: dest,
                    BlendOp: D3D11_BLEND_OP_ADD,
                    SrcBlendAlpha: D3D11_BLEND_ONE,
                    DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOpAlpha: D3D11_BLEND_OP_ADD,
                    RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                };
                let mut state = None;
                device.CreateBlendState(&b, Some(&mut state))?;
                Ok(state.unwrap())
            };
            let blend = [blend(D3D11_BLEND_INV_SRC_ALPHA)?, blend(D3D11_BLEND_ONE)?];
            Ok(Self {
                device,
                ctx,
                swap,
                rtv: rtv.unwrap(),
                params: buf.unwrap(),
                blend,
                effects: ps.unwrap(),
                plain: plain.unwrap(),
                complex: Cell::new(false),
                width,
                height,
            })
        }
    }
    pub fn upload(&self, p: &Pixels) -> Result<View> {
        let mut tex = None;
        let mut view = None;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: p.width,
            Height: p.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: p.format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let src = D3D11_SUBRESOURCE_DATA {
            pSysMem: p.bytes.as_ptr().cast(),
            SysMemPitch: p.pitch,
            SysMemSlicePitch: 0,
        };
        unsafe {
            self.device
                .CreateTexture2D(&desc, Some(&src), Some(&mut tex))?;
            self.device
                .CreateShaderResourceView(tex.as_ref().unwrap(), None, Some(&mut view))?;
        }
        Ok(view.ok_or("创建纹理失败")?)
    }
    pub fn begin(&self, bg: &[f32; 4]) {
        unsafe {
            self.ctx
                .OMSetRenderTargets(Some(&[Some(self.rtv.clone())]), None);
            self.ctx.ClearRenderTargetView(&self.rtv, bg);
        }
    }
    pub fn draw(&self, params: &Params, resources: &Resources, add: bool, instances: u32) {
        unsafe {
            self.ctx.UpdateSubresource(
                &self.params,
                0,
                None,
                (params as *const Params).cast(),
                0,
                0,
            );
            self.ctx
                .OMSetBlendState(&self.blend[usize::from(add)], None, u32::MAX);
            let complex = params.fx_count[0] > 0. || params.motion[1] != 0.;
            if self.complex.replace(complex) != complex {
                self.ctx
                    .PSSetShader(if complex { &self.effects } else { &self.plain }, None);
            }
            self.ctx.PSSetShaderResources(0, Some(resources));
            self.ctx.DrawInstanced(4, instances, 0, 0);
        }
    }
    pub fn present(&self) -> Result<()> {
        unsafe {
            self.swap.Present(1, DXGI_PRESENT(0)).ok()?;
        }
        Ok(())
    }
    pub fn trim(&self) {
        if let Ok(dxgi) = self.device.cast::<IDXGIDevice3>() {
            unsafe {
                dxgi.Trim();
            }
        }
    }
    #[cfg(test)]
    pub fn capture(&self) -> Result<Vec<u8>> {
        unsafe {
            let back: ID3D11Texture2D = self.swap.GetBuffer(0)?;
            let mut d = D3D11_TEXTURE2D_DESC::default();
            back.GetDesc(&mut d);
            d.Usage = D3D11_USAGE_STAGING;
            d.BindFlags = 0;
            d.MiscFlags = 0;
            d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut stage = None;
            self.device.CreateTexture2D(&d, None, Some(&mut stage))?;
            let stage = stage.unwrap();
            self.ctx.CopyResource(&stage, &back);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&stage, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let mut data = vec![];
            for i in 0..self.height {
                data.extend_from_slice(std::slice::from_raw_parts(
                    m.pData.cast::<u8>().add((i * m.RowPitch) as usize),
                    self.width as usize * 4,
                ));
            }
            self.ctx.Unmap(&stage, 0);
            Ok(data)
        }
    }
}
impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            self.ctx.ClearState();
            self.ctx.Flush();
        }
    }
}
