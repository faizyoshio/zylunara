//! Calculator engine: expression evaluation, localized number formatting,
//! and the key-press state machine a calculator UI drives.
//!
//! Everything here is pure and platform-independent: the UI layer feeds
//! key presses (or raw keyboard characters) in and renders
//! [`Calculator::display`] plus [`Calculator::error`] back out.
//!
//! Grammar (recursive descent over a token stream):
//!
//! ```text
//! expr    := term (('+' | '-') term)*
//! term    := factor (('*' | '/' | <implicit>) factor)*
//! factor  := ('-' | '+') factor | postfix
//! postfix := primary ('%')*
//! primary := number | '(' expr ')'
//! ```
//!
//! Decisions worth knowing:
//!
//! - Operators accept ASCII (`+ - * /`) and the pretty forms (`× ÷ −`).
//!   The state machine displays `×`/`÷` but keeps `-` ASCII so a copied
//!   expression stays plain-text friendly.
//! - Numbers accept a decimal comma *or* dot (`1,5` == `1.5`), a leading
//!   separator (`,5`), a trailing separator (`5,`), grouped thousands in
//!   either convention (`1.234,56` and `1,234.56` both read as 1234.56),
//!   and exponent notation (`1,5e3`), so anything [`format_number`]
//!   prints can be fed back into [`evaluate`].
//! - Percent is a plain postfix divide-by-100, with **no** pocket-
//!   calculator "relative to the left operand" magic: `50%` is `0.5`
//!   and `200+10%` is `200.1`, not `220`. Predictable beats clever.
//! - Implicit multiplication works between a value and a following
//!   number or `(`: `2(3+1)`, `(1+2)(3+4)`, `2 3`.
//! - No `NaN`/infinity ever leaks out as `Ok`: division by zero, overflow
//!   and non-finite literals are errors. Nesting depth and expression
//!   length are capped so hostile input cannot overflow the stack.

use crate::i18n::Locale;
use std::fmt;

/// Maximum number of history entries kept; older ones are dropped.
pub const MAX_HISTORY: usize = 50;

/// Maximum characters the state machine lets the user type into one
/// expression. Results are far shorter than this.
pub const MAX_DISPLAY_CHARS: usize = 128;

/// Longest expression [`evaluate`] will tokenize.
const MAX_EXPRESSION_CHARS: usize = 4096;

/// Deepest parenthesis / unary-sign nesting [`evaluate`] will recurse into.
const MAX_DEPTH: usize = 64;

/// Significant decimal digits [`format_number`] keeps. Twelve hides binary
/// floating-point noise (`0.1 + 0.2` shows as `0,3`, not
/// `0,30000000000000004`) while staying exact for everyday arithmetic.
const DISPLAY_SIGNIFICANT_DIGITS: usize = 12;

/// Why an expression could not be evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalcError {
    /// Nothing (or only whitespace) to evaluate.
    Empty,
    /// A character that cannot appear in an expression, or a malformed
    /// number separator such as the second dot in `1.2.3`.
    UnexpectedChar(char),
    /// The expression stops mid-thought, e.g. `1+` or `-`.
    UnexpectedEnd,
    /// A divisor evaluated to zero (including `0/0`).
    DivisionByZero,
    /// The result overflowed to infinity, or a literal / intermediate
    /// value was not finite. `NaN` is reported here too, never as `Ok`.
    NonFinite,
    /// Parentheses do not balance: `(1+2` or a stray `)`.
    MismatchedParen,
    /// Expression longer than the supported maximum, or nested deeper
    /// than the recursion guard allows.
    TooComplex,
}

impl CalcError {
    /// Human-readable message for the UI, in the requested locale.
    pub fn message(self, locale: Locale) -> String {
        match (locale, self) {
            (Locale::Id, CalcError::Empty) => "Ekspresi kosong".to_string(),
            (Locale::En, CalcError::Empty) => "Empty expression".to_string(),
            (Locale::Id, CalcError::UnexpectedChar(c)) => {
                format!("Karakter tidak terduga: '{c}'")
            }
            (Locale::En, CalcError::UnexpectedChar(c)) => {
                format!("Unexpected character: '{c}'")
            }
            (Locale::Id, CalcError::UnexpectedEnd) => "Ekspresi belum selesai".to_string(),
            (Locale::En, CalcError::UnexpectedEnd) => "Incomplete expression".to_string(),
            (Locale::Id, CalcError::DivisionByZero) => "Tidak bisa membagi dengan nol".to_string(),
            (Locale::En, CalcError::DivisionByZero) => "Cannot divide by zero".to_string(),
            (Locale::Id, CalcError::NonFinite) => "Hasil terlalu besar".to_string(),
            (Locale::En, CalcError::NonFinite) => "Result is too large".to_string(),
            (Locale::Id, CalcError::MismatchedParen) => "Tanda kurung tidak seimbang".to_string(),
            (Locale::En, CalcError::MismatchedParen) => "Mismatched parentheses".to_string(),
            (Locale::Id, CalcError::TooComplex) => "Ekspresi terlalu rumit".to_string(),
            (Locale::En, CalcError::TooComplex) => "Expression is too complex".to_string(),
        }
    }
}

impl fmt::Display for CalcError {
    /// English, for logs and `?`-style propagation. UI code should prefer
    /// [`CalcError::message`] with the user's locale.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message(Locale::En))
    }
}

impl std::error::Error for CalcError {}

fn check_finite(value: f64) -> Result<f64, CalcError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(CalcError::NonFinite)
    }
}

// ---------------------------------------------------------------------------
// Tokenizer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token {
    Number(f64),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    LParen,
    RParen,
}

impl Token {
    fn as_char(self) -> char {
        match self {
            Token::Number(_) => '0',
            Token::Plus => '+',
            Token::Minus => '-',
            Token::Star => '×',
            Token::Slash => '÷',
            Token::Percent => '%',
            Token::LParen => '(',
            Token::RParen => ')',
        }
    }
}

fn is_decimal_sep(c: char) -> bool {
    c == '.' || c == ','
}

