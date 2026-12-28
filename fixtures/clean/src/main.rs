//! Sample Rust fixture for the clean audit case.
fn main() {
    let values = [1, 2, 3];
    let total: i32 = values.iter().sum();
    println!("total = {total}");
}
