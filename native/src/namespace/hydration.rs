use crate::windows::{AlignedBuffer, GuidValue, ProjectedFsError, VirtualizationContextRef};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HydrationPlan {
    requested_offset: u64,
    requested_length: u32,
    file_size: u64,
    write_alignment: u32,
    write_start: u64,
    write_end: u64,
}

impl HydrationPlan {
    pub(crate) fn new(
        requested_offset: u64,
        requested_length: u32,
        file_size: u64,
        write_alignment: u32,
    ) -> Result<Self, HydrationError> {
        if write_alignment == 0 {
            return Err(HydrationError::ZeroWriteAlignment);
        }

        let requested_end = requested_offset
            .checked_add(requested_length as u64)
            .ok_or(HydrationError::RequestedRangeOverflow)?;
        if requested_end > file_size {
            return Err(HydrationError::RequestedRangePastEnd {
                requested_end,
                file_size,
            });
        }

        if requested_length == 0 {
            return Ok(Self {
                requested_offset,
                requested_length,
                file_size,
                write_alignment,
                write_start: requested_offset,
                write_end: requested_offset,
            });
        }

        let alignment = write_alignment as u64;
        let write_start = requested_offset - (requested_offset % alignment);
        let write_end = align_up_bounded(requested_end, alignment, file_size);

        Ok(Self {
            requested_offset,
            requested_length,
            file_size,
            write_alignment,
            write_start,
            write_end,
        })
    }

    pub(crate) const fn requested_offset(self) -> u64 {
        self.requested_offset
    }

    pub(crate) const fn requested_length(self) -> u32 {
        self.requested_length
    }

    pub(crate) const fn write_start(self) -> u64 {
        self.write_start
    }

    pub(crate) const fn write_end(self) -> u64 {
        self.write_end
    }

    pub(crate) const fn write_alignment(self) -> u32 {
        self.write_alignment
    }

