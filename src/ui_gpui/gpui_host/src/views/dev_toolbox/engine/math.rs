//! A bounded expression parser. Only the operators and named functions below
//! can be evaluated. Positions always refer to bytes of the original input.
use super::ToolError;
use std::f64::consts::{E, FRAC_PI_2, PI};

const MAX_LEN: usize = 8192;
const MAX_DEPTH: usize = 64;
const LIMIT: &str = "表达式过长或嵌套过深";
const INVALID: &str = "无效的数学表达式";
const UNKNOWN: &str = "未知的函数或常量";
const ARGS: &str = "函数参数有误";
const ZERO: &str = "不能除以零";
const RANGE: &str = "结果超出范围或无定义";
const CLOSE: &str = "缺少右括号";

pub(super) fn calculate(input: &str) -> Result<String, ToolError> {
    if input.len() > MAX_LEN {
        return Err(ToolError::at(input, MAX_LEN, LIMIT));
    }
    let mut parser = Parser { input, pos: 0 };
    if parser.peek().is_none() {
        return Err(ToolError::at(input, 0, "请输入数学表达式"));
    }
    let value = parser.expr(0, 0)?;
    if parser.peek().is_some() {
        return Err(parser.error(INVALID));
    }
    Ok(value.display())
}

// Keep ordinary integer and decimal arithmetic exact. Transcendental
// functions and computations that outgrow i128 use checked finite f64 results.
#[derive(Clone, Copy)]
enum Value {
    Ratio(i128, i128),
    Real(f64),
}

impl Value {
    fn ratio(mut n: i128, mut d: i128) -> Option<Self> {
        if d == 0 {
            return None;
        }
        if d < 0 {
            n = n.checked_neg()?;
            d = d.checked_neg()?;
        }
        let (mut a, mut b) = (n.unsigned_abs(), d as u128);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Some(Self::Ratio(n / a as i128, d / a as i128))
    }

    fn decimal(text: &str) -> Option<Self> {
        let (digits, exp) = match text.split_once(['e', 'E']) {
            Some((s, exp)) => (s, exp.parse::<i32>().ok()?),
            None => (text, 0),
        };
        let places = digits.split_once('.').map_or(0, |(_, s)| s.len() as i32);
        let n = digits.replace('.', "").parse::<i128>().ok()?;
        let shift = exp.checked_sub(places)?;
        let factor = 10i128.checked_pow(shift.unsigned_abs())?;
        if shift >= 0 {
            Some(Self::Ratio(n.checked_mul(factor)?, 1))
        } else {
            Self::ratio(n, factor)
        }
    }

    fn real(self) -> f64 {
        match self {
            Self::Ratio(n, d) => n as f64 / d as f64,
            Self::Real(x) => x,
        }
    }

    fn exact(self, op: char, other: Self) -> Option<Self> {
        let (Self::Ratio(a, b), Self::Ratio(c, d)) = (self, other) else {
            return None;
        };
        match op {
            '+' => Self::ratio(
                a.checked_mul(d)?.checked_add(c.checked_mul(b)?)?,
                b.checked_mul(d)?,
            ),
            '-' => Self::ratio(
                a.checked_mul(d)?.checked_sub(c.checked_mul(b)?)?,
                b.checked_mul(d)?,
            ),
            '*' => Self::ratio(a.checked_mul(c)?, b.checked_mul(d)?),
            '/' => Self::ratio(a.checked_mul(d)?, b.checked_mul(c)?),
            '%' => Self::ratio(
                a.checked_mul(d)?.checked_rem(c.checked_mul(b)?)?,
                b.checked_mul(d)?,
            ),
            '^' if d == 1 => {
                let power = u32::try_from(c.unsigned_abs()).ok()?;
                let (n, den) = if c < 0 { (b, a) } else { (a, b) };
                Self::ratio(n.checked_pow(power)?, den.checked_pow(power)?)
            }
            _ => None,
        }
    }

    fn display(self) -> String {
        if let Self::Ratio(n, d) = self {
            if d == 1 {
                return n.to_string();
            }
            // Preserve terminating decimals without rounding large integers.
            let mut scale = 1i128;
            for places in 1..=18 {
                scale *= 10;
                if scale % d == 0 {
                    if let Some(raw) = n.unsigned_abs().checked_mul((scale / d) as u128) {
                        let digits = format!("{raw:0width$}", width = places + 1);
                        let (left, right) = digits.split_at(digits.len() - places);
                        return format!("{}{left}.{right}", if n < 0 { "-" } else { "" });
                    }
                    break;
                }
            }
        }
        let x = self.real();
        if x == 0.0 {
            return "0".into();
        }
        // Suppress binary rounding noise, retaining 15 significant digits.
        let rounded = format!("{x:.14e}")
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .unwrap_or(x);
        if (1e-9..1e15).contains(&rounded.abs()) {
            rounded.to_string()
        } else {
            format!("{rounded:e}")
        }
    }
}

