//! Text formatting: the format specification mini-language (`format()` and f-strings), `str.format`
//! and the `%` operator.

use super::Vm;
use super::error::{ExcKind, VmResult, error, type_error, value_error};
use super::object::Object;
use super::ops::{MAX_LENGTH, check_length};
use super::repr::{ascii_escape, float_repr};
use super::special::Special;
use super::value::Value;

/// A parsed format specification:
/// `[[fill]align][sign][z][#][0][width][grouping][.precision][grouping of the fraction][type]`.
struct Spec {
    fill: char,
    align: char,
    /// `'\0'` when no sign option was written.
    sign: char,
    no_negative_zero: bool,
    alternate: bool,
    width: usize,
    separator: Option<char>,
    precision: Option<usize>,
    /// What goes between groups of three decimals.
    fraction_separator: Option<char>,
    /// `'\0'` when the type was omitted and the default is none.
    ty: char,
}

fn is_align(c: char) -> bool {
    matches!(c, '<' | '>' | '=' | '^')
}

fn parse_spec(
    text: &str,
    type_name: &str,
    default_type: char,
    default_align: char,
) -> VmResult<Spec> {
    let chars: Vec<char> = text.chars().collect();
    let mut spec = Spec {
        fill: ' ',
        align: default_align,
        sign: '\0',
        no_negative_zero: false,
        alternate: false,
        width: 0,
        separator: None,
        precision: None,
        fraction_separator: None,
        ty: default_type,
    };
    let mut pos = 0;
    let mut fill_given = false;
    let mut align_given = false;
    if chars.len() >= 2 && is_align(chars[1]) {
        spec.fill = chars[0];
        spec.align = chars[1];
        fill_given = true;
        align_given = true;
        pos = 2;
    } else if !chars.is_empty() && is_align(chars[0]) {
        spec.align = chars[0];
        align_given = true;
        pos = 1;
    }
    if pos < chars.len() && matches!(chars[pos], '+' | '-' | ' ') {
        spec.sign = chars[pos];
        pos += 1;
    }
    if pos < chars.len() && chars[pos] == 'z' {
        spec.no_negative_zero = true;
        pos += 1;
    }
    if pos < chars.len() && chars[pos] == '#' {
        spec.alternate = true;
        pos += 1;
    }
    if !fill_given && pos < chars.len() && chars[pos] == '0' {
        spec.fill = '0';
        if !align_given && default_align == '>' {
            spec.align = '=';
        }
        pos += 1;
    }
    let number = |pos: &mut usize| -> VmResult<Option<usize>> {
        let start = *pos;
        let mut value: usize = 0;
        while *pos < chars.len() && chars[*pos].is_ascii_digit() {
            value = value
                .checked_mul(10)
                .and_then(|v| v.checked_add(chars[*pos] as usize - '0' as usize))
                .filter(|&v| v < 1 << 40)
                .ok_or_else(|| value_error("Too many decimal digits in format string"))?;
            *pos += 1;
        }
        Ok((*pos > start).then_some(value))
    };
    spec.width = number(&mut pos)?.unwrap_or(0);
    check_length(spec.width)?;
    if pos < chars.len() && matches!(chars[pos], ',' | '_') {
        spec.separator = Some(chars[pos]);
        pos += 1;
        if pos < chars.len() && matches!(chars[pos], ',' | '_') {
            return Err(value_error(if chars[pos] == chars[pos - 1] {
                format!("Cannot specify '{}' with '{}'.", chars[pos], chars[pos])
            } else {
                "Cannot specify both ',' and '_'.".to_string()
            }));
        }
    }
    if pos < chars.len() && chars[pos] == '.' {
        pos += 1;
        if let Some(p) = number(&mut pos)? {
            check_length(p)?;
            spec.precision = Some(p);
        }
        if pos < chars.len() && matches!(chars[pos], ',' | '_') {
            spec.fraction_separator = Some(chars[pos]);
            pos += 1;
            if pos < chars.len() && matches!(chars[pos], ',' | '_') && chars[pos] != chars[pos - 1]
            {
                return Err(value_error("Cannot specify both ',' and '_'."));
            }
        }
        if spec.precision.is_none() && spec.fraction_separator.is_none() {
            return Err(value_error("Format specifier missing precision"));
        }
    }
    match chars.len() - pos {
        0 => {}
        1 => spec.ty = chars[pos],
        _ => {
            return Err(value_error(format!(
                "Invalid format specifier '{text}' for object of type '{type_name}'"
            )));
        }
    }
    if let Some(separator) = spec.separator {
        let allowed = match spec.ty {
            'd' | 'e' | 'f' | 'g' | 'E' | 'G' | '%' | 'F' | '\0' => true,
            'b' | 'o' | 'x' | 'X' => separator == '_',
            _ => false,
        };
        if !allowed {
            return Err(value_error(format!(
                "Cannot specify '{separator}' with '{}'.",
                spec.ty
            )));
        }
    }
    if let Some(separator) = spec.fraction_separator
        && spec.ty == 'n'
    {
        return Err(value_error(format!(
            "Cannot specify '{separator}' with 'n'."
        )));
    }
    Ok(spec)
}

