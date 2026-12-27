//! Phase 4 Exit Gate:
//! 1. Adding a custom sortable track or sort mode works purely in `orchestria::queue`
//!    without touching platform drivers or streaming providers.
//! 2. Adding a custom diagnostic meter reads purely from `DiagnosticSnapshot` without
//!    touching platform drivers, streaming providers, or terminal I/O.
//! 3. `ReleaseFacts::current()` provides one compiled source of truth for release facts.

use orchestria::dsp::telemetry::{DiagnosticSnapshot, TelemetrySnapshot, TELEMETRY_STALE_MS};
use orchestria::harvest::library_sync::{DividerPlatformPriority, DividerSubSort, TrackSortMode};
use orchestria::harvest::playlist_parser::StreamingService;
use orchestria::queue::{sort_tracks_custom, SortableTrack};
use orchestria::release_facts::ReleaseFacts;

struct CustomTrack {
    title: &'static str,
    artist: &'static str,
    duration_secs: Option<u32>,
    added_order: u64,
}

impl SortableTrack for CustomTrack {
    fn sort_title(&self) -> &str {
        self.title
    }
    fn sort_artist(&self) -> &str {
        self.artist
    }
    fn sort_album(&self) -> &str {
        ""
    }
    fn sort_duration_secs(&self) -> Option<u32> {
        self.duration_secs
    }
    fn sort_service(&self) -> StreamingService {
        StreamingService::Unknown
    }
    fn sort_library_name(&self) -> &str {
        "Local"
    }
    fn sort_added_order(&self) -> u64 {
        self.added_order
    }
}

/// Example standalone diagnostic meter consuming only the pure `DiagnosticSnapshot`.
struct HeadroomMeter;

impl HeadroomMeter {
    fn measure_db(snap: &DiagnosticSnapshot, now_epoch_ms: u64) -> Option<f32> {
        if snap.audio.is_stale(now_epoch_ms, TELEMETRY_STALE_MS) {
            return None;
        }
        let peak = snap.audio.peak_left_db.max(snap.audio.peak_right_db);
        Some((0.0 - peak).max(0.0))
    }
}

#[test]
fn exit_gate_sorting_and_metering_require_no_platform_or_provider_changes() {
    // 1. Custom SortableTrack sorts cleanly without UI, driver, or provider dependencies.
    let mut tracks = vec![
        CustomTrack {
            title: "Zulu",
            artist: "B",
            duration_secs: Some(300),
            added_order: 1,
        },
        CustomTrack {
            title: "Alpha",
            artist: "A",
            duration_secs: Some(120),
            added_order: 2,
        },
    ];
    sort_tracks_custom(
        &mut tracks,
        TrackSortMode::TitleAZ,
        DividerPlatformPriority::default(),
        DividerSubSort::default(),
    );
    assert_eq!(tracks[0].title, "Alpha");
    assert_eq!(tracks[1].title, "Zulu");

    sort_tracks_custom(
        &mut tracks,
        TrackSortMode::DurationLongest,
        DividerPlatformPriority::default(),
        DividerSubSort::default(),
    );
    assert_eq!(tracks[0].title, "Zulu");

    // 2. Standalone meter reads purely from DiagnosticSnapshot and respects staleness.
    let mut diag = DiagnosticSnapshot {
        audio: TelemetrySnapshot {
            peak_left_db: -3.0,
            peak_right_db: -4.0,
            timestamp_epoch_ms: 10_000,
            ..Default::default()
        },
        ..Default::default()
    };
    let fresh = HeadroomMeter::measure_db(&diag, 10_500);
    assert!((fresh.unwrap() - 3.0).abs() < 1e-4);

    // Stale reading (> 1,500 ms old) reports unavailable (`None`).
    diag.audio.timestamp_epoch_ms = 1_000;
    assert_eq!(HeadroomMeter::measure_db(&diag, 10_500), None);
}

#[test]
fn exit_gate_release_facts_derived_from_single_source() {
    let facts = ReleaseFacts::current();
    assert_eq!(facts.crate_name, "orchestria");
    assert_eq!(facts.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(facts.mastering_preset_count, 35);
    assert_eq!(facts.bundled_eq_profile_count, 20);
    assert_eq!(facts.visual_style_count, 44);
    assert!(facts.dac_flavor_count >= 1);
    assert_eq!(facts.hal_shm_version, 2);

    let md = facts.to_markdown_summary();
    assert!(md.contains("35"));
    assert!(md.contains("20"));
    assert!(md.contains("44"));
}