/// Turn a run of digits/separators (plus optional exponent text) into a
/// value, accepting both Indonesian (`1.234,56`) and English (`1,234.56`)
/// conventions. See the module docs for the exact rules.
fn parse_number(run: &[char], exponent: &[char]) -> Result<f64, CalcError> {
    let dots = run.iter().filter(|&&c| c == '.').count();
    let commas = run.iter().filter(|&&c| c == ',').count();

    let normalized: String = if dots > 0 && commas > 0 {
        // Both kinds present: the last separator is the decimal one, the
        // other kind is thousands grouping and is stripped. The decimal
        // separator itself must appear exactly once.
        let decimal = match run.iter().rev().find(|&&c| is_decimal_sep(c)) {
            Some(&c) => c,
            None => return Err(CalcError::Empty),
        };
        let decimal_count = if decimal == '.' { dots } else { commas };
        if decimal_count != 1 {
            return Err(CalcError::UnexpectedChar(decimal));
        }
        run.iter()
            .filter(|&&c| c.is_ascii_digit() || c == decimal)
            .map(|&c| if c == decimal { '.' } else { c })
            .collect()
    } else if dots + commas <= 1 {
        // Zero or one separator: it is the decimal separator, if any.
        run.iter()
            .map(|&c| if is_decimal_sep(c) { '.' } else { c })
            .collect()
    } else {
        // One kind of separator, repeated: only valid as thousands
        // grouping (`1.234.567` / `1,234,567`), otherwise it is a typo
        // like `1.2.3`.
        let sep = if dots > 0 { '.' } else { ',' };
        let text: String = run.iter().collect();
        let mut groups = text.split(sep);
        let first_ok = match groups.next() {
            Some(first) => {
                !first.is_empty() && first.len() <= 3 && first.chars().all(|c| c.is_ascii_digit())
            }
            None => false,
        };
        let rest_ok = groups.all(|g| g.len() == 3 && g.chars().all(|c| c.is_ascii_digit()));
        if !first_ok || !rest_ok {
            return Err(CalcError::UnexpectedChar(sep));
        }
        run.iter().filter(|c| c.is_ascii_digit()).collect()
    };

    let mut text = normalized;
    text.extend(exponent.iter());
    match text.parse::<f64>() {
        Ok(value) => check_finite(value),
        Err(_) => Err(CalcError::UnexpectedChar(
            run.first().copied().unwrap_or('0'),
        )),
    }
}

fn tokenize(expr: &str) -> Result<Vec<Token>, CalcError> {
    let chars: Vec<char> = expr.chars().collect();
    if chars.len() > MAX_EXPRESSION_CHARS {
        return Err(CalcError::TooComplex);
    }
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            c if c.is_whitespace() => i += 1,
            '+' => {
                tokens.push(Token::Plus);
                i += 1;
            }
            '-' | '−' => {
                tokens.push(Token::Minus);
                i += 1;
            }
            '*' | '×' => {
                tokens.push(Token::Star);
                i += 1;
            }
            '/' | '÷' => {
                tokens.push(Token::Slash);
                i += 1;
            }
            '%' => {
                tokens.push(Token::Percent);
                i += 1;
            }
            '(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            ')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            c if c.is_ascii_digit()
                || (is_decimal_sep(c) && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit())) =>
            {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || is_decimal_sep(chars[i])) {
                    i += 1;
                }
                let run = &chars[start..i];
                // Optional exponent, only when it is well-formed
                // (`e3`, `e+3`, `e-3`); a bare `e` stays unconsumed and
                // is then reported as an unexpected character.
                let mut exponent: &[char] = &[];
                if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                    let mut j = i + 1;
                    if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                        j += 1;
                    }
                    if j < chars.len() && chars[j].is_ascii_digit() {
                        while j < chars.len() && chars[j].is_ascii_digit() {
                            j += 1;
                        }
                        exponent = &chars[i..j];
                        i = j;
                    }
                }
                tokens.push(Token::Number(parse_number(run, exponent)?));
            }
            other => return Err(CalcError::UnexpectedChar(other)),
        }
    }
    Ok(tokens)
}

