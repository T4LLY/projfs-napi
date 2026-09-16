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
    pub(super) fn new(
        backing: Arc<dyn BackingSource>,
        commands: Arc<CommandCoordinator>,
    ) -> Self {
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
        if placeholder.metadata().kind() != EntryKind::File
            || placeholder.extended_info().is_some()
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
            chunks,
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
    chunks: VecDeque<HydrationChunk>,
    next_read_admission: FileReadAdmission,
}

impl HydrationOperation {
    fn run_inline(mut self) -> HResult {
        loop {
            if self.cancellation.is_cancelled() {
                return HResult::from_win32(ERROR_OPERATION_ABORTED);
            }
            let Some(chunk) = self.chunks.pop_front() else {
                return HResult::new(S_OK);
            };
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
                    if let Err(error) = write_file_data(
                        self.context,
                        self.data_stream_id,
                        chunk,
                        &data,
                    ) {
                        return error;
                    }
                }
                BackingDispatch::Pending(retirement) => {
                    self.runtime
                        .commands
                        .replace_backing_retirement(self.request_id, retirement);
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
            let Some(chunk) = self.chunks.pop_front() else {
                let _ = self.runtime.commands.complete(self.request_id, HResult::new(S_OK));
                return;
            };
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
                    self.runtime
                        .commands
                        .replace_backing_retirement(self.request_id, retirement);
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
            })
        {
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
        | HydrationError::BufferLengthMismatch { .. } => HResult::from_win32(ERROR_INVALID_PARAMETER),
    }
}
