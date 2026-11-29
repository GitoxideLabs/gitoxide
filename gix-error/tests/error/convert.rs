use gix_error::OptionExt;
use gix_error::{Error, ErrorExt, Exn, Result, ResultExt, ThreadResultExt, bail, message, not_found, validation};

#[test]
fn thread_results_convert_panics_at_the_call_site() -> gix_error::TestResult {
    let success: std::thread::Result<Result<_>> = Ok(Ok(42));
    assert_eq!(
        success.or_panic_error("worker")?,
        42,
        "a successful result passes through"
    );

    let worker_error: std::thread::Result<Result> = Ok(Err(validation("invalid input").raise()));
    let error = worker_error
        .or_panic_error("worker")
        .expect_err("a thread that returns an error still fails");
    assert!(error.is_validation(), "the worker error keeps its classification");
    assert_eq!(
        error.iter_errors().map(ToString::to_string).collect::<Vec<_>>(),
        ["invalid input"],
        "the worker error is not wrapped"
    );

    let panic_cases: [(std::thread::Result<Result>, &str); 3] = [
        (Err(Box::new("borrowed")), "worker panicked: borrowed"),
        (Err(Box::new(String::from("owned"))), "worker panicked: owned"),
        (Err(Box::new(42)), "worker panicked"),
    ];
    for (result, expected) in panic_cases {
        let line = line!() + 1;
        let error = result.or_panic_error("worker").expect_err("a panic becomes an error");
        let source = error
            .iter_errors_with_locations()
            .next()
            .expect("the panic conversion reports a message");
        assert_eq!(source.error().to_string(), expected, "only string payloads add detail");
        let location = source
            .location()
            .expect("the panic conversion records where it was called");
        assert_eq!(
            (location.file(), location.line()),
            (file!(), line),
            "the location is the call site"
        );
    }
    Ok(())
}

#[test]
fn public_error_round_trip_preserves_frames_and_native_sources() {
    let native = std::io::Error::new(std::io::ErrorKind::TimedOut, not_found("payload").with("id", 42));
    let err = Exn::raise_all(
        [
            native.raise_typed().erased(),
            validation("child").raise_typed().raise(message("branch")).erased(),
            message("nested leaf").raise_typed().into_error().raise_typed().erased(),
        ],
        message("root"),
    )
    .erased();
    let frames: Vec<_> = err
        .iter()
        .map(|frame| (frame.error().to_string(), frame.location()))
        .collect();
    let mut public = err.into_error();
    let before: Vec<_> = public
        .iter_errors_with_locations()
        .map(|source| (source.error().to_string(), source.location()))
        .collect();
    for _ in 0..2 {
        let err = public.into_exn();
        assert_eq!(
            err.iter()
                .map(|frame| (frame.error().to_string(), frame.location()))
                .collect::<Vec<_>>(),
            frames,
            "native sources never become explicit frames"
        );
        assert_eq!(
            err.downcast_any_ref::<std::io::Error>()
                .expect("the native error remains available")
                .kind(),
            std::io::ErrorKind::TimedOut,
            "concrete error types survive conversion in either representation"
        );
        assert!(err.can_retry(), "retry detection survives conversion");
        assert!(err.is_not_found(), "I/O payload classifications survive conversion");
        assert_eq!(err.metadata().count(), 1, "payload metadata is retained exactly once");
        assert_eq!(
            err.probable_cause().to_string(),
            "root",
            "the aggregate remains the probable cause"
        );
        public = err.into_error();
        assert_eq!(
            public
                .iter_errors_with_locations()
                .map(|source| (source.error().to_string(), source.location()))
                .collect::<Vec<_>>(),
            before,
            "round trips retain error order, native sources, and caller locations"
        );
    }
    let children: Vec<_> = public.into_exn().drain_children().collect();
    assert_eq!(
        children.len(),
        3,
        "explicit children can be rearranged after crossing the boundary"
    );
    assert_eq!(
        children[1].frame().children().len(),
        1,
        "nested frame relationships are retained"
    );
}

