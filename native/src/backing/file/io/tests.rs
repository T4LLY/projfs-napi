use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

use super::*;

fn pending_completion() -> (
    Arc<PendingFileRead>,
    mpsc::Receiver<Result<FileData, BackingError>>,
) {
    let (tx, rx) = mpsc::channel();
    let completion = BackingCompletion::new(move |result| {
        tx.send(result).expect("deliver pending file read result");
    });
    (Arc::new(PendingFileRead::new(completion)), rx)
}

fn deferred_completion() -> (
    BackingCompletion<FileData>,
    mpsc::Receiver<Result<FileData, BackingError>>,
) {
    let (tx, rx) = mpsc::channel();
    (
        BackingCompletion::new(move |result| {
            tx.send(result).expect("deliver deferred file read result");
        }),
        rx,
    )
}

#[test]
fn executor_queue_saturation_fails_closed_as_unavailable() {
    let error = executor_submit_error(ExecutorSubmitError::QueueFull);
    assert_eq!(error.kind(), BackingErrorKind::Unavailable);
    assert_eq!(error.to_string(), "native file backing executor queue is full");
}

#[test]
fn native_file_queue_capacity_tracks_worker_count() {
    assert_eq!(native_file_queue_capacity(1), 1);
    assert_eq!(native_file_queue_capacity(8), 8);
}

#[test]
fn debug_read_cap_override_accepts_positive_mib_values() {
    assert_eq!(
        debug_mib_override(Some(OsString::from("4"))),
        Some(4 * 1024 * 1024)
    );
    assert_eq!(debug_mib_override(Some(OsString::from("0"))), None);
    assert_eq!(debug_mib_override(Some(OsString::from("invalid"))), None);
}

#[test]
fn debug_worker_count_override_requires_positive_integer() {
    assert_eq!(
        debug_worker_count_override(Some(OsString::from("3"))),
        Some(3)
    );
    assert_eq!(debug_worker_count_override(Some(OsString::from("0"))), None);
    assert_eq!(
        debug_worker_count_override(Some(OsString::from("invalid"))),
        None
    );
}

#[test]
fn retirement_discards_late_file_read_completion() {
    let (pending, result) = pending_completion();
    PendingFileRead::retirement(&pending).retire();

    pending.complete(Ok(FileData::new(vec![1, 2, 3])));

    assert!(result.recv_timeout(Duration::from_millis(20)).is_err());
}

#[test]
fn completion_that_wins_before_retirement_is_delivered_once() {
    let (pending, result) = pending_completion();

    pending.complete(Ok(FileData::new(vec![1])));
    PendingFileRead::retirement(&pending).retire();
    pending.complete(Ok(FileData::new(vec![2])));

    let data = result
        .recv_timeout(Duration::from_secs(1))
        .expect("first completion")
        .expect("successful file data");
    assert_eq!(data.as_slice(), &[1]);
    assert!(result.try_recv().is_err());
}

#[test]
fn retired_queued_read_is_discarded_before_local_io_starts() {
    let executor = BlockingExecutor::new_bounded(1, 2, "projfs-test-native-file")
        .expect("executor");
    let (worker_entered_tx, worker_entered_rx) = mpsc::channel();
    let (release_worker_tx, release_worker_rx) = mpsc::channel();
    executor
        .submit(move || {
            worker_entered_tx.send(()).expect("announce active worker");
            release_worker_rx.recv().expect("release active worker");
        })
        .expect("occupy worker");
    worker_entered_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("worker occupied");

    let read_started = Arc::new(AtomicBool::new(false));
    let worker_read_started = read_started.clone();
    let (completion, result) = deferred_completion();
    let dispatch = dispatch_deferred_read(&executor, completion, move || {
        worker_read_started.store(true, Ordering::SeqCst);
        Ok(FileData::new(vec![1]))
    });
    let BackingDispatch::Pending(Some(retirement)) = dispatch else {
        panic!("queued read must be pending");
    };

    let (sentinel_tx, sentinel_rx) = mpsc::channel();
    executor
        .submit(move || sentinel_tx.send(()).expect("announce sentinel"))
        .expect("queue sentinel behind read");

    retirement.retire();
    release_worker_tx.send(()).expect("release worker");
    sentinel_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("worker drained retired read");

    assert!(!read_started.load(Ordering::SeqCst));
    assert!(result.try_recv().is_err());
}

