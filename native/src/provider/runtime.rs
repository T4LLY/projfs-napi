use std::{ffi::OsString, sync::Arc};

use crate::{
    backing::{
        BackingCompletion, BackingDispatch, BackingError, BackingErrorKind, BackingSource,
        PlaceholderRequest,
    },
    diagnostics::{
        DiagnosticEvent, DiagnosticOperation, DiagnosticStage, SharedDiagnosticSink,
        record as record_diagnostic,
    },
    namespace::PlaceholderInfo,
    windows::{
        CallbackData, DirectoryEntryBufferHandle, GuidValue, HResult, RequiredCallbacks,
        SearchExpression, E_FAIL, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND,
        ERROR_INVALID_PARAMETER, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, S_OK,
        VirtualizationContextRef,
    },
};

use super::{
    requests::{AsyncCommand, AsyncRegistrationError, CommandCoordinator, RequestId},
};

mod enumeration;
mod hydration;

use enumeration::EnumerationRuntime;
use hydration::HydrationRuntime;

/// N-API-independent coordinator that turns ProjFS callbacks into backing
/// operations. JavaScript and napi-rs values never cross this boundary.
pub(crate) struct ProviderRuntime {
    backing: Arc<dyn BackingSource>,
    commands: Arc<CommandCoordinator>,
    enumeration: EnumerationRuntime,
    diagnostics: Option<SharedDiagnosticSink>,
}

impl ProviderRuntime {
    pub(crate) fn new(
        backing: Arc<dyn BackingSource>,
        commands: Arc<CommandCoordinator>,
        diagnostics: Option<SharedDiagnosticSink>,
    ) -> Self {
        let enumeration = EnumerationRuntime::new(
            backing.clone(),
            commands.clone(),
            diagnostics.clone(),
        );
        Self {
            backing,
            commands,
            enumeration,
            diagnostics,
        }
    }

    fn record_callback(
        &self,
        data: CallbackData<'_>,
        stage: DiagnosticStage,
        operation: DiagnosticOperation,
    ) {
        record_diagnostic(
            &self.diagnostics,
            DiagnosticEvent::new(stage, operation)
                .with_command_id(data.command_id())
                .with_path(data.file_path()),
        );
    }

    fn register(&self, data: CallbackData<'_>) -> Result<AsyncCommand, HResult> {
        self.commands.register_async(data).map_err(|error| match error {
            AsyncRegistrationError::ShuttingDown | AsyncRegistrationError::Cancelled => {
                HResult::from_win32(ERROR_OPERATION_ABORTED)
            }
            AsyncRegistrationError::UnknownCommand | AsyncRegistrationError::AlreadyRegistered => {
                HResult::from_win32(ERROR_INVALID_PARAMETER)
            }
        })
    }

    fn callback_path(data: CallbackData<'_>) -> Result<OsString, HResult> {
        data.file_path()
            .ok_or_else(|| HResult::from_win32(ERROR_INVALID_PARAMETER))
    }

    fn placeholder_result(
        context: VirtualizationContextRef,
        path: &std::ffi::OsStr,
        result: Result<Option<PlaceholderInfo>, BackingError>,
    ) -> HResult {
        match result {
            Ok(Some(placeholder)) => placeholder
                .write(context, path)
                .map(|()| HResult::new(S_OK))
                .unwrap_or_else(native_error),
            Ok(None) => HResult::from_win32(ERROR_FILE_NOT_FOUND),
            Err(error) => backing_error(error),
        }
    }

    fn complete_placeholder(
        commands: &CommandCoordinator,
        request_id: RequestId,
        path: OsString,
        result: Result<Option<PlaceholderInfo>, BackingError>,
    ) {
        let _ = commands.complete_native(request_id, move |context, command_id| {
            let hresult = Self::placeholder_result(context, &path, result);
            context.complete_command(command_id, hresult)
        });
    }

    fn query_result(result: Result<Option<PlaceholderInfo>, BackingError>) -> HResult {
        match result {
            Ok(Some(_)) => HResult::new(S_OK),
            Ok(None) => HResult::from_win32(ERROR_FILE_NOT_FOUND),
            Err(error) => backing_error(error),
        }
    }

    fn complete_query(
        commands: &CommandCoordinator,
        request_id: RequestId,
        result: Result<Option<PlaceholderInfo>, BackingError>,
    ) {
        let _ = commands.complete_native(request_id, move |context, command_id| {
            context.complete_command(command_id, Self::query_result(result))
        });
    }
}

impl RequiredCallbacks for ProviderRuntime {
    fn start_directory_enumeration(
        &self,
        data: CallbackData<'_>,
        enumeration_id: GuidValue,
    ) -> HResult {
        self.enumeration.start(data, enumeration_id)
    }

    fn end_directory_enumeration(
        &self,
        data: CallbackData<'_>,
        enumeration_id: GuidValue,
    ) -> HResult {
        self.enumeration.end(data, enumeration_id)
    }