#[test]
fn bail_with_public_context_preserves_diagnostics() {
    fn fail(cause: impl std::error::Error + Send + Sync + 'static) -> Result {
        bail!(cause.and_raise(message("could not read configuration").with("path", "config")));
    }

    let native = || std::io::Error::new(std::io::ErrorKind::NotFound, validation("invalid input"));
    for error in [fail(native()), fail(native().raise())] {
        let error = error.expect_err("bail returns the contextualized failure");
        assert!(
            error
                .to_string()
                .starts_with(r#"could not read configuration, path="config""#),
            "the new context remains the top-level diagnostic in either reporting mode"
        );
        assert!(error.is_not_found(), "the I/O classification is retained");
        assert!(error.is_validation(), "the I/O payload classification is retained");
        assert_eq!(error.metadata().count(), 1, "context metadata is retained exactly once");
        assert_eq!(
            error
                .downcast_any_ref::<std::io::Error>()
                .expect("the original I/O error remains available for recovery")
                .kind(),
            std::io::ErrorKind::NotFound,
            "adding context preserves the concrete cause"
        );
        assert_eq!(
            error.probable_cause().to_string(),
            "invalid input",
            "the original payload remains the probable cause"
        );
    }
}

#[test]
fn concrete_public_error_retains_its_source() {
    let err = gix_error::Error::from_error(crate::ErrorWithSource("outer", validation("inner")));
    let err = err.into_exn();
    assert!(
        err.frame().children().is_empty(),
        "native sources stay borrowed from their owner"
    );
    assert!(
        err.downcast_any_ref::<crate::ErrorWithSource>().is_some(),
        "the concrete outer error is retained"
    );
    assert_eq!(
        err.probable_cause().to_string(),
        "inner",
        "the native source remains the probable cause"
    );
}

#[test]
fn standard_sources_survive_wrapping_public_errors() {
    let failed: Result = Err(message("checksum mismatch").raise_typed().into());
    let err = failed
        .or_raise_typed(|| message("verification failed"))
        .expect_err("verification retains the failed checksum")
        .into_error();
    let failed: Result = Err(err);
    let err = Error::from_error(
        failed
            .or_erased()
            .expect_err("internal erasure retains the failure")
            .into_error(),
    );
    let source = std::error::Error::source(&err).expect("standard error chains cross public error wrappers");
    assert!(
        source.to_string().starts_with("checksum mismatch"),
        "the original cause remains visible through native source traversal"
    );
    assert!(source.source().is_none(), "the cause is not duplicated");
}

#[cfg(any(feature = "tree-error", not(feature = "auto-chain-error")))]
#[test]
fn adding_context_reuses_public_error_frames() {
    for add_context in [
        |error: Error| error.and_raise_typed(message("context")).erased(),
        |error: Error| {
            Err::<(), _>(error)
                .or_raise_typed(|| message("context"))
                .expect_err("the failed result gains context")
                .erased()
        },
        |error: Error| {
            Err::<(), _>(error)
                .or_raise_erased(|| message("context"))
                .expect_err("the failed result gains erased context")
        },
    ] {
        let native = crate::ErrorWithSource("native", not_found("missing").with("path", "HEAD"));
        let original = native
            .raise_typed()
            .chain(validation("invalid").with_input(b"bad".as_slice()))
            .raise(message("aggregate").with("operation", "read"));
        let original_error = std::ptr::from_ref(original.error());
        let frames: Vec<_> = original
            .iter()
            .map(|frame| (frame.error().to_string(), frame.location()))
            .collect();

        let error = add_context(original.into_error());
        assert_eq!(
            error.frame().location().file(),
            file!(),
            "the new context records its caller, not a shared helper"
        );
        let child = &error.frame().children()[0];
        assert!(
            std::ptr::eq(
                child
                    .error()
                    .downcast_ref::<gix_error::Message>()
                    .expect("the original root is stored directly"),
                original_error,
            ),
            "adding context keeps the original diagnostic allocation"
        );
        assert_eq!(
            child
                .iter_frames()
                .map(|frame| (frame.error().to_string(), frame.location()))
                .collect::<Vec<_>>(),
            frames,
            "all explicit frames keep their order and original caller locations"
        );
        assert_eq!(
            child.children()[0].children().len(),
            1,
            "the original branch is retained"
        );
        assert!(
            error.downcast_any_ref::<crate::ErrorWithSource>().is_some(),
            "native recovery errors remain accessible"
        );
        assert!(
            error.is_not_found() && error.is_validation(),
            "native and explicit causes retain their classifications"
        );
        assert_eq!(
            error.metadata().count(),
            3,
            "each original metadata dictionary is retained once"
        );
        assert_eq!(
            error.probable_cause().to_string(),
            "native",
            "cause selection stops at the original branch"
        );
    }
}

#[cfg(any(feature = "tree-error", not(feature = "auto-chain-error")))]
#[test]
fn erasing_public_errors_reuses_their_frames() {
    for erase in [
        |error: Error| error.raise_erased(),
        |error: Error| {
            Err::<(), _>(error)
                .or_erased()
                .expect_err("the failed result is erased")
        },
        |error: Error| {
            None::<()>
                .ok_or_raise_erased(|| error)
                .expect_err("the missing value raises the existing error")
        },
        Error::into_exn,
    ] {
        let original = validation("invalid").with_input(b"bad".as_slice()).raise_typed();
        let frame = std::ptr::from_ref(original.frame());
        let location = original.frame().location();
        let error = erase(original.into_error());
        assert!(
            std::ptr::eq(error.frame(), frame),
            "erasure reuses the owned frame allocation"
        );
        assert_eq!(
            error.frame().location(),
            location,
            "erasure preserves the original raise site"
        );
        assert!(
            error.frame().error().is::<gix_error::Message>(),
            "erasure does not introduce an Error wrapper"
        );
        assert!(error.is_validation(), "the original classification is retained");
        assert_eq!(error.metadata().count(), 1, "the original metadata is retained once");
        assert_eq!(
            error.error().to_string(),
            error.frame().error().to_string(),
            "the erased typed accessor remains valid"
        );
    }
}

#[test]
fn raising_a_public_error_with_its_type_keeps_the_wrapper() {
    let error = validation("invalid").raise_typed().into_error();
    let raised: Exn<Error> = error.raise_typed();
    assert!(
        raised.frame().error().is::<Error>(),
        "typed construction keeps the promised Error payload"
    );
    assert!(
        raised.error().is_validation(),
        "the typed accessor retains the original error"
    );
}

#[test]
fn public_helpers_are_lazy_and_keep_the_original_cause() -> gix_error::TestResult {
    let calls = std::cell::Cell::new(0);
    let context = || {
        calls.set(calls.get() + 1);
        message("context").with("operation", "read")
    };
    let present: Result<_> = Some(42).ok_or_raise(context);
    let success: Result<_> = Ok::<_, std::io::Error>(42).or_raise(context);
    assert_eq!(present?, success?, "successful helpers preserve the value");
    let success: Result<_> = Ok::<_, Exn>(42).or_raise(context);
    assert_eq!(success?, 42, "successful exception results preserve the value too");
    assert_eq!(calls.get(), 0, "success does not construct context");

    let line = line!() + 1;
    let original: Error = not_found("missing").raise();
    let source_location = original
        .iter_errors_with_locations()
        .next()
        .expect("the root exists")
        .location();
    assert_eq!(source_location.expect("raising records the caller").line(), line);
    let context_line = line!() + 1;
    let failed: Result<()> = Err(original).or_raise(context);
    let absent: Result<()> = None.ok_or_raise(context);
    assert!(absent.is_err(), "a missing value raises the supplied error");
    assert_eq!(calls.get(), 2, "each failure constructs context exactly once");
    let error = failed.expect_err("the failure is retained");
    assert!(error.is_not_found(), "context retains the original classification");
    assert_eq!(error.metadata().count(), 1, "context metadata is added once");
    let sources: Vec<_> = error.iter_errors_with_locations().collect();
    let cause = if cfg!(all(feature = "auto-chain-error", not(feature = "tree-error"))) {
        assert_eq!(sources.len(), 3, "chain mode retains its existing Error wrapper");
        assert!(sources[1].error().is::<Error>(), "the wrapper owns the existing chain");
        sources[2]
    } else {
        assert_eq!(
            sources.len(),
            2,
            "tree mode reuses the original cause without a wrapper"
        );
        sources[1]
    };
    assert_eq!(
        sources[0].location().expect("context records the caller").line(),
        context_line
    );
    assert_eq!(cause.location(), source_location, "the cause keeps its raise site");

    let typed: gix_error::ExnMessageResult = Err(not_found("missing").raise_typed()).or_raise_typed(context);
    let converted: Result = typed.or_error();
    assert!(
        converted.expect_err("the typed failure is retained").is_not_found(),
        "conversion retains classification"
    );
    let raised: Error = not_found("missing").and_raise(context());
    assert!(raised.is_not_found(), "standalone context retains its cause too");
    let line = line!() + 1;
    let native: Result<()> = Err(std::io::Error::from(std::io::ErrorKind::NotFound)).or_error();
    let error = native.expect_err("the I/O failure is retained");
    let source = error
        .iter_errors_with_locations()
        .next()
        .expect("the native error is present");
    assert_eq!(source.location().expect("conversion records the caller").line(), line);
    assert!(
        source.error().is::<std::io::Error>(),
        "conversion keeps the native error type"
    );
    Ok(())
}

#[test]
fn native_source_flattening_is_linear() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[derive(Debug)]
    struct NativeError {
        source: Option<Box<NativeError>>,
        calls: Arc<AtomicUsize>,
    }

    impl std::fmt::Display for NativeError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("native error")
        }
    }

    impl std::error::Error for NativeError {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.source.as_deref().map(|source| source as _)
        }
    }

    let measurements = [16, 32, 64].map(|len| {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut native = NativeError {
            source: None,
            calls: Arc::clone(&calls),
        };
        for _ in 1..len {
            native = NativeError {
                source: Some(Box::new(native)),
                calls: Arc::clone(&calls),
            };
        }

        let chain = native.raise_typed().into_chain();
        let source_calls = calls.load(Ordering::Relaxed);
        let root: &dyn std::error::Error = &chain;
        assert_eq!(
            std::iter::successors(Some(root), |error| error.source()).count(),
            len,
            "flattening retains every native error"
        );
        eprintln!("{len} native errors: {source_calls} source() calls during flattening");
        (len, source_calls)
    });

    // Allow a small constant number of source lookups per native error.
    for (len, calls) in measurements {
        assert!(
            calls <= 4 * len,
            "flattening {len} native errors used {calls} source() calls; expected at most {} for linear work",
            4 * len
        );
    }
}

