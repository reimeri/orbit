//! Run normally with Cargo and under Memcheck with `just test-quickjs-memory`.
//! A successful process exit alone cannot detect the original use-after-free.
use orbit_core::{
    CancellationToken,
    code_mode::{CodeMode, Event},
    shell::Shell,
};
use std::sync::Arc;

#[test]
fn cancelled_code_mode_cell_finishes_teardown_and_allows_the_next_cell() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (entered, ready) = std::sync::mpsc::channel();
    let mode = CodeMode::new(
        Arc::new(Shell::with_runtime(
            std::env::temp_dir(),
            runtime.handle().clone(),
        )),
        Arc::new(move |event| {
            if let Event::Notification { .. } = event {
                entered.send(()).unwrap();
            }
            Ok(())
        }),
    );
    let cancel = CancellationToken::new();
    let running = mode
        .exec_output(
            "await yield_control();\n\
             Promise.resolve().then(() => notify('suspended'));\n\
             await new Promise(resolve => { globalThis.keepAlive = resolve; });",
            "pending",
            &cancel,
        )
        .unwrap();
    // The queued microtask runs after module evaluation installs its reactions;
    // unlike sleeping, this cannot cancel before the pending await is reached.
    ready.recv().unwrap();
    let result = mode
        .wait_output(
            &serde_json::json!({
                "cell_id": running.cell_id.unwrap(),
                "terminate": true,
                "yield_time_ms": 10000,
            })
            .to_string(),
            &cancel,
        )
        .unwrap();
    assert!(result.failed);
    let next = mode
        .exec_output(
            "await Promise.resolve(); text('recovered');",
            "next",
            &cancel,
        )
        .unwrap();
    assert!(!next.failed);
    assert!(next.summary().contains("recovered"));
}
