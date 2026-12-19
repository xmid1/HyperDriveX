#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, VecDeque};

use hdp::session::{
    ClientConfig, ClientEvent, ResponsePayload, ServerConfig, ServerEvent, ServerRequest,
    ServerSession, Timeouts,
};
use hdp::{
    codes, BlockDeallocateResponse, BlockReadResponse, BlockWriteResponse, Capacity,
    DeviceInfoResponse, FlushResponse, Frame, MessageType, MAX_PAYLOAD_LEN,
    SESSION_FLAG_ALLOW_TRIM, WRITE_FLAG_FUA,
};
use hyperdrive_translator::{
    OperationResult, ReadyInfo, Translator, TranslatorConfig, TranslatorError, TranslatorEvent,
    TranslatorOutput, WindowsOperation,
};

const SESSION_ID: u64 = 0x1234_5678_9abc_def0;
const BLOCK_SIZE: u32 = 4096;

struct Harness {
    translator: Translator,
    server: ServerSession,
    storage: BTreeMap<u64, Vec<u8>>,
    total_blocks: u64,
    max_request_blocks: u32,
    read_only: bool,
    sequence: u64,
    observed_reads: Vec<(u64, u32)>,
    observed_writes: Vec<(u64, u32, u32)>,
    observed_trims: Vec<(u64, u64)>,
    observed_flushes: Vec<u64>,
}

fn client_config() -> ClientConfig {
    ClientConfig {
        device_name: "Test Phone".to_owned(),
        client_name: "Test Desktop".to_owned(),
        client_id: 9,
        requested_flags: SESSION_FLAG_ALLOW_TRIM,
        offered_max_payload: MAX_PAYLOAD_LEN,
        features: 0,
        timeouts: Timeouts {
            heartbeat_interval_ms: 0,
            heartbeat_timeout_ms: 0,
            retry_base_ms: 10,
            ..Timeouts::default()
        },
        duplicate_window_ms: 30_000,
        duplicate_capacity: 1024,
    }
}

fn open_harness(server_config: ServerConfig) -> (Harness, Vec<TranslatorEvent>) {
    let total_blocks = server_config.total_blocks;
    let max_request_blocks = server_config.max_request_blocks;
    let read_only = server_config.force_read_only;
    let translator = Translator::new(TranslatorConfig {
        client: client_config(),
        max_queued_operations: 8,
    })
    .unwrap();
    let server = ServerSession::new(server_config, [0x22; 16], SESSION_ID).unwrap();
    let mut harness = Harness {
        translator,
        server,
        storage: BTreeMap::new(),
        total_blocks,
        max_request_blocks,
        read_only,
        sequence: 0,
        observed_reads: Vec::new(),
        observed_writes: Vec::new(),
        observed_trims: Vec::new(),
        observed_flushes: Vec::new(),
    };
    let started = harness.translator.start([0x11; 16], 0).unwrap();
    let events = harness.run_auto(started, 1);
    (harness, events)
}

fn block(seed: u8) -> Vec<u8> {
    (0..BLOCK_SIZE as usize)
        .map(|index| seed.wrapping_add(index as u8))
        .collect()
}

impl Harness {
    fn run_auto(&mut self, initial: TranslatorOutput, start_now: u64) -> Vec<TranslatorEvent> {
        let mut events = initial.events;
        let mut to_server: VecDeque<Frame> = initial.frames.into_iter().collect();
        let mut to_client: VecDeque<Frame> = VecDeque::new();
        let mut now = start_now;
        let mut iterations = 0;
        while !to_server.is_empty() || !to_client.is_empty() {
            iterations += 1;
            assert!(iterations < 10_000, "translator exchange did not quiesce");
            if let Some(frame) = to_server.pop_front() {
                let server_output = self.server.on_frame(frame, now).unwrap();
                to_client.extend(server_output.frames);
                for event in server_output.events {
                    if let ServerEvent::Request {
                        request_id,
                        request,
                    } = event
                    {
                        let frames = self.auto_answer(request_id, &request, now);
                        to_client.extend(frames);
                    }
                }
            } else if let Some(frame) = to_client.pop_front() {
                let translator_output = self.translator.on_frame(frame, now).unwrap();
                events.extend(translator_output.events);
                to_server.extend(translator_output.frames);
            }
            now += 1;
        }
        events
    }

