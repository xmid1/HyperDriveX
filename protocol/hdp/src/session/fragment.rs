//! Bounded HDP PARTIAL fragment reassembly.

use std::collections::BTreeMap;

use crate::message::Flags;
use crate::session::SessionError;
use crate::{Frame, MessageType, MAX_PAYLOAD_LEN};

/// Maximum number of frames in one fragmented logical operation.
pub const MAX_FRAGMENT_COUNT: usize = 8192;

/// Maximum reassembled logical payload. This equals the single-frame HDP
/// logical payload bound and is enforced independently of the fragment count.
pub const MAX_FRAGMENTED_PAYLOAD_BYTES: usize = MAX_PAYLOAD_LEN as usize;

/// Incomplete fragmented operations are discarded after this interval.
pub const FRAGMENT_TIMEOUT_MS: u64 = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FragmentOutcome {
    Incomplete,
    Complete { frame: Frame, reassembled: bool },
}

#[derive(Clone, Debug)]
struct ActiveFragments {
    message_type: MessageType,
    flags: Flags,
    session_id: u64,
    fragment_count: usize,
    payload: Vec<u8>,
    started_at_ms: u64,
}

#[derive(Default, Debug)]
pub(crate) struct FragmentReassembler {
    active: BTreeMap<u64, ActiveFragments>,
    total_fragment_count: usize,
    total_payload_bytes: usize,
}

impl FragmentReassembler {
    pub(crate) fn clear(&mut self) {
        self.active.clear();
        self.total_fragment_count = 0;
        self.total_payload_bytes = 0;
    }

    pub(crate) fn take_expired(&mut self, now_ms: u64) -> Vec<u64> {
        let expired: Vec<u64> = self
            .active
            .iter()
            .filter(|(_, active)| {
                now_ms >= active.started_at_ms.saturating_add(FRAGMENT_TIMEOUT_MS)
            })
            .map(|(request_id, _)| *request_id)
            .collect();
        for request_id in &expired {
            self.remove_active(*request_id);
        }
        expired
    }

    pub(crate) fn push(
        &mut self,
        frame: Frame,
        now_ms: u64,
    ) -> Result<FragmentOutcome, SessionError> {
        let is_partial = frame.header.flags.contains(Flags::PARTIAL);
        let flags = Flags::from_bits(frame.header.flags.bits() & !Flags::PARTIAL.bits())
            .ok_or(SessionError::FragmentMismatch("invalid fragment flags"))?;
        let request_id = frame.header.request_id;

        if let Some(active) = self.active.get(&request_id) {
            if active.message_type != frame.header.message_type
                || active.flags != flags
                || active.session_id != frame.header.session_id
            {
                self.remove_active(request_id);
                return Err(SessionError::FragmentMismatch(
                    "fragment metadata does not match the active operation",
                ));
            }
        }

        if self.active.contains_key(&request_id) {
            self.check_totals(1, frame.payload.len())?;
        }
        if let Some(active) = self.active.get_mut(&request_id) {
            active.payload.extend_from_slice(&frame.payload);
            active.fragment_count += 1;
            self.total_fragment_count += 1;
            self.total_payload_bytes += frame.payload.len();
            if is_partial {
                return Ok(FragmentOutcome::Incomplete);
            }

            let payload = std::mem::take(&mut active.payload);
            let completed = Frame::new(
                active.message_type,
                active.flags,
                request_id,
                active.session_id,
                frame.header.sequence,
                payload,
            )?;
            self.remove_active(request_id);
            return Ok(FragmentOutcome::Complete {
                frame: completed,
                reassembled: true,
            });
        }

        if !is_partial {
            return Ok(FragmentOutcome::Complete {
                frame,
                reassembled: false,
            });
        }

        if request_id == 0 {
            return Err(SessionError::ZeroRequestId);
        }
        self.check_totals(1, frame.payload.len())?;
        let active = ActiveFragments {
            message_type: frame.header.message_type,
            flags,
            session_id: frame.header.session_id,
            fragment_count: 1,
            payload: frame.payload,
            started_at_ms: now_ms,
        };
        self.total_fragment_count += 1;
        self.total_payload_bytes += active.payload.len();
        self.active.insert(request_id, active);
        Ok(FragmentOutcome::Incomplete)
    }