fn unknown_code(code: char, type_name: &str) -> Box<super::PyError> {
    let shown = if code.is_ascii_graphic() || code == ' ' {
        format!("'{code}'")
    } else {
        format!("'\\x{:x}'", code as u32)
    };
    value_error(format!(
        "Unknown format code {shown} for object of type '{type_name}'"
    ))
}

/// Pads `body` to the width of the specification.
fn pad(body: String, spec: &Spec, default_align: char) -> String {
    let length = body.chars().count();
    if length >= spec.width {
        return body;
    }
    let fill = spec.width - length;
    let one = spec.fill.to_string();
    let align = if spec.align == '=' {
        default_align
    } else {
        spec.align
    };
    match align {
        '<' => format!("{body}{}", one.repeat(fill)),
        '^' => format!(
            "{}{body}{}",
            one.repeat(fill / 2),
            one.repeat(fill - fill / 2)
        ),
        _ => format!("{}{body}", one.repeat(fill)),
    }
}

/// Puts `separator` between groups of `group` digits, counted from the right. With `min_width`, the
/// digits are padded with zeros, separators included, until they are at least that long.
fn group_digits(digits: &str, separator: Option<char>, group: usize, min_width: usize) -> String {
    let count = digits.chars().count();
    let Some(separator) = separator else {
        return "0".repeat(min_width.saturating_sub(count)) + digits;
    };
    // `n` digits take `n + (n - 1) / group` characters: these are the fewest that reach the width.
    let total = count.max(min_width - min_width.saturating_sub(1) / (group + 1));
    let zeros = std::iter::repeat_n('0', total - count);
    let mut out = String::with_capacity(total + total / group);
    for (i, c) in zeros.chain(digits.chars()).enumerate() {
        if i > 0 && (total - i).is_multiple_of(group) {
            out.push(separator);
        }
        out.push(c);
    }
    out
}

/// Lays a number out: sign, prefix, integer digits and the rest (decimals, exponent), with grouping
/// and padding.
fn assemble_number(
    negative: bool,
    prefix: &str,
    digits: &str,
    rest: &str,
    spec: &Spec,
    group: usize,
) -> String {
    let sign = if negative {
        "-"
    } else {
        match spec.sign {
            '+' => "+",
            ' ' => " ",
            _ => "",
        }
    };
    let zero_fill = spec.fill == '0' && spec.align == '=';
    let min_width = if zero_fill {
        spec.width
            .saturating_sub(sign.len() + prefix.chars().count() + rest.chars().count())
    } else {
        0
    };
    let digits = group_digits(digits, spec.separator, group, min_width);
    let length =
        sign.len() + prefix.chars().count() + digits.chars().count() + rest.chars().count();
    if length >= spec.width {
        return format!("{sign}{prefix}{digits}{rest}");
    }
    let fill = spec.width - length;
    let one = spec.fill.to_string();
    match spec.align {
        '<' => format!("{sign}{prefix}{digits}{rest}{}", one.repeat(fill)),
        '^' => format!(
            "{}{sign}{prefix}{digits}{rest}{}",
            one.repeat(fill / 2),
            one.repeat(fill - fill / 2)
        ),
        '=' => format!("{sign}{prefix}{}{digits}{rest}", one.repeat(fill)),
        _ => format!("{}{sign}{prefix}{digits}{rest}", one.repeat(fill)),
    }
}

fn format_int(value: i64, text: &str, type_name: &str) -> VmResult<String> {
    let mut spec = parse_spec(text, type_name, 'd', '>')?;
    match spec.ty {
        'e' | 'E' | 'f' | 'F' | 'g' | 'G' | '%' => {
            return format_float(value as f64, text, type_name);
        }
        'b' | 'c' | 'd' | 'o' | 'x' | 'X' | 'n' => {}
        other => return Err(unknown_code(other, type_name)),
    }
    if spec.precision.is_some() {
        return Err(value_error(
            "Precision not allowed in integer format specifier",
        ));
    }
    if spec.no_negative_zero {
        return Err(value_error(
            "Negative zero coercion (z) not allowed in integer format specifier",
        ));
    }
    if spec.ty == 'c' {
        if spec.sign != '\0' {
            return Err(value_error(
                "Sign not allowed with integer format specifier 'c'",
            ));
        }
        if spec.alternate {
            return Err(value_error(
                "Alternate form (#) not allowed with integer format specifier 'c'",
            ));
        }
        let c = u32::try_from(value)
            .ok()
            .and_then(char::from_u32)
            .ok_or_else(|| error(ExcKind::OverflowError, "%c arg not in range(0x110000)"))?;
        if spec.align == '=' {
            spec.align = '>';
        }
        return Ok(pad(c.to_string(), &spec, '>'));
    }
    let magnitude = value.unsigned_abs();
    let (digits, prefix, group) = match spec.ty {
        'b' => (format!("{magnitude:b}"), "0b", 4),
        'o' => (format!("{magnitude:o}"), "0o", 4),
        'x' => (format!("{magnitude:x}"), "0x", 4),
        'X' => (format!("{magnitude:X}"), "0X", 4),
        _ => (magnitude.to_string(), "", 3),
    };
    let prefix = if spec.alternate { prefix } else { "" };
    Ok(assemble_number(
        value < 0,
        prefix,
        &digits,
        "",
        &spec,
        group,
    ))
}

