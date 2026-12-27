//! 表达式回溯、解析与求值（纯逻辑，不依赖 Win32，不分配堆内存）。
//!
//! 语法与优先级：括号 > 幂(`^` / `**`) > 后缀百分号 `%` > 乘除(`*` `/` `×` `x`) > 加减；
//! 一元正负号作用于操作数，指数位置允许一元负号（`2^-1`）。不支持隐式乘法、函数、科学计数法。

use crate::decimal::{Decimal, DecimalError, RESULT_SCALE};
use core::fmt;

pub const MAX_EXPR_LEN: usize = 128;
pub const MAX_PAREN_DEPTH: u32 = 32;

/// 固定长度 ASCII 结果字符串（无堆分配）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FixedStr {
    buf: [u8; 48],
    len: u8,
}

impl FixedStr {
    pub fn from_decimal(d: Decimal) -> FixedStr {
        let mut buf = [0u8; 48];
        let n = d.write_to(&mut buf);
        FixedStr {
            buf,
            len: n.min(48) as u8,
        }
    }

    pub fn from_ascii(s: &str) -> FixedStr {
        let mut buf = [0u8; 48];
        let bytes = s.as_bytes();
        let n = bytes.len().min(48);
        buf[..n].copy_from_slice(&bytes[..n]);
        FixedStr {
            buf,
            len: n as u8,
        }
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }
}

impl fmt::Display for FixedStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for FixedStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\"", self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcError {
    Empty,
    TooLong,
    TooDeep,
    UnknownChar,
    UnbalancedParen,
    /// 缺少操作数，如 `3+`、`2*`、`()`。
    Incomplete,
    /// 结构非法，如连续运算符、隐式乘法、`%` 位置错误。
    Syntax,
    DivByZero,
    Domain,
    Overflow,
}

impl CalcError {
    /// 气泡上显示的简短中文原因。
    pub fn message(self) -> &'static str {
        match self {
            CalcError::DivByZero => "除数不能为 0",
            CalcError::UnbalancedParen => "括号不匹配",
            CalcError::TooLong | CalcError::TooDeep => "表达式过长",
            CalcError::Overflow => "结果超出范围",
            CalcError::Incomplete => "表达式不完整",
            CalcError::Empty | CalcError::UnknownChar | CalcError::Syntax | CalcError::Domain => {
                "无法计算"
            }
        }
    }
}

impl From<DecimalError> for CalcError {
    fn from(e: DecimalError) -> Self {
        match e {
            DecimalError::Overflow => CalcError::Overflow,
            DecimalError::DivByZero => CalcError::DivByZero,
            DecimalError::Domain => CalcError::Domain,
        }
    }
}

#[inline]
fn is_ws(c: char) -> bool {
    c == ' ' || c == '\t'
}

#[inline]
fn is_operand(c: char) -> bool {
    c.is_ascii_digit() || c == ')' || c == '%'
}

/// 回溯时可进入表达式的字符（`x` 需额外判断两侧）。
#[inline]
fn is_expr_char(c: char) -> bool {
    c.is_ascii_digit()
        || matches!(
            c,
            '.' | '+' | '-' | '*' | '/' | '(' | ')' | '%' | '^' | '×' | 'x' | ' ' | '\t'
        )
}

/// 从输入缓冲末尾向左回溯出表达式；`x` 只有两侧（忽略空白后）都是操作数时才作为乘号，
/// 否则作为边界停止回溯。返回去掉首尾空白后的切片；空则返回空切片。
pub fn extract_expression(buf: &[char]) -> &[char] {
    let mut start = buf.len();
    let mut i = buf.len();
    while i > 0 {
        i -= 1;
        let c = buf[i];
        if is_expr_char(c) && c != 'x' {
            start = i;
            continue;
        }
        if c == 'x' {
            let mut l = i;
            let mut left = None;
            while l > 0 {
                l -= 1;
                if !is_ws(buf[l]) {
                    left = Some(buf[l]);
                    break;
                }
            }
            let mut r = i + 1;
            let mut right = None;
            while r < buf.len() {
                if !is_ws(buf[r]) {
                    right = Some(buf[r]);
                    break;
                }
                r += 1;
            }
            if left.map(is_operand).unwrap_or(false) && right.map(is_operand).unwrap_or(false) {
                start = i;
                continue;
            }
            break;
        }
        break;
    }
    let mut e = buf.len();
    while start < e && is_ws(buf[start]) {
        start += 1;
    }
    while e > start && is_ws(buf[e - 1]) {
        e -= 1;
    }
    &buf[start..e]
}