#[test]
fn message_conversions_capture_the_caller() {
    fn assert_location(error: Error, line: u32) {
        let source = error
            .iter_errors_with_locations()
            .next()
            .expect("the message is present");
        let location = source.location().expect("conversion captures the caller");
        assert_eq!(location.file(), file!(), "conversion records the caller's file");
        assert_eq!(location.line(), line, "conversion records the caller's line");
        assert!(
            error.is_validation(),
            "conversion preserves the message's classification"
        );
    }

    let line = line!() + 1;
    let direct = Error::from(validation("direct conversion"));
    assert_location(direct, line);

    let line = line!() + 1;
    let into: Error = validation("into conversion").into();
    assert_location(into, line);

    let line = line!() + 2;
    fn propagate() -> Result {
        Err(validation("question mark conversion"))?;
        Ok(())
    }
    assert_location(propagate().expect_err("the message is propagated"), line);

    #[track_caller]
    fn tracked_helper() -> Error {
        validation("tracked helper").into()
    }
    let line = line!() + 1;
    let forwarded = tracked_helper();
    assert_location(forwarded, line);

    let line = line!() + 2;
    let mapped = Err::<(), _>(validation("closure conversion"))
        .map_err(|message| message.raise())
        .expect_err("the message is raised in the closure");
    assert_location(mapped, line);
}

