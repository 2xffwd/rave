//! An 8-bit grey image (0 black, 255 white), the form every decoded page
//! takes before it goes to Tesseract.

/// Pixels decoded from one image at most (decompression bombs): an A4 page
/// scanned at 600 dpi is 35 MP.
pub const MAX_DECODE_PIXELS: u64 = 64_000_000;

/// Pixels handed to Tesseract at most: bigger pages are scaled down (an A4
/// page at 400 dpi is 15.5 MP; more resolution does not help OCR).
pub const MAX_OCR_PIXELS: u64 = 16_000_000;

/// An 8-bit grey image, rows top to bottom, no padding.
#[derive(Clone, PartialEq, Eq)]
pub struct Gray {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Gray {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Gray({}x{})", self.width, self.height)
    }
}

impl Gray {
    /// A white image.
    pub fn white(width: u32, height: u32) -> Self {
        Self { width, height, data: vec![255; width as usize * height as usize] }
    }

    pub fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// Rows of 1-bit samples (MSB first, rows padded to a byte), `one_is_black`
    /// saying what a 1 bit is.
    pub fn from_bits(width: u32, height: u32, bits: &[u8], one_is_black: bool) -> Self {
        let stride = (width as usize).div_ceil(8);
        let mut out = Self::white(width, height);
        for (y, row) in bits.chunks(stride).take(height as usize).enumerate() {
            let line = &mut out.data[y * width as usize..(y + 1) * width as usize];
            for (x, px) in line.iter_mut().enumerate() {
                let bit = row.get(x / 8).is_some_and(|b| b & (0x80 >> (x % 8)) != 0);
                *px = if bit == one_is_black { 0 } else { 255 };
            }
        }
        out
    }

    pub fn invert(&mut self) {
        for p in &mut self.data {
            *p = 255 - *p;
        }
    }

    /// Share of dark pixels (below the middle grey).
    pub fn dark_share(&self) -> f64 {
        if self.data.is_empty() {
            return 0.0;
        }
        self.data.iter().filter(|&&p| p < 128).count() as f64 / self.data.len() as f64
    }

    /// A bi-level page that is mostly black is a negative (a wrong
    /// BlackIs1 or Decode array, an inverted mask): turn it around, as
    /// Tesseract reads dark text on light paper.
    pub fn fix_negative(&mut self) {
        if self.dark_share() > 0.6 {
            self.invert();
        }
    }

    /// Turned clockwise by `degrees` (a multiple of 90, as a PDF page's /Rotate).
    pub fn rotated(self, degrees: i64) -> Self {
        let (w, h) = (self.width as usize, self.height as usize);
        match degrees.rem_euclid(360) {
            90 => {
                let mut out = vec![0u8; w * h];
                for y in 0..h {
                    for x in 0..w {
                        out[x * h + (h - 1 - y)] = self.data[y * w + x];
                    }
                }
                Self { width: self.height, height: self.width, data: out }
            }
            180 => {
                let mut data = self.data;
                data.reverse();
                Self { data, ..self }
            }
            270 => {
                let mut out = vec![0u8; w * h];
                for y in 0..h {
                    for x in 0..w {
                        out[(w - 1 - x) * h + y] = self.data[y * w + x];
                    }
                }
                Self { width: self.height, height: self.width, data: out }
            }
            _ => self,
        }
    }

    /// Scaled down (box filter, an integer factor) to at most
    /// `MAX_OCR_PIXELS`.
    pub fn limited(self) -> Self {
        if self.pixels() <= MAX_OCR_PIXELS {
            return self;
        }
        let mut f = 2u32;
        while self.pixels() / u64::from(f * f) > MAX_OCR_PIXELS {
            f += 1;
        }
        let (w, h) = ((self.width / f).max(1), (self.height / f).max(1));
        let mut out = Vec::with_capacity(w as usize * h as usize);
        let stride = self.width as usize;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let mut sum = 0u32;
                for dy in 0..f as usize {
                    let row = (y * f as usize + dy) * stride + x * f as usize;
                    sum += self.data[row..row + f as usize].iter().map(|&p| u32::from(p)).sum::<u32>();
                }
                out.push((sum / (f * f)) as u8);
            }
        }
        Self { width: w, height: h, data: out }
    }
}

/// Luma of an RGB sample (ITU-R BT.601, as Leptonica and libjpeg do).
pub fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 + 500) / 1000) as u8
}

/// Luma of a CMYK sample (no colour management: good enough for text).
pub fn cmyk_luma(c: u8, m: u8, y: u8, k: u8) -> u8 {
    let ink = |v: u8| u32::from(255 - v) * u32::from(255 - k) / 255;
    luma(ink(c) as u8, ink(m) as u8, ink(y) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_rotation_and_scaling() {
        // 10x2: first row black at x=0 and x=9, second white.
        let g = Gray::from_bits(10, 2, &[0b1000_0000, 0b0100_0000, 0, 0], true);
        assert_eq!(&g.data[..10], &[0, 255, 255, 255, 255, 255, 255, 255, 255, 0]);
        assert!(g.data[10..].iter().all(|&p| p == 255));
        let inverted = Gray::from_bits(10, 2, &[0b1000_0000, 0b0100_0000, 0, 0], false);
        assert_eq!(inverted.data[0], 255);
        // 2x3 turned: (x, y) -> (h-1-y, x).
        let g = Gray { width: 2, height: 3, data: vec![1, 2, 3, 4, 5, 6] };
        let r = g.clone().rotated(90);
        assert_eq!((r.width, r.height, r.data.clone()), (3, 2, vec![5, 3, 1, 6, 4, 2]));
        assert_eq!(r.rotated(270), g);
        assert_eq!(g.clone().rotated(180).data, vec![6, 5, 4, 3, 2, 1]);
        assert_eq!(g.clone().rotated(-90), g.clone().rotated(270));
        let big = Gray::white(5000, 4000);
        let small = big.limited();
        assert!(small.pixels() <= MAX_OCR_PIXELS && small.width == 2500, "{small:?}");
        let mut neg = Gray { width: 4, height: 1, data: vec![0, 0, 0, 255] };
        neg.fix_negative();
        assert_eq!(neg.data, [255, 255, 255, 0]);
    }
}
