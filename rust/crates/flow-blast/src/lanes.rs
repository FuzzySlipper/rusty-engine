//! Four numbers at a time, as every processor this runs on has registers for.
//! Each operation is a loop of four that the compiler makes one instruction of.

use std::ops::{Add, Div, Mul, Neg, Sub};

pub(crate) const LANES: usize = 4;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[repr(align(16))]
pub(crate) struct Lanes(pub [f32; LANES]);

/// Which lanes something holds for: all bits of one are set, or none.
#[derive(Debug, Clone, Copy)]
#[repr(align(16))]
pub(crate) struct Mask([u32; LANES]);

macro_rules! lanewise {
    ($name:ident, $call:ident, $op:tt) => {
        impl $name for Lanes {
            type Output = Self;
            #[inline(always)]
            fn $call(self, other: Self) -> Self {
                let ([a, b, c, d], [e, f, g, h]) = (self.0, other.0);
                Self([a $op e, b $op f, c $op g, d $op h])
            }
        }
        impl $name<f32> for Lanes {
            type Output = Self;
            #[inline(always)]
            fn $call(self, other: f32) -> Self {
                let [a, b, c, d] = self.0;
                Self([a $op other, b $op other, c $op other, d $op other])
            }
        }
    };
}
lanewise!(Add, add, +);
lanewise!(Sub, sub, -);
lanewise!(Mul, mul, *);
lanewise!(Div, div, /);

impl Neg for Lanes {
    type Output = Self;
    #[inline(always)]
    fn neg(self) -> Self {
        Self(self.0.map(|one| -one))
    }
}

impl Lanes {
    #[inline(always)]
    pub fn abs(self) -> Self {
        Self(self.0.map(f32::abs))
    }

    #[inline(always)]
    pub fn min(self, other: Self) -> Self {
        self.over(other).pick(other, self)
    }

    #[inline(always)]
    pub fn max(self, other: Self) -> Self {
        self.over(other).pick(self, other)
    }

    /// Where this is more than another.
    #[inline(always)]
    pub fn over(self, other: Self) -> Mask {
        let ([a, b, c, d], [e, f, g, h]) = (self.0, other.0);
        let bits = |holds: bool| if holds { u32::MAX } else { 0 };
        Mask([bits(a > e), bits(b > f), bits(c > g), bits(d > h)])
    }

    /// As large as this, with the sign of another.
    #[inline(always)]
    pub fn signed(self, other: Self) -> Self {
        let ([a, b, c, d], [e, f, g, h]) = (self.0, other.0);
        Self([a.copysign(e), b.copysign(f), c.copysign(g), d.copysign(h)])
    }
}

impl Mask {
    /// One where it holds, and the other elsewhere.
    #[inline(always)]
    pub fn pick(self, one: Lanes, other: Lanes) -> Lanes {
        let ([a, b, c, d], [e, f, g, h], [i, j, k, l]) = (one.0, other.0, self.0);
        let pick = |one: f32, other: f32, mask: u32| {
            f32::from_bits((one.to_bits() & mask) | (other.to_bits() & !mask))
        };
        Lanes([pick(a, e, i), pick(b, f, j), pick(c, g, k), pick(d, h, l)])
    }

    #[inline(always)]
    pub fn and(self, other: Self) -> Self {
        let ([a, b, c, d], [e, f, g, h]) = (self.0, other.0);
        Self([a & e, b & f, c & g, d & h])
    }

    #[inline(always)]
    pub fn differs(self, other: Self) -> Self {
        let ([a, b, c, d], [e, f, g, h]) = (self.0, other.0);
        Self([a ^ e, b ^ f, c ^ g, d ^ h])
    }
}