#[test]
#[expect(
    clippy::unnecessary_map_on_constructor,
    reason = "map_err deliberately exercises conversion through a function pointer for caller tracking"
)]
fn exception_conversions_preserve_original_caller_locations() {
    fn propagate<E: std::error::Error + Send + Sync + 'static>(exception: Exn<E>) -> Result {
        Err(exception)?;
        Ok(())
    }

    fn check<E: std::error::Error + Send + Sync + 'static>(make_exception: impl Fn() -> Exn<E>) {
        for convert in [
            Error::from,
            Into::into,
            |exception| propagate(exception).expect_err("the exception is propagated"),
            |exception| {
                Err::<(), _>(exception)
                    .map_err(Error::from)
                    .expect_err("the exception is converted through a function pointer")
            },
        ] {
            let exception = make_exception();
            let before: Vec<_> = exception
                .iter()
                .map(|frame| (frame.error().to_string(), Some(frame.location())))
                .collect();
            let error = convert(exception);
            assert_eq!(
                error
                    .iter_errors_with_locations()
                    .map(|source| (source.error().to_string(), source.location()))
                    .collect::<Vec<_>>(),
                before,
                "conversion preserves every original diagnostic and raise site"
            );
        }
    }

    let make_exception = || message("cause").raise_typed().raise(validation("context"));
    check(make_exception);
    check(|| make_exception().erased());
}