    fn get_directory_enumeration(
        &self,
        data: CallbackData<'_>,
        enumeration_id: GuidValue,
        search_expression: Option<SearchExpression<'_>>,
        buffer: DirectoryEntryBufferHandle,
    ) -> HResult {
        self.enumeration
            .get(data, enumeration_id, search_expression, buffer)
    }

    fn get_placeholder_info(&self, data: CallbackData<'_>) -> HResult {
        self.record_callback(
            data,
            DiagnosticStage::ProviderRuntimeEntered,
            DiagnosticOperation::GetPlaceholderInfo,
        );
        let path = match Self::callback_path(data) {
            Ok(path) => path,
            Err(error) => return error,
        };
        let command = match self.register(data) {
            Ok(command) => command,
            Err(error) => return error,
        };
        let request_id = command.request_id();
        let context = data.context();
        let commands = self.commands.clone();
        let completion_path = path.clone();
        let completion = BackingCompletion::new(move |result| {
            Self::complete_placeholder(&commands, request_id, completion_path, result);
        });

        match self
            .backing
            .get_placeholder(PlaceholderRequest::new(path.clone()), completion)
        {
            BackingDispatch::Complete(result) => Self::placeholder_result(context, &path, result),
            BackingDispatch::Pending(retirement) => {
                self.commands
                    .replace_backing_retirement(request_id, retirement);
                HResult::from_win32(ERROR_IO_PENDING)
            }
        }
    }

    fn get_file_data(
        &self,
        data: CallbackData<'_>,
        byte_offset: u64,
        length: u32,
    ) -> HResult {
        self.record_callback(
            data,
            DiagnosticStage::ProviderRuntimeEntered,
            DiagnosticOperation::GetFileData,
        );
        let path = match Self::callback_path(data) {
            Ok(path) => path,
            Err(error) => return error,
        };
        let command = match self.register(data) {
            Ok(command) => command,
            Err(error) => return error,
        };
        // Capture once before metadata; every chunk uses this command's view.
        let hydration_backing = self
            .backing
            .pin_hydration_for_version(data.placeholder_version())
            .unwrap_or_else(|| Arc::clone(&self.backing));
        let context = data.context();
        let write_alignment = match context.instance_info() {
            Ok(info) => info.write_alignment,
            Err(error) => return native_error(error),
        };
        let data_stream_id = data.data_stream_id();
        let request_id = command.request_id();
        let cancellation = command.cancellation();

        let async_runtime = Arc::new(HydrationRuntime::new(
            Arc::clone(&hydration_backing),
            self.commands.clone(),
        ));
        let completion_runtime = async_runtime.clone();
        let completion_path = path.clone();
        let completion = BackingCompletion::new(move |result| {
            completion_runtime.continue_after_placeholder_async(
                request_id,
                cancellation,
                context,
                data_stream_id,
                completion_path,
                byte_offset,
                length,
                write_alignment,
                result,
            );
        });

        match hydration_backing.get_placeholder(PlaceholderRequest::new(path.clone()), completion) {
            BackingDispatch::Complete(result) => async_runtime.continue_after_placeholder_inline(
                request_id,
                command.cancellation(),
                context,
                data_stream_id,
                path,
                byte_offset,
                length,
                write_alignment,
                result,
            ),
            BackingDispatch::Pending(retirement) => {
                self.commands
                    .replace_backing_retirement(request_id, retirement);
                HResult::from_win32(ERROR_IO_PENDING)
            }
        }
    }

    fn query_file_name(&self, data: CallbackData<'_>) -> HResult {
        self.record_callback(
            data,
            DiagnosticStage::ProviderRuntimeEntered,
            DiagnosticOperation::QueryFileName,
        );
        let path = match Self::callback_path(data) {
            Ok(path) => path,
            Err(error) => return error,
        };
        let command = match self.register(data) {
            Ok(command) => command,
            Err(error) => return error,
        };
        let request_id = command.request_id();
        let commands = self.commands.clone();
        let completion = BackingCompletion::new(move |result| {
            Self::complete_query(&commands, request_id, result);
        });

        match self
            .backing
            .get_placeholder(PlaceholderRequest::new(path), completion)
        {
            BackingDispatch::Complete(result) => Self::query_result(result),
            BackingDispatch::Pending(retirement) => {
                self.commands
                    .replace_backing_retirement(request_id, retirement);
                HResult::from_win32(ERROR_IO_PENDING)
            }
        }
    }
}


fn backing_error(error: BackingError) -> HResult {
    match error.kind() {
        BackingErrorKind::NotFound => HResult::from_win32(ERROR_FILE_NOT_FOUND),
        BackingErrorKind::AccessDenied => HResult::from_win32(ERROR_ACCESS_DENIED),
        BackingErrorKind::InvalidData => HResult::from_win32(ERROR_INVALID_PARAMETER),
        BackingErrorKind::Cancelled => HResult::from_win32(ERROR_OPERATION_ABORTED),
        BackingErrorKind::Unavailable | BackingErrorKind::Other => HResult::new(E_FAIL),
    }
}

fn native_error(error: crate::windows::ProjectedFsError) -> HResult {
    error.hresult().unwrap_or_else(|| HResult::new(E_FAIL))
}
