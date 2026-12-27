//! 定长十进制数：无堆分配、全部运算检查溢出。
//!
//! 表示：`value = v / 10^scale`，`scale <= 18`。普通四则、百分号、整数幂走这里，
//! 避免二进制浮点误差；小数指数由 `calc` 用 f64 计算后再转回本类型并统一舍入。

use core::fmt;

pub const MAX_SCALE: u32 = 18;
pub const RESULT_SCALE: u32 = 5;
/// 结果绝对值上限：1e15（换算到 5 位小数后的整数刻度为 1e20）。
const MAX_RESULT_SCALED: i128 = 100_000_000_000_000_000_000; // 1e20
const F64_SCALE: u32 = 12;
const F64_SCALE_FACTOR: f64 = 1_000_000_000_000.0; // 1e12

/// 10^0 .. 10^38（10^38 < i128::MAX ≈ 1.70e38）
const POW10: [i128; 39] = [
    1,
    10,
    100,
    1_000,
    10_000,
    100_000,
    1_000_000,
    10_000_000,
    100_000_000,
    1_000_000_000,
    10_000_000_000,
    100_000_000_000,
    1_000_000_000_000,
    10_000_000_000_000,
    100_000_000_000_000,
    1_000_000_000_000_000,
    10_000_000_000_000_000,
    100_000_000_000_000_000,
    1_000_000_000_000_000_000,
    10_000_000_000_000_000_000,
    100_000_000_000_000_000_000,
    1_000_000_000_000_000_000_000,
    10_000_000_000_000_000_000_000,
    100_000_000_000_000_000_000_000,
    1_000_000_000_000_000_000_000_000,
    10_000_000_000_000_000_000_000_000,
    100_000_000_000_000_000_000_000_000,
    1_000_000_000_000_000_000_000_000_000,
    10_000_000_000_000_000_000_000_000_000,
    100_000_000_000_000_000_000_000_000_000,
    1_000_000_000_000_000_000_000_000_000_000,
    10_000_000_000_000_000_000_000_000_000_000,
    100_000_000_000_000_000_000_000_000_000_000,
    1_000_000_000_000_000_000_000_000_000_000_000,
    10_000_000_000_000_000_000_000_000_000_000_000,
    100_000_000_000_000_000_000_000_000_000_000_000,
    1_000_000_000_000_000_000_000_000_000_000_000_000,
    10_000_000_000_000_000_000_000_000_000_000_000_000,
    100_000_000_000_000_000_000_000_000_000_000_000_000,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecimalError {
    Overflow,
    DivByZero,
    Domain,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Decimal {
    pub v: i128,
    pub scale: u32,
}

impl fmt::Debug for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut buf = [0u8; 48];
        let n = self.write_to(&mut buf);
        f.write_str(core::str::from_utf8(&buf[..n]).unwrap_or("?"))
    }
}

#[inline]
fn pow10(n: u32) -> Option<i128> {
    POW10.get(n as usize).copied()
}

impl Decimal {
    pub const ZERO: Decimal = Decimal { v: 0, scale: 0 };
    pub const ONE: Decimal = Decimal { v: 1, scale: 0 };

    /// 归一化：去掉小数尾随 0；0 统一为 (0, 0)。
    pub fn normalize(mut v: i128, mut scale: u32) -> Decimal {
        if v == 0 {
            return Decimal::ZERO;
        }
        while scale > 0 && v % 10 == 0 {
            v /= 10;
            scale -= 1;
        }
        Decimal { v, scale }
    }

    /// 把 `v / 10^from` 四舍五入（half away from zero）到 `to` 位小数。
    fn round_scale(v: i128, from: u32, to: u32) -> Option<i128> {
        if from <= to {
            let factor = pow10(to - from)?;
            return v.checked_mul(factor);
        }
        let factor = pow10(from - to)?;
        let q = v / factor;
        let r = v % factor;
        // factor 为 10^k（k>=1）必为偶数；|r| >= factor/2 即进一位（远离 0）。
        if r.unsigned_abs() >= (factor / 2) as u128 {
            if v >= 0 {
                q.checked_add(1)
            } else {
                q.checked_sub(1)
            }
        } else {
            Some(q)
        }
    }

