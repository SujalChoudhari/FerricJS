pub fn fib_fast(n: f64) -> Result<f64, String> {
    if n < 0.0 || !n.is_finite() {
        return Err("n must be a non-negative finite number".into());
    }
    let steps = n as u64;
    let (mut a, mut b) = (0u64, 1u64);
    for _ in 0..steps {
        let next = (a + b) % 1_000_000_007;
        a = b;
        b = next;
    }
    Ok(a as f64)
}

pub fn greet(name: String) -> Result<String, String> {
    Ok(format!("Hello from Rust FFI, {name}!"))
}
