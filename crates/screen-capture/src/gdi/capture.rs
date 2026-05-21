use crate::cap_api::{Cap, Rect};
use crate::utils::{check_rect, screen_height, screen_width};
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits,
    GetWindowDC, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    HBITMAP, HDC, SRCCOPY,
};

pub struct GDICapture {
    rect: Rect,
    src_dc: HDC,
    mem_dc: HDC,
    bmp: HBITMAP,
    bmi: BITMAPINFO,
    temp_img: Vec<u8>,
}

unsafe impl Send for GDICapture {}
unsafe impl Sync for GDICapture {}

impl GDICapture {
    pub fn new(rect: Rect) -> anyhow::Result<Self> {
        check_rect(rect)?;
        let src_dc = unsafe { GetWindowDC(None) };
        let mem_dc = unsafe { CreateCompatibleDC(Some(src_dc)) };
        let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;
        bmi.bmiHeader.biClrUsed = 0;
        bmi.bmiHeader.biClrImportant = 0;
        bmi.bmiHeader.biWidth = rect.width as _;
        bmi.bmiHeader.biHeight = -(rect.height as i32);
        let bmp = unsafe { CreateCompatibleBitmap(src_dc, rect.width as i32, rect.height as i32) };
        unsafe {
            SelectObject(mem_dc, bmp.into());
        }
        Ok(Self {
            rect,
            src_dc,
            mem_dc,
            bmp,
            bmi,
            temp_img: vec![0; rect.bgra_len()],
        })
    }

    #[inline]
    fn update_rect(&mut self, rect: Rect) -> Result<(), anyhow::Error> {
        if rect != self.rect {
            check_rect(rect)?;
            self.rect = rect;
            self.bmi.bmiHeader.biWidth = rect.width as _;
            self.bmi.bmiHeader.biHeight = -(rect.height as i32);
            unsafe {
                DeleteObject(self.bmp.into()).ok()?;
                self.bmp = CreateCompatibleBitmap(self.src_dc, rect.width as _, rect.height as _);
                SelectObject(self.mem_dc, self.bmp.into());
            }
            self.temp_img = vec![0; rect.bgra_len()];
        }
        Ok(())
    }
}

impl Cap for GDICapture {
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

    #[inline]
    fn screen_size(&self) -> (u32, u32) {
        (screen_width(), screen_height())
    }

    fn read_to(&mut self, dest: &mut [u8]) -> Result<(), anyhow::Error> {
        let rect = self.rect;
        unsafe {
            BitBlt(
                self.mem_dc,
                0,
                0,
                rect.width as _,
                rect.height as _,
                Some(self.src_dc),
                rect.left as _,
                rect.top as _,
                SRCCOPY,
            )?;
            let bits = GetDIBits(
                self.mem_dc,
                self.bmp,
                0,
                rect.height,
                Some(self.temp_img.as_mut_ptr() as _),
                &mut self.bmi,
                DIB_RGB_COLORS,
            );
            if bits != rect.height as i32 {
                GetLastError().ok()?;
            }
        };

        for i in 0..(rect.width * rect.height) as usize {
            let d_i = i * 3;
            let s_i = i * 4;
            dest[d_i] = self.temp_img[s_i + 2];
            dest[d_i + 1] = self.temp_img[s_i + 1];
            dest[d_i + 2] = self.temp_img[s_i];
        }
        Ok(())
    }
}

impl Drop for GDICapture {
    fn drop(&mut self) {
        unsafe {
            if ReleaseDC(None, self.src_dc) == 0 {
                log::error!("ReleaseDC failed: {:?}", GetLastError());
            }
            if let Err(e) = DeleteDC(self.mem_dc).ok() {
                log::error!("{e}");
            }
            if let Err(e) = DeleteObject(self.bmp.into()).ok() {
                log::error!("{e}");
            }
        }
    }
}