/// Splits `digits.rest` into the integer digits and everything after them.
fn split_number(text: &str) -> (String, String) {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    (text[..end].to_string(), text[end..].to_string())
}

/// No float has more digits than this: the ones beyond are zeros, and Rust's formatting refuses a
/// precision past 65535.
const EXACT_DIGITS: usize = 1100;

/// `{:.precision$}` for any precision.
fn fixed(value: f64, precision: usize) -> String {
    let shown = precision.min(EXACT_DIGITS);
    let mut text = format!("{value:.shown$}");
    text.extend(std::iter::repeat_n('0', precision - shown));
    text
}

/// `{:e}` with a Python exponent: sign and at least two digits.
fn exponential(value: f64, precision: usize, upper: bool, alternate: bool) -> String {
    let shown = precision.min(EXACT_DIGITS);
    let text = format!("{value:.shown$e}");
    let (mantissa, exponent) = text.split_once('e').expect("an exponent");
    let exponent: i32 = exponent.parse().expect("a decimal exponent");
    let dot = if alternate && precision == 0 { "." } else { "" };
    let zeros = "0".repeat(precision - shown);
    let e = if upper { 'E' } else { 'e' };
    format!(
        "{mantissa}{zeros}{dot}{e}{}{:02}",
        if exponent < 0 { '-' } else { '+' },
        exponent.abs()
    )
}

/// The `g` format: the shorter of fixed and exponential, with trailing zeros removed.
fn general(
    value: f64,
    precision: usize,
    upper: bool,
    alternate: bool,
    add_dot_zero: bool,
) -> String {
    let precision = precision.max(1);
    // The exponent after rounding to `precision` digits.
    let exponent: i32 = format!("{value:.p$e}", p = (precision - 1).min(EXACT_DIGITS))
        .split_once('e')
        .map(|(_, e)| e.parse().expect("a decimal exponent"))
        .expect("an exponent");
    // Without a type the fixed notation needs one more digit, for the `.0`.
    let limit = precision as i32 - i32::from(add_dot_zero);
    let mut text = if exponent >= -4 && exponent < limit {
        let decimals = (precision as i32 - 1 - exponent) as usize;
        let mut text = fixed(value, decimals);
        if !alternate && text.contains('.') {
            text = text.trim_end_matches('0').trim_end_matches('.').to_string();
        } else if alternate && !text.contains('.') {
            text.push('.');
        }
        text
    } else {
        let text = exponential(value, precision - 1, upper, alternate);
        if alternate {
            text
        } else {
            let (mantissa, exp) = text.split_at(text.find(['e', 'E']).expect("an exponent"));
            let mantissa = if mantissa.contains('.') {
                mantissa.trim_end_matches('0').trim_end_matches('.')
            } else {
                mantissa
            };
            format!("{mantissa}{exp}")
        }
    };
    if add_dot_zero && !text.contains(['.', 'e', 'E']) {
        text.push_str(".0");
    }
    text
}

/// Puts `separator` between groups of three of the decimals that start `rest`, counted from the point.
fn group_fraction(rest: String, separator: Option<char>) -> String {
    let (Some(separator), Some(after)) = (separator, rest.strip_prefix('.')) else {
        return rest;
    };
    let digits = after
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(after.len());
    let mut grouped = String::from(".");
    for (i, digit) in after[..digits].chars().enumerate() {
        if i > 0 && i.is_multiple_of(3) {
            grouped.push(separator);
        }
        grouped.push(digit);
    }
    grouped.push_str(&after[digits..]);
    grouped
}