// ---------------------------------------------------------------------------
// Parser / evaluator
// ---------------------------------------------------------------------------

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<Token> {
        self.tokens.get(self.pos).copied()
    }

    fn advance(&mut self) -> Option<Token> {
        let token = self.peek();
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    fn enter(&mut self) -> Result<(), CalcError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            return Err(CalcError::TooComplex);
        }
        Ok(())
    }

    fn parse_expr(&mut self) -> Result<f64, CalcError> {
        let mut value = self.parse_term()?;
        loop {
            match self.peek() {
                Some(Token::Plus) => {
                    self.advance();
                    value = check_finite(value + self.parse_term()?)?;
                }
                Some(Token::Minus) => {
                    self.advance();
                    value = check_finite(value - self.parse_term()?)?;
                }
                _ => return Ok(value),
            }
        }
    }

    fn parse_term(&mut self) -> Result<f64, CalcError> {
        let mut value = self.parse_factor()?;
        loop {
            match self.peek() {
                Some(Token::Star) => {
                    self.advance();
                    value = check_finite(value * self.parse_factor()?)?;
                }
                Some(Token::Slash) => {
                    self.advance();
                    let divisor = self.parse_factor()?;
                    if divisor == 0.0 {
                        return Err(CalcError::DivisionByZero);
                    }
                    value = check_finite(value / divisor)?;
                }
                // Implicit multiplication: a value directly followed by a
                // number or an opening parenthesis multiplies.
                Some(Token::Number(_)) | Some(Token::LParen) => {
                    value = check_finite(value * self.parse_factor()?)?;
                }
                _ => return Ok(value),
            }
        }
    }

    fn parse_factor(&mut self) -> Result<f64, CalcError> {
        match self.peek() {
            Some(Token::Minus) | Some(Token::Plus) => {
                let negate = self.peek() == Some(Token::Minus);
                self.advance();
                self.enter()?;
                let inner = self.parse_factor();
                self.depth -= 1;
                let value = inner?;
                check_finite(if negate { -value } else { value })
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<f64, CalcError> {
        let mut value = self.parse_primary()?;
        while self.peek() == Some(Token::Percent) {
            self.advance();
            value = check_finite(value / 100.0)?;
        }
        Ok(value)
    }

    fn parse_primary(&mut self) -> Result<f64, CalcError> {
        match self.advance() {
            Some(Token::Number(value)) => check_finite(value),
            Some(Token::LParen) => {
                if self.peek().is_none() {
                    return Err(CalcError::MismatchedParen);
                }
                self.enter()?;
                let inner = self.parse_expr();
                self.depth -= 1;
                let value = inner?;
                match self.advance() {
                    Some(Token::RParen) => Ok(value),
                    _ => Err(CalcError::MismatchedParen),
                }
            }
            Some(other) => Err(CalcError::UnexpectedChar(other.as_char())),
            None => Err(CalcError::UnexpectedEnd),
        }
    }
}

/// Evaluate an arithmetic expression. See the module docs for the grammar,
/// percent semantics, and accepted number formats.
///
/// The result is guaranteed finite: overflow, division by zero and
/// non-finite literals are errors, never `Ok(f64::INFINITY)` / `Ok(NaN)`.
pub fn evaluate(expr: &str) -> Result<f64, CalcError> {
    let tokens = tokenize(expr)?;
    if tokens.is_empty() {
        return Err(CalcError::Empty);
    }
    let mut parser = Parser {
        tokens,
        pos: 0,
        depth: 0,
    };
    let value = parser.parse_expr()?;
    if let Some(leftover) = parser.peek() {
        return Err(match leftover {
            Token::RParen => CalcError::MismatchedParen,
            other => CalcError::UnexpectedChar(other.as_char()),
        });
    }
    check_finite(value)
}

// ---------------------------------------------------------------------------
// Localized formatting
// ---------------------------------------------------------------------------

fn separators(locale: Locale) -> (char, char) {
    // (thousands, decimal)
    match locale {
        Locale::Id => ('.', ','),
        Locale::En => (',', '.'),
    }
}

/// Format a value for display in `locale`: Indonesian groups thousands
/// with `.` and uses a decimal comma (`1.234.567,89`); English is the
/// opposite (`1,234,567.89`).
///
/// Trailing zeros are trimmed, `-0` shows as `0`, and the value is first
/// rounded to 12 significant digits so binary noise disappears
/// (`0.1 + 0.2` → `0,3`). Magnitudes `>= 1e15` or `< 1e-9` (and nonzero)
/// use scientific notation with a localized mantissa (`1,5e+21`,
/// `1,23e-10`), which [`evaluate`] can parse back. Non-finite values get
/// a localized word instead of leaking `inf`/`NaN` into the UI; the
/// calculator state machine never produces them, this is belt-and-braces
/// for direct callers. The minus sign is ASCII `-`.
pub fn format_number(value: f64, locale: Locale) -> String {
    if value.is_nan() {
        return match locale {
            Locale::Id => "Tidak valid".to_string(),
            Locale::En => "Invalid".to_string(),
        };
    }
    if value.is_infinite() {
        let word = match locale {
            Locale::Id => "Tak hingga",
            Locale::En => "Infinity",
        };
        return if value < 0.0 {
            format!("-{word}")
        } else {
            word.to_string()
        };
    }
    if value == 0.0 {
        return "0".to_string();
    }

    let (thousands, decimal) = separators(locale);
    // Round to 12 significant digits via scientific formatting.
    let rounded = format!("{value:.prec$e}", prec = DISPLAY_SIGNIFICANT_DIGITS - 1)
        .parse::<f64>()
        .unwrap_or(value);
    if rounded == 0.0 {
        return "0".to_string();
    }

    let magnitude = rounded.abs();
    if magnitude >= 1e15 || magnitude < 1e-9 {
        let scientific = format!("{rounded:.prec$e}", prec = DISPLAY_SIGNIFICANT_DIGITS - 1);
        let (mantissa, exponent) = match scientific.split_once('e') {
            Some(parts) => parts,
            None => return scientific,
        };
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        let mantissa = mantissa.replace('.', &decimal.to_string());
        let exponent: i32 = exponent.parse().unwrap_or(0);
        return format!("{mantissa}e{exponent:+}");
    }

    // Plain notation. `Display` for f64 never uses exponents and prints
    // the shortest round-trip form, which after the rounding above is
    // exactly the digits a human expects.
    let plain = format!("{rounded}");
    let (sign, unsigned) = match plain.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", plain.as_str()),
    };
    let (integer, fraction) = match unsigned.split_once('.') {
        Some((int, frac)) => (int, frac.trim_end_matches('0')),
        None => (unsigned, ""),
    };

    let mut grouped = String::new();
    for (index, digit) in integer.chars().enumerate() {
        if index > 0 && (integer.len() - index) % 3 == 0 {
            grouped.push(thousands);
        }
        grouped.push(digit);
    }

    if fraction.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}{decimal}{fraction}")
    }
}

// ---------------------------------------------------------------------------
// History
// ---------------------------------------------------------------------------

/// One completed calculation. `expression` is the display text as typed
/// (with `×`/`÷`), `result` the exact finite value.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    pub expression: String,
    pub result: f64,
}

fn escape_field(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

fn unescape_field(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                // Lenient: an unknown escape keeps the escaped character.
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Serialize history as simple text lines, oldest first, one per line:
///
/// ```text
/// 12+7<TAB>19
/// 1.234,5×2<TAB>2469
/// ```
///
/// The result uses Rust's shortest round-trip `f64` formatting, so
/// parsing restores the exact value. `\\`, tab, CR and LF inside an
/// expression are backslash-escaped. Entries with a non-finite result
/// (only possible if constructed by hand) are skipped.
pub fn serialize_history(entries: &[HistoryEntry]) -> String {
    let mut out = String::new();
    for entry in entries {
        if !entry.result.is_finite() {
            continue;
        }
        out.push_str(&escape_field(&entry.expression));
        out.push('\t');
        out.push_str(&format!("{}", entry.result));
        out.push('\n');
    }
    out
}

/// Parse history text produced by [`serialize_history`], leniently:
/// blank lines, lines without a separator, empty expressions, and
/// unparsable or non-finite results are skipped rather than failing the
/// whole load. As a fallback for hand-edited files, `expression = result`
/// lines and a decimal comma in the result are also accepted. Only the
/// most recent [`MAX_HISTORY`] entries are kept.
pub fn parse_history(text: &str) -> Vec<HistoryEntry> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (expression, result_text) = match line.split_once('\t') {
            Some(parts) => parts,
            None => match line.rsplit_once(" = ") {
                Some(parts) => parts,
                None => continue,
            },
        };
        let expression = unescape_field(expression.trim());
        if expression.is_empty() {
            continue;
        }
        let result_text = result_text.trim();
        let result = result_text
            .parse::<f64>()
            .or_else(|_| result_text.replace(',', ".").parse::<f64>());
        match result {
            Ok(value) if value.is_finite() => entries.push(HistoryEntry {
                expression,
                result: value,
            }),
            _ => continue,
        }
    }
    if entries.len() > MAX_HISTORY {
        entries.drain(..entries.len() - MAX_HISTORY);
    }
    entries
}

// ---------------------------------------------------------------------------
// Calculator state machine
// ---------------------------------------------------------------------------

