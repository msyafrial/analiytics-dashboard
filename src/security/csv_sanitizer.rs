pub fn sanitize_formula_text(value: &str) -> String {
    let first = value.chars().next();
    let dangerous = matches!(first, Some('=' | '+' | '-' | '@' | '\t' | '\r' | '\n'));
    if dangerous {
        format!("'{value}")
    } else {
        value.to_owned()
    }
}

pub fn sanitize_formula_text_allowing_signed_number(value: &str) -> String {
    if value.parse::<i64>().is_ok() || value.parse::<f64>().is_ok() {
        return value.to_owned();
    }
    sanitize_formula_text(value)
}
