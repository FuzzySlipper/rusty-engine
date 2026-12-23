//! The square inverse FFT gameplay evaluates a band with: `+i` exponent, no
//! scaling. Every butterfly takes whole rows, so the compiler vectorizes it,
//! and it uses no instruction one machine has and another lacks: two machines
//! get the same sea to the bit.

/// Twiddles for one size, a power of two.
#[derive(Debug, Clone)]
pub(crate) struct Fft {
    size: usize,
    /// `e^{+2πi j / size}` for `j < size / 2`.
    twiddles: Vec<[f32; 2]>,
}

/// A square grid of complex values, real and imaginary parts apart.
#[derive(Debug, Clone)]
pub(crate) struct Grid {
    pub(crate) re: Vec<f32>,
    pub(crate) im: Vec<f32>,
}

impl Grid {
    pub(crate) fn zero(size: usize) -> Self {
        Self {
            re: vec![0.0; size * size],
            im: vec![0.0; size * size],
        }
    }

    pub(crate) fn clear(&mut self) {
        self.re.fill(0.0);
        self.im.fill(0.0);
    }
}

impl Fft {
    pub(crate) fn new(size: usize) -> Self {
        assert!(size.is_power_of_two());
        let step = std::f64::consts::TAU / size as f64;
        Self {
            size,
            twiddles: (0..size / 2)
                .map(|j| {
                    let (sin, cos) = (step * j as f64).sin_cos();
                    [cos as f32, sin as f32]
                })
                .collect(),
        }
    }

    /// Transforms `grid` in place along both axes; `spare` is scratch.
    pub(crate) fn inverse(&self, grid: &mut Grid, spare: &mut Grid) {
        self.columns(grid, spare);
        self.transpose(grid);
        self.columns(grid, spare);
        self.transpose(grid);
    }

    /// Transforms every column: Stockham's self-sorting radix-2 passes, each
    /// butterfly over two whole rows.
    fn columns(&self, grid: &mut Grid, spare: &mut Grid) {
        let size = self.size;
        let half = size / 2;
        let row = |j: usize| j * size..(j + 1) * size;
        // A pass joins transforms of length `length` into ones twice as long.
        let mut length = 1;
        while length < size {
            let groups = half / length;
            for group in 0..groups {
                for j in 0..length {
                    let [cos, sin] = self.twiddles[j * groups];
                    let from = group * length + j;
                    let (ar, ai) = (&grid.re[row(from)], &grid.im[row(from)]);
                    let (br, bi) = (&grid.re[row(from + half)], &grid.im[row(from + half)]);
                    let to = 2 * group * length + j;
                    let (upper, lower) = spare.re[to * size..].split_at_mut(length * size);
                    let (sum_re, difference_re) = (&mut upper[..size], &mut lower[..size]);
                    let (upper, lower) = spare.im[to * size..].split_at_mut(length * size);
                    let (sum_im, difference_im) = (&mut upper[..size], &mut lower[..size]);
                    for x in 0..size {
                        let re = br[x] * cos - bi[x] * sin;
                        let im = br[x] * sin + bi[x] * cos;
                        sum_re[x] = ar[x] + re;
                        sum_im[x] = ai[x] + im;
                        difference_re[x] = ar[x] - re;
                        difference_im[x] = ai[x] - im;
                    }
                }
            }
            std::mem::swap(grid, spare);
            length *= 2;
        }
    }

    fn transpose(&self, grid: &mut Grid) {
        const BLOCK: usize = 16;
        let size = self.size;
        for values in [&mut grid.re, &mut grid.im] {
            for z0 in (0..size).step_by(BLOCK) {
                for x0 in (z0..size).step_by(BLOCK) {
                    for z in z0..(z0 + BLOCK).min(size) {
                        for x in x0.max(z + 1)..(x0 + BLOCK).min(size) {
                            values.swap(z * size + x, x * size + z);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_the_plain_sum() {
        for size in [2usize, 8, 32] {
            let mut grid = Grid::zero(size);
            for i in 0..size * size {
                grid.re[i] = ((i * 7919) % 101) as f32 / 101.0 - 0.5;
                grid.im[i] = ((i * 104_729) % 97) as f32 / 97.0 - 0.5;
            }
            let input = grid.clone();
            Fft::new(size).inverse(&mut grid, &mut Grid::zero(size));
            for (x, z) in [(0, 0), (1, 0), (size / 2, 1), (size - 1, size - 1)] {
                let (mut re, mut im) = (0.0, 0.0);
                for m in 0..size {
                    for n in 0..size {
                        let turn = ((n * x + m * z) % size) as f64 / size as f64;
                        let (sin, cos) = (turn * std::f64::consts::TAU).sin_cos();
                        let (a, b) = (
                            f64::from(input.re[m * size + n]),
                            f64::from(input.im[m * size + n]),
                        );
                        re += a * cos - b * sin;
                        im += a * sin + b * cos;
                    }
                }
                let at = z * size + x;
                assert!((f64::from(grid.re[at]) - re).abs() < 1e-4, "{size} {x} {z}");
                assert!((f64::from(grid.im[at]) - im).abs() < 1e-4, "{size} {x} {z}");
            }
        }
    }
}