    /// 由 `v / 10^scale` 构造，超过 18 位小数时舍入到 18 位。
    pub fn from_parts(v: i128, scale: u32) -> Result<Decimal, DecimalError> {
        if v == 0 {
            return Ok(Decimal::ZERO);
        }
        let v = if scale > MAX_SCALE {
            Self::round_scale(v, scale, MAX_SCALE).ok_or(DecimalError::Overflow)?
        } else {
            v
        };
        let scale = scale.min(MAX_SCALE);
        Ok(Self::normalize(v, scale))
    }

    pub fn neg(self) -> Result<Decimal, DecimalError> {
        match self.v.checked_neg() {
            Some(v) => Ok(Self::normalize(v, self.scale)),
            None => Err(DecimalError::Overflow),
        }
    }

    pub fn add(self, rhs: Decimal) -> Result<Decimal, DecimalError> {
        let scale = self.scale.max(rhs.scale);
        let a = self
            .v
            .checked_mul(pow10(scale - self.scale).ok_or(DecimalError::Overflow)?)
            .ok_or(DecimalError::Overflow)?;
        let b = rhs
            .v
            .checked_mul(pow10(scale - rhs.scale).ok_or(DecimalError::Overflow)?)
            .ok_or(DecimalError::Overflow)?;
        let v = a.checked_add(b).ok_or(DecimalError::Overflow)?;
        Self::from_parts(v, scale)
    }

    pub fn sub(self, rhs: Decimal) -> Result<Decimal, DecimalError> {
        self.add(rhs.neg()?)
    }

    pub fn mul(self, rhs: Decimal) -> Result<Decimal, DecimalError> {
        let v = self.v.checked_mul(rhs.v).ok_or(DecimalError::Overflow)?;
        Self::from_parts(v, self.scale + rhs.scale)
    }

    /// 除法：保留 18 位小数，half away from zero。
    pub fn div(self, rhs: Decimal) -> Result<Decimal, DecimalError> {
        if rhs.v == 0 {
            return Err(DecimalError::DivByZero);
        }
        if self.v == 0 {
            return Ok(Decimal::ZERO);
        }
        // (self.v / 10^sa) / (rhs.v / 10^sb) * 10^P = self.v * 10^(sb + P - sa) / rhs.v
        let shift = rhs.scale as i64 + MAX_SCALE as i64 - self.scale as i64;
        let (num, den) = if shift >= 0 {
            let factor = pow10(u32::try_from(shift).map_err(|_| DecimalError::Overflow)?)
                .ok_or(DecimalError::Overflow)?;
            (
                self.v.checked_mul(factor).ok_or(DecimalError::Overflow)?,
                rhs.v,
            )
        } else {
            let factor = pow10(u32::try_from(-shift).map_err(|_| DecimalError::Overflow)?)
                .ok_or(DecimalError::Overflow)?;
            (
                self.v,
                rhs.v.checked_mul(factor).ok_or(DecimalError::Overflow)?,
            )
        };
        let negative = (num < 0) ^ (den < 0);
        let abs_num = num.unsigned_abs();
        let abs_den = den.unsigned_abs();
        if abs_den == 0 {
            return Err(DecimalError::DivByZero);
        }
        let mut q = abs_num / abs_den;
        let r = abs_num % abs_den;
        // 2r >= den  <=>  r >= den - r（避免 r*2 溢出）
        if r > 0 && r >= abs_den - r {
            q += 1;
        }
        let q = i128::try_from(q).map_err(|_| DecimalError::Overflow)?;
        let v = if negative { -q } else { q };
        Self::from_parts(v, MAX_SCALE)
    }

    /// 后缀百分号：a% = a / 100。
    pub fn percent(self) -> Result<Decimal, DecimalError> {
        Self::from_parts(self.v, self.scale + 2)
    }

    /// 整数次幂（含负指数 → 倒数）；0^负数 → Domain。
    pub fn pow_int(mut base: Decimal, exp: i128) -> Result<Decimal, DecimalError> {
        if exp == 0 {
            return Ok(Decimal::ONE);
        }
        if base.v == 0 {
            return if exp < 0 {
                Err(DecimalError::Domain)
            } else {
                Ok(Decimal::ZERO)
            };
        }
        let neg_exp = exp < 0;
        let mut e = exp.unsigned_abs();
        if neg_exp && base.v != 0 {
            // 负指数：若 |base|^e 明显超过十进制精度上限（> 1e18），其倒数 < 1e-18，
            // 最终 5 位小数结果必为 0；提前返回 ZERO，避免大指数先溢出/空转。
            let abs_f = base.to_f64().abs();
            if abs_f > 1.0 {
                let log10_abs = abs_f.log10();
                if log10_abs > 0.0 && log10_abs * (e as f64) > MAX_SCALE as f64 {
                    return Ok(Decimal::ZERO);
                }
            }
        }
        let mut result = Decimal::ONE;
        while e > 0 {
            if e & 1 == 1 {
                result = result.mul(base)?;
            }
            e >>= 1;
            if e > 0 {
                base = base.mul(base)?;
            }
        }
        if neg_exp {
            Decimal::ONE.div(result)
        } else {
            Ok(result)
        }
    }

