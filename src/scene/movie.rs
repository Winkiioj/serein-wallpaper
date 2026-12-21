//! Media Foundation frame server. Decode into a texture on the scene's device.
//! No desktop capture, readback, software pixel conversion or second swap chain.
use super::{Asset, Gpu, Result};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};
use windows::{
    Win32::{
        Foundation::{RECT, S_OK},
        Graphics::{Direct3D11::*, Dxgi::Common::*},
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::{BSTR, Interface, implement},
};

#[implement(IMFMediaEngineNotify)]
struct Events(Arc<AtomicU32>);
impl IMFMediaEngineNotify_Impl for Events_Impl {
    fn EventNotify(&self, event: u32, reason: usize, _: u32) -> windows::core::Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.0.store((reason as u32).max(1), Ordering::Release);
        }
        Ok(())
    }
}
struct Runtime;
impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}
pub(super) struct Movie {
    engine: IMFMediaEngine,
    target: ID3D11Texture2D,
    rect: RECT,
    error: Arc<AtomicU32>,
    _runtime: Runtime,
}
impl Movie {
    pub fn open(gpu: &Gpu, path: &Path, size: [u32; 2], limit: u32) -> Result<(Self, Asset)> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let runtime = Runtime;
            let _ = gpu
                .ctx
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&gpu.device, token)?;
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 3)?;
            let attrs = attrs.unwrap();
            let error = Arc::new(AtomicU32::new(0));
            let cb: IMFMediaEngineNotify = Events(error.clone()).into();
            let fmt = DXGI_FORMAT_B8G8R8A8_UNORM;
            attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &cb)?;
            attrs.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            attrs.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, fmt.0 as u32)?;
            let scale = (limit as f32 / size[0].max(size[1]) as f32).min(1.);
            let [width, height] = size.map(|n| ((n as f32 * scale).round() as u32).clamp(1, 8192));
            let mut tex = None;
            gpu.device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: fmt,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut tex),
            )?;
            let target = tex.unwrap();
            let mut view = None;
            gpu.device
                .CreateShaderResourceView(&target, None, Some(&mut view))?;
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine = factory.CreateInstance(MF_MEDIA_ENGINE_FORCEMUTE.0 as u32, &attrs)?;
            let movie = Self {
                engine,
                target,
                error,
                rect: RECT {
                    right: width as i32,
                    bottom: height as i32,
                    ..Default::default()
                },
                _runtime: runtime,
            };
            movie.engine.SetMuted(true)?;
            movie.engine.SetLoop(true)?;
            movie.engine.SetAutoPlay(true)?;
            movie
                .engine
                .SetSource(&BSTR::from(path.to_str().ok_or("视频路径无效")?))?;
            movie.engine.Play()?;
            Ok((
                movie,
                Asset {
                    view: view.unwrap(),
                    sheet: None,
                    uv: [1.; 2],
                    mono: false,
                    width: size[0],
                    height: size[1],
                },
            ))
        }
    }
    pub fn pause(&self, paused: bool) {
        unsafe {
            let _ = if paused {
                self.engine.Pause()
            } else {
                self.engine.Play()
            };
        }
    }
    pub fn advance(&self) -> Result<bool> {
        let code = self.error.load(Ordering::Acquire);
        if code != 0 {
            return Err(format!("内嵌视频解码失败 MF {code}").into());
        }
        unsafe {
            // The projected method discards S_FALSE (no new sample).
            let mut pts = 0;
            let status = (Interface::vtable(&self.engine).OnVideoStreamTick)(
                Interface::as_raw(&self.engine),
                &mut pts,
            );
            if status != S_OK {
                status.ok()?;
                return Ok(false);
            }
            self.engine
                .TransferVideoFrame(&self.target, None, &self.rect, None)?;
            Ok(true)
        }
    }
}
impl Drop for Movie {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}
