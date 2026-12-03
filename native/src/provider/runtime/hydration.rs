use std::{collections::VecDeque, ffi::OsString, sync::Arc};

use crate::{
    backing::{
        BackingCompletion, BackingDispatch, BackingError, BackingSource, FileData,
        FileReadAdmission, FileReadRequest,
    },
    namespace::{EntryKind, HydrationChunk, HydrationError, HydrationPlan, PlaceholderInfo},
    windows::{
        GuidValue, HResult, VirtualizationContextRef, ERROR_FILE_NOT_FOUND,
        ERROR_INVALID_PARAMETER, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, S_OK,
    },
};

use super::{backing_error, native_error};
use crate::provider::{
    cancellation::CancellationToken,
    requests::{CommandCoordinator, RequestId},
};

#[derive(Clone)]
pub(super) struct HydrationRuntime {
    backing: Arc<dyn BackingSource>,
    commands: Arc<CommandCoordinator>,
}

impl HydrationRuntime {
    pub(super) fn new(backing: Arc<dyn BackingSource>, commands: Arc<CommandCoordinator>) -> Self {
        Self { backing, commands }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn continue_after_placeholder_inline(
        self: Arc<Self>,
        request_id: RequestId,
        cancellation: CancellationToken,
        context: VirtualizationContextRef,
        data_stream_id: GuidValue,
        path: OsString,
        byte_offset: u64,
        length: u32,
        write_alignment: u32,
        result: Result<Option<PlaceholderInfo>, BackingError>,
    ) -> HResult {
        let operation = match self.prepare_operation(
            request_id,
            cancellation,
            context,
            data_stream_id,
            path,
            byte_offset,
            length,
            write_alignment,
            result,
        ) {
            Ok(operation) => operation,
            Err(error) => return error,
        };
        operation.run_inline()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn continue_after_placeholder_async(
        self: Arc<Self>,
        request_id: RequestId,
        cancellation: CancellationToken,
        context: VirtualizationContextRef,
        data_stream_id: GuidValue,
        path: OsString,
        byte_offset: u64,
        length: u32,
        write_alignment: u32,
        result: Result<Option<PlaceholderInfo>, BackingError>,
    ) {
        match self.prepare_operation(
            request_id,
            cancellation,
            context,
            data_stream_id,
            path,
            byte_offset,
            length,
            write_alignment,
            result,
        ) {
            Ok(operation) => operation.run_async(),
            Err(error) => {
                let _ = self.commands.complete(request_id, error);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_operation(
        self: &Arc<Self>,
        request_id: RequestId,
        cancellation: CancellationToken,
        context: VirtualizationContextRef,
        data_stream_id: GuidValue,
        path: OsString,
        byte_offset: u64,
        length: u32,
        write_alignment: u32,
        result: Result<Option<PlaceholderInfo>, BackingError>,
    ) -> Result<HydrationOperation, HResult> {
        let placeholder = match result {
            Ok(Some(value)) => value,
            Ok(None) => return Err(HResult::from_win32(ERROR_FILE_NOT_FOUND)),
            Err(error) => return Err(backing_error(error)),
        };
        if placeholder.metadata().kind() != EntryKind::File || placeholder.extended_info().is_some()
        {
            return Err(HResult::from_win32(ERROR_INVALID_PARAMETER));
        }
        let plan = HydrationPlan::new(
            byte_offset,
            length,
            placeholder.metadata().file_size(),
            write_alignment,
        )
        .map_err(|_| HResult::from_win32(ERROR_INVALID_PARAMETER))?;
        let max_write_length = self.backing.max_file_read_length().max(write_alignment);
        let chunks = plan
            .chunks(max_write_length)
            .map_err(|_| HResult::from_win32(ERROR_INVALID_PARAMETER))?
            .collect();

        Ok(HydrationOperation {
            runtime: self.clone(),
            request_id,
            cancellation,
            context,
            data_stream_id,
            path,
            chunks: Arc::new(chunks),
            next_chunk_index: 0,
            next_read_admission: FileReadAdmission::New,
        })
    }
}

#[derive(Clone)]
struct HydrationOperation {
    runtime: Arc<HydrationRuntime>,
    request_id: RequestId,
    cancellation: CancellationToken,
    context: VirtualizationContextRef,
    data_stream_id: GuidValue,
    path: OsString,
    chunks: Arc<VecDeque<HydrationChunk>>,
    next_chunk_index: usize,
    next_read_admission: FileReadAdmission,
}

impl HydrationOperation {
    fn run_inline(mut self) -> HResult {
        loop {
            if self.cancellation.is_cancelled() {
                return HResult::from_win32(ERROR_OPERATION_ABORTED);
            }
            let Some(chunk) = self.next_chunk() else {
                return HResult::new(S_OK);
            };
            let stage = self.next_chunk_index;
            if !self
                .runtime
                .commands
                .begin_backing_stage(self.request_id, stage)
            {
                return HResult::from_win32(ERROR_OPERATION_ABORTED);
            }
            let request = self.next_file_read_request(chunk);
            let continuation = self.clone();
            let completion = BackingCompletion::new(move |result| {
                continuation.finish_chunk_async(chunk, result);
            });
            match self.runtime.backing.read_file(request, completion) {
                BackingDispatch::Complete(result) => {
                    let data = match validate_file_data(chunk, result) {
                        Ok(data) => data,
                        Err(error) => return error,
                    };
                    if let Err(error) =
                        write_file_data(self.context, self.data_stream_id, chunk, &data)
                    {
                        return error;
                    }
                }
                BackingDispatch::Pending(retirement) => {
                    self.runtime.commands.replace_backing_retirement_for_stage(
                        self.request_id,
                        stage,
                        retirement,
                    );
                    return HResult::from_win32(ERROR_IO_PENDING);
                }
            }
        }
    }

    fn run_async(mut self) {
        loop {
            if self.cancellation.is_cancelled() {
                let _ = self.runtime.commands.complete(
                    self.request_id,
                    HResult::from_win32(ERROR_OPERATION_ABORTED),
                );
                return;
            }
            let Some(chunk) = self.next_chunk() else {
                let _ = self
                    .runtime
                    .commands
                    .complete(self.request_id, HResult::new(S_OK));
                return;
            };
            let stage = self.next_chunk_index;
            if !self
                .runtime
                .commands
                .begin_backing_stage(self.request_id, stage)
            {
                return;
            }
            let request = self.next_file_read_request(chunk);
            let continuation = self.clone();
            let completion = BackingCompletion::new(move |result| {
                continuation.finish_chunk_async(chunk, result);
            });
            match self.runtime.backing.read_file(request, completion) {
                BackingDispatch::Complete(result) => {
                    let data = match validate_file_data(chunk, result) {
                        Ok(data) => data,
                        Err(error) => {
                            let _ = self.runtime.commands.complete(self.request_id, error);
                            return;
                        }
                    };
                    if !self.write_async_chunk(chunk, &data) {
                        return;
                    }
                }
                BackingDispatch::Pending(retirement) => {
                    self.runtime.commands.replace_backing_retirement_for_stage(
                        self.request_id,
                        stage,
                        retirement,
                    );
                    return;
                }
            }
        }
    }

    fn next_file_read_request(&mut self, chunk: HydrationChunk) -> FileReadRequest {
        let admission = self.next_read_admission;
        self.next_read_admission = FileReadAdmission::Continuation;
        FileReadRequest::new(self.path.clone(), chunk.byte_offset(), chunk.length())
            .with_admission(admission)
    }

    fn next_chunk(&mut self) -> Option<HydrationChunk> {
        let chunk = self.chunks.get(self.next_chunk_index).copied()?;
        self.next_chunk_index += 1;
        Some(chunk)
    }

    fn finish_chunk_async(self, chunk: HydrationChunk, result: Result<FileData, BackingError>) {
        let data = match validate_file_data(chunk, result) {
            Ok(data) => data,
            Err(error) => {
                let _ = self.runtime.commands.complete(self.request_id, error);
                return;
            }
        };
        if !self.write_async_chunk(chunk, &data) {
            return;
        }
        self.run_async();
    }

    fn write_async_chunk(&self, chunk: HydrationChunk, data: &FileData) -> bool {
        match self
            .runtime
            .commands
            .with_pending_native(self.request_id, |context| {
                write_file_data(context, self.data_stream_id, chunk, data)
            }) {
            None => false,
            Some((Ok(()), remains_pending)) => remains_pending,
            Some((Err(error), remains_pending)) => {
                if remains_pending {
                    let _ = self.runtime.commands.complete(self.request_id, error);
                }
                false
            }
        }
    }
}

fn validate_file_data(
    chunk: HydrationChunk,
    result: Result<FileData, BackingError>,
) -> Result<FileData, HResult> {
    let data = result.map_err(backing_error)?;
    if data.as_slice().len() != chunk.length() as usize {
        return Err(HResult::from_win32(ERROR_INVALID_PARAMETER));
    }
    Ok(data)
}

fn write_file_data(
    context: VirtualizationContextRef,
    data_stream_id: GuidValue,
    chunk: HydrationChunk,
    data: &FileData,
) -> Result<(), HResult> {
    let mut buffer = chunk
        .allocate_buffer(context)
        .map_err(hydration_error_hresult)?;
    buffer.as_mut_slice().copy_from_slice(data.as_slice());
    chunk
        .write_buffer(context, data_stream_id, &buffer)
        .map_err(hydration_error_hresult)
}

fn hydration_error_hresult(error: HydrationError) -> HResult {
    match error {
        HydrationError::Native(error) => native_error(error),
        HydrationError::ZeroWriteAlignment
        | HydrationError::RequestedRangeOverflow
        | HydrationError::RequestedRangePastEnd { .. }
        | HydrationError::ZeroChunkLimit
        | HydrationError::ChunkLimitBelowAlignment { .. }
        | HydrationError::BufferLengthMismatch { .. } => {
            HResult::from_win32(ERROR_INVALID_PARAMETER)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backing::{DirectoryEnumerationRequest, PlaceholderRequest},
        namespace::{EntryMetadata, NamespaceEntry},
        windows::{CallbackData, CommandCallbacks, PlaceholderVersion},
    };

    struct ChunkedBacking;

    impl BackingSource for ChunkedBacking {
        fn max_file_read_length(&self) -> u32 {
            4096
        }

        fn get_placeholder(
            &self,
            _request: PlaceholderRequest,
            _completion: BackingCompletion<Option<PlaceholderInfo>>,
        ) -> BackingDispatch<Option<PlaceholderInfo>> {
            unreachable!("hydration admission test does not dispatch placeholder lookup")
        }

        fn enumerate_directory(
            &self,
            _request: DirectoryEnumerationRequest,
            _completion: BackingCompletion<Vec<NamespaceEntry>>,
        ) -> BackingDispatch<Vec<NamespaceEntry>> {
            unreachable!("hydration admission test does not enumerate")
        }

        fn read_file(
            &self,
            _request: FileReadRequest,
            _completion: BackingCompletion<FileData>,
        ) -> BackingDispatch<FileData> {
            unreachable!("hydration admission test inspects requests before dispatch")
        }
    }

    #[test]
    fn hydration_operation_clones_share_chunk_storage() {
        let commands = Arc::new(CommandCoordinator::default());
        assert!(CommandCallbacks::callback_started(commands.as_ref(), 69));
        let command = commands
            .register_async(CallbackData::for_test(69))
            .expect("register hydration command");
        let runtime = Arc::new(HydrationRuntime::new(Arc::new(ChunkedBacking), commands));
        let metadata =
            EntryMetadata::new(EntryKind::File, 8192, 0, 0, 0, 0, 0).expect("file metadata");
        let placeholder =
            PlaceholderInfo::new(metadata, PlaceholderVersion::new([0; 128], [0; 128]));
        let operation = runtime
            .prepare_operation(
                command.request_id(),
                command.cancellation(),
                VirtualizationContextRef::for_test(),
                GuidValue::from_u128(1),
                OsString::from("file.bin"),
                0,
                8192,
                4096,
                Ok(Some(placeholder)),
            )
            .expect("prepare hydration");

        let (chunks, _) = operation.chunks.as_slices();
        assert!(!chunks.is_empty(), "expected a non-empty first chunk slice");
        assert!(chunks.len() >= 2, "expected at least two hydration chunks");
        let cloned = operation.clone();
        let (cloned_chunks, _) = cloned.chunks.as_slices();
        assert!(
            !cloned_chunks.is_empty(),
            "clone must retain remaining chunks"
        );
        assert_eq!(cloned_chunks.len(), chunks.len());
        assert_eq!(chunks.as_ptr(), cloned_chunks.as_ptr());
    }

    #[test]
    fn hydration_marks_only_the_first_chunk_as_new_admission() {
        let commands = Arc::new(CommandCoordinator::default());
        assert!(CommandCallbacks::callback_started(commands.as_ref(), 70));
        let command = commands
            .register_async(CallbackData::for_test(70))
            .expect("register hydration command");
        let runtime = Arc::new(HydrationRuntime::new(Arc::new(ChunkedBacking), commands));
        let metadata =
            EntryMetadata::new(EntryKind::File, 8192, 0, 0, 0, 0, 0).expect("file metadata");
        let placeholder =
            PlaceholderInfo::new(metadata, PlaceholderVersion::new([0; 128], [0; 128]));
        let mut operation = runtime
            .prepare_operation(
                command.request_id(),
                command.cancellation(),
                VirtualizationContextRef::for_test(),
                GuidValue::from_u128(1),
                OsString::from("file.bin"),
                0,
                8192,
                4096,
                Ok(Some(placeholder)),
            )
            .expect("prepare hydration");

        let first_chunk = operation.next_chunk().expect("first chunk");
        let first = operation.next_file_read_request(first_chunk);
        let mut continuation = operation.clone();
        let second_chunk = operation.next_chunk().expect("second chunk");
        assert_eq!(continuation.next_chunk(), Some(second_chunk));
        assert_eq!(operation.next_chunk(), None);
        assert_eq!(continuation.next_chunk(), None);
        let second = operation.next_file_read_request(second_chunk);
        let second_clone = continuation.next_file_read_request(second_chunk);

        assert_eq!(first.byte_offset(), 0);
        assert_eq!(first.length(), 4096);
        assert_eq!(first.admission(), FileReadAdmission::New);
        assert_eq!(second.byte_offset(), 4096);
        assert_eq!(second.length(), 4096);
        assert_eq!(second.admission(), FileReadAdmission::Continuation);
        assert_eq!(second_clone.byte_offset(), 4096);
        assert_eq!(second_clone.length(), 4096);
        assert_eq!(second_clone.admission(), FileReadAdmission::Continuation);
    }
}