    pub fn to_f64(self) -> f64 {
        (self.v as f64) / 10f64.powi(self.scale as i32)
    }

    /// f64 → 十进制（12 位小数，round half away from zero）。
    pub fn from_f64(x: f64) -> Result<Decimal, DecimalError> {
        if !x.is_finite() {
            return Err(DecimalError::Overflow);
        }
        if x == 0.0 {
            return Ok(Decimal::ZERO);
        }
        // 防止后续乘 1e12 / 转 i128 溢出；远小于 i128 可表示范围。
        if x.abs() > 1.0e24 {
            return Err(DecimalError::Overflow);
        }
        let scaled = (x * F64_SCALE_FACTOR).round();
        if !scaled.is_finite() || scaled.abs() > i128::MAX as f64 {
            return Err(DecimalError::Overflow);
        }
        Self::from_parts(scaled as i128, F64_SCALE)
    }

    /// 最终结果：四舍五入到 5 位小数、|结果| ≤ 1e15、去掉尾随 0。
    pub fn finalize(self) -> Result<Decimal, DecimalError> {
        let v = Self::round_scale(self.v, self.scale, RESULT_SCALE).ok_or(DecimalError::Overflow)?;
        if v.unsigned_abs() > MAX_RESULT_SCALED as u128 {
            return Err(DecimalError::Overflow);
        }
        Ok(Self::normalize(v, RESULT_SCALE))
    }

    /// 写入 ASCII 十进制字符串，返回写入字节数；缓冲不足返回 0。
    pub fn write_to(self, out: &mut [u8]) -> usize {
        let mut buf = [0u8; 48];
        let mut n = 0usize;
        if self.v == 0 {
            if out.is_empty() {
                return 0;
            }
            out[0] = b'0';
            return 1;
        }
        let negative = self.v < 0;
        let mut abs = self.v.unsigned_abs();
        let scale = self.scale as usize;
        // 生成小数部分（低位）到临时数组
        let mut frac = [0u8; 24];
        for i in 0..scale {
            frac[i] = b'0' + (abs % 10) as u8;
            abs /= 10;
        }
        // 整数部分
        let mut int_digits = [0u8; 40];
        let mut int_len = 0usize;
        if abs == 0 {
            int_digits[0] = b'0';
            int_len = 1;
        } else {
            while abs > 0 && int_len < int_digits.len() {
                int_digits[int_len] = b'0' + (abs % 10) as u8;
                abs /= 10;
                int_len += 1;
            }
        }
        if negative {
            if n >= buf.len() {
                return 0;
            }
            buf[n] = b'-';
            n += 1;
        }
        for i in (0..int_len).rev() {
            if n >= buf.len() {
                return 0;
            }
            buf[n] = int_digits[i];
            n += 1;
        }
        if scale > 0 {
            // frac[0] 是最低位小数；去掉小数末尾的 0（正常情况下已归一化，这里兜底）
            let mut first = 0usize;
            while first < scale && frac[first] == b'0' {
                first += 1;
            }
            if first < scale {
                if n + 1 + (scale - first) > buf.len() {
                    return 0;
                }
                buf[n] = b'.';
                n += 1;
                for i in (first..scale).rev() {
                    buf[n] = frac[i];
                    n += 1;
                }
            }
        }
        if n > out.len() {
            return 0;
        }
        out[..n].copy_from_slice(&buf[..n]);
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        // 测试辅助：简单解析（不含符号以外的运算）
        let neg = s.starts_with('-');
        let s = s.trim_start_matches('-');
        let (int_part, frac_part) = match s.split_once('.') {
            Some((a, b)) => (a, b),
            None => (s, ""),
        };
        let mut v = 0i128;
        for c in int_part.chars().chain(frac_part.chars()) {
            v = v * 10 + (c as u8 - b'0') as i128;
        }
        if neg {
            v = -v;
        }
        Decimal::normalize(v, frac_part.len() as u32)
    }

