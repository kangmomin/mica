//! Portable emulation of the positive 64-significand-bit arithmetic used by O2's
//! long-double decimal conversion (sqlite3.c:35050,35546). No host float formatting
//! or platform-dependent extended precision is involved.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Extended {
    exp: i32,
    sig: u64,
}

impl Extended {
    pub(crate) fn integer(n: u64) -> Self {
        if n == 0 {
            return Self { exp: 0, sig: 0 };
        }
        let shift = n.leading_zeros();
        Self {
            exp: -(shift as i32),
            sig: n << shift,
        }
    }

    pub(crate) fn float(r: f64) -> Self {
        let bits = r.to_bits();
        let e = ((bits >> 52) & 2047) as i32;
        let fraction = bits & ((1_u64 << 52) - 1);
        if e == 0 {
            let mut result = Self::integer(fraction);
            result.exp -= 1074;
            result
        } else {
            Self {
                exp: e - 1023 - 63,
                sig: (fraction | (1_u64 << 52)) << 11,
            }
        }
    }

    pub(crate) fn power10(e: i32) -> Self {
        let (sig, exp) = match e {
            -100 => (0xdff9772470297ebd, -396),
            -97 => (0xdab99e59958885c5, -386),
            -10 => (0xdbe6fecebdedd5bf, -97),
            -1 => (0xcccccccccccccccd, -67),
            1 => (0xa000000000000000, -60),
            7 => (0x9896800000000000, -40),
            10 => (0x9502f90000000000, -30),
            17 => (0xb1a2bc2ec5000000, -7),
            19 => (0x8ac7230489e80000, 0),
            29 => (0xa18f07d736b90be5, 33),
            100 => (0x924d692ca61be758, 269),
            119 => (0x9e9f11c4014dda7e, 332),
            _ => return Self::integer(1),
        };
        Self { sig, exp }
    }

    pub(crate) fn multiply(&mut self, other: Self) {
        let product = u128::from(self.sig) * u128::from(other.sig);
        if product == 0 {
            self.sig = 0;
            return;
        }
        let shift = 128 - product.leading_zeros() - 64;
        let mut sig = round_shift(product, shift);
        self.exp += other.exp + shift as i32;
        if sig > u128::from(u64::MAX) {
            sig >>= 1;
            self.exp += 1;
        }
        self.sig = sig as u64;
    }

    pub(crate) fn floor(self) -> u64 {
        if self.exp >= 0 {
            self.sig.checked_shl(self.exp as u32).unwrap_or(0)
        } else {
            self.sig.checked_shr(self.exp.unsigned_abs()).unwrap_or(0)
        }
    }

    pub(crate) fn to_float(self) -> f64 {
        if self.sig == 0 {
            return 0.0;
        }
        let mut e = self.exp + 63;
        if e > 1023 {
            return f64::INFINITY;
        }
        if e < -1022 {
            let shift = -1074 - self.exp;
            return f64::from_bits(round_shift(u128::from(self.sig), shift.max(0) as u32) as u64);
        }
        let mut sig = round_shift(u128::from(self.sig), 11) as u64;
        if sig == 1_u64 << 53 {
            sig >>= 1;
            e += 1;
        }
        if e > 1023 {
            return f64::INFINITY;
        }
        f64::from_bits(((e + 1023) as u64) << 52 | (sig & ((1_u64 << 52) - 1)))
    }
}

fn round_shift(v: u128, shift: u32) -> u128 {
    if shift == 0 {
        return v;
    }
    if shift >= 128 {
        return 0;
    }
    let q = v >> shift;
    let rem = v & ((1_u128 << shift) - 1);
    let half = 1_u128 << (shift - 1);
    q + u128::from(rem > half || (rem == half && q & 1 != 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binary_roundtrips() {
        for r in [1.0, 1e308, 1e-308, f64::from_bits(1), 0.1, f64::MAX] {
            assert_eq!(Extended::float(r).to_float().to_bits(), r.to_bits());
        }
        let mut r = Extended::integer(1);
        r.multiply(Extended::power10(-1));
        assert_eq!(r.to_float(), 0.1);
    }
}
