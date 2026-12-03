//! Integer GPU reduction; only 16 bytes are read synchronously for this same frame.
use super::*;
pub(super) struct Reduction {
    first: Program,
    next: Program,
    reference: Target,
    levels: Vec<Target>,
    valid: bool,
}
impl Reduction {
    pub fn new(size: (u32, u32)) -> Result<Self, String> {
        let mut levels = Vec::new();
        let (mut w, mut h) = size;
        loop {
            w = w.div_ceil(8);
            h = h.div_ceil(8);
            levels.push(Target::new((w, h), 0x8D70, GL_NEAREST)?);
            if w == 1 && h == 1 {
                break;
            }
        }
        let shader = include_str!("shaders/detector_reduce.frag");
        Ok(Self {
            first: Program::new(
                "detector reduce first",
                "#define FIRST\n",
                shader,
                &[c"current_samples", c"reference_samples"],
            )?,
            next: Program::new("detector reduce", "", shader, &[c"partial"])?,
            reference: Target::new(size, GL_RGBA8, GL_NEAREST)?,
            levels,
            valid: false,
        })
    }
    pub fn judge(
        &mut self,
        gl: &Gl,
        detector: &mut Detector,
        size: (usize, usize),
        across: usize,
        down: usize,
    ) -> Result<Seen, ()> {
        let seen = if self.valid {
            self.first.select();
            self.first.set(c"flip", &[0.0]);
            self.first.set(c"across", &[across as f32]);
            bind(0, GL_TEXTURE_2D, gl.sampled.texture);
            bind(1, GL_TEXTURE_2D, self.reference.texture);
            gl.draw(Some(&self.levels[0]));
            for i in 1..self.levels.len() {
                self.next.select();
                self.next.set(c"flip", &[0.0]);
                bind(0, GL_TEXTURE_2D, self.levels[i - 1].texture);
                gl.draw(Some(&self.levels[i]));
            }
            let mut sums = [0u32; 4];
            unsafe {
                glReadPixels(0, 0, 1, 1, 0x8D99, 0x1405, sums.as_mut_ptr().cast());
                if glGetError() != 0 {
                    return Err(());
                }
            }
            detector.look_metrics(size, sums[0] as u64, sums[1] as u64, (across * down) as u64)
        } else {
            detector.reset();
            self.valid = true;
            Seen::default()
        };
        if !seen.repeat {
            unsafe {
                glBindFramebuffer(0x8CA8, gl.sampled.framebuffer);
                glBindFramebuffer(0x8CA9, self.reference.framebuffer);
                let (w, h) = self.reference.size;
                glBlitFramebuffer(
                    0,
                    0,
                    w as i32,
                    h as i32,
                    0,
                    0,
                    w as i32,
                    h as i32,
                    0x4000,
                    GL_NEAREST as u32,
                );
                if glGetError() != 0 {
                    return Err(());
                }
            }
        }
        Ok(seen)
    }
}
