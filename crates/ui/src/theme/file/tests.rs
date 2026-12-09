use super::*;

#[test]
fn interning_shares_one_copy_per_name() {
    let a = intern(&String::from("Some Font"));
    let b = intern(&String::from("Some Font"));
    assert!(std::ptr::eq(a, b));
    assert!(!std::ptr::eq(a, intern("Other Font")));
}