#[test]
fn standard_sources_retain_explicit_contexts_and_the_typed_actual_diagnostic() {
    use gix_error::{Class, ClassificationMarker};

    type Actual = crate::ErrorWithSource<ClassificationMarker>;
    let make_exception = || {
        crate::ErrorWithSource("actual content", ClassificationMarker::CONFLICT)
            .raise_typed()
            .raise(message("expected content"))
            .raise(message("edit failed"))
            .raise(message("operation failed").with("operation", "compare"))
    };
    let expected = [
        "operation failed, operation=\"compare\"",
        "edit failed",
        "expected content",
        "actual content",
        "Conflict",
    ];
    let expected = if cfg!(all(feature = "auto-chain-error", not(feature = "tree-error"))) {
        &expected[..4]
    } else {
        &expected[..]
    };
    for error in [
        make_exception().into_error(),
        make_exception().erased().into_error(),
        Error::from_boxed(Box::new(make_exception().into_error())),
        make_exception().into_error().into_exn().into_error(),
    ] {
        let root: &dyn std::error::Error = &error;
        let sources = std::iter::successors(Some(root), |error| error.source()).collect::<Vec<_>>();
        assert_eq!(
            sources
                .iter()
                .map(|error| without_source_location(error.to_string()))
                .collect::<Vec<_>>(),
            expected,
            "standard traversal retains every diagnostic, skipping classification markers in chain mode"
        );
        for (source, expected) in sources[1..].iter().zip(&expected[1..]) {
            assert_eq!(
                format!("{source:#}"),
                *expected,
                "alternate source Display formats only the current diagnostic, not its descendants"
            );
        }
        let actual = error
            .downcast_any_ref::<Actual>()
            .expect("the typed actual diagnostic survives");
        let classification = error.classify().next().expect("the conflict remains classified");
        assert_eq!(
            classification.class(),
            Class::Conflict,
            "the intrinsic recovery class is unchanged"
        );
        assert!(
            std::ptr::eq(
                classification
                    .error()
                    .downcast_ref::<Actual>()
                    .expect("the typed classification subject"),
                actual
            ),
            "classification identifies the original actual diagnostic, not a source wrapper"
        );
        assert!(
            std::ptr::eq(
                error
                    .probable_cause()
                    .downcast_ref::<Actual>()
                    .expect("the typed probable cause"),
                actual
            ),
            "source interoperability does not change probable-cause identity"
        );
        assert_eq!(error.metadata().count(), 1, "context metadata is retained exactly once");
        #[cfg(any(feature = "tree-error", not(feature = "auto-chain-error")))]
        {
            assert!(sources[3].is::<Actual>(), "explicit leaves remain raw concrete sources");
            let borrowed = gix_error::classify(sources[1])
                .next()
                .expect("a borrowed source boundary remains classified");
            assert!(
                std::ptr::eq(
                    borrowed
                        .error()
                        .downcast_ref::<Actual>()
                        .expect("the borrowed typed subject"),
                    actual
                ),
                "classifying a standard source boundary preserves the original subject"
            );
        }
    }
}

