use crate::cap_api::{Cap, Rect};
use crate::dxgi::utils::{
    create_d3d_device, create_direct3d_device, get_d3d_interface_from_object,
};
use crate::utils::{bgra_to_rgb, check_rect, screen_height, screen_width};
use crate::wgc::cli::CaptureMode;
use crate::wgc::release::close_wgc_capture;
use crate::wgc::utils::create_capture;
use windows::core::Interface;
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
use windows::Win32::Graphics::Dxgi::DXGI_RESOURCE_PRIORITY_MAXIMUM;

pub struct WgcCaptureSync {
    rect: Rect,
    session: GraphicsCaptureSession,
    frame_pool: Direct3D11CaptureFramePool,
    frame: Option<Direct3D11CaptureFrame>,
    d3d_device: ID3D11Device,
    device: IDirect3DDevice,
    d3d_context: ID3D11DeviceContext,
}

impl Drop for WgcCaptureSync {
    fn drop(&mut self) {
        close_wgc_capture(&self.device, &self.session, &self.frame_pool);
    }
}

impl WgcCaptureSync {
    pub fn new(mode: CaptureMode, _read_timeout: std::time::Duration) -> anyhow::Result<Self> {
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
        Ok(Self {
            rect,
            d3d_device,
            session,
            frame_pool,
            frame: None,
            device,
            d3d_context,
        })
    }

    #[inline]
    fn update_rect(&mut self, rect: Rect) -> Result<(), anyhow::Error> {
        check_rect(rect)?;
        self.rect = rect;
        Ok(())
    }
}

impl Cap for WgcCaptureSync {
    fn game_rect(&self) -> Option<Rect> {
        None
    }

    fn cap_rect(&self) -> Rect {
        self.rect
    }

    #[inline]
    fn set_rect(&mut self, rect: Rect) -> Result<(), anyhow::Error> {
        self.update_rect(rect)
    }

    fn screen_size(&self) -> (u32, u32) {
        (screen_width(), screen_height())
    }

    fn read_to(&mut self, dest: &mut [u8]) -> Result<(), anyhow::Error> {
        let rect = self.rect;
        unsafe {
            self.frame.take();
            let frame = loop {
                match self.frame_pool.TryGetNextFrame() {
                    Ok(frame) => break frame,
                    Err(_) => continue,
                }
            };
            let source_texture: ID3D11Texture2D = get_d3d_interface_from_object(&frame.Surface()?)?;
            self.frame = Some(frame);

            let mut desc = D3D11_TEXTURE2D_DESC::default();
            source_texture.GetDesc(&mut desc);
            desc.BindFlags = 0;
            desc.MiscFlags = 0;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as _;

            let copy_texture = {
                let mut texture = None;
                self.d3d_device
                    .CreateTexture2D(&desc, None, Some(&mut texture))?;
                texture.unwrap()
            };
            copy_texture.SetEvictionPriority(DXGI_RESOURCE_PRIORITY_MAXIMUM.0);

            let source_region = D3D11_BOX {
                left: rect.left,
                right: rect.left + rect.width,
                top: rect.top,
                bottom: rect.top + rect.height,
                front: 0,
                back: 1,
            };
            self.d3d_context.CopySubresourceRegion(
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
            self.d3d_context.Map(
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
            self.d3d_context.Unmap(Some(&resource), 0);
        }
        Ok(())
    }
}