    fn check_totals(&self, fragment_delta: usize, byte_delta: usize) -> Result<(), SessionError> {
        if self.total_fragment_count.saturating_add(fragment_delta) > MAX_FRAGMENT_COUNT {
            return Err(SessionError::FragmentLimitExceeded(
                "fragment count exceeds the session limit",
            ));
        }
        if self.total_payload_bytes.saturating_add(byte_delta) > MAX_FRAGMENTED_PAYLOAD_BYTES {
            return Err(SessionError::FragmentLimitExceeded(
                "reassembled payload exceeds the session limit",
            ));
        }
        Ok(())
    }

    fn remove_active(&mut self, request_id: u64) -> Option<ActiveFragments> {
        let active = self.active.remove(&request_id)?;
        self.total_fragment_count -= active.fragment_count;
        self.total_payload_bytes -= active.payload.len();
        Some(active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(sequence: u64, request_id: u64, flags: Flags) -> Frame {
        Frame::new(
            MessageType::BlockWrite,
            flags,
            request_id,
            0x1234,
            sequence,
            vec![0; 8],
        )
        .expect("frame")
    }

    #[test]
    fn unmarked_frame_completes_without_reassembly() {
        let mut reassembler = FragmentReassembler::default();
        let frame = frame(1, 1, Flags::REQUEST);
        let outcome = reassembler.push(frame.clone(), 0).expect("frame");
        assert_eq!(
            outcome,
            FragmentOutcome::Complete {
                frame,
                reassembled: false
            }
        );
    }

    #[test]
    fn supports_concurrent_fragment_operations() {
        let mut reassembler = FragmentReassembler::default();
        let partial = Flags::REQUEST | Flags::PARTIAL;
        let first = frame(1, 1, partial);
        let second = frame(2, 2, partial);
        assert!(matches!(
            reassembler.push(first, 0),
            Ok(FragmentOutcome::Incomplete)
        ));
        assert!(matches!(
            reassembler.push(second, 0),
            Ok(FragmentOutcome::Incomplete)
        ));

        let mut first_final = frame(3, 1, Flags::REQUEST);
        first_final.payload = vec![1; 4];
        let mut second_final = frame(4, 2, Flags::REQUEST);
        second_final.payload = vec![2; 4];
        assert!(matches!(
            reassembler.push(first_final, 0),
            Ok(FragmentOutcome::Complete {
                reassembled: true,
                ..
            })
        ));
        assert!(matches!(
            reassembler.push(second_final, 0),
            Ok(FragmentOutcome::Complete {
                reassembled: true,
                ..
            })
        ));
        assert!(reassembler.active.is_empty());
    }

    #[test]
    fn fragment_count_limit_is_enforced() {
        let mut reassembler = FragmentReassembler::default();
        let partial = Flags::REQUEST | Flags::PARTIAL;
        for sequence in 1..=MAX_FRAGMENT_COUNT {
            let outcome = reassembler
                .push(frame(sequence as u64, 1, partial), 0)
                .expect("within limit");
            assert_eq!(outcome, FragmentOutcome::Incomplete);
        }
        assert!(matches!(
            reassembler.push(frame((MAX_FRAGMENT_COUNT + 1) as u64, 1, Flags::REQUEST), 0),
            Err(SessionError::FragmentLimitExceeded(_))
        ));
    }

    #[test]
    fn reassembled_payload_byte_limit_is_enforced() {
        let mut reassembler = FragmentReassembler::default();
        let partial = Flags::REQUEST | Flags::PARTIAL;
        let chunk = vec![0_u8; 4096];
        let chunks = MAX_FRAGMENTED_PAYLOAD_BYTES / chunk.len();
        assert_eq!(chunks * chunk.len(), MAX_FRAGMENTED_PAYLOAD_BYTES);
        for sequence in 1..=chunks {
            let mut fragment = frame(sequence as u64, 1, partial);
            fragment.payload = vec![0; 4096];
            let outcome = reassembler.push(fragment, 0).expect("within limit");
            assert_eq!(outcome, FragmentOutcome::Incomplete);
        }
        assert!(matches!(
            reassembler.push(frame(1, 1, Flags::REQUEST), 0),
            Err(SessionError::FragmentLimitExceeded(_))
        ));
    }

    #[test]
    fn expiry_uses_operation_start_time() {
        let mut reassembler = FragmentReassembler::default();
        let frame = frame(1, 1, Flags::REQUEST | Flags::PARTIAL);
        reassembler.push(frame, 100).expect("first fragment");
        assert!(reassembler
            .take_expired(100 + FRAGMENT_TIMEOUT_MS - 1)
            .is_empty());
        assert_eq!(reassembler.take_expired(100 + FRAGMENT_TIMEOUT_MS), vec![1]);
        assert!(reassembler.active.is_empty());
    }
}