    fn auto_answer(&mut self, request_id: u64, request: &ServerRequest, now: u64) -> Vec<Frame> {
        let response = match request {
            ServerRequest::DeviceInfo => ResponsePayload::DeviceInfo(DeviceInfoResponse {
                info_version: 1,
                block_size: BLOCK_SIZE,
                total_blocks: self.total_blocks,
                max_request_blocks: self.max_request_blocks,
                capabilities: 0,
                read_only: self.read_only,
                vendor: "HyperDrive".to_owned(),
                model: "Test Store".to_owned(),
                serial: "TEST-001".to_owned(),
                firmware: "0.1".to_owned(),
            }),
            ServerRequest::GetCapacity => ResponsePayload::Capacity(Capacity {
                total_blocks: self.total_blocks,
                allocated_blocks: self.storage.len() as u64,
                block_size: BLOCK_SIZE,
                max_request_blocks: self.max_request_blocks,
                capabilities: 0,
            }),
            ServerRequest::BlockRead(read) => {
                self.observed_reads.push((read.lba, read.block_count));
                let mut data = Vec::with_capacity(read.block_count as usize * BLOCK_SIZE as usize);
                for index in 0..u64::from(read.block_count) {
                    data.extend_from_slice(
                        self.storage
                            .get(&(read.lba + index))
                            .map(Vec::as_slice)
                            .unwrap_or(&[0u8; BLOCK_SIZE as usize]),
                    );
                }
                ResponsePayload::BlockRead(BlockReadResponse {
                    lba: read.lba,
                    block_count: read.block_count,
                    status: 0,
                    data,
                })
            }
            ServerRequest::BlockWrite(write) => {
                self.observed_writes
                    .push((write.lba, write.block_count, write.flags));
                for index in 0..u64::from(write.block_count) {
                    let start = index as usize * BLOCK_SIZE as usize;
                    self.storage.insert(
                        write.lba + index,
                        write.data[start..start + BLOCK_SIZE as usize].to_vec(),
                    );
                }
                self.sequence += 1;
                ResponsePayload::BlockWrite(BlockWriteResponse {
                    lba: write.lba,
                    block_count: write.block_count,
                    status: 0,
                    journal_sequence: self.sequence,
                })
            }
            ServerRequest::BlockDeallocate(trim) => {
                self.observed_trims.push((trim.lba, trim.block_count));
                for lba in trim.lba..trim.lba + trim.block_count {
                    self.storage.remove(&lba);
                }
                ResponsePayload::BlockDeallocate(BlockDeallocateResponse {
                    lba: trim.lba,
                    block_count: trim.block_count,
                    status: 0,
                })
            }
            ServerRequest::Flush(flush) => {
                self.observed_flushes.push(flush.transaction_id);
                ResponsePayload::Flush(FlushResponse {
                    transaction_id: flush.transaction_id,
                    status: 0,
                    committed_sequence: self.sequence,
                })
            }
            ServerRequest::RecoveryQuery => ResponsePayload::RecoveryStatus(hdp::RecoveryStatus {
                state: 3,
                journal_entries: 0,
                last_committed_sequence: self.sequence,
                replay_start_lba: 0,
                replay_block_count: 0,
            }),
        };
        self.server
            .respond(request_id, response, now)
            .unwrap()
            .frames
    }

    fn feed_server_no_auto(&mut self, frame: Frame, now: u64) -> Vec<(u64, ServerRequest)> {
        let server_output = self.server.on_frame(frame, now).unwrap();
        assert!(server_output.frames.is_empty());
        server_output
            .events
            .into_iter()
            .filter_map(|event| match event {
                ServerEvent::Request {
                    request_id,
                    request,
                } => Some((request_id, request)),
                _ => None,
            })
            .collect()
    }
}