struct Parser<'a> {
    chars: &'a [char],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(chars: &'a [char]) -> Self {
        Parser { chars, pos: 0 }
    }

    fn skip_ws(&mut self) {
        while let Some(&c) = self.chars.get(self.pos) {
            if is_ws(c) {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_ws();
        self.chars.get(self.pos).copied()
    }

    fn parse_add(&mut self, depth: u32) -> Result<Decimal, CalcError> {
        let mut lhs = self.parse_mul(depth)?;
        loop {
            match self.peek() {
                Some('+') => {
                    self.pos += 1;
                    let rhs = self.parse_mul(depth)?;
                    lhs = lhs.add(rhs)?;
                }
                Some('-') => {
                    self.pos += 1;
                    let rhs = self.parse_mul(depth)?;
                    lhs = lhs.sub(rhs)?;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self, depth: u32) -> Result<Decimal, CalcError> {
        let mut lhs = self.parse_unary(depth)?;
        loop {
            match self.peek() {
                Some('*') => {
                    self.pos += 1;
                    let rhs = self.parse_unary(depth)?;
                    lhs = lhs.mul(rhs)?;
                }
                Some('/') => {
                    self.pos += 1;
                    let rhs = self.parse_unary(depth)?;
                    lhs = lhs.div(rhs)?;
                }
                Some('×') | Some('x') => {
                    self.pos += 1;
                    let rhs = self.parse_unary(depth)?;
                    lhs = lhs.mul(rhs)?;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self, depth: u32) -> Result<Decimal, CalcError> {
        match self.peek() {
            Some('+') => {
                self.pos += 1;
                self.parse_unary(depth)
            }
            Some('-') => {
                self.pos += 1;
                let v = self.parse_unary(depth)?;
                Ok(v.neg()?)
            }
            _ => self.parse_postfix(depth),
        }
    }

    /// 后缀百分号：优先级低于幂、高于乘除；只允许单个 `%`。
    fn parse_postfix(&mut self, depth: u32) -> Result<Decimal, CalcError> {
        let v = self.parse_power(depth)?;
        if self.peek() == Some('%') {
            self.pos += 1;
            return Ok(v.percent()?);
        }
        Ok(v)
    }

    fn parse_power(&mut self, depth: u32) -> Result<Decimal, CalcError> {
        let base = self.parse_primary(depth)?;
        self.skip_ws();
        let has_pow = match self.chars.get(self.pos).copied() {
            Some('^') => {
                self.pos += 1;
                true
            }
            Some('*') if self.chars.get(self.pos + 1).copied() == Some('*') => {
                self.pos += 2;
                true
            }
            _ => false,
        };
        if !has_pow {
            return Ok(base);
        }
        // 右结合，指数允许一元正负号；指数层级不含后缀百分号（幂优先级高于百分号）
        let exp = self.parse_exponent(depth)?;
        self.apply_pow(base, exp)
    }

    fn parse_exponent(&mut self, depth: u32) -> Result<Decimal, CalcError> {
        match self.peek() {
            Some('+') => {
                self.pos += 1;
                self.parse_exponent(depth)
            }
            Some('-') => {
                self.pos += 1;
                let v = self.parse_exponent(depth)?;
                Ok(v.neg()?)
            }
            _ => self.parse_power(depth),
        }
    }

    fn apply_pow(&self, base: Decimal, exp: Decimal) -> Result<Decimal, CalcError> {
        if exp.scale == 0 {
            // 整数指数：十进制精确运算
            return Ok(Decimal::pow_int(base, exp.v)?);
        }
        // 小数指数：双精度计算后按最终规则舍入
        let b = base.to_f64();
        let e = exp.to_f64();
        if b < 0.0 {
            return Err(CalcError::Domain);
        }
        if b == 0.0 && e < 0.0 {
            return Err(CalcError::Domain);
        }
        let r = b.powf(e);
        if !r.is_finite() {
            return Err(if r.is_nan() {
                CalcError::Domain
            } else {
                CalcError::Overflow
            });
        }
        Ok(Decimal::from_f64(r)?)
    }

    fn parse_primary(&mut self, depth: u32) -> Result<Decimal, CalcError> {
        let c = match self.peek() {
            Some(c) => c,
            None => return Err(CalcError::Incomplete),
        };
        match c {
            '0'..='9' | '.' => self.parse_number(),
            '(' => {
                if depth >= MAX_PAREN_DEPTH {
                    return Err(CalcError::TooDeep);
                }
                self.pos += 1;
                let v = self.parse_add(depth + 1)?;
                match self.peek() {
                    Some(')') => {
                        self.pos += 1;
                        Ok(v)
                    }
                    None => Err(CalcError::UnbalancedParen),
                    Some(_) => Err(CalcError::Syntax),
                }
            }
            ')' => Err(CalcError::Incomplete),
            c if is_expr_char(c) => Err(CalcError::Syntax),
            _ => Err(CalcError::UnknownChar),
        }
    }

    fn parse_number(&mut self) -> Result<Decimal, CalcError> {
        let mut v: i128 = 0;
        let mut frac: u32 = 0;
        let mut seen_digit = false;
        let mut seen_dot = false;
        let mut overflow = false;
        while let Some(&c) = self.chars.get(self.pos) {
            if c.is_ascii_digit() {
                seen_digit = true;
                if seen_dot {
                    // 超过 18 位的小数位直接忽略（< 1e-18，不影响 5 位小数结果）
                    if frac < RESULT_SCALE + 13 {
                        match v
                            .checked_mul(10)
                            .and_then(|x| x.checked_add((c as u8 - b'0') as i128))
                        {
                            Some(x) => v = x,
                            None => overflow = true,
                        }
                        frac += 1;
                    }
                } else {
                    match v
                        .checked_mul(10)
                        .and_then(|x| x.checked_add((c as u8 - b'0') as i128))
                    {
                        Some(x) => v = x,
                        None => overflow = true,
                    }
                }
                self.pos += 1;
            } else if c == '.' && !seen_dot {
                seen_dot = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        if !seen_digit {
            return Err(CalcError::Incomplete);
        }
        if overflow {
            return Err(CalcError::Overflow);
        }
        Ok(Decimal::from_parts(v, frac)?)
    }
}

/// 解析并求值一段表达式（字符切片，不含触发用的 `=`）。
pub fn evaluate(chars: &[char]) -> Result<FixedStr, CalcError> {
    if chars.len() > MAX_EXPR_LEN {
        return Err(CalcError::TooLong);
    }
    let mut p = Parser::new(chars);
    p.skip_ws();
    if p.pos >= chars.len() {
        return Err(CalcError::Empty);
    }
    let v = p.parse_add(0)?;
    p.skip_ws();
    if let Some(&c) = chars.get(p.pos) {
        return Err(match c {
            ')' => CalcError::UnbalancedParen,
            c if is_expr_char(c) => CalcError::Syntax,
            _ => CalcError::UnknownChar,
        });
    }
    let d = v.finalize()?;
    let _ = RESULT_SCALE;
    Ok(FixedStr::from_decimal(d))
}

/// 测试/辅助：从字符串求值。
pub fn evaluate_str(s: &str) -> Result<FixedStr, CalcError> {
    let v: Vec<char> = s.chars().collect();
    evaluate(&v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract(buf: &str) -> String {
        let chars: Vec<char> = buf.chars().collect();
        extract_expression(&chars).iter().collect()
    }

    fn calc_from_buffer(buf: &str) -> Result<String, CalcError> {
        let chars: Vec<char> = buf.chars().collect();
        let expr = extract_expression(&chars);
        if expr.is_empty() {
            return Err(CalcError::Empty);
        }
        evaluate(expr).map(|s| s.as_str().to_string())
    }

    fn ok(buf: &str) -> String {
        calc_from_buffer(buf).unwrap()
    }

    #[test]
    fn extraction_cases() {
        assert_eq!(extract("3*4"), "3*4");
        assert_eq!(extract("abc3*4"), "3*4");
        assert_eq!(extract("2*3*4"), "2*3*4");
        assert_eq!(extract("foo(1+2)"), "(1+2)");
        assert_eq!(extract("3 * 4 "), "3 * 4");
        assert_eq!(extract("box3*4"), "3*4");
        assert_eq!(extract("2x3"), "2x3");
        assert_eq!(extract("2x 3"), "2x 3");
        assert_eq!(extract("(2)x3"), "(2)x3");
        assert_eq!(extract("2x"), "");
        assert_eq!(extract("x3*4"), "3*4");
        assert_eq!(extract("   "), "");
        assert_eq!(extract(""), "");
    }

    #[test]
    fn required_ok_cases() {
        assert_eq!(ok("3*4"), "12");
        assert_eq!(ok("abc3*4"), "12");
        assert_eq!(ok("2*3*4"), "24");
        assert_eq!(ok("(2+3)*4"), "20");
        assert_eq!(ok("0.1+0.2"), "0.3");
        assert_eq!(ok("1/3"), "0.33333");
        assert_eq!(ok("2^3"), "8");
        assert_eq!(ok("2**3"), "8");
        assert_eq!(ok("2×3"), "6");
        assert_eq!(ok("2x3"), "6");
        assert_eq!(ok("50%"), "0.5");
        assert_eq!(ok("100*50%"), "50");
        assert_eq!(ok("3 * 4 "), "12");
        assert_eq!(ok("box3*4"), "12");
        assert_eq!(ok("-5"), "-5");
        assert_eq!(ok("2*-3"), "-6");
        assert_eq!(ok("2^0.5"), "1.41421");
        assert_eq!(ok("2^-1"), "0.5");
    }

    #[test]
    fn precedence_and_associativity() {
        assert_eq!(ok("1+2*3"), "7");
        assert_eq!(ok("(1+2)*3"), "9");
        assert_eq!(ok("2^3^2"), "512");
        assert_eq!(ok("2*3^2"), "18");
        assert_eq!(ok("-2^2"), "-4");
        assert_eq!(ok("(-2)^2"), "4");
        assert_eq!(ok("2^3%"), "0.08");
        assert_eq!(ok("50%+1"), "1.5");
        assert_eq!(ok("200/50%"), "400");
        assert_eq!(ok("(2+3)%"), "0.05");
        assert_eq!(ok("2--3"), "5");
        assert_eq!(ok("--5"), "5");
        assert_eq!(ok("2^-3"), "0.125");
        assert_eq!(ok("4^0.5"), "2");
        assert_eq!(ok("9**0.5"), "3");
        assert_eq!(ok("0.000005"), "0.00001");
        assert_eq!(ok("-0.000005"), "-0.00001");
        assert_eq!(ok("12.00000"), "12");
        assert_eq!(ok("-0"), "0");
    }

    #[test]
    fn required_invalid_cases() {
        assert_eq!(calc_from_buffer("abc"), Err(CalcError::Empty));
        assert_eq!(calc_from_buffer("="), Err(CalcError::Empty));
        assert_eq!(calc_from_buffer("1/0"), Err(CalcError::DivByZero));
        assert_eq!(calc_from_buffer("3+"), Err(CalcError::Incomplete));
        assert_eq!(calc_from_buffer("(-1)^0.5"), Err(CalcError::Domain));
        assert_eq!(calc_from_buffer("(2+3"), Err(CalcError::UnbalancedParen));
        assert_eq!(calc_from_buffer("2+3)"), Err(CalcError::UnbalancedParen));
        assert!(calc_from_buffer("9999999999^99").is_err());
        // 不卡死、立即返回
        let t = std::time::Instant::now();
        let _ = calc_from_buffer("9999999999^99");
        assert!(t.elapsed().as_millis() < 100);
    }

    #[test]
    fn syntax_errors() {
        for case in [
            "()",
            "2(3+4)",
            "2(3)",
            "(2+3)(1)",
            "3**",
            "2*",
            "2/",
            "2^^3",
            "2*/3",
            "50%%",
            "%50",
            "50%3",
            "1..2",
            "1.2.3",
            "2^",
            "x3",
            "2x",
            "1e5",
            "2(3+4",
            "(2+3))",
            ".",
        ] {
            let r = evaluate_str(case);
            assert!(r.is_err(), "case `{case}` should fail, got {r:?}");
        }
    }

    #[test]
    fn zero_powers_and_domain() {
        assert!(evaluate_str("0^-1").is_err());
        assert!(evaluate_str("0^-0.5").is_err());
        assert_eq!(evaluate_str("0^0").unwrap().as_str(), "1");
        assert_eq!(evaluate_str("0^2").unwrap().as_str(), "0");
        assert!(evaluate_str("(-8)^0.5").is_err());
        assert!(evaluate_str("(-8)^(1/3)").is_err());
    }

    #[test]
    fn negative_exponent_underflow() {
        assert_eq!(evaluate_str("2^-9999999").unwrap().as_str(), "0");
        assert_eq!(evaluate_str("2^-1000").unwrap().as_str(), "0");
        assert_eq!(evaluate_str("0.5^99999999").unwrap().as_str(), "0");
        assert_eq!(evaluate_str("2^-1").unwrap().as_str(), "0.5");
        assert!(evaluate_str("0^-1").is_err());
        assert!(evaluate_str("0^-9999999").is_err());
    }

    #[test]
    fn length_and_depth_limits() {
        let long: String = std::iter::repeat('1').take(129).collect();
        assert_eq!(evaluate_str(&long), Err(CalcError::TooLong));
        let max_ok: String = std::iter::repeat('1').take(128).collect();
        // 128 个 1：数值远超 1e15 或溢出，但不应因为长度报错
        let r = evaluate_str(&max_ok);
        assert_ne!(r, Err(CalcError::TooLong));

        let d32 = format!("{}1{}", "(".repeat(32), ")".repeat(32));
        assert_eq!(evaluate_str(&d32).unwrap().as_str(), "1");
        let d33 = format!("{}1{}", "(".repeat(33), ")".repeat(33));
        assert_eq!(evaluate_str(&d33), Err(CalcError::TooDeep));
    }

    #[test]
    fn overflow_and_limit() {
        assert_eq!(evaluate_str("9999999999^99"), Err(CalcError::Overflow));
        assert_eq!(evaluate_str("1000000000000001"), Err(CalcError::Overflow));
        assert_eq!(evaluate_str("1000000000000000").unwrap().as_str(), "1000000000000000");
        assert_eq!(evaluate_str("2^1000"), Err(CalcError::Overflow));
        assert_eq!(evaluate_str("10^15").unwrap().as_str(), "1000000000000000");
    }

    #[test]
    fn error_messages_are_chinese() {
        assert_eq!(CalcError::DivByZero.message(), "除数不能为 0");
        assert_eq!(CalcError::Incomplete.message(), "表达式不完整");
        assert_eq!(CalcError::UnbalancedParen.message(), "括号不匹配");
        assert_eq!(CalcError::Overflow.message(), "结果超出范围");
    }
}
