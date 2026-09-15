use std::{ffi::OsString, sync::Arc};

use crate::{
    backing::{
        BackingCompletion, BackingDispatch, BackingError, BackingErrorKind, BackingSource,
        DirectoryEnumerationRequest, PlaceholderRequest,
    },
    diagnostics::{
        DiagnosticEvent, DiagnosticOperation, DiagnosticStage, SharedDiagnosticSink,
        record as record_diagnostic,
    },
    namespace::{
        DirectoryEnumerations, EnumerationFillOutcome, NamespaceEntry, PlaceholderInfo,
    },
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

mod hydration;

use hydration::HydrationRuntime;

/// N-API-independent coordinator that turns ProjFS callbacks into backing
/// operations. JavaScript and napi-rs values never cross this boundary.
pub(crate) struct ProviderRuntime {
    backing: Arc<dyn BackingSource>,
    commands: Arc<CommandCoordinator>,
    enumerations: Arc<DirectoryEnumerations>,
    diagnostics: Option<SharedDiagnosticSink>,
}

impl ProviderRuntime {
    pub(crate) fn new(
        backing: Arc<dyn BackingSource>,
        commands: Arc<CommandCoordinator>,
        diagnostics: Option<SharedDiagnosticSink>,
    ) -> Self {
        Self {
            backing,
            commands,
            enumerations: Arc::new(DirectoryEnumerations::default()),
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
        self.record_callback(
            data,
            DiagnosticStage::ProviderRuntimeEntered,
            DiagnosticOperation::StartDirectoryEnumeration,
        );
        self.enumerations
            .start(enumeration_id)
            .map(|()| HResult::new(S_OK))
            .unwrap_or_else(|_| HResult::from_win32(ERROR_INVALID_PARAMETER))
    }

    fn end_directory_enumeration(
        &self,
        data: CallbackData<'_>,
        enumeration_id: GuidValue,
    ) -> HResult {
        self.record_callback(
            data,
            DiagnosticStage::ProviderRuntimeEntered,
            DiagnosticOperation::EndDirectoryEnumeration,
        );
        self.enumerations
            .end(enumeration_id)
            .map(|()| HResult::new(S_OK))
            .unwrap_or_else(|_| HResult::from_win32(ERROR_INVALID_PARAMETER))
    }

    fn get_directory_enumeration(
        &self,
        data: CallbackData<'_>,
        enumeration_id: GuidValue,
        search_expression: Option<SearchExpression<'_>>,
        buffer: DirectoryEntryBufferHandle,
    ) -> HResult {
        self.record_callback(
            data,
            DiagnosticStage::ProviderRuntimeEntered,
            DiagnosticOperation::GetDirectoryEnumeration,
        );
        let path = match Self::callback_path(data) {
            Ok(path) => path,
            Err(error) => return error,
        };
        let command = match self.register(data) {
            Ok(command) => command,
            Err(error) => return error,
        };
        let flags = data.flags();
        let search_expression = search_expression.and_then(SearchExpression::to_os_string);
        let request_id = command.request_id();
        let commands = self.commands.clone();
        let enumerations = self.enumerations.clone();
        let completion_search = search_expression.clone();
        let completion_diagnostic_search = search_expression.clone();

        let diagnostics = self.diagnostics.clone();
        let diagnostic_path = path.clone();
        let diagnostic_command_id = data.command_id();
        let completion = BackingCompletion::<Vec<NamespaceEntry>>::new(move |result| {
            let _ = commands.complete_native(request_id, move |context, command_id| {
                let (hresult, item_count, fill_outcome) = match result {
                    Ok(entries) => {
                        let item_count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
                        let outcome: EnumerationFillOutcome = enumerations.fill(
                            enumeration_id,
                            flags,
                            completion_search,
                            entries,
                            buffer,
                        );
                        (outcome.hresult(), Some(item_count), Some(outcome))
                    }
                    Err(error) => (backing_error(error), None, None),
                };
                let mut event = DiagnosticEvent::new(
                    DiagnosticStage::BackingDispatchCompleted,
                    DiagnosticOperation::GetDirectoryEnumeration,
                )
                .with_command_id(diagnostic_command_id)
                .with_path(Some(diagnostic_path))
                .with_hresult(hresult.value())
                .with_callback_flags(flags)
                .with_search_expression(completion_diagnostic_search);
                if let Some(item_count) = item_count {
                    event = event.with_item_count(item_count);
                }
                if let Some(outcome) = fill_outcome {
                    event = event.with_enumeration_fill(
                        outcome.matched_item_count(),
                        outcome.projected_item_count(),
                        outcome.buffer_full(),
                    );
                }
                record_diagnostic(&diagnostics, event);
                context.complete_enumeration_command(command_id, hresult, buffer)
            });
        });

        match self.backing.enumerate_directory(
            DirectoryEnumerationRequest::new(path.clone()),
            completion,
        ) {
            BackingDispatch::Complete(Ok(entries)) => {
                let item_count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
                let diagnostic_search = search_expression.clone();
                let outcome: EnumerationFillOutcome = self.enumerations.fill(
                    enumeration_id,
                    flags,
                    search_expression,
                    entries,
                    buffer,
                );
                let hresult = outcome.hresult();
                record_diagnostic(
                    &self.diagnostics,
                    DiagnosticEvent::new(
                        DiagnosticStage::BackingDispatchCompleted,
                        DiagnosticOperation::GetDirectoryEnumeration,
                    )
                    .with_command_id(data.command_id())
                    .with_path(Some(path))
                    .with_hresult(hresult.value())
                    .with_item_count(item_count)
                    .with_callback_flags(flags)
                    .with_search_expression(diagnostic_search)
                    .with_enumeration_fill(
                        outcome.matched_item_count(),
                        outcome.projected_item_count(),
                        outcome.buffer_full(),
                    ),
                );
                hresult
            }
            BackingDispatch::Complete(Err(error)) => {
                let hresult = backing_error(error);
                record_diagnostic(
                    &self.diagnostics,
                    DiagnosticEvent::new(
                        DiagnosticStage::BackingDispatchCompleted,
                        DiagnosticOperation::GetDirectoryEnumeration,
                    )
                    .with_command_id(data.command_id())
                    .with_path(Some(path))
                    .with_hresult(hresult.value()),
                );
                hresult
            }
            BackingDispatch::Pending(retirement) => {
                self.commands
                    .replace_backing_retirement(request_id, retirement);
                record_diagnostic(
                    &self.diagnostics,
                    DiagnosticEvent::new(
                        DiagnosticStage::BackingDispatchPending,
                        DiagnosticOperation::GetDirectoryEnumeration,
                    )
                    .with_command_id(data.command_id())
                    .with_path(Some(path)),
                );
                HResult::from_win32(ERROR_IO_PENDING)
            }
        }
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
        let context = data.context();
        let write_alignment = match context.instance_info() {
            Ok(info) => info.write_alignment,
            Err(error) => return native_error(error),
        };
        let data_stream_id = data.data_stream_id();
        let request_id = command.request_id();
        let cancellation = command.cancellation();

        let async_runtime = Arc::new(HydrationRuntime::new(
            self.backing.clone(),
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

        match self
            .backing
            .get_placeholder(PlaceholderRequest::new(path.clone()), completion)
        {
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
