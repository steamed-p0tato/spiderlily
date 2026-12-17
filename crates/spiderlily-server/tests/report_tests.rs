//! Engine-side report tests: the escalation log -> repeatable share contract.
//!
//! t1/t5 are the contract. m1/m5w are WRONG copies; each is asserted to FAIL
//! at least one contract assertion - if a wrong copy passes, the tests are
//! too weak and these tests fail loudly.

use spiderlily_server::report::repeatable_share;

fn fixture_rows() -> Vec<String> {
    // 7 queries: 3 normalize to one tuple, 3 to another, 1 singleton
    // => repeatable = 4, distinct clusters = 3 (the anti-test needs them unequal)
    vec![
        "where is my order".into(),
        "where is my order".into(),
        "WHERE is my order??".into(), // normalizes to the same tuple
        "how do I return an item".into(),
        "how do I return an item".into(),
        "how do i return an item".into(),
        "reset my password".into(),
    ]
}

#[test]
fn t1_repeatable_share_exact() {
    let r = repeatable_share(&fixture_rows());
    assert_eq!(r.total, 7);
    // repeatable = entries whose normalized tuple was already seen: 2 more
    // order asks + 2 more return asks = 4
    assert_eq!(r.repeatable, 4);
    assert!((r.share_pct - 57.14).abs() < 0.01);
}

#[test]
fn t5_empty_log_no_panic() {
    let r = repeatable_share(&[]);
    assert_eq!(r.total, 0);
    assert_eq!(r.repeatable, 0);
    assert_eq!(r.share_pct, 0.0);
}

// ---- anti-tests: wrong copies must fail the contract ----

#[test]
fn m1_clusters_instead_of_repeats_fails() {
    // WRONG: counts distinct clusters (3) as repeatable
    let wrong = 3usize;
    let right = repeatable_share(&fixture_rows()).repeatable;
    assert_ne!(wrong, right, "m1 wrong copy passed - tests too weak");
}

#[test]
fn m5w_zero_divide_nan_fails() {
    // WRONG: repeat/total with no empty guard yields NaN
    let (rep, total) = (0.0_f64, 0.0_f64);
    let wrong = rep / total; // NaN on purpose (built, not a literal)
    let right = repeatable_share(&[]).share_pct;
    assert!(!wrong.is_finite());
    assert!(right.is_finite() && right == 0.0, "m5w wrong copy passed");
}
