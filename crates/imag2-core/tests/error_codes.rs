use imag2_core::{Error, ErrorKind};

macro_rules! code_test {
    ($name:ident, $kind:ident, $code:literal) => {
        #[test]
        fn $name() {
            let kind = ErrorKind::$kind;
            assert_eq!(kind.as_str(), $code);
            assert_eq!(kind.to_string(), $code);
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, concat!("\"", $code, "\""));
            assert_eq!(serde_json::from_str::<ErrorKind>(&json).unwrap(), kind);
            assert_eq!(Error::coded(kind, "diagnostic").kind(), kind);
        }
    };
}
code_test!(invalid_request, InvalidRequest, "invalid_request");
code_test!(source_unreadable, SourceUnreadable, "source_unreadable");
code_test!(
    unsupported_operation,
    UnsupportedOperation,
    "unsupported_operation"
);
code_test!(unsupported_policy, UnsupportedPolicy, "unsupported_policy");
code_test!(unsupported_format, UnsupportedFormat, "unsupported_format");
code_test!(budget_exceeded, BudgetExceeded, "budget_exceeded");
code_test!(output_conflict, OutputConflict, "output_conflict");
code_test!(
    backend_unavailable,
    BackendUnavailable,
    "backend_unavailable"
);
code_test!(
    verification_failed,
    VerificationFailed,
    "verification_failed"
);
code_test!(processing_failed, ProcessingFailed, "processing_failed");
code_test!(source_changed, SourceChanged, "source_changed");
code_test!(source_protected, SourceProtected, "source_protected");
code_test!(cancelled, Cancelled, "cancelled");
code_test!(io, Io, "io");
code_test!(json, Json, "json");
code_test!(backend_panic, BackendPanic, "backend_panic");
code_test!(collision_skip, CollisionSkip, "collision_skip");

#[test]
fn legacy_constructors_have_stable_defaults_and_context_preserves_explicit_errors() {
    assert_eq!(
        Error::Invalid("bad".into()).kind(),
        ErrorKind::InvalidRequest
    );
    assert_eq!(
        Error::Unavailable("absent".into()).kind(),
        ErrorKind::BackendUnavailable
    );
    assert_eq!(
        Error::Processing("failed".into()).kind(),
        ErrorKind::ProcessingFailed
    );
    assert_eq!(Error::Io(std::io::Error::other("io")).kind(), ErrorKind::Io);
    assert_eq!(
        Error::Json(serde_json::from_str::<u8>("bad").unwrap_err()).kind(),
        ErrorKind::Json
    );
    assert_eq!(
        Error::Cancelled
            .with_kind(ErrorKind::SourceUnreadable)
            .kind(),
        ErrorKind::Cancelled
    );
    assert_eq!(
        Error::coded(ErrorKind::BudgetExceeded, "budget")
            .with_kind(ErrorKind::SourceUnreadable)
            .kind(),
        ErrorKind::BudgetExceeded
    );
    assert_eq!(
        Error::Processing("header".into())
            .with_kind(ErrorKind::SourceUnreadable)
            .kind(),
        ErrorKind::SourceUnreadable
    );
    assert!(serde_json::from_str::<ErrorKind>("\"unknown_future_code\"").is_err());
}