#[cfg(feature = "anyhow")]
#[test]
fn anyhow_wrapping_public_errors_retains_the_deepest_actual_diagnostic() {
    let make_public = || {
        message("actual content")
            .and_raise(message("expected content"))
            .and_raise(message("edit failed"))
            .and_raise(message("operation failed"))
    };
    for public in [make_public(), Error::from_error(make_public())] {
        let error = anyhow::Error::new(public);
        assert!(
            error.downcast_ref::<Error>().is_some(),
            "anyhow retains the public error boundary"
        );
        assert_eq!(
            error
                .chain()
                .map(|error| without_source_location(error.to_string()))
                .collect::<Vec<_>>(),
            ["operation failed", "edit failed", "expected content", "actual content"],
            "anyhow traverses the public error through every explicit context to the deepest diagnostic"
        );
        for report in [format!("{error:?}"), format!("{error:#}")] {
            for diagnostic in ["operation failed", "edit failed", "expected content", "actual content"] {
                assert_eq!(
                    report.matches(diagnostic).count(),
                    1,
                    "standard reports emit each diagnostic once: {report}"
                );
            }
        }
    }
}

#[cfg(any(feature = "tree-error", not(feature = "auto-chain-error")))]
#[test]
fn tree_sources_preserve_native_precedence_and_raw_native_leaf_access() {
    let error = crate::ErrorWithSource("native root", not_found("native leaf"))
        .raise_typed()
        .chain(validation("explicit sibling"))
        .raise(message("outer context"))
        .into_error();
    insta::assert_debug_snapshot!(error, "fairly straightforward when visualised like this", @"
    outer context

    Caused by:
        0: native root
        ├─0: native leaf
        └─1: explicit sibling
    ");
    let boundary = std::error::Error::source(&error).expect("the explicit nonleaf source is retained");
    assert_eq!(
        boundary.to_string(),
        "native root",
        "a source boundary displays only its diagnostic"
    );
    assert_eq!(
        format!("{boundary:#}"),
        "native root",
        "alternate Display does not expand the subtree"
    );
    let leaf = boundary
        .source()
        .expect("native sources take precedence over explicit children");
    assert_eq!(
        leaf.downcast_ref::<gix_error::Message>()
            .expect("the native leaf retains its concrete type")
            .message,
        "native leaf",
        "standard traversal still chooses the native source"
    );
    assert!(
        leaf.source().is_none(),
        "standard traversal does not append explicit siblings to the native chain"
    );
    assert!(
        error.is_not_found() && error.is_validation(),
        "typed inspection still visits both branches"
    );
    assert_eq!(
        gix_error::classify(boundary)
            .map(|item| item.error().to_string())
            .collect::<Vec<_>>(),
        ["native leaf", "explicit sibling"],
        "classification expands the complete source boundary without losing concrete subjects"
    );
}

fn without_source_location(diagnostic: String) -> String {
    diagnostic
        .split(", at ")
        .next()
        .expect("every source has a diagnostic")
        .to_owned()
}
