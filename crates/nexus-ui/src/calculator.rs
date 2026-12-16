//! Arithmetic for the omnibox: `2+2*10` should answer, not search.
//!
//! Recursive-descent over `+ - * / % ^`, parentheses, unary minus and decimal
//! numbers. No variables, no functions, no `eval`.

/// Why an expression could not be evaluated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalcError {
    /// Character that is not part of an arithmetic expression.
    Unexpected(char),
    /// The expression ended in the middle of a value.
    Incomplete,
    /// Division or modulo by zero.
    DivideByZero,
    /// The result is not a finite number (overflow, `0^-1`, ...).
    NotFinite,
}

impl std::fmt::Display for CalcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unexpected(c) => write!(f, "unexpected character {c:?}"),
            Self::Incomplete => f.write_str("incomplete expression"),
            Self::DivideByZero => f.write_str("division by zero"),
            Self::NotFinite => f.write_str("result is not a finite number"),
        }
    }
}

/// Evaluates an arithmetic expression.
pub fn evaluate(expression: &str) -> Result<f64, CalcError> {
    let mut parser = Parser {
        chars: expression.chars().filter(|c| !c.is_whitespace()).collect(),
        at: 0,
    };
    let value = parser.sum()?;
    if parser.peek().is_some() {
        return Err(CalcError::Unexpected(parser.peek().unwrap_or('?')));
    }
    if !value.is_finite() {
        return Err(CalcError::NotFinite);
    }
    Ok(value)
}

/// Formats a result the way a calculator would: no trailing zeros, no `-0`.
#[must_use]
pub fn format_result(value: f64) -> String {
    if !value.is_finite() {
        return "NaN".to_owned();
    }
    let rounded = value.round();
    if (value - rounded).abs() < 1e-9 && rounded.abs() < 1e15 {
        let rounded = if rounded == 0.0 { 0.0 } else { rounded };
        return format!("{rounded:.0}");
    }
    let text = format!("{value:.10}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

struct Parser {
    chars: Vec<char>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn take(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += 1;
        Some(c)
    }

    fn sum(&mut self) -> Result<f64, CalcError> {
        let mut value = self.product()?;
        loop {
            match self.peek() {
                Some('+') => {
                    self.take();
                    value += self.product()?;
                }
                Some('-') => {
                    self.take();
                    value -= self.product()?;
                }
                _ => return Ok(value),
            }
        }
    }

    fn product(&mut self) -> Result<f64, CalcError> {
        let mut value = self.power()?;
        loop {
            match self.peek() {
                Some('*') => {
                    self.take();
                    value *= self.power()?;
                }
                Some('/') => {
                    self.take();
                    let rhs = self.power()?;
                    if rhs == 0.0 {
                        return Err(CalcError::DivideByZero);
                    }
                    value /= rhs;
                }
                Some('%') => {
                    self.take();
                    let rhs = self.power()?;
                    if rhs == 0.0 {
                        return Err(CalcError::DivideByZero);
                    }
                    value %= rhs;
                }
                _ => return Ok(value),
            }
        }
    }

    fn power(&mut self) -> Result<f64, CalcError> {
        let base = self.unary()?;
        if self.peek() == Some('^') {
            self.take();
            let exponent = self.power()?;
            return Ok(base.powf(exponent));
        }
        Ok(base)
    }

    fn unary(&mut self) -> Result<f64, CalcError> {
        match self.peek() {
            Some('-') => {
                self.take();
                Ok(-self.unary()?)
            }
            Some('+') => {
                self.take();
                self.unary()
            }
            _ => self.atom(),
        }
    }

    fn atom(&mut self) -> Result<f64, CalcError> {
        match self.peek() {
            Some('(') => {
                self.take();
                let value = self.sum()?;
                if self.take() != Some(')') {
                    return Err(CalcError::Incomplete);
                }
                Ok(value)
            }
            Some(c) if c.is_ascii_digit() || c == '.' => self.number(),
            Some(c) => Err(CalcError::Unexpected(c)),
            None => Err(CalcError::Incomplete),
        }
    }

    fn number(&mut self) -> Result<f64, CalcError> {
        let start = self.at;
        let mut seen_dot = false;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                self.take();
            } else if c == '.' && !seen_dot {
                seen_dot = true;
                self.take();
            } else {
                break;
            }
        }
        let text: String = self.chars[start..self.at].iter().collect();
        text.parse::<f64>().map_err(|_| CalcError::Incomplete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_and_parentheses() {
        assert_eq!(evaluate("2+2*10"), Ok(22.0));
        assert_eq!(evaluate("(2+2)*10"), Ok(40.0));
        assert_eq!(evaluate("10-4-3"), Ok(3.0));
        assert_eq!(evaluate("2^3^2"), Ok(512.0));
        assert_eq!(evaluate("-3 + 5"), Ok(2.0));
        assert_eq!(evaluate("7 % 4"), Ok(3.0));
    }

    #[test]
    fn decimals_and_formatting() {
        assert_eq!(evaluate("1.5 * 2"), Ok(3.0));
        assert_eq!(format_result(3.0), "3");
        assert_eq!(format_result(0.5), "0.5");
        assert_eq!(format_result(-0.0), "0");
        assert_eq!(format_result(22.0), "22");
    }

    #[test]
    fn errors_are_reported_not_guessed() {
        assert_eq!(evaluate("1/0"), Err(CalcError::DivideByZero));
        assert_eq!(evaluate("2 +"), Err(CalcError::Incomplete));
        assert_eq!(evaluate("2 & 3"), Err(CalcError::Unexpected('&')));
        assert_eq!(evaluate("(2+3"), Err(CalcError::Incomplete));
    }
}
