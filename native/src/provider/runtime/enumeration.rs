use std::{ffi::OsString, sync::Arc};

use crate::{
    backing::{
        BackingCompletion, BackingDispatch, BackingSource,
        DirectoryEnumerationRequest,
    },
    diagnostics::{
        DiagnosticEvent, DiagnosticOperation, DiagnosticStage, SharedDiagnosticSink,
        record as record_diagnostic,
    },
    namespace::{DirectoryEnumerations, EnumerationFillOutcome, NamespaceEntry},
    windows::{
        CallbackData, DirectoryEntryBufferHandle, GuidValue, HResult, SearchExpression,
        ERROR_INVALID_PARAMETER, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, S_OK,
    },
};

use super::super::requests::{AsyncCommand, AsyncRegistrationError, CommandCoordinator};
use super::backing_error;

pub(super) struct EnumerationRuntime {
    backing: Arc<dyn BackingSource>,
    commands: Arc<CommandCoordinator>,
    enumerations: Arc<DirectoryEnumerations>,
    diagnostics: Option<SharedDiagnosticSink>,
}

impl EnumerationRuntime {
    pub(super) fn new(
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
        operation: DiagnosticOperation,
    ) {
        record_diagnostic(
            &self.diagnostics,
            DiagnosticEvent::new(DiagnosticStage::ProviderRuntimeEntered, operation)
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

    pub(super) fn start(
        &self,
        data: CallbackData<'_>,
        enumeration_id: GuidValue,
    ) -> HResult {
        self.record_callback(data, DiagnosticOperation::StartDirectoryEnumeration);
        self.enumerations
            .start(enumeration_id)
            .map(|()| HResult::new(S_OK))
            .unwrap_or_else(|_| HResult::from_win32(ERROR_INVALID_PARAMETER))
    }

    pub(super) fn end(
        &self,
        data: CallbackData<'_>,
        enumeration_id: GuidValue,
    ) -> HResult {
        self.record_callback(data, DiagnosticOperation::EndDirectoryEnumeration);
        self.enumerations
            .end(enumeration_id)
            .map(|()| HResult::new(S_OK))
            .unwrap_or_else(|_| HResult::from_win32(ERROR_INVALID_PARAMETER))
    }

    pub(super) fn get(
        &self,
        data: CallbackData<'_>,
        enumeration_id: GuidValue,
        search_expression: Option<SearchExpression<'_>>,
        buffer: DirectoryEntryBufferHandle,
    ) -> HResult {
        self.record_callback(data, DiagnosticOperation::GetDirectoryEnumeration);
        let path = match Self::callback_path(data) {
            Ok(path) => path,
            Err(error) => return error,
        };
        let flags = data.flags();
        let search_expression = search_expression.and_then(SearchExpression::to_os_string);
        match self.enumerations.fill_captured(
            enumeration_id,
            flags,
            search_expression.clone(),
            buffer,
        ) {
            Err(_) => return HResult::from_win32(ERROR_INVALID_PARAMETER),
            Ok(None) => {}
            Ok(Some((entry_count, outcome))) => {
                let hresult = outcome.hresult();
                record_diagnostic(
                    &self.diagnostics,
                    DiagnosticEvent::new(
                        DiagnosticStage::EnumerationSessionFilled,
                        DiagnosticOperation::GetDirectoryEnumeration,
                    )
                    .with_command_id(data.command_id())
                    .with_path(Some(path))
                    .with_hresult(hresult.value())
                    .with_item_count(entry_count)
                    .with_callback_flags(flags)
                    .with_search_expression(search_expression)
                    .with_enumeration_fill(
                        outcome.matched_item_count(),
                        outcome.projected_item_count(),
                        outcome.buffer_full(),
                    ),
                );
                return hresult;
            }
        }

        let command = match self.register(data) {
            Ok(command) => command,
            Err(error) => return error,
        };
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
}