fn server_config(total_blocks: u64, max_request_blocks: u32, max_inflight: u32) -> ServerConfig {
    ServerConfig {
        device_name: "Test Phone".to_owned(),
        offered_max_payload: MAX_PAYLOAD_LEN,
        block_size: BLOCK_SIZE,
        total_blocks,
        max_request_blocks,
        max_inflight,
        allow_trim: true,
        force_read_only: false,
        allow_recovery: true,
        timeouts: Timeouts {
            heartbeat_interval_ms: 0,
            heartbeat_timeout_ms: 0,
            retry_base_ms: 10,
            ..Timeouts::default()
        },
        ..ServerConfig::default()
    }
}

fn ready_info(events: &[TranslatorEvent]) -> ReadyInfo {
    events
        .iter()
        .find_map(|event| match event {
            TranslatorEvent::Ready(info) => Some(info.clone()),
            _ => None,
        })
        .expect("ready event")
}

fn single_completion(
    events: &[TranslatorEvent],
) -> (u64, Result<OperationResult, TranslatorError>) {
    let mut completions = events.iter().filter_map(|event| match event {
        TranslatorEvent::Completed(completion) => {
            Some((completion.operation_id, completion.result.clone()))
        }
        _ => None,
    });
    let completion = completions.next().expect("completion event");
    assert!(completions.next().is_none(), "unexpected extra completion");
    completion
}

#[test]
fn handshake_bootstraps_geometry_before_accepting_io() {
    let (mut harness, events) = open_harness(server_config(16, 4, 4));
    let ready = ready_info(&events);
    assert_eq!(ready.session_id, SESSION_ID);
    assert_eq!(ready.server_name, "Test Phone");
    assert_eq!(ready.block_size, BLOCK_SIZE);
    assert_eq!(ready.total_blocks, 16);
    assert_eq!(ready.allocated_blocks, 0);
    assert_eq!(ready.max_request_blocks, 4);
    assert_eq!(ready.max_inflight, 4);
    assert!(!ready.read_only);
    assert!(ready.trim_allowed);
    assert_eq!(harness.translator.outstanding_operations(), 0);
    assert!(harness
        .translator
        .submit(
            WindowsOperation::Read {
                lba: 0,
                block_count: 1,
            },
            50,
        )
        .is_ok());
}

#[test]
fn read_splits_chunks_and_reassembles_in_order() {
    let (mut harness, _) = open_harness(server_config(16, 2, 4));
    for lba in 0..16 {
        harness.storage.insert(lba, block(lba as u8 + 1));
    }
    let submitted = harness
        .translator
        .submit(
            WindowsOperation::Read {
                lba: 3,
                block_count: 5,
            },
            100,
        )
        .unwrap();
    let events = harness.run_auto(submitted.output, 101);
    assert_eq!(harness.observed_reads, vec![(3, 2), (5, 2), (7, 1)]);
    let (operation_id, result) = single_completion(&events);
    assert_eq!(operation_id, submitted.operation_id);
    let OperationResult::Read(data) = result.unwrap() else {
        panic!("expected read result");
    };
    let expected = (3..8)
        .flat_map(|lba| block(lba as u8 + 1))
        .collect::<Vec<u8>>();
    assert_eq!(data, expected);
}

#[test]
fn write_splits_chunks_with_fua_and_flush_is_ordered() {
    let (mut harness, _) = open_harness(server_config(16, 2, 4));
    let data = (0..5 * BLOCK_SIZE as usize)
        .map(|index| (index % 251) as u8)
        .collect::<Vec<u8>>();
    let submitted = harness
        .translator
        .submit(
            WindowsOperation::Write {
                lba: 4,
                block_count: 5,
                fua: true,
                data: data.clone(),
            },
            100,
        )
        .unwrap();
    assert_eq!(submitted.output.frames.len(), 3);
    let events = harness.run_auto(submitted.output, 101);
    assert_eq!(
        harness.observed_writes,
        vec![
            (4, 2, WRITE_FLAG_FUA),
            (6, 2, WRITE_FLAG_FUA),
            (8, 1, WRITE_FLAG_FUA)
        ]
    );
    let (operation_id, result) = single_completion(&events);
    assert_eq!(operation_id, submitted.operation_id);
    assert_eq!(result.unwrap(), OperationResult::Write { block_count: 5 });

    let flush = harness
        .translator
        .submit(WindowsOperation::Flush { transaction_id: 77 }, 200)
        .unwrap();
    let events = harness.run_auto(flush.output, 201);
    assert_eq!(harness.observed_flushes, vec![77]);
    let (operation_id, result) = single_completion(&events);
    assert_eq!(operation_id, flush.operation_id);
    assert_eq!(
        result.unwrap(),
        OperationResult::Flush {
            committed_sequence: 3
        }
    );
}

