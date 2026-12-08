pub fn ratio(numerator: f64, denominator: f64) -> Result<f64, &'static str> {
    if denominator == 0.0 {
        return Err("division by zero");
    }
    Ok(numerator / denominator)
}

pub fn label(name: String, active: bool) -> Result<String, &'static str> {
    Ok(format!("{name}: {active}"))
}

pub fn reverse(mut bytes: Vec<u8>) -> Result<Vec<u8>, &'static str> {
    bytes.reverse();
    Ok(bytes)
}

pub fn positive(number: f64) -> Result<bool, &'static str> {
    Ok(number > 0.0)
}
