use crate::cap_api::{Cap, Rect};
use crate::utils::{bgra_to_rgb, check_rect, screen_height, screen_width};
use windows::core::Interface;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_BOX,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter1, IDXGIDevice1, IDXGIOutput1, IDXGIOutputDuplication, DXGI_ERROR_UNSUPPORTED,
    DXGI_OUTDUPL_FRAME_INFO, DXGI_RESOURCE_PRIORITY_MAXIMUM,
};

pub struct DxgiCapture {
    rect: Rect,
    timeout_ms: u32,
    dest_texture: Option<ID3D11Texture2D>,
    desk_duplicate: IDXGIOutputDuplication,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
}

unsafe impl Send for DxgiCapture {}
unsafe impl Sync for DxgiCapture {}

impl DxgiCapture {
    pub fn new(rect: Rect, timeout: std::time::Duration) -> anyhow::Result<Self> {
        check_rect(rect)?;
        unsafe {
            let mut device1 = None;
            let mut context1 = None;
            let mut result = D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device1),
                None,
                Some(&mut context1),
            );
            if let Err(error) = &result {
                if error.code() == DXGI_ERROR_UNSUPPORTED {
                    result = D3D11CreateDevice(
                        None,
                        D3D_DRIVER_TYPE_WARP,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device1),
                        None,
                        Some(&mut context1),
                    );
                }
            }
            result?;
            let (device, context) = (device1.unwrap(), context1.unwrap());
            let dxgi_device = device.cast::<IDXGIDevice1>()?;
            let dxgi_adapter = dxgi_device.GetParent::<IDXGIAdapter1>()?;
            let dxgi_output = dxgi_adapter.EnumOutputs(0)?;
            let dxgi_output1 = dxgi_output.cast::<IDXGIOutput1>()?;
            let desk_duplicate = dxgi_output1.DuplicateOutput(&device)?;
            Ok(Self {
                rect,
                timeout_ms: timeout.as_millis() as u32,
                device,
                context,
                desk_duplicate,
                dest_texture: None,
            })
        }
    }

    #[inline]
    fn update_rect(&mut self, rect: Rect) -> Result<(), anyhow::Error> {
        check_rect(rect)?;
        self.rect = rect;
        self.dest_texture = None;
        Ok(())
    }
}

impl Cap for DxgiCapture {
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
            struct FrameGuard<'a> {
                desk_duplicate: &'a IDXGIOutputDuplication,
            }
            impl<'a> Drop for FrameGuard<'a> {
                fn drop(&mut self) {
                    let _ = unsafe { self.desk_duplicate.ReleaseFrame() };
                }
            }

            let frame_texture = {
                let mut desktop_resource: Option<windows::Win32::Graphics::Dxgi::IDXGIResource> =
                    None;
                let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
                self.desk_duplicate.AcquireNextFrame(
                    self.timeout_ms,
                    &mut frame_info,
                    &mut desktop_resource,
                )?;
                desktop_resource.unwrap().cast::<ID3D11Texture2D>()?
            };
            let _frame_guard = FrameGuard {
                desk_duplicate: &self.desk_duplicate,
            };

            let dest_texture = match self.dest_texture.as_ref() {
                Some(texture) => texture,
                None => {
                    let texture_desc = D3D11_TEXTURE2D_DESC {
                        Width: self.rect.width,
                        Height: self.rect.height,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as _,
                        MiscFlags: 0,
                    };
                    let mut dest_texture = None;
                    self.device
                        .CreateTexture2D(&texture_desc, None, Some(&mut dest_texture))?;
                    let dest_texture = dest_texture.unwrap();
                    dest_texture.SetEvictionPriority(DXGI_RESOURCE_PRIORITY_MAXIMUM.0);
                    self.dest_texture = Some(dest_texture);
                    self.dest_texture.as_ref().unwrap()
                }
            };

            let source_region = D3D11_BOX {
                left: rect.left,
                right: rect.left + rect.width,
                top: rect.top,
                bottom: rect.top + rect.height,
                front: 0,
                back: 1,
            };

            self.context.CopySubresourceRegion(
                dest_texture,
                0,
                0,
                0,
                0,
                &frame_texture,
                0,
                Some(&source_region),
            );

            struct MapGuard<'a> {
                context: &'a ID3D11DeviceContext,
                resource: &'a ID3D11Texture2D,
                subresource: u32,
            }
            impl<'a> Drop for MapGuard<'a> {
                fn drop(&mut self) {
                    unsafe {
                        self.context.Unmap(self.resource, self.subresource);
                    }
                }
            }

            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(dest_texture, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let _map_guard = MapGuard {
                context: &self.context,
                resource: dest_texture,
                subresource: 0,
            };
            let rdata = std::slice::from_raw_parts(
                map.pData as *const u8,
                map.RowPitch as usize * rect.height as usize,
            );
            bgra_to_rgb(
                rdata,
                dest,
                rect.width as usize,
                rect.height as usize,
                map.RowPitch as usize,
            );
            Ok(())
        }
    }
}