/// Key-press calculator state for the UI.
///
/// `display` holds the expression being typed (starting at `"0"`); after
/// [`Calculator::press_equals`] it holds the formatted result, and typing
/// a digit then starts a fresh expression while an operator continues
/// from the result. On error the display keeps the offending expression
/// so it can be fixed with backspace; typing a digit instead starts
/// over. `history` is oldest-first, capped at [`MAX_HISTORY`].
#[derive(Debug, Clone, PartialEq)]
pub struct Calculator {
    pub display: String,
    pub history: Vec<HistoryEntry>,
    locale: Locale,
    error: Option<CalcError>,
    just_evaluated: bool,
    last_result: Option<f64>,
}

impl Default for Calculator {
    fn default() -> Self {
        Calculator::new(Locale::default())
    }
}

impl Calculator {
    pub fn new(locale: Locale) -> Self {
        Calculator {
            display: "0".to_string(),
            history: Vec::new(),
            locale,
            error: None,
            just_evaluated: false,
            last_result: None,
        }
    }

    pub fn locale(&self) -> Locale {
        self.locale
    }

    /// Switch locale. If a result is showing, it is reformatted in the
    /// new locale; an expression being typed is left as-is (both decimal
    /// separators parse anyway).
    pub fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
        if self.just_evaluated {
            if let Some(value) = self.last_result {
                self.display = format_number(value, locale);
            }
        }
    }

    /// The error from the last failed [`Calculator::press_equals`], if
    /// any. The UI renders `error.message(locale)`; any edit clears it.
    pub fn error(&self) -> Option<CalcError> {
        self.error
    }

    /// Whether the display currently shows a finished result.
    pub fn just_evaluated(&self) -> bool {
        self.just_evaluated
    }

    fn reset_entry(&mut self) {
        self.display = "0".to_string();
        self.error = None;
        self.just_evaluated = false;
        self.last_result = None;
    }

    /// Start a brand-new expression because a digit/decimal/`(` was
    /// pressed over a result or an error.
    fn start_fresh(&mut self) {
        self.display.clear();
        self.error = None;
        self.just_evaluated = false;
        self.last_result = None;
    }

    fn display_len(&self) -> usize {
        self.display.chars().count()
    }

    fn last_char(&self) -> Option<char> {
        self.display.chars().next_back()
    }

    /// Byte index where the current operand (the entry being typed)
    /// starts: just after the last top-level binary operator or unmatched
    /// `(`, including a leading unary sign. Parenthesized groups count as
    /// one operand, so toggling the sign of `(2+3)` negates the group.
    fn operand_start(&self) -> usize {
        let chars: Vec<(usize, char)> = self.display.char_indices().collect();
        let mut depth: i32 = 0;
        for i in (0..chars.len()).rev() {
            let (index, c) = chars[i];
            match c {
                ')' => depth += 1,
                '(' => {
                    if depth == 0 {
                        return index + c.len_utf8();
                    }
                    depth -= 1;
                }
                '+' | '-' | '×' | '÷' | '*' | '/' if depth == 0 => {
                    let unary = (c == '+' || c == '-')
                        && (i == 0
                            || matches!(chars[i - 1].1, '+' | '-' | '×' | '÷' | '*' | '/' | '('));
                    if unary {
                        return index;
                    }
                    return index + c.len_utf8();
                }
                _ => {}
            }
        }
        0
    }

    fn current_operand(&self) -> &str {
        &self.display[self.operand_start()..]
    }

    /// Type a digit. Values above 9 are ignored. A digit over a result
    /// or an error starts a fresh expression; a lone leading `0` in the
    /// current operand is replaced rather than growing `007`.
    pub fn press_digit(&mut self, digit: u8) {
        let Some(c) = char::from_digit(u32::from(digit), 10) else {
            return;
        };
        if self.error.is_some() || self.just_evaluated {
            self.start_fresh();
        }
        let operand = self.current_operand();
        if operand == "0" || operand == "-0" {
            self.display.pop();
            self.display.push(c);
            return;
        }
        if self.display_len() >= MAX_DISPLAY_CHARS {
            return;
        }
        self.display.push(c);
    }

    /// Type the locale's decimal separator. Ignored if the current
    /// operand already has one (a grouped integer result like `1.234`
    /// still accepts one: `1.234,`); after an operator it inserts `0,`
    /// (or `0.`), after `)`/`%` it starts an implicit product `×0,`.
    pub fn press_decimal(&mut self) {
        if self.error.is_some() || self.just_evaluated {
            self.start_fresh();
            self.display.push('0');
        }
        let (_, decimal) = separators(self.locale);
        let operand = self.current_operand().to_string();
        if operand.contains('.') || operand.contains(',') {
            let (thousands, _) = separators(self.locale);
            if !is_grouped_integer(&operand, thousands) {
                return;
            }
        }
        if self.display_len() + 2 > MAX_DISPLAY_CHARS {
            return;
        }
        match self.last_char() {
            None => {
                self.display.push('0');
                self.display.push(decimal);
            }
            Some(c) if c.is_ascii_digit() => self.display.push(decimal),
            Some(')') | Some('%') => {
                self.display.push('×');
                self.display.push('0');
                self.display.push(decimal);
            }
            Some(_) => {
                // After an operator or '(': "12+" -> "12+0,", "(-" -> "(-0,".
                self.display.push('0');
                self.display.push(decimal);
            }
        }
    }

    /// Type a binary operator: `+`, `-`/`−`, `*`/`×`/`x`, `/`/`÷`
    /// (displayed as `+`, `-`, `×`, `÷`). Other characters are ignored,
    /// as is any operator while an error is showing.
    ///
    /// Pressing an operator right after another replaces it, except `-`
    /// after `+`/`×`/`÷`/`(`, which starts a negative operand (`5×-3`).
    /// After a result, the operator continues from that result.
    pub fn press_operator(&mut self, op: char) {
        let op = match op {
            '+' => '+',
            '-' | '−' => '-',
            '*' | '×' | 'x' | 'X' => '×',
            '/' | '÷' => '÷',
            _ => return,
        };
        if self.error.is_some() {
            return;
        }
        self.just_evaluated = false;
        if self.display.is_empty() {
            self.display.push('0');
        }
        // A trailing decimal separator with no fraction is dropped:
        // "5,+" becomes "5+".
        if matches!(self.last_char(), Some('.') | Some(',')) {
            self.display.pop();
            if self.display.is_empty() {
                self.display.push('0');
            }
        }
        match self.last_char() {
            Some('(') => {
                if op == '-' && self.display_len() < MAX_DISPLAY_CHARS {
                    self.display.push('-');
                }
            }
            Some(c) if is_operator_char(c) => {
                if op == '-' && c != '-' {
                    // Negative operand: "5×" + "-" -> "5×-".
                    if self.display_len() < MAX_DISPLAY_CHARS {
                        self.display.push('-');
                    }
                    return;
                }
                if op == '-' && c == '-' && self.current_operand() == "-" {
                    // Already a unary minus awaiting digits; keep it.
                    return;
                }
                // Replace the trailing operator run ("5×-" + "+" -> "5+").
                while matches!(self.last_char(), Some(c) if is_operator_char(c)) {
                    self.display.pop();
                    if self.display.is_empty() || self.last_char() == Some('(') {
                        break;
                    }
                    if !matches!(self.last_char(), Some(c) if is_operator_char(c)) {
                        break;
                    }
                }
                if self.display.is_empty() {
                    self.display.push('0');
                }
                if self.last_char() == Some('(') {
                    if op == '-' {
                        self.display.push('-');
                    }
                } else {
                    self.display.push(op);
                }
            }
            _ => {
                if self.display_len() < MAX_DISPLAY_CHARS {
                    self.display.push(op);
                }
            }
        }
    }

    /// Open a parenthesis. Over a result/error it starts fresh; after a
    /// value it inserts an explicit `×(`.
    pub fn press_open_paren(&mut self) {
        if self.error.is_some() || self.just_evaluated {
            self.start_fresh();
        }
        if self.display == "0" {
            self.display.clear();
            self.display.push('(');
            return;
        }
        if self.display_len() + 2 > MAX_DISPLAY_CHARS {
            return;
        }
        match self.last_char() {
            Some(c) if c.is_ascii_digit() || c == ')' || c == '%' => {
                self.display.push('×');
                self.display.push('(');
            }
            _ => self.display.push('('),
        }
    }

    /// Close a parenthesis, only when one is open and a value precedes.
    pub fn press_close_paren(&mut self) {
        if self.error.is_some() || self.just_evaluated {
            return;
        }
        let open = self.display.chars().filter(|&c| c == '(').count();
        let closed = self.display.chars().filter(|&c| c == ')').count();
        if open <= closed || self.display_len() >= MAX_DISPLAY_CHARS {
            return;
        }
        if matches!(self.last_char(), Some(c) if c.is_ascii_digit() || c == ')' || c == '%') {
            self.display.push(')');
        }
    }

    /// Append `%` (postfix divide-by-100) after a value.
    pub fn percent(&mut self) {
        if self.error.is_some() {
            return;
        }
        if self.display_len() >= MAX_DISPLAY_CHARS {
            return;
        }
        if matches!(self.last_char(), Some(c) if c.is_ascii_digit() || c == ')' || c == '%') {
            self.display.push('%');
            self.just_evaluated = false;
        }
    }

    /// Flip the sign of the current operand (`12+7` → `12+-7` → `12+7`),
    /// of a parenthesized group, or of a just-computed result. With no
    /// operand yet (`12+`) it starts a negative one (`12+-`).
    pub fn toggle_sign(&mut self) {
        if self.error.is_some() {
            return;
        }
        if self.just_evaluated {
            if let Some(value) = self.last_result {
                let negated = -value;
                self.last_result = Some(negated);
                self.display = format_number(negated, self.locale);
            }
            return;
        }
        let start = self.operand_start();
        let operand = &self.display[start..];
        if let Some(rest) = operand.strip_prefix('-') {
            let rest = rest.to_string();
            self.display.truncate(start);
            self.display.push_str(&rest);
            if self.display.is_empty() {
                self.display.push('0');
            }
        } else if operand.starts_with('+') {
            self.display.replace_range(start..start + 1, "-");
        } else if self.display_len() < MAX_DISPLAY_CHARS {
            self.display.insert(start, '-');
        }
    }

    /// Evaluate the display. On success the display becomes the
    /// locale-formatted result, a history entry is recorded (capped at
    /// [`MAX_HISTORY`], oldest dropped), and the value is returned.
    /// Pressing equals again on a result is a no-op returning that
    /// result, without duplicating history. On failure the display is
    /// left untouched for editing, [`Calculator::error`] is set, and the
    /// error is returned.
    pub fn press_equals(&mut self) -> Result<f64, CalcError> {
        if self.just_evaluated {
            if let Some(value) = self.last_result {
                return Ok(value);
            }
        }
        let expression = self.display.clone();
        match evaluate(&expression) {
            Ok(value) => {
                self.error = None;
                self.just_evaluated = true;
                self.last_result = Some(value);
                self.display = format_number(value, self.locale);
                self.history.push(HistoryEntry {
                    expression,
                    result: value,
                });
                if self.history.len() > MAX_HISTORY {
                    self.history.drain(..self.history.len() - MAX_HISTORY);
                }
                Ok(value)
            }
            Err(error) => {
                self.error = Some(error);
                Err(error)
            }
        }
    }

    /// All-clear: back to `0`, error cleared. History is kept; use
    /// [`Calculator::clear_history`] for that.
    pub fn clear(&mut self) {
        self.reset_entry();
    }

    /// Clear-entry: remove only the current operand (`12+7` → `12+`).
    /// Over a result or an error it behaves like [`Calculator::clear`].
    pub fn clear_entry(&mut self) {
        if self.error.is_some() || self.just_evaluated {
            self.reset_entry();
            return;
        }
        let start = self.operand_start();
        if start == 0 {
            self.display = "0".to_string();
        } else {
            self.display.truncate(start);
            if self.display.is_empty() {
                self.display.push('0');
            }
        }
    }

    /// Delete the last character. This also clears a showing error, so a
    /// bad expression can be repaired in place; editing a result turns
    /// it back into an expression.
    pub fn backspace(&mut self) {
        self.error = None;
        self.just_evaluated = false;
        if self.display == "0" {
            return;
        }
        self.display.pop();
        if self.display.is_empty() || self.display == "-" {
            self.display = "0".to_string();
        }
    }

    /// Feed one keyboard character. Returns `true` if the character was
    /// a calculator key (even if it happened to be a no-op, like an
    /// unmatched `)`), `false` if the UI should handle it elsewhere.
    ///
    /// Keys: digits, `+ - − * × x X / ÷`, `.` and `,` (both mean the
    /// locale decimal separator), `%`, `(`, `)`, `=`/Enter for equals,
    /// Backspace/Delete, and Escape/`c`/`C` for all-clear.
    pub fn input_char(&mut self, c: char) -> bool {
        match c {
            '0'..='9' => {
                if let Some(digit) = c.to_digit(10) {
                    self.press_digit(digit as u8);
                }
            }
            '+' | '-' | '−' | '*' | '×' | 'x' | 'X' | '/' | '÷' => {
                self.press_operator(c);
            }
            '.' | ',' => self.press_decimal(),
            '%' => self.percent(),
            '(' => self.press_open_paren(),
            ')' => self.press_close_paren(),
            '=' | '\n' | '\r' => {
                let _ = self.press_equals();
            }
            '\u{8}' | '\u{7f}' => self.backspace(),
            '\u{1b}' | 'c' | 'C' => self.clear(),
            _ => return false,
        }
        true
    }

    /// Serialize this calculator's history; see [`serialize_history`].
    pub fn serialize_history(&self) -> String {
        serialize_history(&self.history)
    }

    /// Replace history from serialized text, leniently; see
    /// [`parse_history`].
    pub fn load_history(&mut self, text: &str) {
        self.history = parse_history(text);
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }
}