fn format_float(value: f64, text: &str, type_name: &str) -> VmResult<String> {
    let mut spec = parse_spec(text, type_name, '\0', '>')?;
    let ty = spec.ty;
    if !matches!(ty, '\0' | 'e' | 'E' | 'f' | 'F' | 'g' | 'G' | 'n' | '%') {
        return Err(unknown_code(ty, type_name));
    }
    let negative = value.is_sign_negative() && !value.is_nan();
    let magnitude = value.abs();
    let upper = matches!(ty, 'E' | 'F' | 'G');
    if !magnitude.is_finite() {
        let mut word = if magnitude.is_nan() { "nan" } else { "inf" }.to_string();
        if upper {
            word = word.to_uppercase();
        }
        if ty == '%' {
            word.push('%');
        }
        // There are no digits to group: the zeros of a `0` flag go in as they are.
        spec.separator = None;
        return Ok(assemble_number(negative, "", &word, "", &spec, 3));
    }
    let alternate = spec.alternate;
    let body = match ty {
        'f' | 'F' => {
            let precision = spec.precision.unwrap_or(6);
            let mut text = fixed(magnitude, precision);
            if alternate && precision == 0 {
                text.push('.');
            }
            text
        }
        '%' => {
            let precision = spec.precision.unwrap_or(6);
            let mut text = fixed(magnitude * 100.0, precision);
            if alternate && precision == 0 {
                text.push('.');
            }
            text.push('%');
            text
        }
        'e' | 'E' => exponential(magnitude, spec.precision.unwrap_or(6), upper, alternate),
        'g' | 'G' | 'n' => general(
            magnitude,
            spec.precision.unwrap_or(6),
            upper,
            alternate,
            false,
        ),
        _ => match spec.precision {
            // `#` keeps the point before an exponent: `1.e+16`.
            None if alternate => {
                let mut text = float_repr(magnitude);
                if let Some(at) = text.find('e')
                    && !text.contains('.')
                {
                    text.insert(at, '.');
                }
                text
            }
            None => float_repr(magnitude),
            Some(precision) => general(magnitude, precision, false, alternate, true),
        },
    };
    let (digits, rest) = split_number(&body);
    let is_zero = body
        .split(['e', 'E'])
        .next()
        .is_some_and(|m| m.chars().filter(char::is_ascii_digit).all(|c| c == '0'));
    let negative = negative && !(spec.no_negative_zero && is_zero);
    let rest = group_fraction(rest, spec.fraction_separator);
    Ok(assemble_number(negative, "", &digits, &rest, &spec, 3))
}

fn format_str(value: &str, text: &str) -> VmResult<String> {
    let spec = parse_spec(text, "str", 's', '<')?;
    if spec.ty != 's' {
        return Err(unknown_code(spec.ty, "str"));
    }
    if spec.sign != '\0' {
        return Err(value_error(if spec.sign == ' ' {
            "Space not allowed in string format specifier"
        } else {
            "Sign not allowed in string format specifier"
        }));
    }
    if spec.no_negative_zero {
        return Err(value_error(
            "Negative zero coercion (z) not allowed in string format specifier",
        ));
    }
    if spec.alternate {
        return Err(value_error(
            "Alternate form (#) not allowed in string format specifier",
        ));
    }
    if spec.align == '=' {
        return Err(value_error(
            "'=' alignment not allowed in string format specifier",
        ));
    }
    let mut shown = value.to_string();
    if let Some(precision) = spec.precision {
        shown = shown.chars().take(precision).collect();
    }
    Ok(pad(shown, &spec, '<'))
}