    fn fmt(d: Decimal) -> String {
        let mut b = [0u8; 48];
        let n = d.write_to(&mut b);
        String::from_utf8(b[..n].to_vec()).unwrap()
    }

    #[test]
    fn add_avoids_binary_float_error() {
        let r = d("0.1").add(d("0.2")).unwrap().finalize().unwrap();
        assert_eq!(fmt(r), "0.3");
    }

    #[test]
    fn div_and_rounding() {
        let r = Decimal::ONE.div(d("3")).unwrap().finalize().unwrap();
        assert_eq!(fmt(r), "0.33333");
        let r = Decimal::ONE.div(d("8")).unwrap().finalize().unwrap();
        assert_eq!(fmt(r), "0.125");
        let r = d("1.000005").finalize().unwrap();
        assert_eq!(fmt(r), "1.00001");
        let r = d("-1.000005").finalize().unwrap();
        assert_eq!(fmt(r), "-1.00001");
        let r = d("-0.000004").finalize().unwrap();
        assert_eq!(fmt(r), "0");
        let r = d("12.000001").finalize().unwrap();
        assert_eq!(fmt(r), "12");
    }

    #[test]
    fn division_by_zero() {
        assert_eq!(Decimal::ONE.div(Decimal::ZERO), Err(DecimalError::DivByZero));
    }

    #[test]
    fn percentages() {
        assert_eq!(fmt(d("50").percent().unwrap().finalize().unwrap()), "0.5");
        let r = d("100").mul(d("50").percent().unwrap()).unwrap().finalize().unwrap();
        assert_eq!(fmt(r), "50");
    }

    #[test]
    fn integer_pow() {
        let r = Decimal::pow_int(d("2"), 3).unwrap().finalize().unwrap();
        assert_eq!(fmt(r), "8");
        let r = Decimal::pow_int(d("2"), -1).unwrap().finalize().unwrap();
        assert_eq!(fmt(r), "0.5");
        let r = Decimal::pow_int(d("2"), -3).unwrap().finalize().unwrap();
        assert_eq!(fmt(r), "0.125");
        let r = Decimal::pow_int(d("-2"), 3).unwrap().finalize().unwrap();
        assert_eq!(fmt(r), "-8");
        assert_eq!(Decimal::pow_int(Decimal::ZERO, 0).unwrap(), Decimal::ONE);
        assert_eq!(Decimal::pow_int(Decimal::ZERO, -1), Err(DecimalError::Domain));
        assert!(Decimal::pow_int(d("9999999999"), 99).is_err());
    }

    #[test]
    fn negative_exponent_underflow_is_zero() {
        // 负指数下溢到 0（不是溢出错误）
        assert_eq!(Decimal::pow_int(d("2"), -9999999).unwrap(), Decimal::ZERO);
        assert_eq!(Decimal::pow_int(d("2"), -1000).unwrap(), Decimal::ZERO);
        assert_eq!(Decimal::pow_int(d("-2"), -9999999).unwrap(), Decimal::ZERO);
        assert_eq!(
            Decimal::pow_int(d("2"), -9999999).unwrap().finalize().unwrap(),
            Decimal::ZERO
        );
        // 正常负指数结果不受影响
        assert_eq!(fmt(Decimal::pow_int(d("2"), -1).unwrap().finalize().unwrap()), "0.5");
        assert_eq!(fmt(Decimal::pow_int(d("-2"), -3).unwrap().finalize().unwrap()), "-0.125");
        assert_eq!(
            fmt(Decimal::pow_int(d("2"), -10).unwrap().finalize().unwrap()),
            "0.00098"
        );
        // 0 的负指数仍是错误；0.5^大正指数仍按原逻辑下溢到 0
        assert_eq!(Decimal::pow_int(Decimal::ZERO, -1), Err(DecimalError::Domain));
        assert_eq!(Decimal::pow_int(d("0.5"), 99999999).unwrap(), Decimal::ZERO);
    }

    #[test]
    fn f64_roundtrip() {
        let r = Decimal::from_f64(2f64.powf(0.5)).unwrap().finalize().unwrap();
        assert_eq!(fmt(r), "1.41421");
    }

    #[test]
    fn result_limit() {
        let ok = d("1000000000000000").finalize().unwrap();
        assert_eq!(fmt(ok), "1000000000000000");
        let bad = d("1000000000000001").finalize();
        assert_eq!(bad, Err(DecimalError::Overflow));
    }
}