#[test]
fn flush_waits_until_prior_write_chunks_are_acknowledged() {
    let (mut harness, _) = open_harness(server_config(8, 1, 1));
    let write = harness
        .translator
        .submit(
            WindowsOperation::Write {
                lba: 0,
                block_count: 2,
                fua: false,
                data: [block(0x11), block(0x22)].concat(),
            },
            100,
        )
        .unwrap();
    assert_eq!(write.output.frames.len(), 1);
    let first_requests = harness.feed_server_no_auto(write.output.frames[0].clone(), 101);
    let (first_write_id, first_write) = first_requests.first().cloned().unwrap();
    assert!(matches!(first_write, ServerRequest::BlockWrite(_)));

    let flush = harness
        .translator
        .submit(WindowsOperation::Flush { transaction_id: 55 }, 102)
        .unwrap();
    assert!(flush.output.frames.is_empty());
    assert!(flush.output.events.is_empty());

    let first_response = harness.auto_answer(first_write_id, &first_write, 103);
    let second_chunk = harness
        .translator
        .on_frame(first_response[0].clone(), 104)
        .unwrap();
    assert!(second_chunk.events.is_empty());
    assert_eq!(second_chunk.frames.len(), 1);
    assert_eq!(
        second_chunk.frames[0].header.message_type,
        MessageType::BlockWrite
    );

    let second_requests = harness.feed_server_no_auto(second_chunk.frames[0].clone(), 105);
    let (second_write_id, second_write) = second_requests.first().cloned().unwrap();
    let second_response = harness.auto_answer(second_write_id, &second_write, 106);
    let completed_write = harness
        .translator
        .on_frame(second_response[0].clone(), 107)
        .unwrap();
    let (completed_id, completed) = single_completion(&completed_write.events);
    assert_eq!(completed_id, write.operation_id);
    assert_eq!(
        completed.unwrap(),
        OperationResult::Write { block_count: 2 }
    );
    assert_eq!(completed_write.frames.len(), 1);
    let flush_frame = completed_write.frames[0].clone();
    assert_eq!(flush_frame.header.message_type, MessageType::Flush);

    let flush_requests = harness.feed_server_no_auto(flush_frame, 108);
    let (flush_request_id, _) = flush_requests.first().cloned().unwrap();
    assert_eq!(harness.observed_flushes, Vec::<u64>::new());

    let flush_response = harness
        .server
        .respond(
            flush_request_id,
            ResponsePayload::Flush(FlushResponse {
                transaction_id: 55,
                status: 0,
                committed_sequence: 777,
            }),
            109,
        )
        .unwrap();
    let output = harness
        .translator
        .on_frame(flush_response.frames[0].clone(), 110)
        .unwrap();
    let (completed_id, completed) = single_completion(&output.events);
    assert_eq!(completed_id, flush.operation_id);
    assert_eq!(
        completed.unwrap(),
        OperationResult::Flush {
            committed_sequence: 777
        }
    );
    assert_eq!(harness.translator.session().last_committed_sequence(), 777);
}

