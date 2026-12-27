use super::*;
use crate::harvest::library_sync::{DividerPlatformPriority, DividerSubSort, TrackSortMode};
use crate::harvest::playlist_parser::StreamingService;
use crate::harvest::stream_resolver::{AudioQualityTier, MediaProperties};
use std::path::PathBuf;

fn sample_item(title: &str, artist: &str, order: u64) -> StreamQueueItem {
    StreamQueueItem {
        title: title.to_string(),
        artist: artist.to_string(),
        album: "Album".to_string(),
        duration_secs: Some(180 + order as u32),
        service: StreamingService::Spotify,
        source_query: format!("{} - {}", artist, title),
        library_name: "Test".to_string(),
        added_order: order,
        ..Default::default()
    }
}

fn dummy_media() -> MediaProperties {
    MediaProperties {
        codec: Some("opus".to_string()),
        container: Some("webm".to_string()),
        sample_rate_hz: Some(48_000),
        bit_depth: None,
        bitrate_kbps: Some(160),
        channels: Some(2),
        duration_secs: Some(180),
        is_lossless: Some(false),
    }
}

#[test]
fn queue_engine_prefetch_survives_reorder_and_never_starts_playback() {
    let mut engine = QueueEngine::new();
    let zulu = sample_item("Zulu", "Artist Z", 1);
    let alpha = sample_item("Alpha", "Artist A", 2);
    let zulu_id = zulu.entry_id;
    let alpha_id = alpha.entry_id;

    engine
        .apply(QueueCommand::Enqueue {
            items: vec![zulu, alpha],
            deduplicate: false,
        })
        .unwrap();

    let op = engine
        .apply(QueueCommand::BeginPrefetch { index: 0 })
        .unwrap();
    let (op_id, q_gen) = match op {
        QueueOutcome::OperationStarted {
            operation_id,
            queue_generation,
            entry_id,
            kind,
            ..
        } => {
            assert_eq!(entry_id, zulu_id);
            assert_eq!(kind, StreamOperationKind::Prefetch);
            (operation_id, queue_generation)
        }
        other => panic!("unexpected outcome: {:?}", other),
    };

    // Sort alphabetically so Alpha moves to index 0 and Zulu moves to index 1.
    engine
        .apply(QueueCommand::Sort {
            mode: TrackSortMode::TitleAZ,
            platform_priority: DividerPlatformPriority::default(),
            sub_sort: DividerSubSort::default(),
            deduplicate: false,
        })
        .unwrap();
    assert_eq!(engine.items[0].entry_id, alpha_id);
    assert_eq!(engine.items[1].entry_id, zulu_id);

    // Deliver delayed prefetch for Zulu.
    let res = engine
        .apply(QueueCommand::ApplyWorkerEvent(StreamWorkerEvent {
            operation_id: op_id,
            queue_generation: q_gen,
            entry_id: zulu_id,
            kind: StreamOperationKind::Prefetch,
            outcome: Ok((
                PathBuf::from("/tmp/zulu.opus"),
                dummy_media(),
                AudioQualityTier::CloudOpus160,
                "Opus 160k".to_string(),
            )),
        }))
        .unwrap();

    match res {
        QueueOutcome::WorkerResolved {
            entry_id,
            index,
            should_start_playback,
            ..
        } => {
            assert_eq!(entry_id, zulu_id);
            assert_eq!(index, 1);
            assert!(
                !should_start_playback,
                "prefetch must never initiate playback"
            );
        }
        other => panic!("unexpected outcome: {:?}", other),
    }

    assert!(engine.items[0].audio_file_path.is_none());
    assert_eq!(
        engine.items[1].audio_file_path.as_deref(),
        Some(std::path::Path::new("/tmp/zulu.opus"))
    );
    assert_eq!(engine.currently_playing_idx, None);
}