#[test]
fn retirement_during_running_read_discards_late_result() {
    let executor = BlockingExecutor::new_bounded(1, 1, "projfs-test-native-file")
        .expect("executor");
    let (read_entered_tx, read_entered_rx) = mpsc::channel();
    let (release_read_tx, release_read_rx) = mpsc::channel();
    let (completion, result) = deferred_completion();
    let dispatch = dispatch_deferred_read(&executor, completion, move || {
        read_entered_tx.send(()).expect("announce read start");
        release_read_rx.recv().expect("release read");
        Ok(FileData::new(vec![1, 2, 3]))
    });
    let BackingDispatch::Pending(Some(retirement)) = dispatch else {
        panic!("running read must be pending");
    };

    read_entered_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("read started");
    retirement.retire();
    release_read_tx.send(()).expect("release read");

    let (sentinel_tx, sentinel_rx) = mpsc::channel();
    executor
        .submit(move || sentinel_tx.send(()).expect("announce sentinel"))
        .expect("queue sentinel after read");
    sentinel_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("read worker completed");
    assert!(result.try_recv().is_err());
}

#[test]
fn saturated_read_queue_fails_dispatch_without_completion() {
    let executor = BlockingExecutor::new_bounded(1, 1, "projfs-test-native-file")
        .expect("executor");
    let (worker_entered_tx, worker_entered_rx) = mpsc::channel();
    let (release_worker_tx, release_worker_rx) = mpsc::channel();
    executor
        .submit(move || {
            worker_entered_tx.send(()).expect("announce active worker");
            release_worker_rx.recv().expect("release active worker");
        })
        .expect("occupy worker");
    worker_entered_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("worker occupied");
    executor.submit(|| {}).expect("fill waiting queue");

    let (completion, result) = deferred_completion();
    let dispatch = dispatch_deferred_read(&executor, completion, || {
        panic!("saturated read must never execute")
    });
    let BackingDispatch::Complete(Err(error)) = dispatch else {
        panic!("saturated read must fail inline");
    };
    assert_eq!(error.kind(), BackingErrorKind::Unavailable);
    assert_eq!(error.to_string(), "native file backing executor queue is full");
    assert!(result.try_recv().is_err());

    release_worker_tx.send(()).expect("release worker");
}

#[test]
fn panicking_read_completes_as_unavailable_and_lane_remains_usable() {
    let executor = BlockingExecutor::new_bounded(1, 1, "projfs-test-native-file")
        .expect("executor");
    let (completion, result) = deferred_completion();
    let dispatch = dispatch_deferred_read(&executor, completion, || {
        panic!("intentional native file read panic")
    });
    assert!(matches!(dispatch, BackingDispatch::Pending(Some(_))));

    let error = result
        .recv_timeout(Duration::from_secs(1))
        .expect("panic completion")
        .expect_err("panic must fail read");
    assert_eq!(error.kind(), BackingErrorKind::Unavailable);
    assert_eq!(error.to_string(), "native file backing read panicked");

    let (completion, result) = deferred_completion();
    let dispatch = dispatch_deferred_read(&executor, completion, || {
        Ok(FileData::new(vec![9]))
    });
    assert!(matches!(dispatch, BackingDispatch::Pending(Some(_))));
    let data = result
        .recv_timeout(Duration::from_secs(1))
        .expect("follow-up completion")
        .expect("follow-up read succeeds");
    assert_eq!(data.as_slice(), &[9]);
}