#[test]
fn failed_operation_is_reported_and_queued_operation_continues() {
    let (mut harness, _) = open_harness(server_config(8, 1, 1));
    let read = harness
        .translator
        .submit(
            WindowsOperation::Read {
                lba: 0,
                block_count: 2,
            },
            100,
        )
        .unwrap();
    assert_eq!(read.output.frames.len(), 1);
    let requests = harness.feed_server_no_auto(read.output.frames[0].clone(), 101);
    let (read_request_id, read_request) = requests.first().cloned().unwrap();
    let ServerRequest::BlockRead(request_read) = read_request else {
        panic!("expected block read");
    };
    assert_eq!(request_read.lba, 0);
    assert_eq!(request_read.block_count, 1);

    let flush = harness
        .translator
        .submit(WindowsOperation::Flush { transaction_id: 3 }, 102)
        .unwrap();
    assert!(flush.output.frames.is_empty());

    let error_output = harness
        .server
        .respond_error(read_request_id, codes::IO_ERROR, 0, 0, "disk failed", 103)
        .unwrap();
    let output = harness
        .translator
        .on_frame(error_output.frames[0].clone(), 104)
        .unwrap();
    assert_eq!(output.frames.len(), 1);
    assert_eq!(output.frames[0].header.message_type, MessageType::Flush);
    let mut completions = output.events.iter().filter_map(|event| match event {
        TranslatorEvent::Completed(completion) => Some(completion),
        _ => None,
    });
    let failed = completions.next().expect("failed completion");
    assert_eq!(failed.operation_id, read.operation_id);
    assert!(matches!(
        failed.result,
        Err(TranslatorError::Remote {
            code: codes::IO_ERROR,
            ..
        })
    ));
    assert!(completions.next().is_none());

    let requests = harness.feed_server_no_auto(output.frames[0].clone(), 105);
    let (flush_request_id, _) = requests.first().cloned().unwrap();
    let flush_response = harness
        .server
        .respond(
            flush_request_id,
            ResponsePayload::Flush(FlushResponse {
                transaction_id: 3,
                status: 0,
                committed_sequence: 9,
            }),
            106,
        )
        .unwrap();
    let output = harness
        .translator
        .on_frame(flush_response.frames[0].clone(), 107)
        .unwrap();
    let (completed_id, completed) = single_completion(&output.events);
    assert_eq!(completed_id, flush.operation_id);
    assert_eq!(
        completed.unwrap(),
        OperationResult::Flush {
            committed_sequence: 9
        }
    );
}

#[test]
fn policy_validation_rejects_invalid_operations_before_sending() {
    let mut translator = Translator::new(TranslatorConfig {
        client: client_config(),
        max_queued_operations: 8,
    })
    .unwrap();
    assert!(matches!(
        translator.submit(
            WindowsOperation::Read {
                lba: 0,
                block_count: 1,
            },
            0,
        ),
        Err(TranslatorError::NotReady)
    ));
    assert!(matches!(
        Translator::new(TranslatorConfig {
            client: client_config(),
            max_queued_operations: 0,
        }),
        Err(TranslatorError::InvalidConfiguration(_))
    ));

    let read_only_config = ServerConfig {
        force_read_only: true,
        allow_trim: false,
        ..server_config(8, 2, 2)
    };
    let (mut read_only, events) = open_harness(read_only_config);
    let ready = ready_info(&events);
    assert!(ready.read_only);
    assert!(!ready.trim_allowed);
    assert!(matches!(
        read_only.translator.submit(
            WindowsOperation::Write {
                lba: 0,
                block_count: 1,
                fua: false,
                data: block(1),
            },
            100,
        ),
        Err(TranslatorError::ReadOnly)
    ));
    assert!(matches!(
        read_only.translator.submit(
            WindowsOperation::Unmap {
                lba: 0,
                block_count: 1,
            },
            100,
        ),
        Err(TranslatorError::ReadOnly)
    ));

    let trim_disabled = ServerConfig {
        allow_trim: false,
        ..server_config(8, 2, 2)
    };
    let (mut no_trim, events) = open_harness(trim_disabled);
    let ready = ready_info(&events);
    assert!(!ready.trim_allowed);
    assert!(matches!(
        no_trim.translator.submit(
            WindowsOperation::Unmap {
                lba: 0,
                block_count: 1,
            },
            100,
        ),
        Err(TranslatorError::TrimNotAllowed)
    ));

    let (mut harness, _) = open_harness(server_config(8, 2, 2));
    assert!(matches!(
        harness.translator.submit(
            WindowsOperation::Read {
                lba: 7,
                block_count: 2,
            },
            100,
        ),
        Err(TranslatorError::OutOfRange)
    ));
    assert!(matches!(
        harness.translator.submit(
            WindowsOperation::Read {
                lba: 0,
                block_count: 0,
            },
            100,
        ),
        Err(TranslatorError::InvalidRequest(_))
    ));
    assert!(matches!(
        harness.translator.submit(
            WindowsOperation::Write {
                lba: 0,
                block_count: 2,
                fua: false,
                data: block(1),
            },
            100,
        ),
        Err(TranslatorError::InvalidRequest(_))
    ));
}