impl Vm {
    /// `format(value, spec)` as text.
    pub(super) fn format_text(&mut self, value: Value, spec: &str) -> VmResult<String> {
        if let Some(method) = self.special(value, Special::Format) {
            let spec = self.string(spec);
            let result = self.call_special(value, method, &[spec])?;
            return match self.heap.as_str(result) {
                Some(text) => Ok(text.to_string()),
                None => Err(type_error(format!(
                    "__format__ must return a str, not {}",
                    self.type_name(result)
                ))),
            };
        }
        if spec.is_empty() {
            return self.str_of(value);
        }
        // A width or a precision is what makes the text long.
        let widest = spec
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|digits| digits.parse::<usize>().ok())
            .max()
            .unwrap_or(0);
        self.check_memory(widest.min(MAX_LENGTH))?;
        match value {
            Value::Int(i) => format_int(i, spec, "int"),
            Value::Bool(b) => format_int(i64::from(b), spec, "bool"),
            Value::Float(f) => format_float(f, spec, "float"),
            _ => match self.heap.as_str(value) {
                Some(text) => {
                    let text = text.clone();
                    self.work_bytes(text.len())?;
                    format_str(&text, spec)
                }
                None => Err(type_error(format!(
                    "unsupported format string passed to {}.__format__",
                    self.type_name(value)
                ))),
            },
        }
    }

    /// One replacement field of an f-string or of `format()`: the optional conversion (0 none, 1 `!s`,
    /// 2 `!r`, 3 `!a`) and the specification, which is a string.
    pub(super) fn format_field(
        &mut self,
        value: Value,
        conversion: u8,
        spec: Option<Value>,
    ) -> VmResult<Value> {
        let spec_text = match spec {
            Some(spec) => self.text(spec).unwrap_or_else(|| "".into()),
            None => "".into(),
        };
        let converted = match conversion {
            0 => value,
            1 => {
                let text = self.str_of(value)?;
                self.string(text)
            }
            2 => {
                let text = self.repr_of(value)?;
                self.string(text)
            }
            _ => {
                let text = self.repr_of(value)?;
                let text = ascii_escape(&text);
                self.string(text)
            }
        };
        if spec_text.is_empty() && matches!(self.heap.object(converted), Some(Object::Str(_))) {
            return Ok(converted);
        }
        let text = self.format_text(converted, &spec_text)?;
        Ok(self.string(text))
    }

    // ----- str.format -----

    /// `template.format(*args, **kwargs)`.
    pub(super) fn str_format(
        &mut self,
        template: &str,
        args: &[Value],
        keywords: &[(std::rc::Rc<str>, Value)],
    ) -> VmResult<String> {
        let mut state = AutoNumber::Unset;
        self.format_template(template, args, keywords, &mut state, 2)
    }

    /// `template.format_map(mapping)`.
    pub(super) fn str_format_map(&mut self, template: &str, mapping: Value) -> VmResult<String> {
        let mut state = AutoNumber::Mapping(mapping);
        self.format_template(template, &[], &[], &mut state, 2)
    }

    fn format_template(
        &mut self,
        template: &str,
        args: &[Value],
        keywords: &[(std::rc::Rc<str>, Value)],
        numbering: &mut AutoNumber,
        depth: u32,
    ) -> VmResult<String> {
        if depth == 0 {
            return Err(value_error("Max string recursion exceeded"));
        }
        self.check_memory(template.len().saturating_mul(4))?;
        self.work_bytes(template.len())?;
        let chars: Vec<char> = template.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '{' => {
                    if chars.get(i + 1) == Some(&'{') {
                        out.push('{');
                        i += 2;
                        continue;
                    }
                    // Find the matching brace, skipping nested fields of the specification.
                    let mut level = 1;
                    let mut end = i + 1;
                    while end < chars.len() {
                        match chars[end] {
                            '{' => level += 1,
                            '}' => {
                                level -= 1;
                                if level == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        end += 1;
                    }
                    if level != 0 {
                        return Err(value_error(if end >= chars.len() && i + 1 >= chars.len() {
                            "Single '{' encountered in format string"
                        } else {
                            "expected '}' before end of string"
                        }));
                    }
                    let field: String = chars[i + 1..end].iter().collect();
                    let piece = self.format_one(&field, args, keywords, numbering, depth)?;
                    self.work_bytes(piece.len())?;
                    out.push_str(&piece);
                    check_length(out.len())?;
                    self.built(out.len())?;
                    i = end + 1;
                }
                '}' => {
                    if chars.get(i + 1) == Some(&'}') {
                        out.push('}');
                        i += 2;
                    } else {
                        return Err(value_error("Single '}' encountered in format string"));
                    }
                }
                c => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        Ok(out)
    }

    fn format_one(
        &mut self,
        field: &str,
        args: &[Value],
        keywords: &[(std::rc::Rc<str>, Value)],
        numbering: &mut AutoNumber,
        depth: u32,
    ) -> VmResult<String> {
        // `name!conversion:spec`; the name may hold brackets with colons or bangs, so scan it.
        let chars: Vec<char> = field.chars().collect();
        let mut name_end = 0;
        let mut in_bracket = false;
        while name_end < chars.len() {
            match chars[name_end] {
                '[' => in_bracket = true,
                ']' => in_bracket = false,
                '!' | ':' if !in_bracket => break,
                _ => {}
            }
            name_end += 1;
        }
        let name: String = chars[..name_end].iter().collect();
        let mut conversion = 0;
        let mut spec_start = name_end;
        if chars.get(name_end) == Some(&'!') {
            let Some(&code) = chars.get(name_end + 1) else {
                return Err(value_error(
                    "end of string while looking for conversion specifier",
                ));
            };
            conversion = match code {
                's' => 1,
                'r' => 2,
                'a' => 3,
                other => {
                    return Err(value_error(format!("Unknown conversion specifier {other}")));
                }
            };
            spec_start = name_end + 2;
            match chars.get(spec_start) {
                None | Some(':') => {}
                Some(_) => {
                    return Err(value_error("expected ':' after conversion specifier"));
                }
            }
        }
        let spec: String = if chars.get(spec_start) == Some(&':') {
            chars[spec_start + 1..].iter().collect()
        } else {
            String::new()
        };

        let mut value = self.resolve_field(&name, args, keywords, numbering)?;
        let roots = self.roots.len();
        self.roots.push(value);
        let spec = if spec.contains('{') {
            self.format_template(&spec, args, keywords, numbering, depth - 1)?
        } else {
            spec
        };
        if conversion != 0 {
            value = match conversion {
                1 => {
                    let text = self.str_of(value)?;
                    self.string(text)
                }
                2 => {
                    let text = self.repr_of(value)?;
                    self.string(text)
                }
                _ => {
                    let text = self.repr_of(value)?;
                    let text = ascii_escape(&text);
                    self.string(text)
                }
            };
        }
        // Still rooted: formatting it can run code that drops it from where it was found.
        self.roots.push(value);
        let text = self.format_text(value, &spec);
        self.roots.truncate(roots);
        text
    }

    fn resolve_field(
        &mut self,
        name: &str,
        args: &[Value],
        keywords: &[(std::rc::Rc<str>, Value)],
        numbering: &mut AutoNumber,
    ) -> VmResult<Value> {
        let first_end = name.find(['.', '[']).unwrap_or(name.len());
        let (first, mut rest) = name.split_at(first_end);
        let mut value = if let AutoNumber::Mapping(mapping) = *numbering {
            if first.chars().all(|c| c.is_ascii_digit()) {
                return Err(value_error("Format string contains positional fields"));
            }
            let key = self.string(first);
            self.get_item(mapping, key)?
        } else if first.is_empty() {
            let index = match numbering {
                AutoNumber::Mapping(_) => unreachable!("handled above"),
                AutoNumber::Manual => {
                    return Err(value_error(
                        "cannot switch from manual field specification to automatic field numbering",
                    ));
                }
                AutoNumber::Auto(next) => {
                    let index = *next;
                    *next += 1;
                    index
                }
                AutoNumber::Unset => {
                    *numbering = AutoNumber::Auto(1);
                    0
                }
            };
            self.positional_field(args, index)?
        } else if first.chars().all(|c| c.is_ascii_digit()) {
            match numbering {
                AutoNumber::Auto(_) => {
                    return Err(value_error(
                        "cannot switch from automatic field numbering to manual field specification",
                    ));
                }
                _ => *numbering = AutoNumber::Manual,
            }
            let index: usize = first
                .parse()
                .map_err(|_| value_error("Too many decimal digits in format string"))?;
            self.positional_field(args, index)?
        } else {
            match keywords.iter().find(|(k, _)| &**k == first) {
                Some(&(_, value)) => value,
                None => {
                    let key = self.string(first);
                    return Err(self.key_error(key));
                }
            }
        };
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix('.') {
                let end = after.find(['.', '[']).unwrap_or(after.len());
                let (attribute, tail) = after.split_at(end);
                if attribute.is_empty() {
                    return Err(value_error("Empty attribute in format string"));
                }
                value = self.get_attribute(value, attribute)?;
                rest = tail;
            } else if let Some(after) = rest.strip_prefix('[') {
                let Some(close) = after.find(']') else {
                    return Err(value_error("Missing ']' in format string"));
                };
                let (key, tail) = (&after[..close], &after[close + 1..]);
                if key.is_empty() {
                    return Err(value_error("Empty attribute in format string"));
                }
                let key_value = if key.chars().all(|c| c.is_ascii_digit()) {
                    Value::Int(
                        key.parse()
                            .map_err(|_| value_error("Too many decimal digits in format string"))?,
                    )
                } else {
                    self.string(key)
                };
                value = self.get_item(value, key_value)?;
                rest = tail;
            } else {
                return Err(value_error(
                    "Only '.' or '[' may follow ']' in format field specifier",
                ));
            }
        }
        Ok(value)
    }

    fn positional_field(&self, args: &[Value], index: usize) -> VmResult<Value> {
        args.get(index).copied().ok_or_else(|| {
            error(
                ExcKind::IndexError,
                format!("Replacement index {index} out of range for positional args tuple"),
            )
        })
    }

    // ----- The % operator -----

    pub(super) fn percent_format(&mut self, format: &str, args: Value) -> VmResult<Value> {
        let (items, is_tuple) = match self.heap.object(args) {
            Some(Object::Tuple(items)) => (items.to_vec(), true),
            _ => (vec![args], false),
        };
        let mapping = !is_tuple
            && (matches!(
                self.heap.object(args),
                Some(Object::Dict(_) | Object::List(_) | Object::Range(_))
            ) || self.special(args, Special::GetItem).is_some());
        // Values taken from a mapping are rooted here until the whole text is built.
        let roots = self.roots.len();
        self.check_memory(format.len().saturating_mul(4))?;
        self.work_bytes(format.len())?;
        let chars: Vec<char> = format.chars().collect();
        let mut out = String::new();
        let mut next = 0;
        let mut i = 0;
        while i < chars.len() {
            if chars[i] != '%' {
                out.push(chars[i]);
                i += 1;
                continue;
            }
            let percent = i;
            i += 1;
            let mut key = None;
            if chars.get(i) == Some(&'(') {
                let mut level = 1;
                let start = i + 1;
                i += 1;
                while i < chars.len() && level > 0 {
                    match chars[i] {
                        '(' => level += 1,
                        ')' => level -= 1,
                        _ => {}
                    }
                    i += 1;
                }
                if level > 0 {
                    return Err(value_error("incomplete format key"));
                }
                key = Some(chars[start..i - 1].iter().collect::<String>());
            }
            let (mut left, mut plus, mut space, mut alt, mut zero) =
                (false, false, false, false, false);
            while let Some(&c) = chars.get(i) {
                match c {
                    '-' => left = true,
                    '+' => plus = true,
                    ' ' => space = true,
                    '#' => alt = true,
                    '0' => zero = true,
                    _ => break,
                }
                i += 1;
            }
            let take_star = |next: &mut usize, vm: &Vm| -> VmResult<i64> {
                let Some(&arg) = items.get(*next) else {
                    return Err(type_error("not enough arguments for format string"));
                };
                *next += 1;
                match arg {
                    Value::Int(n) => Ok(n),
                    Value::Bool(b) => Ok(i64::from(b)),
                    _ => Err(type_error(format!(
                        "* wants int, not {}",
                        vm.type_name(arg)
                    ))),
                }
            };
            let mut width: Option<usize> = None;
            if chars.get(i) == Some(&'*') {
                i += 1;
                let n = take_star(&mut next, self)?;
                if n < 0 {
                    left = true;
                }
                width = Some(n.unsigned_abs() as usize);
            } else {
                let start = i;
                let mut n = 0usize;
                while let Some(d) = chars.get(i).and_then(|c| c.to_digit(10)) {
                    n = n.saturating_mul(10).saturating_add(d as usize);
                    i += 1;
                }
                if i > start {
                    width = Some(n);
                }
            }
            let mut precision: Option<usize> = None;
            if chars.get(i) == Some(&'.') {
                i += 1;
                if chars.get(i) == Some(&'*') {
                    i += 1;
                    precision = Some(take_star(&mut next, self)?.max(0) as usize);
                } else {
                    let mut n = 0usize;
                    while let Some(d) = chars.get(i).and_then(|c| c.to_digit(10)) {
                        n = n.saturating_mul(10).saturating_add(d as usize);
                        i += 1;
                    }
                    precision = Some(n);
                }
            }
            check_length(width.unwrap_or(0))?;
            self.check_memory(width.unwrap_or(0))?;
            check_length(precision.unwrap_or(0))?;
            self.check_memory(precision.unwrap_or(0))?;
            while matches!(chars.get(i), Some('h' | 'l' | 'L')) {
                i += 1;
            }
            let Some(&code) = chars.get(i) else {
                return Err(value_error("incomplete format"));
            };
            let index = i;
            i += 1;
            // Only `%%` is a percent sign: with anything in between it takes an argument and is
            // then refused, as in CPython.
            if code == '%' && index == percent + 1 {
                out.push('%');
                continue;
            }
            let arg = match &key {
                Some(key) => {
                    if !mapping {
                        return Err(type_error("format requires a mapping"));
                    }
                    let key = self.string(key.as_str());
                    let arg = self.get_item(args, key)?;
                    // Printing it can run code that drops it from the mapping.
                    self.roots.push(arg);
                    arg
                }
                None => {
                    let Some(&arg) = items.get(next) else {
                        return Err(type_error("not enough arguments for format string"));
                    };
                    next += 1;
                    arg
                }
            };
            let sign_of = |negative: bool| -> &'static str {
                if negative {
                    "-"
                } else if plus {
                    "+"
                } else if space {
                    " "
                } else {
                    ""
                }
            };
            let spec = Spec {
                fill: if zero && !left { '0' } else { ' ' },
                align: if left {
                    '<'
                } else if zero {
                    '='
                } else {
                    '>'
                },
                sign: if plus {
                    '+'
                } else if space {
                    ' '
                } else {
                    '\0'
                },
                no_negative_zero: false,
                alternate: alt,
                width: width.unwrap_or(0),
                separator: None,
                precision,
                fraction_separator: None,
                ty: code,
            };
            let piece = match code {
                's' | 'r' | 'a' => {
                    let mut text = if code == 's' {
                        self.str_of(arg)?
                    } else {
                        self.repr_of(arg)?
                    };
                    if code == 'a' {
                        text = ascii_escape(&text);
                    }
                    if let Some(p) = precision {
                        text = text.chars().take(p).collect();
                    }
                    let plain = Spec {
                        fill: ' ',
                        align: if left { '<' } else { '>' },
                        ..spec
                    };
                    pad(text, &plain, '>')
                }
                'c' => {
                    // A bool is an int here too.
                    let number = match arg {
                        Value::Bool(b) => Value::Int(i64::from(b)),
                        other => other,
                    };
                    let c = match number {
                        Value::Int(n) => u32::try_from(n)
                            .ok()
                            .and_then(char::from_u32)
                            .ok_or_else(|| {
                                error(ExcKind::OverflowError, "%c arg not in range(0x110000)")
                            })?,
                        _ => match self.heap.as_str(arg) {
                            Some(text) if text.chars().count() == 1 => {
                                text.chars().next().expect("one character")
                            }
                            Some(text) => {
                                return Err(type_error(format!(
                                    "%c requires an int or a unicode character, not a string of length {}",
                                    text.chars().count()
                                )));
                            }
                            None => {
                                return Err(type_error(format!(
                                    "%c requires an int or a unicode character, not {}",
                                    self.type_name(arg)
                                )));
                            }
                        },
                    };
                    let plain = Spec {
                        fill: ' ',
                        align: if left { '<' } else { '>' },
                        ..spec
                    };
                    pad(c.to_string(), &plain, '>')
                }
                'd' | 'i' | 'u' | 'o' | 'x' | 'X' => {
                    let number = match self.unwrap_int(arg) {
                        Value::Int(n) => n,
                        Value::Bool(b) => i64::from(b),
                        Value::Float(f) if matches!(code, 'd' | 'i' | 'u') => {
                            if f.is_nan() {
                                return Err(value_error("cannot convert float NaN to integer"));
                            }
                            if f.is_infinite() {
                                return Err(error(
                                    ExcKind::OverflowError,
                                    "cannot convert float infinity to integer",
                                ));
                            }
                            if f.abs() >= 9.223_372_036_854_776e18 {
                                return Err(super::error::overflow());
                            }
                            f as i64
                        }
                        _ => {
                            let what = if matches!(code, 'd' | 'i' | 'u') {
                                "a real number is required"
                            } else {
                                "an integer is required"
                            };
                            return Err(type_error(format!(
                                "%{code} format: {what}, not {}",
                                self.type_name(arg)
                            )));
                        }
                    };
                    let magnitude = number.unsigned_abs();
                    let (digits, prefix) = match code {
                        'o' => (format!("{magnitude:o}"), "0o"),
                        'x' => (format!("{magnitude:x}"), "0x"),
                        'X' => (format!("{magnitude:X}"), "0X"),
                        _ => (magnitude.to_string(), ""),
                    };
                    let digits = match precision {
                        Some(p) if p > digits.len() => "0".repeat(p - digits.len()) + &digits,
                        _ => digits,
                    };
                    let prefix = if alt { prefix } else { "" };
                    let sign = sign_of(number < 0);
                    let body = format!("{sign}{prefix}{digits}");
                    // Unlike C, a precision does not turn the `0` flag off.
                    let plain = Spec {
                        fill: if zero && !left { '0' } else { ' ' },
                        ..spec
                    };
                    if plain.fill == '0' {
                        let fill = plain.width.saturating_sub(body.chars().count());
                        format!("{sign}{prefix}{}{digits}", "0".repeat(fill))
                    } else {
                        pad(
                            body,
                            &Spec {
                                align: if left { '<' } else { '>' },
                                ..plain
                            },
                            '>',
                        )
                    }
                }
                'e' | 'E' | 'f' | 'F' | 'g' | 'G' => {
                    let number = self.float_arg(arg)?;
                    let magnitude = number.abs();
                    let upper = matches!(code, 'E' | 'F' | 'G');
                    let negative = number.is_sign_negative() && !number.is_nan();
                    let sign = sign_of(negative);
                    let body = if !magnitude.is_finite() {
                        let word = if magnitude.is_nan() { "nan" } else { "inf" };
                        if upper {
                            word.to_uppercase()
                        } else {
                            word.to_string()
                        }
                    } else {
                        match code {
                            'f' | 'F' => {
                                let p = precision.unwrap_or(6);
                                let mut text = fixed(magnitude, p);
                                if alt && p == 0 {
                                    text.push('.');
                                }
                                text
                            }
                            'e' | 'E' => exponential(magnitude, precision.unwrap_or(6), upper, alt),
                            _ => general(magnitude, precision.unwrap_or(6), upper, alt, false),
                        }
                    };
                    if zero && !left {
                        let fill = spec.width.saturating_sub(sign.len() + body.chars().count());
                        format!("{sign}{}{body}", "0".repeat(fill))
                    } else {
                        pad(
                            format!("{sign}{body}"),
                            &Spec {
                                fill: ' ',
                                align: if left { '<' } else { '>' },
                                ..spec
                            },
                            '>',
                        )
                    }
                }
                other => {
                    return Err(value_error(format!(
                        "unsupported format character '{other}' (0x{:x}) at index {index}",
                        other as u32
                    )));
                }
            };
            self.work_bytes(piece.len())?;
            out.push_str(&piece);
            check_length(out.len())?;
            self.built(out.len())?;
        }
        if next < items.len() && !mapping {
            return Err(type_error(
                "not all arguments converted during string formatting",
            ));
        }
        self.roots.truncate(roots);
        Ok(self.string(out))
    }
}

/// How the fields of a `str.format` template are numbered.
pub(super) enum AutoNumber {
    Unset,
    Auto(usize),
    Manual,
    /// `format_map`: every field is a name, looked up in the mapping.
    Mapping(Value),
}