struct Parser<'a> {
    input: &'a str,
    pos: usize,
}

impl Parser<'_> {
    fn error(&self, msg: &str) -> ToolError {
        ToolError::at(self.input, self.pos, msg)
    }

    fn peek(&mut self) -> Option<char> {
        let rest = self.input[self.pos..].trim_start();
        self.pos = self.input.len() - rest.len();
        rest.chars().next()
    }

    fn finite(&self, at: usize, x: f64) -> Result<Value, ToolError> {
        if x.is_finite() {
            Ok(Value::Real(x))
        } else {
            Err(ToolError::at(self.input, at, RANGE))
        }
    }

    fn expr(&mut self, min_bp: u8, depth: usize) -> Result<Value, ToolError> {
        if depth >= MAX_DEPTH {
            return Err(self.error(LIMIT));
        }
        let head = self.peek().ok_or_else(|| self.error(INVALID))?;
        let mut lhs = match head {
            '+' | '-' | '−' => {
                let at = self.pos;
                self.pos += head.len_utf8();
                // An exponent binds more tightly than a leading sign.
                let value = self.expr(5, depth + 1)?;
                if head == '+' {
                    value
                } else {
                    self.binary(at, Value::Ratio(0, 1), '-', value)?
                }
            }
            '(' => {
                self.pos += 1;
                let value = self.expr(0, depth + 1)?;
                if self.peek() != Some(')') {
                    return Err(self.error(CLOSE));
                }
                self.pos += 1;
                value
            }
            '0'..='9' | '.' => self.number()?,
            'a'..='z' | 'A'..='Z' | 'π' | 'Π' => self.named(depth)?,
            _ => return Err(self.error(INVALID)),
        };
        // Left-associative chains run in this loop. Only powers are right-associative.
        while let Some(raw) = self.peek() {
            let op = match raw {
                '×' => '*',
                '÷' => '/',
                '−' => '-',
                x => x,
            };
            let (left, right) = match op {
                '+' | '-' => (1, 2),
                '*' | '/' | '%' => (3, 4),
                '^' => (5, 5),
                _ => break,
            };
            if left < min_bp {
                break;
            }
            let at = self.pos;
            self.pos += raw.len_utf8();
            let rhs = self.expr(right, depth + 1)?;
            lhs = self.binary(at, lhs, op, rhs)?;
        }
        Ok(lhs)
    }

    fn digits(&mut self) -> usize {
        let start = self.pos;
        while self
            .input
            .as_bytes()
            .get(self.pos)
            .is_some_and(u8::is_ascii_digit)
        {
            self.pos += 1;
        }
        self.pos - start
    }

    fn number(&mut self) -> Result<Value, ToolError> {
        let at = self.pos;
        let mut count = self.digits();
        if self.input[self.pos..].starts_with('.') {
            self.pos += 1;
            count += self.digits();
        }
        if count == 0 {
            return Err(ToolError::at(self.input, at, INVALID));
        }
        let mantissa = &self.input[at..self.pos];
        if self.input[self.pos..].starts_with(['e', 'E']) {
            self.pos += 1;
            if let Some(sign @ ('+' | '-' | '−')) = self.input[self.pos..].chars().next() {
                self.pos += sign.len_utf8();
            }
            if self.digits() == 0 {
                return Err(self.error(INVALID));
            }
        }
        let token = self.input[at..self.pos].replace('−', "-");
        if let Some(value) = Value::decimal(&token) {
            return Ok(value);
        }
        let x = token
            .parse::<f64>()
            .map_err(|_| ToolError::at(self.input, at, INVALID))?;
        if x == 0.0 && mantissa.bytes().any(|b| matches!(b, b'1'..=b'9')) {
            return Err(ToolError::at(self.input, at, RANGE));
        }
        self.finite(at, x)
    }

    fn binary(&self, at: usize, lhs: Value, op: char, rhs: Value) -> Result<Value, ToolError> {
        let (x, y) = (lhs.real(), rhs.real());
        if (matches!(op, '/' | '%') && y == 0.0) || (op == '^' && x == 0.0 && y < 0.0) {
            return Err(ToolError::at(self.input, at, ZERO));
        }
        if op == '^' && x == 0.0 && y == 0.0 {
            return Err(ToolError::at(self.input, at, RANGE));
        }
        if let Some(value) = lhs.exact(op, rhs) {
            return Ok(value);
        }
        let value = match op {
            '+' => x + y,
            '-' => x - y,
            '*' => x * y,
            '/' => x / y,
            '%' => x % y,
            '^' => x.powf(y),
            _ => return Err(ToolError::at(self.input, at, INVALID)),
        };
        if value == 0.0 && x != 0.0 && y != 0.0 && matches!(op, '*' | '/' | '^') {
            return Err(ToolError::at(self.input, at, RANGE));
        }
        self.finite(at, value)
    }

    fn named(&mut self, depth: usize) -> Result<Value, ToolError> {
        let at = self.pos;
        for ch in self.input[at..].chars() {
            if !ch.is_ascii_alphanumeric() && !matches!(ch, 'π' | 'Π' | '_') {
                break;
            }
            self.pos += ch.len_utf8();
        }
        let name = self.input[at..self.pos].to_ascii_lowercase();
        let name = name.as_str();
        match name {
            "pi" | "π" | "Π" => return Ok(Value::Real(PI)),
            "e" => return Ok(Value::Real(E)),
            "sqrt" | "abs" | "sin" | "cos" | "tan" | "radians" | "rad" | "degrees" | "deg"
            | "ln" | "log10" | "round" | "floor" | "ceil" | "min" | "max" | "pow" => {}
            _ => return Err(ToolError::at(self.input, at, UNKNOWN)),
        }
        if self.peek() != Some('(') {
            return Err(self.error(ARGS));
        }
        self.pos += 1;
        let mut args = Vec::new();
        loop {
            match self.peek() {
                Some(',' | ')') => return Err(self.error(ARGS)),
                None => return Err(self.error(CLOSE)),
                _ => {}
            }
            args.push(self.expr(0, depth + 1)?);
            match self.peek() {
                Some(')') => {
                    self.pos += 1;
                    break;
                }
                Some(',') => self.pos += 1,
                None => return Err(self.error(CLOSE)),
                _ => return Err(self.error(ARGS)),
            }
        }
        self.call(at, name, &args)
    }

    fn call(&self, at: usize, name: &str, args: &[Value]) -> Result<Value, ToolError> {
        if matches!(name, "min" | "max") {
            return Ok(args[1..].iter().copied().fold(args[0], |a, b| {
                let diff = a
                    .exact('-', b)
                    .map_or_else(|| a.real() - b.real(), Value::real);
                if (name == "min" && diff > 0.0) || (name == "max" && diff < 0.0) {
                    b
                } else {
                    a
                }
            }));
        }
        if let ("pow", [a, b]) = (name, args) {
            return self.binary(at, *a, '^', *b);
        }
        let [arg] = args else {
            return Err(ToolError::at(self.input, at, ARGS));
        };
        let x = arg.real();
        if name == "abs" {
            return if x < 0.0 {
                self.binary(at, Value::Ratio(0, 1), '-', *arg)
            } else {
                Ok(*arg)
            };
        }
        if let Value::Ratio(n, d) = *arg {
            let rounded = match name {
                "floor" => Some(n.div_euclid(d)),
                "ceil" => Some(n.div_euclid(d) + i128::from(n % d != 0)),
                "round" => {
                    let away = (n % d).abs() >= d / 2 + d % 2;
                    Some(n / d + if away { n.signum() } else { 0 })
                }
                _ => None,
            };
            if let Some(integer) = rounded {
                return Ok(Value::Ratio(integer, 1));
            }
        }
        // Known quadrants avoid residuals such as sin(pi) ≈ 1.22e-16
        // without rounding legitimate tiny angles down to zero.
        let q = x / FRAC_PI_2;
        let quadrant = q.abs() < 1e12 && q.fract() == 0.0 && q * FRAC_PI_2 == x;
        let odd = quadrant && (q as i64) % 2 != 0;
        let value = match name {
            "sqrt" => x.sqrt(),
            "sin" if quadrant && !odd => 0.0,
            "sin" => x.sin(),
            "cos" if odd => 0.0,
            "cos" => x.cos(),
            "tan" if odd => return Err(ToolError::at(self.input, at, RANGE)),
            "tan" if quadrant => 0.0,
            "tan" => x.tan(),
            "radians" | "rad" => x.to_radians(),
            "degrees" | "deg" => x.to_degrees(),
            "ln" => x.ln(),
            "log10" => x.log10(),
            "round" => x.round(),
            "floor" => x.floor(),
            "ceil" => x.ceil(),
            _ => return Err(ToolError::at(self.input, at, ARGS)),
        };
        self.finite(at, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn examples(cases: &[(&str, &str)]) {
        for &(input, expected) in cases {
            assert_eq!(calculate(input).unwrap(), expected, "{input}");
        }
    }

    #[test]
    fn precedence_signs_and_scientific_notation() {
        examples(&[
            ("123*2", "246"),
            ("1 + 2 * 3", "7"),
            ("(1 + 2) × 6 ÷ 2 − 5", "4"),
            ("8/4/2", "1"),
            ("10%4*3", "6"),
            ("-7%4", "-3"),
            ("2^3^2", "512"),
            ("-2^2", "-4"),
            ("(-2)^2", "4"),
            ("2^-2", "0.25"),
            ("2^-2^2", "0.0625"),
            ("--.5 + +1.", "1.5"),
            ("1e−3+2.5E+2", "250.001"),
        ]);
    }

    #[test]
    fn fractions_large_integers_and_float_display() {
        examples(&[
            ("0.1+0.2", "0.3"),
            ("0.1+0.2-0.3", "0"),
            ("1/3*3", "1"),
            ("0.3%0.1", "0"),
            ("(0.01)^3", "0.000001"),
            ("1/3", "0.333333333333333"),
            ("9007199254740993+2", "9007199254740995"),
            ("floor(9007199254740993.5)", "9007199254740993"),
            ("2^100", "1267650600228229401496703205376"),
            ("sqrt(2)^2", "2"),
            ("1e-100", "1e-100"),
            ("-0", "0"),
        ]);
    }

    #[test]
    fn functions_and_angles() {
        examples(&[
            ("sqrt(9)+abs(-5)", "8"),
            ("round(-2.5)", "-3"),
            ("floor(-1.2)+ceil(1.2)", "0"),
            ("ln(e)+log10(100)", "3"),
            ("min(5, 3, pow(2, 3), -1)", "-1"),
            ("max(2, abs(-10))", "10"),
            ("sin(π / 2)", "1"),
            ("sin(pi)", "0"),
            ("cos(PI/2)", "0"),
            ("sin(radians(30))", "0.5"),
            ("tan(rad(45))", "1"),
            ("degrees(pi)", "180"),
            ("deg(π/2)", "90"),
            ("sin(1e-20)", "1e-20"),
        ]);
    }

    #[test]
    fn rejects_invalid_or_undefined_inputs_and_locates_unicode() {
        for (input, expected) in [
            ("   ", "请输入数学表达式"),
            ("1e-", INVALID),
            ("3.1.4", INVALID),
            ("2 3", INVALID),
            ("1;2", INVALID),
            ("foo(1)", UNKNOWN),
            ("pow(1)", ARGS),
            ("sin()", ARGS),
            ("min(1,)", ARGS),
            ("sqrt(1,2)", ARGS),
            ("(4+5", CLOSE),
            ("max(1,2", CLOSE),
            ("1/0", ZERO),
            ("5%0", ZERO),
            ("0^-1", ZERO),
            ("0^0", RANGE),
            ("sqrt(-1)", RANGE),
            ("ln(0)", RANGE),
            ("tan(pi/2)", RANGE),
            ("1e400", RANGE),
            ("1e-999", RANGE),
            ("2^1024", RANGE),
            ("1e-200*1e-200", RANGE),
        ] {
            assert_eq!(calculate(input).unwrap_err().message, expected, "{input}");
        }
        let input = "1 +\n π ÷ (3-3)";
        let error = calculate(input).unwrap_err();
        assert_eq!((error.line, error.column), (2, 4));
        assert_eq!(&input[error.range], "÷");
    }

    #[test]
    fn bounded_recursion_and_long_left_associative_chains() {
        for input in [
            "1".repeat(MAX_LEN + 1),
            "(".repeat(MAX_DEPTH),
            "-".repeat(100),
            "2^".repeat(100),
            "abs(".repeat(100),
        ] {
            assert_eq!(calculate(&input).unwrap_err().message, LIMIT);
        }
        assert_eq!(
            calculate(&format!("{}1", "1+".repeat(1000))).unwrap(),
            "1001"
        );
    }
}
