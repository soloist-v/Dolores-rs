use crate::cap_api::{Cap, Rect};
use crate::dxgi::utils::{
    create_d3d_device, create_direct3d_device, get_d3d_interface_from_object,
};
use crate::utils::{bgra_to_rgb, check_rect, screen_height, screen_width};
use crate::wgc::cli::CaptureMode;
use crate::wgc::release::close_wgc_capture;
use crate::wgc::utils::create_capture;
use lockfree::default::value::{make_value, ValueReader};
use parking_lot::Mutex;
use std::sync::Arc;
use windows::core::{IInspectable, Interface};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Resource, ID3D11Texture2D, D3D11_BOX,
    D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING,
};

pub struct WgcCaptureAsync {
    read_timeout: std::time::Duration,
    value_reader: ValueReader<Vec<u8>, 4>,
    inner: Arc<Inner>,
}

struct Inner {
    session: GraphicsCaptureSession,
    frame_pool: Direct3D11CaptureFramePool,
    frame_notify: Condvar,
    device: IDirect3DDevice,
    d3d_device: ID3D11Device,
    d3d_context: ID3D11DeviceContext,
}

struct Condvar {
    rect: parking_lot::Mutex<Rect>,
    cv: parking_lot::Condvar,
}

const CV_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(10);

unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

impl Drop for Inner {
    fn drop(&mut self) {
        close_wgc_capture(&self.device, &self.session, &self.frame_pool);
    }
}

impl Inner {
    fn handle_frame(
        d3d_device: &ID3D11Device,
        d3d_context: &ID3D11DeviceContext,
        frame: Direct3D11CaptureFrame,
        dest: &mut [u8],
        rect: Rect,
    ) -> Result<(), windows::core::Error> {
        unsafe {
            let source_texture: ID3D11Texture2D = get_d3d_interface_from_object(&frame.Surface()?)?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            source_texture.GetDesc(&mut desc);
            desc.BindFlags = 0;
            desc.MiscFlags = 0;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as _;
            let copy_texture = {
                let mut texture = None;
                d3d_device.CreateTexture2D(&desc, None, Some(&mut texture))?;
                texture.unwrap()
            };

            let source_region = D3D11_BOX {
                left: rect.left,
                right: rect.left + rect.width,
                top: rect.top,
                bottom: rect.top + rect.height,
                front: 0,
                back: 1,
            };
            d3d_context.CopySubresourceRegion(
                Some(&copy_texture.cast()?),
                0,
                0,
                0,
                0,
                Some(&source_texture.cast()?),
                0,
                Some(&source_region),
            );
            let resource: ID3D11Resource = copy_texture.cast()?;
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            d3d_context.Map(
                Some(&resource.clone()),
                0,
                D3D11_MAP_READ,
                0,
                Some(&mut mapped),
            )?;

            let rdata = std::slice::from_raw_parts(mapped.pData as *mut u8, mapped.DepthPitch as _);
            bgra_to_rgb(
                rdata,
                dest,
                rect.width as usize,
                rect.height as usize,
                mapped.RowPitch as usize,
            );
            d3d_context.Unmap(Some(&resource), 0);
        }
        Ok(())
    }
}

impl WgcCaptureAsync {
    pub fn new(mode: CaptureMode, read_timeout: std::time::Duration) -> anyhow::Result<Self> {
        let item = create_capture(mode)?;
        let item_size = item.Size()?;
        let rect = Rect::new(0, 0, item_size.Width as u32, item_size.Height as u32);
        let (d3d_device, _) = create_d3d_device()?;
        let d3d_context = unsafe { d3d_device.GetImmediateContext()? };
        let device = create_direct3d_device(&d3d_device)?;
        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            1,
            item_size,
        )?;
        let session = frame_pool.CreateCaptureSession(&item)?;
        let (mut value_writer, value_reader) = make_value::<Vec<u8>, 4>();
        for i in 0..value_writer.size() {
            value_writer[i] = vec![0; rect.rgb_len()];
        }
        let value_writer = Arc::new(Mutex::new(value_writer));
        let notify = Condvar {
            rect: parking_lot::Mutex::new(rect),
            cv: Default::default(),
        };

        let inner = Arc::new(Inner {
            session,
            frame_pool,
            frame_notify: notify,
            d3d_device,
            device,
            d3d_context,
        });
        inner.frame_pool.FrameArrived(&TypedEventHandler::<
            Direct3D11CaptureFramePool,
            IInspectable,
        >::new({
            let inner = inner.clone();
            let value_writer = value_writer.clone();
            move |frame_pool, _| {
                let rect = *inner.frame_notify.rect.lock();
                let frame_pool = frame_pool.as_ref().unwrap();
                let frame = frame_pool.TryGetNextFrame()?;
                let mut value_writer = value_writer.lock();
                let idx = value_writer.next_idx_safe();
                if let Err(e) = Inner::handle_frame(
                    &inner.d3d_device,
                    &inner.d3d_context,
                    frame,
                    value_writer[idx].as_mut_slice(),
                    rect,
                ) {
                    log::error!("{e}");
                    return Err(e);
                }
                value_writer.set_next_idx(idx);
                inner.frame_notify.cv.notify_all();
                Ok(())
            }
        }))?;
        inner.session.StartCapture()?;
        Ok(Self {
            read_timeout,
            value_reader,
            inner,
        })
    }

    #[inline]
    fn update_rect(&mut self, rect: Rect) -> Result<(), anyhow::Error> {
        check_rect(rect)?;
        *self.inner.frame_notify.rect.lock() = rect;
        Ok(())
    }
}

impl Cap for WgcCaptureAsync {
    fn game_rect(&self) -> Option<Rect> {
        None
    }

    fn cap_rect(&self) -> Rect {
        *self.inner.frame_notify.rect.lock()
    }

    #[inline]
    fn set_rect(&mut self, rect: Rect) -> Result<(), anyhow::Error> {
        self.update_rect(rect)
    }

    #[inline]
    fn screen_size(&self) -> (u32, u32) {
        (screen_width(), screen_height())
    }

    fn read_to(&mut self, dest: &mut [u8]) -> Result<(), anyhow::Error> {
        let future = std::time::Instant::now() + self.read_timeout;
        loop {
            if self.value_reader.changed() {
                break;
            }
            let res = {
                let mut lock = self.inner.frame_notify.rect.lock();
                self.inner.frame_notify.cv.wait_for(&mut lock, CV_TIMEOUT)
            };
            if !res.timed_out() {
                break;
            }
            if std::time::Instant::now() > future {
                return Err(anyhow::anyhow!("Timeout"));
            }
        }

        let latest = match self.value_reader.get_last_ref() {
            Ok(value) => value,
            Err(_) => return Ok(()),
        };
        let copy_len = latest.len().min(dest.len());
        dest[..copy_len].copy_from_slice(&latest[..copy_len]);
        Ok(())
    }
}