#[test]
fn trim_is_translated_and_transport_loss_fails_outstanding_work() {
    let (mut harness, _) = open_harness(server_config(8, 2, 2));
    harness.storage.insert(0, block(1));
    harness.storage.insert(1, block(2));
    let unmap = harness
        .translator
        .submit(
            WindowsOperation::Unmap {
                lba: 0,
                block_count: 2,
            },
            100,
        )
        .unwrap();
    let events = harness.run_auto(unmap.output, 101);
    assert_eq!(harness.observed_trims, vec![(0, 2)]);
    assert!(harness.storage.is_empty());
    let (_, result) = single_completion(&events);
    assert_eq!(result.unwrap(), OperationResult::Unmap { block_count: 2 });

    let write = harness
        .translator
        .submit(
            WindowsOperation::Write {
                lba: 0,
                block_count: 2,
                fua: false,
                data: [block(3), block(4)].concat(),
            },
            200,
        )
        .unwrap();
    let requests = harness.feed_server_no_auto(write.output.frames[0].clone(), 201);
    assert_eq!(requests.len(), 1);
    let flush = harness
        .translator
        .submit(WindowsOperation::Flush { transaction_id: 8 }, 202)
        .unwrap();
    assert!(flush.output.frames.is_empty());
    let lost = harness.translator.on_transport_lost(203).unwrap();
    let mut failed_ids = lost
        .events
        .iter()
        .filter_map(|event| match event {
            TranslatorEvent::Completed(completion) => Some(completion.operation_id),
            _ => None,
        })
        .collect::<Vec<_>>();
    failed_ids.sort_unstable();
    let mut expected_ids = vec![write.operation_id, flush.operation_id];
    expected_ids.sort_unstable();
    assert_eq!(failed_ids, expected_ids);
    assert!(lost.events.iter().all(|event| matches!(
        event,
        TranslatorEvent::Completed(completion)
            if completion.result == Err(TranslatorError::SessionUnavailable)
    )));
    assert!(harness.translator.ready_info().is_none());
    assert_eq!(harness.translator.outstanding_operations(), 0);
    assert!(matches!(
        harness
            .translator
            .submit(WindowsOperation::Flush { transaction_id: 9 }, 204,),
        Err(TranslatorError::NotReady)
    ));
    assert!(lost
        .client_events
        .iter()
        .any(|event| matches!(event, ClientEvent::Suspended { .. })));
}

#[test]
fn reset_rebootstraps_and_accepts_io_again() {
    let (mut harness, _) = open_harness(server_config(8, 2, 2));
    let lost = harness.translator.on_transport_lost(50).unwrap();
    assert!(lost.frames.is_empty());
    assert!(harness.translator.ready_info().is_none());
    let server_lost = harness.server.on_transport_lost(50).unwrap();
    assert!(server_lost.frames.is_empty());

    let reset = harness.translator.begin_reset(51).unwrap();
    assert_eq!(reset.frames.len(), 1);
    assert_eq!(
        reset.frames[0].header.message_type,
        MessageType::SessionReset
    );
    let server_output = harness
        .server
        .on_frame(reset.frames[0].clone(), 52)
        .unwrap();
    assert_eq!(server_output.frames.len(), 1);
    let translator_output = harness
        .translator
        .on_frame(server_output.frames[0].clone(), 53)
        .unwrap();

    let events = harness.run_auto(translator_output, 54);
    let ready = events.iter().find_map(|event| match event {
        TranslatorEvent::Ready(info) => Some(info),
        _ => None,
    });
    assert_eq!(
        ready,
        Some(&ReadyInfo {
            session_id: SESSION_ID,
            server_name: "Test Phone".to_owned(),
            block_size: BLOCK_SIZE,
            total_blocks: 8,
            allocated_blocks: 0,
            max_request_blocks: 2,
            max_inflight: 2,
            read_only: false,
            trim_allowed: true,
        })
    );
    let read = harness
        .translator
        .submit(
            WindowsOperation::Read {
                lba: 0,
                block_count: 1,
            },
            100,
        )
        .unwrap();
    assert_eq!(read.output.frames.len(), 1);
}
