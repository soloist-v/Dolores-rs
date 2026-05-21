#[derive(Debug, Copy, Clone, PartialEq, Eq, Default)]
pub struct Rect {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub const fn new(left: u32, top: u32, width: u32, height: u32) -> Self {
        Self {
            left,
            top,
            width,
            height,
        }
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    #[inline]
    pub const fn rgb_len(self) -> usize {
        self.width as usize * self.height as usize * 3
    }

    #[inline]
    pub const fn bgra_len(self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

pub trait Cap {
    fn game_rect(&self) -> Option<Rect>;
    fn cap_rect(&self) -> Rect;
    fn set_rect(&mut self, rect: Rect) -> Result<(), anyhow::Error>;
    fn screen_size(&self) -> (u32, u32);
    fn read_to(&mut self, dest: &mut [u8]) -> Result<(), anyhow::Error>;
}

pub struct EmptyCap;

impl Cap for EmptyCap {
    fn game_rect(&self) -> Option<Rect> {
        None
    }

    fn cap_rect(&self) -> Rect {
        Rect::default()
    }
    fn set_rect(&mut self, _rect: Rect) -> Result<(), anyhow::Error> {
        Ok(())
    }

    fn screen_size(&self) -> (u32, u32) {
        (0, 0)
    }

    fn read_to(&mut self, _dest: &mut [u8]) -> Result<(), anyhow::Error> {
        Ok(())
    }
}