    pub(crate) fn chunks(
        self,
        max_write_length: u32,
    ) -> Result<HydrationChunks, HydrationError> {
        let span = self.write_end - self.write_start;
        if span == 0 {
            return Ok(HydrationChunks {
                next_offset: self.write_end,
                write_end: self.write_end,
                file_size: self.file_size,
                max_write_length,
                max_aligned_length: 0,
            });
        }
        if max_write_length == 0 {
            return Err(HydrationError::ZeroChunkLimit);
        }

        let alignment = self.write_alignment as u64;
        let max_write_length_u64 = max_write_length as u64;
        let max_aligned_length = max_write_length_u64 - (max_write_length_u64 % alignment);
        let whole_span_can_be_final_write = self.write_end == self.file_size
            && span <= max_write_length_u64;
        if max_aligned_length == 0 && !whole_span_can_be_final_write {
            return Err(HydrationError::ChunkLimitBelowAlignment {
                max_write_length,
                write_alignment: self.write_alignment,
            });
        }

        Ok(HydrationChunks {
            next_offset: self.write_start,
            write_end: self.write_end,
            file_size: self.file_size,
            max_write_length,
            max_aligned_length,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HydrationChunk {
    byte_offset: u64,
    length: u32,
}

impl HydrationChunk {
    pub(crate) const fn byte_offset(self) -> u64 {
        self.byte_offset
    }

    pub(crate) const fn length(self) -> u32 {
        self.length
    }

    pub(crate) fn allocate_buffer(
        self,
        context: VirtualizationContextRef,
    ) -> Result<AlignedBuffer, HydrationError> {
        Ok(context.allocate_aligned_buffer(self.length)?)
    }

    pub(crate) fn write_buffer(
        self,
        context: VirtualizationContextRef,
        data_stream_id: GuidValue,
        buffer: &AlignedBuffer,
    ) -> Result<(), HydrationError> {
        if buffer.len() != self.length {
            return Err(HydrationError::BufferLengthMismatch {
                expected: self.length,
                actual: buffer.len(),
            });
        }
        context.write_file_data(data_stream_id, buffer, self.byte_offset)?;
        Ok(())
    }
}

pub(crate) struct HydrationChunks {
    next_offset: u64,
    write_end: u64,
    file_size: u64,
    max_write_length: u32,
    max_aligned_length: u64,
}

impl Iterator for HydrationChunks {
    type Item = HydrationChunk;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next_offset >= self.write_end {
            return None;
        }

        let remaining = self.write_end - self.next_offset;
        let max_write_length = self.max_write_length as u64;
        let length = if self.write_end == self.file_size && remaining <= max_write_length {
            remaining
        } else {
            remaining.min(self.max_aligned_length)
        };
        debug_assert!(length > 0);
        debug_assert!(length <= u32::MAX as u64);

        let chunk = HydrationChunk {
            byte_offset: self.next_offset,
            length: length as u32,
        };
        self.next_offset += length;
        Some(chunk)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum HydrationError {
    ZeroWriteAlignment,
    RequestedRangeOverflow,
    RequestedRangePastEnd {
        requested_end: u64,
        file_size: u64,
    },
    ZeroChunkLimit,
    ChunkLimitBelowAlignment {
        max_write_length: u32,
        write_alignment: u32,
    },
    BufferLengthMismatch {
        expected: u32,
        actual: u32,
    },
    Native(ProjectedFsError),
}

impl From<ProjectedFsError> for HydrationError {
    fn from(value: ProjectedFsError) -> Self {
        Self::Native(value)
    }
}

fn align_up_bounded(value: u64, alignment: u64, upper_bound: u64) -> u64 {
    let remainder = value % alignment;
    if remainder == 0 {
        return value;
    }
    value
        .checked_add(alignment - remainder)
        .unwrap_or(upper_bound)
        .min(upper_bound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_request_keeps_requested_range() {
        let plan = HydrationPlan::new(4096, 4096, 16384, 4096).expect("plan");
        assert_eq!(plan.requested_offset(), 4096);
        assert_eq!(plan.requested_length(), 4096);
        assert_eq!(plan.write_start(), 4096);
        assert_eq!(plan.write_end(), 8192);
        assert_eq!(plan.write_alignment(), 4096);
    }

    #[test]
    fn unaligned_request_expands_to_cover_alignment() {
        let plan = HydrationPlan::new(5000, 1000, 16384, 4096).expect("plan");
        assert_eq!(plan.write_start(), 4096);
        assert_eq!(plan.write_end(), 8192);
    }

    #[test]
    fn final_write_may_end_unaligned_at_eof() {
        let plan = HydrationPlan::new(5000, 4000, 9000, 4096).expect("plan");
        assert_eq!(plan.write_start(), 4096);
        assert_eq!(plan.write_end(), 9000);

        let chunks = plan.chunks(8192).expect("chunks").collect::<Vec<_>>();
        assert_eq!(
            chunks,
            vec![HydrationChunk {
                byte_offset: 4096,
                length: 4904,
            }]
        );
    }

    #[test]
    fn range_past_end_is_rejected() {
        assert_eq!(
            HydrationPlan::new(90, 20, 100, 4096),
            Err(HydrationError::RequestedRangePastEnd {
                requested_end: 110,
                file_size: 100,
            })
        );
    }

    #[test]
    fn overflowing_request_is_rejected() {
        assert_eq!(
            HydrationPlan::new(u64::MAX - 1, 4, u64::MAX, 4096),
            Err(HydrationError::RequestedRangeOverflow)
        );
    }

    #[test]
    fn alignment_rounding_near_u64_max_caps_at_eof() {
        let plan = HydrationPlan::new(u64::MAX - 10, 5, u64::MAX, 4096).expect("plan");
        assert_eq!(plan.write_end(), u64::MAX);
    }

    #[test]
    fn large_hydration_is_split_on_alignment_boundaries() {
        let plan = HydrationPlan::new(100, 17000, 20000, 4096).expect("plan");
        let chunks = plan.chunks(8192).expect("chunks").collect::<Vec<_>>();
        assert_eq!(
            chunks,
            vec![
                HydrationChunk {
                    byte_offset: 0,
                    length: 8192,
                },
                HydrationChunk {
                    byte_offset: 8192,
                    length: 8192,
                },
                HydrationChunk {
                    byte_offset: 16384,
                    length: 3616,
                },
            ]
        );
    }

    #[test]
    fn chunk_limit_smaller_than_alignment_only_works_for_one_eof_write() {
        let one_final_write = HydrationPlan::new(10, 10, 20, 4096).expect("plan");
        let chunks = one_final_write
            .chunks(20)
            .expect("final EOF write")
            .collect::<Vec<_>>();
        assert_eq!(
            chunks,
            vec![HydrationChunk {
                byte_offset: 0,
                length: 20,
            }]
        );

        let needs_intermediate_write = HydrationPlan::new(10, 5000, 10000, 4096).expect("plan");
        assert_eq!(
            needs_intermediate_write.chunks(2048).err(),
            Some(HydrationError::ChunkLimitBelowAlignment {
                max_write_length: 2048,
                write_alignment: 4096,
            })
        );
    }

    #[test]
    fn zero_length_request_requires_no_write() {
        let plan = HydrationPlan::new(42, 0, 100, 4096).expect("plan");
        assert_eq!(plan.write_start(), 42);
        assert_eq!(plan.write_end(), 42);
        assert!(plan.chunks(0).expect("empty chunks").next().is_none());
    }
}