#[test]
fn queue_engine_rejects_stale_generation_removed_entry_and_duplicate_prefetch() {
    let mut engine = QueueEngine::new();
    let track = sample_item("Track A", "Artist A", 1);
    let track_id = track.entry_id;
    engine
        .apply(QueueCommand::Enqueue {
            items: vec![track],
            deduplicate: false,
        })
        .unwrap();

    let started = engine.apply(QueueCommand::BeginPlay(0)).unwrap();
    let (op_id, q_gen) = match started {
        QueueOutcome::OperationStarted {
            operation_id,
            queue_generation,
            ..
        } => (operation_id, queue_generation),
        other => panic!("unexpected: {:?}", other),
    };

    // Duplicate prefetch on same entry while op is in flight must return typed error.
    let dup = engine.apply(QueueCommand::BeginPrefetch { index: 0 });
    assert_eq!(
        dup,
        Err(QueueError::OperationAlreadyInFlight {
            entry_id: track_id,
            operation_id: op_id,
        })
    );

    // Clear queue -> increments generation.
    engine.apply(QueueCommand::Clear).unwrap();
    let ignored = engine
        .apply(QueueCommand::ApplyWorkerEvent(StreamWorkerEvent {
            operation_id: op_id,
            queue_generation: q_gen,
            entry_id: track_id,
            kind: StreamOperationKind::Play,
            outcome: Err("late timeout".to_string()),
        }))
        .unwrap();
    assert_eq!(
        ignored,
        QueueOutcome::WorkerIgnored {
            reason: WorkerIgnoredReason::StaleQueueGeneration,
        }
    );
}

#[test]
fn queue_engine_handles_empty_and_out_of_bounds_errors_without_terminal() {
    let mut engine = QueueEngine::new();
    assert_eq!(
        engine.apply(QueueCommand::Select(0)),
        Err(QueueError::EmptyQueue)
    );
    assert_eq!(
        engine.apply(QueueCommand::BeginPlay(0)),
        Err(QueueError::EmptyQueue)
    );
    assert_eq!(
        engine.apply(QueueCommand::RemoveById(999_999)),
        Err(QueueError::EntryNotFound(999_999))
    );

    engine
        .apply(QueueCommand::Enqueue {
            items: vec![sample_item("Solo", "Artist", 1)],
            deduplicate: false,
        })
        .unwrap();
    assert_eq!(
        engine.apply(QueueCommand::Select(5)),
        Err(QueueError::IndexOutOfBounds { index: 5, len: 1 })
    );
}

#[test]
fn queue_engine_shuffle_and_loop_transitions_preserve_entry_identity() {
    let mut engine = QueueEngine::new();
    let a = sample_item("Alpha", "Artist", 1);
    let b = sample_item("Beta", "Artist", 2);
    let id_a = a.entry_id;
    let id_b = b.entry_id;

    engine
        .apply(QueueCommand::Enqueue {
            items: vec![a, b],
            deduplicate: false,
        })
        .unwrap();
    engine.apply(QueueCommand::BeginPlay(0)).unwrap();
    engine.apply(QueueCommand::SetShuffle(true)).unwrap();

    // Advance in shuffle -> moves to Beta and records Alpha in history.
    let adv = engine
        .apply(QueueCommand::AdvanceNext { shuffle_seed: 0 })
        .unwrap();
    assert_eq!(
        adv,
        QueueOutcome::Advanced {
            index: 1,
            entry_id: id_b,
        }
    );
    assert_eq!(engine.shuffle_history, vec![id_a]);

    // Previous pops history by stable ID even after sorting reverses indices.
    engine
        .apply(QueueCommand::Sort {
            mode: TrackSortMode::TitleZA,
            platform_priority: DividerPlatformPriority::default(),
            sub_sort: DividerSubSort::default(),
            deduplicate: false,
        })
        .unwrap();
    let back = engine.apply(QueueCommand::AdvancePrevious).unwrap();
    assert_eq!(
        back,
        QueueOutcome::Advanced {
            index: 1,
            entry_id: id_a,
        }
    );

    // Loop single repeats active track without advancing.
    assert_eq!(
        engine.apply(QueueCommand::CycleLoopMode).unwrap(),
        QueueOutcome::LoopModeChanged(LoopMode::Single)
    );
    assert_eq!(
        engine
            .apply(QueueCommand::TrackFinished { shuffle_seed: 0 })
            .unwrap(),
        QueueOutcome::LoopSingle {
            index: 1,
            entry_id: id_a,
        }
    );
}
