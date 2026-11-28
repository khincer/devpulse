use devpulse_core::SecretRedactor;

#[test]
fn redacts_every_literal_occurrence_without_expanding_regex_syntax() {
    let redactor = SecretRedactor::new(["a[π]*".into(), String::new()]);
    assert_eq!(
        redactor.redact("token a[π]* / a[π]* / apple"),
        "token [REDACTED] / [REDACTED] / apple"
    );
}

#[test]
fn overlapping_values_and_self_overlap_never_leave_a_partial_secret() {
    let redactor = SecretRedactor::new(["abc".into(), "cdef".into(), "aba".into()]);
    assert_eq!(redactor.redact("abcdef / ababa"), "[REDACTED] / [REDACTED]");
}

#[test]
fn exact_multiline_values_are_redacted_before_splitting_the_message() {
    let redactor = SecretRedactor::new(["private\r\nvalue".into()]);
    assert_eq!(
        redactor.redact("before\r\nprivate\r\nvalue\r\nafter"),
        "before\r\n[REDACTED]\r\nafter"
    );
}

#[test]
fn replacement_text_is_not_scanned_again() {
    let redactor = SecretRedactor::new(["first".into(), "REDACTED".into()]);
    assert_eq!(
        redactor.redact("firstfirst REDACTED"),
        "[REDACTED][REDACTED] [REDACTED]"
    );
}

#[test]
fn debug_format_does_not_expose_stored_secrets() {
    let redactor = SecretRedactor::new(["hidden-demo-value".into()]);
    assert!(!format!("{redactor:?} {redactor:#?}").contains("hidden-demo-value"));
}