fn is_operator_char(c: char) -> bool {
    matches!(c, '+' | '-' | '×' | '÷' | '*' | '/')
}

/// Whether `operand` is a grouped integer in the given thousands
/// convention, e.g. `1.234.567` for `.` or `-1,234` for `,`.
fn is_grouped_integer(operand: &str, thousands: char) -> bool {
    let unsigned = operand.strip_prefix('-').unwrap_or(operand);
    let mut groups = unsigned.split(thousands);
    let first_ok = match groups.next() {
        Some(first) => {
            !first.is_empty() && first.len() <= 3 && first.chars().all(|c| c.is_ascii_digit())
        }
        None => false,
    };
    if !first_ok {
        return false;
    }
    let mut rest_count = 0;
    for group in groups {
        rest_count += 1;
        if group.len() != 3 || !group.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    rest_count > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_ok(expr: &str) -> f64 {
        match evaluate(expr) {
            Ok(value) => value,
            Err(error) => panic!("evaluate({expr:?}) failed: {error:?}"),
        }
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-12,
            "expected {expected}, got {actual}"
        );
    }

    fn type_str(calc: &mut Calculator, text: &str) {
        for c in text.chars() {
            assert!(calc.input_char(c), "input_char({c:?}) not handled");
        }
    }

    // -- evaluate -------------------------------------------------------

    #[test]
    fn precedence_and_associativity() {
        assert_close(eval_ok("2+3*4"), 14.0);
        assert_close(eval_ok("2*3+4"), 10.0);
        assert_close(eval_ok("10-4-3"), 3.0);
        assert_close(eval_ok("100/10/2"), 5.0);
        assert_close(eval_ok("2+3×4÷2"), 8.0);
        assert_close(eval_ok("  1 + 2 "), 3.0);
    }

    #[test]
    fn parentheses_and_unary() {
        assert_close(eval_ok("(2+3)*4"), 20.0);
        assert_close(eval_ok("((1+2)*(3+4))"), 21.0);
        assert_close(eval_ok("-5+3"), -2.0);
        assert_close(eval_ok("5--3"), 8.0);
        assert_close(eval_ok("5×-3"), -15.0);
        assert_close(eval_ok("-(2+3)"), -5.0);
        assert_close(eval_ok("--5"), 5.0);
        assert_close(eval_ok("5−3"), 2.0);
    }

    #[test]
    fn implicit_multiplication() {
        assert_close(eval_ok("2(3+1)"), 8.0);
        assert_close(eval_ok("(1+2)(3+4)"), 21.0);
        assert_close(eval_ok("(2)3"), 6.0);
        assert_close(eval_ok("2 3"), 6.0);
    }

    #[test]
    fn percent_is_plain_postfix() {
        assert_close(eval_ok("50%"), 0.5);
        assert_close(eval_ok("200×10%"), 20.0);
        assert_close(eval_ok("(50+50)%"), 1.0);
        assert_close(eval_ok("50%%"), 0.005);
        // Documented choice: no relative-to-left-operand magic.
        assert_close(eval_ok("200+10%"), 200.1);
    }

    #[test]
    fn decimal_comma_dot_and_grouping() {
        assert_close(eval_ok("1,5+1,5"), 3.0);
        assert_close(eval_ok("1.5+1.5"), 3.0);
        assert_close(eval_ok(",5×2"), 1.0);
        assert_close(eval_ok("5,+1"), 6.0);
        assert_close(eval_ok("1.234,56"), 1234.56);
        assert_close(eval_ok("1,234.56"), 1234.56);
        assert_close(eval_ok("1.234.567"), 1234567.0);
        assert_close(eval_ok("1,234,567"), 1234567.0);
        assert_close(eval_ok("1,5e3"), 1500.0);
        assert_close(eval_ok("1.5e-2"), 0.015);
    }

    #[test]
    fn errors_are_specific() {
        assert_eq!(evaluate(""), Err(CalcError::Empty));
        assert_eq!(evaluate("   "), Err(CalcError::Empty));
        assert_eq!(evaluate("1/0"), Err(CalcError::DivisionByZero));
        assert_eq!(evaluate("0/0"), Err(CalcError::DivisionByZero));
        assert_eq!(evaluate("1/(2-2)"), Err(CalcError::DivisionByZero));
        assert_eq!(evaluate("1+"), Err(CalcError::UnexpectedEnd));
        assert_eq!(evaluate("-"), Err(CalcError::UnexpectedEnd));
        assert_eq!(evaluate("(1+2"), Err(CalcError::MismatchedParen));
        assert_eq!(evaluate("("), Err(CalcError::MismatchedParen));
        assert_eq!(evaluate("1+2)"), Err(CalcError::MismatchedParen));
        assert_eq!(evaluate("2^3"), Err(CalcError::UnexpectedChar('^')));
        assert_eq!(evaluate("abc"), Err(CalcError::UnexpectedChar('a')));
        assert_eq!(evaluate("1.2.3"), Err(CalcError::UnexpectedChar('.')));
        assert_eq!(evaluate("1e999"), Err(CalcError::NonFinite));
        assert_eq!(evaluate("1e308*10"), Err(CalcError::NonFinite));
        assert_eq!(evaluate("-1e308*10"), Err(CalcError::NonFinite));
    }

    #[test]
    fn deep_nesting_is_guarded_not_a_stack_overflow() {
        let deep = "(".repeat(500) + "1" + &")".repeat(500);
        assert_eq!(evaluate(&deep), Err(CalcError::TooComplex));
        let signs = "-".repeat(500) + "1";
        assert_eq!(evaluate(&signs), Err(CalcError::TooComplex));
        assert_close(eval_ok("((((((((((1))))))))))"), 1.0);
    }

    #[test]
    fn error_messages_both_locales() {
        assert_eq!(
            CalcError::DivisionByZero.message(Locale::Id),
            "Tidak bisa membagi dengan nol"
        );
        assert_eq!(
            CalcError::DivisionByZero.message(Locale::En),
            "Cannot divide by zero"
        );
        assert!(CalcError::UnexpectedChar('^')
            .message(Locale::Id)
            .contains('^'));
        assert_eq!(format!("{}", CalcError::Empty), "Empty expression");
    }

    // -- format_number --------------------------------------------------

    #[test]
    fn format_indonesian() {
        assert_eq!(format_number(1234567.891, Locale::Id), "1.234.567,891");
        assert_eq!(format_number(1000000.0, Locale::Id), "1.000.000");
        assert_eq!(format_number(0.5, Locale::Id), "0,5");
        assert_eq!(format_number(-1234.5, Locale::Id), "-1.234,5");
        assert_eq!(format_number(19.0, Locale::Id), "19");
    }

    #[test]
    fn format_english() {
        assert_eq!(format_number(1234567.891, Locale::En), "1,234,567.891");
        assert_eq!(format_number(1000000.0, Locale::En), "1,000,000");
        assert_eq!(format_number(0.5, Locale::En), "0.5");
        assert_eq!(format_number(-1234.5, Locale::En), "-1,234.5");
    }

    #[test]
    fn format_trims_and_hides_float_noise() {
        assert_eq!(format_number(2.5000, Locale::Id), "2,5");
        assert_eq!(format_number(0.1 + 0.2, Locale::Id), "0,3");
        assert_eq!(format_number(1.0 / 3.0, Locale::En), "0.333333333333");
        assert_eq!(format_number(2.0 / 3.0, Locale::En), "0.666666666667");
        assert_eq!(format_number(-0.0, Locale::Id), "0");
        assert_eq!(format_number(0.0, Locale::En), "0");
    }

    #[test]
    fn format_scientific_for_extremes() {
        assert_eq!(format_number(1.5e21, Locale::Id), "1,5e+21");
        assert_eq!(format_number(1.5e21, Locale::En), "1.5e+21");
        assert_eq!(format_number(1.23e-10, Locale::Id), "1,23e-10");
        assert_eq!(format_number(-2.5e16, Locale::En), "-2.5e+16");
        assert_eq!(format_number(1e-9, Locale::En), "0.000000001");
        // Formatted output parses back through evaluate.
        assert_close(eval_ok(&format_number(1.5e21, Locale::Id)), 1.5e21);
        assert_close(
            eval_ok(&format_number(1234567.891, Locale::Id)),
            1234567.891,
        );
        assert_close(
            eval_ok(&format_number(1234567.891, Locale::En)),
            1234567.891,
        );
    }

    #[test]
    fn format_non_finite_is_a_word_not_nan() {
        assert_eq!(format_number(f64::INFINITY, Locale::Id), "Tak hingga");
        assert_eq!(format_number(f64::NEG_INFINITY, Locale::En), "-Infinity");
        assert_eq!(format_number(f64::NAN, Locale::Id), "Tidak valid");
        assert_eq!(format_number(f64::NAN, Locale::En), "Invalid");
    }

    // -- state machine --------------------------------------------------

    #[test]
    fn sequence_12_plus_7_is_19() {
        let mut calc = Calculator::new(Locale::Id);
        calc.press_digit(1);
        calc.press_digit(2);
        calc.press_operator('+');
        calc.press_digit(7);
        assert_eq!(calc.display, "12+7");
        assert_eq!(calc.press_equals(), Ok(19.0));
        assert_eq!(calc.display, "19");
        assert_eq!(calc.history.len(), 1);
        assert_eq!(calc.history[0].expression, "12+7");
        assert_eq!(calc.history[0].result, 19.0);
        // Equals again: same result, no duplicate history.
        assert_eq!(calc.press_equals(), Ok(19.0));
        assert_eq!(calc.history.len(), 1);
    }

    #[test]
    fn digit_after_result_starts_fresh_operator_continues() {
        let mut calc = Calculator::new(Locale::Id);
        type_str(&mut calc, "12+7=");
        calc.press_digit(5);
        assert_eq!(calc.display, "5");
        calc.clear();
        type_str(&mut calc, "12+7=");
        calc.press_operator('*');
        assert_eq!(calc.display, "19×");
        calc.press_digit(2);
        assert_eq!(calc.press_equals(), Ok(38.0));
    }

    #[test]
    fn leading_zeros_and_decimal_entry() {
        let mut calc = Calculator::new(Locale::Id);
        type_str(&mut calc, "007");
        assert_eq!(calc.display, "7");
        calc.clear();
        type_str(&mut calc, "1,5+2.5=");
        assert_eq!(calc.display, "4");
        // Second decimal separator in one operand is ignored.
        calc.clear();
        type_str(&mut calc, "1,,5");
        assert_eq!(calc.display, "1,5");
        // Decimal right after an operator inserts a leading zero.
        calc.clear();
        type_str(&mut calc, "2+,5=");
        assert_eq!(calc.display, "2,5");
    }

    #[test]
    fn operator_replacement_and_negative_operand() {
        let mut calc = Calculator::new(Locale::Id);
        type_str(&mut calc, "5+*3=");
        assert_eq!(calc.display, "15");
        calc.clear();
        type_str(&mut calc, "5*-3=");
        assert_eq!(calc.display, "-15");
        calc.clear();
        type_str(&mut calc, "5+-3=");
        assert_eq!(calc.display, "2");
        // Changing your mind after a unary minus replaces the whole run.
        calc.clear();
        type_str(&mut calc, "5*-+3=");
        assert_eq!(calc.display, "8");
    }

    #[test]
    fn clear_clear_entry_backspace() {
        let mut calc = Calculator::new(Locale::Id);
        type_str(&mut calc, "12+7");
        calc.clear_entry();
        assert_eq!(calc.display, "12+");
        type_str(&mut calc, "3=");
        assert_eq!(calc.display, "15");
        calc.clear();
        assert_eq!(calc.display, "0");
        assert_eq!(calc.history.len(), 1, "clear keeps history");
        type_str(&mut calc, "123");
        calc.backspace();
        assert_eq!(calc.display, "12");
        calc.backspace();
        calc.backspace();
        assert_eq!(calc.display, "0");
        calc.backspace();
        assert_eq!(calc.display, "0");
    }

    #[test]
    fn toggle_sign_and_percent_keys() {
        let mut calc = Calculator::new(Locale::Id);
        type_str(&mut calc, "12+7");
        calc.toggle_sign();
        assert_eq!(calc.display, "12+-7");
        calc.toggle_sign();
        assert_eq!(calc.display, "12+7");
        calc.clear();
        type_str(&mut calc, "(2+3)");
        calc.toggle_sign();
        assert_eq!(calc.display, "-(2+3)");
        assert_eq!(calc.press_equals(), Ok(-5.0));
        // Toggling a result negates it in place.
        calc.toggle_sign();
        assert_eq!(calc.display, "5");
        calc.clear();
        type_str(&mut calc, "50");
        calc.percent();
        assert_eq!(calc.display, "50%");
        assert_eq!(calc.press_equals(), Ok(0.5));
        assert_eq!(calc.display, "0,5");
    }

    #[test]
    fn parentheses_keys() {
        let mut calc = Calculator::new(Locale::Id);
        type_str(&mut calc, "2(3+1)=");
        assert_eq!(calc.display, "8");
        calc.clear();
        type_str(&mut calc, "(2+3");
        calc.press_close_paren();
        assert_eq!(calc.display, "(2+3)");
        // Unmatched close is a handled no-op.
        calc.clear();
        assert!(calc.input_char(')'));
        assert_eq!(calc.display, "0");
    }

    #[test]
    fn error_state_keeps_expression_and_recovers() {
        let mut calc = Calculator::new(Locale::Id);
        type_str(&mut calc, "1/0");
        assert_eq!(calc.press_equals(), Err(CalcError::DivisionByZero));
        assert_eq!(calc.display, "1÷0");
        assert_eq!(calc.error(), Some(CalcError::DivisionByZero));
        assert!(calc.history.is_empty());
        // Backspace repairs in place.
        calc.backspace();
        assert_eq!(calc.error(), None);
        assert_eq!(calc.display, "1÷");
        type_str(&mut calc, "2=");
        assert_eq!(calc.display, "0,5");
        // A digit over an error starts fresh.
        calc.clear();
        type_str(&mut calc, "1/0=");
        assert!(calc.error().is_some());
        calc.press_digit(9);
        assert_eq!(calc.display, "9");
        assert_eq!(calc.error(), None);
    }

    #[test]
    fn input_char_keyboard_mapping() {
        let mut calc = Calculator::new(Locale::En);
        assert!(!calc.input_char('q'));
        assert!(!calc.input_char('^'));
        type_str(&mut calc, "6x7\n");
        assert_eq!(calc.display, "42");
        assert!(calc.input_char('\u{1b}'));
        assert_eq!(calc.display, "0");
        type_str(&mut calc, "123");
        assert!(calc.input_char('\u{7f}'));
        assert_eq!(calc.display, "12");
        assert!(calc.input_char('C'));
        assert_eq!(calc.display, "0");
    }

    #[test]
    fn locale_switch_reformats_result() {
        let mut calc = Calculator::new(Locale::Id);
        type_str(&mut calc, "1234,5+0=");
        assert_eq!(calc.display, "1.234,5");
        calc.set_locale(Locale::En);
        assert_eq!(calc.display, "1,234.5");
        // Continuing from a grouped result still parses.
        type_str(&mut calc, "+0,5=");
        assert_eq!(calc.display, "1,235");
    }

    #[test]
    fn display_length_is_capped() {
        let mut calc = Calculator::new(Locale::Id);
        for _ in 0..(MAX_DISPLAY_CHARS + 50) {
            calc.press_digit(9);
        }
        assert_eq!(calc.display.chars().count(), MAX_DISPLAY_CHARS);
    }

    // -- history --------------------------------------------------------

    #[test]
    fn history_is_capped_at_50() {
        let mut calc = Calculator::new(Locale::Id);
        for n in 0..60 {
            calc.clear();
            type_str(&mut calc, &format!("{n}+0="));
        }
        assert_eq!(calc.history.len(), MAX_HISTORY);
        // Oldest dropped: first kept entry is the 11th calculation (10+0).
        assert_eq!(calc.history[0].expression, "10+0");
        assert_eq!(calc.history[MAX_HISTORY - 1].expression, "59+0");
    }

    #[test]
    fn history_serialize_parse_roundtrip() {
        let mut calc = Calculator::new(Locale::Id);
        type_str(&mut calc, "12+7=");
        calc.clear();
        type_str(&mut calc, "1,5*2=");
        calc.clear();
        type_str(&mut calc, "1/3=");
        let text = calc.serialize_history();
        assert!(text.contains("12+7\t19\n"));

        let mut restored = Calculator::new(Locale::En);
        restored.load_history(&text);
        assert_eq!(restored.history, calc.history);
        // Exact f64 round-trip, including 1/3.
        assert_eq!(restored.history[2].result, 1.0 / 3.0);
    }

    #[test]
    fn history_parse_is_lenient_about_corruption() {
        let text = "\
12+7\t19

garbage line without separator
1/0\tinf
2+2\tbukan-angka
\t5
3+3 = 6
4+4\t8,5
5+5\t10
";
        let entries = parse_history(text);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].expression, "12+7");
        assert_eq!(entries[1].expression, "3+3");
        assert_eq!(entries[1].result, 6.0);
        assert_eq!(entries[2].result, 8.5);
        assert_eq!(entries[3].expression, "5+5");
        assert!(parse_history("").is_empty());
        assert!(parse_history("\n\n???\n").is_empty());
    }

    #[test]
    fn history_parse_keeps_only_most_recent_50() {
        let mut text = String::new();
        for n in 0..80 {
            text.push_str(&format!("{n}+0\t{n}\n"));
        }
        let entries = parse_history(&text);
        assert_eq!(entries.len(), MAX_HISTORY);
        assert_eq!(entries[0].expression, "30+0");
        assert_eq!(entries[MAX_HISTORY - 1].expression, "79+0");
    }

    #[test]
    fn history_escaping_roundtrips() {
        let entries = vec![HistoryEntry {
            expression: "a\tb\nc\\d".to_string(),
            result: 1.5,
        }];
        let text = serialize_history(&entries);
        assert_eq!(text.lines().count(), 1);
        assert_eq!(parse_history(&text), entries);
    }
}
