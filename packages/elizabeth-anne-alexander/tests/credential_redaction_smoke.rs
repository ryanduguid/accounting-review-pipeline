use elizabeth_anne_alexander::redact;

#[test]
fn non_test_build_redacts_credentials() {
    redact::begin();
    let sample = concat!("token=", "x9k2m7p4q8w3n5v6");
    let cleaned = redact::credentials(sample);
    assert_eq!(cleaned, "token=[REDACTED credential 1]");
    assert_eq!(redact::take(), 1);
}
